//! `aegisub-commands`: Complete command registry, live [`AppContext`], all 339 built-in
//! Aegisub commands (259 static + 80 MRU), embedded upstream config/menu/toolbar/hotkey
//! resources, versioned hotkey migrations, and Automation 4 Lua macro command integration
//! for `aegisub-rust` (SGMY Fork v3.5.1).

pub mod builtins;
pub mod command;
pub mod context;
pub mod resources;

use thiserror::Error;

/// Unified error type for `aegisub-commands`.
#[derive(Debug, Error)]
pub enum CommandError {
    #[error("Command not found: {0}")]
    NotFound(String),

    #[error("Configuration error: {0}")]
    Config(String),

    #[error("Automation error: {0}")]
    Automation(String),

    #[error("Command execution error: {0}")]
    Execution(String),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Core error: {0}")]
    Core(#[from] aegisub_core::Error),

    #[error("ASS error: {0}")]
    Ass(#[from] aegisub_ass::Error),

    #[error("Subtitle format error: {0}")]
    Format(#[from] aegisub_formats::Error),

    #[error("Audio error: {0}")]
    Audio(#[from] aegisub_audio::AudioError),

    #[error("Video error: {0}")]
    Video(#[from] aegisub_video::VideoError),
}

/// Convenience `Result` alias using [`CommandError`].
pub type Result<T> = std::result::Result<T, CommandError>;

// Top-level re-exports
pub use command::{Command, CommandFlags, CommandRegistry, LuaMacroCommand};
pub use context::{
    AppContext, AudioScrollTarget, DialogRequest, DisplayMode, TagHideMode,
    TranslationAssistantOp, SUBTITLES_PROVIDERS,
};
pub use resources::{
    apply_hotkey_migrations, apply_hotkey_migrations_with_platform, MenuConfig, MenuEntry,
    ToolbarConfig, DEFAULT_CONFIG_JSON, DEFAULT_HOTKEY_JSON, DEFAULT_MENU_JSON,
    DEFAULT_MENU_PLATFORM_JSON, DEFAULT_MRU_JSON, DEFAULT_TOOLBAR_JSON,
};

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use aegisub_ass::{AssDialogue, CommitType};
    use aegisub_core::{Combo, Framerate, HotkeyMap, MruManager, OptionValue, Options, Time};
    use aegisub_video::{
        AspectRatioType, ColorSpaceInfo, ExternalFrameVideoProvider, ExternalVideoMetadata,
        VectorClipSubtool, VideoFrame, VisualToolKind,
    };

    use super::*;

    fn make_dialogue(start_ms: i32, end_ms: i32, text: &str) -> AssDialogue {
        let mut d = AssDialogue::new();
        d.start = Time::new(start_ms);
        d.end = Time::new(end_ms);
        d.text = text.to_string();
        d
    }

    fn attach_mock_video(ctx: &mut AppContext, frame_count: i32, fps: f64, keyframes: Vec<i32>) {
        let meta = ExternalVideoMetadata {
            frame_count,
            width: 1280,
            height: 720,
            dar: 16.0 / 9.0,
            fps: Framerate::from_fps(fps).unwrap(),
            keyframes,
            color_space: aegisub_core::HeaderColorspace::None,
            color_space_info: ColorSpaceInfo::default(),
            has_audio: false,
            decoder_name: "MockVideo".into(),
            wants_caching: false,
            warnings: vec![],
        };
        let prov = Arc::new(
            ExternalFrameVideoProvider::from_closure(meta, |n| {
                Ok(VideoFrame::new_solid(16, 16, n as u8, 0, 0, 255))
            })
            .unwrap(),
        );
        ctx.attach_video_provider(prov, None);
    }

    // ========================================================================
    // 1. Complete 339 Builtin Registry & Upstream Config Cross-Validation
    // ========================================================================

    #[test]
    fn all_339_builtins_registered_and_match_menus_toolbars_hotkeys() {
        let reg = CommandRegistry::with_builtins();
        assert_eq!(
            reg.len(),
            339,
            "Expected 259 static + 80 MRU = 339 builtin commands, got {}",
            reg.len()
        );

        // Verify all 5 MRU groups and all 80 MRU entries exist
        for group in [
            "recent/audio",
            "recent/keyframe",
            "recent/subtitle",
            "recent/timecodes",
            "recent/video",
        ] {
            assert!(reg.get(group).is_some(), "Missing recent group: {group}");
        }
        for prefix in [
            "recent/audio/",
            "recent/keyframes/",
            "recent/subtitle/",
            "recent/timecodes/",
            "recent/video/",
        ] {
            for i in 0..16 {
                let name = format!("{prefix}{i}");
                assert!(reg.get(&name).is_some(), "Missing MRU command: {name}");
            }
        }

        // Verify every command referenced in default_menu.json + default_menu_platform.json
        let menu = MenuConfig::load_default().expect("MenuConfig::load_default");
        assert!(menu.get("main").is_some());
        assert!(menu.get("main/file").is_some());
        assert!(menu.get("main/edit").is_some());
        assert!(menu.get("main/subtitle").is_some());
        assert!(menu.get("main/timing").is_some());
        assert!(menu.get("main/video").is_some());
        assert!(menu.get("main/audio").is_some());
        assert!(menu.get("main/tools").is_some());
        assert!(menu.get("main/collaboration").is_some());
        assert!(menu.get("main/view").is_some());
        assert!(menu.get("main/help").is_some());
        assert!(menu.get("grid_context").is_some());
        assert!(menu.get("video_context").is_some());

        let menu_cmds = menu.all_command_names();
        assert!(!menu_cmds.is_empty());
        for cmd in menu_cmds {
            assert!(
                reg.get(cmd).is_some(),
                "Menu command '{cmd}' is not registered in CommandRegistry"
            );
        }

        // Verify every command referenced in default_toolbar.json
        let toolbars = ToolbarConfig::load_default().expect("ToolbarConfig::load_default");
        assert!(toolbars.get("main").is_some());
        assert!(toolbars.get("audio").is_some());
        assert!(toolbars.get("video").is_some());
        assert!(toolbars.get("visual_tools").is_some());
        for cmd in toolbars.all_command_names() {
            assert!(
                reg.get(cmd).is_some(),
                "Toolbar command '{cmd}' is not registered in CommandRegistry"
            );
        }

        // Verify every command referenced in default_hotkey.json
        let hotkeys = HotkeyMap::from_json(DEFAULT_HOTKEY_JSON).expect("DEFAULT_HOTKEY_JSON");
        assert!(!hotkeys.combos().is_empty());
        for combo in hotkeys.combos() {
            let cmd = combo.cmd_name();
            assert!(
                reg.get(cmd).is_some(),
                "Hotkey command '{cmd}' (context '{}', key '{}') is not registered",
                combo.context(),
                combo.key_str()
            );
        }

        // Verify default_config.json and default_mru.json parse cleanly
        let opts = Options::load_defaults(None, DEFAULT_CONFIG_JSON).expect("DEFAULT_CONFIG_JSON");
        assert_eq!(opts.get_int("Timing/Default Duration").unwrap(), 3000);
        assert_eq!(opts.get_int("Audio/Playback Speed").unwrap(), 100);
        let mru = MruManager::load(None, DEFAULT_MRU_JSON, Some(&opts)).expect("DEFAULT_MRU_JSON");
        assert!(mru.get("Subtitle").unwrap().is_empty());
    }

    // ========================================================================
    // 2. Edit, Insert, Duplicate, Join, Split, Recombine, Undo/Redo
    // ========================================================================

    #[test]
    fn edit_insert_duplicate_join_split_undo_redo() {
        let reg = CommandRegistry::with_builtins();
        let mut ctx = AppContext::new_headless();

        ctx.subs.file_mut().events = vec![
            make_dialogue(1000, 3000, "Hello"),
            make_dialogue(4000, 6000, "World"),
        ];
        ctx.subs.commit("init", CommitType::NEW, None);
        ctx.selection.set_selection(BTreeSet::from([0]), Some(0));

        // Insert after
        reg.execute("subtitle/insert/after", &mut ctx).unwrap();
        assert_eq!(ctx.subs.file().events.len(), 3);
        assert_eq!(ctx.subs.file().events[1].start.ms(), 3000);
        assert_eq!(ctx.subs.file().events[1].end.ms(), 4000); // clamped to next start!
        assert_eq!(ctx.selection.active_line_idx, Some(1));

        // Duplicate line 0
        ctx.selection.set_selection(BTreeSet::from([0]), Some(0));
        reg.execute("edit/line/duplicate", &mut ctx).unwrap();
        assert_eq!(ctx.subs.file().events.len(), 4);
        assert_eq!(ctx.subs.file().events[1].text, "Hello");
        assert_ne!(ctx.subs.file().events[0].id, ctx.subs.file().events[1].id);

        // Join concatenate lines 0 & 1
        ctx.selection.set_selection(BTreeSet::from([0, 1]), Some(0));
        reg.execute("edit/line/join/concatenate", &mut ctx).unwrap();
        assert_eq!(ctx.subs.file().events.len(), 3);
        assert_eq!(ctx.subs.file().events[0].text, "Hello Hello");

        // Split at cursor (estimate times) at byte 5
        ctx.edit_sel_start = 5;
        ctx.edit_sel_end = 5;
        reg.execute("edit/line/split/estimate", &mut ctx).unwrap();
        assert_eq!(ctx.subs.file().events.len(), 4);
        assert_eq!(ctx.subs.file().events[0].text, "Hello");
        assert_eq!(ctx.subs.file().events[1].text, "Hello");
        assert_eq!(ctx.subs.file().events[0].end.ms(), 2000);
        assert_eq!(ctx.subs.file().events[1].start.ms(), 2000);

        // Join as karaoke, then split by karaoke
        ctx.selection.set_selection(BTreeSet::from([0, 1]), Some(0));
        reg.execute("edit/line/join/as_karaoke", &mut ctx).unwrap();
        assert_eq!(ctx.subs.file().events[0].text, r"{\k100}Hello{\k100}Hello");
        reg.execute("edit/line/split/by_karaoke", &mut ctx).unwrap();
        assert_eq!(ctx.subs.file().events[0].text, "Hello");
        assert_eq!(ctx.subs.file().events[1].text, "Hello");
        assert_eq!(ctx.subs.file().events[0].start.ms(), 1000);
        assert_eq!(ctx.subs.file().events[0].end.ms(), 2000);
        assert_eq!(ctx.subs.file().events[1].start.ms(), 2000);
        assert_eq!(ctx.subs.file().events[1].end.ms(), 3000);

        // Copy & Paste
        ctx.selection.set_selection(BTreeSet::from([0]), Some(0));
        reg.execute("edit/line/copy", &mut ctx).unwrap();
        assert!(ctx.clipboard_text.contains("Dialogue:"));
        let before_paste = ctx.subs.file().events.len();
        reg.execute("edit/line/paste", &mut ctx).unwrap();
        assert_eq!(ctx.subs.file().events.len(), before_paste + 1);

        // Undo & Redo with dynamic menu names
        let undo_cmd = reg.get("edit/undo").unwrap();
        assert!(undo_cmd.validate(&ctx));
        assert!(undo_cmd.menu_name(&ctx).contains("paste"));
        reg.execute("edit/undo", &mut ctx).unwrap();
        assert_eq!(ctx.subs.file().events.len(), before_paste);

        let redo_cmd = reg.get("edit/redo").unwrap();
        assert!(redo_cmd.validate(&ctx));
        assert!(redo_cmd.display_name(&ctx).contains("paste"));
        reg.execute("edit/redo", &mut ctx).unwrap();
        assert_eq!(ctx.subs.file().events.len(), before_paste + 1);

        // Clear text preserving override tags
        ctx.subs.file_mut().events[0].text = r"{\an8\i1}Styled text".into();
        ctx.selection.set_selection(BTreeSet::from([0]), Some(0));
        reg.execute("edit/clear/text", &mut ctx).unwrap();
        assert_eq!(ctx.subs.file().events[0].text, r"{\an8\i1}");
    }

    // ========================================================================
    // 3. Bold / Italic / Underline / Strikeout Toggle
    // ========================================================================

    #[test]
    fn style_bold_italic_toggle_at_cursor_and_selection() {
        let reg = CommandRegistry::with_builtins();
        let mut ctx = AppContext::new_headless();

        ctx.subs.file_mut().events = vec![make_dialogue(0, 2000, "Hello World")];
        ctx.subs.commit("init", CommitType::NEW, None);
        ctx.selection.set_selection(BTreeSet::from([0]), Some(0));

        // Select "World" (bytes 6..11) and toggle bold
        ctx.edit_sel_start = 6;
        ctx.edit_sel_end = 11;
        reg.execute("edit/style/bold", &mut ctx).unwrap();
        assert_eq!(ctx.subs.file().events[0].text, r"Hello {\b1}World{\b0}");

        // Toggle italic at cursor 0
        ctx.edit_sel_start = 0;
        ctx.edit_sel_end = 0;
        reg.execute("edit/style/italic", &mut ctx).unwrap();
        assert_eq!(
            ctx.subs.file().events[0].text,
            r"{\i1}Hello {\b1}World{\b0}"
        );

        // Toggling italic again at the same spot switches \i1 -> \i0 in-place
        reg.execute("edit/style/italic", &mut ctx).unwrap();
        assert_eq!(
            ctx.subs.file().events[0].text,
            r"{\i0}Hello {\b1}World{\b0}"
        );
    }

    // ========================================================================
    // 4. Grid Sort, Swap, Move Up/Down, Tag Hiding
    // ========================================================================

    #[test]
    fn grid_sort_swap_move_and_tag_hiding() {
        let reg = CommandRegistry::with_builtins();
        let mut ctx = AppContext::new_headless();

        ctx.subs.file_mut().events = vec![
            make_dialogue(3000, 4000, "C"),
            make_dialogue(1000, 2000, "A"),
            make_dialogue(2000, 3000, "B"),
        ];
        ctx.subs.commit("init", CommitType::NEW, None);

        // Sort all by start
        reg.execute("grid/sort/start", &mut ctx).unwrap();
        let texts: Vec<&str> = ctx.subs.file().events.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, vec!["A", "B", "C"]);

        // Swap lines 0 and 2
        ctx.selection.set_selection(BTreeSet::from([0, 2]), Some(0));
        assert!(reg.validate("grid/swap", &ctx));
        reg.execute("grid/swap", &mut ctx).unwrap();
        let texts: Vec<&str> = ctx.subs.file().events.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, vec!["C", "B", "A"]);

        // Move line 2 up -> becomes index 1
        ctx.selection.set_selection(BTreeSet::from([2]), Some(2));
        reg.execute("grid/move/up", &mut ctx).unwrap();
        let texts: Vec<&str> = ctx.subs.file().events.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, vec!["C", "A", "B"]);
        assert_eq!(ctx.selection.active_line_idx, Some(1));

        // Move line 1 down -> back to index 2
        reg.execute("grid/move/down", &mut ctx).unwrap();
        let texts: Vec<&str> = ctx.subs.file().events.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, vec!["C", "B", "A"]);

        // Cycle tag hiding mode (default Simplify -> Hide -> Show -> Simplify)
        assert_eq!(ctx.tag_hide_mode, TagHideMode::Simplify);
        assert!(reg.is_active("grid/tags/simplify", &ctx));
        reg.execute("grid/tag/cycle_hiding", &mut ctx).unwrap();
        assert_eq!(ctx.tag_hide_mode, TagHideMode::Hide);
        assert!(reg.is_active("grid/tags/hide", &ctx));
        reg.execute("grid/tag/cycle_hiding", &mut ctx).unwrap();
        assert_eq!(ctx.tag_hide_mode, TagHideMode::Show);
        assert!(reg.is_active("grid/tags/show", &ctx));
    }

    // ========================================================================
    // 5. Timing: Continuous, Lead-in/out, Length/Start, Snap Video/Scene
    // ========================================================================

    #[test]
    fn timing_continuous_lead_and_video_snapping() {
        let reg = CommandRegistry::with_builtins();
        let mut ctx = AppContext::new_headless();

        ctx.subs.file_mut().events = vec![
            make_dialogue(1000, 2000, "One"),
            make_dialogue(2500, 4000, "Two"),
        ];
        ctx.subs.commit("init", CommitType::NEW, None);

        // Continuous start on lines 0 & 1 sets line 1's start to line 0's end (2000)
        ctx.selection.set_selection(BTreeSet::from([0, 1]), Some(0));
        assert!(reg.validate("time/continuous/start", &ctx));
        reg.execute("time/continuous/start", &mut ctx).unwrap();
        assert_eq!(ctx.subs.file().events[1].start.ms(), 2000);

        // Lead-in & lead-out with autocommit
        ctx.selection.set_selection(BTreeSet::from([0]), Some(0));
        ctx.sync_audio_timing_from_selection();
        reg.execute("audio/opt/autocommit", &mut ctx).unwrap();
        assert!(ctx.audio_autocommit);
        reg.execute("time/lead/both", &mut ctx).unwrap();
        assert_eq!(ctx.subs.file().events[0].start.ms(), 900); // 1000 - 100
        assert_eq!(ctx.subs.file().events[0].end.ms(), 2350); // 2000 + 350

        // Modify start (+1 cs = +10ms) and length (+1 cs = +10ms)
        reg.execute("time/start/increase", &mut ctx).unwrap();
        reg.execute("time/length/increase", &mut ctx).unwrap();
        assert_eq!(ctx.subs.file().events[0].start.ms(), 910);
        assert_eq!(ctx.subs.file().events[0].end.ms(), 2360);

        // Attach 25fps mock video with keyframes [0, 25, 100] and snap to scene at frame 50
        attach_mock_video(&mut ctx, 200, 25.0, vec![0, 25, 100]);
        ctx.video.jump_to_frame(50);
        reg.execute("time/snap/scene", &mut ctx).unwrap();
        assert!(ctx.subs.file().events[0].start.ms() >= 980);
        assert!(ctx.subs.file().events[0].end.ms() >= 3900);
    }

    // ========================================================================
    // 6. Video, Visual Tools, Audio Playback Speed & Display Modes
    // ========================================================================

    #[test]
    fn video_visual_tools_audio_speed_and_display_modes() {
        let reg = CommandRegistry::with_builtins();
        let mut ctx = AppContext::new_headless();

        // Video commands disabled before loading video
        assert!(!reg.validate("video/tool/drag", &ctx));
        assert!(!reg.validate("video/zoom/200", &ctx));

        attach_mock_video(&mut ctx, 100, 25.0, vec![0, 50]);
        assert_eq!(ctx.display_mode, DisplayMode::VideoSubs);
        assert!(reg.validate("video/tool/drag", &ctx));

        // Switch visual tool + vector clip subtools
        reg.execute("video/tool/rotate/z", &mut ctx).unwrap();
        assert_eq!(ctx.visual_tool.tool(), VisualToolKind::RotateZ);
        assert!(reg.is_active("video/tool/rotate/z", &ctx));

        reg.execute("video/tool/vclip/bicubic", &mut ctx).unwrap();
        assert_eq!(ctx.visual_tool.tool(), VisualToolKind::VectorClip);
        assert_eq!(
            ctx.visual_tool.vector_clip_subtool(),
            VectorClipSubtool::Bicubic
        );
        assert!(reg.is_active("video/tool/vclip/bicubic", &ctx));

        // Video zoom & aspect ratio
        reg.execute("video/zoom/200", &mut ctx).unwrap();
        assert!((ctx.video.zoom() - 2.0).abs() < 1e-6);
        assert!(reg.is_active("video/zoom/200", &ctx));
        reg.execute("video/zoom/in", &mut ctx).unwrap();
        assert!((ctx.video.zoom() - 2.125).abs() < 1e-6);

        reg.execute("video/aspect/cinematic", &mut ctx).unwrap();
        assert_eq!(ctx.video.aspect_ratio_type(), AspectRatioType::Cinematic);

        // Open blank dummy audio -> Full display mode
        reg.execute("audio/open/blank", &mut ctx).unwrap();
        assert!(ctx.audio.provider().is_some());
        assert_eq!(ctx.display_mode, DisplayMode::Full);
        assert!(reg.is_active("app/display/full", &ctx));

        // Switch to SubsOnly view and back to AudioSubs
        reg.execute("app/display/subs", &mut ctx).unwrap();
        assert_eq!(ctx.display_mode, DisplayMode::SubsOnly);
        reg.execute("app/display/audio_subs", &mut ctx).unwrap();
        assert_eq!(ctx.display_mode, DisplayMode::AudioSubs);

        // Playback speed increase / decrease across upstream presets (100 -> 125 -> 150 -> 125)
        reg.execute("audio/playback/speed/increase", &mut ctx).unwrap();
        assert_eq!(ctx.options.get_int("Audio/Playback Speed").unwrap(), 125);
        assert!((ctx.audio.playback_speed() - 1.25).abs() < 1e-6);
        reg.execute("audio/playback/speed/increase", &mut ctx).unwrap();
        assert_eq!(ctx.options.get_int("Audio/Playback Speed").unwrap(), 150);
        reg.execute("audio/playback/speed/decrease", &mut ctx).unwrap();
        assert_eq!(ctx.options.get_int("Audio/Playback Speed").unwrap(), 125);

        // Dialog request queuing
        reg.execute("tool/ai/translate", &mut ctx).unwrap();
        reg.execute("tool/lyrics/lrc_ttml_editor", &mut ctx).unwrap();
        reg.execute("collab/host", &mut ctx).unwrap();
        let dialogs = ctx.take_dialogs();
        assert_eq!(
            dialogs,
            vec![
                DialogRequest::AiTranslate,
                DialogRequest::LrcTtmlEditor,
                DialogRequest::CollabHost,
            ]
        );
    }

    // ========================================================================
    // 7. Hotkey Migrations (1:1 port of upstream src/hotkey.cpp)
    // ========================================================================

    #[test]
    fn hotkey_migrations_port_upstream_behavior() {
        let mut hk = HotkeyMap::new();
        hk.insert(Combo::new("Audio", "audio/playback/speed/increase", "Ctrl-Up"));
        hk.insert(Combo::new("Audio", "audio/playback/speed/decrease", "Ctrl-Down"));
        hk.insert(Combo::new("Default", "edit/line/duplicate/shift", "Ctrl-D"));

        let mut opts = Options::default();
        opts.insert(
            "App/Hotkey Migrations",
            OptionValue::ListString(vec!["placeholder".into()]),
        );

        apply_hotkey_migrations_with_platform(&mut hk, &mut opts, true);

        // 7035
        assert_eq!(hk.scan("Audio", "R", true), Some("audio/play/line"));
        // 7070
        assert_eq!(
            hk.scan("Subtitle Edit Box", "Alt-1", true),
            Some("edit/color/primary")
        );
        assert_eq!(
            hk.scan("Subtitle Edit Box", "Alt-4", true),
            Some("edit/color/shadow")
        );
        // audio/playback/speed removed Ctrl-Up/Down and installed Ctrl-Shift-Up/Down
        assert_eq!(hk.scan("Audio", "Ctrl-Up", true), None);
        assert_eq!(hk.scan("Audio", "Ctrl-Down", true), None);
        assert_eq!(
            hk.scan("Audio", "Ctrl-Shift-Up", true),
            Some("audio/playback/speed/increase")
        );
        assert_eq!(
            hk.scan("Audio", "Ctrl-Shift-Down", true),
            Some("audio/playback/speed/decrease")
        );
        // duplicate -> split renamed both shift and shift_back
        assert_eq!(hk.scan("Default", "Ctrl-D", true), Some("edit/line/split/before"));
        assert_eq!(
            hk.scan("Default", "Ctrl-Shift-D", true),
            Some("edit/line/split/after")
        );
        // macOS app/minimize
        assert_eq!(hk.scan("Default", "Ctrl-M", true), Some("app/minimize"));

        let applied = opts
            .get("App/Hotkey Migrations")
            .unwrap()
            .as_list_string()
            .unwrap();
        for expected in [
            "7035",
            "7070",
            "edit/line/duplicate/shift_back",
            "audio/playback/speed",
            "duplicate -> split",
            "app/minimize",
        ] {
            assert!(
                applied.iter().any(|m| m == expected),
                "Missing migration marker: {expected}"
            );
        }
    }

    // ========================================================================
    // 8. Automation 4 Lua Macro Command Integration & File I/O Round-Trip
    // ========================================================================

    #[test]
    fn lua_macro_registration_and_file_save_load_roundtrip() {
        let mut reg = CommandRegistry::with_builtins();
        let mut ctx = AppContext::new_headless();

        let macro_count = reg.register_lua_macros(&ctx.automation);
        assert!(macro_count >= 5, "Expected bundled Lua macros, got {macro_count}");
        assert!(reg.get("automation/lua/strip-tags/Strip tags").is_some());

        ctx.subs.file_mut().events = vec![make_dialogue(0, 2000, r"{\i1\b1}Hello World")];
        ctx.subs.commit("setup", CommitType::NEW, None);
        ctx.selection.set_selection(BTreeSet::from([0]), Some(0));

        reg.execute("automation/lua/strip-tags/Strip tags", &mut ctx)
            .unwrap();
        assert_eq!(ctx.subs.file().events[0].text, "Hello World");

        // Save & reload through AppContext + MRU recent/subtitle/0
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("roundtrip.ass");
        ctx.save_subtitles(Some(&path)).unwrap();
        assert!(!ctx.subs.is_modified());

        reg.execute("subtitle/new", &mut ctx).unwrap();
        assert_eq!(ctx.subs.file().events[0].text, "");

        reg.execute("recent/subtitle/0", &mut ctx).unwrap();
        assert_eq!(ctx.subs.file().events[0].text, "Hello World");
    }
}
