//! Keyboard shortcut (`Combo` / `HotkeyMap`) management, context resolution, and JSON persistence.
//!
//! Faithful port of `libaegisub/common/hotkey.cpp`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{Error, Result};

/// A single hotkey binding associating a key combination with a command in a context.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Combo {
    context: String,
    cmd_name: String,
    key_str: String,
}

impl Combo {
    /// Create a new hotkey combo.
    pub fn new(
        context: impl Into<String>,
        cmd_name: impl Into<String>,
        key_str: impl Into<String>,
    ) -> Self {
        Self {
            context: context.into(),
            cmd_name: cmd_name.into(),
            key_str: key_str.into(),
        }
    }

    /// Context name (e.g. `"Always"`, `"Default"`, `"Audio"`, `"Video"`, `"Subtitle Grid"`).
    #[inline]
    pub fn context(&self) -> &str {
        &self.context
    }

    /// Command name (e.g. `"app/exit"`, `"edit/line/split/preserve"`).
    #[inline]
    pub fn cmd_name(&self) -> &str {
        &self.cmd_name
    }

    /// Canonical key string (e.g. `"Ctrl-S"`, `"Alt-Shift-Return"`).
    #[inline]
    pub fn key_str(&self) -> &str {
        &self.key_str
    }
}

/// Manages all hotkey bindings across contexts with upstream resolution order (`Always` > context > `Default`).
#[derive(Debug, Default, Clone)]
pub struct HotkeyMap {
    /// All combos (maintained sorted by `key_str` for fast binary search).
    combos: Vec<Combo>,
    /// Optional config file path for persistence.
    config_file: Option<PathBuf>,
    /// Set to `true` when legacy `{"modifiers": [...], "key": "..."}` entries were migrated.
    needs_backup: bool,
}

impl HotkeyMap {
    /// Create an empty `HotkeyMap`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Load hotkeys from a JSON string (supports both modern string arrays and legacy 3.1 modifier objects).
    pub fn from_json(json_str: &str) -> Result<Self> {
        let mut map = Self::new();
        map.load_json(json_str)?;
        Ok(map)
    }

    /// Load hotkeys from `file` if it exists, falling back to `default_config` JSON.
    pub fn load(file: Option<&Path>, default_config: &str) -> Result<Self> {
        let mut map = Self {
            combos: Vec::new(),
            config_file: file.map(Path::to_path_buf),
            needs_backup: false,
        };

        if let Some(p) = file {
            if p.exists() {
                match fs::read_to_string(p) {
                    Ok(content) => {
                        if map.load_json(&content).is_ok() {
                            return Ok(map);
                        }
                        map.combos.clear();
                        map.needs_backup = false;
                    }
                    Err(_) => {}
                }
            }
        }

        map.load_json(default_config)?;
        Ok(map)
    }

    fn load_json(&mut self, json_str: &str) -> Result<()> {
        let root: Value = serde_json::from_str(json_str)?;
        let Some(root_obj) = root.as_object() else {
            return Err(Error::Config("Hotkey root must be a JSON object".into()));
        };

        for (context, commands_val) in root_obj {
            let Some(commands_obj) = commands_val.as_object() else {
                continue;
            };
            for (command, hotkeys_val) in commands_obj {
                let Some(arr) = hotkeys_val.as_array() else {
                    continue;
                };
                for item in arr {
                    match item {
                        Value::String(s) => {
                            self.combos.push(Combo::new(context, command, s));
                        }
                        Value::Object(obj) => {
                            // Legacy Aegisub 3.1 format: {"modifiers": ["Ctrl"], "key": "S"}
                            let Some(mods) = obj.get("modifiers").and_then(|v| v.as_array()) else {
                                tracing::error!(
                                    "Hotkey for command '{}' is missing modifiers",
                                    command
                                );
                                continue;
                            };
                            let Some(key) = obj.get("key").and_then(|v| v.as_str()) else {
                                tracing::error!(
                                    "Hotkey for command '{}' is missing the key",
                                    command
                                );
                                continue;
                            };
                            let mut key_str = String::new();
                            for m in mods {
                                if let Some(ms) = m.as_str() {
                                    key_str.push_str(ms);
                                    key_str.push('-');
                                }
                            }
                            key_str.push_str(key);
                            self.combos.push(Combo::new(context, command, key_str));
                            self.needs_backup = true;
                        }
                        _ => {}
                    }
                }
            }
        }

        self.sort_combos();
        Ok(())
    }

    fn sort_combos(&mut self) {
        self.combos.sort_by(|a, b| a.key_str.cmp(&b.key_str));
    }

    /// Returns whether legacy hotkey migration occurred during load.
    #[inline]
    pub fn migrated_from_legacy(&self) -> bool {
        self.needs_backup
    }

    /// Return all stored combos.
    #[inline]
    pub fn combos(&self) -> &[Combo] {
        &self.combos
    }

    /// Replace all combos in the map.
    pub fn set_combos(&mut self, combos: Vec<Combo>) {
        self.combos = combos;
        self.sort_combos();
    }

    /// Insert a single combo into the map.
    pub fn insert(&mut self, combo: Combo) {
        self.combos.push(combo);
        self.sort_combos();
    }

    /// Remove all combos matching `context`, `cmd_name`, and `key_str`.
    pub fn remove(&mut self, context: &str, cmd_name: &str, key_str: &str) {
        self.combos.retain(|c| {
            !(c.context == context && c.cmd_name == cmd_name && c.key_str == key_str)
        });
    }

    /// Resolve a key combination in `context` to a command name.
    ///
    /// Precedence matches upstream `Hotkey::Scan`:
    /// 1. `"Always"` (when `always` is `true`)
    /// 2. Exact `context`
    /// 3. `"Default"`
    pub fn scan(&self, context: &str, key_str: &str, always: bool) -> Option<&str> {
        let start = self.combos.partition_point(|c| c.key_str.as_str() < key_str);
        let mut local: Option<&str> = None;
        let mut default_cmd: Option<&str> = None;

        for combo in &self.combos[start..] {
            if combo.key_str != key_str {
                break;
            }
            if always && combo.context == "Always" {
                return Some(combo.cmd_name.as_str());
            }
            if combo.context == "Default" {
                default_cmd = Some(combo.cmd_name.as_str());
            } else if combo.context == context {
                local = Some(combo.cmd_name.as_str());
            }
        }

        local.or(default_cmd)
    }

    /// Check if `key_str` is explicitly bound in `context`.
    pub fn has_hotkey(&self, context: &str, key_str: &str) -> bool {
        let start = self.combos.partition_point(|c| c.key_str.as_str() < key_str);
        for combo in &self.combos[start..] {
            if combo.key_str != key_str {
                break;
            }
            if combo.context == context {
                return true;
            }
        }
        false
    }

    /// Get all unique key strings bound to `command` in `Always`, `Default`, or `context`.
    pub fn get_hotkeys(&self, context: &str, command: &str) -> Vec<String> {
        let mut ret: Vec<String> = self
            .combos
            .iter()
            .filter(|c| {
                c.cmd_name == command
                    && (c.context == "Always" || c.context == "Default" || c.context == context)
            })
            .map(|c| c.key_str.clone())
            .collect();
        ret.sort();
        ret.dedup();
        ret
    }

    /// Get the preferred single hotkey string for `command` in `context`.
    ///
    /// Precedence: exact `context` > `"Default"` > `"Always"`.
    pub fn get_hotkey(&self, context: &str, command: &str) -> Option<&str> {
        let mut ret: Option<&str> = None;
        for combo in &self.combos {
            if combo.cmd_name != command {
                continue;
            }
            if combo.context == context {
                return Some(combo.key_str.as_str());
            }
            if combo.context == "Default" {
                ret = Some(combo.key_str.as_str());
            } else if ret.is_none() && combo.context == "Always" {
                ret = Some(combo.key_str.as_str());
            }
        }
        ret
    }

    /// Serialize the hotkey map to pretty JSON.
    pub fn to_json_string(&self) -> Result<String> {
        let mut root: BTreeMap<&str, BTreeMap<&str, Vec<&str>>> = BTreeMap::new();
        for combo in &self.combos {
            root.entry(&combo.context)
                .or_default()
                .entry(&combo.cmd_name)
                .or_default()
                .push(&combo.key_str);
        }

        let mut json_root = Map::new();
        for (ctx, cmds) in root {
            let mut cmd_map = Map::new();
            for (cmd, keys) in cmds {
                let arr = keys.into_iter().map(|k| Value::String(k.to_string())).collect();
                cmd_map.insert(cmd.to_string(), Value::Array(arr));
            }
            json_root.insert(ctx.to_string(), Value::Object(cmd_map));
        }

        Ok(serde_json::to_string_pretty(&Value::Object(json_root))?)
    }

    /// Write the hotkey map to disk (backing up legacy files to `.3_1` if migrated).
    pub fn flush(&self, path_override: Option<&Path>) -> Result<()> {
        let path = path_override
            .or(self.config_file.as_deref())
            .ok_or_else(|| Error::Config("No hotkey config file path configured".into()))?;

        if self.needs_backup && path.exists() {
            let mut backup_os = path.as_os_str().to_os_string();
            backup_os.push(".3_1");
            let backup_path = PathBuf::from(backup_os);
            if !backup_path.exists() {
                fs::copy(path, &backup_path)?;
            }
        }

        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }

        let content = self.to_json_string()?;
        fs::write(path, content)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_resolution_and_legacy_migration() {
        let json = r#"{
            "Always": { "app/quit": ["Ctrl-Q"] },
            "Default": {
                "app/save": ["Ctrl-S"],
                "edit/copy": [{ "modifiers": ["Ctrl"], "key": "C" }]
            },
            "Audio": {
                "audio/save_clip": ["Ctrl-S"]
            }
        }"#;

        let hk = HotkeyMap::from_json(json).unwrap();
        assert!(hk.migrated_from_legacy());
        assert_eq!(hk.scan("Audio", "Ctrl-Q", true), Some("app/quit"));
        assert_eq!(hk.scan("Audio", "Ctrl-Q", false), None);
        assert_eq!(hk.scan("Audio", "Ctrl-S", true), Some("audio/save_clip"));
        assert_eq!(hk.scan("Video", "Ctrl-S", true), Some("app/save"));
        assert_eq!(hk.scan("Video", "Ctrl-C", true), Some("edit/copy"));
        assert!(hk.has_hotkey("Audio", "Ctrl-S"));
        assert!(!hk.has_hotkey("Video", "Ctrl-S"));
        assert_eq!(hk.get_hotkey("Video", "edit/copy"), Some("Ctrl-C"));
    }

    #[test]
    fn flush_roundtrip_and_legacy_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hotkey.json");
        let legacy = r#"{"Default":{"cmd/a":[{"modifiers":["Alt","Shift"],"key":"X"}]}}"#;
        fs::write(&path, legacy).unwrap();

        let hk = HotkeyMap::load(Some(&path), "{}").unwrap();
        assert!(hk.migrated_from_legacy());
        hk.flush(None).unwrap();

        let backup = dir.path().join("hotkey.json.3_1");
        assert!(backup.exists());

        let reloaded = HotkeyMap::load(Some(&path), "{}").unwrap();
        assert!(!reloaded.migrated_from_legacy());
        assert_eq!(reloaded.scan("Default", "Alt-Shift-X", true), Some("cmd/a"));
    }
}
