//! Category `time` — 18 commands (shift, snap start/end/scene/frame, continuous start/end,
//! lead in/out/both, next/prev, and start/length inc/dec/shift).

use aegisub_ass::CommitType;
use aegisub_audio::NextMode;
use aegisub_core::{Time, TimeMode};

use crate::builtins::audio::advance_audio_timing_next;
use crate::builtins::reg_static;
use crate::command::{CommandFlags, CommandRegistry};
use crate::context::{AppContext, DialogRequest};

fn video_loaded(ctx: &AppContext) -> bool {
    ctx.video.is_loaded()
}

fn validate_adjoinable(ctx: &AppContext) -> bool {
    let sel_size = ctx.selection.selected_indices.len();
    if sel_size == 0 {
        return false;
    }
    if sel_size == 1 || sel_size == ctx.subs.file().events.len() {
        return true;
    }
    let sorted = ctx.selection.sorted_selection();
    sorted.windows(2).all(|w| w[1] == w[0] + 1)
}

fn adjoin_lines(ctx: &mut AppContext, set_start: bool) {
    let sel = ctx.selection.selected_indices.clone();
    if sel.is_empty() {
        return;
    }

    let len = ctx.subs.file().events.len();
    let sel_len = sel.len();
    let mut seen = 0usize;

    for i in 0..len {
        let cur_sel = sel.contains(&i);
        if i > 0 {
            let prev_sel = sel.contains(&(i - 1));
            if set_start && cur_sel && (sel_len == 1 || prev_sel) {
                let prev_end = ctx.subs.file().events[i - 1].end;
                ctx.subs.file_mut().events[i].start = prev_end;
            } else if !set_start && prev_sel && (cur_sel || sel_len == 1) {
                let cur_start = ctx.subs.file().events[i].start;
                ctx.subs.file_mut().events[i - 1].end = cur_start;
            }
        }
        if seen == sel_len {
            break;
        }
        if cur_sel {
            seen += 1;
        }
    }

    ctx.subs.commit("adjoin", CommitType::DIAG_TIME, None);
    ctx.sync_subtitles_provider();
    ctx.sync_audio_timing_from_selection();
}

fn snap_subs_video(ctx: &mut AppContext, set_start: bool) {
    let sel = ctx.selection.sorted_selection();
    if sel.is_empty() {
        return;
    }
    let frame = ctx.video.frame_n();
    let start = Time::new(ctx.video.time_at_frame(frame, TimeMode::Start));
    let end = Time::new(ctx.video.time_at_frame(frame, TimeMode::End));

    for idx in sel {
        if let Some(line) = ctx.subs.file_mut().events.get_mut(idx) {
            if set_start || line.start > start {
                line.start = start;
            }
            if !set_start || line.end < end {
                line.end = end;
            }
        }
    }

    ctx.subs.commit("timing", CommitType::DIAG_TIME, None);
    ctx.sync_subtitles_provider();
    ctx.sync_audio_timing_from_selection();
}

fn sync_after_audio_timing_edit(ctx: &mut AppContext) {
    let range = ctx.active_audio_primary_range();
    ctx.audio.set_primary_range(range);
    if ctx.audio_autocommit {
        ctx.commit_audio_timing();
    }
}

pub fn register(reg: &mut CommandRegistry) {
    // 1. time/lead/both
    reg_static(
        reg,
        "time/lead/both",
        "Add lead in and out",
        "Add lead in and out",
        "Add both lead in and out to the selected lines",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            if ctx.karaoke_mode {
                ctx.audio_karaoke_timing.add_lead_in();
                ctx.audio_karaoke_timing.add_lead_out();
            } else {
                ctx.audio_dialogue_timing.add_lead_in();
                ctx.audio_dialogue_timing.add_lead_out();
            }
            sync_after_audio_timing_edit(ctx);
            Ok(())
        },
    );

    // 2. time/lead/in
    reg_static(
        reg,
        "time/lead/in",
        "Add lead in",
        "Add lead in",
        "Add the lead in time to the selected lines",
        Some("button_leadin"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            if ctx.karaoke_mode {
                ctx.audio_karaoke_timing.add_lead_in();
            } else {
                ctx.audio_dialogue_timing.add_lead_in();
            }
            sync_after_audio_timing_edit(ctx);
            Ok(())
        },
    );

    // 3. time/lead/out
    reg_static(
        reg,
        "time/lead/out",
        "Add lead out",
        "Add lead out",
        "Add the lead out time to the selected lines",
        Some("button_leadout"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            if ctx.karaoke_mode {
                ctx.audio_karaoke_timing.add_lead_out();
            } else {
                ctx.audio_dialogue_timing.add_lead_out();
            }
            sync_after_audio_timing_edit(ctx);
            Ok(())
        },
    );

    // 4. time/continuous/end
    reg_static(
        reg,
        "time/continuous/end",
        "Change &End",
        "Change End",
        "Change end times of lines to the next line's start time",
        None,
        CommandFlags::VALIDATE,
        Some(validate_adjoinable),
        None,
        |ctx| {
            adjoin_lines(ctx, false);
            Ok(())
        },
    );

    // 5. time/continuous/start
    reg_static(
        reg,
        "time/continuous/start",
        "Change &Start",
        "Change Start",
        "Change start times of lines to the previous line's end time",
        None,
        CommandFlags::VALIDATE,
        Some(validate_adjoinable),
        None,
        |ctx| {
            adjoin_lines(ctx, true);
            Ok(())
        },
    );

    // 6. time/frame/current
    reg_static(
        reg,
        "time/frame/current",
        "Shift to &Current Frame",
        "Shift to Current Frame",
        "Shift selection so that the active line starts at current frame",
        Some("shift_to_frame"),
        CommandFlags::VALIDATE,
        Some(video_loaded),
        None,
        |ctx| {
            let sel = ctx.selection.sorted_selection();
            let Some(active_idx) = ctx.selection.active_line_idx else {
                return Ok(());
            };
            let Some(active_start) = ctx
                .subs
                .file()
                .events
                .get(active_idx)
                .map(|e| e.start.ms())
            else {
                return Ok(());
            };
            if sel.is_empty() {
                return Ok(());
            }

            let target_start = ctx
                .video
                .time_at_frame(ctx.video.frame_n(), TimeMode::Start)
                .max(0);
            let shift_by = target_start - active_start;

            for idx in sel {
                if let Some(line) = ctx.subs.file_mut().events.get_mut(idx) {
                    line.start = Time::new(line.start.ms() + shift_by);
                    line.end = Time::new(line.end.ms() + shift_by);
                }
            }
            ctx.subs
                .commit("shift to frame", CommitType::DIAG_TIME, None);
            ctx.sync_subtitles_provider();
            ctx.sync_audio_timing_from_selection();
            Ok(())
        },
    );

    // 7. time/length/decrease
    reg_static(
        reg,
        "time/length/decrease",
        "Decrease length",
        "Decrease length",
        "Decrease the length of the current timing unit",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            if ctx.karaoke_mode {
                ctx.audio_karaoke_timing.modify_length(-1, false);
            } else {
                ctx.audio_dialogue_timing.modify_length(-1);
            }
            sync_after_audio_timing_edit(ctx);
            Ok(())
        },
    );

    // 8. time/length/decrease/shift
    reg_static(
        reg,
        "time/length/decrease/shift",
        "Decrease length and shift",
        "Decrease length and shift",
        "Decrease the length of the current timing unit and shift the following items",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            if ctx.karaoke_mode {
                ctx.audio_karaoke_timing.modify_length(-1, true);
            } else {
                ctx.audio_dialogue_timing.modify_length(-1);
            }
            sync_after_audio_timing_edit(ctx);
            Ok(())
        },
    );

    // 9. time/length/increase
    reg_static(
        reg,
        "time/length/increase",
        "Increase length",
        "Increase length",
        "Increase the length of the current timing unit",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            if ctx.karaoke_mode {
                ctx.audio_karaoke_timing.modify_length(1, false);
            } else {
                ctx.audio_dialogue_timing.modify_length(1);
            }
            sync_after_audio_timing_edit(ctx);
            Ok(())
        },
    );

    // 10. time/length/increase/shift
    reg_static(
        reg,
        "time/length/increase/shift",
        "Increase length and shift",
        "Increase length and shift",
        "Increase the length of the current timing unit and shift the following items",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            if ctx.karaoke_mode {
                ctx.audio_karaoke_timing.modify_length(1, true);
            } else {
                ctx.audio_dialogue_timing.modify_length(1);
            }
            sync_after_audio_timing_edit(ctx);
            Ok(())
        },
    );

    // 11. time/next
    reg_static(
        reg,
        "time/next",
        "Next Line",
        "Next Line",
        "Next line or syllable",
        Some("button_next"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            advance_audio_timing_next(ctx, NextMode::TimingUnit);
            Ok(())
        },
    );

    // 12. time/prev
    reg_static(
        reg,
        "time/prev",
        "Previous Line",
        "Previous Line",
        "Previous line or syllable",
        Some("button_prev"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            if ctx.karaoke_mode && !ctx.audio_karaoke_timing.prev() {
                let primary = ctx.active_audio_primary_range();
                ctx.audio.set_primary_range(primary);
                return Ok(());
            }
            let total = ctx.subs.file().events.len();
            ctx.selection.prev_line(total);
            ctx.refresh_original_text();
            ctx.sync_audio_timing_from_selection();
            Ok(())
        },
    );

    // 13. time/shift
    reg_static(
        reg,
        "time/shift",
        "S&hift Times...",
        "Shift Times",
        "Shift subtitles by time or frames",
        Some("shift_times_toolbutton"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::ShiftTimes);
            Ok(())
        },
    );

    // 14. time/snap/end_video
    reg_static(
        reg,
        "time/snap/end_video",
        "Snap &End to Video",
        "Snap End to Video",
        "Set end of selected subtitles to current video frame",
        Some("subend_to_video"),
        CommandFlags::VALIDATE,
        Some(video_loaded),
        None,
        |ctx| {
            snap_subs_video(ctx, false);
            Ok(())
        },
    );

    // 15. time/snap/scene
    reg_static(
        reg,
        "time/snap/scene",
        "Snap to S&cene",
        "Snap to Scene",
        "Set start and end of subtitles to the keyframes around current video frame",
        Some("snap_subs_to_scene"),
        CommandFlags::VALIDATE,
        Some(video_loaded),
        None,
        |ctx| {
            if ctx.keyframes.is_empty() {
                return Ok(());
            }
            let cur_frame = ctx.video.frame_n();
            let first_kf = ctx.keyframes[0];
            let last_kf = *ctx.keyframes.last().unwrap();

            let (prev_kf, next_kf) = if cur_frame < first_kf {
                (0, first_kf)
            } else if cur_frame >= last_kf {
                (last_kf, ctx.video.frame_count())
            } else {
                let idx = ctx.keyframes.partition_point(|&kf| kf < cur_frame);
                if ctx.keyframes[idx] == cur_frame {
                    let next = ctx
                        .keyframes
                        .get(idx + 1)
                        .copied()
                        .unwrap_or_else(|| ctx.video.frame_count());
                    (ctx.keyframes[idx], next)
                } else {
                    (ctx.keyframes[idx - 1], ctx.keyframes[idx])
                }
            };

            let start_ms = Time::new(ctx.video.time_at_frame(prev_kf, TimeMode::Start));
            let end_ms = Time::new(ctx.video.time_at_frame(next_kf - 1, TimeMode::End));

            for idx in ctx.selection.sorted_selection() {
                if let Some(line) = ctx.subs.file_mut().events.get_mut(idx) {
                    line.start = start_ms;
                    line.end = end_ms;
                }
            }
            ctx.subs
                .commit("snap to scene", CommitType::DIAG_TIME, None);
            ctx.sync_subtitles_provider();
            ctx.sync_audio_timing_from_selection();
            Ok(())
        },
    );

    // 16. time/snap/start_video
    reg_static(
        reg,
        "time/snap/start_video",
        "Snap &Start to Video",
        "Snap Start to Video",
        "Set start of selected subtitles to current video frame",
        Some("substart_to_video"),
        CommandFlags::VALIDATE,
        Some(video_loaded),
        None,
        |ctx| {
            snap_subs_video(ctx, true);
            Ok(())
        },
    );

    // 17. time/start/decrease
    reg_static(
        reg,
        "time/start/decrease",
        "Shift start time backward",
        "Shift start time backward",
        "Shift the start time of the current timing unit backward",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            if ctx.karaoke_mode {
                ctx.audio_karaoke_timing.modify_start(-1);
            } else {
                ctx.audio_dialogue_timing.modify_start(-1);
            }
            sync_after_audio_timing_edit(ctx);
            Ok(())
        },
    );

    // 18. time/start/increase
    reg_static(
        reg,
        "time/start/increase",
        "Shift start time forward",
        "Shift start time forward",
        "Shift the start time of the current timing unit forward",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            if ctx.karaoke_mode {
                ctx.audio_karaoke_timing.modify_start(1);
            } else {
                ctx.audio_dialogue_timing.modify_start(1);
            }
            sync_after_audio_timing_edit(ctx);
            Ok(())
        },
    );
}
