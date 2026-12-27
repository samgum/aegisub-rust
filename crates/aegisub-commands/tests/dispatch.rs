//! Run command handlers against isolated documents. Record a narrow observation,
//! never infer parity from an unchanged result or a queued dialog.
use aegisub_ass::{AssDialogue, CommitType};
use aegisub_commands::{AppContext, CommandRegistry};
use aegisub_core::{Framerate, Time};
use std::path::Path;

fn prepare(ctx: &mut AppContext, name: &str, dir: &Path) {
    ctx.subs.file_mut().events.clear();
    for i in 0..3 {
        let mut ev = AssDialogue::new();
        ev.start = Time::new(i * 1200);
        ev.end = Time::new(i * 1200 + 1800);
        ev.text = format!("Line {i} · 字幕");
        ctx.subs.file_mut().events.push(ev);
    }
    ctx.subs.commit("seed", CommitType::DIAG_FULL, None);
    ctx.selection
        .set_selection([0, 1].into_iter().collect(), Some(1));
    ctx.clipboard_text = "A\nB".into();
    ctx.load_video("?dummy:25:250:160:90:30:40:50:c").unwrap();
    ctx.video.jump_to_frame(35);
    ctx.video.set_keyframes(vec![0, 25, 50, 75]);
    ctx.load_audio("dummy-audio:noise?").unwrap();
    ctx.sync_audio_timing_from_selection();
    match name {
        "app/display/full" => ctx.display_mode = aegisub_commands::DisplayMode::SubsOnly,
        "keyframe/close" | "keyframe/save" => ctx.load_keyframes(&dir.join("keys.txt")).unwrap(),
        "timecode/close" => ctx.load_timecodes(&dir.join("times.txt")).unwrap(),
        "video/stop" => ctx.video.play(),
        "video/reset_pan" => ctx.video.set_pan_offset(12.0, 15.0),
        "video/zoom/100" => ctx.video.set_zoom(0.5),
        "video/aspect/default" => ctx
            .video
            .set_aspect_ratio_type(aegisub_video::AspectRatioType::Wide),
        "video/tool/cross" => ctx
            .visual_tool
            .set_tool(aegisub_video::VisualToolKind::Drag),
        "audio/scroll/left" => ctx.audio_scroll_offset_px = 500,
        "audio/stop" => ctx.audio.play_to_end(100),
        "audio/view/spectrum" => ctx.audio_spectrum_mode = false,
        "audio/commit/stay" => ctx.audio_dialogue_timing.add_lead_in(),
        "grid/tags/simplify" => ctx.tag_hide_mode = aegisub_commands::TagHideMode::Show,
        "grid/move/up" => ctx
            .selection
            .set_selection([1].into_iter().collect(), Some(1)),
        "collab/unlock_selected" => ctx.collab_locked_lines.extend([0, 1]),
        "edit/line/split/by_karaoke" => {
            ctx.subs.file_mut().events[1].text = r"{\k25}一{\k30}二".into()
        }
        "time/snap/scene" => ctx.keyframes = vec![0, 25, 50, 75],
        _ => {}
    }
    if name == "edit/redo" {
        ctx.subs.undo();
    }
    if name.starts_with("collab/") {
        ctx.collab_active = true;
        ctx.collab_voice_url = Some("https://example.invalid/voice".into());
    }
    ctx.translation_assistant_open = true;
    ctx.styling_assistant_open = true;
    if name.starts_with("video/tool/vclip/") {
        ctx.visual_tool
            .set_tool(aegisub_video::VisualToolKind::VectorClip);
    }
    if name == "video/tool/vclip/drag" {
        ctx.visual_tool
            .set_vector_clip_subtool(aegisub_video::VectorClipSubtool::Line);
    }
    if matches!(name, "am/reload" | "am/reload/autoload") {
        ctx.automation.add_autoload_dir(dir);
    }
    if matches!(name, "audio/open/video" | "subtitle/open/video") {
        let filename = if name == "audio/open/video" {
            "audio.mp4"
        } else {
            "tracks.mkv"
        };
        let path = dir.join(filename);
        if path.exists() {
            ctx.load_video(path.to_str().unwrap()).unwrap();
        }
    }
    if let Some(rest) = name.strip_prefix("recent/") {
        if let Some((kind, index)) = rest.split_once('/') {
            let i: usize = index.parse().unwrap();
            let (list, entry) = match kind {
                "audio" => ("Audio", "dummy-audio:silence?".to_owned()),
                "video" => ("Video", "?dummy:25:200:320:180:0:0:0:c".to_owned()),
                "subtitle" => (
                    "Subtitle",
                    dir.join("test.ass").to_string_lossy().into_owned(),
                ),
                "keyframes" => (
                    "Keyframes",
                    dir.join("keys.txt").to_string_lossy().into_owned(),
                ),
                "timecodes" => (
                    "Timecodes",
                    dir.join("times.txt").to_string_lossy().into_owned(),
                ),
                _ => panic!("unknown MRU group {kind}"),
            };
            ctx.mru.add(list, entry.clone()).unwrap();
            for n in 0..i {
                ctx.mru.add(list, format!("unused-{n}")).unwrap();
            }
            assert_eq!(ctx.mru.get_entry(list, i).unwrap(), entry);
        }
    }
    ctx.status_message.clear();
}

fn state(ctx: &AppContext) -> String {
    format!(
        "{:?}",
        (
            (
                ctx.subs.commit_id(),
                ctx.selection.sorted_selection(),
                ctx.selection.active_line_idx,
                ctx.pending_dialogs.len(),
                ctx.clipboard_text.as_str()
            ),
            (
                ctx.video.frame_n(),
                ctx.video.pan_offset(),
                ctx.video.is_loaded(),
                ctx.video.is_playing(),
                ctx.video.zoom(),
                ctx.video.aspect_ratio_type(),
                ctx.video_detached,
                ctx.video_overscan,
                ctx.video_autoscroll,
                ctx.visual_tool.tool(),
                ctx.visual_tool.vector_clip_subtool()
            ),
            (
                ctx.audio.is_playing(),
                ctx.active_audio_primary_range().begin(),
                ctx.active_audio_primary_range().end(),
                ctx.audio_spectrum_mode,
                ctx.audio_path.as_deref(),
                ctx.audio.playback_speed(),
                ctx.audio_scroll_offset_px,
                ctx.audio_scroll_request,
                ctx.karaoke_mode
            ),
            (
                ctx.display_mode,
                ctx.tag_hide_mode,
                ctx.show_toolbar,
                ctx.global_hotkeys,
                ctx.collab_active,
                &ctx.collab_locked_lines,
                ctx.keyframes_from_file,
                ctx.timecodes_from_file
            ),
            ctx.options.to_json_string().unwrap(),
        )
    )
}

#[test]
fn dispatch_all_builtins_and_verify_every_recent_target() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    std::fs::write(
        dir.join("test.ass"),
        include_bytes!("../../../assets/samples/harbour.ass"),
    )
    .unwrap();
    aegisub_core::keyframe::save_keyframes(&dir.join("keys.txt"), &[0, 15, 32]).unwrap();
    Framerate::from_fps(25.0)
        .unwrap()
        .save(&dir.join("times.txt"), 120)
        .unwrap();
    std::fs::write(dir.join("audit.lua"),"script_name='Audit'\naegisub.register_macro('Audit', 'probe', function(subs,sel) return sel end)").unwrap();
    #[cfg(target_os = "linux")]
    if std::env::var_os("GITHUB_ACTIONS").is_some() {
        for ext in ["audio.mp4", "tracks.mkv"] {
            let mut cmd = std::process::Command::new("ffmpeg");
            cmd.current_dir(dir).args([
                "-nostdin",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=160x90:rate=24",
            ]);
            if ext == "audio.mp4" {
                cmd.args([
                    "-f",
                    "lavfi",
                    "-i",
                    "anullsrc=cl=mono:r=44100",
                    "-c:a",
                    "aac",
                ]);
            } else {
                cmd.args(["-i", "test.ass", "-c:s", "ass"]);
            }
            assert!(cmd
                .args(["-t", "1", "-c:v", "libx264", ext])
                .status()
                .unwrap()
                .success());
        }
    }
    let reg = CommandRegistry::with_builtins();
    let mut names = reg.all_names();
    names.sort_unstable();
    let mut rows = String::from("command\tobservation\n");
    let mut recent = 0;
    for name in names {
        let mut ctx = AppContext::new_headless();
        prepare(&mut ctx, name, dir);
        let before = state(&ctx);
        let macros = ctx.automation.all_macros().len();
        let enabled = reg.validate(name, &ctx);
        let result = reg.execute(name, &mut ctx);
        let observation =
            if let Some((kind, _)) = name.strip_prefix("recent/").and_then(|s| s.split_once('/')) {
                assert!(enabled && result.is_ok(), "{name}");
                match kind {
                    "audio" => assert_eq!(
                        ctx.audio_path.as_deref(),
                        Some(Path::new("dummy-audio:silence?"))
                    ),
                    "video" => assert_eq!(ctx.video.frame_count(), 200),
                    "subtitle" => assert_eq!(ctx.subs.file().events.len(), 15),
                    "keyframes" => assert_eq!(ctx.keyframes, [0, 15, 32]),
                    "timecodes" => assert!(ctx.timecodes_from_file),
                    _ => unreachable!(),
                }
                recent += 1;
                "recent-target-verified"
            } else if matches!(name, "am/reload" | "am/reload/autoload") {
                assert_eq!(ctx.automation.all_macros().len(), macros + 1);
                "autoload-verified"
            } else if dir.join("tracks.mkv").exists() && name == "subtitle/open/video" {
                assert!(enabled && result.is_ok(), "{result:?}");
                assert!(ctx.subs.file().events[0].text.contains("渡船"));
                "embedded-subtitles-verified"
            } else if dir.join("audio.mp4").exists() && name == "audio/open/video" {
                assert!(enabled && result.is_ok(), "{result:?}");
                assert!(ctx.audio.duration_ms() < 2000 && ctx.audio.duration_ms() > 500);
                "embedded-audio-verified"
            } else if name.starts_with("recent/") {
                "menu-group"
            } else if !enabled {
                "disabled-in-fixture"
            } else if result.is_err() {
                "handler-error"
            } else if !ctx.pending_dialogs.is_empty() {
                "request-queued"
            } else if before != state(&ctx) {
                "observable-change"
            } else if !ctx.status_message.is_empty() {
                "status-needs-review"
            } else {
                "no-observed-change"
            };
        rows.push_str(&format!("{name}\t{observation}\n"));
    }
    assert_eq!(recent, 80);
    assert_eq!(rows.lines().count(), 340);
    if let Ok(file) = std::env::var("AEGISUB_DISPATCH_REPORT") {
        std::fs::write(file, rows).unwrap();
    }
}
