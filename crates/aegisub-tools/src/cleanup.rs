//! Subtitle Text Cleanup and Check Paired Punctuation tools.
//!
//! Faithful port of `DialogTextCleaner` and `DialogPairCheck` in upstream
//! `src/dialog_timing_tools.cpp`.

use std::collections::BTreeSet;

use aegisub_ass::{AssDialogueBlock, AssFile};
use serde::{Deserialize, Serialize};

// ============================================================================
// Subtitle Text Cleanup
// ============================================================================

/// Configuration for [`cleanup_subtitle_text`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextCleanupConfig {
    /// Replace fullwidth Chinese commas `，` with ASCII space `" "`.
    pub replace_commas: bool,
    /// Remove trailing/closing `。` and turn mid-sentence `。` into `" "` (inspecting across tags).
    pub clean_periods: bool,
    /// Replace Chinese curly double quotes `“` / `”` with ASCII `"`.
    pub replace_quotes: bool,
    /// Detect runs of 2+ consecutive ASCII spaces.
    pub check_double_spaces: bool,
    /// Collapse runs of 2+ consecutive ASCII spaces into a single space (requires `check_double_spaces`).
    pub fix_double_spaces: bool,
    /// Restrict cleanup to selected lines only.
    pub selection_only: bool,
}

impl Default for TextCleanupConfig {
    fn default() -> Self {
        Self {
            replace_commas: true,
            clean_periods: true,
            replace_quotes: true,
            check_double_spaces: true,
            fix_double_spaces: false,
            selection_only: false,
        }
    }
}

/// Statistics returned by [`cleanup_subtitle_text`].
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextCleanupReport {
    pub checked_lines: usize,
    pub changed_lines: usize,

    pub comma_lines: usize,
    pub comma_replacements: usize,

    pub period_removed_lines: usize,
    pub period_spaced_lines: usize,
    pub periods_removed: usize,
    pub periods_spaced: usize,

    pub quote_lines: usize,
    pub quote_replacements: usize,

    pub double_space_lines: usize,
    pub double_space_runs: usize,
    pub double_space_fixed_lines: usize,
    pub double_space_runs_fixed: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FollowingText {
    None,
    StartsWithSpace,
    StartsWithoutSpace,
}

fn following_plain_text(blocks: &[AssDialogueBlock], block_index: usize) -> FollowingText {
    for block in &blocks[block_index + 1..] {
        if let AssDialogueBlock::Plain(text) = block {
            if !text.is_empty() {
                return if text.starts_with(' ') {
                    FollowingText::StartsWithSpace
                } else {
                    FollowingText::StartsWithoutSpace
                };
            }
        }
    }
    FollowingText::None
}

fn replace_all_counted(text: &mut String, from: &str, to: &str) -> usize {
    if from.is_empty() || !text.contains(from) {
        return 0;
    }
    let count = text.matches(from).count();
    *text = text.replace(from, to);
    count
}

fn is_non_word_boundary(text: &str, next: usize, following: FollowingText) -> bool {
    if next >= text.len() {
        return following != FollowingText::StartsWithoutSpace;
    }
    let rest = &text[next..];
    let bytes = rest.as_bytes();
    let c = bytes[0];
    if matches!(c, b' ' | b'\t' | b'"' | b'\'' | b')' | b']') {
        return true;
    }
    if c == b'\\' && bytes.len() >= 2 && matches!(bytes[1], b'N' | b'n' | b'h') {
        return true;
    }
    const CLOSERS: &[&str] = &["。", "”", "’", "」", "』", "）", "》", "〉", "】"];
    CLOSERS.iter().any(|closer| rest.starts_with(closer))
}

fn clean_fullwidth_periods(text: &mut String, following: FollowingText) -> (usize, usize) {
    const PERIOD: &str = "。";
    let mut removed = 0usize;
    let mut spaced = 0usize;

    let mut pos = 0usize;
    while let Some(rel) = text[pos..].find(PERIOD) {
        let idx = pos + rel;
        let next = idx + PERIOD.len();
        if !is_non_word_boundary(text, next, following) {
            text.replace_range(idx..next, " ");
            spaced += 1;
            pos = idx + 1;
        } else {
            text.replace_range(idx..next, "");
            removed += 1;
            pos = idx;
        }
    }

    (removed, spaced)
}

fn count_double_space_runs(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut runs = 0usize;
    let mut i = 0usize;
    while i + 1 < bytes.len() {
        if bytes[i] == b' ' && bytes[i + 1] == b' ' {
            runs += 1;
            while i + 1 < bytes.len() && bytes[i + 1] == b' ' {
                i += 1;
            }
        }
        i += 1;
    }
    runs
}

fn collapse_double_space_runs(text: &mut String) -> usize {
    let mut runs = 0usize;
    let mut out = String::with_capacity(text.len());
    let mut prev_space = false;
    let mut in_run = false;

    for ch in text.chars() {
        if ch == ' ' {
            if prev_space {
                if !in_run {
                    runs += 1;
                    in_run = true;
                }
                continue;
            }
            prev_space = true;
            in_run = false;
            out.push(' ');
        } else {
            prev_space = false;
            in_run = false;
            out.push(ch);
        }
    }

    if runs > 0 {
        *text = out;
    }
    runs
}

/// Perform subtitle text cleanup strictly on `AssDialogueBlock::Plain` blocks of non-comment lines.
pub fn cleanup_subtitle_text(
    file: &mut AssFile,
    selection: Option<&BTreeSet<usize>>,
    config: &TextCleanupConfig,
) -> TextCleanupReport {
    let mut stats = TextCleanupReport::default();
    let do_fix_double_spaces = config.check_double_spaces && config.fix_double_spaces;

    if !config.replace_commas
        && !config.clean_periods
        && !config.replace_quotes
        && !config.check_double_spaces
    {
        return stats;
    }

    for (idx, line) in file.events.iter_mut().enumerate() {
        if line.comment {
            continue;
        }
        if config.selection_only && !selection.is_some_and(|sel| sel.contains(&idx)) {
            continue;
        }

        stats.checked_lines += 1;

        let mut blocks = line.parse_tags();
        let mut line_changed = false;
        let mut line_has_commas = false;
        let mut line_removed_periods = false;
        let mut line_spaced_periods = false;
        let mut line_has_quotes = false;
        let mut line_has_double_spaces = false;
        let mut line_fixed_double_spaces = false;

        let block_len = blocks.len();
        for block_idx in 0..block_len {
            let following = following_plain_text(&blocks, block_idx);
            let AssDialogueBlock::Plain(ref mut text) = blocks[block_idx] else {
                continue;
            };

            if config.replace_commas {
                let count = replace_all_counted(text, "，", " ");
                if count > 0 {
                    stats.comma_replacements += count;
                    line_has_commas = true;
                    line_changed = true;
                }
            }

            if config.clean_periods {
                let (removed, spaced) = clean_fullwidth_periods(text, following);
                if removed > 0 || spaced > 0 {
                    stats.periods_removed += removed;
                    stats.periods_spaced += spaced;
                    line_removed_periods |= removed > 0;
                    line_spaced_periods |= spaced > 0;
                    line_changed = true;
                }
            }

            if config.replace_quotes {
                let mut count = replace_all_counted(text, "“", "\"");
                count += replace_all_counted(text, "”", "\"");
                if count > 0 {
                    stats.quote_replacements += count;
                    line_has_quotes = true;
                    line_changed = true;
                }
            }

            if config.check_double_spaces {
                let runs = count_double_space_runs(text);
                if runs > 0 {
                    stats.double_space_runs += runs;
                    line_has_double_spaces = true;

                    if do_fix_double_spaces {
                        let fixed = collapse_double_space_runs(text);
                        stats.double_space_runs_fixed += fixed;
                        line_fixed_double_spaces |= fixed > 0;
                        line_changed |= fixed > 0;
                    }
                }
            }
        }

        if line_has_commas {
            stats.comma_lines += 1;
        }
        if line_removed_periods {
            stats.period_removed_lines += 1;
        }
        if line_spaced_periods {
            stats.period_spaced_lines += 1;
        }
        if line_has_quotes {
            stats.quote_lines += 1;
        }
        if line_has_double_spaces {
            stats.double_space_lines += 1;
        }
        if line_fixed_double_spaces {
            stats.double_space_fixed_lines += 1;
        }

        if line_changed {
            line.update_text(&blocks);
            stats.changed_lines += 1;
        }
    }

    stats
}

// ============================================================================
// Check Paired Punctuation
// ============================================================================

/// Configuration for [`check_paired_punctuation`].
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairCheckConfig {
    /// Restrict check to selected lines only.
    pub selection_only: bool,
    /// Optional style name filter (exact match, matching upstream).
    pub style_filter: Option<String>,
}

/// Specific kind of paired punctuation anomaly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PairIssueKind {
    UnexpectedClosing { token: String, char_index: usize },
    UnclosedOpening { token: String, char_index: usize },
    UnpairedAsciiDoubleQuote,
    UnpairedAsciiSingleQuote,
}

impl PairIssueKind {
    /// Format a human-readable diagnostic message matching upstream.
    pub fn format_message(&self) -> String {
        match self {
            Self::UnexpectedClosing { token, char_index } => {
                format!("Unexpected closing {token} at character {char_index}")
            }
            Self::UnclosedOpening { token, char_index } => {
                format!("Unclosed {token} at character {char_index}")
            }
            Self::UnpairedAsciiDoubleQuote => "Unpaired ASCII double quote".to_string(),
            Self::UnpairedAsciiSingleQuote => "Unpaired ASCII single quote".to_string(),
        }
    }
}

/// A single paired punctuation issue detected on a dialogue line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairIssue {
    /// 1-based row number in `AssFile::events`.
    pub row: usize,
    /// Stable dialogue ID.
    pub line_id: i32,
    pub kind: PairIssueKind,
    pub message: String,
}

/// Complete report returned by [`check_paired_punctuation`].
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairCheckReport {
    pub checked_lines: usize,
    pub issue_lines: usize,
    pub issues: Vec<PairIssue>,
}

struct PairToken {
    open: &'static str,
    close: &'static str,
}

/// Exact 11 paired punctuation tokens from upstream `dialog_timing_tools.cpp`.
const PAIR_TOKENS: &[PairToken] = &[
    PairToken { open: "(", close: ")" },
    PairToken { open: "[", close: "]" },
    PairToken { open: "{", close: "}" },
    PairToken { open: "（", close: "）" },
    PairToken { open: "【", close: "】" },
    PairToken { open: "《", close: "》" },
    PairToken { open: "〈", close: "〉" },
    PairToken { open: "「", close: "」" },
    PairToken { open: "『", close: "』" },
    PairToken { open: "“", close: "”" },
    PairToken { open: "‘", close: "’" },
];

const CHINESE_SINGLE_QUOTE_IDX: usize = 10;

fn is_word_apostrophe(bytes: &[u8], offset: usize, token_len: usize) -> bool {
    offset > 0
        && offset + token_len < bytes.len()
        && bytes[offset - 1].is_ascii_alphanumeric()
        && bytes[offset + token_len].is_ascii_alphanumeric()
}

/// Check paired punctuation in a plain (stripped) text string.
///
/// Tracks 11 paired bracket/quote tokens with nesting stack, ASCII `"` and `'` parity,
/// and apostrophe awareness between ASCII alphanumerics for both `'` and `’`.
/// Character indices are 1-based UTF-8 codepoint indices.
pub fn check_pairs_in_text(text: &str) -> Vec<PairIssueKind> {
    let mut stack: Vec<usize> = Vec::new();
    let mut positions: Vec<usize> = Vec::new();
    let mut ascii_double_quote_open = false;
    let mut ascii_single_quote_open = false;
    let mut issues = Vec::new();

    let bytes = text.as_bytes();
    let mut pos = 0usize;
    let mut char_index = 1usize;

    while pos < bytes.len() {
        let rest = &text[pos..];

        if bytes[pos] == b'"' {
            ascii_double_quote_open = !ascii_double_quote_open;
            pos += 1;
            char_index += 1;
            continue;
        }
        if bytes[pos] == b'\'' {
            if !is_word_apostrophe(bytes, pos, 1) {
                ascii_single_quote_open = !ascii_single_quote_open;
            }
            pos += 1;
            char_index += 1;
            continue;
        }
        // Right single curly quote `’` (U+2019, 3 bytes) used as an English apostrophe
        if rest.starts_with("’")
            && is_word_apostrophe(bytes, pos, "’".len())
            && stack.last().copied() != Some(CHINESE_SINGLE_QUOTE_IDX)
        {
            pos += "’".len();
            char_index += 1;
            continue;
        }

        let mut matched = false;
        for (i, tok) in PAIR_TOKENS.iter().enumerate() {
            if rest.starts_with(tok.open) {
                stack.push(i);
                positions.push(char_index);
                pos += tok.open.len();
                char_index += 1;
                matched = true;
                break;
            }
            if rest.starts_with(tok.close) {
                if stack.last().copied() != Some(i) {
                    issues.push(PairIssueKind::UnexpectedClosing {
                        token: tok.close.to_string(),
                        char_index,
                    });
                } else {
                    stack.pop();
                    positions.pop();
                }
                pos += tok.close.len();
                char_index += 1;
                matched = true;
                break;
            }
        }

        if !matched {
            let ch_len = rest.chars().next().map(char::len_utf8).unwrap_or(1);
            pos += ch_len;
            char_index += 1;
        }
    }

    for (pair_idx, open_pos) in stack.into_iter().zip(positions) {
        issues.push(PairIssueKind::UnclosedOpening {
            token: PAIR_TOKENS[pair_idx].open.to_string(),
            char_index: open_pos,
        });
    }
    if ascii_double_quote_open {
        issues.push(PairIssueKind::UnpairedAsciiDoubleQuote);
    }
    if ascii_single_quote_open {
        issues.push(PairIssueKind::UnpairedAsciiSingleQuote);
    }

    issues
}

/// Check paired punctuation across non-comment dialogue lines of `file` (on stripped plain text).
pub fn check_paired_punctuation(
    file: &AssFile,
    selection: Option<&BTreeSet<usize>>,
    config: &PairCheckConfig,
) -> PairCheckReport {
    let mut report = PairCheckReport::default();

    for (idx, line) in file.events.iter().enumerate() {
        if line.comment {
            continue;
        }
        if config.selection_only && !selection.is_some_and(|sel| sel.contains(&idx)) {
            continue;
        }
        if let Some(ref style) = config.style_filter {
            if !style.is_empty() && line.style != *style {
                continue;
            }
        }

        report.checked_lines += 1;
        let stripped = line.get_stripped_text();
        let line_issues = check_pairs_in_text(&stripped);
        if !line_issues.is_empty() {
            report.issue_lines += 1;
            for kind in line_issues {
                let message = kind.format_message();
                report.issues.push(PairIssue {
                    row: idx + 1,
                    line_id: line.id,
                    kind,
                    message,
                });
            }
        }
    }

    report
}
