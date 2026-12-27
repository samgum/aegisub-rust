//! Category `help` — 5 commands (`help/bugs`, `help/contents`, `help/irc`, `help/video`, `help/website`).

use crate::builtins::reg_static;
use crate::command::{CommandFlags, CommandRegistry};
use crate::context::DialogRequest;

pub fn register(reg: &mut CommandRegistry) {
    // 1. help/bugs
    reg_static(
        reg,
        "help/bugs",
        "&Bug Tracker...",
        "Bug Tracker",
        "Visit Aegisub's bug tracker to report bugs and request new features",
        Some("bugtracker_button"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::OpenUrl(
                "https://github.com/TypesettingTools/Aegisub/issues".to_string(),
            ));
            Ok(())
        },
    );

    // 2. help/contents
    reg_static(
        reg,
        "help/contents",
        "&Contents",
        "Contents",
        "Help topics",
        Some("contents_button"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::OpenUrl(
                "https://aegisub.org/docs/latest/main_page/".to_string(),
            ));
            Ok(())
        },
    );

    // 3. help/irc
    reg_static(
        reg,
        "help/irc",
        "&IRC Channel",
        "IRC Channel",
        "Visit Aegisub's official IRC channel",
        Some("irc_button"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::OpenUrl(
                "irc://irc.rizon.net/aegisub".to_string(),
            ));
            Ok(())
        },
    );

    // 4. help/video
    reg_static(
        reg,
        "help/video",
        "&Visual Typesetting",
        "Visual Typesetting",
        "Open the manual page for Visual Typesetting",
        Some("visual_help"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::OpenUrl(
                "https://aegisub.org/docs/latest/visual_typesetting/".to_string(),
            ));
            Ok(())
        },
    );

    // 5. help/website
    reg_static(
        reg,
        "help/website",
        "&Website",
        "Website",
        "Visit Aegisub's official website",
        Some("website_button"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::OpenUrl("https://aegisub.org/".to_string()));
            Ok(())
        },
    );
}
