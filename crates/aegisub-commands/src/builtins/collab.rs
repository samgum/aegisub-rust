//! Category `collab` — 8 commands (host, join, panel, voice, leave, lock/unlock selected, save copy).

use crate::builtins::reg_static;
use crate::command::{CommandFlags, CommandRegistry};
use crate::context::DialogRequest;

pub fn register(reg: &mut CommandRegistry) {
    // 1. collab/host
    reg_static(
        reg,
        "collab/host",
        "&Start Real-time Collaboration...",
        "Start Real-time Collaboration",
        "Host a real-time collaborative editing session (Public Relay or Direct/LAN)",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::CollabHost);
            Ok(())
        },
    );

    // 2. collab/join
    reg_static(
        reg,
        "collab/join",
        "&Join Real-time Collaboration...",
        "Join Real-time Collaboration",
        "Join a collaboration room via Share Link, Single-Use Invite Code, or LAN",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::CollabJoin);
            Ok(())
        },
    );

    // 3. collab/panel
    reg_static(
        reg,
        "collab/panel",
        "Collaboration &Panel...",
        "Collaboration Panel",
        "Open the live collaborators, permissions, invites, and chat panel",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::CollabPanel);
            Ok(())
        },
    );

    // 4. collab/voice
    reg_static(
        reg,
        "collab/voice",
        "P2P &Voice Channel...",
        "P2P Voice Channel",
        "Open the browser WebRTC P2P voice channel (Push-to-Talk, mute, volume & device controls; zero server audio)",
        None,
        CommandFlags::VALIDATE,
        Some(|ctx| {
            ctx.collab_voice_url
                .as_deref()
                .is_some_and(|u| !u.is_empty())
        }),
        None,
        |ctx| {
            if let Some(url) = ctx.collab_voice_url.clone() {
                if !url.is_empty() {
                    ctx.push_dialog(DialogRequest::OpenUrl(url));
                }
            }
            Ok(())
        },
    );

    // 5. collab/leave
    reg_static(
        reg,
        "collab/leave",
        "&Disconnect Collaboration",
        "Disconnect Collaboration",
        "Leave or stop the current real-time collaboration session",
        None,
        CommandFlags::VALIDATE,
        Some(|ctx| ctx.collab_active),
        None,
        |ctx| {
            ctx.collab_active = false;
            ctx.collab_voice_url = None;
            ctx.collab_locked_lines.clear();
            ctx.set_status("Disconnected from collaboration session");
            Ok(())
        },
    );

    // 6. collab/lock_selected
    reg_static(
        reg,
        "collab/lock_selected",
        "&Lock Selected Lines (Collab)",
        "Lock Selected Lines (Collab)",
        "Claim and lock the selected subtitle lines so other collaborators cannot overwrite them",
        None,
        CommandFlags::VALIDATE,
        Some(|ctx| ctx.collab_active),
        None,
        |ctx| {
            let sel = ctx.selection.sorted_selection();
            let count = sel.len();
            for idx in sel {
                ctx.collab_locked_lines.insert(idx);
            }
            ctx.set_status(format!("Locked {count} line(s) for collaboration"));
            Ok(())
        },
    );

    // 7. collab/unlock_selected
    reg_static(
        reg,
        "collab/unlock_selected",
        "&Unlock Selected Lines (Collab)",
        "Unlock Selected Lines (Collab)",
        "Release collaboration locks on the selected subtitle lines",
        None,
        CommandFlags::VALIDATE,
        Some(|ctx| ctx.collab_active),
        None,
        |ctx| {
            let sel = ctx.selection.sorted_selection();
            let count = sel.len();
            for idx in sel {
                ctx.collab_locked_lines.remove(&idx);
            }
            ctx.set_status(format!("Unlocked {count} line(s)"));
            Ok(())
        },
    );

    // 8. collab/save_copy
    reg_static(
        reg,
        "collab/save_copy",
        "Save &Local Copy...",
        "Save Local Copy",
        "Save a local .ass backup copy of the current collaborative subtitles",
        None,
        CommandFlags::VALIDATE,
        Some(|ctx| ctx.collab_active),
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::CollabSaveCopy);
            Ok(())
        },
    );
}
