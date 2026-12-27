//! Restore preference values before applying an initial file or starting services.
use crate::{
    ui::preferences::{apply_preferences, PreferencesState},
    AegisubAppState,
};
use aegisub_core::{HotkeyMap, MruManager};
use eframe::Storage;

const OPTIONS: &str = "app.options.v1";
const KEYS: &str = "app.keys.v1";
const MRU: &str = "app.recent.v1";

pub(crate) fn restore(state: &mut AegisubAppState, storage: &dyn Storage) {
    let ctx = &mut state.ctx;
    let mut prefs = PreferencesState::default();
    prefs.open_from(ctx);
    if let Some(json) = storage.get_string(OPTIONS) {
        let _ = prefs.staged_options.load_config_str(&json, true);
    }
    if let Some(keys) = storage
        .get_string(KEYS)
        .and_then(|s| HotkeyMap::from_json(&s).ok())
    {
        prefs.staged_hotkeys = keys;
    }
    if let Some(recent) = storage.get_string(MRU) {
        if let Ok(mru) = MruManager::load(None, &recent, Some(&prefs.staged_options)) {
            ctx.mru = mru;
        }
    }
    apply_preferences(ctx, &prefs);
    if let Ok(language) = ctx.options.get_string("App/Language") {
        if !language.is_empty() {
            let _ = aegisub_i18n::set_language(language);
        }
    }
    ctx.set_status("");
}

fn remove_credentials(value: &mut serde_json::Value) {
    if let Some(obj) = value.as_object_mut() {
        obj.retain(|key, child| {
            let normalized = key.to_ascii_lowercase().replace([' ', '_', '-'], "");
            if ["token", "apikey", "password", "secret", "credential"]
                .iter()
                .any(|suffix| normalized.ends_with(suffix))
            {
                return false;
            }
            remove_credentials(child);
            true
        });
    }
}

pub(crate) fn save(state: &AegisubAppState, storage: &mut dyn Storage) {
    let ctx = &state.ctx;
    if let Some(mut config) = ctx
        .options
        .to_json_string()
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
    {
        remove_credentials(&mut config);
        storage.set_string(OPTIONS, config.to_string());
    }
    if let Ok(keys) = ctx.hotkeys.to_json_string() {
        storage.set_string(KEYS, keys);
    }
    if let Ok(recent) = ctx.mru.to_json_string() {
        storage.set_string(MRU, recent);
    }
}

/// Only read configured absolute locations. Never search a subtitle's working directory.
pub(crate) fn load_automation_paths(state: &mut AegisubAppState) {
    let ctx = &mut state.ctx;
    for (key, is_auto) in [
        ("Path/Automation/Include", false),
        ("Path/Automation/Autoload", true),
    ] {
        for entry in ctx
            .options
            .get_string(key)
            .unwrap_or_default()
            .split('|')
            .map(str::trim)
        {
            let dir = ctx.paths.decode(entry);
            if !dir.is_absolute() || !dir.is_dir() {
                continue;
            }
            if is_auto {
                ctx.automation.add_autoload_dir(dir);
            } else {
                ctx.automation.add_include_path(dir);
            }
        }
    }
    ctx.automation.scan_autoload_dirs();
    state.registry.register_lua_macros(&ctx.automation);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Memory(std::collections::HashMap<String, String>);
    impl Storage for Memory {
        fn get_string(&self, key: &str) -> Option<String> {
            self.0.get(key).cloned()
        }
        fn set_string(&mut self, key: &str, value: String) {
            self.0.insert(key.into(), value);
        }
        fn flush(&mut self) {}
    }
    #[test]
    fn restart_keeps_settings_shortcuts_and_recent_files_without_saving_session_secrets() {
        let mut first = AegisubAppState::new_headless();
        first.ctx.set_bool_option("App/Show Toolbar", false);
        first.ctx.set_string_option(
            "Tool/Collaboration/Relay Access Token",
            "redaction-sentinel",
        );
        first
            .ctx
            .hotkeys
            .insert(aegisub_core::Combo::new("Video", "video/jump", "F12"));
        first.ctx.mru.add("Subtitle", "字幕.ass").unwrap();
        let mut store = Memory::default();
        save(&first, &mut store);
        assert!(!store.0[OPTIONS].contains("redaction-sentinel"));
        let mut second = AegisubAppState::new_headless();
        restore(&mut second, &store);
        assert!(!second.ctx.show_toolbar);
        assert_eq!(
            second.ctx.hotkeys.scan("Video", "F12", false),
            Some("video/jump")
        );
        assert_eq!(second.ctx.mru.get_entry("Subtitle", 0).unwrap(), "字幕.ass");
    }
}

#[test]
fn autoload_command_refreshes_menu_after_a_script_is_added_or_removed() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = AegisubAppState::new_headless();
    state
        .ctx
        .set_string_option("Path/Automation/Autoload", dir.path().to_string_lossy());
    load_automation_paths(&mut state);
    let before = state.registry.lua_macro_names().len();
    let file = dir.path().join("dispatch.lua");
    std::fs::write(&file,"script_name='Dispatch'\naegisub.register_macro('Dispatch', 'test', function(subs,sel) return sel end)").unwrap();
    state.execute_command("am/reload/autoload");
    assert_eq!(state.registry.lua_macro_names().len(), before + 1);
    std::fs::remove_file(file).unwrap();
    state.execute_command("am/reload");
    assert_eq!(state.registry.lua_macro_names().len(), before);
}
