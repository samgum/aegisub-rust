//! `aegisub-app`: Cross-platform `egui` / `eframe` GUI application for `aegisub-rust`
//! (SGMY Fork v3.5.1) targeting Windows, macOS, Linux, and Android (`aarch64-linux-android`
//! via `android-activity` `GameActivity`).

#[cfg(all(feature = "android", target_os = "android"))]
mod android;
#[cfg(any(test, all(feature = "android", target_os = "android")))]
mod android_document;
pub mod app;
pub mod async_jobs;
pub mod bridge;
mod fonts;
mod live_document;
mod media_audio;
mod media_index;
#[cfg(feature = "desktop")]
mod playback_check;
mod profile;
mod recovery;
#[cfg(feature = "desktop")]
mod screenshots;
mod shortcuts;
pub mod ui;

use std::path::PathBuf;

pub use app::{AegisubApp, AegisubAppState, DialogState, MkvTrackPickerState, MobileTab};
pub use async_jobs::{AsyncJobResult, CollabTransportDriver};
pub use bridge::{BridgeUiCommand, BridgeUiReply, BridgeUiRequest, GuiBridgeState};
pub use ui::icons::IconCache;

/// Initialize the global `tracing_subscriber` logger using `RUST_LOG` env-filter defaults.
pub fn init_tracing() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .try_init();
}

/// Normalize a raw startup intent / deep-link URI string (e.g. written by Android `MainActivity.kt`)
/// into an initial [`PathBuf`] target understood by [`AegisubAppState::handle_dropped_path`].
pub fn parse_pending_intent_content(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(stripped) = trimmed.strip_prefix("file://") {
        if stripped.is_empty() {
            return None;
        }
        return Some(PathBuf::from(stripped));
    }
    Some(PathBuf::from(trimmed))
}

/// Launch the desktop GUI application (Windows, macOS, Linux).
#[cfg(feature = "desktop")]
pub fn run_desktop(initial_file: Option<PathBuf>) -> eframe::Result {
    run_window(initial_file, None)
}

#[cfg(feature = "desktop")]
pub fn run_screenshot_suite(dir: PathBuf) -> eframe::Result {
    run_window(None, Some(dir))
}

#[cfg(feature = "desktop")]
pub fn run_playback_check(file: PathBuf, report: PathBuf) -> eframe::Result {
    run_window(Some(file), Some(report))
}

#[cfg(feature = "desktop")]
fn run_window(initial_file: Option<PathBuf>, suite: Option<PathBuf>) -> eframe::Result {
    let icon =
        eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/icons/aegisub.png"))
            .expect("embedded application icon");
    let capture = suite.is_some();
    let options = eframe::NativeOptions {
        persist_window: !capture,
        viewport: egui::ViewportBuilder::default()
            .with_icon(icon)
            .with_inner_size(if capture {
                [1680.0, 1050.0]
            } else {
                [1366.0, 840.0]
            })
            .with_min_inner_size([320.0, 420.0])
            .with_title("Aegisub-Rust (SGMY 3.5.1)"),
        ..Default::default()
    };

    eframe::run_native(
        if capture {
            "Aegisub-Rust Visual QA"
        } else {
            "Aegisub-Rust"
        },
        options,
        Box::new(move |cc| {
            if let (Some(file), Some(out)) = (&initial_file, &suite) {
                Ok(Box::new(playback_check::Check::new(
                    cc,
                    file.clone(),
                    out.clone(),
                )))
            } else if let Some(dir) = suite {
                Ok(Box::new(screenshots::Suite::new(cc, dir)))
            } else {
                Ok(Box::new(AegisubApp::new(cc, initial_file)))
            }
        }),
    )
}

/// Consume any pending file path or deep-link URI written by Android `MainActivity.kt`
/// (`AEGISUB_ANDROID_INITIAL_FILE` env var or `<internal_data_path>/pending_intent_uri.txt`).
#[cfg(all(feature = "android", target_os = "android"))]
fn consume_android_pending_intent(
    android_app: &winit::platform::android::activity::AndroidApp,
) -> Option<PathBuf> {
    if let Ok(env_val) = std::env::var("AEGISUB_ANDROID_INITIAL_FILE") {
        if let Some(p) = parse_pending_intent_content(&env_val) {
            return Some(p);
        }
    }
    if let Some(data_dir) = android_app.internal_data_path() {
        let intent_file = data_dir.join("pending_intent_uri.txt");
        if let Ok(content) = std::fs::read_to_string(&intent_file) {
            let _ = std::fs::remove_file(&intent_file);
            if let Some(p) = parse_pending_intent_content(&content) {
                return Some(p);
            }
        }
    }
    None
}

/// Android `GameActivity` native entry point (`aarch64-linux-android`).
#[cfg(all(feature = "android", target_os = "android"))]
#[no_mangle]
pub fn android_main(app: winit::platform::android::activity::AndroidApp) {
    use winit::platform::android::EventLoopBuilderExtAndroid;

    init_tracing();
    android::init(&app);
    let initial_file = consume_android_pending_intent(&app);

    let mut options = eframe::NativeOptions::default();
    options.event_loop_builder = Some(Box::new(move |builder| {
        builder.with_android_app(app);
    }));

    let _ = eframe::run_native(
        "Aegisub-Rust",
        options,
        Box::new(move |cc| Ok(Box::new(AegisubApp::new(cc, initial_file)))),
    );
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    use aegisub_ai::{AlignedLine, ReviewSuggestion, TranslateReport, TranslatedLine};
    use aegisub_ass::{AssDialogue, CommitType};
    use aegisub_collab::CollabUiEvent;
    use aegisub_commands::{DialogRequest, DisplayMode, TagHideMode, TranslationAssistantOp};
    use aegisub_core::update_checker::Release;
    use aegisub_core::Time;
    use aegisub_tools::ControlBridgeHandler;
    use aegisub_video::VisualTagEdit;
    use serde_json::json;

    use super::*;
    use crate::ui::edit_box::{build_syntax_layout_job, char_index_to_byte_offset};
    use crate::ui::grid::{
        compute_cps, cps_heat_color, format_grid_text, row_background_color, GridColumnVisibility,
    };
    use crate::ui::icons::EMBEDDED_ICONS;
    use crate::ui::video_box::{apply_visual_tag_edits, extract_visual_line_state};

    #[test]
    fn app_state_initializes_commands_menus_toolbars_and_selection() {
        let state = AegisubAppState::new_headless();
        // 339 builtin commands + bundled Automation 4 Lua macros
        assert!(state.registry.len() >= 344);
        assert!(state.menus.get("main").is_some());
        assert!(state.menus.get("grid_context").is_some());
        assert!(state.menus.get("video_context").is_some());
        assert!(state.toolbars.get("main").is_some());
        assert_eq!(state.ctx.selection.active_line_idx, Some(0));
        assert_eq!(state.ctx.display_mode, DisplayMode::SubsOnly);
        assert_eq!(state.mobile_tab, MobileTab::Grid);
    }

    #[test]
    fn layout_mode_switching_desktop_vs_android_and_display_modes() {
        let mut state = AegisubAppState::new_headless();

        // Adaptive threshold (< 860.0 triggers mobile touch layout on desktop)
        if !cfg!(target_os = "android") {
            assert!(!state.is_mobile_layout(1366.0));
            assert!(state.is_mobile_layout(720.0));
        }

        // Explicit override for deterministic testing
        state.force_mobile_layout = Some(true);
        assert!(state.is_mobile_layout(1920.0));
        state.mobile_tab = MobileTab::Tools;
        assert_eq!(state.mobile_tab.label(), "Tools");

        state.force_mobile_layout = Some(false);
        assert!(!state.is_mobile_layout(400.0));

        // Opening dummy video & blank audio switches DisplayMode cleanly
        state
            .ctx
            .load_video("?dummy:25:100:640:360:0:0:0:c")
            .expect("dummy video");
        assert_eq!(state.ctx.display_mode, DisplayMode::VideoSubs);

        state.execute_command("audio/open/blank");
        assert_eq!(state.ctx.display_mode, DisplayMode::Full);

        state.execute_command("app/display/subs");
        assert_eq!(state.ctx.display_mode, DisplayMode::SubsOnly);

        state.execute_command("app/display/audio_subs");
        assert_eq!(state.ctx.display_mode, DisplayMode::AudioSubs);
    }

    #[test]
    fn dialog_state_opens_and_closes_every_dialog_request_variant() {
        let mut state = AegisubAppState::new_headless();

        let all_requests = vec![
            DialogRequest::About,
            DialogRequest::Preferences,
            DialogRequest::Language,
            DialogRequest::Log,
            DialogRequest::Updates,
            DialogRequest::OpenSubtitles,
            DialogRequest::OpenSubtitlesCharset,
            DialogRequest::SaveSubtitlesAs,
            DialogRequest::OpenAutosave,
            DialogRequest::Properties,
            DialogRequest::Attachments,
            DialogRequest::Spellchecker,
            DialogRequest::FindReplace { replace: false },
            DialogRequest::FindReplace { replace: true },
            DialogRequest::OpenVideo,
            DialogRequest::DummyVideo,
            DialogRequest::VideoDetails,
            DialogRequest::JumpTo,
            DialogRequest::OpenAudio,
            DialogRequest::SaveAudioClip,
            DialogRequest::OpenKeyframes,
            DialogRequest::SaveKeyframes,
            DialogRequest::OpenTimecodes,
            DialogRequest::SaveTimecodes,
            DialogRequest::AutomationManager,
            DialogRequest::Export,
            DialogRequest::FontsCollector,
            DialogRequest::SelectLines,
            DialogRequest::ResampleResolution,
            DialogRequest::StyleManager,
            DialogRequest::StylingAssistant,
            DialogRequest::TimingPostProcessor,
            DialogRequest::KanjiTimer,
            DialogRequest::TranslationAssistant,
            DialogRequest::ShiftTimes,
            DialogRequest::PasteOver,
            DialogRequest::ColorPicker { target: 2 },
            DialogRequest::FontPicker,
            DialogRequest::LyricsScroll,
            DialogRequest::LrcTtmlEditor,
            DialogRequest::FixCommonErrors,
            DialogRequest::StitchTimings,
            DialogRequest::StyleOverlapCheck,
            DialogRequest::TextCleanup,
            DialogRequest::ChineseConvert,
            DialogRequest::PairCheck,
            DialogRequest::Furigana,
            DialogRequest::AiAnalysisSettings,
            DialogRequest::AiAnalysis,
            DialogRequest::AiTranslate,
            DialogRequest::AiReview,
            DialogRequest::AiTiming,
            DialogRequest::ControlBridge,
            DialogRequest::CollabHost,
            DialogRequest::CollabJoin,
            DialogRequest::CollabPanel,
            DialogRequest::CollabSaveCopy,
            DialogRequest::CustomAspectRatio,
            DialogRequest::OpenUrl("https://sgmy.org/".to_string()),
            DialogRequest::NewWindow,
            DialogRequest::Exit,
            DialogRequest::DetachedVideoToggle,
            DialogRequest::CloseWindow,
            DialogRequest::MinimizeWindow,
            DialogRequest::MaximizeWindow,
            DialogRequest::BringAllToFront,
            DialogRequest::HideApp,
            DialogRequest::HideOthers,
            DialogRequest::ShowAllApps,
            DialogRequest::FocusVideoSeek,
            DialogRequest::SaveFrameSnapshot {
                raw: false,
                subs_only: false,
            },
            DialogRequest::CopyFrameToClipboard {
                raw: true,
                subs_only: false,
            },
            DialogRequest::StylingAssistantAction {
                commit_and_next: false,
            },
            DialogRequest::TranslationAssistantAction(TranslationAssistantOp::InsertOriginal),
        ];

        for req in all_requests {
            state.ctx.push_dialog(req);
        }
        state.drain_pending_dialogs(None, false);

        assert!(state.dialogs.standard.about_open);
        assert!(state.dialogs.preferences.open);
        assert!(state.dialogs.standard.language_open);
        assert!(state.dialogs.standard.properties_open);
        assert!(state.dialogs.standard.search_replace_open);
        assert!(state.dialogs.standard.search_show_replace);
        assert!(state.dialogs.standard.color_picker_open);
        assert_eq!(state.dialogs.standard.color_target, 2);
        assert!(state.dialogs.sgmy.ai_settings_open);
        assert!(state.dialogs.sgmy.ai_translate_open);
        assert!(state.dialogs.sgmy.ai_review_open);
        assert!(state.dialogs.sgmy.ai_timing_open);
        assert!(state.dialogs.sgmy.lrc_editor_open);
        assert!(state.dialogs.sgmy.lyric_scroll_open);
        assert!(state.dialogs.sgmy.control_bridge_open);
        assert!(state.dialogs.sgmy.collab_panel_open);
        assert!(state.dialogs.file_modal.open);

        state.dialogs.close_all();
        assert!(!state.dialogs.standard.about_open);
        assert!(!state.dialogs.preferences.open);
        assert!(!state.dialogs.sgmy.lrc_editor_open);
        assert!(!state.dialogs.sgmy.control_bridge_open);
        assert!(!state.dialogs.file_modal.open);
        assert!(!state.dialogs.mkv_picker.open);
    }

    #[test]
    fn syntax_highlighted_layout_job_preserves_full_text_and_spans() {
        let sample = r"{\pos(640,360)\i1 comment}Hello\N世界{\p1}m 0 0 l 10 20{\p0}";
        let job = build_syntax_layout_job(sample, false, true, 14.0, 500.0);
        assert_eq!(job.text, sample);
        assert!(
            job.sections.len() >= 8,
            "expected multiple syntax sections, got {}",
            job.sections.len()
        );

        // Verify UTF-8 char index to byte offset conversion with CJK characters
        let s = "A世界B";
        assert_eq!(char_index_to_byte_offset(s, 0), 0);
        assert_eq!(char_index_to_byte_offset(s, 1), 1);
        assert_eq!(char_index_to_byte_offset(s, 2), 4);
        assert_eq!(char_index_to_byte_offset(s, 3), 7);
        assert_eq!(char_index_to_byte_offset(s, 4), 8);
    }

    #[test]
    fn grid_formatting_cps_and_row_tints() {
        let raw = r"{\an8\i1}Hello {\b1}World{\b0}!";
        assert_eq!(format_grid_text(raw, TagHideMode::Show, "☀"), raw);
        assert_eq!(
            format_grid_text(raw, TagHideMode::Simplify, "☀"),
            "☀Hello ☀World☀!"
        );
        assert_eq!(
            format_grid_text(raw, TagHideMode::Hide, "☀"),
            "Hello World!"
        );

        let mut line = AssDialogue::new();
        line.start = Time::new(0);
        line.end = Time::new(1000);
        line.text = r"{\i1}HelloWorld1234567890".to_string(); // 20 non-ws/non-punct chars in 1s -> 20 CPS
        let cps = compute_cps(&line);
        assert!((cps - 20.0).abs() < 0.01, "expected ~20 CPS, got {cps}");
        assert!(cps_heat_color(10.0, 15.0, 20.0).is_none());
        assert!(cps_heat_color(20.0, 15.0, 20.0).is_some());

        // Distinct row tints for selected, active, comment, in-frame, collision, overflow
        let c_normal = row_background_color(false, false, false, false, false, false, false, true);
        let c_sel = row_background_color(true, false, false, false, false, false, false, true);
        let c_act = row_background_color(true, true, false, false, false, false, false, true);
        let c_cmt = row_background_color(false, false, true, false, false, false, false, true);
        let c_ovr = row_background_color(false, false, false, false, false, true, false, true);
        assert_ne!(c_normal, c_sel);
        assert_ne!(c_sel, c_act);
        assert_ne!(c_normal, c_cmt);
        assert_ne!(c_normal, c_ovr);

        let cols = GridColumnVisibility::default();
        assert!(cols.line_num && cols.start && cols.end && cols.cps && cols.text);
    }

    #[test]
    fn visual_tool_extract_and_apply_tag_edits() {
        let mut state = AegisubAppState::new_headless();
        state.ctx.subs.file_mut().events[0].text = r"{\pos(100,200)\frz15}Hello".to_string();
        state.ctx.subs.commit("init", CommitType::DIAG_TEXT, None);

        let vis = extract_visual_line_state(
            0,
            &state.ctx.subs.file().events[0],
            true,
            true,
            1280.0,
            720.0,
        );
        assert!((vis.pos.x - 100.0).abs() < 1e-4);
        assert!((vis.pos.y - 200.0).abs() < 1e-4);
        assert!((vis.frz - 15.0).abs() < 1e-4);

        let changed = apply_visual_tag_edits(
            &mut state.ctx,
            &[VisualTagEdit {
                line_id: 0,
                tag: "\\pos".to_string(),
                value: "(320,180)".to_string(),
            }],
            Some("drag subtitle"),
        );
        assert!(changed);
        assert!(state.ctx.subs.file().events[0]
            .text
            .contains(r"\pos(320,180)"));
        assert!(!state.ctx.subs.file().events[0]
            .text
            .contains(r"\pos(100,200)"));
    }

    // ========================================================================
    // New Tests for Bundled PNG Icons, MKV Track Picker, Async Jobs, Bridge & Playback
    // ========================================================================

    #[test]
    fn icon_cache_decodes_all_embedded_pngs() {
        assert!(
            IconCache::embedded_count() >= 60,
            "expected >= 60 embedded icons, got {}",
            IconCache::embedded_count()
        );
        let cache = IconCache::new();
        assert_eq!(cache.cached_count(), 0);

        for &(key, _) in EMBEDDED_ICONS {
            let img = IconCache::decode_icon(key)
                .unwrap_or_else(|e| panic!("failed to decode embedded icon '{key}': {e}"));
            assert_eq!(img.size, [16, 16], "icon '{key}' should be 16x16");
            assert_eq!(img.pixels.len(), 16 * 16);
        }

        assert!(IconCache::decode_icon("nonexistent/icon/key").is_err());
    }

    fn ebml_vint_size(len: u64) -> Vec<u8> {
        if len < 0x7F {
            vec![0x80 | (len as u8)]
        } else if len < 0x3FFF {
            vec![0x40 | ((len >> 8) as u8), (len & 0xFF) as u8]
        } else {
            vec![
                0x20 | ((len >> 16) as u8),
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
            vec![
                (id >> 16) as u8,
                ((id >> 8) & 0xFF) as u8,
                (id & 0xFF) as u8,
            ]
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
        out.push(0x00);
        out.extend_from_slice(payload);
        out
    }

    fn build_test_mkv_bytes() -> Vec<u8> {
        let ass_header = "[Script Info]\nScriptType: v4.00+\nPlayResX: 1280\nPlayResY: 720\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\nStyle: Default,Arial,48,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,2,2,2,10,10,10,1\n";

        let mut t1 = Vec::new();
        t1.extend_from_slice(&ebml_uint(0xD7, 1));
        t1.extend_from_slice(&ebml_uint(0x83, 0x11));
        t1.extend_from_slice(&ebml_elem(0x86, b"S_TEXT/ASS"));
        t1.extend_from_slice(&ebml_elem(0x22B5_9C, b"eng"));
        t1.extend_from_slice(&ebml_elem(0x536E, b"English ASS"));
        t1.extend_from_slice(&ebml_elem(0x63A2, ass_header.as_bytes()));

        let mut t2 = Vec::new();
        t2.extend_from_slice(&ebml_uint(0xD7, 2));
        t2.extend_from_slice(&ebml_uint(0x83, 0x11));
        t2.extend_from_slice(&ebml_elem(0x86, b"S_TEXT/UTF8"));
        t2.extend_from_slice(&ebml_elem(0x22B5_9C, b"jpn"));
        t2.extend_from_slice(&ebml_elem(0x536E, b"Japanese SRT"));

        let mut tracks = ebml_elem(0xAE, &t1);
        tracks.extend_from_slice(&ebml_elem(0xAE, &t2));

        let mut bg1 = ebml_elem(
            0xA1,
            &ebml_block(1, 500, b"1,0,Default,Alice,0,0,0,,Track One ASS Line"),
        );
        bg1.extend_from_slice(&ebml_uint(0x9B, 1500));

        let mut bg2 = ebml_elem(0xA1, &ebml_block(2, 1000, b"Track Two SRT Line"));
        bg2.extend_from_slice(&ebml_uint(0x9B, 2000));

        let mut cluster = ebml_uint(0xE7, 1000);
        cluster.extend_from_slice(&ebml_elem(0xA0, &bg1));
        cluster.extend_from_slice(&ebml_elem(0xA0, &bg2));

        let ebml_header = ebml_elem(0x4282, b"matroska");
        let info = ebml_uint(0x2AD7_B1, 1_000_000);
        let mut segment = Vec::new();
        segment.extend_from_slice(&ebml_elem(0x1549_A966, &info));
        segment.extend_from_slice(&ebml_elem(0x1654_AE6B, &tracks));
        segment.extend_from_slice(&ebml_elem(0x1F43_B675, &cluster));

        let mut file = ebml_elem(0x1A45_DFA3, &ebml_header);
        file.extend_from_slice(&ebml_elem(0x1853_8067, &segment));
        file
    }

    #[test]
    fn mkv_track_picker_state_selection_keep_current_and_load_track() {
        let mut state = AegisubAppState::new_headless();
        state.ctx.subs.file_mut().events[0].text = "Original Subtitle".to_string();

        let mkv_path = std::env::temp_dir().join(format!(
            "aegisub_app_test_tracks_{}.mkv",
            std::process::id()
        ));
        std::fs::write(&mkv_path, build_test_mkv_bytes()).expect("write synthetic mkv");

        // Automatic prompts preserve existing subtitles. In a fresh project,
        // confirming without a selection must not import a track.
        let mut fresh = AegisubAppState::new_headless();
        assert!(fresh.dialogs.mkv_picker.auto_prompt(&mkv_path, &fresh.ctx));
        assert_eq!(fresh.dialogs.mkv_picker.selected_track, None);
        assert!(!fresh.dialogs.mkv_picker.confirm(&mut fresh.ctx));
        assert!(!state.dialogs.mkv_picker.auto_prompt(&mkv_path, &state.ctx));
        assert!(!state.dialogs.mkv_picker.open);

        // 1. Probing opens the selector dialog with both embedded tracks
        assert!(state
            .dialogs
            .mkv_picker
            .probe_video_path(&mkv_path, &state.ctx));
        assert!(state.dialogs.mkv_picker.open);
        assert_eq!(state.dialogs.mkv_picker.tracks.len(), 2);
        assert_eq!(
            state.dialogs.mkv_picker.tracks[0].display_name(),
            "1 (ASS, eng): English ASS"
        );
        assert_eq!(
            state.dialogs.mkv_picker.tracks[1].display_name(),
            "2 (SRT, jpn): Japanese SRT"
        );
        assert_eq!(state.dialogs.mkv_picker.selected_track, Some(1));

        // 2. Choosing None ("Do not load embedded subtitles") keeps current subtitles intact
        state.dialogs.mkv_picker.selected_track = None;
        assert!(!state.dialogs.mkv_picker.confirm(&mut state.ctx));
        assert!(!state.dialogs.mkv_picker.open);
        assert_eq!(state.ctx.subs.file().events[0].text, "Original Subtitle");

        // 3. Re-probe & select Track 2 (SRT) loads embedded subtitles cleanly
        assert!(state
            .dialogs
            .mkv_picker
            .probe_video_path(&mkv_path, &state.ctx));
        state.dialogs.mkv_picker.selected_track = Some(2);
        assert!(state.dialogs.mkv_picker.confirm(&mut state.ctx));
        assert!(!state.dialogs.mkv_picker.open);
        assert_eq!(state.ctx.subs.file().events.len(), 1);
        assert_eq!(state.ctx.subs.file().events[0].text, "Track Two SRT Line");
        assert!(state.ctx.subs.filename().is_none());

        // 4. Respects Video/Open Subtitles = false
        state.ctx.set_bool_option("Video/Open Subtitles", false);
        assert!(!state
            .dialogs
            .mkv_picker
            .probe_video_path(&mkv_path, &state.ctx));
        // The explicit command is independent of the automatic prompt policy.
        state.ctx.video_path = Some(mkv_path.clone());
        state.execute_command("subtitle/open/video");
        assert!(state.dialogs.mkv_picker.open);
        assert_eq!(state.ctx.subs.file().events[0].text, "Track Two SRT Line");

        let _ = std::fs::remove_file(&mkv_path);
    }

    #[test]
    fn async_job_result_polling_updates_ai_update_check_and_collab_state() {
        let mut state = AegisubAppState::new_headless();

        state.dialogs.sgmy.ai_busy = true;
        state.apply_async_job_result(AsyncJobResult::AiModels(Ok(vec![
            "deepseek-chat".to_string(),
            "gpt-4o".to_string(),
        ])));
        assert!(!state.dialogs.sgmy.ai_busy);
        assert_eq!(state.dialogs.sgmy.ai_fetched_models.len(), 2);

        state.dialogs.sgmy.ai_busy = true;
        state.apply_async_job_result(AsyncJobResult::AiTestConnection(Ok("200 OK".into())));
        assert!(!state.dialogs.sgmy.ai_busy);
        assert!(state.dialogs.sgmy.ai_status.contains("Connection OK"));

        state.dialogs.sgmy.ai_busy = true;
        state.apply_async_job_result(AsyncJobResult::AiAnalysis(Ok(
            "Subject + Verb analysis".into()
        )));
        assert_eq!(
            state.dialogs.sgmy.ai_analysis_result,
            "Subject + Verb analysis"
        );

        state.apply_async_job_result(AsyncJobResult::AiTranslate(Ok(TranslateReport {
            translations: vec![TranslatedLine {
                id: 1,
                original_raw: "Hello".into(),
                translated_restored: "你好".into(),
                formatted_output: "你好".into(),
            }],
            batches_completed: 1,
            refined_count: 0,
            used_compat_fallback: false,
        })));
        assert!(state.dialogs.sgmy.tr_last_report.is_some());
        assert!(state.dialogs.sgmy.tr_status.contains("Translated 1 line"));

        state.apply_async_job_result(AsyncJobResult::AiReview(Ok(vec![ReviewSuggestion {
            id: 1,
            original: "Helo".into(),
            suggested: "Hello".into(),
            reason: "Spelling".into(),
            selected: true,
        }])));
        assert_eq!(state.dialogs.sgmy.rev_suggestions.len(), 1);

        state.apply_async_job_result(AsyncJobResult::AiTiming(Ok(vec![AlignedLine {
            source_line_id: 1,
            start_ms: 1000,
            end_ms: 2500,
            text: "Timed line".into(),
        }])));
        assert_eq!(state.dialogs.sgmy.tm_last_lines.len(), 1);

        // UpdateCheck result
        state.dialogs.standard.version_check_busy = true;
        state.apply_async_job_result(AsyncJobResult::UpdateCheck(Ok(Some(Release {
            tag: "Aegisub-SGMY-3.5.2".into(),
            url: "https://github.com/samgum/Aegisub/releases/tag/Aegisub-SGMY-3.5.2".into(),
            name: "Aegisub SGMY 3.5.2".into(),
            description: "Bug fixes and improvements".into(),
        }))));
        assert!(!state.dialogs.standard.version_check_busy);
        assert_eq!(
            state
                .dialogs
                .standard
                .version_check_release
                .as_ref()
                .map(|r| r.tag.as_str()),
            Some("Aegisub-SGMY-3.5.2")
        );

        // Collab UI event
        state.apply_async_job_result(AsyncJobResult::CollabEvent(CollabUiEvent::StatusNotice(
            "Connected to peer".into(),
        )));
        assert_eq!(state.ctx.status_message, "Connected to peer");
    }

    #[test]
    fn gui_bridge_state_main_thread_marshaling_roundtrip() {
        let mut state = AegisubAppState::new_headless();
        let handler = Arc::clone(&state.bridge_handler);

        // Spawn a background thread mimicking tiny_http worker threads calling ControlBridgeHandler
        let worker = thread::spawn(move || {
            let status_before = handler.handle_status();
            let batch_res = handler.handle_lines_batch_edit(&json!({
                "commit_message": "bridge test edit",
                "ops": [
                    { "op": "update", "row": 1, "text": "Updated via Bridge" },
                    { "op": "insert", "start_ms": 5000, "end_ms": 8000, "text": "Inserted via Bridge" }
                ]
            }));
            let list_res = handler.handle_lines_list(&json!({ "from": 1, "limit": 10 }));
            let sel_res = handler.handle_lines_select(&json!({ "rows": [2], "active_row": 2 }));
            let style_res = handler.handle_styles_upsert(&json!({
                "name": "BridgeStyle",
                "font": "Noto Sans",
                "fontsize": 42
            }));
            let qa_res = handler.handle_qa_check(&json!({ "max_cps": 25.0 }));
            let undo_res = handler.handle_undo();
            let redo_res = handler.handle_redo();
            (
                status_before,
                batch_res,
                list_res,
                sel_res,
                style_res,
                qa_res,
                undo_res,
                redo_res,
            )
        });

        // Main thread drains bridge requests until the worker completes all 8 RPC calls
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut drained = 0usize;
        while drained < 8 && Instant::now() < deadline {
            drained += state.drain_bridge_requests();
            if drained < 8 {
                thread::sleep(Duration::from_millis(2));
            }
        }
        assert_eq!(drained, 8);

        let (status, batch, list, sel, style, qa, undo, redo) =
            worker.join().expect("bridge thread");
        assert_eq!(status["ok"], true);
        assert_eq!(status["line_count"], 1);
        assert_eq!(batch["ok"], true);
        assert_eq!(batch["updated"], 1);
        assert_eq!(batch["inserted"], 1);
        assert_eq!(batch["line_count"], 2);
        assert_eq!(list["matched"], 2);
        assert_eq!(sel["selected_count"], 1);
        assert_eq!(style["created"], true);
        assert_eq!(qa["ok"], true);
        assert_eq!(undo["undone"], true);
        assert_eq!(redo["redone"], true);

        // Live AppContext reflects the marshaled mutations directly
        assert_eq!(state.ctx.subs.file().events.len(), 2);
        assert_eq!(state.ctx.subs.file().events[0].text, "Updated via Bridge");
        assert_eq!(state.ctx.subs.file().events[1].text, "Inserted via Bridge");
        assert!(state.ctx.subs.file().get_style("BridgeStyle").is_some());

        // Timeout behavior when no UI thread drains requests
        let (timeout_handler, _rx) = GuiBridgeState::with_timeout(Duration::from_millis(25));
        let err_val = timeout_handler.handle_status();
        assert_eq!(err_val["ok"], false);
        assert!(err_val["error"]
            .as_str()
            .unwrap_or_default()
            .contains("timeout"));
    }

    #[test]
    fn synced_audio_video_playback_tick_advances_cursor_and_frames() {
        let mut state = AegisubAppState::new_headless();
        state
            .ctx
            .load_video("?dummy:25:200:320:240:0:0:0:c")
            .expect("dummy video");
        state.execute_command("audio/open/blank");

        assert!(state
            .ctx
            .audio
            .player()
            .and_then(|p| p.pull_handle())
            .is_some());
        state.execute_command("video/play");
        assert!(state.ctx.video.is_playing());
        assert!(state.ctx.audio.is_playing());

        let t0 = Instant::now();
        assert!(state.tick_playback(t0));
        let t1 = t0 + Duration::from_millis(120);
        assert!(state.tick_playback(t1));

        state.execute_command("video/stop");
        assert!(!state.ctx.video.is_playing());
        assert!(!state.ctx.audio.is_playing());
        assert!(!state.tick_playback(t1 + Duration::from_millis(20)));
    }

    #[test]
    fn android_pending_intent_uri_parsing_and_collab_deeplink_routing() {
        assert_eq!(parse_pending_intent_content("   \n "), None);
        assert_eq!(
            parse_pending_intent_content("file:///storage/emulated/0/ep01.ass\n"),
            Some(PathBuf::from("/storage/emulated/0/ep01.ass"))
        );
        assert_eq!(
            parse_pending_intent_content("aegisub://sync/ABCD1234#k=secret"),
            Some(PathBuf::from("aegisub://sync/ABCD1234#k=secret"))
        );

        let mut state = AegisubAppState::new_headless();
        let uri = parse_pending_intent_content("aegisub://sync/ABCD1234#k=secret").unwrap();
        state.handle_dropped_path(&uri);
        assert!(state.dialogs.sgmy.collab_join_open);
        assert_eq!(
            state.dialogs.sgmy.collab_join_target,
            "aegisub://sync/ABCD1234#k=secret"
        );
    }
}
