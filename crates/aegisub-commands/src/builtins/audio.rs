//! Category `audio` — 35 commands (open/close/dummy, playback, speed, commit, scroll,
//! karaoke mode, option toggles, and spectrum/waveform view).

use aegisub_ass::CommitType;
use aegisub_audio::{NextMode, TimeRange, PLAYBACK_SPEED_PRESETS};
use aegisub_core::Time;

use crate::builtins::reg_static;
use crate::command::{CommandFlags, CommandRegistry};
use crate::context::{AppContext, AudioScrollTarget, DialogRequest};

fn audio_loaded(ctx: &AppContext) -> bool {
    ctx.audio.provider().is_some()
}

fn adjust_playback_speed(ctx: &mut AppContext, direction: i32) {
    let cur_pct = ctx
        .options
        .get_int("Audio/Playback Speed")
        .unwrap_or_else(|_| (ctx.audio.playback_speed() * 100.0).round() as i64) as i32;

    let mut next_pct = cur_pct;
    if direction > 0 {
        for &cand in &PLAYBACK_SPEED_PRESETS {
            let cand_i = cand as i32;
            if cand_i > cur_pct {
                next_pct = cand_i;
                break;
            }
        }
    } else {
        for &cand in PLAYBACK_SPEED_PRESETS.iter().rev() {
            let cand_i = cand as i32;
            if cand_i < cur_pct {
                next_pct = cand_i;
                break;
            }
        }
    }

    if next_pct != cur_pct {
        ctx.set_int_option("Audio/Playback Speed", next_pct as i64);
        ctx.audio.set_playback_speed(next_pct as f64 / 100.0);
        ctx.set_status(format!("Playback speed: {next_pct}%"));
    }
}

pub(crate) fn advance_audio_timing_next(ctx: &mut AppContext, mode: NextMode) {
    if ctx.karaoke_mode {
        let should_next_line = ctx.audio_karaoke_timing.next(mode);
        if !should_next_line {
            let primary = ctx.active_audio_primary_range();
            ctx.audio.set_primary_range(primary);
            return;
        }
    }

    let total = ctx.subs.file().events.len();
    let prev_active = ctx.selection.active_line_idx;
    ctx.selection.next_line(total);

    if mode == NextMode::LineResetDefault {
        if let (Some(prev_idx), Some(next_idx)) = (prev_active, ctx.selection.active_line_idx) {
            if next_idx != prev_idx {
                let prev_end = ctx.subs.file().events[prev_idx].end.ms();
                let dur = ctx.default_duration_ms();
                if let Some(next_ev) = ctx.subs.file_mut().events.get_mut(next_idx) {
                    next_ev.start = Time::new(prev_end);
                    next_ev.end = Time::new(prev_end + dur);
                }
                ctx.subs.commit("timing", CommitType::DIAG_TIME, None);
            }
        }
    }

    ctx.refresh_original_text();
    ctx.sync_audio_timing_from_selection();
}

pub fn register(reg: &mut CommandRegistry) {
    // 1. audio/opt/autocommit
    reg_static(
        reg,
        "audio/opt/autocommit",
        "Automatically commit all changes",
        "Automatically commit all changes",
        "Automatically commit all changes",
        Some("toggle_audio_autocommit"),
        CommandFlags::TOGGLE,
        None,
        Some(|ctx| ctx.audio_autocommit),
        |ctx| {
            ctx.audio_autocommit = !ctx.audio_autocommit;
            ctx.set_bool_option("Audio/Auto/Commit", ctx.audio_autocommit);
            Ok(())
        },
    );

    // 2. audio/opt/autonext
    reg_static(
        reg,
        "audio/opt/autonext",
        "Auto go to next line on commit",
        "Auto go to next line on commit",
        "Automatically go to next line on commit",
        Some("toggle_audio_nextcommit"),
        CommandFlags::TOGGLE,
        None,
        Some(|ctx| ctx.audio_autonext),
        |ctx| {
            ctx.audio_autonext = !ctx.audio_autonext;
            ctx.set_bool_option("Audio/Next Line on Commit", ctx.audio_autonext);
            Ok(())
        },
    );

    // 3. audio/opt/autoscroll
    reg_static(
        reg,
        "audio/opt/autoscroll",
        "Auto scroll audio display to selected line",
        "Auto scroll audio display to selected line",
        "Auto scroll audio display to selected line",
        Some("toggle_audio_autoscroll"),
        CommandFlags::TOGGLE,
        None,
        Some(|ctx| ctx.audio_autoscroll),
        |ctx| {
            ctx.audio_autoscroll = !ctx.audio_autoscroll;
            ctx.set_bool_option("Audio/Auto/Scroll", ctx.audio_autoscroll);
            Ok(())
        },
    );

    // 4. audio/close
    reg_static(
        reg,
        "audio/close",
        "&Close Audio",
        "Close Audio",
        "Close the currently open audio file",
        Some("close_audio_menu"),
        CommandFlags::VALIDATE,
        Some(audio_loaded),
        None,
        |ctx| {
            ctx.close_audio();
            Ok(())
        },
    );

    // 5. audio/commit
    reg_static(
        reg,
        "audio/commit",
        "Commit",
        "Commit",
        "Commit any pending audio timing changes",
        Some("button_audio_commit"),
        CommandFlags::VALIDATE,
        Some(audio_loaded),
        None,
        |ctx| {
            ctx.commit_audio_timing();
            if ctx.audio_autonext {
                advance_audio_timing_next(ctx, NextMode::Line);
            }
            Ok(())
        },
    );

    // 6. audio/commit/default
    reg_static(
        reg,
        "audio/commit/default",
        "Commit and use default timing for next line",
        "Commit and use default timing for next line",
        "Commit any pending audio timing changes and reset the next line's times to the default",
        None,
        CommandFlags::VALIDATE,
        Some(audio_loaded),
        None,
        |ctx| {
            ctx.commit_audio_timing();
            advance_audio_timing_next(ctx, NextMode::LineResetDefault);
            Ok(())
        },
    );

    // 7. audio/commit/next
    reg_static(
        reg,
        "audio/commit/next",
        "Commit and move to next line",
        "Commit and move to next line",
        "Commit any pending audio timing changes and move to the next line",
        None,
        CommandFlags::VALIDATE,
        Some(audio_loaded),
        None,
        |ctx| {
            ctx.commit_audio_timing();
            advance_audio_timing_next(ctx, NextMode::Line);
            Ok(())
        },
    );

    // 8. audio/commit/stay
    reg_static(
        reg,
        "audio/commit/stay",
        "Commit and stay on current line",
        "Commit and stay on current line",
        "Commit any pending audio timing changes and stay on the current line",
        None,
        CommandFlags::VALIDATE,
        Some(audio_loaded),
        None,
        |ctx| {
            ctx.commit_audio_timing();
            Ok(())
        },
    );

    // 9. audio/go_to
    reg_static(
        reg,
        "audio/go_to",
        "Go to selection",
        "Go to selection",
        "Scroll the audio display to center on the current audio selection",
        Some("button_audio_goto"),
        CommandFlags::VALIDATE,
        Some(audio_loaded),
        None,
        |ctx| {
            ctx.audio_scroll_request = Some(AudioScrollTarget::Center);
            Ok(())
        },
    );

    // 10. audio/go_to/start
    reg_static(
        reg,
        "audio/go_to/start",
        "Go to selection start",
        "Go to selection start",
        "Scroll the audio display to center on the start of current audio selection",
        None,
        CommandFlags::VALIDATE,
        Some(audio_loaded),
        None,
        |ctx| {
            ctx.audio_scroll_request = Some(AudioScrollTarget::Start);
            Ok(())
        },
    );

    // 11. audio/go_to/end
    reg_static(
        reg,
        "audio/go_to/end",
        "Go to selection end",
        "Go to selection end",
        "Scroll the audio display to center on the end of current audio selection",
        None,
        CommandFlags::VALIDATE,
        Some(audio_loaded),
        None,
        |ctx| {
            ctx.audio_scroll_request = Some(AudioScrollTarget::End);
            Ok(())
        },
    );

    // 12. audio/karaoke
    reg_static(
        reg,
        "audio/karaoke",
        "Toggle karaoke mode",
        "Toggle karaoke mode",
        "Toggle karaoke mode",
        Some("kara_mode"),
        CommandFlags::TOGGLE,
        None,
        Some(|ctx| ctx.karaoke_mode),
        |ctx| {
            ctx.karaoke_mode = !ctx.karaoke_mode;
            ctx.sync_audio_timing_from_selection();
            Ok(())
        },
    );

    // 13. audio/open
    reg_static(
        reg,
        "audio/open",
        "&Open Audio File...",
        "Open Audio File",
        "Open an audio file",
        Some("open_audio_menu"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::OpenAudio);
            Ok(())
        },
    );

    // 14. audio/open/blank
    reg_static(
        reg,
        "audio/open/blank",
        "Open 2h30 Blank Audio",
        "Open 2h30 Blank Audio",
        "Open a 150 minutes blank audio clip, for debugging",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| ctx.load_audio("dummy-audio:silence?sr=44100&bd=16&ch=1&ln=396900000"),
    );

    // 15. audio/open/noise
    reg_static(
        reg,
        "audio/open/noise",
        "Open 2h30 Noise Audio",
        "Open 2h30 Noise Audio",
        "Open a 150 minutes noise-filled audio clip, for debugging",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| ctx.load_audio("dummy-audio:noise?sr=44100&bd=16&ch=1&ln=396900000"),
    );

    // 16. audio/open/video
    reg_static(
        reg,
        "audio/open/video",
        "Open Audio from &Video",
        "Open Audio from Video",
        "Open the audio from the current video file",
        Some("open_audio_from_video_menu"),
        CommandFlags::VALIDATE,
        Some(|ctx| {
            ctx.video
                .async_provider()
                .map(|p| p.provider().has_audio())
                .unwrap_or(false)
        }),
        None,
        |ctx| {
            if let Some(path) = ctx.video_path.clone() {
                let s = path.to_string_lossy().into_owned();
                ctx.load_audio(&s)?;
            }
            Ok(())
        },
    );

    // 17. audio/play/selection/after
    reg_static(
        reg,
        "audio/play/selection/after",
        "Play 500 ms after selection",
        "Play 500 ms after selection",
        "Play 500 ms after selection",
        Some("button_playfivehafter"),
        CommandFlags::VALIDATE,
        Some(audio_loaded),
        None,
        |ctx| {
            ctx.video.stop();
            let end = ctx.active_audio_primary_range().end();
            ctx.audio.play_range(TimeRange::new(end, end + 500));
            Ok(())
        },
    );

    // 18. audio/play/selection/before
    reg_static(
        reg,
        "audio/play/selection/before",
        "Play 500 ms before selection",
        "Play 500 ms before selection",
        "Play 500 ms before selection",
        Some("button_playfivehbefore"),
        CommandFlags::VALIDATE,
        Some(audio_loaded),
        None,
        |ctx| {
            ctx.video.stop();
            let begin = ctx.active_audio_primary_range().begin();
            ctx.audio
                .play_range(TimeRange::new((begin - 500).max(0), begin));
            Ok(())
        },
    );

    // 19. audio/play/selection/begin
    reg_static(
        reg,
        "audio/play/selection/begin",
        "Play first 500 ms of selection",
        "Play first 500 ms of selection",
        "Play first 500 ms of selection",
        Some("button_playfirstfiveh"),
        CommandFlags::VALIDATE,
        Some(audio_loaded),
        None,
        |ctx| {
            ctx.video.stop();
            let times = ctx.active_audio_primary_range();
            let len = times.length().min(500);
            ctx.audio
                .play_range(TimeRange::new(times.begin(), times.begin() + len));
            Ok(())
        },
    );

    // 20. audio/play/selection/end
    reg_static(
        reg,
        "audio/play/selection/end",
        "Play last 500 ms of selection",
        "Play last 500 ms of selection",
        "Play last 500 ms of selection",
        Some("button_playlastfiveh"),
        CommandFlags::VALIDATE,
        Some(audio_loaded),
        None,
        |ctx| {
            ctx.video.stop();
            let times = ctx.active_audio_primary_range();
            ctx.audio.set_primary_range(times);
            ctx.audio
                .play_to_end_of_primary(times.end() - times.length().min(500));
            Ok(())
        },
    );

    // 21. audio/playback/speed/decrease
    reg_static(
        reg,
        "audio/playback/speed/decrease",
        "Decrease playback speed",
        "Decrease playback speed",
        "Decrease playback speed",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            adjust_playback_speed(ctx, -1);
            Ok(())
        },
    );

    // 22. audio/playback/speed/increase
    reg_static(
        reg,
        "audio/playback/speed/increase",
        "Increase playback speed",
        "Increase playback speed",
        "Increase playback speed",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            adjust_playback_speed(ctx, 1);
            Ok(())
        },
    );

    // 23. audio/play/current
    reg_static(
        reg,
        "audio/play/current",
        "Play current audio selection",
        "Play current audio selection",
        "Play the current audio selection, ignoring changes made while playing",
        None,
        CommandFlags::VALIDATE,
        Some(audio_loaded),
        None,
        |ctx| {
            ctx.video.stop();
            let range = ctx.active_audio_primary_range();
            ctx.audio.play_range(range);
            Ok(())
        },
    );

    // 24. audio/play/line
    reg_static(
        reg,
        "audio/play/line",
        "Play current line",
        "Play current line",
        "Play the audio for the current line",
        Some("button_playline"),
        CommandFlags::VALIDATE,
        Some(audio_loaded),
        None,
        |ctx| {
            ctx.video.stop();
            let range = ctx.active_audio_line_range();
            ctx.audio.play_range(range);
            Ok(())
        },
    );

    // 25. audio/play/selection
    reg_static(
        reg,
        "audio/play/selection",
        "Play audio selection",
        "Play audio selection",
        "Play audio until the end of the selection is reached",
        Some("button_playsel"),
        CommandFlags::VALIDATE,
        Some(audio_loaded),
        None,
        |ctx| {
            ctx.video.stop();
            let range = ctx.active_audio_primary_range();
            ctx.audio.set_primary_range(range);
            ctx.audio.play_primary_range();
            Ok(())
        },
    );

    // 26. audio/play/to_end
    reg_static(
        reg,
        "audio/play/to_end",
        "Play from selection start to end of file",
        "Play from selection start to end of file",
        "Play from selection start to end of file",
        Some("button_playtoend"),
        CommandFlags::VALIDATE,
        Some(audio_loaded),
        None,
        |ctx| {
            ctx.video.stop();
            let begin = ctx.active_audio_primary_range().begin();
            ctx.audio.play_to_end(begin);
            Ok(())
        },
    );

    // 27. audio/play/toggle
    reg_static(
        reg,
        "audio/play/toggle",
        "Play audio selection or stop",
        "Play audio selection or stop",
        "Play selection, or stop playback if it's already playing",
        None,
        CommandFlags::VALIDATE,
        Some(audio_loaded),
        None,
        |ctx| {
            if ctx.audio.is_playing() {
                ctx.audio.stop();
            } else {
                ctx.video.stop();
                let range = ctx.active_audio_primary_range();
                ctx.audio.set_primary_range(range);
                ctx.audio.play_primary_range();
            }
            Ok(())
        },
    );

    // 28. audio/save/clip
    reg_static(
        reg,
        "audio/save/clip",
        "Create audio clip",
        "Create audio clip",
        "Save an audio clip of the selected line",
        None,
        CommandFlags::VALIDATE,
        Some(|ctx| audio_loaded(ctx) && !ctx.selection.selected_indices.is_empty()),
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::SaveAudioClip);
            Ok(())
        },
    );

    // 29. audio/scroll/left
    reg_static(
        reg,
        "audio/scroll/left",
        "Scroll left",
        "Scroll left",
        "Scroll the audio display left",
        None,
        CommandFlags::VALIDATE,
        Some(audio_loaded),
        None,
        |ctx| {
            ctx.audio_scroll_offset_px = (ctx.audio_scroll_offset_px - 128).max(0);
            Ok(())
        },
    );

    // 30. audio/scroll/right
    reg_static(
        reg,
        "audio/scroll/right",
        "Scroll right",
        "Scroll right",
        "Scroll the audio display right",
        None,
        CommandFlags::VALIDATE,
        Some(audio_loaded),
        None,
        |ctx| {
            ctx.audio_scroll_offset_px = ctx.audio_scroll_offset_px.saturating_add(128);
            Ok(())
        },
    );

    // 31. audio/stop
    reg_static(
        reg,
        "audio/stop",
        "Stop playing",
        "Stop playing",
        "Stop audio and video playback",
        Some("button_stop"),
        CommandFlags::VALIDATE,
        Some(|ctx| ctx.audio.is_playing()),
        None,
        |ctx| {
            ctx.audio.stop();
            ctx.video.stop();
            Ok(())
        },
    );

    // 32. audio/opt/spectrum
    reg_static(
        reg,
        "audio/opt/spectrum",
        "Spectrum analyzer mode",
        "Spectrum analyzer mode",
        "Spectrum analyzer mode",
        Some("toggle_audio_spectrum"),
        CommandFlags::TOGGLE,
        None,
        Some(|ctx| ctx.audio_spectrum_mode),
        |ctx| {
            ctx.audio_spectrum_mode = !ctx.audio_spectrum_mode;
            ctx.set_bool_option("Audio/Spectrum", ctx.audio_spectrum_mode);
            Ok(())
        },
    );

    // 33. audio/opt/vertical_link
    reg_static(
        reg,
        "audio/opt/vertical_link",
        "Link vertical zoom and volume sliders",
        "Link vertical zoom and volume sliders",
        "Link vertical zoom and volume sliders",
        Some("toggle_audio_link"),
        CommandFlags::TOGGLE,
        None,
        Some(|ctx| ctx.audio_vertical_link),
        |ctx| {
            ctx.audio_vertical_link = !ctx.audio_vertical_link;
            ctx.set_bool_option("Audio/Link", ctx.audio_vertical_link);
            Ok(())
        },
    );

    // 34. audio/view/spectrum
    reg_static(
        reg,
        "audio/view/spectrum",
        "&Spectrum Display",
        "Spectrum Display",
        "Display audio as a frequency-power spectrograph",
        None,
        CommandFlags::RADIO,
        None,
        Some(|ctx| ctx.audio_spectrum_mode),
        |ctx| {
            ctx.audio_spectrum_mode = true;
            ctx.set_bool_option("Audio/Spectrum", true);
            Ok(())
        },
    );

    // 35. audio/view/waveform
    reg_static(
        reg,
        "audio/view/waveform",
        "&Waveform Display",
        "Waveform Display",
        "Display audio as a linear amplitude graph",
        None,
        CommandFlags::RADIO,
        None,
        Some(|ctx| !ctx.audio_spectrum_mode),
        |ctx| {
            ctx.audio_spectrum_mode = false;
            ctx.set_bool_option("Audio/Spectrum", false);
            Ok(())
        },
    );
}
