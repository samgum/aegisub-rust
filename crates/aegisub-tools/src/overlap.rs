//! Check Style Overlaps diagnostic tool.
//!
//! Faithful port of `BuildOverlapReport` in upstream `src/dialog_timing_tools.cpp`.
//! Groups non-comment lines by style, sorts by `(start, end, row)`, and counts
//! `exact`, `same_start`, `same_end`, and `crossing` overlap pairs plus the first 8
//! crossing 1-based row pairs.

use std::collections::{BTreeMap, BTreeSet};

use aegisub_ass::AssFile;
use serde::{Deserialize, Serialize};

/// Maximum number of example crossing row pairs recorded per style.
pub const MAX_CROSSING_EXAMPLES: usize = 8;

/// Overlap statistics for a single style.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StyleOverlapEntry {
    pub style: String,
    pub line_count: usize,
    pub exact_pairs: usize,
    pub same_start_pairs: usize,
    pub same_end_pairs: usize,
    pub crossing_pairs: usize,
    /// 1-based row numbers involved in exact same-time pairs.
    pub exact_lines: BTreeSet<usize>,
    /// 1-based row numbers involved in same-start pairs.
    pub same_start_lines: BTreeSet<usize>,
    /// 1-based row numbers involved in same-end pairs.
    pub same_end_lines: BTreeSet<usize>,
    /// 1-based row numbers involved in crossing overlap pairs.
    pub crossing_lines: BTreeSet<usize>,
    /// First up to 8 crossing 1-based row pairs `(row_a, row_b)`.
    pub first_crossing_pairs: Vec<(usize, usize)>,
}

impl StyleOverlapEntry {
    /// Returns `true` if any overlap or shared-boundary pair was detected for this style.
    pub fn has_issues(&self) -> bool {
        self.exact_pairs > 0
            || self.same_start_pairs > 0
            || self.same_end_pairs > 0
            || self.crossing_pairs > 0
    }
}

/// Complete report across all styles in an [`AssFile`].
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StyleOverlapReport {
    /// Per-style overlap breakdown ordered lexicographically by style name.
    pub styles: Vec<StyleOverlapEntry>,
}

impl StyleOverlapReport {
    /// Returns `true` if any style has at least one overlap or shared-boundary pair.
    pub fn any_issue(&self) -> bool {
        self.styles.iter().any(StyleOverlapEntry::has_issues)
    }

    /// Format a human-readable report matching upstream `BuildOverlapReport`.
    pub fn format_text(&self) -> String {
        let mut out = String::new();
        out.push_str("Style overlap check\n");
        out.push_str(
            "Comment lines are ignored. Counts are pairs within the same style; touching endpoints are not counted as crossing overlaps.\n\n",
        );

        for entry in &self.styles {
            out.push_str(&format!("[{}] {} lines\n", entry.style, entry.line_count));
            out.push_str(&format!(
                "  Exact same time pairs: {} (lines involved: {})\n",
                entry.exact_pairs,
                entry.exact_lines.len()
            ));
            out.push_str(&format!(
                "  Same start time pairs: {} (lines involved: {})\n",
                entry.same_start_pairs,
                entry.same_start_lines.len()
            ));
            out.push_str(&format!(
                "  Same end time pairs: {} (lines involved: {})\n",
                entry.same_end_pairs,
                entry.same_end_lines.len()
            ));
            out.push_str(&format!(
                "  Crossing overlap pairs: {} (lines involved: {})\n",
                entry.crossing_pairs,
                entry.crossing_lines.len()
            ));
            if !entry.first_crossing_pairs.is_empty() {
                let joined: Vec<String> = entry
                    .first_crossing_pairs
                    .iter()
                    .map(|(a, b)| format!("{a}-{b}"))
                    .collect();
                out.push_str(&format!(
                    "  First crossing row pairs: {}\n",
                    joined.join(", ")
                ));
            }
            out.push('\n');
        }

        if self.styles.is_empty() {
            out.push_str("No non-comment dialogue lines were found.");
        } else if !self.any_issue() {
            out.push_str("No same-style timing overlaps were found.");
        }
        out
    }
}

/// Analyze same-style timing overlaps across all non-comment lines of `file`.
pub fn check_style_overlaps(file: &AssFile) -> StyleOverlapReport {
    #[derive(Clone, Copy)]
    struct LineSpan {
        start: i32,
        end: i32,
        row_1based: usize,
    }

    let mut grouped: BTreeMap<String, Vec<LineSpan>> = BTreeMap::new();
    for (idx, line) in file.events.iter().enumerate() {
        if line.comment {
            continue;
        }
        grouped.entry(line.style.clone()).or_default().push(LineSpan {
            start: line.start.ms(),
            end: line.end.ms(),
            row_1based: idx + 1,
        });
    }

    let mut styles = Vec::with_capacity(grouped.len());
    for (style, mut lines) in grouped {
        lines.sort_by_key(|l| (l.start, l.end, l.row_1based));

        let mut entry = StyleOverlapEntry {
            style,
            line_count: lines.len(),
            ..Default::default()
        };

        for i in 0..lines.len() {
            let a = lines[i];
            for &b in &lines[i + 1..] {
                let exact = a.start == b.start && a.end == b.end;
                let same_start = a.start == b.start;
                let same_end = a.end == b.end;
                let crossing = a.start < b.end && b.start < a.end;

                if exact {
                    entry.exact_pairs += 1;
                    entry.exact_lines.insert(a.row_1based);
                    entry.exact_lines.insert(b.row_1based);
                }
                if same_start {
                    entry.same_start_pairs += 1;
                    entry.same_start_lines.insert(a.row_1based);
                    entry.same_start_lines.insert(b.row_1based);
                }
                if same_end {
                    entry.same_end_pairs += 1;
                    entry.same_end_lines.insert(a.row_1based);
                    entry.same_end_lines.insert(b.row_1based);
                }
                if crossing {
                    entry.crossing_pairs += 1;
                    entry.crossing_lines.insert(a.row_1based);
                    entry.crossing_lines.insert(b.row_1based);
                    if entry.first_crossing_pairs.len() < MAX_CROSSING_EXAMPLES {
                        entry.first_crossing_pairs.push((a.row_1based, b.row_1based));
                    }
                }
            }
        }

        styles.push(entry);
    }

    StyleOverlapReport { styles }
}
