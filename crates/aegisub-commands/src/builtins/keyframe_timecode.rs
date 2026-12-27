//! Categories `keyframe` (3 commands) and `timecode` (3 commands).

use crate::builtins::reg_static;
use crate::command::{CommandFlags, CommandRegistry};
use crate::context::DialogRequest;

pub fn register(reg: &mut CommandRegistry) {
    // --- keyframe (3) ---

    // 1. keyframe/close
    reg_static(
        reg,
        "keyframe/close",
        "Close Keyframes",
        "Close Keyframes",
        "Discard the currently loaded keyframes and use those from the video, if any",
        Some("close_keyframes_menu"),
        CommandFlags::VALIDATE,
        Some(|ctx| ctx.keyframes_from_file),
        None,
        |ctx| {
            ctx.close_keyframes();
            Ok(())
        },
    );

    // 2. keyframe/open
    reg_static(
        reg,
        "keyframe/open",
        "Open Keyframes...",
        "Open Keyframes",
        "Open a keyframe list file",
        Some("open_keyframes_menu"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::OpenKeyframes);
            Ok(())
        },
    );

    // 3. keyframe/save
    reg_static(
        reg,
        "keyframe/save",
        "Save Keyframes...",
        "Save Keyframes",
        "Save the current list of keyframes to a file",
        Some("save_keyframes_menu"),
        CommandFlags::VALIDATE,
        Some(|ctx| !ctx.keyframes.is_empty()),
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::SaveKeyframes);
            Ok(())
        },
    );

    // --- timecode (3) ---

    // 1. timecode/close
    reg_static(
        reg,
        "timecode/close",
        "Close Timecodes File",
        "Close Timecodes File",
        "Close the currently open timecodes file",
        Some("close_timecodes_menu"),
        CommandFlags::VALIDATE,
        Some(|ctx| ctx.timecodes_from_file),
        None,
        |ctx| {
            ctx.close_timecodes();
            Ok(())
        },
    );

    // 2. timecode/open
    reg_static(
        reg,
        "timecode/open",
        "Open Timecodes File...",
        "Open Timecodes File",
        "Open a VFR timecodes v1 or v2 file",
        Some("open_timecodes_menu"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::OpenTimecodes);
            Ok(())
        },
    );

    // 3. timecode/save
    reg_static(
        reg,
        "timecode/save",
        "Save Timecodes File...",
        "Save Timecodes File",
        "Save a VFR timecodes v2 file",
        Some("save_timecodes_menu"),
        CommandFlags::VALIDATE,
        Some(|ctx| ctx.timecodes.as_ref().is_some_and(|t| t.is_loaded())),
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::SaveTimecodes);
            Ok(())
        },
    );
}
