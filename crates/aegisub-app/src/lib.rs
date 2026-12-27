//! `aegisub-app`: Cross-platform `egui` / `eframe` GUI application for `aegisub-rust`
//! (SGMY Fork v3.5.1) targeting Windows, macOS, Linux, and Android (`aarch64-linux-android`
//! via `android-activity` `GameActivity`).

pub mod app;
pub mod ui;

pub use app::{AegisubApp, AegisubAppState, DialogState, MobileTab};

/// Launch the desktop GUI application (Windows, macOS, Linux).
#[cfg(feature = "desktop")]
pub fn run_desktop(initial_file: Option<std::path::PathBuf>) -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1366.0, 840.0])
            .with_min_inner_size([640.0, 480.0])
            .with_title("Aegisub-Rust (SGMY 3.5.1)"),
        ..Default::default()
    };

    eframe::run_native(
        "Aegisub-Rust",
        options,
        Box::new(move |cc| Ok(Box::new(AegisubApp::new(cc, initial_file)))),
    )
}

/// Android `GameActivity` native entry point (`aarch64-linux-android`).
#[cfg(all(feature = "android", target_os = "android"))]
#[no_mangle]
pub fn android_main(app: winit::platform::android::activity::AndroidApp) {
    use winit::platform::android::EventLoopBuilderExtAndroid;

    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .try_init();

    let mut options = eframe::NativeOptions::default();
    options.event_loop_builder = Some(Box::new(move |builder| {
        builder.with_android_app(app);
    }));

    let _ = eframe::run_native(
        "Aegisub-Rust",
        options,
        Box::new(|cc| Ok(Box::new(AegisubApp::new(cc, None)))),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use aegisub_ass::{AssDialogue, CommitType};
    use aegisub_commands::{DialogRequest, DisplayMode, TagHideMode, TranslationAssistantOp};
    use aegisub_core::Time;
    use aegisub_video::VisualTagEdit;

    use crate::ui::edit_box::{build_syntax_layout_job, char_index_to_byte_offset};
    use crate::ui::grid::{
        compute_cps, cps_heat_color, format_grid_text, row_background_color, GridColumnVisibility,
    };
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
        state
            .ctx
            .subs
            .commit("init", CommitType::DIAG_TEXT, None);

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
        assert!(state.ctx.subs.file().events[0].text.contains(r"\pos(320,180)"));
        assert!(!state.ctx.subs.file().events[0].text.contains(r"\pos(100,200)"));
    }
}
