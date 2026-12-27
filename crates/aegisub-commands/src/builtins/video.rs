//! Category `video` — 41 commands (open/close/dummy/details, detach, overscan, autoscroll,
//! reset_pan, focus_seek, copy_coords, subs_provider cycle, play/play_line/stop, jump,
//! frame nav, frame save/copy, aspect x5, zoom x5).

use aegisub_core::TimeMode;
use aegisub_video::AspectRatioType;

use crate::builtins::reg_static;
use crate::command::{CommandFlags, CommandRegistry};
use crate::context::{AppContext, DialogRequest, SUBTITLES_PROVIDERS};

fn video_loaded(ctx: &AppContext) -> bool {
    ctx.video.is_loaded()
}

fn video_attached(ctx: &AppContext) -> bool {
    ctx.video.is_loaded() && !ctx.video_detached
}

pub fn register(reg: &mut CommandRegistry) {
    // 1. video/aspect/cinematic
    reg_static(
        reg,
        "video/aspect/cinematic",
        "&Cinematic (2.35)",
        "Cinematic (2.35)",
        "Force video to 2.35 aspect ratio",
        None,
        CommandFlags::VALIDATE | CommandFlags::RADIO,
        Some(video_loaded),
        Some(|ctx| ctx.video.aspect_ratio_type() == AspectRatioType::Cinematic),
        |ctx| {
            ctx.video.stop();
            ctx.video.set_aspect_ratio_type(AspectRatioType::Cinematic);
            ctx.set_display_mode(Some(true), None);
            Ok(())
        },
    );

    // 2. video/aspect/custom
    reg_static(
        reg,
        "video/aspect/custom",
        "C&ustom...",
        "Custom",
        "Force video to a custom aspect ratio",
        None,
        CommandFlags::VALIDATE | CommandFlags::RADIO,
        Some(video_loaded),
        Some(|ctx| ctx.video.aspect_ratio_type() == AspectRatioType::Custom),
        |ctx| {
            ctx.video.stop();
            ctx.push_dialog(DialogRequest::CustomAspectRatio);
            Ok(())
        },
    );

    // 3. video/aspect/default
    reg_static(
        reg,
        "video/aspect/default",
        "&Default",
        "Default",
        "Use video's original aspect ratio",
        None,
        CommandFlags::VALIDATE | CommandFlags::RADIO,
        Some(video_loaded),
        Some(|ctx| ctx.video.aspect_ratio_type() == AspectRatioType::Default),
        |ctx| {
            ctx.video.stop();
            ctx.video.set_aspect_ratio_type(AspectRatioType::Default);
            ctx.set_display_mode(Some(true), None);
            Ok(())
        },
    );

    // 4. video/aspect/full
    reg_static(
        reg,
        "video/aspect/full",
        "&Fullscreen (4:3)",
        "Fullscreen (4:3)",
        "Force video to 4:3 aspect ratio",
        None,
        CommandFlags::VALIDATE | CommandFlags::RADIO,
        Some(video_loaded),
        Some(|ctx| ctx.video.aspect_ratio_type() == AspectRatioType::Full),
        |ctx| {
            ctx.video.stop();
            ctx.video.set_aspect_ratio_type(AspectRatioType::Full);
            ctx.set_display_mode(Some(true), None);
            Ok(())
        },
    );

    // 5. video/aspect/wide
    reg_static(
        reg,
        "video/aspect/wide",
        "&Widescreen (16:9)",
        "Widescreen (16:9)",
        "Force video to 16:9 aspect ratio",
        None,
        CommandFlags::VALIDATE | CommandFlags::RADIO,
        Some(video_loaded),
        Some(|ctx| ctx.video.aspect_ratio_type() == AspectRatioType::Wide),
        |ctx| {
            ctx.video.stop();
            ctx.video.set_aspect_ratio_type(AspectRatioType::Wide);
            ctx.set_display_mode(Some(true), None);
            Ok(())
        },
    );

    // 6. video/close
    reg_static(
        reg,
        "video/close",
        "&Close Video",
        "Close Video",
        "Close the currently open video file",
        Some("close_video_menu"),
        CommandFlags::VALIDATE,
        Some(video_loaded),
        None,
        |ctx| {
            ctx.close_video();
            Ok(())
        },
    );

    // 7. video/copy_coordinates
    reg_static(
        reg,
        "video/copy_coordinates",
        "Copy coordinates to Clipboard",
        "Copy coordinates to Clipboard",
        "Copy the current coordinates of the mouse over the video to the clipboard",
        None,
        CommandFlags::VALIDATE,
        Some(video_loaded),
        None,
        |ctx| {
            ctx.clipboard_text = ctx.video_mouse_coords.str_fmt(',', 2);
            Ok(())
        },
    );

    // 8. video/subtitles_provider/cycle
    reg_static(
        reg,
        "video/subtitles_provider/cycle",
        "Cycle active subtitles provider",
        "Cycle active subtitles provider",
        "Cycle through the available subtitles providers",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            let idx = SUBTITLES_PROVIDERS
                .iter()
                .position(|&p| p == ctx.active_subs_provider_name)
                .map(|i| (i + 1) % SUBTITLES_PROVIDERS.len())
                .unwrap_or(0);
            let next = SUBTITLES_PROVIDERS[idx].to_string();
            ctx.active_subs_provider_name = next.clone();
            ctx.set_string_option("Subtitle/Provider", next.clone());
            ctx.set_status(format!("Subtitles provider set to {next}"));
            Ok(())
        },
    );

    // 9. video/detach
    reg_static(
        reg,
        "video/detach",
        "&Detach Video",
        "Detach Video",
        "Detach the video display from the main window, displaying it in a separate Window",
        Some("detach_video_menu"),
        CommandFlags::VALIDATE | CommandFlags::TOGGLE,
        Some(video_loaded),
        Some(|ctx| ctx.video_detached),
        |ctx| {
            ctx.video_detached = !ctx.video_detached;
            ctx.set_bool_option("Video/Detached/Enabled", ctx.video_detached);
            ctx.set_display_mode(Some(!ctx.video_detached), None);
            ctx.push_dialog(DialogRequest::DetachedVideoToggle);
            Ok(())
        },
    );

    // 10. video/details
    reg_static(
        reg,
        "video/details",
        "Show &Video Details",
        "Show Video Details",
        "Show video details",
        Some("show_video_details_menu"),
        CommandFlags::VALIDATE,
        Some(video_loaded),
        None,
        |ctx| {
            ctx.video.stop();
            ctx.push_dialog(DialogRequest::VideoDetails);
            Ok(())
        },
    );

    // 11. video/focus_seek
    reg_static(
        reg,
        "video/focus_seek",
        "Toggle video slider focus",
        "Toggle video slider focus",
        "Toggle focus between the video slider and the previous thing to have focus",
        None,
        CommandFlags::VALIDATE,
        Some(video_loaded),
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::FocusVideoSeek);
            Ok(())
        },
    );

    // 12. video/frame/copy
    reg_static(
        reg,
        "video/frame/copy",
        "Copy image to Clipboard",
        "Copy image to Clipboard",
        "Copy the currently displayed frame to the clipboard",
        None,
        CommandFlags::VALIDATE,
        Some(video_loaded),
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::CopyFrameToClipboard {
                raw: false,
                subs_only: false,
            });
            Ok(())
        },
    );

    // 13. video/frame/copy/raw
    reg_static(
        reg,
        "video/frame/copy/raw",
        "Copy image to Clipboard (no subtitles)",
        "Copy image to Clipboard (no subtitles)",
        "Copy the currently displayed frame to the clipboard, without the subtitles",
        None,
        CommandFlags::VALIDATE,
        Some(video_loaded),
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::CopyFrameToClipboard {
                raw: true,
                subs_only: false,
            });
            Ok(())
        },
    );

    // 14. video/frame/copy/subs
    reg_static(
        reg,
        "video/frame/copy/subs",
        "Copy image to Clipboard (only subtitles)",
        "Copy image to Clipboard (only subtitles)",
        "Copy the currently displayed subtitles to the clipboard, with transparent background",
        None,
        CommandFlags::VALIDATE,
        Some(video_loaded),
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::CopyFrameToClipboard {
                raw: false,
                subs_only: true,
            });
            Ok(())
        },
    );

    // 15. video/frame/next
    reg_static(
        reg,
        "video/frame/next",
        "Next Frame",
        "Next Frame",
        "Seek to the next frame",
        None,
        CommandFlags::VALIDATE,
        Some(video_loaded),
        None,
        |ctx| {
            ctx.video.next_frame();
            ctx.sync_audio_keyframes_and_video_pos();
            Ok(())
        },
    );

    // 16. video/frame/next/boundary
    reg_static(
        reg,
        "video/frame/next/boundary",
        "Next Boundary",
        "Next Boundary",
        "Seek to the next beginning or end of a subtitle",
        None,
        CommandFlags::VALIDATE,
        Some(video_loaded),
        None,
        |ctx| {
            let Some(active) = ctx.active_line().cloned() else {
                return Ok(());
            };
            let cur_frame = ctx.video.frame_n();
            let start_f = ctx.video.frame_at_time(active.start.ms(), TimeMode::Start);
            if start_f > cur_frame {
                ctx.video.jump_to_frame(start_f);
                ctx.sync_audio_keyframes_and_video_pos();
                return Ok(());
            }
            let end_f = ctx.video.frame_at_time(active.end.ms(), TimeMode::End);
            if end_f > cur_frame {
                ctx.video.jump_to_frame(end_f);
                ctx.sync_audio_keyframes_and_video_pos();
                return Ok(());
            }

            let prev_idx = ctx.selection.active_line_idx;
            let total = ctx.subs.file().events.len();
            ctx.selection.next_line(total);
            if ctx.selection.active_line_idx != prev_idx {
                if let Some(new_line) = ctx.active_line().cloned() {
                    ctx.video.jump_to_time(new_line.start.ms(), TimeMode::Start);
                    ctx.refresh_original_text();
                    ctx.sync_audio_timing_from_selection();
                    ctx.sync_audio_keyframes_and_video_pos();
                }
            }
            Ok(())
        },
    );

    // 17. video/frame/next/keyframe
    reg_static(
        reg,
        "video/frame/next/keyframe",
        "Next Keyframe",
        "Next Keyframe",
        "Seek to the next keyframe",
        None,
        CommandFlags::VALIDATE,
        Some(video_loaded),
        None,
        |ctx| {
            ctx.video.next_keyframe();
            ctx.sync_audio_keyframes_and_video_pos();
            Ok(())
        },
    );

    // 18. video/frame/next/large
    reg_static(
        reg,
        "video/frame/next/large",
        "Fast jump forward",
        "Fast jump forward",
        "Fast jump forward",
        None,
        CommandFlags::VALIDATE,
        Some(video_loaded),
        None,
        |ctx| {
            let step = ctx
                .options
                .get_int("Video/Slider/Fast Jump Step")
                .unwrap_or(10)
                .max(1) as i32;
            ctx.video.set_large_jump_frames(step);
            ctx.video.jump_large(true);
            ctx.sync_audio_keyframes_and_video_pos();
            Ok(())
        },
    );

    // 19. video/frame/prev
    reg_static(
        reg,
        "video/frame/prev",
        "Previous Frame",
        "Previous Frame",
        "Seek to the previous frame",
        None,
        CommandFlags::VALIDATE,
        Some(video_loaded),
        None,
        |ctx| {
            ctx.video.prev_frame();
            ctx.sync_audio_keyframes_and_video_pos();
            Ok(())
        },
    );

    // 20. video/frame/prev/boundary
    reg_static(
        reg,
        "video/frame/prev/boundary",
        "Previous Boundary",
        "Previous Boundary",
        "Seek to the previous beginning or end of a subtitle",
        None,
        CommandFlags::VALIDATE,
        Some(video_loaded),
        None,
        |ctx| {
            let Some(active) = ctx.active_line().cloned() else {
                return Ok(());
            };
            let cur_frame = ctx.video.frame_n();
            let end_f = ctx.video.frame_at_time(active.end.ms(), TimeMode::End);
            if end_f < cur_frame {
                ctx.video.jump_to_frame(end_f);
                ctx.sync_audio_keyframes_and_video_pos();
                return Ok(());
            }
            let start_f = ctx.video.frame_at_time(active.start.ms(), TimeMode::Start);
            if start_f < cur_frame {
                ctx.video.jump_to_frame(start_f);
                ctx.sync_audio_keyframes_and_video_pos();
                return Ok(());
            }

            let prev_idx = ctx.selection.active_line_idx;
            let total = ctx.subs.file().events.len();
            ctx.selection.prev_line(total);
            if ctx.selection.active_line_idx != prev_idx {
                if let Some(new_line) = ctx.active_line().cloned() {
                    ctx.video.jump_to_time(new_line.end.ms(), TimeMode::End);
                    ctx.refresh_original_text();
                    ctx.sync_audio_timing_from_selection();
                    ctx.sync_audio_keyframes_and_video_pos();
                }
            }
            Ok(())
        },
    );

    // 21. video/frame/prev/keyframe
    reg_static(
        reg,
        "video/frame/prev/keyframe",
        "Previous Keyframe",
        "Previous Keyframe",
        "Seek to the previous keyframe",
        None,
        CommandFlags::VALIDATE,
        Some(video_loaded),
        None,
        |ctx| {
            ctx.video.prev_keyframe();
            ctx.sync_audio_keyframes_and_video_pos();
            Ok(())
        },
    );

    // 22. video/frame/prev/large
    reg_static(
        reg,
        "video/frame/prev/large",
        "Fast jump backwards",
        "Fast jump backwards",
        "Fast jump backwards",
        None,
        CommandFlags::VALIDATE,
        Some(video_loaded),
        None,
        |ctx| {
            let step = ctx
                .options
                .get_int("Video/Slider/Fast Jump Step")
                .unwrap_or(10)
                .max(1) as i32;
            ctx.video.set_large_jump_frames(step);
            ctx.video.jump_large(false);
            ctx.sync_audio_keyframes_and_video_pos();
            Ok(())
        },
    );

    // 23. video/frame/save
    reg_static(
        reg,
        "video/frame/save",
        "Save PNG snapshot",
        "Save PNG snapshot",
        "Save the currently displayed frame to a PNG file in the video's directory",
        None,
        CommandFlags::VALIDATE,
        Some(video_loaded),
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::SaveFrameSnapshot {
                raw: false,
                subs_only: false,
            });
            Ok(())
        },
    );

    // 24. video/frame/save/raw
    reg_static(
        reg,
        "video/frame/save/raw",
        "Save PNG snapshot (no subtitles)",
        "Save PNG snapshot (no subtitles)",
        "Save the currently displayed frame without the subtitles to a PNG file in the video's directory",
        None,
        CommandFlags::VALIDATE,
        Some(video_loaded),
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::SaveFrameSnapshot {
                raw: true,
                subs_only: false,
            });
            Ok(())
        },
    );

    // 25. video/frame/save/subs
    reg_static(
        reg,
        "video/frame/save/subs",
        "Save PNG snapshot (only subtitles)",
        "Save PNG snapshot (only subtitles)",
        "Save the currently displayed subtitles with transparent background to a PNG file in the video's directory",
        None,
        CommandFlags::VALIDATE,
        Some(video_loaded),
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::SaveFrameSnapshot {
                raw: false,
                subs_only: true,
            });
            Ok(())
        },
    );

    // 26. video/jump
    reg_static(
        reg,
        "video/jump",
        "&Jump to...",
        "Jump to",
        "Jump to frame or time",
        Some("jumpto_button"),
        CommandFlags::VALIDATE,
        Some(video_loaded),
        None,
        |ctx| {
            ctx.video.stop();
            ctx.push_dialog(DialogRequest::JumpTo);
            Ok(())
        },
    );

    // 27. video/jump/end
    reg_static(
        reg,
        "video/jump/end",
        "Jump Video to &End",
        "Jump Video to End",
        "Jump the video to the end frame of current subtitle",
        Some("video_to_subend"),
        CommandFlags::VALIDATE,
        Some(video_loaded),
        None,
        |ctx| {
            if let Some(active) = ctx.active_line() {
                let end_ms = active.end.ms();
                ctx.video.jump_to_time(end_ms, TimeMode::End);
                ctx.sync_audio_keyframes_and_video_pos();
            }
            Ok(())
        },
    );

    // 28. video/jump/start
    reg_static(
        reg,
        "video/jump/start",
        "Jump Video to &Start",
        "Jump Video to Start",
        "Jump the video to the start frame of current subtitle",
        Some("video_to_substart"),
        CommandFlags::VALIDATE,
        Some(video_loaded),
        None,
        |ctx| {
            if let Some(active) = ctx.active_line() {
                let start_ms = active.start.ms();
                ctx.video.jump_to_time(start_ms, TimeMode::Start);
                ctx.sync_audio_keyframes_and_video_pos();
            }
            Ok(())
        },
    );

    // 29. video/open
    reg_static(
        reg,
        "video/open",
        "&Open Video...",
        "Open Video",
        "Open a video file",
        Some("open_video_menu"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::OpenVideo);
            Ok(())
        },
    );

    // 30. video/open/dummy
    reg_static(
        reg,
        "video/open/dummy",
        "&Use Dummy Video...",
        "Use Dummy Video",
        "Open a placeholder video clip with solid color",
        Some("use_dummy_video_menu"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::DummyVideo);
            Ok(())
        },
    );

    // 31. video/opt/autoscroll
    reg_static(
        reg,
        "video/opt/autoscroll",
        "Toggle autoscroll of video",
        "Toggle autoscroll of video",
        "Toggle automatically seeking video to the start time of selected lines",
        Some("toggle_video_autoscroll"),
        CommandFlags::TOGGLE,
        None,
        Some(|ctx| ctx.video_autoscroll),
        |ctx| {
            ctx.video_autoscroll = !ctx.video_autoscroll;
            ctx.set_bool_option("Video/Subtitle Sync", ctx.video_autoscroll);
            Ok(())
        },
    );

    // 32. video/play
    reg_static(
        reg,
        "video/play",
        "Play",
        "Play",
        "Play the video starting on this position",
        Some("button_play"),
        CommandFlags::VALIDATE,
        Some(video_loaded),
        None,
        |ctx| {
            ctx.video.play();
            Ok(())
        },
    );

    // 33. video/play/line
    reg_static(
        reg,
        "video/play/line",
        "Play line",
        "Play line",
        "Play the video for the current line",
        Some("button_playline"),
        CommandFlags::VALIDATE,
        Some(video_loaded),
        None,
        |ctx| {
            if let Some(active) = ctx.active_line() {
                let (s, e) = (active.start.ms(), active.end.ms());
                ctx.video.play_range(s, e);
            }
            Ok(())
        },
    );

    // 34. video/show_overscan
    reg_static(
        reg,
        "video/show_overscan",
        "Show &Overscan Mask",
        "Show Overscan Mask",
        "Show a mask over the video, indicating areas that might get cropped off by overscan on televisions",
        None,
        CommandFlags::VALIDATE | CommandFlags::TOGGLE,
        Some(video_loaded),
        Some(|ctx| ctx.video_overscan),
        |ctx| {
            ctx.video_overscan = ctx.video.toggle_overscan_mask();
            ctx.set_bool_option("Video/Overscan Mask", ctx.video_overscan);
            Ok(())
        },
    );

    // 35. video/reset_pan
    reg_static(
        reg,
        "video/reset_pan",
        "Reset Video &Pan",
        "Reset Video Pan",
        "Reset the video's position in the video display",
        None,
        CommandFlags::VALIDATE,
        Some(video_loaded),
        None,
        |ctx| {
            ctx.video.reset_pan();
            Ok(())
        },
    );

    // 36. video/stop
    reg_static(
        reg,
        "video/stop",
        "Stop video",
        "Stop video",
        "Stop video playback",
        Some("button_pause"),
        CommandFlags::VALIDATE,
        Some(video_loaded),
        None,
        |ctx| {
            ctx.video.stop();
            Ok(())
        },
    );

    // 37. video/zoom/100
    reg_static(
        reg,
        "video/zoom/100",
        "&100%",
        "100%",
        "Set zoom to 100%",
        None,
        CommandFlags::VALIDATE | CommandFlags::RADIO,
        Some(video_attached),
        Some(|ctx| (ctx.video.zoom() - 1.0).abs() < 1e-6),
        |ctx| {
            ctx.video.stop();
            ctx.video.set_zoom(1.0);
            Ok(())
        },
    );

    // 38. video/zoom/200
    reg_static(
        reg,
        "video/zoom/200",
        "&200%",
        "200%",
        "Set zoom to 200%",
        None,
        CommandFlags::VALIDATE | CommandFlags::RADIO,
        Some(video_attached),
        Some(|ctx| (ctx.video.zoom() - 2.0).abs() < 1e-6),
        |ctx| {
            ctx.video.stop();
            ctx.video.set_zoom(2.0);
            Ok(())
        },
    );

    // 39. video/zoom/50
    reg_static(
        reg,
        "video/zoom/50",
        "&50%",
        "50%",
        "Set zoom to 50%",
        None,
        CommandFlags::VALIDATE | CommandFlags::RADIO,
        Some(video_attached),
        Some(|ctx| (ctx.video.zoom() - 0.5).abs() < 1e-6),
        |ctx| {
            ctx.video.stop();
            ctx.video.set_zoom(0.5);
            Ok(())
        },
    );

    // 40. video/zoom/in
    reg_static(
        reg,
        "video/zoom/in",
        "Zoom In",
        "Zoom In",
        "Zoom video in",
        Some("zoom_in_button"),
        CommandFlags::VALIDATE,
        Some(video_attached),
        None,
        |ctx| {
            let z = ctx.video.zoom() + 0.125;
            ctx.video.set_zoom(z);
            Ok(())
        },
    );

    // 41. video/zoom/out
    reg_static(
        reg,
        "video/zoom/out",
        "Zoom Out",
        "Zoom Out",
        "Zoom video out",
        Some("zoom_out_button"),
        CommandFlags::VALIDATE,
        Some(video_attached),
        None,
        |ctx| {
            let z = ctx.video.zoom() - 0.125;
            ctx.video.set_zoom(z);
            Ok(())
        },
    );
}
