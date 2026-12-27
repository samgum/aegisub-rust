//! Fix Common Subtitle Errors tool.
//!
//! Faithful port of `DialogFixCommonErrors` in upstream `src/dialog_timing_tools.cpp`.
//! Executes fixes in exact upstream order:
//! 1. Duration fixes (short extend clamped to `next_start - min_gap`, long trim)
//! 2. Neighbor fixes (trim overlap preserving equal-start lines, enforce `min_gap`)
//! 3. Strip trailing whitespace (ASCII + full-width U+3000)
//! 4. Remove empty / whitespace-only lines (`is_ass_whitespace_only`, preserving
//!    `template` effect lines and `DRAWING` blocks, inserting a blank line if all deleted).

use std::collections::{BTreeSet, HashMap};

use aegisub_ass::{
    AssDialogue, AssDialogueBlock, AssFile, CommitType, SelectionController, SubsController,
};
use aegisub_core::Time;
use serde::{Deserialize, Serialize};

/// Configuration for [`fix_common_errors`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixCommonErrorsConfig {
    /// Trim overlapping end times to the next line's start time.
    pub fix_overlaps: bool,
    /// Enforce at least `min_gap_ms` between adjacent lines.
    pub fix_short_gaps: bool,
    /// Extend short lines to `min_duration_ms`, clamped against next start.
    pub fix_short_durations: bool,
    /// Trim overly long lines to `max_duration_ms`.
    pub fix_long_durations: bool,
    /// Remove empty / ASS-whitespace-only non-comment lines.
    pub remove_empty: bool,
    /// Strip trailing ASCII whitespace and fullwidth U+3000 spaces.
    pub strip_trailing_whitespace: bool,
    /// Minimum gap between consecutive lines in milliseconds.
    pub min_gap_ms: i32,
    /// Minimum duration of a line in milliseconds.
    pub min_duration_ms: i32,
    /// Maximum duration of a line in milliseconds.
    pub max_duration_ms: i32,
    /// Restrict fixes to selected lines only.
    pub selection_only: bool,
}

impl Default for FixCommonErrorsConfig {
    fn default() -> Self {
        Self {
            fix_overlaps: true,
            fix_short_gaps: true,
            fix_short_durations: true,
            fix_long_durations: false,
            remove_empty: false,
            strip_trailing_whitespace: false,
            min_gap_ms: 50,
            min_duration_ms: 1000,
            max_duration_ms: 7000,
            selection_only: false,
        }
    }
}

/// Summary report returned by [`fix_common_errors`].
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixCommonErrorsReport {
    pub overlaps_trimmed: usize,
    pub short_gaps_fixed: usize,
    pub short_durations_extended: usize,
    pub long_durations_trimmed: usize,
    pub empty_lines_removed: usize,
    pub trailing_whitespace_stripped: usize,
    pub changed_timing: bool,
    pub changed_text: bool,
    pub changed_rows: bool,
}

impl FixCommonErrorsReport {
    /// Total count of individual fixes applied across all categories.
    pub fn total_fixed(&self) -> usize {
        self.overlaps_trimmed
            + self.short_gaps_fixed
            + self.short_durations_extended
            + self.long_durations_trimmed
            + self.empty_lines_removed
            + self.trailing_whitespace_stripped
    }
}

/// Returns `true` if an ASS dialogue line has no visible glyph content.
///
/// Faithfully matches upstream `is_ass_whitespace_only`:
/// - Lines whose `effect` starts with `"template"` (ASCII case-insensitive) are preserved.
/// - Lines containing any `AssDialogueBlock::Drawing` block are preserved.
/// - Only ASCII whitespace (`' '`, `'\t'`, `'\r'`, `'\n'`), fullwidth ideographic space
///   (U+3000), and ASS invisible escapes (`\h`, `\N`, `\n`) are considered whitespace.
pub fn is_ass_whitespace_only(line: &AssDialogue) -> bool {
    if line.effect.len() >= 8 && line.effect[..8].eq_ignore_ascii_case("template") {
        return false;
    }

    for block in line.parse_tags() {
        match block {
            AssDialogueBlock::Drawing { .. } => return false,
            AssDialogueBlock::Plain(text) => {
                let bytes = text.as_bytes();
                let mut i = 0;
                while i < bytes.len() {
                    let c = bytes[i];
                    if c == b' ' || c == b'\t' || c == b'\r' || c == b'\n' {
                        i += 1;
                        continue;
                    }
                    // U+3000 IDEOGRAPHIC SPACE (UTF-8: E3 80 80)
                    if i + 2 < bytes.len()
                        && c == 0xE3
                        && bytes[i + 1] == 0x80
                        && bytes[i + 2] == 0x80
                    {
                        i += 3;
                        continue;
                    }
                    // ASS hard space and explicit line breaks have no visible glyph.
                    if c == b'\\'
                        && i + 1 < bytes.len()
                        && matches!(bytes[i + 1], b'h' | b'N' | b'n')
                    {
                        i += 2;
                        continue;
                    }
                    return false;
                }
            }
            AssDialogueBlock::Override(_) | AssDialogueBlock::Comment(_) => {}
        }
    }

    true
}

/// Strip trailing ASCII whitespace (`' '`, `'\t'`, `'\r'`, `'\n'`) and full-width space (U+3000).
pub fn strip_trailing_ass_whitespace(text: &str) -> &str {
    let bytes = text.as_bytes();
    let mut end = bytes.len();
    while end > 0 {
        let c = bytes[end - 1];
        if c == b' ' || c == b'\t' || c == b'\r' || c == b'\n' {
            end -= 1;
            continue;
        }
        if end >= 3
            && bytes[end - 3] == 0xE3
            && bytes[end - 2] == 0x80
            && bytes[end - 1] == 0x80
        {
            end -= 3;
            continue;
        }
        break;
    }
    &text[..end]
}

/// Run Fix Common Subtitle Errors directly on an [`AssFile`].
pub fn fix_common_errors(
    file: &mut AssFile,
    selection: Option<&BTreeSet<usize>>,
    config: &FixCommonErrorsConfig,
) -> FixCommonErrorsReport {
    let mut report = FixCommonErrorsReport::default();

    if !config.fix_overlaps
        && !config.fix_short_gaps
        && !config.fix_short_durations
        && !config.fix_long_durations
        && !config.remove_empty
        && !config.strip_trailing_whitespace
    {
        return report;
    }

    let all_rows = !config.selection_only;
    let in_target = |idx: usize| -> bool {
        if all_rows {
            true
        } else {
            selection.is_some_and(|sel| sel.contains(&idx))
        }
    };

    let target_indices: Vec<usize> = (0..file.events.len())
        .filter(|&idx| in_target(idx))
        .collect();

    let min_gap = config.min_gap_ms.max(0);
    let min_dur = config.min_duration_ms.max(0);
    let max_dur = config.max_duration_ms.max(0);

    // Collect all non-comment lines stably sorted by start time.
    let mut all_non_comment: Vec<usize> = (0..file.events.len())
        .filter(|&idx| !file.events[idx].comment)
        .collect();
    all_non_comment.sort_by_key(|&idx| file.events[idx].start.ms());

    // Map each line to the start time of the next line with strictly greater start time.
    let mut next_start_of: HashMap<usize, i32> = HashMap::with_capacity(all_non_comment.len());
    for i in 0..all_non_comment.len() {
        let cur_idx = all_non_comment[i];
        let cur_start = file.events[cur_idx].start.ms();
        for &nxt_idx in &all_non_comment[i + 1..] {
            let nxt_start = file.events[nxt_idx].start.ms();
            if nxt_start > cur_start {
                next_start_of.insert(cur_idx, nxt_start);
                break;
            }
        }
    }

    // Step 1: Per-line duration fixes (short extend clamped to next_start - min_gap, long trim).
    for &idx in &target_indices {
        if file.events[idx].comment {
            continue;
        }
        let start = file.events[idx].start.ms();
        let end = file.events[idx].end.ms();
        let dur = end - start;

        if config.fix_short_durations && dur < min_dur {
            let mut target_end = start.saturating_add(min_dur);
            if let Some(&next_start) = next_start_of.get(&idx) {
                let limit = next_start.saturating_sub(if config.fix_short_gaps {
                    min_gap
                } else {
                    0
                });
                if limit > start {
                    target_end = target_end.min(limit);
                } else {
                    target_end = end;
                }
            }
            if target_end > end {
                file.events[idx].end = Time::new(target_end);
                report.short_durations_extended += 1;
            }
        } else if config.fix_long_durations && dur > max_dur {
            file.events[idx].end = Time::new(start.saturating_add(max_dur));
            report.long_durations_trimmed += 1;
        }
    }

    // Step 2: Neighbor timing fixes (trim overlaps preserving equal-start lines, enforce min_gap).
    if config.fix_overlaps || config.fix_short_gaps {
        for i in 0..all_non_comment.len().saturating_sub(1) {
            let cur_idx = all_non_comment[i];
            let nxt_idx = all_non_comment[i + 1];
            let cur_start = file.events[cur_idx].start.ms();
            let mut cur_end = file.events[cur_idx].end.ms();
            let nxt_start = file.events[nxt_idx].start.ms();

            if config.fix_overlaps && cur_end > nxt_start {
                if nxt_start > cur_start && in_target(cur_idx) {
                    file.events[cur_idx].end = Time::new(nxt_start);
                    cur_end = file.events[cur_idx].end.ms();
                    report.overlaps_trimmed += 1;
                }
            }

            let gap = nxt_start - cur_end;
            if config.fix_short_gaps && gap >= 0 && gap < min_gap {
                let new_end = nxt_start - min_gap;
                if new_end > cur_start && in_target(cur_idx) {
                    file.events[cur_idx].end = Time::new(new_end);
                    report.short_gaps_fixed += 1;
                }
            }
        }
    }

    report.changed_timing = report.overlaps_trimmed > 0
        || report.short_gaps_fixed > 0
        || report.short_durations_extended > 0
        || report.long_durations_trimmed > 0;

    // Step 3: Strip trailing whitespace (ASCII + U+3000).
    if config.strip_trailing_whitespace {
        for &idx in &target_indices {
            if file.events[idx].comment {
                continue;
            }
            if config.remove_empty && is_ass_whitespace_only(&file.events[idx]) {
                continue;
            }
            let trimmed = strip_trailing_ass_whitespace(&file.events[idx].text);
            if trimmed.len() != file.events[idx].text.len() {
                file.events[idx].text = trimmed.to_string();
                report.trailing_whitespace_stripped += 1;
            }
        }
    }
    report.changed_text = report.trailing_whitespace_stripped > 0;

    // Step 4: Remove empty / whitespace-only lines.
    if config.remove_empty {
        let mut to_delete = BTreeSet::new();
        for &idx in &target_indices {
            if !file.events[idx].comment && is_ass_whitespace_only(&file.events[idx]) {
                to_delete.insert(idx);
            }
        }

        if !to_delete.is_empty() {
            report.empty_lines_removed = to_delete.len();
            report.changed_rows = true;

            let mut idx = 0usize;
            file.events.retain(|_| {
                let keep = !to_delete.contains(&idx);
                idx += 1;
                keep
            });

            if file.events.is_empty() {
                file.events.push(AssDialogue::new());
            }
            file.reindex_rows();
        }
    }

    report
}

/// Run Fix Common Subtitle Errors through [`SubsController`] and [`SelectionController`],
/// committing timing, text, and row-removal changes as separate undo steps exactly like upstream.
pub fn fix_common_errors_controller(
    subs: &mut SubsController,
    selection: &mut SelectionController,
    config: &FixCommonErrorsConfig,
) -> FixCommonErrorsReport {
    let sel_snapshot = selection.selected_indices.clone();

    // Run timing fixes first
    let timing_cfg = FixCommonErrorsConfig {
        remove_empty: false,
        strip_trailing_whitespace: false,
        ..config.clone()
    };
    let mut report = fix_common_errors(subs.file_mut(), Some(&sel_snapshot), &timing_cfg);
    if report.changed_timing {
        subs.commit("fix common errors (timing)", CommitType::DIAG_TIME, None);
    }

    // Run text trimming next (skipping lines slated for empty removal)
    if config.strip_trailing_whitespace {
        let text_cfg = FixCommonErrorsConfig {
            fix_overlaps: false,
            fix_short_gaps: false,
            fix_short_durations: false,
            fix_long_durations: false,
            remove_empty: config.remove_empty,
            strip_trailing_whitespace: true,
            ..config.clone()
        };
        // Only trim without deleting yet
        let all_rows = !text_cfg.selection_only;
        let mut trimmed_count = 0usize;
        for idx in 0..subs.file().events.len() {
            if !all_rows && !sel_snapshot.contains(&idx) {
                continue;
            }
            if subs.file().events[idx].comment {
                continue;
            }
            if config.remove_empty && is_ass_whitespace_only(&subs.file().events[idx]) {
                continue;
            }
            let trimmed = strip_trailing_ass_whitespace(&subs.file().events[idx].text);
            if trimmed.len() != subs.file().events[idx].text.len() {
                let owned = trimmed.to_string();
                subs.file_mut().events[idx].text = owned;
                trimmed_count += 1;
            }
        }
        report.trailing_whitespace_stripped = trimmed_count;
        report.changed_text = trimmed_count > 0;
        if report.changed_text {
            subs.commit("fix common errors (text)", CommitType::DIAG_TEXT, None);
        }
    }

    // Run empty line removal last, safely remapping selection indices
    if config.remove_empty {
        let all_rows = !config.selection_only;
        let mut to_delete = BTreeSet::new();
        for (idx, line) in subs.file().events.iter().enumerate() {
            if !all_rows && !sel_snapshot.contains(&idx) {
                continue;
            }
            if !line.comment && is_ass_whitespace_only(line) {
                to_delete.insert(idx);
            }
        }
        if !to_delete.is_empty() {
            report.empty_lines_removed = to_delete.len();
            report.changed_rows = true;

            let old_active = selection.active_line_idx;
            let mut new_sel = BTreeSet::new();
            let mut new_active = None;
            let mut new_idx = 0usize;
            for old_idx in 0..subs.file().events.len() {
                if to_delete.contains(&old_idx) {
                    continue;
                }
                if selection.selected_indices.contains(&old_idx) {
                    new_sel.insert(new_idx);
                }
                if old_active == Some(old_idx) {
                    new_active = Some(new_idx);
                }
                new_idx += 1;
            }

            let mut idx = 0usize;
            subs.file_mut().events.retain(|_| {
                let keep = !to_delete.contains(&idx);
                idx += 1;
                keep
            });
            if subs.file().events.is_empty() {
                subs.file_mut().events.push(AssDialogue::new());
            }
            subs.file_mut().reindex_rows();

            if new_active.is_none() {
                new_active = new_sel.iter().next().copied().or(Some(0));
            }
            if new_sel.is_empty() {
                if let Some(a) = new_active {
                    new_sel.insert(a);
                }
            }

            subs.commit(
                "fix common errors (remove empty)",
                CommitType::DIAG_ADDREM,
                None,
            );
            selection.set_selection(new_sel, new_active);
        }
    }

    report
}
