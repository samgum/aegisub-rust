//! Category `edit` — 32 commands (undo/redo, find/replace, 4 colors, font, bold/italic/
//! underline/strikeout, line copy/cut/delete/duplicate/paste/paste_over, join x3, recombine,
//! split x6, revert/insert_original/clear/clear_text).

use std::collections::BTreeSet;

use aegisub_ass::{
    AssDialogue, AssDialogueBlock, AssFile, AssStyle, CommitType,
};
use aegisub_core::{Karaoke, Time, TimeMode};

use crate::builtins::reg_static;
use crate::command::{Command, CommandFlags, CommandRegistry};
use crate::context::{AppContext, DialogRequest};
use crate::Result;

fn sel_nonempty(ctx: &AppContext) -> bool {
    !ctx.selection.selected_indices.is_empty()
}

fn sel_multiple(ctx: &AppContext) -> bool {
    ctx.selection.selected_indices.len() > 1
}

fn video_and_sel_nonempty(ctx: &AppContext) -> bool {
    ctx.video.is_loaded() && !ctx.selection.selected_indices.is_empty()
}

/// Clamp byte index `pos` to a valid UTF-8 char boundary in `s`.
fn clamp_char_boundary(s: &str, pos: usize) -> usize {
    let mut p = pos.min(s.len());
    while p > 0 && !s.is_char_boundary(p) {
        p -= 1;
    }
    p
}

/// Count plain (non-`{...}`) bytes preceding raw byte position `pos` (matching upstream `normalize_pos`).
fn normalize_pos(text: &str, pos: usize) -> usize {
    let bytes = text.as_bytes();
    let limit = pos.min(bytes.len());
    let mut plain_len = 0usize;
    let mut in_block = false;
    for &b in &bytes[..limit] {
        if b == b'{' {
            in_block = true;
        }
        if !in_block {
            plain_len += 1;
        }
        if b == b'}' && in_block {
            in_block = false;
        }
    }
    plain_len
}

/// Find the index into `line.parse_tags()` corresponding to normalized plain byte position `pos`.
fn block_at_pos(text: &str, mut pos: isize) -> isize {
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return 0;
    }
    let max = bytes.len() - 1;
    let mut n: isize = 0;
    let mut in_block = false;

    for i in 0..=max {
        if bytes[i] == b'{' {
            if !in_block && i > 0 && pos >= 0 {
                n += 1;
            }
            in_block = true;
        } else if bytes[i] == b'}' && in_block {
            in_block = false;
            if pos > 0 && (i + 1 == max || (i + 1 <= max && bytes[i + 1] != b'{')) {
                n += 1;
            }
        } else if !in_block {
            pos -= 1;
            if pos == 0 {
                return n + isize::from(i < max && bytes[i + 1] == b'{');
            }
        }
    }

    n - isize::from(in_block)
}

fn find_bool_tag_value(
    blocks: &[AssDialogueBlock],
    blockn: isize,
    initial: bool,
    tag_name: &str,
) -> bool {
    if blocks.is_empty() || blockn < 0 {
        return initial;
    }
    let end = ((blockn as usize) + 1).min(blocks.len());
    for block in blocks[..end].iter().rev() {
        if let AssDialogueBlock::Override(ovr) = block {
            for tag in ovr.tags.iter().rev() {
                if tag.name == tag_name {
                    if let Some(p) = tag.params.first() {
                        return p.get_bool(initial);
                    }
                }
            }
        }
    }
    initial
}

fn set_override_tag_at(
    line: &mut AssDialogue,
    tag: &str,
    value: &str,
    norm_pos: usize,
    mut orig_pos: usize,
) -> isize {
    let mut blocks = line.parse_tags();
    let mut blockn = block_at_pos(&line.text, norm_pos as isize);
    if blockn >= blocks.len() as isize {
        blockn = blocks.len() as isize - 1;
    }

    let mut target_plain = false;
    let mut target_ovr_idx: Option<usize> = None;

    while blockn >= 0 && !target_plain && target_ovr_idx.is_none() {
        let idx = blockn as usize;
        match &blocks[idx] {
            AssDialogueBlock::Plain(_) => {
                target_plain = true;
            }
            AssDialogueBlock::Drawing { .. } => {
                blockn -= 1;
            }
            AssDialogueBlock::Comment(_) => {
                blockn -= 1;
                let prefix = &line.text[..clamp_char_boundary(&line.text, orig_pos)];
                orig_pos = prefix.rfind('{').unwrap_or(0);
            }
            AssDialogueBlock::Override(_) => {
                target_ovr_idx = Some(idx);
            }
        }
    }

    if blockn < 0 {
        orig_pos = 0;
    }

    let insert = format!("{tag}{value}");
    let mut shift = insert.len() as isize;

    if target_plain || blockn < 0 {
        let cut = clamp_char_boundary(&line.text, orig_pos);
        let mut new_text = String::with_capacity(line.text.len() + insert.len() + 2);
        new_text.push_str(&line.text[..cut]);
        new_text.push('{');
        new_text.push_str(&insert);
        new_text.push('}');
        new_text.push_str(&line.text[cut..]);
        line.text = new_text;
        shift += 2;
    } else if let Some(ovr_idx) = target_ovr_idx {
        if let AssDialogueBlock::Override(ref mut ovr) = blocks[ovr_idx] {
            let alt = if tag == "\\c" { "\\1c" } else { "" };
            let mut found = false;
            let mut i = 0;
            while i < ovr.tags.len() {
                if ovr.tags[i].name == tag || (!alt.is_empty() && ovr.tags[i].name == alt) {
                    shift -= ovr.tags[i].to_ass_string().len() as isize;
                    if found {
                        ovr.tags.remove(i);
                        continue;
                    } else {
                        if let Some(p) = ovr.tags[i].params.first_mut() {
                            p.set_str(value);
                        }
                        found = true;
                    }
                }
                i += 1;
            }
            if !found {
                ovr.add_tag(&insert);
            }
        }
        line.update_text(&blocks);
    }

    shift
}

fn toggle_override_tag(
    ctx: &mut AppContext,
    style_field: fn(&AssStyle) -> bool,
    tag: &str,
    undo_msg: &str,
) {
    let Some(active_idx) = ctx.selection.active_line_idx else {
        return;
    };
    let Some(active_text) = ctx.subs.file().events.get(active_idx).map(|e| e.text.clone()) else {
        return;
    };

    let sel_start = ctx.edit_sel_start.min(active_text.len());
    let sel_end = ctx.edit_sel_end.min(active_text.len()).max(sel_start);
    let norm_sel_start = normalize_pos(&active_text, sel_start);
    let norm_sel_end = normalize_pos(&active_text, sel_end);
    let selected = ctx.selection.sorted_selection();
    let default_style = AssStyle::default();
    let mut active_sel_shift: isize = 0;

    for idx in selected {
        let style_name = match ctx.subs.file().events.get(idx) {
            Some(e) => e.style.clone(),
            None => continue,
        };
        let base_state = ctx
            .subs
            .file()
            .get_style(&style_name)
            .map(style_field)
            .unwrap_or_else(|| style_field(&default_style));

        if let Some(line) = ctx.subs.file_mut().events.get_mut(idx) {
            let blocks = line.parse_tags();
            let blockn = block_at_pos(&line.text, norm_sel_start as isize);
            let cur_state = find_bool_tag_value(&blocks, blockn, base_state, tag);

            let first_val = if cur_state { "0" } else { "1" };
            let second_val = if cur_state { "1" } else { "0" };

            let shift = set_override_tag_at(line, tag, first_val, norm_sel_start, sel_start);
            if sel_start != sel_end {
                let end_pos = (sel_end as isize + shift).max(0) as usize;
                set_override_tag_at(line, tag, second_val, norm_sel_end, end_pos);
            }
            if idx == active_idx {
                active_sel_shift = shift;
            }
        }
    }

    ctx.subs.commit(undo_msg, CommitType::DIAG_TEXT, None);
    if active_sel_shift != 0 {
        ctx.edit_sel_start = (sel_start as isize + active_sel_shift).max(0) as usize;
        ctx.edit_sel_end = (sel_end as isize + active_sel_shift).max(0) as usize;
        ctx.edit_cursor_pos = ctx.edit_sel_start;
    }
    ctx.sync_subtitles_provider();
}

fn copy_lines(ctx: &mut AppContext) {
    let sel = ctx.selection.sorted_selection();
    let mut lines = Vec::with_capacity(sel.len());
    for idx in sel {
        if let Some(ev) = ctx.subs.file().events.get(idx) {
            lines.push(ev.get_entry_data());
        }
    }
    ctx.clipboard_text = lines.join("\n");
}

fn delete_lines(ctx: &mut AppContext, commit_msg: &str) {
    let sel = ctx.selection.selected_indices.clone();
    if sel.is_empty() {
        return;
    }

    let first_sel = *sel.iter().next().unwrap_or(&0);
    let mut idx = 0usize;
    ctx.subs.file_mut().events.retain(|_| {
        let keep = !sel.contains(&idx);
        idx += 1;
        keep
    });

    if ctx.subs.file().events.is_empty() {
        ctx.subs.file_mut().events.push(AssDialogue::new());
    }

    let new_len = ctx.subs.file().events.len();
    let new_active = first_sel.min(new_len - 1);

    ctx.subs.commit(commit_msg, CommitType::DIAG_ADDREM, None);
    let mut new_sel = BTreeSet::new();
    new_sel.insert(new_active);
    ctx.selection.set_selection(new_sel, Some(new_active));
    ctx.refresh_original_text();
    ctx.sync_subtitles_provider();
    ctx.sync_audio_timing_from_selection();
}

fn duplicate_lines(ctx: &mut AppContext, shift: i32) {
    let sel = ctx.selection.selected_indices.clone();
    if sel.is_empty() {
        return;
    }

    let cur_frame = ctx.video.frame_n();
    let video_loaded = ctx.video.is_loaded();
    let old_events = std::mem::take(&mut ctx.subs.file_mut().events);
    let mut new_events = Vec::with_capacity(old_events.len() + sel.len());
    let mut new_sel = BTreeSet::new();
    let mut new_active = None;

    let mut i = 0usize;
    while i < old_events.len() {
        if !sel.contains(&i) {
            new_events.push(old_events[i].clone());
            i += 1;
            continue;
        }

        // Contiguous selected block [block_start..block_end)
        let block_start = i;
        while i < old_events.len() && sel.contains(&i) {
            i += 1;
        }
        let block_end = i;

        let mut originals: Vec<AssDialogue> = old_events[block_start..block_end].to_vec();
        let mut clones: Vec<AssDialogue> = originals.iter().map(AssDialogue::duplicate).collect();

        if shift != 0 && video_loaded {
            for (orig, dup) in originals.iter_mut().zip(clones.iter_mut()) {
                let old_start = ctx.video.frame_at_time(dup.start.ms(), TimeMode::Start);
                let old_end = ctx.video.frame_at_time(dup.end.ms(), TimeMode::End);

                if cur_frame < old_start || cur_frame > old_end {
                    dup.start = Time::new(ctx.video.time_at_frame(cur_frame, TimeMode::Start));
                    dup.end = Time::new(ctx.video.time_at_frame(cur_frame, TimeMode::End));
                } else if shift < 0 {
                    orig.end = Time::new(ctx.video.time_at_frame(cur_frame - 1, TimeMode::End));
                    dup.start = Time::new(ctx.video.time_at_frame(cur_frame, TimeMode::Start));
                } else {
                    orig.end = Time::new(ctx.video.time_at_frame(cur_frame, TimeMode::End));
                    dup.start = Time::new(ctx.video.time_at_frame(cur_frame + 1, TimeMode::Start));
                }
            }
        }

        new_events.extend(originals);
        for dup in clones {
            let pos = new_events.len();
            new_events.push(dup);
            new_sel.insert(pos);
            if new_active.is_none() {
                new_active = Some(pos);
            }
        }
    }

    ctx.subs.file_mut().events = new_events;
    if new_sel.is_empty() {
        return;
    }

    ctx.subs.commit(
        if shift != 0 { "split" } else { "duplicate lines" },
        CommitType::DIAG_ADDREM | CommitType::DIAG_TIME,
        None,
    );
    ctx.selection.set_selection(new_sel, new_active);
    ctx.refresh_original_text();
    ctx.sync_subtitles_provider();
    ctx.sync_audio_timing_from_selection();
}

fn combine_lines(
    ctx: &mut AppContext,
    combiner: fn(&mut AssDialogue, Option<&AssDialogue>),
    msg: &str,
) {
    let sel = ctx.selection.sorted_selection();
    if sel.len() < 2 {
        return;
    }

    let first_idx = sel[0];
    let rest: Vec<AssDialogue> = sel[1..]
        .iter()
        .filter_map(|&idx| ctx.subs.file().events.get(idx).cloned())
        .collect();

    if let Some(first) = ctx.subs.file_mut().events.get_mut(first_idx) {
        combiner(first, None);
        for other in &rest {
            combiner(first, Some(other));
            if other.end > first.end {
                first.end = other.end;
            }
        }
    }

    let remove_set: BTreeSet<usize> = sel[1..].iter().copied().collect();
    let mut cur = 0usize;
    ctx.subs.file_mut().events.retain(|_| {
        let keep = !remove_set.contains(&cur);
        cur += 1;
        keep
    });

    ctx.subs
        .commit(msg, CommitType::DIAG_ADDREM | CommitType::DIAG_FULL, None);
    let mut new_sel = BTreeSet::new();
    new_sel.insert(first_idx);
    ctx.selection.set_selection(new_sel, Some(first_idx));
    ctx.refresh_original_text();
    ctx.sync_subtitles_provider();
    ctx.sync_audio_timing_from_selection();
}

fn combine_karaoke(first: &mut AssDialogue, second: Option<&AssDialogue>) {
    match second {
        Some(sec) => {
            let cs = ((sec.end.ms() - sec.start.ms()) / 10).max(0);
            first.text = format!("{}{{\\k{cs}}}{}", first.text, sec.text);
        }
        None => {
            let cs = ((first.end.ms() - first.start.ms()) / 10).max(0);
            first.text = format!("{{\\k{cs}}}{}", first.text);
        }
    }
}

fn combine_concat(first: &mut AssDialogue, second: Option<&AssDialogue>) {
    if let Some(sec) = second {
        first.text = format!("{} {}", first.text, sec.text);
    }
}

fn combine_drop(_first: &mut AssDialogue, _second: Option<&AssDialogue>) {}

fn parse_clipboard_dialogue(raw: &str) -> AssDialogue {
    let trimmed = raw.trim();
    AssDialogue::parse(trimmed).unwrap_or_else(|_| {
        let mut d = AssDialogue::new();
        d.end = Time::new(0);
        d.text = trimmed.to_string();
        d
    })
}

fn trim_recombine_text(mut text: &str) -> String {
    loop {
        if let Some(rest) = text
            .strip_prefix(' ')
            .or_else(|| text.strip_prefix('\t'))
            .or_else(|| text.strip_prefix("\\N"))
            .or_else(|| text.strip_prefix("\\n"))
            .or_else(|| text.strip_prefix("\\h"))
        {
            text = rest;
        } else {
            break;
        }
    }
    loop {
        if let Some(rest) = text
            .strip_suffix(' ')
            .or_else(|| text.strip_suffix('\t'))
            .or_else(|| text.strip_suffix("\\N"))
            .or_else(|| text.strip_suffix("\\n"))
            .or_else(|| text.strip_suffix("\\h"))
        {
            text = rest;
        } else {
            break;
        }
    }
    text.to_string()
}

fn expand_times(src: &AssDialogue, dst: &mut AssDialogue) {
    if src.start < dst.start {
        dst.start = src.start;
    }
    if src.end > dst.end {
        dst.end = src.end;
    }
}

fn check_start_recombine(d1: &mut AssDialogue, d2: &mut AssDialogue) -> bool {
    if !d2.text.is_empty() && d1.text.starts_with(&d2.text) {
        let rest = d1.text[d2.text.len()..].to_string();
        d1.text = trim_recombine_text(&rest);
        expand_times(d1, d2);
        true
    } else {
        false
    }
}

fn check_end_recombine(d1: &mut AssDialogue, d2: &mut AssDialogue) -> bool {
    if !d2.text.is_empty() && d1.text.ends_with(&d2.text) {
        let prefix = d1.text[..d1.text.len() - d2.text.len()].to_string();
        d1.text = trim_recombine_text(&prefix);
        expand_times(d1, d2);
        true
    } else {
        false
    }
}

fn split_at_cursor<F>(ctx: &mut AppContext, set_time: F)
where
    F: FnOnce(&mut AssDialogue, &mut AssDialogue, &AppContext),
{
    let Some(active_idx) = ctx.selection.active_line_idx else {
        return;
    };
    let Some(orig_line) = ctx.subs.file().events.get(active_idx).cloned() else {
        return;
    };

    let cut = clamp_char_boundary(&orig_line.text, ctx.edit_sel_start);
    let mut n1 = orig_line.clone();
    let mut n2 = orig_line.duplicate();
    n1.text = orig_line.text[..cut].trim_end().to_string();
    n2.text = orig_line.text[cut..].trim_start().to_string();
    set_time(&mut n1, &mut n2, ctx);

    let events = &mut ctx.subs.file_mut().events;
    events[active_idx] = n1;
    events.insert(active_idx + 1, n2);

    ctx.subs
        .commit("split", CommitType::DIAG_ADDREM | CommitType::DIAG_FULL, None);
    ctx.refresh_original_text();
    ctx.sync_subtitles_provider();
    ctx.sync_audio_timing_from_selection();
}

struct EditUndo;

impl Command for EditUndo {
    fn name(&self) -> &str {
        "edit/undo"
    }

    fn menu_name(&self, ctx: &AppContext) -> String {
        match ctx.subs.undo_description() {
            Some(desc) => format!("&Undo {desc}"),
            None => "Nothing to &undo".to_string(),
        }
    }

    fn display_name(&self, ctx: &AppContext) -> String {
        match ctx.subs.undo_description() {
            Some(desc) => format!("Undo {desc}"),
            None => "Nothing to undo".to_string(),
        }
    }

    fn help(&self, _ctx: &AppContext) -> String {
        "Undo last action".to_string()
    }

    fn icon_name(&self) -> Option<&str> {
        Some("undo_button")
    }

    fn flags(&self) -> CommandFlags {
        CommandFlags::VALIDATE | CommandFlags::DYNAMIC_NAME
    }

    fn validate(&self, ctx: &AppContext) -> bool {
        ctx.subs.can_undo()
    }

    fn execute(&self, ctx: &mut AppContext) -> Result<()> {
        if ctx.subs.undo() {
            ctx.clamp_selection();
            ctx.refresh_original_text();
            ctx.sync_subtitles_provider();
            ctx.sync_audio_timing_from_selection();
        }
        Ok(())
    }
}

struct EditRedo;

impl Command for EditRedo {
    fn name(&self) -> &str {
        "edit/redo"
    }

    fn menu_name(&self, ctx: &AppContext) -> String {
        match ctx.subs.redo_description() {
            Some(desc) => format!("&Redo {desc}"),
            None => "Nothing to &redo".to_string(),
        }
    }

    fn display_name(&self, ctx: &AppContext) -> String {
        match ctx.subs.redo_description() {
            Some(desc) => format!("Redo {desc}"),
            None => "Nothing to redo".to_string(),
        }
    }

    fn help(&self, _ctx: &AppContext) -> String {
        "Redo last undone action".to_string()
    }

    fn icon_name(&self) -> Option<&str> {
        Some("redo_button")
    }

    fn flags(&self) -> CommandFlags {
        CommandFlags::VALIDATE | CommandFlags::DYNAMIC_NAME
    }

    fn validate(&self, ctx: &AppContext) -> bool {
        ctx.subs.can_redo()
    }

    fn execute(&self, ctx: &mut AppContext) -> Result<()> {
        if ctx.subs.redo() {
            ctx.clamp_selection();
            ctx.refresh_original_text();
            ctx.sync_subtitles_provider();
            ctx.sync_audio_timing_from_selection();
        }
        Ok(())
    }
}

pub fn register(reg: &mut CommandRegistry) {
    // 1. edit/color/primary
    reg_static(
        reg,
        "edit/color/primary",
        "Primary Color...",
        "Primary Color",
        "Set the primary fill color (\\c) at the cursor position",
        Some("button_color_one"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::ColorPicker { target: 1 });
            Ok(())
        },
    );

    // 2. edit/color/secondary
    reg_static(
        reg,
        "edit/color/secondary",
        "Secondary Color...",
        "Secondary Color",
        "Set the secondary (karaoke) fill color (\\2c) at the cursor position",
        Some("button_color_two"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::ColorPicker { target: 2 });
            Ok(())
        },
    );

    // 3. edit/color/outline
    reg_static(
        reg,
        "edit/color/outline",
        "Outline Color...",
        "Outline Color",
        "Set the outline color (\\3c) at the cursor position",
        Some("button_color_three"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::ColorPicker { target: 3 });
            Ok(())
        },
    );

    // 4. edit/color/shadow
    reg_static(
        reg,
        "edit/color/shadow",
        "Shadow Color...",
        "Shadow Color",
        "Set the shadow color (\\4c) at the cursor position",
        Some("button_color_four"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::ColorPicker { target: 4 });
            Ok(())
        },
    );

    // 5. edit/font
    reg_static(
        reg,
        "edit/font",
        "Font Face...",
        "Font Face",
        "Select a font face and size",
        Some("button_fontname"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::FontPicker);
            Ok(())
        },
    );

    // 6. edit/find_replace
    reg_static(
        reg,
        "edit/find_replace",
        "Find and R&eplace...",
        "Find and Replace",
        "Find and replace words in subtitles",
        Some("find_replace_menu"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.video.stop();
            ctx.push_dialog(DialogRequest::FindReplace { replace: true });
            Ok(())
        },
    );

    // 7. edit/line/copy
    reg_static(
        reg,
        "edit/line/copy",
        "&Copy Lines",
        "Copy Lines",
        "Copy subtitles to the clipboard",
        Some("copy_button"),
        CommandFlags::VALIDATE,
        Some(sel_nonempty),
        None,
        |ctx| {
            copy_lines(ctx);
            Ok(())
        },
    );

    // 8. edit/line/cut
    reg_static(
        reg,
        "edit/line/cut",
        "Cu&t Lines",
        "Cut Lines",
        "Cut subtitles",
        Some("cut_button"),
        CommandFlags::VALIDATE,
        Some(sel_nonempty),
        None,
        |ctx| {
            copy_lines(ctx);
            delete_lines(ctx, "cut lines");
            Ok(())
        },
    );

    // 9. edit/line/delete
    reg_static(
        reg,
        "edit/line/delete",
        "De&lete Lines",
        "Delete Lines",
        "Delete currently selected lines",
        Some("delete_button"),
        CommandFlags::VALIDATE,
        Some(sel_nonempty),
        None,
        |ctx| {
            delete_lines(ctx, "delete lines");
            Ok(())
        },
    );

    // 10. edit/line/duplicate
    reg_static(
        reg,
        "edit/line/duplicate",
        "&Duplicate Lines",
        "Duplicate Lines",
        "Duplicate the selected lines",
        None,
        CommandFlags::VALIDATE,
        Some(sel_nonempty),
        None,
        |ctx| {
            duplicate_lines(ctx, 0);
            Ok(())
        },
    );

    // 11. edit/line/split/after
    reg_static(
        reg,
        "edit/line/split/after",
        "Split lines after current frame",
        "Split lines after current frame",
        "Split the current line into a line which ends on the current frame and a line which starts on the next frame",
        None,
        CommandFlags::VALIDATE,
        Some(video_and_sel_nonempty),
        None,
        |ctx| {
            duplicate_lines(ctx, 1);
            Ok(())
        },
    );

    // 12. edit/line/split/before
    reg_static(
        reg,
        "edit/line/split/before",
        "Split lines before current frame",
        "Split lines before current frame",
        "Split the current line into a line which ends on the previous frame and a line which starts on the current frame",
        None,
        CommandFlags::VALIDATE,
        Some(video_and_sel_nonempty),
        None,
        |ctx| {
            duplicate_lines(ctx, -1);
            Ok(())
        },
    );

    // 13. edit/line/join/as_karaoke
    reg_static(
        reg,
        "edit/line/join/as_karaoke",
        "As &Karaoke",
        "As Karaoke",
        "Join selected lines in a single one, as karaoke",
        None,
        CommandFlags::VALIDATE,
        Some(sel_multiple),
        None,
        |ctx| {
            combine_lines(ctx, combine_karaoke, "join as karaoke");
            Ok(())
        },
    );

    // 14. edit/line/join/concatenate
    reg_static(
        reg,
        "edit/line/join/concatenate",
        "&Concatenate",
        "Concatenate",
        "Join selected lines in a single one, concatenating text together",
        None,
        CommandFlags::VALIDATE,
        Some(sel_multiple),
        None,
        |ctx| {
            combine_lines(ctx, combine_concat, "join lines");
            Ok(())
        },
    );

    // 15. edit/line/join/keep_first
    reg_static(
        reg,
        "edit/line/join/keep_first",
        "Keep &First",
        "Keep First",
        "Join selected lines in a single one, keeping text of first and discarding remaining",
        None,
        CommandFlags::VALIDATE,
        Some(sel_multiple),
        None,
        |ctx| {
            combine_lines(ctx, combine_drop, "join lines");
            Ok(())
        },
    );

    // 16. edit/line/paste
    reg_static(
        reg,
        "edit/line/paste",
        "&Paste Lines",
        "Paste Lines",
        "Paste subtitles",
        Some("paste_button"),
        CommandFlags::VALIDATE,
        Some(|ctx| !ctx.clipboard_text.is_empty()),
        None,
        |ctx| {
            let data = ctx.clipboard_text.clone();
            if data.is_empty() {
                return Ok(());
            }
            let parsed: Vec<AssDialogue> = data
                .lines()
                .filter(|l| !l.trim().is_empty())
                .map(parse_clipboard_dialogue)
                .collect();
            if parsed.is_empty() {
                return Ok(());
            }

            let insert_at = ctx
                .selection
                .active_line_idx
                .unwrap_or(0)
                .min(ctx.subs.file().events.len());
            let mut new_sel = BTreeSet::new();
            for (offset, diag) in parsed.into_iter().enumerate() {
                let pos = insert_at + offset;
                ctx.subs.file_mut().events.insert(pos, diag);
                new_sel.insert(pos);
            }
            ctx.subs.commit("paste", CommitType::DIAG_ADDREM, None);
            ctx.selection.set_selection(new_sel, Some(insert_at));
            ctx.refresh_original_text();
            ctx.sync_subtitles_provider();
            ctx.sync_audio_timing_from_selection();
            Ok(())
        },
    );

    // 17. edit/line/paste/over
    reg_static(
        reg,
        "edit/line/paste/over",
        "Paste Lines &Over...",
        "Paste Lines Over",
        "Paste subtitles over others",
        None,
        CommandFlags::VALIDATE,
        Some(|ctx| sel_nonempty(ctx) && !ctx.clipboard_text.is_empty()),
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::PasteOver);
            Ok(())
        },
    );

    // 18. edit/line/recombine
    reg_static(
        reg,
        "edit/line/recombine",
        "Recom&bine Lines",
        "Recombine Lines",
        "Recombine subtitles which have been split and merged",
        None,
        CommandFlags::VALIDATE,
        Some(sel_multiple),
        None,
        |ctx| {
            let sel = ctx.selection.sorted_selection();
            if sel.len() < 2 {
                return Ok(());
            }

            // Sort selected indices by line start time
            let mut order = sel.clone();
            order.sort_by_key(|&idx| ctx.subs.file().events[idx].start);

            for &idx in &order {
                let trimmed = trim_recombine_text(&ctx.subs.file().events[idx].text);
                ctx.subs.file_mut().events[idx].text = trimmed;
            }

            let mut deleted = BTreeSet::new();
            let last_pos = order.len() - 1;
            for pos in 0..last_pos {
                let i1 = order[pos];
                let i2_init = order[pos + 1];
                if deleted.contains(&i1) {
                    continue;
                }

                let t1 = ctx.subs.file().events[i1].text.clone();
                let t2 = ctx.subs.file().events[i2_init].text.clone();

                if t1 == t2 {
                    let src = ctx.subs.file().events[i1].clone();
                    expand_times(&src, &mut ctx.subs.file_mut().events[i2_init]);
                    deleted.insert(i1);
                    continue;
                }

                if t1.is_empty() {
                    deleted.insert(i1);
                    continue;
                }

                if pos + 1 == last_pos && t2.is_empty() {
                    deleted.insert(i2_init);
                    continue;
                }

                let mut p2 = pos + 1;
                while p2 <= last_pos {
                    let i2 = order[p2];
                    let mut d1 = ctx.subs.file().events[i1].clone();
                    let mut d2 = ctx.subs.file().events[i2].clone();
                    if check_start_recombine(&mut d2, &mut d1) {
                        ctx.subs.file_mut().events[i1] = d1;
                        ctx.subs.file_mut().events[i2] = d2;
                        p2 += 1;
                    } else {
                        break;
                    }
                }
                while p2 <= last_pos {
                    let i2 = order[p2];
                    let mut d1 = ctx.subs.file().events[i1].clone();
                    let mut d2 = ctx.subs.file().events[i2].clone();
                    if check_end_recombine(&mut d2, &mut d1) {
                        ctx.subs.file_mut().events[i1] = d1;
                        ctx.subs.file_mut().events[i2] = d2;
                        p2 += 1;
                    } else {
                        break;
                    }
                }
                while p2 <= last_pos {
                    let i2 = order[p2];
                    let mut d1 = ctx.subs.file().events[i1].clone();
                    let mut d2 = ctx.subs.file().events[i2].clone();
                    if check_end_recombine(&mut d1, &mut d2) {
                        ctx.subs.file_mut().events[i1] = d1;
                        ctx.subs.file_mut().events[i2] = d2;
                        p2 += 1;
                    } else {
                        break;
                    }
                }
                while p2 <= last_pos {
                    let i2 = order[p2];
                    let mut d1 = ctx.subs.file().events[i1].clone();
                    let mut d2 = ctx.subs.file().events[i2].clone();
                    if check_start_recombine(&mut d1, &mut d2) {
                        ctx.subs.file_mut().events[i1] = d1;
                        ctx.subs.file_mut().events[i2] = d2;
                        p2 += 1;
                    } else {
                        break;
                    }
                }
            }

            let mut old_idx = 0usize;
            let mut new_sel = BTreeSet::new();
            let sel_set = ctx.selection.selected_indices.clone();
            let mut kept_pos = 0usize;
            ctx.subs.file_mut().events.retain(|_| {
                let keep = !deleted.contains(&old_idx);
                if keep && sel_set.contains(&old_idx) {
                    new_sel.insert(kept_pos);
                }
                if keep {
                    kept_pos += 1;
                }
                old_idx += 1;
                keep
            });

            if ctx.subs.file().events.is_empty() {
                ctx.subs.file_mut().events.push(AssDialogue::new());
            }
            if new_sel.is_empty() {
                new_sel.insert(0);
            }
            let new_active = new_sel.iter().next().copied();

            ctx.subs.commit(
                "combining",
                CommitType::DIAG_ADDREM | CommitType::DIAG_FULL,
                None,
            );
            ctx.selection.set_selection(new_sel, new_active);
            ctx.refresh_original_text();
            ctx.sync_subtitles_provider();
            ctx.sync_audio_timing_from_selection();
            Ok(())
        },
    );

    // 19. edit/line/split/by_karaoke
    reg_static(
        reg,
        "edit/line/split/by_karaoke",
        "Split Lines (by karaoke)",
        "Split Lines (by karaoke)",
        "Use karaoke timing to split line into multiple smaller lines",
        None,
        CommandFlags::VALIDATE,
        Some(sel_nonempty),
        None,
        |ctx| {
            let sel_set = ctx.selection.selected_indices.clone();
            let old_events = std::mem::take(&mut ctx.subs.file_mut().events);
            let mut new_events = Vec::with_capacity(old_events.len());
            let mut new_sel = BTreeSet::new();
            let mut any_split = false;

            for (idx, line) in old_events.into_iter().enumerate() {
                if sel_set.contains(&idx) {
                    let syls = AssFile::parse_karaoke_syllables(&line);
                    let mut kara = Karaoke::new();
                    kara.set_line(syls, false, Some(line.end.ms()));
                    if kara.len() >= 2 {
                        any_split = true;
                        for syl in kara.syllables() {
                            let mut nl = line.duplicate();
                            nl.start = Time::new(syl.start_time);
                            nl.end = Time::new(syl.start_time + syl.duration);
                            nl.text = syl.get_text(false);
                            let pos = new_events.len();
                            new_events.push(nl);
                            new_sel.insert(pos);
                        }
                        continue;
                    }
                }
                new_events.push(line);
            }

            ctx.subs.file_mut().events = new_events;
            if !any_split {
                return Ok(());
            }

            ctx.subs.commit(
                "splitting",
                CommitType::DIAG_ADDREM | CommitType::DIAG_FULL,
                None,
            );
            let new_active = new_sel.iter().next().copied();
            ctx.selection.set_selection(new_sel, new_active);
            ctx.refresh_original_text();
            ctx.sync_subtitles_provider();
            ctx.sync_audio_timing_from_selection();
            Ok(())
        },
    );

    // 20. edit/line/split/estimate
    reg_static(
        reg,
        "edit/line/split/estimate",
        "Split at cursor (estimate times)",
        "Split at cursor (estimate times)",
        "Split the current line at the cursor, dividing the original line's duration between the new ones",
        None,
        CommandFlags::VALIDATE,
        Some(sel_nonempty),
        None,
        |ctx| {
            split_at_cursor(ctx, |n1, n2, _| {
                let len = n1.text.len() + n2.text.len();
                if len == 0 {
                    return;
                }
                let ratio = n1.text.len() as f64 / len as f64;
                let mid = ((n1.end.ms() - n1.start.ms()) as f64 * ratio) as i32 + n1.start.ms();
                let mid_time = Time::new(mid);
                n1.end = mid_time;
                n2.start = mid_time;
            });
            Ok(())
        },
    );

    // 21. edit/line/split/preserve
    reg_static(
        reg,
        "edit/line/split/preserve",
        "Split at cursor (preserve times)",
        "Split at cursor (preserve times)",
        "Split the current line at the cursor, setting both lines to the original line's times",
        None,
        CommandFlags::VALIDATE,
        Some(sel_nonempty),
        None,
        |ctx| {
            split_at_cursor(ctx, |_, _, _| {});
            Ok(())
        },
    );

    // 22. edit/line/split/video
    reg_static(
        reg,
        "edit/line/split/video",
        "Split at cursor (at video frame)",
        "Split at cursor (at video frame)",
        "Split the current line at the cursor, dividing the line's duration at the current video frame",
        None,
        CommandFlags::VALIDATE,
        Some(video_and_sel_nonempty),
        None,
        |ctx| {
            split_at_cursor(ctx, |n1, n2, c| {
                let lo = c.video.frame_at_time(n1.start.ms(), TimeMode::Start);
                let hi = c.video.frame_at_time(n1.end.ms(), TimeMode::End);
                let cur = c.video.frame_n().clamp(lo.min(hi), lo.max(hi));
                let split_t = Time::new(c.video.time_at_frame(cur, TimeMode::End));
                n1.end = split_t;
                n2.start = split_t;
            });
            Ok(())
        },
    );

    // 23. edit/style/bold
    reg_static(
        reg,
        "edit/style/bold",
        "Toggle Bold",
        "Toggle Bold",
        "Toggle bold (\\b) for the current selection or at the current cursor position",
        Some("button_bold"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            toggle_override_tag(ctx, |s| s.bold, "\\b", "toggle bold");
            Ok(())
        },
    );

    // 24. edit/style/italic
    reg_static(
        reg,
        "edit/style/italic",
        "Toggle Italics",
        "Toggle Italics",
        "Toggle italics (\\i) for the current selection or at the current cursor position",
        Some("button_italics"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            toggle_override_tag(ctx, |s| s.italic, "\\i", "toggle italic");
            Ok(())
        },
    );

    // 25. edit/style/underline
    reg_static(
        reg,
        "edit/style/underline",
        "Toggle Underline",
        "Toggle Underline",
        "Toggle underline (\\u) for the current selection or at the current cursor position",
        Some("button_underline"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            toggle_override_tag(ctx, |s| s.underline, "\\u", "toggle underline");
            Ok(())
        },
    );

    // 26. edit/style/strikeout
    reg_static(
        reg,
        "edit/style/strikeout",
        "Toggle Strikeout",
        "Toggle Strikeout",
        "Toggle strikeout (\\s) for the current selection or at the current cursor position",
        Some("button_strikeout"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            toggle_override_tag(ctx, |s| s.strikeout, "\\s", "toggle strikeout");
            Ok(())
        },
    );

    // 27. edit/redo
    reg.register(Box::new(EditRedo));

    // 28. edit/undo
    reg.register(Box::new(EditUndo));

    // 29. edit/revert
    reg_static(
        reg,
        "edit/revert",
        "Revert",
        "Revert",
        "Revert the active line to its initial state (shown in the upper editor)",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            let orig = ctx.original_text.clone();
            if let Some(line) = ctx.active_line_mut() {
                line.text = orig;
                ctx.subs.commit("revert line", CommitType::DIAG_TEXT, None);
                ctx.sync_subtitles_provider();
            }
            Ok(())
        },
    );

    // 30. edit/insert_original
    reg_static(
        reg,
        "edit/insert_original",
        "Insert Original",
        "Insert Original",
        "Insert the original line text at the cursor",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            let orig = ctx.original_text.clone();
            let sel_start = ctx.edit_sel_start;
            let sel_end = ctx.edit_sel_end;
            if let Some(line) = ctx.active_line_mut() {
                let s = clamp_char_boundary(&line.text, sel_start);
                let e = clamp_char_boundary(&line.text, sel_end).max(s);
                let mut next = String::with_capacity(line.text.len() + orig.len());
                next.push_str(&line.text[..s]);
                next.push_str(&orig);
                next.push_str(&line.text[e..]);
                line.text = next;
                ctx.subs
                    .commit("insert original", CommitType::DIAG_TEXT, None);
                ctx.sync_subtitles_provider();
            }
            Ok(())
        },
    );

    // 31. edit/clear
    reg_static(
        reg,
        "edit/clear",
        "Clear",
        "Clear",
        "Clear the current line's text",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            if let Some(line) = ctx.active_line_mut() {
                line.text.clear();
                ctx.subs.commit("clear line", CommitType::DIAG_TEXT, None);
                ctx.sync_subtitles_provider();
            }
            Ok(())
        },
    );

    // 32. edit/clear/text
    reg_static(
        reg,
        "edit/clear/text",
        "Clear Text",
        "Clear Text",
        "Clear the current line's text, leaving override tags",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            if let Some(line) = ctx.active_line_mut() {
                let blocks = line.parse_tags();
                let mut kept = String::new();
                for block in blocks {
                    if !matches!(block, AssDialogueBlock::Plain(_)) {
                        kept.push_str(&block.get_text());
                    }
                }
                line.text = kept;
                ctx.subs.commit("clear line", CommitType::DIAG_TEXT, None);
                ctx.sync_subtitles_provider();
            }
            Ok(())
        },
    );
}
