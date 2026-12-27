//! Embedded upstream Aegisub default configurations, menu & toolbar structures,
//! and versioned hotkey migrations.
//!
//! Embeds the exact upstream `assets/config/*.json` files via `include_str!` so
//! the binary is self-contained on Windows, macOS, Linux, and Android.

use aegisub_core::{Combo, HotkeyMap, OptionValue, Options};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{CommandError, Result};

/// Embedded `assets/config/default_config.json`.
pub const DEFAULT_CONFIG_JSON: &str = include_str!("../../../assets/config/default_config.json");
/// Embedded `assets/config/default_hotkey.json`.
pub const DEFAULT_HOTKEY_JSON: &str = include_str!("../../../assets/config/default_hotkey.json");
/// Embedded `assets/config/default_menu.json`.
pub const DEFAULT_MENU_JSON: &str = include_str!("../../../assets/config/default_menu.json");
/// Embedded `assets/config/default_menu_platform.json`.
pub const DEFAULT_MENU_PLATFORM_JSON: &str =
    include_str!("../../../assets/config/default_menu_platform.json");
/// Embedded `assets/config/default_toolbar.json`.
pub const DEFAULT_TOOLBAR_JSON: &str = include_str!("../../../assets/config/default_toolbar.json");
/// Embedded `assets/config/default_mru.json`.
pub const DEFAULT_MRU_JSON: &str = include_str!("../../../assets/config/default_mru.json");

/// A single entry inside a menu definition from `default_menu.json` / `default_menu_platform.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MenuEntry {
    /// Invokes a named command.
    Command {
        command: String,
        text: Option<String>,
        special: Option<String>,
    },
    /// Opens a nested submenu identified by its key in [`MenuConfig::menus`].
    Submenu {
        submenu: String,
        text: String,
        tlcontext: Option<String>,
        special: Option<String>,
    },
    /// Dynamic Most-Recently-Used list (e.g. `"Subtitle"`, `"Video"`, `"Audio"`, `"Keyframes"`, `"Timecodes"`).
    Recent(String),
    /// Dynamic Automation 4 submenu placeholder (`"special": "automation"`).
    Automation {
        text: String,
        tlcontext: Option<String>,
    },
    /// Visual separator (`{}` in JSON).
    Separator,
}

/// Parsed menu bar and context menu hierarchy merged from `default_menu.json` and
/// `default_menu_platform.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MenuConfig {
    /// Ordered map from menu path (e.g. `"main"`, `"main/file"`, `"grid_context"`) to its entries.
    pub menus: IndexMap<String, Vec<MenuEntry>>,
}

impl MenuConfig {
    /// Load and merge the embedded upstream `default_menu.json` and `default_menu_platform.json`.
    pub fn load_default() -> Result<Self> {
        Self::from_json_pair(DEFAULT_MENU_JSON, DEFAULT_MENU_PLATFORM_JSON)
    }

    /// Parse and merge a base menu JSON with a platform override JSON.
    pub fn from_json_pair(base_json: &str, platform_json: &str) -> Result<Self> {
        let mut menus = IndexMap::new();
        Self::merge_json(&mut menus, base_json)?;
        Self::merge_json(&mut menus, platform_json)?;
        Ok(Self { menus })
    }

    fn merge_json(menus: &mut IndexMap<String, Vec<MenuEntry>>, json_str: &str) -> Result<()> {
        let root: Value = serde_json::from_str(json_str)?;
        let obj = root
            .as_object()
            .ok_or_else(|| CommandError::Config("Menu JSON root must be an object".into()))?;

        for (menu_name, value) in obj {
            let Some(arr) = value.as_array() else {
                // Skip string placeholders like `"[Dummy, set in platform configs]"`
                continue;
            };
            let mut entries = Vec::with_capacity(arr.len());
            for item in arr {
                entries.push(parse_menu_entry(item)?);
            }
            menus.insert(menu_name.clone(), entries);
        }
        Ok(())
    }

    /// Look up the entries of a named menu (e.g. `"main"`, `"main/file"`, `"grid_context"`, `"video_context"`).
    pub fn get(&self, name: &str) -> Option<&[MenuEntry]> {
        self.menus.get(name).map(Vec::as_slice)
    }

    /// Collect all command names referenced across all menus.
    pub fn all_command_names(&self) -> Vec<&str> {
        let mut out = Vec::new();
        for entries in self.menus.values() {
            for entry in entries {
                if let MenuEntry::Command { command, .. } = entry {
                    out.push(command.as_str());
                }
            }
        }
        out
    }
}

fn parse_menu_entry(value: &Value) -> Result<MenuEntry> {
    let Some(obj) = value.as_object() else {
        return Err(CommandError::Config("Menu entry must be a JSON object".into()));
    };

    if obj.is_empty() {
        return Ok(MenuEntry::Separator);
    }

    if let Some(cmd) = obj.get("command").and_then(Value::as_str) {
        return Ok(MenuEntry::Command {
            command: cmd.to_string(),
            text: obj.get("text").and_then(Value::as_str).map(String::from),
            special: obj.get("special").and_then(Value::as_str).map(String::from),
        });
    }

    if let Some(sub) = obj.get("submenu").and_then(Value::as_str) {
        let text = obj
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or(sub)
            .to_string();
        return Ok(MenuEntry::Submenu {
            submenu: sub.to_string(),
            text,
            tlcontext: obj
                .get("tlcontext")
                .and_then(Value::as_str)
                .map(String::from),
            special: obj.get("special").and_then(Value::as_str).map(String::from),
        });
    }

    if let Some(recent) = obj.get("recent").and_then(Value::as_str) {
        return Ok(MenuEntry::Recent(recent.to_string()));
    }

    if obj.get("special").and_then(Value::as_str) == Some("automation") {
        let text = obj
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("A&utomation")
            .to_string();
        return Ok(MenuEntry::Automation {
            text,
            tlcontext: obj
                .get("tlcontext")
                .and_then(Value::as_str)
                .map(String::from),
        });
    }

    Err(CommandError::Config(format!(
        "Unrecognized menu entry: {value}"
    )))
}

/// Parsed toolbar definitions from `default_toolbar.json` (`main`, `audio`, `video`, `visual_tools`).
///
/// Empty string `""` elements denote visual separators.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolbarConfig {
    pub toolbars: IndexMap<String, Vec<String>>,
}

impl ToolbarConfig {
    /// Load the embedded upstream `default_toolbar.json`.
    pub fn load_default() -> Result<Self> {
        Self::from_json(DEFAULT_TOOLBAR_JSON)
    }

    /// Parse a toolbar configuration JSON string.
    pub fn from_json(json_str: &str) -> Result<Self> {
        let toolbars: IndexMap<String, Vec<String>> = serde_json::from_str(json_str)?;
        Ok(Self { toolbars })
    }

    /// Get the ordered list of command names (with `""` for separators) for a toolbar.
    pub fn get(&self, name: &str) -> Option<&[String]> {
        self.toolbars.get(name).map(Vec::as_slice)
    }

    /// Collect all non-separator command names across all toolbars.
    pub fn all_command_names(&self) -> Vec<&str> {
        let mut out = Vec::new();
        for items in self.toolbars.values() {
            for item in items {
                if !item.is_empty() {
                    out.push(item.as_str());
                }
            }
        }
        out
    }
}

/// Apply all upstream versioned hotkey migrations from `src/hotkey.cpp`, recording applied
/// migration IDs into `options`'s `"App/Hotkey Migrations"` list.
///
/// Migrations ported 1:1 from upstream:
/// 1. `"7035"`: adds `audio/play/line` -> `Audio` / `R`
/// 2. `"7070"`: adds `edit/color/{primary,secondary,outline,shadow}` -> `Subtitle Edit Box` / `Alt-1..4`
/// 3. `"edit/line/duplicate/shift_back"`: adds `edit/line/duplicate/shift_back` -> `Default` / `Ctrl-Shift-D`
/// 4. `"audio/playback/speed"`: removes `Ctrl-Up`/`Ctrl-Down` and adds `Ctrl-Shift-Up`/`Ctrl-Shift-Down` in `Audio`
/// 5. `"duplicate -> split"`: renames `edit/line/duplicate/shift` -> `edit/line/split/before` and `edit/line/duplicate/shift_back` -> `edit/line/split/after`
/// 6. `"app/minimize"` (on macOS, or when `include_macos` is enabled): adds `app/minimize` -> `Default` / `Ctrl-M`
pub fn apply_hotkey_migrations(hotkeys: &mut HotkeyMap, options: &mut Options) {
    apply_hotkey_migrations_with_platform(hotkeys, options, cfg!(target_os = "macos"));
}

/// Variant of [`apply_hotkey_migrations`] with explicit macOS flag for deterministic cross-platform testing.
pub fn apply_hotkey_migrations_with_platform(
    hotkeys: &mut HotkeyMap,
    options: &mut Options,
    include_macos: bool,
) {
    let mut migrations: Vec<String> = options
        .get("App/Hotkey Migrations")
        .ok()
        .and_then(|v| v.as_list_string().ok())
        .map(|s| s.to_vec())
        .unwrap_or_default();

    let add_if_unbound = |hk: &mut HotkeyMap, entries: &[(&str, &str, &str)]| {
        for &(cmd, context, key) in entries {
            if !hk.has_hotkey(context, key) {
                hk.insert(Combo::new(context, cmd, key));
            }
        }
    };

    // 1. "7035"
    if !migrations.iter().any(|m| m == "7035") {
        add_if_unbound(hotkeys, &[("audio/play/line", "Audio", "R")]);
        migrations.push("7035".to_string());
    }

    // 2. "7070"
    if !migrations.iter().any(|m| m == "7070") {
        add_if_unbound(
            hotkeys,
            &[
                ("edit/color/primary", "Subtitle Edit Box", "Alt-1"),
                ("edit/color/secondary", "Subtitle Edit Box", "Alt-2"),
                ("edit/color/outline", "Subtitle Edit Box", "Alt-3"),
                ("edit/color/shadow", "Subtitle Edit Box", "Alt-4"),
            ],
        );
        migrations.push("7070".to_string());
    }

    // 3. "edit/line/duplicate/shift_back"
    if !migrations.iter().any(|m| m == "edit/line/duplicate/shift_back") {
        add_if_unbound(
            hotkeys,
            &[("edit/line/duplicate/shift_back", "Default", "Ctrl-Shift-D")],
        );
        migrations.push("edit/line/duplicate/shift_back".to_string());
    }

    // 4. "audio/playback/speed"
    if !migrations.iter().any(|m| m == "audio/playback/speed") {
        hotkeys.remove("Audio", "audio/playback/speed/increase", "Ctrl-Up");
        hotkeys.remove("Audio", "audio/playback/speed/decrease", "Ctrl-Down");
        add_if_unbound(
            hotkeys,
            &[
                ("audio/playback/speed/increase", "Audio", "Ctrl-Shift-Up"),
                ("audio/playback/speed/decrease", "Audio", "Ctrl-Shift-Down"),
            ],
        );
        migrations.push("audio/playback/speed".to_string());
    }

    // 5. "duplicate -> split"
    if !migrations.iter().any(|m| m == "duplicate -> split") {
        let mut updated = Vec::with_capacity(hotkeys.combos().len());
        for combo in hotkeys.combos() {
            match combo.cmd_name() {
                "edit/line/duplicate/shift" => {
                    updated.push(Combo::new(
                        combo.context(),
                        "edit/line/split/before",
                        combo.key_str(),
                    ));
                }
                "edit/line/duplicate/shift_back" => {
                    updated.push(Combo::new(
                        combo.context(),
                        "edit/line/split/after",
                        combo.key_str(),
                    ));
                }
                _ => updated.push(combo.clone()),
            }
        }
        hotkeys.set_combos(updated);
        migrations.push("duplicate -> split".to_string());
    }

    // 6. "app/minimize" (macOS)
    if include_macos && !migrations.iter().any(|m| m == "app/minimize") {
        add_if_unbound(hotkeys, &[("app/minimize", "Default", "Ctrl-M")]);
        migrations.push("app/minimize".to_string());
    }

    options.insert(
        "App/Hotkey Migrations",
        OptionValue::ListString(migrations),
    );
}
