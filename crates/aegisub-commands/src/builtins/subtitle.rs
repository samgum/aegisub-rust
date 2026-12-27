//! Category `subtitle` — 19 commands (new/close/open/save, properties, attachment,
//! spellcheck, find/find_next, insert before/after x normal/videotime, select all/visible).

use std::collections::BTreeSet;

use aegisub_ass::{AssDialogue, CommitType};
use aegisub_core::{Time, TimeMode};
use aegisub_formats::has_extension;

use crate::builtins::reg_static;
use crate::command::{CommandFlags, CommandRegistry};
use crate::context::{AppContext, DialogRequest};

fn sel_nonempty(ctx: &AppContext) -> bool {
    !ctx.selection.selected_indices.is_empty()
}

fn sel_and_video(ctx: &AppContext) -> bool {
    ctx.video.is_loaded() && !ctx.selection.selected_indices.is_empty()
}

fn insert_at_video(ctx: &mut AppContext, after: bool) {
    let Some(active_idx) = ctx.selection.active_line_idx else {
        return;
    };
    let Some(active_style) = ctx
        .subs
        .file()
        .events
        .get(active_idx)
        .map(|e| e.style.clone())
    else {
        return;
    };

    let video_ms = ctx
        .video
        .time_at_frame(ctx.video.frame_n(), TimeMode::Start);
    let dur = ctx.default_duration_ms();
    let mut def = AssDialogue::new();
    def.start = Time::new(video_ms);
    def.end = Time::new(video_ms + dur);
    def.style = active_style;

    let insert_pos = if after { active_idx + 1 } else { active_idx };
    ctx.subs.file_mut().events.insert(insert_pos, def);
    ctx.subs
        .commit("line insertion", CommitType::DIAG_ADDREM, None);

    let mut new_sel = BTreeSet::new();
    new_sel.insert(insert_pos);
    ctx.selection.set_selection(new_sel, Some(insert_pos));
    ctx.refresh_original_text();
    ctx.sync_subtitles_provider();
    ctx.sync_audio_timing_from_selection();
}

pub fn register(reg: &mut CommandRegistry) {
    // 1. subtitle/attachment
    reg_static(
        reg,
        "subtitle/attachment",
        "A&ttachments...",
        "Attachments",
        "Open the attachment manager dialog",
        Some("attach_button"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.video.stop();
            ctx.push_dialog(DialogRequest::Attachments);
            Ok(())
        },
    );

    // 2. subtitle/find
    reg_static(
        reg,
        "subtitle/find",
        "&Find...",
        "Find",
        "Search for text in the subtitles",
        Some("find_button"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.video.stop();
            ctx.push_dialog(DialogRequest::FindReplace { replace: false });
            Ok(())
        },
    );

    // 3. subtitle/find/next
    reg_static(
        reg,
        "subtitle/find/next",
        "Find &Next",
        "Find Next",
        "Find next match of last search",
        Some("find_next_menu"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.video.stop();
            if ctx.search_engine.settings.find.is_empty() {
                ctx.push_dialog(DialogRequest::FindReplace { replace: false });
                return Ok(());
            }
            let start_line = ctx.selection.active_line_idx.unwrap_or(0);
            let start_byte = ctx.edit_sel_end;
            let sel = ctx.selection.selected_indices.clone();
            match ctx
                .search_engine
                .find_next(ctx.subs.file(), Some(&sel), start_line, start_byte)
            {
                Ok(Some(m)) => {
                    let mut new_sel = BTreeSet::new();
                    new_sel.insert(m.line_idx);
                    ctx.selection.set_selection(new_sel, Some(m.line_idx));
                    ctx.edit_sel_start = m.start;
                    ctx.edit_sel_end = m.end;
                    ctx.edit_cursor_pos = m.end;
                    ctx.refresh_original_text();
                    ctx.sync_audio_timing_from_selection();
                }
                _ => {
                    ctx.push_dialog(DialogRequest::FindReplace { replace: false });
                }
            }
            Ok(())
        },
    );

    // 4. subtitle/insert/after
    reg_static(
        reg,
        "subtitle/insert/after",
        "&After Current",
        "After Current",
        "Insert a new line after the current one",
        None,
        CommandFlags::VALIDATE,
        Some(sel_nonempty),
        None,
        |ctx| {
            let Some(active_idx) = ctx.selection.active_line_idx else {
                return Ok(());
            };
            let Some(active) = ctx.subs.file().events.get(active_idx).cloned() else {
                return Ok(());
            };
            let dur = ctx.default_duration_ms();
            let mut nl = AssDialogue::new();
            nl.style = active.style;
            nl.start = active.end;
            nl.end = Time::new(nl.start.ms() + dur);

            for diag in &ctx.subs.file().events {
                if diag.start >= nl.start && diag.start < nl.end {
                    nl.end = diag.start;
                }
            }

            let insert_pos = active_idx + 1;
            ctx.subs.file_mut().events.insert(insert_pos, nl);
            ctx.subs
                .commit("line insertion", CommitType::DIAG_ADDREM, None);

            let mut new_sel = BTreeSet::new();
            new_sel.insert(insert_pos);
            ctx.selection.set_selection(new_sel, Some(insert_pos));
            ctx.refresh_original_text();
            ctx.sync_subtitles_provider();
            ctx.sync_audio_timing_from_selection();
            Ok(())
        },
    );

    // 5. subtitle/insert/after/videotime
    reg_static(
        reg,
        "subtitle/insert/after/videotime",
        "After Current, at Video Time",
        "After Current, at Video Time",
        "Insert a new line after the current one, starting at video time",
        None,
        CommandFlags::VALIDATE,
        Some(sel_and_video),
        None,
        |ctx| {
            insert_at_video(ctx, true);
            Ok(())
        },
    );

    // 6. subtitle/insert/before
    reg_static(
        reg,
        "subtitle/insert/before",
        "&Before Current",
        "Before Current",
        "Insert a new line before the current one",
        None,
        CommandFlags::VALIDATE,
        Some(sel_nonempty),
        None,
        |ctx| {
            let Some(active_idx) = ctx.selection.active_line_idx else {
                return Ok(());
            };
            let Some(active) = ctx.subs.file().events.get(active_idx).cloned() else {
                return Ok(());
            };
            let dur = ctx.default_duration_ms();
            let mut nl = AssDialogue::new();
            nl.style = active.style;
            nl.end = active.start;
            nl.start = Time::new(nl.end.ms().saturating_sub(dur));

            for diag in &ctx.subs.file().events {
                if diag.end <= nl.end && diag.end > nl.start {
                    nl.start = diag.end;
                }
            }

            ctx.subs.file_mut().events.insert(active_idx, nl);
            ctx.subs
                .commit("line insertion", CommitType::DIAG_ADDREM, None);

            let mut new_sel = BTreeSet::new();
            new_sel.insert(active_idx);
            ctx.selection.set_selection(new_sel, Some(active_idx));
            ctx.refresh_original_text();
            ctx.sync_subtitles_provider();
            ctx.sync_audio_timing_from_selection();
            Ok(())
        },
    );

    // 7. subtitle/insert/before/videotime
    reg_static(
        reg,
        "subtitle/insert/before/videotime",
        "Before Current, at Video Time",
        "Before Current, at Video Time",
        "Insert a new line before the current one, starting at video time",
        None,
        CommandFlags::VALIDATE,
        Some(sel_and_video),
        None,
        |ctx| {
            insert_at_video(ctx, false);
            Ok(())
        },
    );

    // 8. subtitle/new
    reg_static(
        reg,
        "subtitle/new",
        "&New Subtitles",
        "New Subtitles",
        "New subtitles",
        Some("new_toolbutton"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.new_subtitles();
            Ok(())
        },
    );

    // 9. subtitle/close
    reg_static(
        reg,
        "subtitle/close",
        "Close",
        "Close",
        "Close",
        Some("new_toolbutton"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::CloseWindow);
            Ok(())
        },
    );

    // 10. subtitle/open
    reg_static(
        reg,
        "subtitle/open",
        "&Open Subtitles...",
        "Open Subtitles",
        "Open a subtitles file",
        Some("open_toolbutton"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::OpenSubtitles);
            Ok(())
        },
    );

    // 11. subtitle/open/autosave
    reg_static(
        reg,
        "subtitle/open/autosave",
        "Open A&utosaved Subtitles...",
        "Open Autosaved Subtitles",
        "Open a previous version of a file which was autosaved by Aegisub",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::OpenAutosave);
            Ok(())
        },
    );

    // 12. subtitle/open/charset
    reg_static(
        reg,
        "subtitle/open/charset",
        "Open Subtitles with &Charset...",
        "Open Subtitles with Charset",
        "Open a subtitles file with a specific file encoding",
        Some("open_with_toolbutton"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::OpenSubtitlesCharset);
            Ok(())
        },
    );

    // 13. subtitle/open/video
    reg_static(
        reg,
        "subtitle/open/video",
        "Open Subtitles from &Video",
        "Open Subtitles from Video",
        "Open the subtitles from the current video file",
        None,
        CommandFlags::VALIDATE,
        Some(|ctx| {
            ctx.video_path
                .as_deref()
                .is_some_and(|p| has_extension(p, "mkv") || has_extension(p, "mks"))
        }),
        None,
        |ctx| {
            if let Some(vpath) = ctx.video_path.clone() {
                ctx.load_subtitles(&vpath, Some("binary"))?;
            }
            Ok(())
        },
    );

    // 14. subtitle/properties
    reg_static(
        reg,
        "subtitle/properties",
        "&Properties...",
        "Properties",
        "Open script properties window",
        Some("properties_toolbutton"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.video.stop();
            ctx.push_dialog(DialogRequest::Properties);
            Ok(())
        },
    );

    // 15. subtitle/save
    reg_static(
        reg,
        "subtitle/save",
        "&Save Subtitles",
        "Save Subtitles",
        "Save the current subtitles",
        Some("save_toolbutton"),
        CommandFlags::VALIDATE,
        Some(|ctx| ctx.subs.is_modified()),
        None,
        |ctx| {
            if let Some(path) = ctx.subs.filename().map(|p| p.to_path_buf()) {
                let can_save_lossless = ctx
                    .format_registry
                    .get_writer(&path)
                    .map(|w| w.can_save(ctx.subs.file()))
                    .unwrap_or(false);
                if can_save_lossless {
                    ctx.save_subtitles(Some(&path))?;
                    return Ok(());
                }
            }
            ctx.video.stop();
            ctx.push_dialog(DialogRequest::SaveSubtitlesAs);
            Ok(())
        },
    );

    // 16. subtitle/save/as
    reg_static(
        reg,
        "subtitle/save/as",
        "Save Subtitles &as...",
        "Save Subtitles as",
        "Save subtitles with another name",
        Some("save_as_toolbutton"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.video.stop();
            ctx.push_dialog(DialogRequest::SaveSubtitlesAs);
            Ok(())
        },
    );

    // 17. subtitle/select/all
    reg_static(
        reg,
        "subtitle/select/all",
        "Select &All",
        "Select All",
        "Select all dialogue lines",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            let total = ctx.subs.file().events.len();
            ctx.selection.select_all(total);
            ctx.sync_audio_timing_from_selection();
            Ok(())
        },
    );

    // 18. subtitle/select/visible
    reg_static(
        reg,
        "subtitle/select/visible",
        "Select Visible",
        "Select Visible",
        "Select all dialogue lines that are visible on the current video frame",
        Some("select_visible_button"),
        CommandFlags::VALIDATE,
        Some(|ctx| ctx.video.is_loaded()),
        None,
        |ctx| {
            ctx.video.stop();
            let frame = ctx.video.frame_n();
            let mut new_sel = BTreeSet::new();
            let mut first = None;
            for (idx, diag) in ctx.subs.file().events.iter().enumerate() {
                let sf = ctx.video.frame_at_time(diag.start.ms(), TimeMode::Start);
                let ef = ctx.video.frame_at_time(diag.end.ms(), TimeMode::End);
                if sf <= frame && ef >= frame {
                    if first.is_none() {
                        first = Some(idx);
                    }
                    new_sel.insert(idx);
                }
            }
            if !new_sel.is_empty() {
                ctx.selection.set_selection(new_sel, first);
                ctx.refresh_original_text();
                ctx.sync_audio_timing_from_selection();
            } else {
                ctx.selection.selected_indices.clear();
            }
            Ok(())
        },
    );

    // 19. subtitle/spellcheck
    reg_static(
        reg,
        "subtitle/spellcheck",
        "Spell &Checker...",
        "Spell Checker",
        "Open spell checker",
        Some("spellcheck_toolbutton"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.video.stop();
            ctx.push_dialog(DialogRequest::Spellchecker);
            Ok(())
        },
    );
}
