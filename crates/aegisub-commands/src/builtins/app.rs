//! Category `app` — 19 commands (about, display modes, exit, language, log, new window,
//! options, global hotkeys, toolbar toggle, updates, and window operations).

use crate::builtins::reg_static;
use crate::command::{Command, CommandFlags, CommandRegistry};
use crate::context::{AppContext, DialogRequest};
use crate::Result;

struct AppToggleToolbar;

impl Command for AppToggleToolbar {
    fn name(&self) -> &str {
        "app/toggle/toolbar"
    }

    fn menu_name(&self, ctx: &AppContext) -> String {
        if ctx.show_toolbar {
            "Hide Toolbar".to_string()
        } else {
            "Show Toolbar".to_string()
        }
    }

    fn display_name(&self, ctx: &AppContext) -> String {
        self.menu_name(ctx)
    }

    fn help(&self, _ctx: &AppContext) -> String {
        "Toggle the main toolbar".to_string()
    }

    fn flags(&self) -> CommandFlags {
        CommandFlags::DYNAMIC_NAME
    }

    fn execute(&self, ctx: &mut AppContext) -> Result<()> {
        ctx.show_toolbar = !ctx.show_toolbar;
        ctx.set_bool_option("App/Show Toolbar", ctx.show_toolbar);
        Ok(())
    }
}

pub fn register(reg: &mut CommandRegistry) {
    // 1. app/about
    reg_static(
        reg,
        "app/about",
        "&About",
        "About",
        "About Aegisub",
        Some("about_menu"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::About);
            Ok(())
        },
    );

    // 2. app/display/audio_subs
    reg_static(
        reg,
        "app/display/audio_subs",
        "&Audio+Subs View",
        "Audio+Subs View",
        "Display audio and the subtitles grid only",
        None,
        CommandFlags::VALIDATE | CommandFlags::RADIO,
        Some(|ctx| ctx.audio.provider().is_some()),
        Some(|ctx| ctx.display_mode.shows_audio() && !ctx.display_mode.shows_video()),
        |ctx| {
            ctx.set_display_mode(Some(false), Some(true));
            Ok(())
        },
    );

    // 3. app/display/full
    reg_static(
        reg,
        "app/display/full",
        "&Full view",
        "Full view",
        "Display audio, video and then subtitles grid",
        None,
        CommandFlags::VALIDATE | CommandFlags::RADIO,
        Some(|ctx| ctx.audio.provider().is_some() && ctx.video.is_loaded() && !ctx.video_detached),
        Some(|ctx| ctx.display_mode.shows_audio() && ctx.display_mode.shows_video()),
        |ctx| {
            ctx.set_display_mode(Some(true), Some(true));
            Ok(())
        },
    );

    // 4. app/display/subs
    reg_static(
        reg,
        "app/display/subs",
        "S&ubs Only View",
        "Subs Only View",
        "Display the subtitles grid only",
        None,
        CommandFlags::VALIDATE | CommandFlags::RADIO,
        None,
        Some(|ctx| !ctx.display_mode.shows_audio() && !ctx.display_mode.shows_video()),
        |ctx| {
            ctx.set_display_mode(Some(false), Some(false));
            Ok(())
        },
    );

    // 5. app/display/video_subs
    reg_static(
        reg,
        "app/display/video_subs",
        "&Video+Subs View",
        "Video+Subs View",
        "Display video and the subtitles grid only",
        None,
        CommandFlags::VALIDATE | CommandFlags::RADIO,
        Some(|ctx| ctx.video.is_loaded() && !ctx.video_detached),
        Some(|ctx| !ctx.display_mode.shows_audio() && ctx.display_mode.shows_video()),
        |ctx| {
            ctx.set_display_mode(Some(true), Some(false));
            Ok(())
        },
    );

    // 6. app/exit
    reg_static(
        reg,
        "app/exit",
        "E&xit",
        "Exit",
        "Exit the application",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::Exit);
            Ok(())
        },
    );

    // 7. app/language
    reg_static(
        reg,
        "app/language",
        "&Language...",
        "Language",
        "Select Aegisub interface language",
        Some("languages_menu"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::Language);
            Ok(())
        },
    );

    // 8. app/log
    reg_static(
        reg,
        "app/log",
        "&Log window",
        "Log window",
        "View the event log",
        Some("about_menu"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::Log);
            Ok(())
        },
    );

    // 9. app/new_window
    reg_static(
        reg,
        "app/new_window",
        "New &Window",
        "New Window",
        "Open a new application window",
        Some("new_window_menu"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::NewWindow);
            Ok(())
        },
    );

    // 10. app/options
    reg_static(
        reg,
        "app/options",
        "&Options...",
        "Options",
        "Configure Aegisub",
        Some("options_button"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::Preferences);
            Ok(())
        },
    );

    // 11. app/toggle/global_hotkeys
    reg_static(
        reg,
        "app/toggle/global_hotkeys",
        "Toggle global hotkey overrides",
        "Toggle global hotkey overrides",
        "Toggle global hotkey overrides (Medusa Mode)",
        Some("toggle_audio_medusa"),
        CommandFlags::TOGGLE,
        None,
        Some(|ctx| ctx.global_hotkeys),
        |ctx| {
            ctx.global_hotkeys = !ctx.global_hotkeys;
            ctx.set_bool_option("Audio/Medusa Timing Hotkeys", ctx.global_hotkeys);
            Ok(())
        },
    );

    // 12. app/toggle/toolbar
    reg.register(Box::new(AppToggleToolbar));

    // 13. app/updates
    reg_static(
        reg,
        "app/updates",
        "&Check for Updates...",
        "Check for Updates",
        "Check to see if there is a new version of Aegisub available",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::Updates);
            Ok(())
        },
    );

    // 14. app/minimize
    reg_static(
        reg,
        "app/minimize",
        "Minimize",
        "Minimize",
        "Minimize the active window",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.window_minimized = true;
            ctx.push_dialog(DialogRequest::MinimizeWindow);
            Ok(())
        },
    );

    // 15. app/maximize
    reg_static(
        reg,
        "app/maximize",
        "Zoom",
        "Zoom",
        "Maximize the active window",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.window_maximized = !ctx.window_maximized;
            ctx.push_dialog(DialogRequest::MaximizeWindow);
            Ok(())
        },
    );

    // 16. app/bring_to_front
    reg_static(
        reg,
        "app/bring_to_front",
        "Bring All to Front",
        "Bring All to Front",
        "Bring forward all open documents to the front",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::BringAllToFront);
            Ok(())
        },
    );

    // 17. app/hide
    reg_static(
        reg,
        "app/hide",
        "Hide",
        "Hide",
        "Hide the application",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::HideApp);
            Ok(())
        },
    );

    // 18. app/hide_others
    reg_static(
        reg,
        "app/hide_others",
        "Hide others",
        "Hide others",
        "Hide all other applications",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::HideOthers);
            Ok(())
        },
    );

    // 19. app/show_all
    reg_static(
        reg,
        "app/show_all",
        "Show all",
        "Show all",
        "Show all applications",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::ShowAllApps);
            Ok(())
        },
    );
}
