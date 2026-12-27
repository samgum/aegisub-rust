//! `aegisub-tools`: Complete SGMY Fork v3.5.1 and standard Aegisub subtitle tools crate.
//!
//! Cross-platform across Windows, macOS, Linux, and Android (`aarch64-linux-android`):
//! - [`fix_errors`]: Fix Common Subtitle Errors (duration, overlap, gap, trailing space, empty lines)
//! - [`stitch`]: Stitch Timings (ms & frame-boundary snapping + 50-entry JSON history)
//! - [`overlap`]: Check Style Overlaps (exact, same-start, same-end, crossing + first 8 pairs)
//! - [`cleanup`]: Subtitle Text Cleanup (plain-block CJK punctuation & spaces) & Check Paired Punctuation
//! - [`chinese`]: Pure-Rust offline Simplified <-> Traditional Chinese conversion (1,300+ chars + phrases)
//! - [`furigana`]: Japanese Furigana Annotation (`{sgmy-furigana}` ruby layout, persistence, optional SudachiPy)
//! - [`lyric_scroll`]: Music Lyrics Scroll Generator (cubic-out `\move` transitions, bilingual matching, preview)
//! - [`lrc_workbench`]: LRC / TTML Workbench utilities (diagnostics, repair, translation aligner, linear transform, split, cleanup, case)
//! - [`timing_processor`]: Timing Post-Processor (lead-in/out, adjacent bias snapping, keyframe snapping)
//! - [`spellchecker`]: Pure-Rust Hunspell `.dic`/`.aff` spellchecker with Damerau-Levenshtein suggestions
//! - [`control_bridge`]: Local `127.0.0.1` Bearer-auth HTTP REST server (`GET /health` + all 15 `/api/*` endpoints)

pub mod chinese;
pub mod cleanup;
pub mod control_bridge;
pub mod fix_errors;
pub mod furigana;
pub mod lrc_workbench;
pub mod lyric_scroll;
pub mod overlap;
pub mod spellchecker;
pub mod stitch;
pub mod timing_processor;

use thiserror::Error;

/// Unified error type for `aegisub-tools`.
#[derive(Debug, Error)]
pub enum ToolError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("Core error: {0}")]
    Core(#[from] aegisub_core::Error),

    #[error("ASS error: {0}")]
    Ass(#[from] aegisub_ass::Error),

    #[error("Subtitle format error: {0}")]
    Format(#[from] aegisub_formats::Error),

    #[error("Invalid timing: {0}")]
    InvalidTiming(String),

    #[error("External tool error: {0}")]
    ExternalTool(String),

    #[error("Control bridge error: {0}")]
    ControlBridge(String),

    #[error("Unsupported operation: {0}")]
    Unsupported(String),
}

/// Convenience `Result` alias using [`ToolError`].
pub type Result<T> = std::result::Result<T, ToolError>;

// Top-level re-exports
pub use chinese::{
    conversion_table_sizes, convert_chinese_str, convert_chinese_subtitles, ChineseConvertConfig,
    ChineseConvertDirection, ChineseConvertReport,
};
pub use cleanup::{
    check_paired_punctuation, check_pairs_in_text, cleanup_subtitle_text, PairCheckConfig,
    PairCheckReport, PairIssue, PairIssueKind, TextCleanupConfig, TextCleanupReport,
};
pub use control_bridge::{
    generate_random_token, has_unbalanced_braces, run_qa_check, BridgeAiConfig,
    ControlBridgeConfig, ControlBridgeHandler, ControlBridgeInfo, ControlBridgeServer,
    DefaultBridgeState, QaCheckConfig, QaIssue, BRIDGE_VERSION, MAX_BRIDGE_BODY_BYTES,
};
pub use fix_errors::{
    fix_common_errors, fix_common_errors_controller, is_ass_whitespace_only,
    strip_trailing_ass_whitespace, FixCommonErrorsConfig, FixCommonErrorsReport,
};
pub use furigana::{
    apply_furigana_annotations, autofill_readings_sudachipy, convert_kana,
    extract_kanji_occurrences, extract_kanji_terms, hiragana_to_katakana, is_cjk_ideograph,
    katakana_to_hiragana, split_ass_visual_lines, strip_existing_furigana, FuriganaConfig,
    FuriganaPosition, FuriganaReadingsStore, FuriganaReport, KanaMode, FURIGANA_MARKER,
};
pub use lrc_workbench::{
    apply_untimed_translation, clean_genius_section_tags, format_lrc_ms, is_credit_line_text,
    is_genius_section_marker_line, is_lrc_metadata_tag_line, linear_time_transform,
    parse_lrc_ts_ms, remove_blank_lines, repair_lrc_syntax, scan_lrc_timing_issues,
    split_bilingual_lrc, strip_lrc_and_word_tags, timestamp_safe_case_convert, word_to_line_lrc,
    BilingualSplitMode, CaseMode, LrcTimingIssue, LrcTimingIssueKind, TranslationApplyMode,
};
pub use lyric_scroll::{
    build_lyric_scroll_preview, ease_out_cubic, generate_lyric_scroll, normalize_ass_color,
    LyricScrollAlignment, LyricScrollConfig, LyricScrollLanguageMode, LyricScrollPreviewSnapshot,
    LyricScrollReport, LyricScrollResolutionPreset, LyricScrollScope, LyricScrollSourceAction,
    DEFAULT_ACTIVE_PRIMARY_FONT, DEFAULT_ACTIVE_SECONDARY_FONT, DEFAULT_INACTIVE_PRIMARY_FONT,
    DEFAULT_INACTIVE_SECONDARY_FONT, LYRIC_SCROLL_GENERATED, LYRIC_SCROLL_MARKER,
    LYRIC_SCROLL_SOURCE,
};
pub use overlap::{
    check_style_overlaps, StyleOverlapEntry, StyleOverlapReport, MAX_CROSSING_EXAMPLES,
};
pub use spellchecker::{
    damerau_levenshtein, HunspellDictSpellchecker, SpellCheckOptions, Spellchecker, SpellingError,
};
pub use stitch::{
    load_stitch_history, record_stitch_history, save_stitch_history, stitch_timings, StitchAnchor,
    StitchConfig, StitchHistoryEntry, StitchReport, MAX_STITCH_HISTORY_ENTRIES,
};
pub use timing_processor::{
    run_timing_post_processor, TimingPostProcessorConfig, TimingPostProcessorReport,
};

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use aegisub_ass::{AssDialogue, AssFile, SelectionController, SubsController};
    use aegisub_core::{Framerate, Time};
    use aegisub_video::{DummyVideoProvider, VideoController};
    use parking_lot::Mutex;
    use serde_json::{json, Value};

    use super::*;

    fn make_line(start_ms: i32, end_ms: i32, style: &str, text: &str) -> AssDialogue {
        let mut d = AssDialogue::new();
        d.start = Time::new(start_ms);
        d.end = Time::new(end_ms);
        d.style = style.to_string();
        d.text = text.to_string();
        d
    }

    fn make_file(lines: Vec<AssDialogue>) -> AssFile {
        let mut f = AssFile::new();
        f.load_default_with_resolution(false, Some((1920, 1080)));
        f.events = lines;
        f.reindex_rows();
        f
    }

    // ========================================================================
    // 1. Fix Common Subtitle Errors
    // ========================================================================

    #[test]
    fn fix_common_errors_order_clamping_equal_start_and_whitespace_preservation() {
        let mut drawing = make_line(5000, 6000, "Default", r"{\p1}m 0 0 l 10 10{\p0}");
        drawing.row = 3;
        let mut tmpl = make_line(6000, 7000, "Default", "   ");
        tmpl.effect = "template line".to_string();

        let mut file = make_file(vec![
            // Short line (300ms) whose extension to 1000ms must clamp to next_start(800) - min_gap(100) = 700
            make_line(0, 300, "Default", "Short   \u{3000}"),
            // Equal-start bilingual pair: must NOT collapse into zero duration
            make_line(800, 2500, "Default", "Line A"),
            make_line(800, 2200, "Default", "Line B"),
            // Overlapping into next line + overly long
            make_line(2000, 12000, "Default", "Long line"),
            // Whitespace-only ASS line (hard space + \N + ideographic space) -> removed
            make_line(13000, 14000, "Default", "{\\i1} \\h\\N\u{3000}"),
            drawing,
            tmpl,
        ]);

        assert!(is_ass_whitespace_only(&file.events[4]));
        assert!(!is_ass_whitespace_only(&file.events[5])); // DRAWING preserved
        assert!(!is_ass_whitespace_only(&file.events[6])); // template effect preserved

        let cfg = FixCommonErrorsConfig {
            fix_overlaps: true,
            fix_short_gaps: true,
            fix_short_durations: true,
            fix_long_durations: true,
            remove_empty: true,
            strip_trailing_whitespace: true,
            min_gap_ms: 100,
            min_duration_ms: 1000,
            max_duration_ms: 5000,
            selection_only: false,
        };
        let rep = fix_common_errors(&mut file, None, &cfg);

        assert_eq!(rep.short_durations_extended, 1);
        assert_eq!(file.events[0].end.ms(), 700);
        assert_eq!(file.events[0].text, "Short");
        // Equal-start line 1 preserved (end > 800)
        assert_eq!(file.events[1].start.ms(), 800);
        assert_eq!(file.events[1].end.ms(), 2500);
        // Line 2 overlapped line 3 (start=2000), trimmed to 2000 then min_gap 100 -> 1900
        assert_eq!(file.events[2].end.ms(), 1900);
        assert!(rep.overlaps_trimmed >= 1);
        assert!(rep.long_durations_trimmed >= 1);
        assert_eq!(rep.empty_lines_removed, 1);
        assert_eq!(rep.trailing_whitespace_stripped, 2);
        assert_eq!(file.events.len(), 6);

        // Removing ALL lines inserts one blank dialogue line
        let mut all_empty = make_file(vec![make_line(0, 1000, "Default", "  \t  ")]);
        let r2 = fix_common_errors(&mut all_empty, None, &cfg);
        assert_eq!(r2.empty_lines_removed, 1);
        assert_eq!(all_empty.events.len(), 1);
    }

    // ========================================================================
    // 2. Stitch Timings + History JSON
    // ========================================================================

    #[test]
    fn stitch_timings_ms_frames_and_history_cap() {
        // Millisecond mode: PrevEnd and NextStart
        let mut f1 = make_file(vec![
            make_line(0, 1000, "Default", "A"),
            make_line(1300, 2500, "Default", "B"),
            make_line(4000, 5000, "Default", "C"), // gap 1500 > 500 -> untouched
        ]);
        let r1 = stitch_timings(
            &mut f1,
            None,
            None,
            &StitchConfig {
                anchor: StitchAnchor::PrevEnd,
                use_frames: false,
                selection_only: false,
                max_gap_ms: 500,
            },
        );
        assert_eq!(r1.changed, 1);
        assert_eq!(f1.events[1].start.ms(), 1000);
        assert_eq!(f1.events[2].start.ms(), 4000);

        let mut f2 = make_file(vec![
            make_line(0, 1000, "Default", "A"),
            make_line(1300, 2500, "Default", "B"),
        ]);
        let r2 = stitch_timings(
            &mut f2,
            None,
            None,
            &StitchConfig {
                anchor: StitchAnchor::NextStart,
                use_frames: false,
                selection_only: false,
                max_gap_ms: 500,
            },
        );
        assert_eq!(r2.changed, 1);
        assert_eq!(f2.events[0].end.ms(), 1300);

        // Frame mode (25 fps = 40 ms/frame)
        let fps = Framerate::from_fps(25.0).unwrap();
        let mut f3 = make_file(vec![
            make_line(0, 1000, "Default", "A"),
            make_line(1200, 2000, "Default", "B"),
        ]);
        let r3 = stitch_timings(
            &mut f3,
            None,
            Some(&fps),
            &StitchConfig {
                anchor: StitchAnchor::PrevEnd,
                use_frames: true,
                selection_only: false,
                max_gap_ms: 500,
            },
        );
        assert_eq!(r3.changed, 1);
        assert!(f3.events[1].start.ms() < 1200);

        // History JSON capped at 50 entries
        let dir = tempfile::tempdir().unwrap();
        let hist_path = dir.path().join("stitch_timings_history.json");
        for i in 0..55 {
            let entry = StitchHistoryEntry::from_run(
                format!("ep{i}.ass"),
                &StitchConfig::default(),
                i,
            );
            record_stitch_history(&hist_path, entry).unwrap();
        }
        let loaded = load_stitch_history(&hist_path).unwrap();
        assert_eq!(loaded.len(), MAX_STITCH_HISTORY_ENTRIES);
        assert_eq!(loaded[0].filename, "ep54.ass");
        assert!(loaded[0].display_summary().contains("ep54.ass"));
    }

    // ========================================================================
    // 3. Check Style Overlaps
    // ========================================================================

    #[test]
    fn check_style_overlaps_counts_and_first_8_pairs() {
        let mut events = vec![
            make_line(1000, 3000, "Main", "A"),
            make_line(1000, 3000, "Main", "B"), // exact + same_start + same_end + crossing
            make_line(3000, 4000, "Main", "C"), // touching endpoint -> NOT crossing
            make_line(1500, 3500, "Other", "D"), // different style -> independent
        ];
        let mut comment = make_line(1000, 3000, "Main", "Comment ignored");
        comment.comment = true;
        events.push(comment);

        let file = make_file(events);
        let rep = check_style_overlaps(&file);
        assert!(rep.any_issue());
        assert_eq!(rep.styles.len(), 2);

        let main = rep.styles.iter().find(|s| s.style == "Main").unwrap();
        assert_eq!(main.line_count, 3);
        assert_eq!(main.exact_pairs, 1);
        assert_eq!(main.same_start_pairs, 1);
        assert_eq!(main.same_end_pairs, 1);
        assert_eq!(main.crossing_pairs, 1);
        assert_eq!(main.first_crossing_pairs, vec![(1, 2)]);

        // Verify cap at 8 crossing example pairs
        let many: Vec<AssDialogue> = (0..10)
            .map(|i| make_line(1000 + i * 10, 5000, "Crowded", "X"))
            .collect();
        let crowded = check_style_overlaps(&make_file(many));
        assert_eq!(crowded.styles[0].first_crossing_pairs.len(), 8);
        assert!(crowded.format_text().contains("First crossing row pairs"));
    }

    // ========================================================================
    // 4. Subtitle Text Cleanup & Check Paired Punctuation
    // ========================================================================

    #[test]
    fn text_cleanup_plain_only_smart_period_across_tags_and_spaces() {
        let mut file = make_file(vec![
            make_line(
                0,
                2000,
                "Default",
                r"{\fn宋体，不改}你好，世界。{\i1}继续。{\i0}“测试”  双空格。",
            ),
            make_line(2000, 4000, "Default", "结尾句号。」"),
        ]);

        let rep = cleanup_subtitle_text(
            &mut file,
            None,
            &TextCleanupConfig {
                replace_commas: true,
                clean_periods: true,
                replace_quotes: true,
                check_double_spaces: true,
                fix_double_spaces: true,
                selection_only: false,
            },
        );

        assert_eq!(rep.checked_lines, 2);
        assert_eq!(rep.changed_lines, 2);
        assert_eq!(rep.comma_replacements, 1);
        assert_eq!(rep.periods_spaced, 2); // first `。` before `{\i1}继续` + `。` before `{\i0}“测试”`
        assert_eq!(rep.periods_removed, 2); // trailing `。` on line 1 + `。` before `」` on line 2
        assert_eq!(rep.quote_replacements, 2);
        assert_eq!(rep.double_space_runs_fixed, 1);
        // Override block comma untouched!
        assert!(file.events[0].text.starts_with(r"{\fn宋体，不改}"));
        assert_eq!(
            file.events[0].text,
            r#"{\fn宋体，不改}你好 世界 {\i1}继续 {\i0}"测试" 双空格"#
        );
        assert_eq!(file.events[1].text, "结尾句号」");
    }

    #[test]
    fn paired_punctuation_11_pairs_quotes_and_apostrophes() {
        // Valid contractions & nested pairs should have 0 issues
        assert!(check_pairs_in_text("Don't worry, it’s (fine) 【ok】《书》「台词」").is_empty());

        // Unclosed Chinese quote and unexpected closing bracket report UTF-8 char indices
        let iss = check_pairs_in_text("你好（世界】");
        assert_eq!(iss.len(), 2);
        assert_eq!(
            iss[0],
            PairIssueKind::UnexpectedClosing {
                token: "】".to_string(),
                char_index: 6,
            }
        );
        assert_eq!(
            iss[1],
            PairIssueKind::UnclosedOpening {
                token: "（".to_string(),
                char_index: 3,
            }
        );

        // Unpaired ASCII double & single quotes (non-apostrophe)
        let q_iss = check_pairs_in_text("\"Hello 'world");
        assert!(q_iss.contains(&PairIssueKind::UnpairedAsciiDoubleQuote));
        assert!(q_iss.contains(&PairIssueKind::UnpairedAsciiSingleQuote));

        let file = make_file(vec![make_line(0, 1000, "Default", r"{\i1}Unclosed (paren")]);
        let rep = check_paired_punctuation(&file, None, &PairCheckConfig::default());
        assert_eq!(rep.issue_lines, 1);
        assert_eq!(rep.issues[0].row, 1);
    }

    // ========================================================================
    // 5. Chinese Simplified / Traditional Conversion
    // ========================================================================

    #[test]
    fn chinese_conversion_table_integrity_phrases_and_tag_safety() {
        let (s2t_cnt, t2s_cnt) = conversion_table_sizes();
        assert!(s2t_cnt >= 1000, "expected >=1000 S2T chars, got {s2t_cnt}");
        assert!(t2s_cnt >= 1000, "expected >=1000 T2S chars, got {t2s_cnt}");

        // Context-aware 1-to-many phrase disambiguation
        assert_eq!(
            convert_chinese_str("我发现她的头发很干净，以后去皇后家里吃面条", ChineseConvertDirection::ToTraditional),
            "我發現她的頭髮很乾淨，以後去皇后家裡吃麵條"
        );
        assert_eq!(
            convert_chinese_str("請檢查歷史日曆並恢復複雜系統", ChineseConvertDirection::ToSimplified),
            "请检查历史日历并恢复复杂系统"
        );

        // Strictly plain blocks only — override tags untouched!
        let mut file = make_file(vec![make_line(
            0,
            2000,
            "Default",
            r"{\fn黑体\pos(100,200)}简体中文字幕转换测试",
        )]);
        let rep = convert_chinese_subtitles(
            &mut file,
            None,
            &ChineseConvertConfig {
                direction: ChineseConvertDirection::ToTraditional,
                selection_only: false,
                style_filter: None,
            },
        );
        assert_eq!(rep.changed_lines, 1);
        assert_eq!(rep.plain_blocks_changed, 1);
        assert!(file.events[0].text.starts_with(r"{\fn黑体\pos(100,200)}"));
        assert!(file.events[0].text.contains("簡體中文字幕轉換測試"));
    }

    // ========================================================================
    // 6. Japanese Furigana Annotation
    // ========================================================================

    #[test]
    fn furigana_kana_extract_store_json_and_apply() {
        assert_eq!(hiragana_to_katakana("にほんご"), "ニホンゴ");
        assert_eq!(katakana_to_hiragana("ニホンゴ"), "にほんご");
        assert_eq!(
            extract_kanji_terms(r"{\i1}日本語の漢字と日本語"),
            vec!["日本語".to_string(), "漢字".to_string()]
        );

        let mut store = FuriganaReadingsStore::parse_text("1#1 日本語=にほんご\n漢字=かんじ\n");
        assert_eq!(store.lookup(1, 1, "日本語"), Some("にほんご"));
        assert_eq!(store.lookup(2, 1, "漢字"), Some("かんじ"));

        let dir = tempfile::tempdir().unwrap();
        let json_path = dir.path().join("furigana_readings.json");
        store.save_json(&json_path).unwrap();
        let loaded = FuriganaReadingsStore::load_json(&json_path).unwrap();
        assert_eq!(loaded, store);

        let mut file = make_file(vec![make_line(0, 3000, "Default", "日本語と漢字")]);
        let rep = apply_furigana_annotations(
            &mut file,
            None,
            &store,
            &FuriganaConfig {
                position: FuriganaPosition::Above,
                kana_mode: KanaMode::Hiragana,
                ..Default::default()
            },
        );
        assert_eq!(rep.annotated_lines, 1);
        assert_eq!(rep.changed_lines, 1);
        assert!(file.events[0].text.starts_with(FURIGANA_MARKER));
        assert!(file.events[0].text.contains(r"\alpha&HFF&"));
        assert!(file.events[0].text.contains("にほんご"));
        assert!(file.events[0].text.contains("かんじ"));
        assert!(file.events[0].text.ends_with(r"\N日本語と漢字"));

        // Re-applying with Below replaces cleanly without duplicating markers
        let rep2 = apply_furigana_annotations(
            &mut file,
            None,
            &store,
            &FuriganaConfig {
                position: FuriganaPosition::Below,
                kana_mode: KanaMode::Katakana,
                ..Default::default()
            },
        );
        assert_eq!(rep2.annotated_lines, 1);
        assert!(file.events[0].text.starts_with("日本語と漢字\\N{sgmy-furigana}"));
        assert!(file.events[0].text.contains("ニホンゴ"));
    }

    // ========================================================================
    // 7. Music Lyrics Scroll Generator
    // ========================================================================

    #[test]
    fn lyric_scroll_bilingual_cubic_out_clear_previous_and_preview() {
        let mut file = make_file(vec![
            make_line(1000, 3500, "中文", "第一句歌词"),
            make_line(1050, 3450, "英文", "First lyric line"),
            make_line(4000, 7000, "中文", "第二句歌词"),
            make_line(4000, 7000, "英文", "Second lyric line"),
            make_line(7500, 10000, "中文", "第三句歌词"),
            make_line(7550, 9950, "英文", "Third lyric line"),
        ]);

        let cfg = LyricScrollConfig {
            scope: LyricScrollScope::All,
            source_action: LyricScrollSourceAction::CommentHide,
            language_mode: LyricScrollLanguageMode::Bilingual,
            resolution_preset: LyricScrollResolutionPreset::Fhd1080p,
            visible_lines: 2,
            transition_ms: 450,
            animate: true,
            clear_previous: true,
            ..Default::default()
        };

        let preview = build_lyric_scroll_preview(&file, None, &cfg);
        assert_eq!(preview.target_width, 1920);
        assert_eq!(preview.target_height, 1080);
        assert_eq!(preview.active_text, "第一句歌词");

        let rep = generate_lyric_scroll(&mut file, None, &cfg);
        assert_eq!(rep.primary_style, "中文");
        assert_eq!(rep.secondary_style, "英文");
        assert_eq!(rep.lyric_rows, 3);
        assert!(rep.generated_lines > 10);
        assert_eq!(file.get_resolution(), (1920, 1080));
        assert!(file.get_style("ScrollCurrent").is_some());
        assert!(file.get_style("ScrollDim").is_some());
        assert!(file.events.iter().any(|e| e.text.contains(r"\move(")));
        assert!(file.events.iter().any(|e| e.text.contains("First lyric line")));
        assert!(file.events.iter().any(|e| e.comment && e.effect == LYRIC_SCROLL_SOURCE));

        // Regenerating clears previous generated lines cleanly
        let rep2 = generate_lyric_scroll(&mut file, None, &cfg);
        assert_eq!(rep2.removed_previous, rep.generated_lines);
        assert_eq!(rep2.generated_lines, rep.generated_lines);
        assert!((ease_out_cubic(0.5) - 0.875).abs() < 1e-9);
    }

    // ========================================================================
    // 8. LRC / TTML Workbench (ALL 8 utilities)
    // ========================================================================

    #[test]
    fn lrc_workbench_all_8_utilities() {
        // 1. scan_lrc_timing_issues
        let buggy = "[00:10.00]Line 1\n[00:10.00]Dup\n[00:08.00]Regress\n[00:12.00]<00:13.00>A<00:12.50>B\n[00:bad]oops\n[unclosed\n";
        let issues = scan_lrc_timing_issues(buggy);
        assert!(issues.iter().any(|i| i.kind == LrcTimingIssueKind::DuplicateTimestamp));
        assert!(issues.iter().any(|i| i.kind == LrcTimingIssueKind::TimestampRegression));
        assert!(issues.iter().any(|i| i.kind == LrcTimingIssueKind::WordTimestampRegression));
        assert!(issues.iter().any(|i| i.kind == LrcTimingIssueKind::InvalidTimestamp));
        assert!(issues.iter().any(|i| i.kind == LrcTimingIssueKind::UnclosedBracket));

        // 2. repair_lrc_syntax
        let (repaired, fixed) = repair_lrc_syntax("[0:5,25]Hello\n[00:12:50]World");
        assert_eq!(fixed, 2);
        assert_eq!(repaired, "[00:05.25]Hello\n[00:12.50]World");

        // 3. apply_untimed_translation (with smart_align + preserve_credits)
        let base = "[ti:Song]\n[00:01.00]作词: Alice\n[00:05.00]Hello\n[00:10.00]World";
        let trans = "[Chorus]\n\n你好\n世界";
        let (dual, matched) = apply_untimed_translation(
            base,
            trans,
            TranslationApplyMode::DualTrack,
            "%orig / %trans",
            true,
            true,
        );
        assert_eq!(matched, 2);
        assert!(dual.contains("[00:01.00]作词: Alice\n[00:05.00]Hello\n[00:05.00]你好"));

        // 4. linear_time_transform
        let (shifted, cnt) =
            linear_time_transform("[00:02.00]A\n[00:10.00]<00:10.00>B", 1.0, 500, 5000, false);
        assert_eq!(cnt, 2); // 00:02.00 below 5000ms threshold untouched; both 00:10.00 shifted
        assert_eq!(shifted, "[00:02.00]A\n[00:10.50]<00:10.50>B");

        // 5. split_bilingual_lrc
        let (split, sc) = split_bilingual_lrc(
            "[00:05.00]Hello / 你好",
            " / ",
            BilingualSplitMode::DualLines,
        );
        assert_eq!(sc, 1);
        assert_eq!(split, "[00:05.00]Hello\n[00:05.00]你好");

        // 6. word_to_line_lrc
        assert_eq!(
            word_to_line_lrc("[00:01.00]<00:01.00>Hel<00:01.50>lo<00:02.00>"),
            "[00:01.00]Hello"
        );

        // 7. clean_genius_section_tags
        let (cleaned, rem) =
            clean_genius_section_tags("[Verse 1]\n[00:01.00]Hello\n【副歌】\n[00:05.00]World");
        assert_eq!(rem, 2);
        assert_eq!(cleaned, "[00:01.00]Hello\n[00:05.00]World");

        // 8a. remove_blank_lines
        let (noblank, brem) = remove_blank_lines("A\n\n  \nB");
        assert_eq!(brem, 2);
        assert_eq!(noblank, "A\nB");

        // 8b. timestamp_safe_case_convert
        assert_eq!(
            timestamp_safe_case_convert("[00:01.00]<00:01.00>hello WORLD. next!", CaseMode::Sentence),
            "[00:01.00]<00:01.00>Hello world. Next!"
        );
        assert_eq!(
            timestamp_safe_case_convert("[00:01.00]hello world-again", CaseMode::Title),
            "[00:01.00]Hello World-Again"
        );
        assert_eq!(
            timestamp_safe_case_convert("[ti:KEEP ME]\n[00:01.00]LOUD", CaseMode::Lower),
            "[ti:KEEP ME]\n[00:01.00]loud"
        );
    }

    // ========================================================================
    // 9. Timing Post-Processor
    // ========================================================================

    #[test]
    fn timing_post_processor_lead_adjacent_and_keyframes() {
        let fps = Framerate::from_fps(25.0).unwrap(); // 40ms per frame
        let keyframes = vec![0, 25, 100]; // 0ms, 1000ms, 4000ms

        let mut file = make_file(vec![
            make_line(1080, 2000, "Default", "Line 1"), // starts 80ms after kf 25 (1000ms)
            make_line(2200, 3920, "Default", "Line 2"), // gap=200ms <= 300ms, ends 80ms before kf 100
            make_line(1000, 2000, "Ignored", "Other style"),
        ]);

        let mut styles = BTreeSet::new();
        styles.insert("Default".to_string());

        let rep = run_timing_post_processor(
            &mut file,
            None,
            &keyframes,
            Some(&fps),
            Some(200),
            &TimingPostProcessorConfig {
                styles: Some(styles),
                selection_only: false,
                enable_lead_in: true,
                lead_in_ms: 40,
                enable_lead_out: true,
                lead_out_ms: 40,
                enable_adjacent: true,
                adjacent_gap_ms: 300,
                adjacent_overlap_ms: 50,
                adjacent_bias: 0.5,
                enable_keyframes: true,
                key_start_before_ms: 150,
                key_start_after_ms: 150,
                key_end_before_ms: 150,
                key_end_after_ms: 150,
            },
        )
        .unwrap();

        assert_eq!(rep.processed_lines, 2);
        assert_eq!(rep.changed_lines, 2);
        // Line 1 & 2 snapped continuous between them
        assert_eq!(file.events[0].end.ms(), file.events[1].start.ms());
        // Ignored style untouched
        assert_eq!(file.events[2].start.ms(), 1000);
        assert_eq!(file.events[2].end.ms(), 2000);

        // Negative duration aborts with ToolError::InvalidTiming
        let mut bad = make_file(vec![make_line(3000, 1000, "Default", "Invalid")]);
        assert!(run_timing_post_processor(
            &mut bad,
            None,
            &[],
            None,
            None,
            &TimingPostProcessorConfig::default()
        )
        .is_err());
    }

    // ========================================================================
    // 10. Pure-Rust Hunspell Spellchecker
    // ========================================================================

    #[test]
    fn hunspell_spellchecker_aff_expansion_user_dict_and_suggestions() {
        let dic = "5\nwalk/SG\nhappy/U\nLondon\nhello\nin\n";
        let aff = "\
SFX S Y 1
SFX S 0 s .
SFX G Y 1
SFX G 0 ing .
PFX U Y 1
PFX U 0 un .
";
        let mut sc = HunspellDictSpellchecker::from_dic_and_aff_str(dic, Some(aff));
        assert!(sc.check_word("walk"));
        assert!(sc.check_word("walks"));
        assert!(sc.check_word("walking"));
        assert!(sc.check_word("unhappy"));
        assert!(sc.check_word("London"));
        assert!(sc.check_word("London's"));
        assert!(!sc.check_word("helo"));

        let suggs = sc.get_suggestions("helo");
        assert!(suggs.contains(&"hello".to_string()));
        assert_eq!(
            damerau_levenshtein(&['h', 'e', 'l', 'o'], &['h', 'e', 'l', 'l', 'o']),
            1
        );

        // User add/remove persistence
        let dir = tempfile::tempdir().unwrap();
        let udict = dir.path().join("user.dic");
        assert!(sc.can_add_word("Aegisub"));
        sc.add_word("Aegisub");
        assert!(sc.check_word("Aegisub"));
        sc.remove_word("hello");
        assert!(!sc.check_word("hello"));
        sc.save_user_dict(&udict).unwrap();

        let mut sc2 = HunspellDictSpellchecker::from_dic_and_aff_str(dic, Some(aff));
        sc2.load_user_dict(&udict).unwrap();
        assert!(sc2.check_word("Aegisub"));
        assert!(!sc2.check_word("hello"));

        // Dialogue checking with skip_comments & skip_uppercase
        let mut comment = make_line(0, 1000, "Default", "badword");
        comment.comment = true;
        let file = make_file(vec![
            comment,
            make_line(0, 2000, "Default", r"{\i1}NASA walkz in London"),
        ]);
        let errs = sc.check_file(
            &file,
            &SpellCheckOptions {
                skip_comments: true,
                skip_uppercase: true,
            },
        );
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].word, "walkz");
        assert!(errs[0].suggestions.contains(&"walks".to_string()));
    }

    // ========================================================================
    // 11. QA Check & Live Loopback Control Bridge HTTP REST Server
    // ========================================================================

    fn http_request(
        port: u16,
        method: &str,
        path: &str,
        auth: Option<&str>,
        body: Option<&str>,
    ) -> (u16, Value) {
        use std::io::{Read, Write};
        use std::net::TcpStream;

        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect bridge");
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let payload = body.unwrap_or("");
        let mut req = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Length: {}\r\n",
            payload.len()
        );
        if !payload.is_empty() {
            req.push_str("Content-Type: application/json\r\n");
        }
        if let Some(tok) = auth {
            req.push_str(&format!("Authorization: Bearer {tok}\r\n"));
        }
        req.push_str("\r\n");
        req.push_str(payload);
        stream.write_all(req.as_bytes()).unwrap();
        stream.flush().unwrap();

        let mut resp = String::new();
        stream.read_to_string(&mut resp).unwrap();
        let (head, body_str) = resp.split_once("\r\n\r\n").expect("valid HTTP response");
        let status: u16 = head
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        let json: Value = serde_json::from_str(body_str.trim()).expect("valid JSON body");
        (status, json)
    }

    #[test]
    fn qa_check_detects_all_issue_kinds() {
        let file = make_file(vec![
            make_line(0, 200, "Default", "Too fast and too short text here"),
            make_line(100, 1000, "Default", "   "), // overlaps row 1 + empty_text
            make_line(2000, 12000, "Default", r"{\i1Unbalanced brace"),
            make_line(15000, 14000, "Default", "Negative dur"),
        ]);
        let issues = run_qa_check(&file, &QaCheckConfig::default());
        let kinds: BTreeSet<&str> = issues.iter().map(|i| i.kind.as_str()).collect();
        assert!(kinds.contains("too_short"));
        assert!(kinds.contains("high_cps"));
        assert!(kinds.contains("empty_text"));
        assert!(kinds.contains("overlap"));
        assert!(kinds.contains("too_long"));
        assert!(kinds.contains("unbalanced_tags"));
        assert!(kinds.contains("invalid_duration"));
    }

    #[test]
    fn control_bridge_live_loopback_http_lifecycle() {
        let dir = tempfile::tempdir().unwrap();
        let info_path = dir.path().join("control_bridge.json");

        let mut subs = SubsController::default();
        subs.file_mut().events[0].start = Time::new(1000);
        subs.file_mut().events[0].end = Time::new(3000);
        subs.file_mut().events[0].text = "Initial line".to_string();
        subs.commit("init", aegisub_ass::CommitType::DIAG_FULL, None);

        // Attach a dummy video provider for /api/video/seek and /api/video/capture
        let dummy = DummyVideoProvider::from_uri("?dummy:25:100:64:48:20:40:60:").unwrap();
        let mut vc = VideoController::new();
        vc.attach_provider(Arc::new(dummy));

        let state = Arc::new(DefaultBridgeState::new(
            Arc::new(Mutex::new(subs)),
            Arc::new(Mutex::new(SelectionController::new())),
            Arc::new(Mutex::new(Some(vc))),
        ));

        let mut server = ControlBridgeServer::start(
            ControlBridgeConfig {
                preferred_port: 0,
                info_file_path: Some(info_path.clone()),
            },
            state,
        )
        .unwrap();

        let port = server.port();
        let token = server.token().to_string();
        assert_eq!(token.len(), 32);
        assert!(info_path.exists());

        // 1. GET /health succeeds without auth
        let (st, health) = http_request(port, "GET", "/health", None, None);
        assert_eq!(st, 200);
        assert_eq!(health["ok"], json!(true));
        assert_eq!(health["auth_required"], json!(true));

        // 2. Missing / wrong Bearer token rejected with 401
        let (st_unauth, _) = http_request(port, "POST", "/api/status", None, Some("{}"));
        assert_eq!(st_unauth, 401);
        let (st_wrong, _) =
            http_request(port, "POST", "/api/status", Some("deadbeef"), Some("{}"));
        assert_eq!(st_wrong, 401);

        // 3. POST /api/status with valid token
        let (st_ok, status_json) =
            http_request(port, "POST", "/api/status", Some(&token), Some("{}"));
        assert_eq!(st_ok, 200);
        assert_eq!(status_json["ok"], json!(true));
        assert_eq!(status_json["line_count"], json!(1));
        assert_eq!(status_json["video_loaded"], json!(true));

        // 4. POST /api/lines/batch_edit (insert + update + shift)
        let batch_body = json!({
            "commit_message": "test batch",
            "ops": [
                { "op": "update", "row": 1, "text": "Updated line" },
                { "op": "insert", "start_ms": 3500, "end_ms": 3700, "text": "Too short" },
                { "op": "shift", "row": 1, "delta_ms": 200 }
            ]
        })
        .to_string();
        let (st_be, be_json) = http_request(
            port,
            "POST",
            "/api/lines/batch_edit",
            Some(&token),
            Some(&batch_body),
        );
        assert_eq!(st_be, 200);
        assert_eq!(be_json["updated"], json!(1));
        assert_eq!(be_json["inserted"], json!(1));
        assert_eq!(be_json["shifted"], json!(1));
        assert_eq!(be_json["line_count"], json!(2));

        // 5. POST /api/lines/list
        let (st_list, list_json) = http_request(
            port,
            "POST",
            "/api/lines/list",
            Some(&token),
            Some(r#"{"from":1,"to":10}"#),
        );
        assert_eq!(st_list, 200);
        assert_eq!(list_json["lines"][0]["text"], json!("Updated line"));
        assert_eq!(list_json["lines"][0]["start_ms"], json!(1200));

        // 6. POST /api/qa/check detects the 200ms short line we inserted
        let (st_qa, qa_json) =
            http_request(port, "POST", "/api/qa/check", Some(&token), Some("{}"));
        assert_eq!(st_qa, 200);
        assert!(qa_json["issue_count"].as_u64().unwrap() >= 1);

        // 7. POST /api/styles/upsert & /api/styles/list & /api/script_info/set
        let (st_su, _) = http_request(
            port,
            "POST",
            "/api/styles/upsert",
            Some(&token),
            Some(r#"{"name":"Karaoke","fontsize":60,"bold":true}"#),
        );
        assert_eq!(st_su, 200);
        let (st_sl, sl_json) =
            http_request(port, "POST", "/api/styles/list", Some(&token), Some("{}"));
        assert_eq!(st_sl, 200);
        assert_eq!(sl_json["styles"].as_array().unwrap().len(), 2);

        let (st_si, _) = http_request(
            port,
            "POST",
            "/api/script_info/set",
            Some(&token),
            Some(r#"{"Title":"Bridge Test"}"#),
        );
        assert_eq!(st_si, 200);

        // 8. POST /api/video/seek & /api/video/capture
        let (st_vs, vs_json) = http_request(
            port,
            "POST",
            "/api/video/seek",
            Some(&token),
            Some(r#"{"frame":10}"#),
        );
        assert_eq!(st_vs, 200);
        assert_eq!(vs_json["frame"], json!(10));

        let cap_path = dir.path().join("cap.png");
        let cap_body = json!({
            "output_path": cap_path.to_string_lossy(),
            "raw": true
        })
        .to_string();
        let (st_vc, vc_json) = http_request(
            port,
            "POST",
            "/api/video/capture",
            Some(&token),
            Some(&cap_body),
        );
        assert_eq!(st_vc, 200);
        assert_eq!(vc_json["width"], json!(64));
        assert!(cap_path.exists());

        // 9. POST /api/file/save & /api/file/open
        let saved_ass = dir.path().join("saved.ass");
        let save_body = json!({ "path": saved_ass.to_string_lossy() }).to_string();
        let (st_fs, _) = http_request(
            port,
            "POST",
            "/api/file/save",
            Some(&token),
            Some(&save_body),
        );
        assert_eq!(st_fs, 200);
        assert!(saved_ass.exists());

        // 10. POST /api/undo and /api/redo
        let (st_u1, _) = http_request(port, "POST", "/api/undo", Some(&token), Some("{}"));
        assert_eq!(st_u1, 200);
        let (st_u2, _) = http_request(port, "POST", "/api/undo", Some(&token), Some("{}"));
        assert_eq!(st_u2, 200);
        let (st_u3, u3_json) = http_request(port, "POST", "/api/undo", Some(&token), Some("{}"));
        assert_eq!(st_u3, 200);
        assert_eq!(u3_json["line_count"], json!(1));

        let (st_r1, r1_json) = http_request(port, "POST", "/api/redo", Some(&token), Some("{}"));
        assert_eq!(st_r1, 200);
        assert_eq!(r1_json["line_count"], json!(2));

        // 11. Clean shutdown removes PID-owned discovery file
        server.stop();
        assert!(!server.is_running());
        assert!(!info_path.exists());
    }
}
