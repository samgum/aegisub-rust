//! Pure-Rust Chinese Simplified <-> Traditional conversion tool.
//!
//! The upstream dialog uses ICU Simplified-Traditional and Traditional-Simplified.
//! Both directions below use the bundled ICU 67.1 data without an ICU runtime.
//!
//! Operates strictly on [`AssDialogueBlock::Plain`] blocks so ASS override tags,
//! comments, and vector drawings are never corrupted.

use std::collections::{BTreeSet, HashMap};

use aegisub_ass::{AssDialogueBlock, AssFile};
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};

/// Direction of Chinese script conversion.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ChineseConvertDirection {
    /// Traditional Chinese -> Simplified Chinese.
    #[default]
    ToSimplified,
    /// Simplified Chinese -> Traditional Chinese.
    ToTraditional,
}

/// Configuration for [`convert_chinese_subtitles`].
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChineseConvertConfig {
    pub direction: ChineseConvertDirection,
    /// Restrict conversion to selected dialogue lines only.
    pub selection_only: bool,
    /// Optional exact style name filter.
    pub style_filter: Option<String>,
}

/// Summary report returned by [`convert_chinese_subtitles`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChineseConvertReport {
    pub checked_lines: usize,
    pub changed_lines: usize,
    pub plain_blocks_changed: usize,
}

/// Exact ICU 67.1 file referenced by both directions of the C++ tool.
/// Only the rule grammar present in this pinned CLDR transform is supported.
const RULES: &str = include_str!("../../../assets/icu/Hans_Hant.txt");

#[derive(Debug)]
struct Rule {
    text: &'static str,
    replacement: &'static str,
    before: &'static str,
    after: &'static str,
}

impl Rule {
    // Context is not consumed. As in ICU, antecedents see already converted text,
    // while following characters come from the original unprocessed input.
    fn matches(&self, input: &str, output: &str) -> bool {
        let Some(rest) = input.strip_prefix(self.text) else {
            return false;
        };
        (self.before.is_empty()
            || output
                .chars()
                .next_back()
                .is_some_and(|c| self.before.contains(c)))
            && (self.after.is_empty()
                || rest.chars().next().is_some_and(|c| self.after.contains(c)))
    }
}

#[derive(Default)]
struct DirectionTable {
    entries: HashMap<char, Vec<Rule>>,
    single_chars: usize,
}

impl DirectionTable {
    fn insert(&mut self, source: &'static str, replacement: &'static str, digits: &'static str) {
        fn context(expr: &'static str, digits: &'static str) -> &'static str {
            match expr.trim() {
                "$SCDigit" => digits,
                s => s.trim_start_matches('[').trim_end_matches(']'),
            }
        }

        let (before, key) = source.split_once('{').unwrap_or(("", source));
        let (key, after) = key.split_once('}').unwrap_or((key, ""));
        let text = key.trim();
        let first = text.chars().next().expect("ICU conversion key");
        if before.is_empty() && after.is_empty() && text.len() == first.len_utf8() {
            self.single_chars += 1;
        }
        // Preserve file order, including identity rules that mask later
        // single-character conversions. Sorting by length breaks context.
        self.entries.entry(first).or_default().push(Rule {
            text,
            replacement: replacement.trim(),
            before: context(before, digits),
            after: context(after, digits),
        });
    }
}

#[derive(Default)]
struct Tables {
    forward: DirectionTable,
    reverse: DirectionTable,
}

static TABLES: Lazy<Tables> = Lazy::new(|| {
    let mut tables = Tables::default();
    let mut digits = "";
    for line in RULES.trim_start_matches('\u{feff}').lines() {
        let rule = line
            .split('#')
            .next()
            .unwrap_or_default()
            .trim()
            .trim_end_matches(';')
            .trim();
        if rule.is_empty() {
            continue;
        }
        if let Some((variable, value)) = rule.split_once('=') {
            if variable.trim() == "$SCDigit" {
                digits = value.trim().trim_start_matches('[').trim_end_matches(']');
            }
        } else if let Some((sc, tc)) = rule.split_once('↔') {
            tables.forward.insert(sc, tc, digits);
            tables.reverse.insert(tc, sc, digits);
        } else if let Some((sc, tc)) = rule.split_once('→') {
            tables.forward.insert(sc, tc, digits);
        } else if let Some((sc, tc)) = rule.split_once('←') {
            tables.reverse.insert(tc, sc, digits);
        } else {
            panic!("Unrecognized rule in bundled ICU Hans_Hant.txt: {rule}");
        }
    }
    tables
});

/// Numbers of unconditional single-character rules, including identity guards.
pub fn conversion_table_sizes() -> (usize, usize) {
    (TABLES.forward.single_chars, TABLES.reverse.single_chars)
}

/// Convert one plain text segment using the same rule order in both directions.
pub fn convert_chinese_str(mut text: &str, direction: ChineseConvertDirection) -> String {
    let table = match direction {
        ChineseConvertDirection::ToTraditional => &TABLES.forward,
        ChineseConvertDirection::ToSimplified => &TABLES.reverse,
    };
    let mut out = String::with_capacity(text.len());
    while let Some(ch) = text.chars().next() {
        let matched = table
            .entries
            .get(&ch)
            .and_then(|candidates| candidates.iter().find(|rule| rule.matches(text, &out)));
        if let Some(rule) = matched {
            out.push_str(rule.replacement);
            text = &text[rule.text.len()..];
        } else {
            out.push(ch);
            text = &text[ch.len_utf8()..];
        }
    }
    out
}

/// Convert Chinese text in an [`AssFile`] strictly inside [`AssDialogueBlock::Plain`] blocks.
///
/// Override tags (`{...}`), comments, and vector drawings are left untouched.
pub fn convert_chinese_subtitles(
    file: &mut AssFile,
    selection: Option<&BTreeSet<usize>>,
    config: &ChineseConvertConfig,
) -> ChineseConvertReport {
    let mut report = ChineseConvertReport::default();

    for (idx, line) in file.events.iter_mut().enumerate() {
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
        let mut out = String::with_capacity(line.text.len());
        for block in line.parse_tags() {
            match block {
                AssDialogueBlock::Plain(text) => {
                    let converted = convert_chinese_str(&text, config.direction);
                    if converted != text {
                        report.plain_blocks_changed += 1;
                    }
                    out.push_str(&converted);
                }
                // Serializing parsed parameters can normalize whitespace,
                // leading zeros, and unknown tags. Preserve the raw payload.
                AssDialogueBlock::Override(tags) => {
                    out.push('{');
                    out.push_str(&tags.text);
                    out.push('}');
                }
                AssDialogueBlock::Comment(text) | AssDialogueBlock::Drawing { text, .. } => {
                    out.push_str(&text);
                }
            }
        }

        if out != line.text {
            line.text = out;
            report.changed_lines += 1;
        }
    }

    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use aegisub_ass::AssDialogue;
    use ChineseConvertDirection::{ToSimplified, ToTraditional};

    #[test]
    fn covers_all_icu67_literal_mappings_and_contexts() {
        assert_eq!(conversion_table_sizes(), (2659, 2976));
        for (direction, table, literals, contexts) in [
            (ToTraditional, &TABLES.forward, 3596, 7),
            (ToSimplified, &TABLES.reverse, 3952, 0),
        ] {
            let mut stats = (0, 0);
            for rule in table.entries.values().flatten() {
                if rule.before.is_empty() && rule.after.is_empty() {
                    assert_eq!(
                        convert_chinese_str(rule.text, direction),
                        rule.replacement,
                        "{rule:?}"
                    );
                    stats.0 += 1;
                } else {
                    stats.1 += 1;
                }
            }
            assert_eq!(stats, (literals, contexts));
        }
    }

    #[test]
    fn mixed_dialogue_matches_icu_reference_in_both_directions() {
        let corpus = include_str!("../tests/icu67-chinese.tsv");
        let mut count = 0;
        for line in corpus.lines() {
            let mut fields = line.split('\t');
            let direction = match fields.next().unwrap() {
                "s2t" => ToTraditional,
                "t2s" => ToSimplified,
                _ => panic!("unknown conversion direction"),
            };
            let input = fields.next().unwrap();
            let expected = fields.next().unwrap();
            assert_eq!(
                convert_chinese_str(input, direction),
                expected,
                "{direction:?} {input}"
            );
            count += 1;
        }
        assert_eq!(count, 80);
    }

    #[test]
    fn converts_selected_style_only_preserving_raw_ass_and_drawing_bytes() {
        let mut file = AssFile::new();
        let text =
            r"{\fn黑体\pos( 012 , 003 )}头发{简体注释}{\p1}m 0 0 l 2 2 头发{\p0}周一\N一出戏";
        for (style, comment) in [("歌", false), ("注", false), ("歌", true), ("歌", false)] {
            let mut line = AssDialogue::new();
            line.style = style.into();
            line.text = text.into();
            line.comment = comment;
            file.events.push(line);
        }
        let cfg = ChineseConvertConfig {
            direction: ToTraditional,
            selection_only: true,
            style_filter: Some("歌".into()),
        };
        let selection = BTreeSet::from([0, 1, 2]);
        let report = convert_chinese_subtitles(&mut file, Some(&selection), &cfg);
        assert_eq!(
            report,
            ChineseConvertReport {
                checked_lines: 1,
                changed_lines: 1,
                plain_blocks_changed: 2
            }
        );
        assert_eq!(
            file.events[0].text,
            r"{\fn黑体\pos( 012 , 003 )}頭髮{简体注释}{\p1}m 0 0 l 2 2 头发{\p0}週一\N一齣戲"
        );
        assert!(file.events[1..].iter().all(|line| line.text == text));
        assert_eq!(
            convert_chinese_subtitles(&mut file, None, &cfg),
            ChineseConvertReport::default()
        );
    }
}
