//! `aegisub-formats`: All 12 subtitle format readers & writers plus pure-Rust Matroska EBML
//! subtitle extraction and EBU Tech 3264 STL binary serialization for `aegisub-rust`
//! (SGMY Fork v3.5.1).

pub mod ass;
pub mod common;
pub mod ebu3264;
pub mod encore;
pub mod lrc;
pub mod microdvd;
pub mod mkv;
pub mod srt;
pub mod ssa;
pub mod transtation;
pub mod ttml;
pub mod ttxt;
pub mod txt;

use thiserror::Error;

/// Unified error type for `aegisub-formats`.
#[derive(Debug, Error)]
pub enum Error {
    #[error("Core error: {0}")]
    Core(#[from] aegisub_core::Error),

    #[error("ASS error: {0}")]
    Ass(#[from] aegisub_ass::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("XML error: {0}")]
    Xml(#[from] quick_xml::Error),

    #[error("Unknown subtitle format: {0}")]
    UnknownFormat(String),

    #[error("Unsupported operation: {0}")]
    Unsupported(String),

    #[error("Subtitle parse error: {0}")]
    Parse(String),

    #[error("Matroska error: {0}")]
    Matroska(String),

    #[error("EBU STL conversion failed: {0}")]
    EbuConversionFailed(String),
}

/// Convenience `Result` alias using [`Error`].
pub type Result<T> = std::result::Result<T, Error>;

// Top-level re-exports
pub use ass::{write_ass_string, AssSubtitleFormat};
pub use common::{
    convert_newlines, default_can_save, has_extension, merge_identical, read_text_file,
    recombine_overlaps, strip_comments, strip_tags, write_text_file, FormatRegistry,
    SubtitleFormat,
};
pub use ebu3264::{
    write_ebu3264_bytes, Ebu3264SubtitleFormat, EbuDisplayStandard, EbuExportSettings,
    EbuLineWrappingMode, EbuTextEncoding, EbuTimecode, EbuTvStandard, EBU_GSI_SIZE, EBU_TTI_SIZE,
    EBU_TTI_TF_SIZE,
};
pub use encore::EncoreSubtitleFormat;
pub use lrc::{format_lrc_timestamp, parse_lrc_timestamp, LrcSubtitleFormat};
pub use microdvd::MicroDvdSubtitleFormat;
pub use mkv::{
    list_mkv_subtitle_tracks, list_mkv_subtitle_tracks_from_bytes, read_mkv_subtitles,
    read_mkv_subtitles_from_bytes, MkvSubtitleFormat, MkvSubtitleTrack,
    MAX_DECOMPRESSED_SUBTITLE_FRAME_BYTES, MAX_TOTAL_SUBTITLE_BYTES,
};
pub use srt::{convert_ass_tags_to_srt, SrtSubtitleFormat, SrtTagParser};
pub use ssa::{write_ssa_string, SsaSubtitleFormat};
pub use transtation::TranStationSubtitleFormat;
pub use ttml::{looks_like_ttml, parse_ttml_time, TtmlSubtitleFormat};
pub use ttxt::TtxtSubtitleFormat;
pub use txt::{TxtImportOptions, TxtSubtitleFormat};

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::path::Path;

    use aegisub_ass::{AssDialogue, AssFile, AssStyle};
    use aegisub_core::time::Time;
    use aegisub_core::vfr::Framerate;
    use flate2::write::ZlibEncoder;
    use flate2::Compression;

    use super::*;

    fn make_dialogue(start_ms: i32, end_ms: i32, text: &str) -> AssDialogue {
        let mut d = AssDialogue::new();
        d.start = Time::new(start_ms);
        d.end = Time::new(end_ms);
        d.text = text.to_string();
        d
    }

    // ========================================================================
    // 1. Common helpers & FormatRegistry tests
    // ========================================================================

    #[test]
    fn registry_order_and_dispatch() {
        let reg = FormatRegistry::new();
        let names: Vec<&str> = reg.formats().iter().map(|f| f.name()).collect();
        assert_eq!(
            names,
            vec![
                "Advanced SubStation Alpha",
                "EBU subtitling data exchange format (EBU tech 3264, 1991)",
                "LRC Lyrics",
                "Adobe Encore",
                "Matroska",
                "MicroDVD",
                "SubRip",
                "SubStation Alpha",
                "MPEG-4 Streaming Text",
                "Plain-Text",
                "TranStation",
                "TTML Timed Text",
            ]
        );

        assert_eq!(
            reg.get_reader(Path::new("movie.ass"), None).unwrap().name(),
            "Advanced SubStation Alpha"
        );
        assert_eq!(
            reg.get_reader(Path::new("movie.ssa"), None).unwrap().name(),
            "Advanced SubStation Alpha"
        );
        assert_eq!(
            reg.get_writer(Path::new("out.ssa")).unwrap().name(),
            "SubStation Alpha"
        );
        assert_eq!(
            reg.get_writer(Path::new("out.encore.txt")).unwrap().name(),
            "Adobe Encore"
        );
        assert_eq!(
            reg.get_writer(Path::new("out.transtation.txt"))
                .unwrap()
                .name(),
            "TranStation"
        );
        assert_eq!(
            reg.get_writer(Path::new("out.txt")).unwrap().name(),
            "Plain-Text"
        );
        assert_eq!(
            reg.get_writer(Path::new("out.stl")).unwrap().name(),
            "EBU subtitling data exchange format (EBU tech 3264, 1991)"
        );
        assert_eq!(
            reg.get_reader(Path::new("clip.mkv"), None).unwrap().name(),
            "Matroska"
        );
        assert!(reg.get_reader(Path::new("unknown.xyz"), None).is_err());
    }

    #[test]
    fn common_recombine_merge_strip_and_newlines() {
        let mut f = AssFile::new();
        f.load_default(false);
        let mut comment = make_dialogue(0, 1000, "ignored");
        comment.comment = true;
        f.events.push(comment);
        f.events.push(make_dialogue(1000, 4000, "A"));
        f.events.push(make_dialogue(2000, 3000, "B"));
        f.events.push(make_dialogue(4000, 5000, "A"));

        strip_comments(&mut f);
        assert_eq!(f.events.len(), 3);

        recombine_overlaps(&mut f);
        assert_eq!(f.events.len(), 4);
        assert_eq!((f.events[0].start.ms(), f.events[0].end.ms(), f.events[0].text.as_str()), (1000, 2000, "A"));
        assert_eq!((f.events[1].start.ms(), f.events[1].end.ms(), f.events[1].text.as_str()), (2000, 3000, "B\\NA"));
        assert_eq!((f.events[2].start.ms(), f.events[2].end.ms(), f.events[2].text.as_str()), (3000, 4000, "A"));
        assert_eq!((f.events[3].start.ms(), f.events[3].end.ms(), f.events[3].text.as_str()), (4000, 5000, "A"));

        merge_identical(&mut f);
        assert_eq!(f.events.len(), 3);
        assert_eq!((f.events[2].start.ms(), f.events[2].end.ms(), f.events[2].text.as_str()), (3000, 5000, "A"));

        f.events[1].text = "X\\N\\N\\nY\\hZ".into();
        convert_newlines(&mut f, "\n", true);
        assert_eq!(f.events[1].text, "X\nY Z");
    }

    // ========================================================================
    // 2. ASS & SSA tests
    // ========================================================================

    #[test]
    fn ass_save_vs_export_and_ui_state_and_extradata_codec() {
        let mut f = AssFile::new();
        f.load_default_with_resolution(false, Some((1920, 1080)));
        f.properties.video_file = "ep01.mkv".into();
        f.properties.active_row = 3;
        f.properties.scroll_position = 12;

        // Short ASCII value uses 'e'; heavily escaped control bytes use 'u'
        let id_e = f.add_extradata("plain", "hello");
        let id_u = f.add_extradata("bin", "\x01\x02\x03\x04\x05\x06\x07\x08\x09");
        let mut d = make_dialogue(1000, 3000, "Test");
        d.extradata_ids = vec![id_e, id_u];
        f.events.push(d);

        let full_ui = AssSubtitleFormat { save_ui_state: true }
            .write_string(&f, &Framerate::default())
            .unwrap();
        assert!(full_ui.contains("; https://sgmy.org/"));
        assert!(full_ui.contains("[Aegisub Project Garbage]"));
        assert!(full_ui.contains("Active Line: 3"));
        assert!(full_ui.contains("Scroll Position: 12"));
        assert!(full_ui.contains("[Aegisub Extradata]"));
        assert!(full_ui.contains("Data: 0,plain,ehello"));
        assert!(full_ui.contains("Data: 1,bin,u"));

        let no_ui = AssSubtitleFormat { save_ui_state: false }
            .write_string(&f, &Framerate::default())
            .unwrap();
        assert!(no_ui.contains("Video File: ep01.mkv"));
        assert!(!no_ui.contains("Active Line:"));
        assert!(!no_ui.contains("Scroll Position:"));

        let dir = tempfile::tempdir().unwrap();
        let export_path = dir.path().join("export.ass");
        AssSubtitleFormat::default()
            .export_file(&f, &export_path, &Framerate::default(), None)
            .unwrap();
        let exported = std::fs::read_to_string(&export_path).unwrap();
        assert!(!exported.contains("[Aegisub Project Garbage]"));
        assert!(!exported.contains("[Aegisub Extradata]"));

        // Round-trip read
        let mut parsed = AssFile::new();
        AssSubtitleFormat::default()
            .read_str(&mut parsed, &full_ui, &Framerate::default())
            .unwrap();
        assert_eq!(parsed.events.len(), 1);
        assert_eq!(parsed.extradata.len(), 2);
        assert_eq!(parsed.extradata[1].value, "\x01\x02\x03\x04\x05\x06\x07\x08\x09");
    }

    #[test]
    fn ssa_write_and_ass_read_roundtrip() {
        let mut f = AssFile::new();
        f.load_default(false);
        let mut s = AssStyle::default();
        s.name = "TopStyle".into();
        s.alignment = 8; // ASS 8 -> SSA 6
        s.bold = true;
        s.update_data();
        f.styles.push(s);

        let mut d = make_dialogue(500, 2500, "Hello SSA");
        d.style = "TopStyle".into();
        f.events.push(d);

        let ssa_text = SsaSubtitleFormat
            .write_string(&f, &Framerate::default())
            .unwrap();
        assert!(ssa_text.contains("ScriptType: v4.00\n"));
        assert!(ssa_text.contains("[V4 Styles]\n"));
        assert!(ssa_text.contains("Dialogue: Marked=0,0:00:00.50,0:00:02.50,TopStyle,,0,0,0,,Hello SSA"));

        let dir = tempfile::tempdir().unwrap();
        let ssa_path = dir.path().join("test.ssa");
        std::fs::write(&ssa_path, &ssa_text).unwrap();

        let mut reparsed = AssFile::new();
        AssSubtitleFormat::default()
            .read_file(&mut reparsed, &ssa_path, &Framerate::default(), None)
            .unwrap();
        assert_eq!(reparsed.styles.len(), 2);
        assert_eq!(reparsed.styles[1].alignment, 8);
        assert!(reparsed.styles[1].bold);
        assert_eq!(reparsed.events.len(), 1);
        assert_eq!(reparsed.events[0].text, "Hello SSA");
    }

    // ========================================================================
    // 3. SRT tests
    // ========================================================================

    #[test]
    fn srt_tag_parser_nesting_and_font_stack() {
        let p = SrtTagParser::new();
        assert_eq!(
            p.to_ass("<b><i>Hello</i> <b>still</b></b>"),
            "{\\b1\\i1}Hello{\\i} still{\\b}"
        );
        assert_eq!(
            p.to_ass(r##"<font face="Arial" size="24" color="#FF0000">Red <font color="#00FF00">Green</font> Back</font>"##),
            "{\\fnArial\\fs24\\c&H0000FF&}Red {\\c&H00FF00&}Green{\\c&H0000FF&} Back{\\fn\\fs\\c}"
        );
    }

    #[test]
    fn srt_read_deferred_blank_lines_and_write_roundtrip() {
        let srt = "\
1
00:00:01,000 --> 00:00:03,500
Line one

Line two after blank

2
00:00:04,000 --> 00:00:06,250
<i>Italic</i> and <b>bold</b>
";
        let mut f = AssFile::new();
        SrtSubtitleFormat
            .read_str(&mut f, srt, &Framerate::default())
            .unwrap();
        assert_eq!(f.events.len(), 2);
        assert_eq!(f.events[0].start.ms(), 1000);
        assert_eq!(f.events[0].end.ms(), 3500);
        assert_eq!(f.events[0].text, "Line one\\N\\NLine two after blank");
        assert_eq!(f.events[1].text, "{\\i1}Italic{\\i} and {\\b1}bold{\\b}");
        assert!(SrtSubtitleFormat.can_save(&f));

        // Unclosed override tag auto-closes on SRT write
        f.events[1].text = "{\\i1\\b1}Unclosed".into();
        let written = SrtSubtitleFormat
            .write_string(&f, &Framerate::default())
            .unwrap();
        assert!(written.contains("<b><i>Unclosed</b></i>") || written.contains("<i><b>Unclosed</b></i>"));
        assert!(written.contains("00:00:04,000 --> 00:00:06,250"));
    }

    // ========================================================================
    // 4. ALL 23 Upstream LyricReaders tests (tests/tests/lyric_readers.cpp)
    // ========================================================================

    fn read_lrc(text: &str) -> AssFile {
        let mut f = AssFile::new();
        LrcSubtitleFormat
            .read_str(&mut f, text, &Framerate::default())
            .unwrap();
        f
    }

    fn read_ttml(text: &str) -> AssFile {
        let mut f = AssFile::new();
        TtmlSubtitleFormat
            .read_str(&mut f, text, &Framerate::default())
            .unwrap();
        f
    }

    #[test]
    fn lrc_integer_seconds_and_fractions() {
        let f = read_lrc("[00:12]first\n[00:13.5]second\n[00:14.25]third\n");
        assert_eq!(f.events.len(), 3);
        assert_eq!(f.events[0].start.ms(), 12000);
        assert_eq!(f.events[0].text, "first");
        assert_eq!(f.events[1].start.ms(), 13500);
        assert_eq!(f.events[2].start.ms(), 14250);
    }

    #[test]
    fn lrc_rejects_partial_and_overflowing_times() {
        let f = read_lrc(
            "[00:12x]bad\n[00:12.2x]bad\n[9223372036854775807:00.00]bad\n[00:20.00]good\n",
        );
        assert_eq!(f.events.len(), 1);
        assert_eq!(f.events[0].text, "good");
    }

    #[test]
    fn lrc_short_rows_do_not_overlap_or_extend_explicit_end() {
        let f = read_lrc("[00:01.00]<00:01.00>a<00:01.10>\n[00:01.20]b\n");
        assert_eq!(f.events[0].end.ms(), 1100);
    }

    #[test]
    fn lrc_repeated_word_timings_are_shifted() {
        let f = read_lrc("[00:01.00][00:11.00]<00:01.00>a<00:02.00>b<00:03.00>\n");
        assert_eq!(f.events.len(), 2);
        assert_eq!(f.events[0].text, "{\\kf100}a{\\kf100}b");
        assert_eq!(f.events[1].text, f.events[0].text);
        assert_eq!(f.events[1].end.ms(), 13000);
    }

    #[test]
    fn lrc_preserves_delay_before_first_word() {
        let f = read_lrc("[00:01.00]<00:02.00>a<00:03.00>\n");
        assert_eq!(f.events[0].text, "{\\k100}{\\kf100}a");
    }

    #[test]
    fn lrc_offset_after_lyrics_applies_to_whole_file() {
        let f = read_lrc("[00:02.00]a\n[offset:+500]\n");
        assert_eq!(f.events[0].start.ms(), 1500);
    }

    #[test]
    fn ttml_namespace_prefixes_and_breaks() {
        let f = read_ttml(
            r#"<t:tt xmlns:t="http://www.w3.org/ns/ttml"><t:body><t:div><t:p begin="1s" end="2s">a<t:br/>b</t:p></t:div></t:body></t:tt>"#,
        );
        assert_eq!(f.events[0].text, "a\\Nb");
    }

    #[test]
    fn ttml_untimed_rows_keep_document_order() {
        let f = read_ttml("<tt><body><div><p>first</p><p>second</p><p>third</p></div></body></tt>");
        assert_eq!(f.events.len(), 3);
        assert_eq!(f.events[0].text, "first");
        assert_eq!(f.events[2].text, "third");
    }

    #[test]
    fn ttml_untimed_wrappers_do_not_duplicate_or_reorder_text() {
        let f = read_ttml(
            r#"<tt><body><p begin="1s" end="2s">a<span>b</span><span begin="1s" end="2s">c</span><span>d</span></p></body></tt>"#,
        );
        assert_eq!(f.events[0].text, "ab{\\kf100}cd");
    }

    #[test]
    fn ttml_karaoke_keeps_initial_delay_and_word_gaps() {
        let f = read_ttml(
            r#"<tt><body><p begin="1s" end="5s"><span begin="2s" end="2.5s">a</span><span begin="4s" end="5s">b</span></p></body></tt>"#,
        );
        assert_eq!(f.events[0].text, "{\\k100}{\\kf50}a{\\k150}{\\kf100}b");
    }

    #[test]
    fn ttml_rejects_nonfinite_and_overflowing_times() {
        let f = read_ttml(
            r#"<tt><body><p begin="1e300s" end="2s">bad</p><p begin="nan" end="inf">bad</p><p begin="1.5s" end="2.5s">good</p></body></tt>"#,
        );
        assert_eq!(f.events.len(), 1);
        assert_eq!(f.events[0].start.ms(), 1500);
    }

    #[test]
    fn ttml_unicode_text_is_utf8() {
        let f = read_ttml(r#"<tt><body><p begin="1s" end="2s">中文歌词・日本語</p></body></tt>"#);
        assert_eq!(f.events[0].text, "中文歌词・日本語");
    }

    #[test]
    fn ttml_preamble_keeps_word_separating_space() {
        let f = read_ttml(
            r#"<tt><body><p begin="1s" end="2s">Hello <span begin="1s" end="2s">world</span></p></body></tt>"#,
        );
        assert_eq!(f.events[0].text, "Hello {\\kf100}world");
    }

    #[test]
    fn ttml_background_voice_keeps_its_own_timing() {
        let f = read_ttml(
            r#"<tt><body><p begin="1s" end="5s"><span begin="1s" end="3s">a</span><span begin="4s" end="5s">b</span><span xmlns:ttm="http://www.w3.org/ns/ttml#metadata" ttm:role="x-bg"><span begin="2s" end="2.5s">x</span></span></p></body></tt>"#,
        );
        assert_eq!(f.events.len(), 2);
        assert_eq!(f.events[0].text, "{\\kf200}a{\\k100}{\\kf100}b");
        assert_eq!(f.events[1].text, "{\\kf50}x");
        assert_eq!(f.events[1].start.ms(), 2000);
    }

    #[test]
    fn ttml_clock_and_offset_durations() {
        let f = read_ttml(
            r#"<tt><body><p begin="00:00:01.500" dur="500ms">a</p><p begin="00:02,50" end="3s">b</p></body></tt>"#,
        );
        assert_eq!(f.events.len(), 2);
        assert_eq!(f.events[0].start.ms(), 1500);
        assert_eq!(f.events[0].end.ms(), 2000);
        assert_eq!(f.events[1].start.ms(), 2500);
    }

    #[test]
    fn lrc_nearby_rows_keep_their_short_duration() {
        let f = read_lrc("[00:01.00]a\n[00:01.20]b\n");
        assert_eq!(f.events[0].end.ms(), 1200);
    }

    #[test]
    fn untimed_lrc_preserves_rows() {
        let f = read_lrc("first\nsecond\n");
        assert_eq!(f.events.len(), 2);
        assert_eq!(f.events[0].text, "first");
        assert_eq!(f.events[1].text, "second");
    }

    #[test]
    fn lrc_preserves_final_word_leading_space_and_literal_lt() {
        let f = read_lrc(
            "[00:01.00]<00:01.00>Hello<00:01.50> world<00:02.00>\n[00:03.00]3 < <00:03.50>five<00:04.00>\n",
        );
        assert_eq!(f.events.len(), 2);
        assert_eq!(f.events[0].text, "{\\kf50}Hello{\\kf50} world");
        assert_eq!(f.events[1].text, "{\\kf50}3 < {\\kf50}five");
    }

    #[test]
    fn lrc_empty_timestamp_line_stops_previous_row() {
        let f = read_lrc("[00:10.00]First\n[00:12.00]\n[01:00.00]Second\n");
        assert_eq!(f.events.len(), 2);
        assert_eq!(f.events[0].end.ms(), 12000);
    }

    #[test]
    fn ttml_preserves_inter_span_spaces_and_folds_xml_indentation() {
        let f = read_ttml(
            "<tt><body>\n  <p begin=\"1s\" end=\"3s\">\n    <span begin=\"1s\" end=\"2s\">Hello</span>\n    <span begin=\"2s\" end=\"3s\">world</span>\n  </p>\n</body></tt>",
        );
        assert_eq!(f.events.len(), 1);
        assert_eq!(f.events[0].text, "{\\kf100}Hello {\\kf100}world");
    }

    #[test]
    fn ttml_timed_background_wrapper_preserves_child_word_timings_and_parens() {
        let f = read_ttml(
            r#"<tt><body><p begin="1s" end="5s"><span begin="1s" end="4s">Lead</span><span xmlns:ttm="http://www.w3.org/ns/ttml#metadata" ttm:role="x-bg" begin="2s" end="3s">(<span begin="2s" end="2.5s">Ooh</span>)</span></p></body></tt>"#,
        );
        assert_eq!(f.events.len(), 2);
        assert_eq!(f.events[0].text, "{\\kf300}Lead");
        assert_eq!(f.events[1].text, "{\\kf50}(Ooh)");
        assert_eq!(f.events[1].start.ms(), 2000);
        assert_eq!(f.events[1].end.ms(), 2500);
    }

    #[test]
    fn lrc_same_timestamp_bilingual_shares_duration_and_colon_centiseconds() {
        let f = read_lrc(
            "[ti:Demo Song]\n[ar:Demo Artist]\n[00:05:50]Intro line\n[00:10.00]Hello world\n[00:10.00]你好世界\n[00:15.00]Next\n",
        );
        assert_eq!(f.events.len(), 4);
        assert_eq!(f.get_script_info("LRC Artist"), "Demo Artist");
        assert_eq!(f.events[0].start.ms(), 5500);
        assert_eq!(f.events[1].start.ms(), 10000);
        assert_eq!(f.events[1].end.ms(), 15000);
        assert_eq!(f.events[2].start.ms(), 10000);
        assert_eq!(f.events[2].end.ms(), 15000);
        assert_eq!(f.events[2].actor, "translation");
    }

    #[test]
    fn ttml_apple_music_metadata_agents_and_translations() {
        let f = read_ttml(concat!(
            r#"<?xml version="1.0" encoding="UTF-8"?>"#,
            r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata" xmlns:itunes="http://music.apple.com/lyric-ttml-internal">"#,
            r#"<head><metadata><ttm:agent xml:id="v1" type="person"><ttm:name>Singer A</ttm:name></ttm:agent>"#,
            r#"<iTunesMetadata><translations><translation xml:lang="zh-Hans"><text for="L1">你好</text></translation></translations></iTunesMetadata></metadata></head>"#,
            r#"<body><div itunes:songPart="Chorus"><p begin="1s" end="3s" ttm:agent="v1" itunes:key="L1">Hello</p></div></body></tt>"#
        ));
        assert_eq!(f.events.len(), 2);
        assert_eq!(f.events[0].actor, "Singer A");
        assert_eq!(f.events[0].effect, "songPart:Chorus");
        assert_eq!(f.events[1].actor, "translation:zh-Hans");
        assert_eq!(f.events[1].text, "你好");
        assert_eq!(f.events[1].start.ms(), 1000);
        assert_eq!(f.events[1].end.ms(), 3000);
    }

    #[test]
    fn lrc_bom_and_uppercase_offset() {
        let f = read_lrc("\u{FEFF}[OFFSET:+1000]\n[00:10.00]Hello\n");
        assert_eq!(f.events.len(), 1);
        assert_eq!(f.events[0].start.ms(), 9000);
        assert_eq!(f.events[0].text, "Hello");
    }

    #[test]
    fn ttml_span_duration_and_metadata_skip() {
        let f = read_ttml(concat!(
            r#"<tt xmlns="http://www.w3.org/ns/ttml"><body><metadata><p>Ignored</p></metadata>"#,
            r#"<div><p begin="1s" end="4s"><span begin="1s" dur="500ms">Hel</span><span begin="1.5s" dur="1s">lo</span></p></div></body></tt>"#
        ));
        assert_eq!(f.events.len(), 1);
        assert_eq!(f.events[0].text, "{\\kf50}Hel{\\kf100}lo");
    }

    #[test]
    fn ttml_can_read_xml_only_when_root_is_tt() {
        let dir = tempfile::tempdir().unwrap();
        let ttml_xml = dir.path().join("sample.xml");
        let other_xml = dir.path().join("other.xml");
        std::fs::write(
            &ttml_xml,
            "<?xml version=\"1.0\"?>\n<!-- note --><tt:tt xmlns:tt=\"http://www.w3.org/ns/ttml\"/>",
        )
        .unwrap();
        std::fs::write(
            &other_xml,
            "<?xml version=\"1.0\"?><svg xmlns=\"http://www.w3.org/2000/svg\"/>",
        )
        .unwrap();

        assert!(TtmlSubtitleFormat.can_read_file(&ttml_xml, Some("UTF-8")));
        assert!(!TtmlSubtitleFormat.can_read_file(&other_xml, Some("UTF-8")));
    }

    #[test]
    fn lrc_and_ttml_write_roundtrip() {
        let mut f = AssFile::new();
        f.load_default(false);
        f.set_script_info("LRC Title", "My Song");
        f.set_script_info("LRC Artist", "My Artist");
        let mut d1 = make_dialogue(1000, 3000, "{\\kf100}Hel{\\kf100}lo");
        d1.actor = "Lead".into();
        let mut d2 = make_dialogue(7000, 9000, "Line A\\NLine B");
        d2.effect = "x-bg".into();
        f.events.push(d1);
        f.events.push(d2);

        let lrc_out = LrcSubtitleFormat
            .write_string(&f, &Framerate::default())
            .unwrap();
        assert!(lrc_out.contains("[ti:My Song]\n"));
        assert!(lrc_out.contains("[ar:My Artist]\n"));
        assert!(lrc_out.contains("[00:01.00]<00:01.00>Hel<00:02.00>lo<00:03.00>\n"));
        assert!(lrc_out.contains("[00:07.00]Line A\n[00:07.00]Line B\n[00:09.00]\n"));

        let ttml_out = TtmlSubtitleFormat
            .write_string(&f, &Framerate::default())
            .unwrap();
        assert!(ttml_out.contains("itunes:timing=\"Word\""));
        assert!(ttml_out.contains("<ttm:agent type=\"person\" xml:id=\"Lead\">"));
        assert!(ttml_out.contains("<span ttm:role=\"x-bg\">Line A<br/>Line B</span>"));

        let reparsed_ttml = read_ttml(&ttml_out);
        assert_eq!(reparsed_ttml.events.len(), 2);
        assert_eq!(reparsed_ttml.events[0].actor, "Lead");
        assert_eq!(reparsed_ttml.events[0].text, "{\\kf100}Hel{\\kf100}lo");
        assert_eq!(reparsed_ttml.events[1].text, "Line A\\NLine B");
    }

    // ========================================================================
    // 5. Synthetic EBML / Matroska tests
    // ========================================================================

    fn ebml_vint_size(len: u64) -> Vec<u8> {
        if len < 0x7F {
            vec![0x80 | (len as u8)]
        } else if len < 0x3FFF {
            vec![0x40 | ((len >> 8) as u8), (len & 0xFF) as u8]
        } else if len < 0x1F_FFFF {
            vec![
                0x20 | ((len >> 16) as u8),
                ((len >> 8) & 0xFF) as u8,
                (len & 0xFF) as u8,
            ]
        } else {
            vec![
                0x10 | ((len >> 24) as u8),
                ((len >> 16) & 0xFF) as u8,
                ((len >> 8) & 0xFF) as u8,
                (len & 0xFF) as u8,
            ]
        }
    }

    fn ebml_id_bytes(id: u32) -> Vec<u8> {
        if id <= 0xFF {
            vec![id as u8]
        } else if id <= 0xFFFF {
            vec![(id >> 8) as u8, (id & 0xFF) as u8]
        } else if id <= 0xFF_FFFF {
            vec![(id >> 16) as u8, ((id >> 8) & 0xFF) as u8, (id & 0xFF) as u8]
        } else {
            id.to_be_bytes().to_vec()
        }
    }

    fn ebml_elem(id: u32, payload: &[u8]) -> Vec<u8> {
        let mut out = ebml_id_bytes(id);
        out.extend_from_slice(&ebml_vint_size(payload.len() as u64));
        out.extend_from_slice(payload);
        out
    }

    fn ebml_uint(id: u32, val: u64) -> Vec<u8> {
        let bytes = if val == 0 {
            vec![0]
        } else {
            let be = val.to_be_bytes();
            let first_nz = be.iter().position(|&b| b != 0).unwrap();
            be[first_nz..].to_vec()
        };
        ebml_elem(id, &bytes)
    }

    fn ebml_block(track_num: u64, rel_tc: i16, payload: &[u8]) -> Vec<u8> {
        let mut out = ebml_vint_size(track_num);
        out.extend_from_slice(&rel_tc.to_be_bytes());
        out.push(0x00); // no lacing
        out.extend_from_slice(payload);
        out
    }

    fn build_synthetic_mkv(tracks_payload: &[u8], clusters_payload: &[u8]) -> Vec<u8> {
        let mut ebml_header = Vec::new();
        ebml_header.extend_from_slice(&ebml_elem(0x4282, b"matroska"));

        let mut info = Vec::new();
        info.extend_from_slice(&ebml_uint(0x2AD7_B1, 1_000_000)); // TimecodeScale = 1ms

        let mut segment = Vec::new();
        segment.extend_from_slice(&ebml_elem(0x1549_A966, &info));
        segment.extend_from_slice(&ebml_elem(0x1654_AE6B, tracks_payload));
        segment.extend_from_slice(clusters_payload);

        let mut file = ebml_elem(0x1A45_DFA3, &ebml_header);
        file.extend_from_slice(&ebml_elem(0x1853_8067, &segment));
        file
    }

    #[test]
    fn mkv_ass_readorder_and_utf8_and_zlib() {
        let ass_header = "[Script Info]\nScriptType: v4.00+\nPlayResX: 1280\nPlayResY: 720\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\nStyle: Default,Arial,48,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,2,2,2,10,10,10,1\n";

        // Track 1: S_TEXT/ASS with zlib compression
        let mut t1 = Vec::new();
        t1.extend_from_slice(&ebml_uint(0xD7, 1));
        t1.extend_from_slice(&ebml_uint(0x83, 0x11));
        t1.extend_from_slice(&ebml_elem(0x86, b"S_TEXT/ASS"));
        t1.extend_from_slice(&ebml_elem(0x22B5_9C, b"eng"));
        t1.extend_from_slice(&ebml_elem(0x536E, b"English ASS"));
        t1.extend_from_slice(&ebml_elem(0x63A2, ass_header.as_bytes()));
        let comp = ebml_elem(0x5034, &ebml_uint(0x4254, 0)); // zlib
        let enc = ebml_elem(0x6240, &comp);
        t1.extend_from_slice(&ebml_elem(0x6D80, &enc));

        // Track 2: S_TEXT/UTF8 (SRT)
        let mut t2 = Vec::new();
        t2.extend_from_slice(&ebml_uint(0xD7, 2));
        t2.extend_from_slice(&ebml_uint(0x83, 0x11));
        t2.extend_from_slice(&ebml_elem(0x86, b"S_TEXT/UTF8"));
        t2.extend_from_slice(&ebml_elem(0x22B5_9C, b"jpn"));
        t2.extend_from_slice(&ebml_elem(0x536E, b"Japanese SRT"));

        let mut tracks = ebml_elem(0xAE, &t1);
        tracks.extend_from_slice(&ebml_elem(0xAE, &t2));

        let zlib_compress = |s: &[u8]| -> Vec<u8> {
            let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
            z.write_all(s).unwrap();
            z.finish().unwrap()
        };

        // Out-of-order ReadOrder frames for Track 1 (ReadOrder 2 before ReadOrder 1)
        let f1_z = zlib_compress(b"2,0,Default,Bob,0,0,0,,Second by ReadOrder");
        let f2_z = zlib_compress(b"1,0,Default,Alice,0,0,0,,First by ReadOrder");

        let mut bg1 = ebml_elem(0xA1, &ebml_block(1, 2000, &f1_z));
        bg1.extend_from_slice(&ebml_uint(0x9B, 1500));
        let mut bg2 = ebml_elem(0xA1, &ebml_block(1, 500, &f2_z));
        bg2.extend_from_slice(&ebml_uint(0x9B, 1000));
        let mut bg3 = ebml_elem(0xA1, &ebml_block(2, 1000, b"<i>Hello</i>\nWorld"));
        bg3.extend_from_slice(&ebml_uint(0x9B, 2000));

        let mut cluster = ebml_uint(0xE7, 1000); // Cluster Timecode = 1000ms
        cluster.extend_from_slice(&ebml_elem(0xA0, &bg1));
        cluster.extend_from_slice(&ebml_elem(0xA0, &bg2));
        cluster.extend_from_slice(&ebml_elem(0xA0, &bg3));

        let mkv = build_synthetic_mkv(&tracks, &ebml_elem(0x1F43_B675, &cluster));

        // List tracks and check DisplayName
        let listed = list_mkv_subtitle_tracks_from_bytes(&mkv).unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].display_name(), "1 (ASS, eng): English ASS");
        assert_eq!(listed[1].display_name(), "2 (SRT, jpn): Japanese SRT");

        // Read Track 1 (ASS + zlib + ReadOrder sort)
        let ass = read_mkv_subtitles_from_bytes(&mkv, Some(1)).unwrap();
        assert_eq!(ass.get_resolution(), (1280, 720));
        assert_eq!(ass.events.len(), 2);
        assert_eq!(ass.events[0].actor, "Alice");
        assert_eq!(ass.events[0].text, "First by ReadOrder");
        assert_eq!(ass.events[0].start.ms(), 1500);
        assert_eq!(ass.events[0].end.ms(), 2500);
        assert_eq!(ass.events[1].actor, "Bob");
        assert_eq!(ass.events[1].start.ms(), 3000);
        assert_eq!(ass.events[1].end.ms(), 4500);

        // Read Track 2 (S_TEXT/UTF8 -> SRT tag conversion)
        let srt = read_mkv_subtitles_from_bytes(&mkv, Some(2)).unwrap();
        assert_eq!(srt.events.len(), 1);
        assert_eq!(srt.events[0].start.ms(), 2000);
        assert_eq!(srt.events[0].end.ms(), 4000);
        assert_eq!(srt.events[0].text, "{\\i1}Hello{\\i}\\NWorld");
    }

    #[test]
    fn mkv_enforces_16mib_frame_and_64mib_total_safety_limits() {
        let mut t1 = Vec::new();
        t1.extend_from_slice(&ebml_uint(0xD7, 1));
        t1.extend_from_slice(&ebml_uint(0x83, 0x11));
        t1.extend_from_slice(&ebml_elem(0x86, b"S_TEXT/UTF8"));
        let comp = ebml_elem(0x5034, &ebml_uint(0x4254, 0));
        t1.extend_from_slice(&ebml_elem(0x6D80, &ebml_elem(0x6240, &comp)));
        let tracks = ebml_elem(0xAE, &t1);

        // 1) Single 16 MiB + 1 KiB frame triggers frame limit
        let mut z = ZlibEncoder::new(Vec::new(), Compression::fast());
        z.write_all(&vec![b'A'; MAX_DECOMPRESSED_SUBTITLE_FRAME_BYTES + 1024])
            .unwrap();
        let bomb_16 = z.finish().unwrap();

        let mut cluster_16 = ebml_uint(0xE7, 0);
        cluster_16.extend_from_slice(&ebml_elem(0xA3, &ebml_block(1, 0, &bomb_16)));
        let mkv_16 = build_synthetic_mkv(&tracks, &ebml_elem(0x1F43_B675, &cluster_16));
        let err_16 = read_mkv_subtitles_from_bytes(&mkv_16, Some(1)).unwrap_err();
        assert!(err_16.to_string().contains("16 MiB"), "got: {err_16}");

        // 2) Seven 10 MiB frames (70 MiB > 64 MiB) trigger total limit
        let mut z2 = ZlibEncoder::new(Vec::new(), Compression::fast());
        z2.write_all(&vec![b'B'; 10 * 1024 * 1024]).unwrap();
        let chunk_10 = z2.finish().unwrap();

        let mut cluster_64 = ebml_uint(0xE7, 0);
        for i in 0..7 {
            cluster_64.extend_from_slice(&ebml_elem(
                0xA3,
                &ebml_block(1, (i * 100) as i16, &chunk_10),
            ));
        }
        let mkv_64 = build_synthetic_mkv(&tracks, &ebml_elem(0x1F43_B675, &cluster_64));
        let err_64 = read_mkv_subtitles_from_bytes(&mkv_64, Some(1)).unwrap_err();
        assert!(err_64.to_string().contains("64 MiB"), "got: {err_64}");
    }

    // ========================================================================
    // 6. EBU Tech 3264 STL binary writer tests
    // ========================================================================

    #[test]
    fn ebu3264_exact_binary_layout_and_extension_blocks() {
        let mut f = AssFile::new();
        f.load_default(false);
        f.set_script_info("Title", "Broadcast Ep 1");
        f.events.push(make_dialogue(1000, 3000, "{\\i1}Café{\\i0}\\NLine 2"));
        // Long line > 112 bytes to trigger extension blocks (ebn 0, 255)
        let long_text = "A".repeat(140);
        f.events.push(make_dialogue(4000, 6000, &long_text));

        let settings = EbuExportSettings {
            tv_standard: EbuTvStandard::Stl25,
            text_encoding: EbuTextEncoding::Iso6937_2,
            max_line_length: 99,
            line_wrapping_mode: EbuLineWrappingMode::AutoWrap,
            translate_alignments: true,
            timecode_offset: EbuTimecode::default(),
            inclusive_end_times: true,
            display_standard: EbuDisplayStandard::Open,
        };

        let bytes = write_ebu3264_bytes(&f, &settings).unwrap();
        // 1 block for subtitle 0 + 2 blocks (ebn 0 and ebn 255) for subtitle 1 = 3 TTI blocks
        assert_eq!(bytes.len(), EBU_GSI_SIZE + 3 * EBU_TTI_SIZE);
        assert_eq!(&bytes[0..3], b"850");
        assert_eq!(&bytes[3..11], b"STL25.01");
        assert_eq!(bytes[11], b'0'); // DSC_Open
        assert_eq!(&bytes[12..14], b"00"); // ISO-6937-2
        assert_eq!(&bytes[16..30], b"Broadcast Ep 1");
        assert_eq!(&bytes[238..243], b"    3"); // TNB = 3
        assert_eq!(&bytes[243..248], b"    2"); // TNS = 2

        // Check TTI 0: ebn=255, contains italic on (0x80), Café in ISO-6937, italic off (0x81), linebreak (0x8A)
        let tti0 = &bytes[EBU_GSI_SIZE..EBU_GSI_SIZE + EBU_TTI_SIZE];
        assert_eq!(u16::from_le_bytes([tti0[1], tti0[2]]), 0);
        assert_eq!(tti0[3], 255);
        assert_eq!(tti0[16], 0x80); // italic on
        assert!(tti0[16..].contains(&0x8A)); // linebreak
        assert_eq!(tti0[127], 0x8F); // unused space padding

        // Check TTI 1 & TTI 2 (extension blocks for subtitle 1)
        let tti1 = &bytes[EBU_GSI_SIZE + EBU_TTI_SIZE..EBU_GSI_SIZE + 2 * EBU_TTI_SIZE];
        let tti2 = &bytes[EBU_GSI_SIZE + 2 * EBU_TTI_SIZE..EBU_GSI_SIZE + 3 * EBU_TTI_SIZE];
        assert_eq!(u16::from_le_bytes([tti1[1], tti1[2]]), 1);
        assert_eq!(tti1[3], 0);
        assert_eq!(u16::from_le_bytes([tti2[1], tti2[2]]), 1);
        assert_eq!(tti2[3], 255);

        // UTF-8 mode sets CCT = "U8" and populates UDA
        let utf8_settings = EbuExportSettings {
            text_encoding: EbuTextEncoding::Utf8,
            tv_standard: EbuTvStandard::Stl29Drop,
            ..settings
        };
        let utf8_bytes = write_ebu3264_bytes(&f, &utf8_settings).unwrap();
        assert_eq!(&utf8_bytes[3..11], b"STL30.01");
        assert_eq!(&utf8_bytes[12..14], b"U8");
        assert!(utf8_bytes[448..1024].starts_with(b"This file was exported by Aegisub"));

        // AbortOverLength rejects over-long lines
        let abort_settings = EbuExportSettings {
            max_line_length: 20,
            line_wrapping_mode: EbuLineWrappingMode::AbortOverLength,
            ..settings
        };
        assert!(write_ebu3264_bytes(&f, &abort_settings).is_err());
    }

    // ========================================================================
    // 7. MicroDVD, Encore, TranStation, TTXT, TXT tests
    // ========================================================================

    #[test]
    fn microdvd_roundtrip_and_can_read() {
        let fps = Framerate::from_fps(25.0).unwrap();
        let mut f = AssFile::new();
        f.load_default(false);
        f.events.push(make_dialogue(1000, 3000, "Hello\\NWorld"));

        let sub = MicroDvdSubtitleFormat.write_string(&f, &fps).unwrap();
        assert!(sub.starts_with("{1}{1}25.000000\n"));
        assert!(sub.contains("Hello|World\n"));

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("movie.sub");
        std::fs::write(&path, &sub).unwrap();
        assert!(MicroDvdSubtitleFormat.can_read_file(&path, None));

        let mut parsed = AssFile::new();
        MicroDvdSubtitleFormat
            .read_str(&mut parsed, &sub, &Framerate::default())
            .unwrap();
        assert_eq!(parsed.events.len(), 1);
        assert_eq!(parsed.events[0].text, "Hello\\NWorld");
        assert_eq!(parsed.events[0].start.ms(), 980);
    }

    #[test]
    fn encore_pal_and_ntsc_dropframe() {
        let mut f = AssFile::new();
        f.load_default(false);
        f.events.push(make_dialogue(1000, 3000, "{\\i1}Test{\\i0}"));

        let pal = Framerate::from_rational(25, 1, false).unwrap();
        let pal_out = EncoreSubtitleFormat.write_string(&f, &pal).unwrap();
        assert_eq!(pal_out, "1 00:00:01:00 00:00:03:00 Test\n");

        let ntsc_drop = Framerate::from_rational(30_000, 1001, true).unwrap();
        let ntsc_out = EncoreSubtitleFormat.write_string(&f, &ntsc_drop).unwrap();
        assert!(ntsc_out.contains(';'));
    }

    #[test]
    fn transtation_touching_minus_one_frame_and_footer() {
        let mut f = AssFile::new();
        f.load_default(false);
        let mut s = AssStyle::default();
        s.name = "TopRightItalic".into();
        s.alignment = 9;
        s.italic = true;
        s.update_data();
        f.styles.push(s);

        let mut d1 = make_dialogue(1000, 2000, "First");
        d1.style = "TopRightItalic".into();
        let d2 = make_dialogue(2000, 3000, "Second");
        f.events.push(d1);
        f.events.push(d2);

        let pal = Framerate::from_rational(25, 1, false).unwrap();
        let out = TranStationSubtitleFormat.write_string(&f, &pal).unwrap();
        // End of First touches Start of Second (2000ms -> frame_at_time(End)=49, minus 1 = frame 48 -> 00:00:01:23)
        assert!(out.contains("SUB[9RI 00:00:01:00>00:00:01:23]\nFirst\n\n"));
        assert!(out.contains("SUB[0 N 00:00:02:00>00:00:03:00]\nSecond\nSUB[\n"));
    }

    #[test]
    fn ttxt_v10_and_v11_roundtrip() {
        let v10 = r#"<?xml version="1.0" encoding="UTF-8"?>
<TextStream version="1.0">
  <TextSample sampleTime="00:00:01.000" text="'Line 1''Line 2'"/>
  <TextSample sampleTime="00:00:03.500" text=""/>
</TextStream>"#;
        let mut f10 = AssFile::new();
        TtxtSubtitleFormat::default()
            .read_str(&mut f10, v10, &Framerate::default())
            .unwrap();
        assert_eq!(f10.events.len(), 1);
        assert_eq!(f10.events[0].start.ms(), 1000);
        assert_eq!(f10.events[0].end.ms(), 3500);
        assert_eq!(f10.events[0].text, "Line 1\\NLine 2");

        let v11 = TtxtSubtitleFormat::default()
            .write_string(&f10, &Framerate::default())
            .unwrap();
        assert!(v11.contains("<TextStream version=\"1.1\">"));
        assert!(v11.contains("sampleTime=\"00:00:01.000\""));
        assert!(v11.contains("sampleTime=\"00:00:03.500\""));

        let mut reparsed = AssFile::new();
        TtxtSubtitleFormat::default()
            .read_str(&mut reparsed, &v11, &Framerate::default())
            .unwrap();
        assert_eq!(reparsed.events.len(), 1);
        assert_eq!(reparsed.events[0].start.ms(), 1000);
        assert_eq!(reparsed.events[0].end.ms(), 3500);
        assert_eq!(reparsed.events[0].text, "Line 1\\NLine 2");
    }

    #[test]
    fn txt_import_timecode_rejection_and_actor_threshold() {
        let fmt = TxtSubtitleFormat::default();
        assert!(fmt.can_write_file(Path::new("script.txt")));
        assert!(!fmt.can_write_file(Path::new("script.encore.txt")));
        assert!(!fmt.can_write_file(Path::new("script.transtation.txt")));

        // Rejects timecode files
        let mut f_bad = AssFile::new();
        assert!(fmt
            .read_str(&mut f_bad, "# timecode format v2\n0\n40\n", &Framerate::default())
            .is_err());

        // Parses actors, continuation lines, and comments
        let sample = "# Scene 1\nAlice: Hello there\n  continued line\nBob: Hi!\n";
        let mut f = AssFile::new();
        fmt.read_str(&mut f, sample, &Framerate::default()).unwrap();
        assert_eq!(f.events.len(), 4);
        assert!(f.events[0].comment);
        assert_eq!(f.events[0].text, "Scene 1");
        assert_eq!(f.events[1].actor, "Alice");
        assert_eq!(f.events[1].text, "Hello there");
        assert_eq!(f.events[2].actor, "Alice");
        assert_eq!(f.events[2].text, "continued line");
        assert_eq!(f.events[3].actor, "Bob");
        assert_eq!(f.events[3].text, "Hi!");

        // Write: >50% actors filled -> writes actors
        let out_with_actors = fmt.write_string(&f, &Framerate::default()).unwrap();
        assert!(out_with_actors.contains("Alice: Hello there\n"));
        assert!(out_with_actors.contains("Bob: Hi!\n"));

        // Write: <=50% actors filled -> omits actors
        f.events[1].actor.clear();
        f.events[2].actor.clear();
        let out_no_actors = fmt.write_string(&f, &Framerate::default()).unwrap();
        assert!(!out_no_actors.contains("Bob: Hi!"));
        assert!(out_no_actors.contains("Hi!\n"));
    }
}
