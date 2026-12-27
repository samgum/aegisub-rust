//! Disk and independent-reader checks. The Linux job installs FFmpeg and Python.
use aegisub_ass::{AssDialogue, AssFile};
use aegisub_core::{Framerate, Time};
use aegisub_formats::{
    write_ebu3264_bytes, EbuExportSettings, EbuLineWrappingMode, EbuTextEncoding, FormatRegistry,
    LrcSubtitleFormat, SubtitleFormat, TtmlSubtitleFormat,
};
use std::fs;

fn source() -> AssFile {
    let mut file = AssFile::new();
    file.load_default_with_resolution(false, Some((1280, 720)));
    file.set_script_info("Title", "Café");
    for (start, end, text) in [(1000, 2000, "字幕 A"), (3000, 4200, "仮名 B")] {
        let mut event = AssDialogue::new();
        event.start = Time::new(start);
        event.end = Time::new(end);
        event.text = text.into();
        file.events.push(event);
    }
    file.reindex_rows();
    file
}

#[test]
fn dispatch_disk_readers_and_writers_with_non_ascii_paths() {
    let dir = tempfile::tempdir().unwrap();
    let fps = Framerate::from_fps(25.0).unwrap();
    let reg = FormatRegistry::new();
    let file = source();
    for ext in [
        "ass",
        "ssa",
        "srt",
        "lrc",
        "ttml",
        "dfxp",
        "sub",
        "ttxt",
        "txt",
        "encore.txt",
        "transtation.txt",
    ] {
        let path = dir.path().join(format!("字幕校对.{ext}"));
        reg.get_writer(&path)
            .unwrap()
            .write_file(&file, &path, &fps, Some("UTF-8"))
            .unwrap();
        match ext {
            "encore.txt" => {
                let text = fs::read_to_string(&path).unwrap();
                assert!(text.starts_with("1 00:00:01:00 00:00:02:00 字幕 A"));
                assert!(text.contains("2 00:00:03:00 00:00:04:05 仮名 B"));
            }
            "transtation.txt" => {
                let text = fs::read_to_string(&path).unwrap();
                assert!(text.contains("00:00:01:00>00:00:02:00]\n字幕 A"));
                assert!(text.ends_with("仮名 B\nSUB[\n"));
            }
            _ => {
                let mut read = AssFile::new();
                reg.get_reader(&path, Some("UTF-8"))
                    .unwrap()
                    .read_file(&mut read, &path, &fps, Some("UTF-8"))
                    .unwrap();
                let dialogue: Vec<_> = read.events.iter().filter(|line| !line.comment).collect();
                assert_eq!(dialogue.len(), 2, "{ext}: {:?}", read.events);
                for (event, original) in dialogue.iter().zip(&file.events) {
                    assert_eq!(event.get_stripped_text(), original.text, "{ext}");
                    if ext != "txt" {
                        assert!(
                            (event.start.ms() - original.start.ms()).abs() <= 40,
                            "{ext}"
                        );
                        assert!((event.end.ms() - original.end.ms()).abs() <= 40, "{ext}");
                    }
                }
            }
        }
    }
}

#[test]
fn enhanced_lrc_retains_unicode_metadata_and_internal_silence() {
    let mut parsed = AssFile::new();
    let fps = Framerate::default();
    let input =
        "[ti:中文标题]\n[ar:甲乙]\n[00:01.00]<00:01.10>甲<00:01.40><00:01.75>乙<00:02.00>\n";
    LrcSubtitleFormat
        .read_str(&mut parsed, input, &fps)
        .unwrap();
    assert_eq!(parsed.get_script_info("LRC Title"), "中文标题");
    assert_eq!(parsed.get_script_info("LRC Artist"), "甲乙");
    assert_eq!(parsed.events[0].text, r"{\k10}{\kf30}甲{\k35}{\kf25}乙");
    assert_eq!(
        LrcSubtitleFormat.write_string(&parsed, &fps).unwrap(),
        input
    );
    LrcSubtitleFormat
        .read_str(&mut parsed, "[ti:中文标题]\n校对", &fps)
        .unwrap();
    assert_eq!(parsed.get_script_info("LRC Title"), "中文标题");
}

#[test]
fn apple_music_sections_metadata_and_background_voices_round_trip() {
    let input = r#"<tt xmlns="http://www.w3.org/ns/ttml"
        xmlns:ttm="http://www.w3.org/ns/ttml#metadata"
        xmlns:itunes="http://music.apple.com/lyric-ttml-internal">
        <head><metadata><ttm:title>日 &amp; 月</ttm:title>
        <ttm:agent xml:id="v1" type="person"><ttm:name>甲</ttm:name></ttm:agent>
        <iTunesMetadata>
        <translations><translation xml:lang="zh-Hans"><text for="a">测试</text></translation></translations>
        <transliterations><transliteration xml:lang="ja-Latn"><text for="a">tesuto</text></transliteration></transliterations>
        </iTunesMetadata></metadata></head>
        <body><div itunes:songPart="Verse &amp; Bridge">
        <p itunes:key="a" ttm:agent="v1" begin="1s" end="3s"><span begin="1s" end="2s">テスト</span><span ttm:role="x-bg">(甲)</span></p>
        <p begin="3s" end="4s">乙<span ttm:role="x-bg"><span begin="3.1s" end="3.5s">丙</span></span></p>
        </div><div><p begin="4s" end="5s" ttm:role="x-bg">丁</p></div></body></tt>"#;
    let mut parsed = AssFile::new();
    let fps = Framerate::default();
    TtmlSubtitleFormat
        .read_str(&mut parsed, input, &fps)
        .unwrap();
    assert_eq!(parsed.get_script_info("Title"), "日 & 月");
    assert_eq!(parsed.events.len(), 7);
    assert_eq!(parsed.events[0].text, r"{\kf100}テスト");
    assert_eq!(parsed.events[1].actor, "translation:zh-Hans");
    assert_eq!(parsed.events[2].actor, "transliteration:ja-Latn");
    assert_eq!(parsed.events[3].text, "(甲)");
    assert_eq!(parsed.events[3].effect, "songPart:Verse & Bridge;x-bg");
    assert_eq!(parsed.events[4].text, "乙");
    assert_eq!(parsed.events[5].text, r"{\kf40}丙");
    assert_eq!(parsed.events[5].start.ms(), 3100);
    assert_eq!(parsed.events[6].effect, "x-bg");
    let xml = TtmlSubtitleFormat.write_string(&parsed, &fps).unwrap();
    assert_eq!(xml.matches("<p ").count(), 5);
    assert!(xml.contains(r#"<text for="L1">测试</text>"#));
    assert!(xml.contains(r#"<div itunes:songPart="Verse &amp; Bridge">"#));
    let mut roundtrip = AssFile::new();
    TtmlSubtitleFormat
        .read_str(&mut roundtrip, &xml, &fps)
        .unwrap();
    assert_eq!(parsed.events.len(), roundtrip.events.len());
    for (src, dst) in parsed.events.iter().zip(&roundtrip.events) {
        assert_eq!(
            (&src.actor, &src.effect, &src.text, src.start, src.end),
            (&dst.actor, &dst.effect, &dst.text, dst.start, dst.end)
        );
    }
}

#[test]
fn ebu_compact_header_timecodes_and_extension_chain() {
    let mut file = source();
    file.events.truncate(1);
    file.events[0].text = "中".repeat(90);
    let settings = EbuExportSettings {
        text_encoding: EbuTextEncoding::Utf8,
        line_wrapping_mode: EbuLineWrappingMode::AutoWrap,
        ..Default::default()
    };
    let bytes = write_ebu3264_bytes(&file, &settings).unwrap();
    assert_eq!(&bytes[16..20], b"Caf\x82"); // GSI CP850, independent of CCT.
    assert_eq!(&bytes[238..248], b"    3    1");
    let mut payload = vec![];
    for (block, expected_ebn) in bytes[1024..].chunks_exact(128).zip([0, 1, 255]) {
        assert_eq!(block[3], expected_ebn);
        assert_eq!(&block[5..13], &[0, 0, 1, 0, 0, 0, 1, 24]);
        payload.extend_from_slice(&block[16..]);
    }
    assert_eq!(&payload[..270], file.events[0].text.as_bytes());
    assert!(payload[270..].iter().all(|b| *b == 0x8f));
    file.events[0].text = "A".repeat(241 * 112);
    assert!(write_ebu3264_bytes(&file, &settings).is_err());
}

#[cfg(target_os = "linux")]
#[test]
fn independent_ffmpeg_two_track_matroska_and_xml_readers() {
    use aegisub_formats::{list_mkv_subtitle_tracks, read_mkv_subtitles};
    use std::process::Command;
    let dir = tempfile::tempdir().unwrap();
    let fps = Framerate::from_fps(25.0).unwrap();
    let reg = FormatRegistry::new();
    let file = source();
    for ext in ["ass", "ssa", "srt", "ttxt", "ttml", "stl"] {
        let path = dir.path().join(format!("sample.{ext}"));
        let mut data = file.clone();
        if ext == "srt" {
            data.events[0].text = "SRT track".into();
        }
        if ext == "stl" {
            data.events[0].text = "Track A".into();
            data.events[1].text = "Track B".into();
        }
        reg.get_writer(&path)
            .unwrap()
            .write_file(&data, &path, &fps, None)
            .unwrap();
    }
    let run = |name: &str, args: &[&str]| {
        let result = Command::new(name)
            .args(args)
            .current_dir(dir.path())
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout).unwrap()
    };
    run(
        "ffmpeg",
        &[
            "-hide_banner",
            "-v",
            "error",
            "-nostdin",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=32x32:r=5:d=5",
            "-i",
            "sample.srt",
            "-i",
            "sample.ass",
            "-map",
            "0:v",
            "-map",
            "1:s",
            "-map",
            "2:s",
            "-metadata:s:s:0",
            "language=eng",
            "-metadata:s:s:1",
            "language=zho",
            "-metadata:s:s:1",
            "title=字幕",
            "-c:v",
            "ffv1",
            "-c:s",
            "copy",
            "双轨.mkv",
        ],
    );
    let path = dir.path().join("双轨.mkv");
    let tracks = list_mkv_subtitle_tracks(&path).unwrap();
    assert_eq!(tracks.len(), 2);
    assert_eq!(
        (&*tracks[0].codec_id, &*tracks[1].codec_id),
        ("S_TEXT/UTF8", "S_TEXT/ASS")
    );
    assert_eq!(tracks[1].name, "字幕");
    for (track, sample) in tracks.iter().zip(["SRT track", "字幕 A"]) {
        let read = read_mkv_subtitles(&path, Some(track.track_number)).unwrap();
        assert_eq!(read.events.len(), 2);
        assert_eq!(read.events[0].text, sample);
        assert_eq!(
            (read.events[0].start.ms(), read.events[0].end.ms()),
            (1000, 2000)
        );
    }
    assert!(read_mkv_subtitles(&path, Some(99)).is_err());
    for ext in ["ass", "ssa", "srt"] {
        let cues = run(
            "ffmpeg",
            &[
                "-v",
                "error",
                "-nostdin",
                "-i",
                &format!("sample.{ext}"),
                "-c:s",
                "srt",
                "-f",
                "srt",
                "-",
            ],
        );
        assert!(
            cues.contains("00:00:01,000 --> 00:00:02,000"),
            "{ext}: {cues}"
        );
        assert!(cues.contains("仮名 B"), "{ext}: {cues}");
    }
    run(
        "python3",
        &[
            "-c",
            r#"
from pathlib import Path
from xml.etree import ElementTree as et
assert [x.text for x in et.parse('sample.ttml').iter('{http://www.w3.org/ns/ttml}p')] == ['字幕 A', '仮名 B']
assert [x.text for x in et.parse('sample.ttxt').iter('TextSample') if x.text] == ['字幕 A', '仮名 B']
data = Path('sample.stl').read_bytes()
assert data[:11] == b'850STL25.01'
assert data[16:48].decode('cp850').strip() == 'Café'
assert len(data) == 1024 + 128*int(data[238:243])
assert [data[o+16:o+128].rstrip(b'\x8f') for o in range(1024,len(data),128)] == [b'Track A', b'Track B']
"#,
        ],
    );
}

#[test]
fn subrip_accepts_mixed_decimal_separators_and_tabs() {
    let mut file = AssFile::new();
    aegisub_formats::SrtSubtitleFormat
        .read_str(
            &mut file,
            "1\r\n00:00:01.250\t-->\t00:00:02,650\r\n测试\r\n",
            &Framerate::default(),
        )
        .unwrap();
    assert_eq!(file.events[0].text, "测试");
    assert_eq!(
        (file.events[0].start.ms(), file.events[0].end.ms()),
        (1250, 2650)
    );
}

#[test]
fn media_clock_applies_frame_rate_multiplier_subframes_and_tick_units() {
    let mut file = AssFile::new();
    let media = r#"<tt xmlns:ttp="http://www.w3.org/ns/ttml#parameter"
        ttp:frameRate="30" ttp:frameRateMultiplier="1000 1001" ttp:subFrameRate="2" ttp:tickRate="10000000">
        <body><p begin="10000000t" end="35000000t"><span begin="00:00:01:00.0" dur="15f">甲</span></p>
        <p begin="120f" dur="30f">乙</p><p begin="00:00:06:01.1" dur="500ms">丙</p></body></tt>"#;
    TtmlSubtitleFormat
        .read_str(&mut file, media, &Framerate::default())
        .unwrap();
    let times = file
        .events
        .iter()
        .map(|l| (l.start.raw_ms(), l.end.raw_ms()))
        .collect::<Vec<_>>();
    assert_eq!(times, [(1000, 3500), (4004, 5005), (6050, 6550)]);
    assert_eq!(file.events[0].text, r"{\kf50}甲");
    let exported = TtmlSubtitleFormat
        .write_string(&file, &Framerate::default())
        .unwrap();
    assert!(exported.contains(r#"begin="00:00:04.004" end="00:00:05.005""#));
    let fallback =
        r#"<tt frameRate="25" subFrameRate="4"><body><p begin="150t" dur="50t">字</p></body></tt>"#;
    TtmlSubtitleFormat
        .read_str(&mut file, fallback, &Framerate::default())
        .unwrap();
    assert_eq!(
        (file.events[0].start.ms(), file.events[0].end.ms()),
        (1500, 2000)
    );
    assert!(TtmlSubtitleFormat
        .read_str(
            &mut file,
            &fallback.replace("25", "0"),
            &Framerate::default()
        )
        .is_err());
}

#[test]
fn legacy_writers_refuse_to_corrupt_an_existing_file() {
    let dir = tempfile::tempdir().unwrap();
    let reg = FormatRegistry::new();
    for ext in ["srt", "ass", "stl"] {
        let path = dir.path().join(format!("原文.{ext}"));
        fs::write(&path, "previous contents").unwrap();
        let result = reg.get_writer(&path).unwrap().write_file(
            &source(),
            &path,
            &Framerate::default(),
            Some("windows-1252"),
        );
        assert!(result.is_err(), "{ext} must reject unrepresentable text");
        assert_eq!(fs::read_to_string(path).unwrap(), "previous contents");
    }
}

#[test]
fn xml_writers_match_encoding_bom_and_declaration() {
    let dir = tempfile::tempdir().unwrap();
    let reg = FormatRegistry::new();
    for ext in ["ttml", "dfxp", "ttxt"] {
        for (enc, mark) in [("UTF-16LE", [0xff, 0xfe]), ("UTF-16BE", [0xfe, 0xff])] {
            let path = dir.path().join(format!("字幕.{ext}"));
            reg.get_writer(&path)
                .unwrap()
                .write_file(&source(), &path, &Framerate::default(), Some(enc))
                .unwrap();
            let bytes = fs::read(&path).unwrap();
            assert!(bytes.starts_with(&mark));
            assert_eq!(aegisub_formats::looks_like_ttml(&bytes), ext != "ttxt");
            let xml = aegisub_formats::read_text_file(&path, None).unwrap();
            assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-16\"?>"));
            let mut file = AssFile::new();
            reg.get_reader(&path, None)
                .unwrap()
                .read_file(&mut file, &path, &Framerate::default(), None)
                .unwrap();
            assert_eq!(file.events[0].text, "字幕 A");
            #[cfg(target_os = "linux")]
            assert!(std::process::Command::new("python3")
                .args([
                    "-c",
                    "import xml.etree.ElementTree as et,sys; et.parse(sys.argv[1])"
                ])
                .arg(&path)
                .status()
                .unwrap()
                .success());
        }
    }
}
