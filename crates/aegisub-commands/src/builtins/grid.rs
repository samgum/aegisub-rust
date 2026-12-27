//! Category `grid` — 22 commands (line navigation, move up/down, swap, sort all & selected
//! by start/end/style/actor/effect/layer, and override tag hiding modes).

use std::cmp::Ordering;
use std::collections::BTreeSet;

use aegisub_ass::{AssDialogue, AssFile, CommitType};
use aegisub_core::Time;

use crate::builtins::reg_static;
use crate::command::{CommandFlags, CommandRegistry};
use crate::context::{AppContext, TagHideMode};

fn sel_nonempty(ctx: &AppContext) -> bool {
    !ctx.selection.selected_indices.is_empty()
}

fn sel_multiple(ctx: &AppContext) -> bool {
    ctx.selection.selected_indices.len() > 1
}

fn sort_all(ctx: &mut AppContext, comp: fn(&AssDialogue, &AssDialogue) -> Ordering) {
    ctx.subs.file_mut().sort_lines(comp, None);
    ctx.subs.commit("sort", CommitType::ORDER, None);
    ctx.sync_subtitles_provider();
    ctx.sync_audio_timing_from_selection();
}

fn sort_selected(ctx: &mut AppContext, comp: fn(&AssDialogue, &AssDialogue) -> Ordering) {
    let sel = ctx.selection.selected_indices.clone();
    ctx.subs.file_mut().sort_lines(comp, Some(&sel));
    ctx.subs.commit("sort", CommitType::ORDER, None);
    ctx.sync_subtitles_provider();
    ctx.sync_audio_timing_from_selection();
}

fn set_tag_mode(ctx: &mut AppContext, mode: TagHideMode) {
    ctx.tag_hide_mode = mode;
    ctx.set_int_option("Subtitle/Grid/Hide Overrides", mode.as_i64());
}

pub fn register(reg: &mut CommandRegistry) {
    // 1. grid/line/next
    reg_static(
        reg,
        "grid/line/next",
        "Next Line",
        "Next Line",
        "Move to the next subtitle line",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            let total = ctx.subs.file().events.len();
            ctx.selection.next_line(total);
            ctx.refresh_original_text();
            ctx.sync_audio_timing_from_selection();
            Ok(())
        },
    );

    // 2. grid/line/next/create
    reg_static(
        reg,
        "grid/line/next/create",
        "Next Line",
        "Next Line",
        "Move to the next subtitle line, creating a new one if needed",
        Some("button_audio_commit"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.commit_audio_timing();
            let total = ctx.subs.file().events.len();
            let prev_active = ctx.selection.active_line_idx;
            ctx.selection.next_line(total);
            if ctx.selection.active_line_idx == prev_active {
                if let Some(cur_idx) = prev_active {
                    if let Some(cur) = ctx.subs.file().events.get(cur_idx).cloned() {
                        let dur = ctx.default_duration_ms();
                        let mut nl = AssDialogue::new();
                        nl.start = cur.end;
                        nl.end = Time::new(cur.end.ms() + dur);
                        nl.style = cur.style;
                        let insert_pos = cur_idx + 1;
                        ctx.subs.file_mut().events.insert(insert_pos, nl);
                        ctx.subs
                            .commit("line insertion", CommitType::DIAG_ADDREM, None);
                        let mut sel = BTreeSet::new();
                        sel.insert(insert_pos);
                        ctx.selection.set_selection(sel, Some(insert_pos));
                        ctx.sync_subtitles_provider();
                    }
                }
            }
            ctx.refresh_original_text();
            ctx.sync_audio_timing_from_selection();
            Ok(())
        },
    );

    // 3. grid/line/prev
    reg_static(
        reg,
        "grid/line/prev",
        "Previous Line",
        "Previous Line",
        "Move to the previous line",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            let total = ctx.subs.file().events.len();
            ctx.selection.prev_line(total);
            ctx.refresh_original_text();
            ctx.sync_audio_timing_from_selection();
            Ok(())
        },
    );

    // 4. grid/sort/actor
    reg_static(
        reg,
        "grid/sort/actor",
        "&Actor Name",
        "Actor Name",
        "Sort all subtitles by their actor names",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            sort_all(ctx, AssFile::comp_actor);
            Ok(())
        },
    );

    // 5. grid/sort/effect
    reg_static(
        reg,
        "grid/sort/effect",
        "&Effect",
        "Effect",
        "Sort all subtitles by their effects",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            sort_all(ctx, AssFile::comp_effect);
            Ok(())
        },
    );

    // 6. grid/sort/end
    reg_static(
        reg,
        "grid/sort/end",
        "&End Time",
        "End Time",
        "Sort all subtitles by their end times",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            sort_all(ctx, AssFile::comp_end);
            Ok(())
        },
    );

    // 7. grid/sort/layer
    reg_static(
        reg,
        "grid/sort/layer",
        "&Layer",
        "Layer",
        "Sort all subtitles by their layer number",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            sort_all(ctx, AssFile::comp_layer);
            Ok(())
        },
    );

    // 8. grid/sort/start
    reg_static(
        reg,
        "grid/sort/start",
        "&Start Time",
        "Start Time",
        "Sort all subtitles by their start times",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            sort_all(ctx, AssFile::comp_start);
            Ok(())
        },
    );

    // 9. grid/sort/style
    reg_static(
        reg,
        "grid/sort/style",
        "St&yle Name",
        "Style Name",
        "Sort all subtitles by their style names",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            sort_all(ctx, AssFile::comp_style);
            Ok(())
        },
    );

    // 10. grid/sort/actor/selected
    reg_static(
        reg,
        "grid/sort/actor/selected",
        "&Actor Name",
        "Actor Name",
        "Sort selected subtitles by their actor names",
        None,
        CommandFlags::VALIDATE,
        Some(sel_multiple),
        None,
        |ctx| {
            sort_selected(ctx, AssFile::comp_actor);
            Ok(())
        },
    );

    // 11. grid/sort/effect/selected
    reg_static(
        reg,
        "grid/sort/effect/selected",
        "&Effect",
        "Effect",
        "Sort selected subtitles by their effects",
        None,
        CommandFlags::VALIDATE,
        Some(sel_multiple),
        None,
        |ctx| {
            sort_selected(ctx, AssFile::comp_effect);
            Ok(())
        },
    );

    // 12. grid/sort/end/selected
    reg_static(
        reg,
        "grid/sort/end/selected",
        "&End Time",
        "End Time",
        "Sort selected subtitles by their end times",
        None,
        CommandFlags::VALIDATE,
        Some(sel_multiple),
        None,
        |ctx| {
            sort_selected(ctx, AssFile::comp_end);
            Ok(())
        },
    );

    // 13. grid/sort/layer/selected
    reg_static(
        reg,
        "grid/sort/layer/selected",
        "&Layer",
        "Layer",
        "Sort selected subtitles by their layer number",
        None,
        CommandFlags::VALIDATE,
        Some(sel_multiple),
        None,
        |ctx| {
            sort_selected(ctx, AssFile::comp_layer);
            Ok(())
        },
    );

    // 14. grid/sort/start/selected
    reg_static(
        reg,
        "grid/sort/start/selected",
        "&Start Time",
        "Start Time",
        "Sort selected subtitles by their start times",
        None,
        CommandFlags::VALIDATE,
        Some(sel_multiple),
        None,
        |ctx| {
            sort_selected(ctx, AssFile::comp_start);
            Ok(())
        },
    );

    // 15. grid/sort/style/selected
    reg_static(
        reg,
        "grid/sort/style/selected",
        "St&yle Name",
        "Style Name",
        "Sort selected subtitles by their style names",
        None,
        CommandFlags::VALIDATE,
        Some(sel_multiple),
        None,
        |ctx| {
            sort_selected(ctx, AssFile::comp_style);
            Ok(())
        },
    );

    // 16. grid/move/down
    reg_static(
        reg,
        "grid/move/down",
        "Move line down",
        "Move line down",
        "Move the selected lines down one row",
        None,
        CommandFlags::VALIDATE,
        Some(sel_nonempty),
        None,
        |ctx| {
            let len = ctx.subs.file().events.len();
            if len < 2 {
                return Ok(());
            }
            let old_sel = ctx.selection.selected_indices.clone();
            let mut new_sel = old_sel.clone();
            let mut moved = false;

            for i in (0..len - 1).rev() {
                if new_sel.contains(&i) && !new_sel.contains(&(i + 1)) {
                    ctx.subs.file_mut().events.swap(i, i + 1);
                    new_sel.remove(&i);
                    new_sel.insert(i + 1);
                    if ctx.selection.active_line_idx == Some(i) {
                        ctx.selection.active_line_idx = Some(i + 1);
                    }
                    moved = true;
                }
            }

            if moved {
                ctx.selection.selected_indices = new_sel;
                ctx.subs.commit("move lines", CommitType::ORDER, None);
                ctx.sync_subtitles_provider();
                ctx.sync_audio_timing_from_selection();
            }
            Ok(())
        },
    );

    // 17. grid/move/up
    reg_static(
        reg,
        "grid/move/up",
        "Move line up",
        "Move line up",
        "Move the selected lines up one row",
        None,
        CommandFlags::VALIDATE,
        Some(sel_nonempty),
        None,
        |ctx| {
            let len = ctx.subs.file().events.len();
            if len < 2 {
                return Ok(());
            }
            let old_sel = ctx.selection.selected_indices.clone();
            let mut new_sel = old_sel.clone();
            let mut moved = false;

            for i in 1..len {
                if new_sel.contains(&i) && !new_sel.contains(&(i - 1)) {
                    ctx.subs.file_mut().events.swap(i, i - 1);
                    new_sel.remove(&i);
                    new_sel.insert(i - 1);
                    if ctx.selection.active_line_idx == Some(i) {
                        ctx.selection.active_line_idx = Some(i - 1);
                    }
                    moved = true;
                }
            }

            if moved {
                ctx.selection.selected_indices = new_sel;
                ctx.subs.commit("move lines", CommitType::ORDER, None);
                ctx.sync_subtitles_provider();
                ctx.sync_audio_timing_from_selection();
            }
            Ok(())
        },
    );

    // 18. grid/swap
    reg_static(
        reg,
        "grid/swap",
        "Swap Lines",
        "Swap Lines",
        "Swap the two selected lines",
        Some("arrow_sort"),
        CommandFlags::VALIDATE,
        Some(|ctx| ctx.selection.selected_indices.len() == 2),
        None,
        |ctx| {
            let sel = ctx.selection.sorted_selection();
            if sel.len() == 2 {
                let (a, b) = (sel[0], sel[1]);
                if b < ctx.subs.file().events.len() {
                    ctx.subs.file_mut().events.swap(a, b);
                    ctx.subs.commit("swap lines", CommitType::ORDER, None);
                    ctx.sync_subtitles_provider();
                    ctx.sync_audio_timing_from_selection();
                }
            }
            Ok(())
        },
    );

    // 19. grid/tag/cycle_hiding
    reg_static(
        reg,
        "grid/tag/cycle_hiding",
        "Cycle Tag Hiding Mode",
        "Cycle Tag Hiding Mode",
        "Cycle through tag hiding modes",
        Some("toggle_tag_hiding"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            let next = ctx.tag_hide_mode.cycle();
            set_tag_mode(ctx, next);
            let msg = match next {
                TagHideMode::Show => "ASS Override Tag mode set to show full tags.",
                TagHideMode::Simplify => "ASS Override Tag mode set to simplify tags.",
                TagHideMode::Hide => "ASS Override Tag mode set to hide tags.",
            };
            ctx.set_status(msg);
            Ok(())
        },
    );

    // 20. grid/tags/hide
    reg_static(
        reg,
        "grid/tags/hide",
        "&Hide Tags",
        "Hide Tags",
        "Hide override tags in the subtitle grid",
        None,
        CommandFlags::RADIO,
        None,
        Some(|ctx| ctx.tag_hide_mode == TagHideMode::Hide),
        |ctx| {
            set_tag_mode(ctx, TagHideMode::Hide);
            Ok(())
        },
    );

    // 21. grid/tags/show
    reg_static(
        reg,
        "grid/tags/show",
        "Sh&ow Tags",
        "Show Tags",
        "Show full override tags in the subtitle grid",
        None,
        CommandFlags::RADIO,
        None,
        Some(|ctx| ctx.tag_hide_mode == TagHideMode::Show),
        |ctx| {
            set_tag_mode(ctx, TagHideMode::Show);
            Ok(())
        },
    );

    // 22. grid/tags/simplify
    reg_static(
        reg,
        "grid/tags/simplify",
        "S&implify Tags",
        "Simplify Tags",
        "Replace override tags in the subtitle grid with a simplified placeholder",
        None,
        CommandFlags::RADIO,
        None,
        Some(|ctx| ctx.tag_hide_mode == TagHideMode::Simplify),
        |ctx| {
            set_tag_mode(ctx, TagHideMode::Simplify);
            Ok(())
        },
    );
}
