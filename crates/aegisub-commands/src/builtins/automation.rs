//! Category `automation` — 4 commands (`am/manager`, `am/meta`, `am/reload`, `am/reload/autoload`).

use crate::builtins::reg_static;
use crate::command::{CommandFlags, CommandRegistry};
use crate::context::DialogRequest;

pub fn register(reg: &mut CommandRegistry) {
    // 1. am/meta
    reg_static(
        reg,
        "am/meta",
        "&Automation...",
        "Automation",
        "Open automation manager. Ctrl: Rescan autoload folder. Ctrl+Shift: Rescan autoload folder and reload all automation scripts",
        Some("automation_toolbutton"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::AutomationManager);
            Ok(())
        },
    );

    // 2. am/manager
    reg_static(
        reg,
        "am/manager",
        "&Automation...",
        "Automation",
        "Open automation manager",
        Some("automation_toolbutton"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::AutomationManager);
            Ok(())
        },
    );

    // 3. am/reload
    reg_static(
        reg,
        "am/reload",
        "&Reload Automation scripts",
        "Reload Automation scripts",
        "Reload all Automation scripts and rescan the autoload folder",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.automation.reload_autoload();
            ctx.automation.local.reload_all();
            ctx.set_status("Reloaded all Automation scripts");
            Ok(())
        },
    );

    // 4. am/reload/autoload
    reg_static(
        reg,
        "am/reload/autoload",
        "R&eload autoload Automation scripts",
        "Reload autoload Automation scripts",
        "Rescan the Automation autoload folder",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.automation.reload_autoload();
            ctx.set_status("Reloaded autoload Automation scripts");
            Ok(())
        },
    );
}
