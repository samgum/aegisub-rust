//! Core command trait (`Command`), capability bitflags (`CommandFlags`),
//! registry (`CommandRegistry`), and dynamic Automation 4 Lua macro command wrapper.

use std::collections::BTreeSet;
use std::sync::Arc;

use aegisub_ass::CommitType;
use aegisub_automation::{ManagedMacroRef, ScriptManager};
use bitflags::bitflags;
use indexmap::IndexMap;

use crate::builtins;
use crate::context::AppContext;
use crate::{CommandError, Result};

bitflags! {
    /// Capability & UI hint flags matching upstream `cmd::CommandType`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
    pub struct CommandFlags: u32 {
        /// Standard stateless action command.
        const NORMAL       = 0;
        /// Checkable toggle button / menu item (`is_active` reflects boolean state).
        const TOGGLE       = 1;
        /// Mutually exclusive radio button / menu item (`is_active` reflects selected option).
        const RADIO        = 2;
        /// Command availability depends on live context (`validate` is consulted).
        const VALIDATE     = 4;
        /// `menu_name` / `display_name` vary dynamically with context (e.g. Undo/Redo, Toggle Toolbar).
        const DYNAMIC_NAME = 8;
        /// `help` varies dynamically with context.
        const DYNAMIC_HELP = 16;
        /// Icon varies dynamically with context.
        const DYNAMIC_ICON = 32;
    }
}

/// Unified command interface matching upstream `cmd::Command`.
pub trait Command: Send + Sync {
    /// Canonical slash-separated command identifier (e.g. `"edit/undo"`, `"video/zoom/100"`).
    fn name(&self) -> &str;

    /// Menu label (may include `&` mnemonic markers, e.g. `"&Open Subtitles..."`).
    fn menu_name(&self, ctx: &AppContext) -> String;

    /// Plain display name for toolbars, command palettes, and hotkey editors (no `&` mnemonics).
    fn display_name(&self, ctx: &AppContext) -> String;

    /// Status-bar / tooltip help text describing what the command does.
    fn help(&self, ctx: &AppContext) -> String;

    /// Optional icon identifier matching upstream `CMD_ICON(...)`.
    fn icon_name(&self) -> Option<&str> {
        None
    }

    /// Capability flags ([`CommandFlags`]).
    fn flags(&self) -> CommandFlags {
        CommandFlags::NORMAL
    }

    /// Whether this command can currently be executed against `ctx`.
    fn validate(&self, _ctx: &AppContext) -> bool {
        true
    }

    /// Whether this toggle/radio command is currently active/checked.
    fn is_active(&self, _ctx: &AppContext) -> bool {
        false
    }

    /// Execute the command against `ctx`.
    fn execute(&self, ctx: &mut AppContext) -> Result<()>;
}

/// Dynamic [`Command`] implementation wrapping an Automation 4 Lua macro registered in
/// [`ScriptManager`].
pub struct LuaMacroCommand {
    command_name: String,
    menu_name: String,
    display_name: String,
    help: String,
    has_validate: bool,
    has_is_active: bool,
}

impl LuaMacroCommand {
    /// Construct a `LuaMacroCommand` from a [`ManagedMacroRef`].
    pub fn from_macro_ref(m: &ManagedMacroRef) -> Self {
        let name = m.feature.name.clone();
        let display = name.replace('&', "");
        Self {
            command_name: m.feature.command_name.clone(),
            menu_name: name,
            display_name: display,
            help: m.feature.description.clone(),
            has_validate: m.feature.has_validation,
            has_is_active: m.feature.has_is_active,
        }
    }
}

impl Command for LuaMacroCommand {
    fn name(&self) -> &str {
        &self.command_name
    }

    fn menu_name(&self, _ctx: &AppContext) -> String {
        self.menu_name.clone()
    }

    fn display_name(&self, _ctx: &AppContext) -> String {
        self.display_name.clone()
    }

    fn help(&self, _ctx: &AppContext) -> String {
        self.help.clone()
    }

    fn flags(&self) -> CommandFlags {
        let mut flags = CommandFlags::NORMAL;
        if self.has_validate {
            flags |= CommandFlags::VALIDATE;
        }
        if self.has_is_active {
            flags |= CommandFlags::TOGGLE;
        }
        flags
    }

    fn validate(&self, ctx: &AppContext) -> bool {
        if !self.has_validate {
            return true;
        }
        let Some(macro_ref) = ctx.automation.find_macro_by_command(&self.command_name) else {
            return false;
        };
        let sel = ctx.selection.sorted_selection();
        let host = ctx.make_automation_host();
        ctx.automation
            .validate_macro(
                &macro_ref,
                ctx.subs.file(),
                &sel,
                ctx.selection.active_line_idx,
                host,
            )
            .map(|(valid, _)| valid)
            .unwrap_or(false)
    }

    fn is_active(&self, ctx: &AppContext) -> bool {
        if !self.has_is_active {
            return false;
        }
        let Some(macro_ref) = ctx.automation.find_macro_by_command(&self.command_name) else {
            return false;
        };
        let sel = ctx.selection.sorted_selection();
        let host = ctx.make_automation_host();
        ctx.automation
            .is_active_macro(
                &macro_ref,
                ctx.subs.file(),
                &sel,
                ctx.selection.active_line_idx,
                host,
            )
            .unwrap_or(false)
    }

    fn execute(&self, ctx: &mut AppContext) -> Result<()> {
        let sel = ctx.selection.sorted_selection();
        let active = ctx.selection.active_line_idx;
        let host = ctx.make_automation_host();

        let res = ctx
            .automation
            .run_macro_by_command(
                &self.command_name,
                ctx.subs.file_mut(),
                &sel,
                active,
                host,
            )
            .map_err(|e| CommandError::Automation(e.to_string()))?;

        Self::apply_result(ctx, &self.display_name, res);
        Ok(())
    }
}

impl LuaMacroCommand {
    /// Share commit and selection handling between command execution and the GUI worker.
    /// A read-only macro such as Select overlaps must not add an empty undo step.
    pub fn apply_result(
        ctx: &mut AppContext,
        display_name: &str,
        res: aegisub_automation::MacroRunResult,
    ) {
        if res.cancelled {
            ctx.set_status(format!("Cancelled macro: {display_name}"));
            return;
        }
        if res.commit_bits != 0 {
            let undo_label = res
                .undo_points
                .last()
                .cloned()
                .unwrap_or_else(|| display_name.to_owned());
            ctx.subs.commit(
                undo_label,
                CommitType::from_bits_retain(res.commit_bits),
                None,
            );
        }

        if let Some(new_rows) = res.selected_rows {
            let new_set: BTreeSet<usize> = new_rows.into_iter().collect();
            let new_active = res
                .active_row
                .or_else(|| new_set.iter().next().copied());
            ctx.selection.set_selection(new_set, new_active);
        } else if let Some(new_active) = res.active_row {
            ctx.selection.set_active_line(Some(new_active));
        }

        ctx.clamp_selection();
        ctx.sync_subtitles_provider();
        ctx.sync_audio_timing_from_selection();
        ctx.refresh_original_text();
        ctx.set_status(format!("Executed macro: {display_name}"));
    }
}

/// Central registry storing all builtin and dynamic commands keyed by canonical name.
pub struct CommandRegistry {
    commands: IndexMap<String, Arc<dyn Command>>,
    lua_macro_names: Vec<String>,
}

impl Default for CommandRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl CommandRegistry {
    /// Create an empty `CommandRegistry`.
    pub fn new() -> Self {
        Self {
            commands: IndexMap::new(),
            lua_macro_names: Vec::new(),
        }
    }

    /// Create a `CommandRegistry` pre-populated with all 339 built-in Aegisub commands
    /// (259 static commands + 80 MRU entry commands).
    pub fn with_builtins() -> Self {
        let mut reg = Self::new();
        builtins::register_all(&mut reg);
        reg
    }

    /// Register a command (replacing any previous command with the same name).
    pub fn register(&mut self, cmd: Box<dyn Command>) {
        let name = cmd.name().to_string();
        self.commands.insert(name, Arc::from(cmd));
    }

    /// Unregister a command by name, returning `true` if it existed.
    pub fn unregister(&mut self, name: &str) -> bool {
        self.commands.shift_remove(name).is_some()
    }

    /// Look up a registered command by canonical name.
    pub fn get(&self, name: &str) -> Option<&dyn Command> {
        self.commands.get(name).map(|c| c.as_ref())
    }

    /// Number of currently registered commands.
    #[inline]
    pub fn len(&self) -> usize {
        self.commands.len()
    }

    /// Whether the registry is empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// Return all registered command names in registration order.
    pub fn all_names(&self) -> Vec<&str> {
        self.commands.keys().map(String::as_str).collect()
    }

    /// Validate whether `name` is currently executable against `ctx`.
    ///
    /// Returns `false` if the command does not exist or its validator rejects.
    pub fn validate(&self, name: &str, ctx: &AppContext) -> bool {
        let Some(cmd) = self.commands.get(name) else {
            return false;
        };
        if cmd.flags().contains(CommandFlags::VALIDATE) {
            cmd.validate(ctx)
        } else {
            true
        }
    }

    /// Query whether a toggle/radio command is currently active/checked.
    pub fn is_active(&self, name: &str, ctx: &AppContext) -> bool {
        self.commands
            .get(name)
            .map(|cmd| cmd.is_active(ctx))
            .unwrap_or(false)
    }

    /// Execute the command named `name` against `ctx`.
    ///
    /// Respects `CommandFlags::VALIDATE`: if a command requires validation and `validate(ctx)`
    /// returns `false`, execution is skipped cleanly (matching upstream `cmd::call`).
    pub fn execute(&self, name: &str, ctx: &mut AppContext) -> Result<()> {
        let cmd = self
            .commands
            .get(name)
            .cloned()
            .ok_or_else(|| CommandError::NotFound(name.to_string()))?;

        if cmd.flags().contains(CommandFlags::VALIDATE) && !cmd.validate(ctx) {
            return Ok(());
        }

        cmd.execute(ctx)
    }

    /// Synchronize all Automation 4 Lua macros from `manager` into this registry,
    /// unregistering any previously registered Lua macros first.
    ///
    /// Returns the number of Lua macro commands registered.
    pub fn register_lua_macros(&mut self, manager: &ScriptManager) -> usize {
        for old_name in self.lua_macro_names.drain(..) {
            self.commands.shift_remove(&old_name);
        }

        let macros = manager.all_macros();
        let count = macros.len();
        for m in &macros {
            let cmd = LuaMacroCommand::from_macro_ref(m);
            let name = cmd.name().to_string();
            self.lua_macro_names.push(name.clone());
            self.commands.insert(name, Arc::new(cmd));
        }
        count
    }

    /// Return the canonical names of all currently registered Lua macro commands.
    pub fn lua_macro_names(&self) -> &[String] {
        &self.lua_macro_names
    }
}
