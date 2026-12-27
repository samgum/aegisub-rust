//! All 339 built-in Aegisub commands (259 static + 80 MRU entries) across all 15 upstream categories.

mod app;
mod audio;
mod automation;
mod collab;
mod edit;
mod grid;
mod help;
mod keyframe_timecode;
mod recent;
mod subtitle;
mod time;
mod tool;
mod video;
mod vis_tool;

use crate::command::{Command, CommandFlags, CommandRegistry};
use crate::context::AppContext;
use crate::Result;

/// Lightweight static-metadata [`Command`] implementation backed by function pointers.
pub(crate) struct StaticCommand {
    pub name: &'static str,
    pub menu: &'static str,
    pub disp: &'static str,
    pub help: &'static str,
    pub icon: Option<&'static str>,
    pub flags: CommandFlags,
    pub validate_fn: Option<fn(&AppContext) -> bool>,
    pub active_fn: Option<fn(&AppContext) -> bool>,
    pub exec_fn: fn(&mut AppContext) -> Result<()>,
}

impl Command for StaticCommand {
    fn name(&self) -> &str {
        self.name
    }

    fn menu_name(&self, _ctx: &AppContext) -> String {
        self.menu.to_string()
    }

    fn display_name(&self, _ctx: &AppContext) -> String {
        self.disp.to_string()
    }

    fn help(&self, _ctx: &AppContext) -> String {
        self.help.to_string()
    }

    fn icon_name(&self) -> Option<&str> {
        self.icon
    }

    fn flags(&self) -> CommandFlags {
        self.flags
    }

    fn validate(&self, ctx: &AppContext) -> bool {
        self.validate_fn.map_or(true, |f| f(ctx))
    }

    fn is_active(&self, ctx: &AppContext) -> bool {
        self.active_fn.map_or(false, |f| f(ctx))
    }

    fn execute(&self, ctx: &mut AppContext) -> Result<()> {
        (self.exec_fn)(ctx)
    }
}

pub(crate) fn reg_static(
    reg: &mut CommandRegistry,
    name: &'static str,
    menu: &'static str,
    disp: &'static str,
    help: &'static str,
    icon: Option<&'static str>,
    flags: CommandFlags,
    validate_fn: Option<fn(&AppContext) -> bool>,
    active_fn: Option<fn(&AppContext) -> bool>,
    exec_fn: fn(&mut AppContext) -> Result<()>,
) {
    reg.register(Box::new(StaticCommand {
        name,
        menu,
        disp,
        help,
        icon,
        flags,
        validate_fn,
        active_fn,
        exec_fn,
    }));
}

/// Register all 339 built-in commands across all 15 upstream categories.
pub fn register_all(reg: &mut CommandRegistry) {
    app::register(reg);
    audio::register(reg);
    automation::register(reg);
    collab::register(reg);
    edit::register(reg);
    grid::register(reg);
    help::register(reg);
    keyframe_timecode::register(reg);
    recent::register(reg);
    subtitle::register(reg);
    time::register(reg);
    tool::register(reg);
    video::register(reg);
    vis_tool::register(reg);
}
