//! Automation 4 `LuaScript` execution engine.
//!
//! Faithful port of `src/auto4_lua.cpp`, `src/auto4_lua_dialog.cpp`, and
//! `src/auto4_lua_progresssink.cpp` running on vendored Lua 5.4 via `mlua`.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use aegisub_ass::AssFile;
use aegisub_core::color::Color;
use mlua::{
    Error as LuaError, FromLuaMulti, Function, Lua, MultiValue, RegistryKey, Result as LuaResult,
    Table, Value, Variadic,
};
use parking_lot::Mutex;
use tracing::warn;

use crate::lua_assfile::{
    lua_string_to_rust, lua_to_style, parse_karaoke_data_lua, value_to_f64, value_to_i64,
    value_to_lua_string, LuaAssFile,
};
use crate::modules::{install_lua51_compat, register_preloaded_modules};
use crate::moonscript::{compile_moonscript_to_lua, is_moonscript_path};
use crate::types::{
    AutomationError, AutomationHost, ConfigControlKind, ConfigDialogControl, ConfigDialogSpec,
    ConfigValue, DefaultAutomationHost, DialogButton, DialogResponse, FilterFeature, MacroFeature,
    MacroRunResult, ProgressEvent, Result, ScriptInfo,
};

/// Look up one of the bundled upstream Automation 4 include scripts embedded in the binary.
pub fn bundled_include(name: &str) -> Option<&'static str> {
    match name {
        "cleantags.lua" => Some(include_str!(
            "../../../assets/automation/include/cleantags.lua"
        )),
        "clipboard.lua" => Some(include_str!(
            "../../../assets/automation/include/clipboard.lua"
        )),
        "karaskel-auto4.lua" => Some(include_str!(
            "../../../assets/automation/include/karaskel-auto4.lua"
        )),
        "karaskel.lua" => Some(include_str!(
            "../../../assets/automation/include/karaskel.lua"
        )),
        "lfs.lua" => Some(include_str!("../../../assets/automation/include/lfs.lua")),
        "re.lua" => Some(include_str!("../../../assets/automation/include/re.lua")),
        "unicode-monkeypatch.lua" => Some(include_str!(
            "../../../assets/automation/include/unicode-monkeypatch.lua"
        )),
        "unicode.lua" => Some(include_str!(
            "../../../assets/automation/include/unicode.lua"
        )),
        "utils-auto4.lua" => Some(include_str!(
            "../../../assets/automation/include/utils-auto4.lua"
        )),
        "utils.lua" => Some(include_str!(
            "../../../assets/automation/include/utils.lua"
        )),
        _ => None,
    }
}

struct RegisteredMacro {
    feature: MacroFeature,
    run_key: RegistryKey,
    validate_key: Option<RegistryKey>,
    is_active_key: Option<RegistryKey>,
}

struct RegisteredFilter {
    feature: FilterFeature,
    run_key: RegistryKey,
    config_key: Option<RegistryKey>,
}

#[derive(Default)]
struct FeatureRegistry {
    macros: Vec<RegisteredMacro>,
    filters: Vec<RegisteredFilter>,
    warnings: Vec<String>,
}

struct RunState {
    cancelled: Arc<AtomicBool>,
    logs: Vec<String>,
}

/// A loaded Automation 4 Lua script with its isolated Lua 5.4 VM, registered macros, and filters.
pub struct LuaScript {
    lua: Mutex<Lua>,
    info: ScriptInfo,
    include_paths: Vec<PathBuf>,
    source_override: Option<String>,
    host_slot: Arc<Mutex<Arc<dyn AutomationHost>>>,
    run_state: Arc<Mutex<RunState>>,
    features: Arc<Mutex<FeatureRegistry>>,
}

impl LuaScript {
    /// Load a `.lua` script from disk.
    ///
    /// If reading or executing the script fails, returns a `LuaScript` with
    /// `info.loaded == false` and `info.error == Some(msg)` (matching upstream behavior so
    /// broken scripts remain visible in the Automation Manager).
    pub fn from_file(path: impl AsRef<Path>, include_paths: Vec<PathBuf>) -> Self {
        let path_buf = path.as_ref().to_path_buf();
        match fs::read_to_string(&path_buf) {
            Ok(src) => Self::load_internal(path_buf, &src, None, include_paths),
            Err(e) => {
                let pretty = path_buf
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path_buf.to_string_lossy().into_owned());
                Self::failed(
                    path_buf,
                    pretty,
                    format!("Failed to read Lua script: {e}"),
                    None,
                    include_paths,
                )
            }
        }
    }

    /// Load a Lua script directly from an in-memory source string (e.g. bundled autoload scripts or tests).
    pub fn from_source(
        name_or_path: impl AsRef<Path>,
        source: &str,
        include_paths: Vec<PathBuf>,
    ) -> Self {
        let path_buf = name_or_path.as_ref().to_path_buf();
        Self::load_internal(path_buf, source, Some(source.to_string()), include_paths)
    }

    /// Reload this script from disk (or its original in-memory source).
    pub fn reloaded(&self) -> Self {
        match &self.source_override {
            Some(src) => Self::from_source(&self.info.filename, src, self.include_paths.clone()),
            None => Self::from_file(&self.info.filename, self.include_paths.clone()),
        }
    }

    fn failed(
        filename: PathBuf,
        name: String,
        error: String,
        source_override: Option<String>,
        include_paths: Vec<PathBuf>,
    ) -> Self {
        Self {
            lua: Mutex::new(Lua::new()),
            info: ScriptInfo {
                name,
                description: error.clone(),
                author: String::new(),
                version: String::new(),
                filename,
                loaded: false,
                error: Some(error),
            },
            include_paths,
            source_override,
            host_slot: Arc::new(Mutex::new(Arc::new(DefaultAutomationHost::new()))),
            run_state: Arc::new(Mutex::new(RunState {
                cancelled: Arc::new(AtomicBool::new(false)),
                logs: Vec::new(),
            })),
            features: Arc::new(Mutex::new(FeatureRegistry::default())),
        }
    }

    fn load_internal(
        filename: PathBuf,
        raw_source: &str,
        source_override: Option<String>,
        include_paths: Vec<PathBuf>,
    ) -> Self {
        let pretty_name = filename
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| filename.to_string_lossy().into_owned());
        let script_stem = filename
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| pretty_name.clone());

        // SAFETY: Enable the standard Lua `debug` library alongside `ALL_SAFE`
        // (matching upstream `luaL_openlibs`) so Lua 5.1 `setfenv`/`getfenv`
        // compatibility shims and `debug.traceback` work natively in Lua 5.4.
        let lua = unsafe {
            Lua::unsafe_new_with(
                mlua::StdLib::ALL_SAFE | mlua::StdLib::DEBUG,
                mlua::LuaOptions::default(),
            )
        };
        let host_slot: Arc<Mutex<Arc<dyn AutomationHost>>> =
            Arc::new(Mutex::new(Arc::new(DefaultAutomationHost::new())));
        let cancelled = Arc::new(AtomicBool::new(false));
        let run_state = Arc::new(Mutex::new(RunState {
            cancelled: Arc::clone(&cancelled),
            logs: Vec::new(),
        }));
        let features = Arc::new(Mutex::new(FeatureRegistry::default()));

        let setup_res = (|| -> LuaResult<()> {
            // 1. Install Lua 5.1/5.2 compat shims
            install_lua51_compat(&lua)?;

            // 2. Register preloaded modules (aegisub.re, unicode, lfs, clipboard, util + legacy shims)
            register_preloaded_modules(&lua, Arc::clone(&host_slot))?;

            // 3. Block dofile/loadfile and install include(filename)
            let globals = lua.globals();
            globals.set("dofile", Value::Nil)?;
            globals.set("loadfile", Value::Nil)?;

            let inc_script_dir = filename.parent().map(Path::to_path_buf);
            let inc_paths = include_paths.clone();
            let include_fn = lua.create_function(move |lua, inc_name: String| {
                execute_include(lua, &inc_name, inc_script_dir.as_deref(), &inc_paths)
            })?;
            globals.set("include", include_fn)?;

            // 4. Populate global `aegisub` table
            install_aegisub_table(
                &lua,
                &script_stem,
                Arc::clone(&host_slot),
                Arc::clone(&run_state),
                Arc::clone(&features),
            )?;

            // 5. Strip UTF-8 BOM, transpile `.moon` (MoonScript) if needed, and execute chunk
            let clean_source = strip_utf8_bom(raw_source);
            let lua_source: std::borrow::Cow<'_, str> = if is_moonscript_path(&filename) {
                let compiled = compile_moonscript_to_lua(clean_source)
                    .map_err(|e| LuaError::RuntimeError(e.to_string()))?;
                std::borrow::Cow::Owned(compiled)
            } else {
                std::borrow::Cow::Borrowed(clean_source)
            };
            let chunk_name = format!("@{}", filename.to_string_lossy());
            lua.load(lua_source.as_ref())
                .set_name(chunk_name.as_str())
                .exec()?;

            Ok(())
        })();

        if let Err(err) = setup_res {
            let msg = format!("Error initialising Lua script \"{pretty_name}\":\n\n{err}");
            return Self::failed(filename, pretty_name, msg, source_override, include_paths);
        }

        // Check for unsupported Automation 3 scripts (`version == 3`)
        let is_auto3 = lua
            .globals()
            .get::<Value>("version")
            .ok()
            .and_then(|v| value_to_i64(&v))
            == Some(3);
        if is_auto3 {
            let msg = "Attempted to load an Automation 3 script as an Automation 4 Lua script. Automation 3 is no longer supported.".to_string();
            return Self::failed(filename, pretty_name, msg, source_override, include_paths);
        }

        let name = get_global_string(&lua, "script_name")
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| pretty_name.clone());
        let description = get_global_string(&lua, "script_description").unwrap_or_default();
        let author = get_global_string(&lua, "script_author").unwrap_or_default();
        let version = get_global_string(&lua, "script_version").unwrap_or_default();

        Self {
            lua: Mutex::new(lua),
            info: ScriptInfo {
                name,
                description,
                author,
                version,
                filename,
                loaded: true,
                error: None,
            },
            include_paths,
            source_override,
            host_slot,
            run_state,
            features,
        }
    }

    /// Script metadata (`ScriptInfo`).
    pub fn info(&self) -> &ScriptInfo {
        &self.info
    }

    /// Whether this script loaded without errors.
    pub fn is_loaded(&self) -> bool {
        self.info.loaded
    }

    /// Any warnings raised via `aegisub.__raise_warning` during load.
    pub fn warnings(&self) -> Vec<String> {
        self.features.lock().warnings.clone()
    }

    /// Return metadata for all macros registered by this script.
    pub fn macros(&self) -> Vec<MacroFeature> {
        self.features
            .lock()
            .macros
            .iter()
            .map(|m| m.feature.clone())
            .collect()
    }

    /// Return metadata for all export filters registered by this script.
    pub fn filters(&self) -> Vec<FilterFeature> {
        self.features
            .lock()
            .filters
            .iter()
            .map(|f| f.feature.clone())
            .collect()
    }

    /// Evaluate a Lua snippet inside this script's VM (useful for tests & inspection).
    pub fn eval_lua<R: FromLuaMulti>(&self, code: &str) -> Result<R> {
        let lua = self.lua.lock();
        Ok(lua.load(code).eval::<R>()?)
    }

    /// Run a macro's optional validation callback (read-only `LuaAssFile`).
    ///
    /// Returns `(is_valid, optional_dynamic_help_string)`.
    pub fn validate_macro(
        &self,
        macro_idx: usize,
        file: &AssFile,
        selected_rows: &[usize],
        active_row: Option<usize>,
        host: Arc<dyn AutomationHost>,
    ) -> Result<(bool, Option<String>)> {
        let lua = self.lua.lock();
        let validate_fn: Option<Function> = {
            let reg = self.features.lock();
            let entry = reg.macros.get(macro_idx).ok_or_else(|| {
                AutomationError::MacroNotFound(format!("macro index {macro_idx}"))
            })?;
            match &entry.validate_key {
                Some(key) => Some(lua.registry_value::<Function>(key)?),
                None => None,
            }
        };

        let Some(func) = validate_fn else {
            return Ok((true, None));
        };

        let _host_guard = HostSwapGuard::new(&self.host_slot, host);
        self.reset_run_state(&lua, false)?;

        let shared = Arc::new(Mutex::new(file.clone()));
        let subsobj = LuaAssFile::new(Arc::clone(&shared), false, false);
        subsobj.install_aegisub_hooks(&lua)?;
        let subs_ud = lua.create_userdata(subsobj.clone())?;

        let (sel_tbl, active_val) =
            build_selection_args(&lua, file, selected_rows, active_row, true)?;
        let res = func.call::<MultiValue>((subs_ud, sel_tbl, active_val));
        subsobj.processing_complete();

        match res {
            Ok(mv) => {
                let vals: Vec<Value> = mv.into_iter().collect();
                let valid = match vals.first() {
                    Some(Value::Boolean(b)) => *b,
                    Some(Value::Nil) | None => false,
                    _ => true,
                };
                let help = vals
                    .get(1)
                    .and_then(value_to_lua_string)
                    .filter(|s| !s.is_empty());
                Ok((valid, help))
            }
            Err(e) => {
                warn!("Runtime error in Lua macro validation function: {e}");
                Ok((false, None))
            }
        }
    }

    /// Run a macro's optional `is_active` toggle callback (read-only `LuaAssFile`).
    pub fn is_active_macro(
        &self,
        macro_idx: usize,
        file: &AssFile,
        selected_rows: &[usize],
        active_row: Option<usize>,
        host: Arc<dyn AutomationHost>,
    ) -> Result<bool> {
        let lua = self.lua.lock();
        let active_fn: Option<Function> = {
            let reg = self.features.lock();
            let entry = reg.macros.get(macro_idx).ok_or_else(|| {
                AutomationError::MacroNotFound(format!("macro index {macro_idx}"))
            })?;
            match &entry.is_active_key {
                Some(key) => Some(lua.registry_value::<Function>(key)?),
                None => None,
            }
        };

        let Some(func) = active_fn else {
            return Ok(false);
        };

        let _host_guard = HostSwapGuard::new(&self.host_slot, host);
        self.reset_run_state(&lua, false)?;

        let shared = Arc::new(Mutex::new(file.clone()));
        let subsobj = LuaAssFile::new(Arc::clone(&shared), false, false);
        subsobj.install_aegisub_hooks(&lua)?;
        let subs_ud = lua.create_userdata(subsobj.clone())?;

        let (sel_tbl, active_val) =
            build_selection_args(&lua, file, selected_rows, active_row, true)?;
        let res = func.call::<Value>((subs_ud, sel_tbl, active_val));
        subsobj.processing_complete();

        match res {
            Ok(Value::Boolean(b)) => Ok(b),
            Ok(Value::Nil) => Ok(false),
            Ok(_) => Ok(true),
            Err(e) => {
                warn!("Runtime error in Lua macro is_active function: {e}");
                Ok(false)
            }
        }
    }

    /// Execute a registered macro against `file`.
    ///
    /// - `selected_rows` and `active_row` are 0-based indices into `file.events`.
    /// - If the script calls `aegisub.cancel()`, `file` is completely rolled back and
    ///   `Ok(MacroRunResult { cancelled: true, .. })` is returned.
    /// - If the script throws a runtime error, `file` is also rolled back and `Err(...)` is returned.
    pub fn run_macro(
        &self,
        macro_idx: usize,
        file: &mut AssFile,
        selected_rows: &[usize],
        active_row: Option<usize>,
        host: Arc<dyn AutomationHost>,
    ) -> Result<MacroRunResult> {
        let lua = self.lua.lock();
        let run_fn: Function = {
            let reg = self.features.lock();
            let entry = reg.macros.get(macro_idx).ok_or_else(|| {
                AutomationError::MacroNotFound(format!("macro index {macro_idx}"))
            })?;
            lua.registry_value::<Function>(&entry.run_key)?
        };

        let _host_guard = HostSwapGuard::new(&self.host_slot, host);
        self.reset_run_state(&lua, true)?;

        let shared = Arc::new(Mutex::new(file.clone()));
        let subsobj = LuaAssFile::new(Arc::clone(&shared), true, true);
        subsobj.install_aegisub_hooks(&lua)?;
        let subs_ud = lua.create_userdata(subsobj.clone())?;

        let (sel_tbl, active_val) =
            build_selection_args(&lua, file, selected_rows, active_row, false)?;
        let call_res = run_fn.call::<MultiValue>((subs_ud, sel_tbl, active_val));

        let was_cancelled = self.run_state.lock().cancelled.load(Ordering::SeqCst);
        let logs = std::mem::take(&mut self.run_state.lock().logs);

        match call_res {
            Err(err) => {
                subsobj.cancel();
                if was_cancelled {
                    Ok(MacroRunResult {
                        cancelled: true,
                        selected_rows: None,
                        active_row: None,
                        undo_points: Vec::new(),
                        commit_bits: 0,
                        logs,
                    })
                } else {
                    Err(AutomationError::Lua(err))
                }
            }
            Ok(mv) => {
                if was_cancelled {
                    subsobj.cancel();
                    return Ok(MacroRunResult {
                        cancelled: true,
                        selected_rows: None,
                        active_row: None,
                        undo_points: Vec::new(),
                        commit_bits: 0,
                        logs,
                    });
                }

                let (final_entries, commit_type, undo_points) = subsobj.processing_complete();
                *file = std::mem::take(&mut *shared.lock());

                let vals: Vec<Value> = mv.into_iter().collect();
                let new_sel = match vals.first() {
                    Some(Value::Table(tbl)) => {
                        let mut rows = Vec::new();
                        for pair in tbl.pairs::<Value, Value>() {
                            let (_, v) = pair?;
                            if let Some(idx) = value_to_i64(&v) {
                                if idx > 0 {
                                    if let Some(row) = LuaAssFile::flat_entry_to_dialogue_row(
                                        &final_entries,
                                        idx as usize,
                                    ) {
                                        rows.push(row);
                                    }
                                }
                            }
                        }
                        Some(rows)
                    }
                    _ => None,
                };

                let new_active = vals.get(1).and_then(value_to_i64).and_then(|idx| {
                    if idx > 0 {
                        LuaAssFile::flat_entry_to_dialogue_row(&final_entries, idx as usize)
                    } else {
                        None
                    }
                });

                Ok(MacroRunResult {
                    cancelled: false,
                    selected_rows: new_sel,
                    active_row: new_active,
                    undo_points,
                    commit_bits: commit_type.bits(),
                    logs,
                })
            }
        }
    }

    /// Generate the optional configuration dialog specification for an export filter.
    pub fn filter_config_dialog(
        &self,
        filter_idx: usize,
        file: &AssFile,
        stored_config: &HashMap<String, ConfigValue>,
        host: Arc<dyn AutomationHost>,
    ) -> Result<Option<ConfigDialogSpec>> {
        let lua = self.lua.lock();
        let config_fn: Option<Function> = {
            let reg = self.features.lock();
            let entry = reg.filters.get(filter_idx).ok_or_else(|| {
                AutomationError::FilterNotFound(format!("filter index {filter_idx}"))
            })?;
            match &entry.config_key {
                Some(key) => Some(lua.registry_value::<Function>(key)?),
                None => None,
            }
        };

        let Some(func) = config_fn else {
            return Ok(None);
        };

        let _host_guard = HostSwapGuard::new(&self.host_slot, host);
        self.reset_run_state(&lua, false)?;

        let shared = Arc::new(Mutex::new(file.clone()));
        let subsobj = LuaAssFile::new(Arc::clone(&shared), false, false);
        subsobj.install_aegisub_hooks(&lua)?;
        let subs_ud = lua.create_userdata(subsobj.clone())?;
        let stored_tbl = config_map_to_lua(&lua, stored_config)?;

        let res = func.call::<Value>((subs_ud, stored_tbl));
        subsobj.processing_complete();

        let tbl_val = res?;
        let Value::Table(controls_tbl) = tbl_val else {
            return Ok(None);
        };
        let spec = parse_dialog_spec(&controls_tbl, &Value::Nil, &Value::Nil, false)?;
        Ok(Some(spec))
    }

    /// Execute a registered export filter against `file`.
    ///
    /// Returns `Ok(true)` if the filter ran to completion, or `Ok(false)` if it called
    /// `aegisub.cancel()` (in which case `file` is rolled back).
    pub fn run_filter(
        &self,
        filter_idx: usize,
        file: &mut AssFile,
        config_values: &HashMap<String, ConfigValue>,
        host: Arc<dyn AutomationHost>,
    ) -> Result<bool> {
        let lua = self.lua.lock();
        let run_fn: Function = {
            let reg = self.features.lock();
            let entry = reg.filters.get(filter_idx).ok_or_else(|| {
                AutomationError::FilterNotFound(format!("filter index {filter_idx}"))
            })?;
            lua.registry_value::<Function>(&entry.run_key)?
        };

        let _host_guard = HostSwapGuard::new(&self.host_slot, host);
        self.reset_run_state(&lua, false)?;

        let shared = Arc::new(Mutex::new(file.clone()));
        let subsobj = LuaAssFile::new(Arc::clone(&shared), true, false);
        subsobj.install_aegisub_hooks(&lua)?;
        let subs_ud = lua.create_userdata(subsobj.clone())?;
        let cfg_tbl = config_map_to_lua(&lua, config_values)?;

        let call_res = run_fn.call::<()>((subs_ud, cfg_tbl));
        let was_cancelled = self.run_state.lock().cancelled.load(Ordering::SeqCst);

        match call_res {
            Err(err) => {
                subsobj.cancel();
                if was_cancelled {
                    Ok(false)
                } else {
                    Err(AutomationError::Lua(err))
                }
            }
            Ok(()) => {
                if was_cancelled {
                    subsobj.cancel();
                    return Ok(false);
                }
                subsobj.processing_complete();
                *file = std::mem::take(&mut *shared.lock());
                Ok(true)
            }
        }
    }

    fn reset_run_state(&self, lua: &Lua, allow_dialogs: bool) -> LuaResult<()> {
        {
            let mut rs = self.run_state.lock();
            rs.cancelled.store(false, Ordering::SeqCst);
            rs.logs.clear();
        }
        let aegisub: Table = lua.globals().get("aegisub")?;
        if allow_dialogs {
            install_dialog_table(lua, &aegisub, Arc::clone(&self.host_slot))?;
        } else {
            aegisub.set("dialog", Value::Nil)?;
        }
        Ok(())
    }
}

struct HostSwapGuard {
    slot: Arc<Mutex<Arc<dyn AutomationHost>>>,
    prev: Arc<dyn AutomationHost>,
}

impl HostSwapGuard {
    fn new(slot: &Arc<Mutex<Arc<dyn AutomationHost>>>, new_host: Arc<dyn AutomationHost>) -> Self {
        let mut guard = slot.lock();
        let prev = std::mem::replace(&mut *guard, new_host);
        Self {
            slot: Arc::clone(slot),
            prev,
        }
    }
}

impl Drop for HostSwapGuard {
    fn drop(&mut self) {
        let mut guard = self.slot.lock();
        *guard = Arc::clone(&self.prev);
    }
}

fn strip_utf8_bom(s: &str) -> &str {
    s.strip_prefix('\u{FEFF}').unwrap_or(s)
}

fn get_global_string(lua: &Lua, name: &str) -> Option<String> {
    lua.globals()
        .get::<Value>(name)
        .ok()
        .and_then(|v| value_to_lua_string(&v))
}

fn execute_include(
    lua: &Lua,
    filename: &str,
    script_dir: Option<&Path>,
    include_paths: &[PathBuf],
) -> LuaResult<MultiValue> {
    let has_sep = filename.contains('/') || filename.contains('\\');

    // 1. Check filesystem first
    let found_path: Option<PathBuf> = if has_sep {
        let candidate = if Path::new(filename).is_absolute() {
            PathBuf::from(filename)
        } else if let Some(dir) = script_dir {
            dir.join(filename)
        } else {
            PathBuf::from(filename)
        };
        if candidate.is_file() {
            Some(candidate)
        } else {
            None
        }
    } else {
        let mut found = None;
        if let Some(dir) = script_dir {
            let p = dir.join(filename);
            if p.is_file() {
                found = Some(p);
            }
        }
        if found.is_none() {
            for dir in include_paths {
                let p = dir.join(filename);
                if p.is_file() {
                    found = Some(p);
                    break;
                }
            }
        }
        found
    };

    let is_moon = found_path
        .as_deref()
        .map(is_moonscript_path)
        .unwrap_or_else(|| is_moonscript_path(Path::new(filename)));

    let (source, chunk_name) = if let Some(path) = found_path {
        let content = fs::read_to_string(&path).map_err(|e| {
            LuaError::RuntimeError(format!("Error loading Lua include \"{filename}\":\n{e}"))
        })?;
        (content, format!("@{}", path.to_string_lossy()))
    } else if let Some(embedded) = bundled_include(filename) {
        (embedded.to_string(), format!("@<bundled>/{filename}"))
    } else {
        return Err(LuaError::RuntimeError(format!(
            "Lua include not found: {filename}"
        )));
    };

    let clean = strip_utf8_bom(&source);
    let lua_source: std::borrow::Cow<'_, str> = if is_moon {
        let compiled =
            compile_moonscript_to_lua(clean).map_err(|e| LuaError::RuntimeError(e.to_string()))?;
        std::borrow::Cow::Owned(compiled)
    } else {
        std::borrow::Cow::Borrowed(clean)
    };
    let func = lua
        .load(lua_source.as_ref())
        .set_name(chunk_name.as_str())
        .into_function()?;
    func.call::<MultiValue>(())
}

fn install_aegisub_table(
    lua: &Lua,
    script_stem: &str,
    host_slot: Arc<Mutex<Arc<dyn AutomationHost>>>,
    run_state: Arc<Mutex<RunState>>,
    features: Arc<Mutex<FeatureRegistry>>,
) -> LuaResult<()> {
    let aegisub = lua.create_table()?;

    // aegisub.lua_automation_version = 4
    aegisub.set("lua_automation_version", 4)?;

    // aegisub.version = { string = "3.5.1", major = 3, minor = 5, patch = 1 }
    let ver = lua.create_table_with_capacity(0, 4)?;
    ver.set("string", "3.5.1")?;
    ver.set("major", 3)?;
    ver.set("minor", 5)?;
    ver.set("patch", 1)?;
    aegisub.set("version", ver)?;

    // aegisub.register_macro(name, description, run_fn, [validate_fn], [is_active_fn])
    {
        let reg_features = Arc::clone(&features);
        let stem = script_stem.to_string();
        aegisub.set(
            "register_macro",
            lua.create_function(move |lua, args: Variadic<Value>| {
                let name = args
                    .first()
                    .and_then(value_to_lua_string)
                    .ok_or_else(|| {
                        LuaError::RuntimeError("Macro name must be a string".to_string())
                    })?;
                let description = args
                    .get(1)
                    .and_then(value_to_lua_string)
                    .unwrap_or_default();
                let Some(Value::Function(run_fn)) = args.get(2) else {
                    return Err(LuaError::RuntimeError(
                        "The macro processing function must be a function".to_string(),
                    ));
                };
                let validate_key = match args.get(3) {
                    Some(Value::Function(f)) => Some(lua.create_registry_value(f.clone())?),
                    _ => None,
                };
                let is_active_key = match args.get(4) {
                    Some(Value::Function(f)) => Some(lua.create_registry_value(f.clone())?),
                    _ => None,
                };
                let run_key = lua.create_registry_value(run_fn.clone())?;
                let command_name = format!("automation/lua/{stem}/{name}");

                let mut reg = reg_features.lock();
                if reg.macros.iter().any(|m| m.feature.command_name == command_name) {
                    return Err(LuaError::RuntimeError(format!(
                        "A macro named '{name}' is already defined in script '{stem}'"
                    )));
                }
                reg.macros.push(RegisteredMacro {
                    feature: MacroFeature {
                        name,
                        description,
                        has_validation: validate_key.is_some(),
                        has_is_active: is_active_key.is_some(),
                        command_name,
                    },
                    run_key,
                    validate_key,
                    is_active_key,
                });
                Ok(())
            })?,
        )?;
    }

    // aegisub.register_filter(name, description, priority, run_fn, [config_fn])
    {
        let reg_features = Arc::clone(&features);
        aegisub.set(
            "register_filter",
            lua.create_function(move |lua, args: Variadic<Value>| {
                let name = args
                    .first()
                    .and_then(value_to_lua_string)
                    .ok_or_else(|| {
                        LuaError::RuntimeError("Filter name must be a string".to_string())
                    })?;
                let description = args
                    .get(1)
                    .and_then(value_to_lua_string)
                    .unwrap_or_default();
                let priority = args.get(2).and_then(value_to_i64).unwrap_or(0) as i32;
                let Some(Value::Function(run_fn)) = args.get(3) else {
                    return Err(LuaError::RuntimeError(
                        "The filter processing function must be a function".to_string(),
                    ));
                };
                let config_key = match args.get(4) {
                    Some(Value::Function(f)) => Some(lua.create_registry_value(f.clone())?),
                    _ => None,
                };
                let run_key = lua.create_registry_value(run_fn.clone())?;

                reg_features.lock().filters.push(RegisteredFilter {
                    feature: FilterFeature {
                        name,
                        description,
                        priority,
                        has_config_dialog: config_key.is_some(),
                    },
                    run_key,
                    config_key,
                });
                Ok(())
            })?,
        )?;
    }

    // aegisub.text_extents(style, text) -> width, height, descent, extlead
    {
        let slot = Arc::clone(&host_slot);
        aegisub.set(
            "text_extents",
            lua.create_function(move |_, (style_tbl, text): (Table, String)| {
                let style = lua_to_style(&style_tbl)?;
                let host = Arc::clone(&slot.lock());
                let ext = host.text_extents(&style, &text).map_err(|e| {
                    LuaError::RuntimeError(format!(
                        "Some internal error occurred calculating text_extents: {e}"
                    ))
                })?;
                Ok((ext.width, ext.height, ext.descent, ext.extlead))
            })?,
        )?;
    }

    // aegisub.frame_from_ms(ms)
    {
        let slot = Arc::clone(&host_slot);
        aegisub.set(
            "frame_from_ms",
            lua.create_function(move |_, ms: Value| {
                let ms_int = value_to_i64(&ms).unwrap_or(0) as i32;
                let host = Arc::clone(&slot.lock());
                Ok(host.frame_from_ms(ms_int))
            })?,
        )?;
    }

    // aegisub.ms_from_frame(frame)
    {
        let slot = Arc::clone(&host_slot);
        aegisub.set(
            "ms_from_frame",
            lua.create_function(move |_, frame: Value| {
                let f_int = value_to_i64(&frame).unwrap_or(0) as i32;
                let host = Arc::clone(&slot.lock());
                Ok(host.ms_from_frame(f_int))
            })?,
        )?;
    }

    // aegisub.video_size() -> w, h, ar, ar_type | nil
    {
        let slot = Arc::clone(&host_slot);
        aegisub.set(
            "video_size",
            lua.create_function(move |_, ()| {
                let host = Arc::clone(&slot.lock());
                match host.video_size() {
                    Some(vs) => Ok(MultiValue::from_iter([
                        Value::Integer(vs.width as i64),
                        Value::Integer(vs.height as i64),
                        Value::Number(vs.aspect_ratio),
                        Value::Integer(vs.aspect_ratio_type as i64),
                    ])),
                    None => Ok(MultiValue::from_iter([Value::Nil])),
                }
            })?,
        )?;
    }

    // aegisub.keyframes() -> { f1, f2, ... } | nil
    {
        let slot = Arc::clone(&host_slot);
        aegisub.set(
            "keyframes",
            lua.create_function(move |lua, ()| {
                let host = Arc::clone(&slot.lock());
                match host.keyframes() {
                    Some(kfs) => {
                        let tbl = lua.create_table_with_capacity(kfs.len(), 0)?;
                        for (i, kf) in kfs.into_iter().enumerate() {
                            tbl.raw_set((i + 1) as i64, kf)?;
                        }
                        Ok(Value::Table(tbl))
                    }
                    None => Ok(Value::Nil),
                }
            })?,
        )?;
    }

    // aegisub.decode_path(path)
    {
        let slot = Arc::clone(&host_slot);
        aegisub.set(
            "decode_path",
            lua.create_function(move |_, path: String| {
                let host = Arc::clone(&slot.lock());
                Ok(host.decode_path(&path))
            })?,
        )?;
    }

    // aegisub.cancel()
    {
        let rs = Arc::clone(&run_state);
        aegisub.set(
            "cancel",
            lua.create_function(move |_, ()| -> LuaResult<()> {
                rs.lock().cancelled.store(true, Ordering::SeqCst);
                Err(LuaError::RuntimeError("Script cancelled".to_string()))
            })?,
        )?;
    }

    // aegisub.file_name()
    {
        let slot = Arc::clone(&host_slot);
        aegisub.set(
            "file_name",
            lua.create_function(move |_, ()| {
                let host = Arc::clone(&slot.lock());
                Ok(host.file_name())
            })?,
        )?;
    }

    // aegisub.gettext(str)
    {
        let slot = Arc::clone(&host_slot);
        aegisub.set(
            "gettext",
            lua.create_function(move |_, s: String| {
                let host = Arc::clone(&slot.lock());
                Ok(host.gettext(&s))
            })?,
        )?;
    }

    // aegisub.project_properties()
    {
        let slot = Arc::clone(&host_slot);
        aegisub.set(
            "project_properties",
            lua.create_function(move |lua, ()| {
                let host = Arc::clone(&slot.lock());
                let Some(props) = host.project_properties() else {
                    return Ok(Value::Nil);
                };
                let tbl = lua.create_table_with_capacity(0, 14)?;
                tbl.set("automation_scripts", props.automation_scripts)?;
                tbl.set("export_filters", props.export_filters)?;
                tbl.set("export_encoding", props.export_encoding)?;
                tbl.set("style_storage", props.style_storage)?;
                tbl.set("video_zoom", props.video_zoom)?;
                tbl.set("ar_value", props.ar_value)?;
                tbl.set("scroll_position", props.scroll_position)?;
                tbl.set("active_row", props.active_row)?;
                tbl.set("ar_mode", props.ar_mode)?;
                tbl.set("video_position", props.video_position)?;
                tbl.set(
                    "audio_file",
                    host.make_absolute_path(&props.audio_file, "?script"),
                )?;
                tbl.set(
                    "video_file",
                    host.make_absolute_path(&props.video_file, "?script"),
                )?;
                tbl.set(
                    "timecodes_file",
                    host.make_absolute_path(&props.timecodes_file, "?script"),
                )?;
                tbl.set(
                    "keyframes_file",
                    host.make_absolute_path(&props.keyframes_file, "?script"),
                )?;
                Ok(Value::Table(tbl))
            })?,
        )?;
    }

    // aegisub.get_audio_selection() -> start_ms, end_ms | nil
    {
        let slot = Arc::clone(&host_slot);
        aegisub.set(
            "get_audio_selection",
            lua.create_function(move |_, ()| {
                let host = Arc::clone(&slot.lock());
                match host.audio_selection() {
                    Some((start, end)) => Ok(MultiValue::from_iter([
                        Value::Integer(start as i64),
                        Value::Integer(end as i64),
                    ])),
                    None => Ok(MultiValue::from_iter([Value::Nil])),
                }
            })?,
        )?;
    }

    // aegisub.set_status_text(text)
    {
        let slot = Arc::clone(&host_slot);
        aegisub.set(
            "set_status_text",
            lua.create_function(move |_, text: String| {
                let host = Arc::clone(&slot.lock());
                host.status_text(&text);
                Ok(())
            })?,
        )?;
    }

    // aegisub.parse_karaoke_data(line) (standalone default; also refreshed by LuaAssFile)
    aegisub.set(
        "parse_karaoke_data",
        lua.create_function(|lua, line: Table| parse_karaoke_data_lua(lua, &line))?,
    )?;

    // aegisub.set_undo_point(desc) (default outside active run)
    aegisub.set(
        "set_undo_point",
        lua.create_function(|_, _desc: Value| -> LuaResult<()> {
            Err(LuaError::RuntimeError(
                "Attempt to set an undo point in a context where it makes no sense to do so."
                    .to_string(),
            ))
        })?,
    )?;

    // aegisub.__raise_warning(msg)
    {
        let warn_features = Arc::clone(&features);
        aegisub.set(
            "__raise_warning",
            lua.create_function(move |_, msg: String| {
                warn!("Warning in Automation script: {msg}");
                warn_features.lock().warnings.push(msg);
                Ok(())
            })?,
        )?;
    }

    // aegisub.progress = { set, task, title, is_cancelled }
    {
        let progress = lua.create_table_with_capacity(0, 4)?;
        let slot1 = Arc::clone(&host_slot);
        progress.set(
            "set",
            lua.create_function(move |_, pct: Value| {
                let val = value_to_f64(&pct).unwrap_or(0.0);
                let host = Arc::clone(&slot1.lock());
                host.progress_callback(ProgressEvent::Progress(val));
                Ok(())
            })?,
        )?;
        let slot2 = Arc::clone(&host_slot);
        progress.set(
            "task",
            lua.create_function(move |_, msg: String| {
                let host = Arc::clone(&slot2.lock());
                host.progress_callback(ProgressEvent::Task(msg));
                Ok(())
            })?,
        )?;
        let slot3 = Arc::clone(&host_slot);
        progress.set(
            "title",
            lua.create_function(move |_, title: String| {
                let host = Arc::clone(&slot3.lock());
                host.progress_callback(ProgressEvent::Title(title));
                Ok(())
            })?,
        )?;
        let slot4 = Arc::clone(&host_slot);
        progress.set(
            "is_cancelled",
            lua.create_function(move |_, ()| {
                let host = Arc::clone(&slot4.lock());
                Ok(host.is_progress_cancelled())
            })?,
        )?;
        aegisub.set("progress", progress)?;
    }

    // aegisub.debug.out & aegisub.log
    {
        let slot = Arc::clone(&host_slot);
        let rs = Arc::clone(&run_state);
        let log_fn = lua.create_function(move |lua, args: Variadic<Value>| {
            if args.is_empty() {
                return Ok(());
            }
            let host = Arc::clone(&slot.lock());
            let mut slice: &[Value] = &args;
            if matches!(slice[0], Value::Integer(_) | Value::Number(_)) {
                let level = value_to_i64(&slice[0]).unwrap_or(0) as i32;
                if level > host.trace_level() {
                    return Ok(());
                }
                slice = &slice[1..];
            }
            if slice.is_empty() {
                return Ok(());
            }
            let formatted = if slice.len() > 1 {
                let string_tbl: Table = lua.globals().get("string")?;
                let fmt_fn: Function = string_tbl.get("format")?;
                let mv = MultiValue::from_iter(slice.iter().cloned());
                fmt_fn.call::<String>(mv)?
            } else {
                value_to_lua_string(&slice[0]).unwrap_or_default()
            };
            rs.lock().logs.push(formatted.clone());
            host.progress_callback(ProgressEvent::Log(formatted));
            Ok(())
        })?;

        let debug_tbl = lua.create_table_with_capacity(0, 1)?;
        debug_tbl.set("out", log_fn.clone())?;
        aegisub.set("debug", debug_tbl)?;
        aegisub.set("log", log_fn)?;
    }

    // aegisub.dialog = { display, open, save }
    install_dialog_table(lua, &aegisub, Arc::clone(&host_slot))?;

    lua.globals().set("aegisub", aegisub)?;
    Ok(())
}

fn install_dialog_table(
    lua: &Lua,
    aegisub: &Table,
    host_slot: Arc<Mutex<Arc<dyn AutomationHost>>>,
) -> LuaResult<()> {
    let dialog = lua.create_table_with_capacity(0, 3)?;

    let slot_disp = Arc::clone(&host_slot);
    dialog.set(
        "display",
        lua.create_function(move |lua, args: Variadic<Value>| {
            let Some(Value::Table(controls_tbl)) = args.first() else {
                return Err(LuaError::RuntimeError(
                    "Cannot create config dialog from something non-table".to_string(),
                ));
            };
            let buttons_val = args.get(1).cloned().unwrap_or(Value::Nil);
            let button_ids_val = args.get(2).cloned().unwrap_or(Value::Nil);
            let spec = parse_dialog_spec(controls_tbl, &buttons_val, &button_ids_val, true)?;
            let host = Arc::clone(&slot_disp.lock());
            let resp = host.display_dialog(&spec);
            dialog_response_to_lua(lua, &spec, &resp)
        })?,
    )?;

    let slot_open = Arc::clone(&host_slot);
    dialog.set(
        "open",
        lua.create_function(move |lua, args: Variadic<Value>| {
            let message = args
                .first()
                .and_then(value_to_lua_string)
                .ok_or_else(|| LuaError::RuntimeError("dialog.open requires message".into()))?;
            let dir = args.get(1).and_then(value_to_lua_string).unwrap_or_default();
            let file = args.get(2).and_then(value_to_lua_string).unwrap_or_default();
            let wildcard = args.get(3).and_then(value_to_lua_string).unwrap_or_default();
            let multiple = matches!(args.get(4), Some(Value::Boolean(true)));
            let must_exist = !matches!(args.get(5), Some(Value::Boolean(false)));

            let host = Arc::clone(&slot_open.lock());
            match host.open_dialog(&message, &dir, &file, &wildcard, multiple, must_exist) {
                None => Ok(Value::Nil),
                Some(paths) if multiple => {
                    let tbl = lua.create_table_with_capacity(paths.len(), 0)?;
                    for (i, p) in paths.into_iter().enumerate() {
                        tbl.raw_set((i + 1) as i64, p)?;
                    }
                    Ok(Value::Table(tbl))
                }
                Some(paths) => match paths.into_iter().next() {
                    Some(first) => Ok(Value::String(lua.create_string(&first)?)),
                    None => Ok(Value::Nil),
                },
            }
        })?,
    )?;

    let slot_save = Arc::clone(&host_slot);
    dialog.set(
        "save",
        lua.create_function(move |lua, args: Variadic<Value>| {
            let message = args
                .first()
                .and_then(value_to_lua_string)
                .ok_or_else(|| LuaError::RuntimeError("dialog.save requires message".into()))?;
            let dir = args.get(1).and_then(value_to_lua_string).unwrap_or_default();
            let file = args.get(2).and_then(value_to_lua_string).unwrap_or_default();
            let wildcard = args.get(3).and_then(value_to_lua_string).unwrap_or_default();
            let prompt_overwrite = !matches!(args.get(4), Some(Value::Boolean(true)));

            let host = Arc::clone(&slot_save.lock());
            match host.save_dialog(&message, &dir, &file, &wildcard, prompt_overwrite) {
                None => Ok(Value::Nil),
                Some(path) => Ok(Value::String(lua.create_string(&path)?)),
            }
        })?,
    )?;

    aegisub.set("dialog", dialog)?;
    Ok(())
}

/// Parse a Lua configuration dialog specification table into [`ConfigDialogSpec`].
pub fn parse_dialog_spec(
    controls_tbl: &Table,
    buttons_val: &Value,
    button_ids_val: &Value,
    use_buttons: bool,
) -> LuaResult<ConfigDialogSpec> {
    let mut controls = Vec::new();
    for entry_res in controls_tbl.sequence_values::<Value>() {
        let entry = entry_res?;
        let Value::Table(ctbl) = entry else {
            return Err(LuaError::RuntimeError(
                "bad control table entry".to_string(),
            ));
        };

        let class_str = opt_str_field(&ctbl, "class")?.to_ascii_lowercase();
        let name = opt_str_field(&ctbl, "name")?;
        let hint = opt_str_field(&ctbl, "hint")?;
        let x = opt_i64_field(&ctbl, "x", 0)? as i32;
        let y = opt_i64_field(&ctbl, "y", 0)? as i32;
        let width = opt_i64_field(&ctbl, "width", 1)? as i32;
        let height = opt_i64_field(&ctbl, "height", 1)? as i32;

        let kind = match class_str.as_str() {
            "label" => ConfigControlKind::Label {
                label: opt_str_field(&ctbl, "label")?,
            },
            "edit" => {
                let mut text = opt_str_field(&ctbl, "value")?;
                let explicit = opt_str_field(&ctbl, "text")?;
                if !explicit.is_empty() || has_string_field(&ctbl, "text")? {
                    text = explicit;
                }
                ConfigControlKind::Edit { text }
            }
            "textbox" => {
                let mut text = opt_str_field(&ctbl, "value")?;
                let explicit = opt_str_field(&ctbl, "text")?;
                if !explicit.is_empty() || has_string_field(&ctbl, "text")? {
                    text = explicit;
                }
                ConfigControlKind::Textbox { text }
            }
            "intedit" => {
                let value = opt_i64_field(&ctbl, "value", 0)?;
                let mut min = opt_i64_field(&ctbl, "min", i32::MIN as i64)?;
                let mut max = opt_i64_field(&ctbl, "max", i32::MAX as i64)?;
                if min >= max {
                    min = i32::MIN as i64;
                    max = i32::MAX as i64;
                }
                ConfigControlKind::IntEdit { value, min, max }
            }
            "floatedit" => {
                let value = opt_f64_field(&ctbl, "value", 0.0)?;
                let mut min = opt_f64_field(&ctbl, "min", -f64::MAX)?;
                let mut max = opt_f64_field(&ctbl, "max", f64::MAX)?;
                let step = opt_f64_field(&ctbl, "step", 0.0)?;
                if min >= max {
                    min = -f64::MAX;
                    max = f64::MAX;
                }
                if step != 0.0 {
                    if min == -f64::MAX {
                        min = 0.0;
                    }
                    if max == f64::MAX {
                        max = 100.0;
                    }
                }
                ConfigControlKind::FloatEdit {
                    value,
                    min,
                    max,
                    step,
                }
            }
            "dropdown" => {
                let value = opt_str_field(&ctbl, "value")?;
                let mut items = Vec::new();
                if let Value::Table(items_tbl) = ctbl.get::<Value>("items")? {
                    for item_res in items_tbl.sequence_values::<Value>() {
                        if let Value::String(s) = item_res? {
                            items.push(lua_string_to_rust(&s));
                        }
                    }
                }
                ConfigControlKind::Dropdown { items, value }
            }
            "checkbox" => ConfigControlKind::Checkbox {
                label: opt_str_field(&ctbl, "label")?,
                value: opt_bool_field(&ctbl, "value", false)?,
            },
            "color" => {
                let raw = opt_str_field(&ctbl, "value")?;
                let hex = Color::parse(&raw).unwrap_or_default().hex_formatted(false);
                ConfigControlKind::Color { value: hex }
            }
            "coloralpha" => {
                let raw = opt_str_field(&ctbl, "value")?;
                let hex = Color::parse(&raw).unwrap_or_default().hex_formatted(true);
                ConfigControlKind::ColorAlpha { value: hex }
            }
            "alpha" => {
                let mut text = opt_str_field(&ctbl, "value")?;
                let explicit = opt_str_field(&ctbl, "text")?;
                if !explicit.is_empty() || has_string_field(&ctbl, "text")? {
                    text = explicit;
                }
                ConfigControlKind::Alpha { value: text }
            }
            _ => {
                return Err(LuaError::RuntimeError(
                    "bad control table entry".to_string(),
                ));
            }
        };

        controls.push(ConfigDialogControl {
            x,
            y,
            width,
            height,
            name,
            hint,
            kind,
        });
    }

    let mut buttons = Vec::new();
    if use_buttons {
        if let Value::Table(btn_tbl) = buttons_val {
            for b_res in btn_tbl.sequence_values::<Value>() {
                let v = b_res?;
                let label = value_to_lua_string(&v).ok_or_else(|| {
                    LuaError::RuntimeError("Dialog button label must be a string".to_string())
                })?;
                buttons.push(DialogButton { id: None, label });
            }
        }
        if let Value::Table(ids_tbl) = button_ids_val {
            for pair in ids_tbl.pairs::<Value, Value>() {
                let (k, v) = pair?;
                let id_str = value_to_lua_string(&k).ok_or_else(|| {
                    LuaError::RuntimeError("Button id key must be a string".to_string())
                })?;
                let label = value_to_lua_string(&v).ok_or_else(|| {
                    LuaError::RuntimeError("Button id value must be a string".to_string())
                })?;
                let Some(btn) = buttons.iter_mut().find(|b| b.label == label) else {
                    return Err(LuaError::RuntimeError(format!(
                        "Invalid button for id {id_str}"
                    )));
                };
                btn.id = Some(id_str);
            }
        }
    }

    Ok(ConfigDialogSpec {
        controls,
        buttons,
        use_buttons,
    })
}

fn dialog_response_to_lua(
    lua: &Lua,
    spec: &ConfigDialogSpec,
    resp: &DialogResponse,
) -> LuaResult<MultiValue> {
    let results = lua.create_table_with_capacity(0, spec.controls.len())?;

    for control in &spec.controls {
        if control.name.is_empty() {
            continue;
        }
        if matches!(control.kind, ConfigControlKind::Label { .. }) {
            results.set(control.name.as_str(), Value::Nil)?;
            continue;
        }
        let val = resp
            .values
            .get(&control.name)
            .cloned()
            .unwrap_or_else(|| control.current_value());
        results.set(control.name.as_str(), config_value_to_lua(lua, &val)?)?;
    }

    // Include any extra keys provided by the host response
    for (k, v) in &resp.values {
        if !spec.controls.iter().any(|c| c.name == *k) {
            results.set(k.as_str(), config_value_to_lua(lua, v)?)?;
        }
    }

    if spec.use_buttons {
        let btn_val = match &resp.button {
            None => Value::Boolean(false),
            Some(label) => Value::String(lua.create_string(label)?),
        };
        Ok(MultiValue::from_iter([btn_val, Value::Table(results)]))
    } else {
        Ok(MultiValue::from_iter([Value::Table(results)]))
    }
}

fn config_value_to_lua(lua: &Lua, val: &ConfigValue) -> LuaResult<Value> {
    match val {
        ConfigValue::String(s) => Ok(Value::String(lua.create_string(s)?)),
        ConfigValue::Int(i) => Ok(Value::Integer(*i)),
        ConfigValue::Float(f) => Ok(Value::Number(*f)),
        ConfigValue::Bool(b) => Ok(Value::Boolean(*b)),
        ConfigValue::Nil => Ok(Value::Nil),
    }
}

fn config_map_to_lua(lua: &Lua, map: &HashMap<String, ConfigValue>) -> LuaResult<Table> {
    let tbl = lua.create_table_with_capacity(0, map.len())?;
    for (k, v) in map {
        tbl.set(k.as_str(), config_value_to_lua(lua, v)?)?;
    }
    Ok(tbl)
}

fn build_selection_args(
    lua: &Lua,
    file: &AssFile,
    selected_rows: &[usize],
    active_row: Option<usize>,
    nil_if_none: bool,
) -> LuaResult<(Table, Value)> {
    let offset = file.info.len() + file.styles.len() + 1;
    let sel_tbl = lua.create_table_with_capacity(selected_rows.len(), 0)?;
    for (i, &row) in selected_rows.iter().enumerate() {
        sel_tbl.raw_set((i + 1) as i64, (row + offset) as i64)?;
    }
    let active_val = match active_row {
        Some(row) => Value::Integer((row + offset) as i64),
        None if nil_if_none => Value::Nil,
        None => Value::Integer(0),
    };
    Ok((sel_tbl, active_val))
}

fn opt_str_field(tbl: &Table, key: &str) -> LuaResult<String> {
    match tbl.get::<Value>(key)? {
        Value::String(s) => Ok(lua_string_to_rust(&s)),
        Value::Integer(i) => Ok(i.to_string()),
        Value::Number(n) => Ok(format!("{n}")),
        _ => Ok(String::new()),
    }
}

fn has_string_field(tbl: &Table, key: &str) -> LuaResult<bool> {
    Ok(matches!(
        tbl.get::<Value>(key)?,
        Value::String(_) | Value::Integer(_) | Value::Number(_)
    ))
}

fn opt_i64_field(tbl: &Table, key: &str, default: i64) -> LuaResult<i64> {
    let v: Value = tbl.get(key)?;
    Ok(value_to_i64(&v).unwrap_or(default))
}

fn opt_f64_field(tbl: &Table, key: &str, default: f64) -> LuaResult<f64> {
    let v: Value = tbl.get(key)?;
    Ok(value_to_f64(&v).unwrap_or(default))
}

fn opt_bool_field(tbl: &Table, key: &str, default: bool) -> LuaResult<bool> {
    match tbl.get::<Value>(key)? {
        Value::Boolean(b) => Ok(b),
        _ => Ok(default),
    }
}
