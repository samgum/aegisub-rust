//! Editing controllers: `SelectionController`, `SubsController` (undo/redo with commit
//! coalescing), and `SearchReplaceEngine` (Unicode `ifind`, `TaglessFindHelper`, and regex).
//!
//! Faithful port of `src/selection_controller.cpp`, `src/subs_controller.cpp`, and
//! `src/search_replace_engine.cpp`.

use std::collections::{BTreeSet, VecDeque};
use std::path::{Path, PathBuf};

use aegisub_core::text_util::{ifind, TaglessFindHelper};
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

use crate::dialogue::AssDialogue;
use crate::file::{AssFile, CommitType};
use crate::style::AssStyle;
use crate::Result;

/// Tracks the active dialogue row index and the set of selected dialogue row indices.
///
/// Faithful port of `src/selection_controller.cpp`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectionController {
    /// Currently active dialogue line index, if any.
    pub active_line_idx: Option<usize>,
    /// Ordered set of selected dialogue line indices.
    pub selected_indices: BTreeSet<usize>,
}

impl SelectionController {
    /// Create an empty `SelectionController`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Replace both the selected set and active line index.
    pub fn set_selection(&mut self, selected: BTreeSet<usize>, active: Option<usize>) {
        self.selected_indices = selected;
        self.active_line_idx = active;
    }

    /// Set only the active line index.
    pub fn set_active_line(&mut self, active: Option<usize>) {
        self.active_line_idx = active;
    }

    /// Return whether `idx` is currently selected.
    #[inline]
    pub fn is_selected(&self, idx: usize) -> bool {
        self.selected_indices.contains(&idx)
    }

    /// Return the selected indices sorted in ascending order.
    pub fn sorted_selection(&self) -> Vec<usize> {
        self.selected_indices.iter().copied().collect()
    }

    /// Move selection and active line to the next dialogue line (if available).
    pub fn next_line(&mut self, total_lines: usize) {
        if total_lines == 0 {
            self.active_line_idx = None;
            self.selected_indices.clear();
            return;
        }
        match self.active_line_idx {
            Some(idx) if idx + 1 < total_lines => {
                let next = idx + 1;
                self.active_line_idx = Some(next);
                self.selected_indices.clear();
                self.selected_indices.insert(next);
            }
            None => {
                self.active_line_idx = Some(0);
                self.selected_indices.clear();
                self.selected_indices.insert(0);
            }
            _ => {}
        }
    }

    /// Move selection and active line to the previous dialogue line (if available).
    pub fn prev_line(&mut self, total_lines: usize) {
        if total_lines == 0 {
            self.active_line_idx = None;
            self.selected_indices.clear();
            return;
        }
        match self.active_line_idx {
            Some(idx) if idx > 0 => {
                let prev = (idx - 1).min(total_lines - 1);
                self.active_line_idx = Some(prev);
                self.selected_indices.clear();
                self.selected_indices.insert(prev);
            }
            None => {
                self.active_line_idx = Some(0);
                self.selected_indices.clear();
                self.selected_indices.insert(0);
            }
            _ => {}
        }
    }

    /// Select all lines in `0..total_lines`.
    pub fn select_all(&mut self, total_lines: usize) {
        self.selected_indices.clear();
        for i in 0..total_lines {
            self.selected_indices.insert(i);
        }
        if total_lines == 0 {
            self.active_line_idx = None;
        } else if self.active_line_idx.map_or(true, |idx| idx >= total_lines) {
            self.active_line_idx = Some(0);
        }
    }

    /// Select all non-comment dialogue lines visible at `time_ms` (`start <= time_ms < end`).
    ///
    /// If at least one line is visible, updates `selected_indices` and sets `active_line_idx`
    /// to the first visible line (if the previous active line is not among the visible lines).
    pub fn select_visible(&mut self, file: &AssFile, time_ms: i32) {
        let mut visible = BTreeSet::new();
        for (i, ev) in file.events.iter().enumerate() {
            if !ev.comment && ev.start.ms() <= time_ms && time_ms < ev.end.ms() {
                visible.insert(i);
            }
        }
        if !visible.is_empty() {
            let active = match self.active_line_idx {
                Some(idx) if visible.contains(&idx) => Some(idx),
                _ => visible.iter().next().copied(),
            };
            self.selected_indices = visible;
            self.active_line_idx = active;
        }
    }
}

#[derive(Debug, Clone)]
struct UndoSnapshot {
    description: String,
    commit_id: i32,
    file: AssFile,
}

/// Subtitle document controller wrapping [`AssFile`] with bounded undo/redo history,
/// commit coalescing by `amend_id`, and dirty-state tracking.
///
/// Faithful port of `src/subs_controller.cpp`.
#[derive(Debug, Clone)]
pub struct SubsController {
    file: AssFile,
    undo_stack: VecDeque<UndoSnapshot>,
    redo_stack: Vec<UndoSnapshot>,
    /// Maximum number of undo levels retained (minimum effective depth is 2).
    pub max_undo_levels: usize,
    commit_id: i32,
    next_commit_id: i32,
    saved_commit_id: i32,
    filename: Option<PathBuf>,
}

impl Default for SubsController {
    fn default() -> Self {
        let mut file = AssFile::new();
        file.load_default(true);
        Self::new(file)
    }
}

impl SubsController {
    /// Create a new `SubsController` initialized with `file` as the clean baseline snapshot.
    pub fn new(mut file: AssFile) -> Self {
        file.reindex_rows();
        let mut undo_stack = VecDeque::new();
        undo_stack.push_back(UndoSnapshot {
            description: String::new(),
            commit_id: 0,
            file: file.clone(),
        });
        Self {
            file,
            undo_stack,
            redo_stack: Vec::new(),
            max_undo_levels: 50,
            commit_id: 0,
            next_commit_id: 1,
            saved_commit_id: 0,
            filename: None,
        }
    }

    /// Borrow the underlying [`AssFile`].
    #[inline]
    pub fn file(&self) -> &AssFile {
        &self.file
    }

    /// Mutably borrow the underlying [`AssFile`]. Call [`Self::commit`] after mutations
    /// to record an undo point.
    #[inline]
    pub fn file_mut(&mut self) -> &mut AssFile {
        &mut self.file
    }

    /// Replace the document with a freshly loaded `file`, resetting undo/redo history and
    /// marking the document unmodified.
    pub fn reset(&mut self, mut file: AssFile, filename: Option<PathBuf>) {
        file.reindex_rows();
        let id = self.next_commit_id;
        self.next_commit_id += 1;
        self.commit_id = id;
        self.saved_commit_id = id;
        self.filename = filename;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.undo_stack.push_back(UndoSnapshot {
            description: String::new(),
            commit_id: id,
            file: file.clone(),
        });
        self.file = file;
    }

    /// Commit pending changes to `self.file` onto the undo stack.
    ///
    /// Pass `amend_id = Some(prev_commit_id)` to coalesce consecutive edits of the same
    /// operation (e.g. typing in the edit box) into a single undo entry — coalescing is
    /// automatically disabled if the file was saved or undone since `prev_commit_id`.
    ///
    /// Returns the newly assigned commit ID (which can be passed as `amend_id` on the next
    /// coalesced edit).
    pub fn commit(
        &mut self,
        description: impl Into<String>,
        commit_type: CommitType,
        amend_id: Option<i32>,
    ) -> i32 {
        let desc = description.into();

        // Ensure at least one style and one dialogue line exist (upstream invariant)
        if self.file.styles.is_empty() {
            self.file.styles.push(AssStyle::default());
        }
        if self.file.events.is_empty() {
            let mut d = AssDialogue::new();
            d.row = 0;
            self.file.events.push(d);
        }

        if commit_type == CommitType::NEW
            || commit_type.intersects(CommitType::DIAG_ADDREM | CommitType::ORDER)
        {
            self.file.reindex_rows();
        }

        // Empty description commits do not push a new undo entry if baseline already exists
        if desc.is_empty() && !self.undo_stack.is_empty() {
            return self.commit_id;
        }

        let new_id = self.next_commit_id;
        self.next_commit_id += 1;
        self.commit_id = new_id;

        // Allow coalescing only if amending the immediately preceding commit, redo stack is
        // empty, and the file has not been saved since that commit.
        let can_coalesce = amend_id == Some(new_id - 1)
            && self.redo_stack.is_empty()
            && self.saved_commit_id + 1 != new_id
            && self.undo_stack.len() > 1;

        if can_coalesce {
            self.undo_stack.pop_back();
        } else {
            self.redo_stack.clear();
        }

        self.undo_stack.push_back(UndoSnapshot {
            description: desc,
            commit_id: new_id,
            file: self.file.clone(),
        });

        let max_depth = self.max_undo_levels.max(2);
        while self.undo_stack.len() > max_depth {
            self.undo_stack.pop_front();
        }

        new_id
    }

    /// Undo the most recent commit. Returns `true` if state changed.
    pub fn undo(&mut self) -> bool {
        if self.undo_stack.len() <= 1 {
            return false;
        }
        if let Some(current) = self.undo_stack.pop_back() {
            self.redo_stack.push(current);
        }
        if let Some(prev) = self.undo_stack.back() {
            self.commit_id = prev.commit_id;
            self.file = prev.file.clone();
            self.file.reindex_rows();
            return true;
        }
        false
    }

    /// Redo the most recently undone commit. Returns `true` if state changed.
    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        self.commit_id = next.commit_id;
        self.file = next.file.clone();
        self.file.reindex_rows();
        self.undo_stack.push_back(next);
        true
    }

    /// Returns `true` if at least one undo step is available.
    #[inline]
    pub fn can_undo(&self) -> bool {
        self.undo_stack.len() > 1
    }

    /// Returns `true` if at least one redo step is available.
    #[inline]
    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Description of the next undo step, or `None` if nothing can be undone.
    pub fn undo_description(&self) -> Option<&str> {
        if self.can_undo() {
            self.undo_stack.back().map(|s| s.description.as_str())
        } else {
            None
        }
    }

    /// Description of the next redo step, or `None` if nothing can be redone.
    pub fn redo_description(&self) -> Option<&str> {
        self.redo_stack.last().map(|s| s.description.as_str())
    }

    /// Returns `true` if the document has unsaved modifications.
    #[inline]
    pub fn is_modified(&self) -> bool {
        self.commit_id != self.saved_commit_id
    }

    /// Mark the current commit state as saved.
    #[inline]
    pub fn mark_saved(&mut self) {
        self.saved_commit_id = self.commit_id;
    }

    /// Current associated subtitle file path, if any.
    #[inline]
    pub fn filename(&self) -> Option<&Path> {
        self.filename.as_deref()
    }

    /// Update the associated subtitle file path.
    #[inline]
    pub fn set_filename(&mut self, path: Option<PathBuf>) {
        self.filename = path;
    }

    /// Current commit ID.
    #[inline]
    pub fn commit_id(&self) -> i32 {
        self.commit_id
    }
}

/// Target field for [`SearchReplaceEngine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SearchField {
    Text,
    Style,
    Actor,
    Effect,
}

impl Default for SearchField {
    fn default() -> Self {
        Self::Text
    }
}

/// Configuration for [`SearchReplaceEngine`].
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchSettings {
    pub find: String,
    pub replace_with: String,
    pub field: SearchField,
    pub match_case: bool,
    pub use_regex: bool,
    pub skip_comments: bool,
    pub skip_tags: bool,
    pub affect_selected: bool,
    pub exact_match: bool,
}

/// Result of a single search or single-replace operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchMatch {
    /// Zero-based index into `AssFile::events`.
    pub line_idx: usize,
    /// Inclusive start byte offset in the matched dialogue field.
    pub start: usize,
    /// Exclusive end byte offset in the matched dialogue field.
    pub end: usize,
}

/// Find and replace engine over an [`AssFile`], supporting Unicode case-folding (`ifind`),
/// ASS override tag skipping (`TaglessFindHelper`), and regular expressions.
///
/// Faithful port of `src/search_replace_engine.cpp`.
#[derive(Debug, Default, Clone)]
pub struct SearchReplaceEngine {
    pub settings: SearchSettings,
}

impl SearchReplaceEngine {
    /// Create a new `SearchReplaceEngine` with the given settings.
    pub fn new(settings: SearchSettings) -> Self {
        Self { settings }
    }

    /// Update the active search/replace settings.
    pub fn configure(&mut self, settings: SearchSettings) {
        self.settings = settings;
    }

    fn build_regex(&self) -> Result<Option<Regex>> {
        if !self.settings.use_regex {
            return Ok(None);
        }
        let re = RegexBuilder::new(&self.settings.find)
            .case_insensitive(!self.settings.match_case)
            .build()?;
        Ok(Some(re))
    }

    fn field_value<'a>(&self, diag: &'a AssDialogue) -> &'a str {
        match self.settings.field {
            SearchField::Text => &diag.text,
            SearchField::Style => &diag.style,
            SearchField::Actor => &diag.actor,
            SearchField::Effect => &diag.effect,
        }
    }

    fn field_value_mut<'a>(&self, diag: &'a mut AssDialogue) -> &'a mut String {
        match self.settings.field {
            SearchField::Text => &mut diag.text,
            SearchField::Style => &mut diag.style,
            SearchField::Actor => &mut diag.actor,
            SearchField::Effect => &mut diag.effect,
        }
    }

    /// Search within a single string starting at byte offset `start_byte`.
    /// Returns `Some((orig_start, orig_end, replacement_text))`.
    fn find_in_text(
        &self,
        text: &str,
        start_byte: usize,
        compiled_re: Option<&Regex>,
    ) -> Option<(usize, usize, String)> {
        if self.settings.find.is_empty() && !self.settings.use_regex {
            return None;
        }

        // Clamp start_byte to a valid UTF-8 char boundary
        let mut clamped_start = start_byte.min(text.len());
        while clamped_start < text.len() && !text.is_char_boundary(clamped_start) {
            clamped_start += 1;
        }

        let mut helper = TaglessFindHelper::new();
        let haystack_owned: String;
        let haystack: &str = if self.settings.skip_tags {
            haystack_owned = helper.strip_tags(text, clamped_start);
            &haystack_owned
        } else {
            &text[clamped_start..]
        };

        let (rel_start, rel_end, replacement) = if let Some(re) = compiled_re {
            let m = re.find(haystack)?;
            let matched = m.as_str();
            let repl = re
                .replace(matched, self.settings.replace_with.as_str())
                .into_owned();
            (m.start(), m.end(), repl)
        } else if self.settings.exact_match {
            if self.settings.match_case {
                if haystack == self.settings.find {
                    (0, haystack.len(), self.settings.replace_with.clone())
                } else {
                    return None;
                }
            } else {
                let (s, e) = ifind(haystack, &self.settings.find)?;
                if s == 0 && e == haystack.len() {
                    (s, e, self.settings.replace_with.clone())
                } else {
                    return None;
                }
            }
        } else if self.settings.match_case {
            let pos = haystack.find(&self.settings.find)?;
            (
                pos,
                pos + self.settings.find.len(),
                self.settings.replace_with.clone(),
            )
        } else {
            let (s, e) = ifind(haystack, &self.settings.find)?;
            (s, e, self.settings.replace_with.clone())
        };

        let (orig_start, orig_end) = if self.settings.skip_tags {
            helper.map_range(rel_start, rel_end)
        } else {
            (clamped_start + rel_start, clamped_start + rel_end)
        };

        Some((orig_start, orig_end, replacement))
    }

    fn is_line_eligible(
        &self,
        idx: usize,
        diag: &AssDialogue,
        selection: Option<&BTreeSet<usize>>,
    ) -> bool {
        if self.settings.skip_comments && diag.comment {
            return false;
        }
        if self.settings.affect_selected {
            if let Some(sel) = selection {
                if !sel.contains(&idx) {
                    return false;
                }
            }
        }
        true
    }

    /// Find the next match circularly starting at `(start_line, start_byte)`.
    pub fn find_next(
        &self,
        file: &AssFile,
        selection: Option<&BTreeSet<usize>>,
        start_line: usize,
        start_byte: usize,
    ) -> Result<Option<SearchMatch>> {
        if file.events.is_empty() {
            return Ok(None);
        }
        let compiled_re = self.build_regex()?;
        let len = file.events.len();
        let origin = start_line % len;

        // First check origin from start_byte, then wrap through all lines, finally re-checking
        // origin from byte 0 if start_byte > 0.
        let mut idx = origin;
        let mut byte_pos = start_byte;
        for step in 0..=len {
            if step == len {
                if start_byte == 0 {
                    break;
                }
                // Wrap-around check on origin from 0 up to start_byte
                let diag = &file.events[origin];
                if self.is_line_eligible(origin, diag, selection) {
                    let field = self.field_value(diag);
                    if let Some((s, e, _)) = self.find_in_text(field, 0, compiled_re.as_ref()) {
                        return Ok(Some(SearchMatch {
                            line_idx: origin,
                            start: s,
                            end: e,
                        }));
                    }
                }
                break;
            }

            let diag = &file.events[idx];
            if self.is_line_eligible(idx, diag, selection) {
                let field = self.field_value(diag);
                if let Some((s, e, _)) = self.find_in_text(field, byte_pos, compiled_re.as_ref()) {
                    return Ok(Some(SearchMatch {
                        line_idx: idx,
                        start: s,
                        end: e,
                    }));
                }
            }

            idx = (idx + 1) % len;
            byte_pos = 0;
        }

        Ok(None)
    }

    /// Find and replace the next single match starting at `(start_line, start_byte)`.
    ///
    /// Returns the updated `SearchMatch` pointing to the inserted replacement range, or `None`
    /// if no match was found.
    pub fn replace_next(
        &self,
        file: &mut AssFile,
        selection: Option<&BTreeSet<usize>>,
        start_line: usize,
        start_byte: usize,
    ) -> Result<Option<SearchMatch>> {
        if file.events.is_empty() {
            return Ok(None);
        }
        let compiled_re = self.build_regex()?;
        let len = file.events.len();
        let origin = start_line % len;

        let mut idx = origin;
        let mut byte_pos = start_byte;
        for step in 0..=len {
            let check_idx = if step == len {
                if start_byte == 0 {
                    break;
                }
                origin
            } else {
                idx
            };
            let check_pos = if step == len { 0 } else { byte_pos };

            if self.is_line_eligible(check_idx, &file.events[check_idx], selection) {
                let found = {
                    let field = self.field_value(&file.events[check_idx]);
                    self.find_in_text(field, check_pos, compiled_re.as_ref())
                };
                if let Some((s, e, repl)) = found {
                    let repl_len = repl.len();
                    let field_mut = self.field_value_mut(&mut file.events[check_idx]);
                    field_mut.replace_range(s..e, &repl);
                    return Ok(Some(SearchMatch {
                        line_idx: check_idx,
                        start: s,
                        end: s + repl_len,
                    }));
                }
            }

            idx = (idx + 1) % len;
            byte_pos = 0;
        }

        Ok(None)
    }

    /// Replace all matches across all eligible lines in `file`, returning the total number of
    /// replacements made.
    pub fn replace_all(
        &self,
        file: &mut AssFile,
        selection: Option<&BTreeSet<usize>>,
    ) -> Result<usize> {
        let compiled_re = self.build_regex()?;
        let mut total = 0usize;

        for idx in 0..file.events.len() {
            if !self.is_line_eligible(idx, &file.events[idx], selection) {
                continue;
            }

            if self.settings.use_regex && !self.settings.skip_tags {
                if let Some(ref re) = compiled_re {
                    let field_mut = self.field_value_mut(&mut file.events[idx]);
                    let count = re.find_iter(field_mut).count();
                    if count > 0 {
                        total += count;
                        let replaced = re
                            .replace_all(field_mut, self.settings.replace_with.as_str())
                            .into_owned();
                        *field_mut = replaced;
                    }
                }
                continue;
            }

            let mut pos = 0usize;
            loop {
                let found = {
                    let field = self.field_value(&file.events[idx]);
                    if pos > field.len() {
                        None
                    } else {
                        self.find_in_text(field, pos, compiled_re.as_ref())
                    }
                };
                let Some((s, e, repl)) = found else {
                    break;
                };
                let repl_len = repl.len();
                let was_empty = s == e;
                let field_mut = self.field_value_mut(&mut file.events[idx]);
                field_mut.replace_range(s..e, &repl);
                total += 1;
                pos = s + repl_len;
                if was_empty {
                    // Advance past one UTF-8 char to prevent infinite loop on zero-width matches
                    if pos >= field_mut.len() {
                        break;
                    }
                    let step = field_mut[pos..]
                        .chars()
                        .next()
                        .map(char::len_utf8)
                        .unwrap_or(1);
                    pos += step;
                }
            }
        }

        Ok(total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aegisub_core::time::Time;

    #[test]
    fn selection_controller_navigation_and_visible() {
        let mut file = AssFile::new();
        file.load_default(false);
        for &(s, e, comment) in &[(0, 1000, false), (500, 2000, false), (500, 2000, true)] {
            let mut d = AssDialogue::new();
            d.start = Time::new(s);
            d.end = Time::new(e);
            d.comment = comment;
            file.events.push(d);
        }

        let mut sel = SelectionController::new();
        sel.next_line(file.events.len());
        assert_eq!(sel.active_line_idx, Some(0));
        sel.next_line(file.events.len());
        assert_eq!(sel.active_line_idx, Some(1));
        sel.prev_line(file.events.len());
        assert_eq!(sel.active_line_idx, Some(0));

        sel.select_visible(&file, 750);
        // Lines 0 and 1 are visible; line 2 is a comment
        assert_eq!(sel.sorted_selection(), vec![0, 1]);
        assert_eq!(sel.active_line_idx, Some(0));

        sel.select_all(file.events.len());
        assert_eq!(sel.sorted_selection(), vec![0, 1, 2]);
    }

    #[test]
    fn subs_controller_undo_redo_and_coalescing() {
        let mut ctrl = SubsController::default();
        assert!(!ctrl.can_undo());
        assert!(!ctrl.can_redo());
        assert!(!ctrl.is_modified());

        // First edit
        ctrl.file_mut().events[0].text = "H".into();
        let id1 = ctrl.commit("typing", CommitType::DIAG_TEXT, None);
        assert!(ctrl.can_undo());
        assert!(ctrl.is_modified());
        assert_eq!(ctrl.undo_description(), Some("typing"));

        // Coalesced second edit using id1
        ctrl.file_mut().events[0].text = "He".into();
        let id2 = ctrl.commit("typing", CommitType::DIAG_TEXT, Some(id1));
        assert_eq!(id2, id1 + 1);

        // Coalesced third edit using id2
        ctrl.file_mut().events[0].text = "Hel".into();
        let _id3 = ctrl.commit("typing", CommitType::DIAG_TEXT, Some(id2));

        // Single undo reverts ALL three coalesced typing edits back to ""!
        assert!(ctrl.undo());
        assert_eq!(ctrl.file().events[0].text, "");
        assert!(!ctrl.can_undo());
        assert!(!ctrl.is_modified());
        assert!(ctrl.can_redo());
        assert_eq!(ctrl.redo_description(), Some("typing"));

        // Redo restores "Hel"
        assert!(ctrl.redo());
        assert_eq!(ctrl.file().events[0].text, "Hel");
        assert!(ctrl.is_modified());

        // Saving prevents subsequent coalescing!
        ctrl.mark_saved();
        assert!(!ctrl.is_modified());
        let saved_id = ctrl.commit_id();
        ctrl.file_mut().events[0].text = "Hello".into();
        let _id4 = ctrl.commit("typing", CommitType::DIAG_TEXT, Some(saved_id));
        assert!(ctrl.undo());
        // Must undo only to "Hel" (not all the way to "")
        assert_eq!(ctrl.file().events[0].text, "Hel");
    }

    #[test]
    fn search_replace_skip_tags_case_fold_and_regex() {
        let mut file = AssFile::new();
        file.load_default(false);

        let mut d0 = AssDialogue::new();
        d0.text = r"{\i1}hel{\b1}lo{\r} Straße".into();
        let mut d1 = AssDialogue::new();
        d1.comment = true;
        d1.text = "hello comment".into();
        let mut d2 = AssDialogue::new();
        d2.text = "Item 123 and Item 456".into();
        file.events.push(d0);
        file.events.push(d1);
        file.events.push(d2);

        // Skip-tags case-insensitive find/replace across split override tags
        let eng = SearchReplaceEngine::new(SearchSettings {
            find: "HELLO".into(),
            replace_with: "Hi".into(),
            field: SearchField::Text,
            match_case: false,
            use_regex: false,
            skip_comments: true,
            skip_tags: true,
            affect_selected: false,
            exact_match: false,
        });
        let m = eng.find_next(&file, None, 0, 0).unwrap().unwrap();
        assert_eq!(m.line_idx, 0);
        assert_eq!(&file.events[0].text[m.start..m.end], r"hel{\b1}lo");

        let count = eng.replace_all(&mut file, None).unwrap();
        assert_eq!(count, 1); // comment line skipped!
        assert_eq!(file.events[0].text, r"{\i1}Hi{\r} Straße");
        assert_eq!(file.events[1].text, "hello comment");

        // Unicode case folding: "strasse" matches "Straße"
        let eng_uni = SearchReplaceEngine::new(SearchSettings {
            find: "strasse".into(),
            replace_with: "Street".into(),
            skip_tags: true,
            ..SearchSettings::default()
        });
        assert_eq!(eng_uni.replace_all(&mut file, None).unwrap(), 1);
        assert_eq!(file.events[0].text, r"{\i1}Hi{\r} Street");

        // Regex capture group replacement scoped to selected lines
        let eng_re = SearchReplaceEngine::new(SearchSettings {
            find: r"Item (\d+)".into(),
            replace_with: "#$1".into(),
            use_regex: true,
            affect_selected: true,
            ..SearchSettings::default()
        });
        let sel: BTreeSet<usize> = [2].into_iter().collect();
        assert_eq!(eng_re.replace_all(&mut file, Some(&sel)).unwrap(), 2);
        assert_eq!(file.events[2].text, "#123 and #456");
    }
}
