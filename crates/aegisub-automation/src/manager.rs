//! Automation 4 script managers (`AutoloadScriptManager`, `LocalScriptManager`,
//! and unified `ScriptManager`) with bundled upstream default scripts.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use aegisub_ass::AssFile;

use crate::engine::LuaScript;
use crate::types::{
    AutomationError, AutomationHost, ConfigDialogSpec, ConfigValue, FilterFeature, MacroFeature,
    MacroRunResult, Result,
};

/// Embedded default upstream Automation 4 autoload `.lua` and `.moon` scripts (works on every
/// platform including Android without requiring external filesystem assets).
pub const BUNDLED_AUTOLOAD_SCRIPTS: &[(&str, &str)] = &[
    (
        "cleantags-autoload.lua",
        include_str!("../../../assets/automation/autoload/cleantags-autoload.lua"),
    ),
    (
        "kara-templater.lua",
        include_str!("../../../assets/automation/autoload/kara-templater.lua"),
    ),
    (
        "karaoke-auto-leadin.lua",
        include_str!("../../../assets/automation/autoload/karaoke-auto-leadin.lua"),
    ),
    (
        "macro-1-edgeblur.lua",
        include_str!("../../../assets/automation/autoload/macro-1-edgeblur.lua"),
    ),
    (
        "macro-2-mkfullwitdh.lua",
        include_str!("../../../assets/automation/autoload/macro-2-mkfullwitdh.lua"),
    ),
    (
        "select-overlaps.moon",
        include_str!("../../../assets/automation/autoload/select-overlaps.moon"),
    ),
    (
        "strip-tags.lua",
        include_str!("../../../assets/automation/autoload/strip-tags.lua"),
    ),
];

/// Reference to a macro registered inside a [`ScriptManager`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedMacroRef {
    pub is_autoload: bool,
    pub script_index: usize,
    pub macro_index: usize,
    pub script_name: String,
    pub feature: MacroFeature,
}

/// Reference to an export filter registered inside a [`ScriptManager`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedFilterRef {
    pub is_autoload: bool,
    pub script_index: usize,
    pub filter_index: usize,
    pub script_name: String,
    pub feature: FilterFeature,
}

/// Manages global autoload Automation 4 scripts discovered from configured directories
/// and/or embedded bundled defaults.
pub struct AutoloadScriptManager {
    autoload_dirs: Vec<PathBuf>,
    include_paths: Vec<PathBuf>,
    use_bundled: bool,
    scripts: Vec<LuaScript>,
}

impl AutoloadScriptManager {
    /// Create a new autoload manager with the given autoload directories and include paths.
    pub fn new(autoload_dirs: Vec<PathBuf>, include_paths: Vec<PathBuf>) -> Self {
        Self {
            autoload_dirs,
            include_paths,
            use_bundled: false,
            scripts: Vec::new(),
        }
    }

    /// Create an autoload manager pre-populated with all bundled default `.lua` autoload scripts.
    pub fn with_bundled(include_paths: Vec<PathBuf>) -> Self {
        let mut mgr = Self {
            autoload_dirs: Vec::new(),
            include_paths,
            use_bundled: true,
            scripts: Vec::new(),
        };
        mgr.load_bundled();
        mgr
    }

    /// Add an autoload directory to scan for `*.lua` scripts.
    pub fn add_dir(&mut self, dir: impl Into<PathBuf>) {
        let dir = dir.into();
        if !self.autoload_dirs.contains(&dir) {
            self.autoload_dirs.push(dir);
        }
    }

    /// Add an include search path passed to loaded scripts.
    pub fn add_include_path(&mut self, dir: impl Into<PathBuf>) {
        let dir = dir.into();
        if !self.include_paths.contains(&dir) {
            self.include_paths.push(dir);
        }
    }

    /// Load all embedded default autoload scripts from [`BUNDLED_AUTOLOAD_SCRIPTS`].
    pub fn load_bundled(&mut self) {
        self.use_bundled = true;
        for &(filename, source) in BUNDLED_AUTOLOAD_SCRIPTS {
            let virtual_path = PathBuf::from(filename);
            if self
                .scripts
                .iter()
                .any(|s| s.info().filename == virtual_path)
            {
                continue;
            }
            self.scripts.push(LuaScript::from_source(
                &virtual_path,
                source,
                self.include_paths.clone(),
            ));
        }
    }

    /// Scan all configured `autoload_dirs` for `.lua` and `.moon` scripts (sorted
    /// deterministically by filename) and load any that are not yet present.
    pub fn scan_dirs(&mut self) -> Vec<PathBuf> {
        let mut loaded_paths = Vec::new();
        for dir in &self.autoload_dirs {
            let Ok(entries) = fs::read_dir(dir) else {
                continue;
            };
            let mut script_files: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.is_file()
                        && p.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| {
                            ext.eq_ignore_ascii_case("lua") || ext.eq_ignore_ascii_case("moon")
                        })
                })
                .collect();
            script_files.sort();

            for path in script_files {
                if self.scripts.iter().any(|s| s.info().filename == path) {
                    continue;
                }
                self.scripts
                    .push(LuaScript::from_file(&path, self.include_paths.clone()));
                loaded_paths.push(path);
            }
        }
        loaded_paths
    }

    /// Clear and reload all autoload scripts (bundled if enabled, plus all autoload dirs).
    pub fn reload(&mut self) {
        self.scripts.clear();
        if self.use_bundled {
            self.load_bundled();
        }
        self.scan_dirs();
    }

    /// Reload a single autoload script by index.
    pub fn reload_script(&mut self, index: usize) -> bool {
        if let Some(slot) = self.scripts.get_mut(index) {
            *slot = slot.reloaded();
            true
        } else {
            false
        }
    }

    /// Access all loaded autoload scripts.
    pub fn scripts(&self) -> &[LuaScript] {
        &self.scripts
    }

    /// List all macros across all autoload scripts.
    pub fn macros(&self) -> Vec<ManagedMacroRef> {
        let mut out = Vec::new();
        for (si, script) in self.scripts.iter().enumerate() {
            for (mi, feat) in script.macros().into_iter().enumerate() {
                out.push(ManagedMacroRef {
                    is_autoload: true,
                    script_index: si,
                    macro_index: mi,
                    script_name: script.info().name.clone(),
                    feature: feat,
                });
            }
        }
        out
    }

    /// List all export filters across all autoload scripts (sorted by descending priority).
    pub fn filters(&self) -> Vec<ManagedFilterRef> {
        let mut out = Vec::new();
        for (si, script) in self.scripts.iter().enumerate() {
            for (fi, feat) in script.filters().into_iter().enumerate() {
                out.push(ManagedFilterRef {
                    is_autoload: true,
                    script_index: si,
                    filter_index: fi,
                    script_name: script.info().name.clone(),
                    feature: feat,
                });
            }
        }
        out.sort_by(|a, b| b.feature.priority.cmp(&a.feature.priority));
        out
    }
}

/// Manages local (per-subtitle-file) Automation 4 scripts.
pub struct LocalScriptManager {
    include_paths: Vec<PathBuf>,
    scripts: Vec<LuaScript>,
}

impl LocalScriptManager {
    /// Create a new empty local script manager.
    pub fn new(include_paths: Vec<PathBuf>) -> Self {
        Self {
            include_paths,
            scripts: Vec::new(),
        }
    }

    /// Add an include search path for subsequently loaded local scripts.
    pub fn add_include_path(&mut self, dir: impl Into<PathBuf>) {
        let dir = dir.into();
        if !self.include_paths.contains(&dir) {
            self.include_paths.push(dir);
        }
    }

    /// Load and add a local `.lua` script from disk, returning its index.
    pub fn add(&mut self, path: impl AsRef<Path>) -> usize {
        let script = LuaScript::from_file(path, self.include_paths.clone());
        self.scripts.push(script);
        self.scripts.len() - 1
    }

    /// Load and add a local script from in-memory source, returning its index.
    pub fn add_source(&mut self, name_or_path: impl AsRef<Path>, source: &str) -> usize {
        let script = LuaScript::from_source(name_or_path, source, self.include_paths.clone());
        self.scripts.push(script);
        self.scripts.len() - 1
    }

    /// Remove a local script by index.
    pub fn remove(&mut self, index: usize) -> bool {
        if index < self.scripts.len() {
            self.scripts.remove(index);
            true
        } else {
            false
        }
    }

    /// Remove all local scripts.
    pub fn remove_all(&mut self) {
        self.scripts.clear();
    }

    /// Reload a single local script by index.
    pub fn reload(&mut self, index: usize) -> bool {
        if let Some(slot) = self.scripts.get_mut(index) {
            *slot = slot.reloaded();
            true
        } else {
            false
        }
    }

    /// Reload all local scripts.
    pub fn reload_all(&mut self) {
        for slot in &mut self.scripts {
            *slot = slot.reloaded();
        }
    }

    /// Access all loaded local scripts.
    pub fn scripts(&self) -> &[LuaScript] {
        &self.scripts
    }

    /// List all macros across all local scripts.
    pub fn macros(&self) -> Vec<ManagedMacroRef> {
        let mut out = Vec::new();
        for (si, script) in self.scripts.iter().enumerate() {
            for (mi, feat) in script.macros().into_iter().enumerate() {
                out.push(ManagedMacroRef {
                    is_autoload: false,
                    script_index: si,
                    macro_index: mi,
                    script_name: script.info().name.clone(),
                    feature: feat,
                });
            }
        }
        out
    }

    /// List all export filters across all local scripts (sorted by descending priority).
    pub fn filters(&self) -> Vec<ManagedFilterRef> {
        let mut out = Vec::new();
        for (si, script) in self.scripts.iter().enumerate() {
            for (fi, feat) in script.filters().into_iter().enumerate() {
                out.push(ManagedFilterRef {
                    is_autoload: false,
                    script_index: si,
                    filter_index: fi,
                    script_name: script.info().name.clone(),
                    feature: feat,
                });
            }
        }
        out.sort_by(|a, b| b.feature.priority.cmp(&a.feature.priority));
        out
    }
}

/// Unified Automation 4 script manager combining [`AutoloadScriptManager`] and [`LocalScriptManager`].
pub struct ScriptManager {
    pub autoload: AutoloadScriptManager,
    pub local: LocalScriptManager,
}

impl Default for ScriptManager {
    fn default() -> Self {
        Self::new(Vec::new())
    }
}

impl ScriptManager {
    /// Create an empty `ScriptManager` with the specified include paths.
    pub fn new(include_paths: Vec<PathBuf>) -> Self {
        Self {
            autoload: AutoloadScriptManager::new(Vec::new(), include_paths.clone()),
            local: LocalScriptManager::new(include_paths),
        }
    }

    /// Create a `ScriptManager` pre-loaded with all bundled upstream autoload scripts.
    pub fn with_bundled_defaults(include_paths: Vec<PathBuf>) -> Self {
        Self {
            autoload: AutoloadScriptManager::with_bundled(include_paths.clone()),
            local: LocalScriptManager::new(include_paths),
        }
    }

    /// Add an autoload directory to scan for `.lua` scripts.
    pub fn add_autoload_dir(&mut self, dir: impl Into<PathBuf>) {
        self.autoload.add_dir(dir);
    }

    /// Add an include directory for both autoload and local scripts.
    pub fn add_include_path(&mut self, dir: impl Into<PathBuf>) {
        let p = dir.into();
        self.autoload.add_include_path(p.clone());
        self.local.add_include_path(p);
    }

    /// Load all bundled default autoload scripts.
    pub fn load_bundled_autoload_scripts(&mut self) {
        self.autoload.load_bundled();
    }

    /// Scan all configured autoload directories for `.lua` scripts.
    pub fn scan_autoload_dirs(&mut self) -> Vec<PathBuf> {
        self.autoload.scan_dirs()
    }

    /// Reload all autoload scripts.
    pub fn reload_autoload(&mut self) {
        self.autoload.reload();
    }

    /// Add a local script from disk.
    pub fn add_local_script(&mut self, path: impl AsRef<Path>) -> usize {
        self.local.add(path)
    }

    /// Add a local script from an in-memory source string.
    pub fn add_local_script_source(&mut self, name_or_path: impl AsRef<Path>, source: &str) -> usize {
        self.local.add_source(name_or_path, source)
    }

    /// Remove a local script by index.
    pub fn remove_local_script(&mut self, index: usize) -> bool {
        self.local.remove(index)
    }

    /// Remove all local scripts.
    pub fn remove_all_local_scripts(&mut self) {
        self.local.remove_all();
    }

    /// Reload a specific autoload or local script by index.
    pub fn reload_script(&mut self, is_autoload: bool, index: usize) -> bool {
        if is_autoload {
            self.autoload.reload_script(index)
        } else {
            self.local.reload(index)
        }
    }

    /// Return references to all loaded scripts (autoload followed by local).
    pub fn all_scripts(&self) -> Vec<&LuaScript> {
        self.autoload
            .scripts()
            .iter()
            .chain(self.local.scripts().iter())
            .collect()
    }

    /// Return all registered macros across autoload and local scripts.
    pub fn all_macros(&self) -> Vec<ManagedMacroRef> {
        let mut out = self.autoload.macros();
        out.extend(self.local.macros());
        out
    }

    /// Return all registered export filters across autoload and local scripts,
    /// sorted by descending priority.
    pub fn all_filters(&self) -> Vec<ManagedFilterRef> {
        let mut out = self.autoload.filters();
        out.extend(self.local.filters());
        out.sort_by(|a, b| b.feature.priority.cmp(&a.feature.priority));
        out
    }

    /// Look up a registered macro by its command name (`automation/lua/<stem>/<name>`).
    pub fn find_macro_by_command(&self, command_name: &str) -> Option<ManagedMacroRef> {
        self.all_macros()
            .into_iter()
            .find(|m| m.feature.command_name == command_name)
    }

    /// Look up a registered export filter by name.
    pub fn find_filter_by_name(&self, name: &str) -> Option<ManagedFilterRef> {
        self.all_filters()
            .into_iter()
            .find(|f| f.feature.name == name)
    }

    fn get_script(&self, is_autoload: bool, index: usize) -> Option<&LuaScript> {
        if is_autoload {
            self.autoload.scripts().get(index)
        } else {
            self.local.scripts().get(index)
        }
    }

    /// Run a macro's validation callback.
    pub fn validate_macro(
        &self,
        macro_ref: &ManagedMacroRef,
        file: &AssFile,
        selected_rows: &[usize],
        active_row: Option<usize>,
        host: Arc<dyn AutomationHost>,
    ) -> Result<(bool, Option<String>)> {
        let script = self
            .get_script(macro_ref.is_autoload, macro_ref.script_index)
            .ok_or_else(|| AutomationError::MacroNotFound(macro_ref.feature.command_name.clone()))?;
        script.validate_macro(macro_ref.macro_index, file, selected_rows, active_row, host)
    }

    /// Run a macro's `is_active` toggle callback.
    pub fn is_active_macro(
        &self,
        macro_ref: &ManagedMacroRef,
        file: &AssFile,
        selected_rows: &[usize],
        active_row: Option<usize>,
        host: Arc<dyn AutomationHost>,
    ) -> Result<bool> {
        let script = self
            .get_script(macro_ref.is_autoload, macro_ref.script_index)
            .ok_or_else(|| AutomationError::MacroNotFound(macro_ref.feature.command_name.clone()))?;
        script.is_active_macro(macro_ref.macro_index, file, selected_rows, active_row, host)
    }

    /// Execute a macro by its [`ManagedMacroRef`].
    pub fn run_macro(
        &self,
        macro_ref: &ManagedMacroRef,
        file: &mut AssFile,
        selected_rows: &[usize],
        active_row: Option<usize>,
        host: Arc<dyn AutomationHost>,
    ) -> Result<MacroRunResult> {
        let script = self
            .get_script(macro_ref.is_autoload, macro_ref.script_index)
            .ok_or_else(|| AutomationError::MacroNotFound(macro_ref.feature.command_name.clone()))?;
        script.run_macro(macro_ref.macro_index, file, selected_rows, active_row, host)
    }

    /// Execute a macro by its command name (`automation/lua/<stem>/<name>`).
    pub fn run_macro_by_command(
        &self,
        command_name: &str,
        file: &mut AssFile,
        selected_rows: &[usize],
        active_row: Option<usize>,
        host: Arc<dyn AutomationHost>,
    ) -> Result<MacroRunResult> {
        let macro_ref = self
            .find_macro_by_command(command_name)
            .ok_or_else(|| AutomationError::MacroNotFound(command_name.to_string()))?;
        self.run_macro(&macro_ref, file, selected_rows, active_row, host)
    }

    /// Generate an export filter's optional configuration dialog specification.
    pub fn filter_config_dialog(
        &self,
        filter_ref: &ManagedFilterRef,
        file: &AssFile,
        stored_config: &HashMap<String, ConfigValue>,
        host: Arc<dyn AutomationHost>,
    ) -> Result<Option<ConfigDialogSpec>> {
        let script = self
            .get_script(filter_ref.is_autoload, filter_ref.script_index)
            .ok_or_else(|| AutomationError::FilterNotFound(filter_ref.feature.name.clone()))?;
        script.filter_config_dialog(filter_ref.filter_index, file, stored_config, host)
    }

    /// Execute an export filter by its [`ManagedFilterRef`].
    pub fn run_filter(
        &self,
        filter_ref: &ManagedFilterRef,
        file: &mut AssFile,
        config_values: &HashMap<String, ConfigValue>,
        host: Arc<dyn AutomationHost>,
    ) -> Result<bool> {
        let script = self
            .get_script(filter_ref.is_autoload, filter_ref.script_index)
            .ok_or_else(|| AutomationError::FilterNotFound(filter_ref.feature.name.clone()))?;
        script.run_filter(filter_ref.filter_index, file, config_values, host)
    }

    /// Execute an export filter by name.
    pub fn run_filter_by_name(
        &self,
        name: &str,
        file: &mut AssFile,
        config_values: &HashMap<String, ConfigValue>,
        host: Arc<dyn AutomationHost>,
    ) -> Result<bool> {
        let filter_ref = self
            .find_filter_by_name(name)
            .ok_or_else(|| AutomationError::FilterNotFound(name.to_string()))?;
        self.run_filter(&filter_ref, file, config_values, host)
    }
}
