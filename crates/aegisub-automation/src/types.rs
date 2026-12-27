//! Core types, configuration dialog model, error definitions, and host trait
//! for Aegisub Automation 4 (Lua).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use aegisub_ass::{AssStyle, ProjectProperties};
use aegisub_core::color::Color;
use aegisub_core::path::PathManager;
use aegisub_core::string_codec::{inline_string_decode, inline_string_encode};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Unified error type for `aegisub-automation`.
#[derive(Debug, Error)]
pub enum AutomationError {
    #[error("Lua error: {0}")]
    Lua(#[from] mlua::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Script load error: {0}")]
    ScriptLoad(String),

    #[error("Macro not found: {0}")]
    MacroNotFound(String),

    #[error("Export filter not found: {0}")]
    FilterNotFound(String),

    #[error("Script execution cancelled")]
    Cancelled,

    #[error("Attempt to modify subtitles in read-only feature context")]
    ReadOnly,

    #[error("Invalid argument: {0}")]
    InvalidArgument(String),

    #[error("Duplicate macro name: {0}")]
    DuplicateMacro(String),
}

/// Convenience `Result` alias using [`AutomationError`].
pub type Result<T> = std::result::Result<T, AutomationError>;

/// Metadata and load status of an Automation 4 script.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptInfo {
    pub name: String,
    pub description: String,
    pub author: String,
    pub version: String,
    pub filename: PathBuf,
    pub loaded: bool,
    pub error: Option<String>,
}

/// Metadata for a registered Automation 4 macro.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacroFeature {
    pub name: String,
    pub description: String,
    pub has_validation: bool,
    pub has_is_active: bool,
    /// Upstream command identifier: `automation/lua/<stem>/<name>`.
    pub command_name: String,
}

/// Metadata for a registered Automation 4 export filter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilterFeature {
    pub name: String,
    pub description: String,
    pub priority: i32,
    pub has_config_dialog: bool,
}

/// All 10 Automation 4 configuration dialog control classes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ConfigControlKind {
    Label {
        label: String,
    },
    Edit {
        text: String,
    },
    Textbox {
        text: String,
    },
    IntEdit {
        value: i64,
        min: i64,
        max: i64,
    },
    FloatEdit {
        value: f64,
        min: f64,
        max: f64,
        step: f64,
    },
    Dropdown {
        items: Vec<String>,
        value: String,
    },
    Checkbox {
        label: String,
        value: bool,
    },
    Color {
        value: String,
    },
    ColorAlpha {
        value: String,
    },
    Alpha {
        value: String,
    },
}

/// A single control in an Automation 4 configuration dialog (`aegisub.dialog.display` or filter config).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConfigDialogControl {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub name: String,
    pub hint: String,
    pub kind: ConfigControlKind,
}

impl ConfigDialogControl {
    /// Upstream Lua class name string for this control.
    pub fn class_name(&self) -> &'static str {
        match &self.kind {
            ConfigControlKind::Label { .. } => "label",
            ConfigControlKind::Edit { .. } => "edit",
            ConfigControlKind::Textbox { .. } => "textbox",
            ConfigControlKind::IntEdit { .. } => "intedit",
            ConfigControlKind::FloatEdit { .. } => "floatedit",
            ConfigControlKind::Dropdown { .. } => "dropdown",
            ConfigControlKind::Checkbox { .. } => "checkbox",
            ConfigControlKind::Color { .. } => "color",
            ConfigControlKind::ColorAlpha { .. } => "coloralpha",
            ConfigControlKind::Alpha { .. } => "alpha",
        }
    }

    /// Whether this control produces a serializable value (all except `Label`).
    pub fn can_serialize(&self) -> bool {
        !matches!(self.kind, ConfigControlKind::Label { .. })
    }

    /// Serialize this control's value matching upstream `LuaDialogControl::SerialiseValue`.
    pub fn serialize_value(&self) -> Option<String> {
        match &self.kind {
            ConfigControlKind::Label { .. } => None,
            ConfigControlKind::Edit { text }
            | ConfigControlKind::Textbox { text }
            | ConfigControlKind::Alpha { value: text } => Some(inline_string_encode(text)),
            ConfigControlKind::Dropdown { value, .. } => Some(inline_string_encode(value)),
            ConfigControlKind::IntEdit { value, .. } => Some(value.to_string()),
            ConfigControlKind::FloatEdit { value, .. } => Some(value.to_string()),
            ConfigControlKind::Checkbox { value, .. } => {
                Some(if *value { "1" } else { "0" }.to_string())
            }
            ConfigControlKind::Color { value } => {
                let c = Color::parse(value).unwrap_or_default();
                Some(inline_string_encode(&c.hex_formatted(false)))
            }
            ConfigControlKind::ColorAlpha { value } => {
                let c = Color::parse(value).unwrap_or_default();
                Some(inline_string_encode(&c.hex_formatted(true)))
            }
        }
    }

    /// Deserialize a value into this control matching upstream `LuaDialogControl::UnserialiseValue`.
    pub fn deserialize_value(&mut self, serialized: &str) {
        match &mut self.kind {
            ConfigControlKind::Label { .. } => {}
            ConfigControlKind::Edit { text }
            | ConfigControlKind::Textbox { text }
            | ConfigControlKind::Alpha { value: text } => {
                *text = inline_string_decode(serialized);
            }
            ConfigControlKind::Dropdown { value, .. } => {
                *value = inline_string_decode(serialized);
            }
            ConfigControlKind::IntEdit { value, .. } => {
                *value = parse_c_int(serialized);
            }
            ConfigControlKind::FloatEdit { value, .. } => {
                *value = serialized.trim().parse::<f64>().unwrap_or(0.0);
            }
            ConfigControlKind::Checkbox { value, .. } => {
                *value = serialized != "0";
            }
            ConfigControlKind::Color { value } => {
                let decoded = inline_string_decode(serialized);
                let c = Color::parse(&decoded).unwrap_or_default();
                *value = c.hex_formatted(false);
            }
            ConfigControlKind::ColorAlpha { value } => {
                let decoded = inline_string_decode(serialized);
                let c = Color::parse(&decoded).unwrap_or_default();
                *value = c.hex_formatted(true);
            }
        }
    }

    /// Extract this control's current value as a [`ConfigValue`] for returning to Lua.
    pub fn current_value(&self) -> ConfigValue {
        match &self.kind {
            ConfigControlKind::Label { .. } => ConfigValue::Nil,
            ConfigControlKind::Edit { text }
            | ConfigControlKind::Textbox { text }
            | ConfigControlKind::Alpha { value: text } => ConfigValue::String(text.clone()),
            ConfigControlKind::Dropdown { value, .. } => ConfigValue::String(value.clone()),
            ConfigControlKind::IntEdit { value, .. } => ConfigValue::Int(*value),
            ConfigControlKind::FloatEdit { value, .. } => ConfigValue::Float(*value),
            ConfigControlKind::Checkbox { value, .. } => ConfigValue::Bool(*value),
            ConfigControlKind::Color { value } => {
                let c = Color::parse(value).unwrap_or_default();
                ConfigValue::String(c.hex_formatted(false))
            }
            ConfigControlKind::ColorAlpha { value } => {
                let c = Color::parse(value).unwrap_or_default();
                ConfigValue::String(c.hex_formatted(true))
            }
        }
    }
}

/// Serialize a list of controls into `"name1:value1|name2:value2|..."` using
/// `inline_string_encode`, matching upstream `LuaDialog::Serialise`.
pub fn serialize_config(controls: &[ConfigDialogControl]) -> String {
    let mut res = String::new();
    for control in controls {
        if let Some(val) = control.serialize_value() {
            if !res.is_empty() {
                res.push('|');
            }
            res.push_str(&inline_string_encode(&control.name));
            res.push(':');
            res.push_str(&val);
        }
    }
    res
}

/// Deserialize a `"name1:value1|name2:value2|..."` string back into matching controls,
/// matching upstream `LuaDialog::Unserialise`.
pub fn deserialize_config(controls: &mut [ConfigDialogControl], serialized: &str) {
    if serialized.is_empty() {
        return;
    }
    for tok in serialized.split('|') {
        let Some((enc_name, val)) = tok.split_once(':') else {
            continue;
        };
        let name = inline_string_decode(enc_name);
        for control in controls.iter_mut() {
            if control.name == name && control.can_serialize() {
                control.deserialize_value(val);
            }
        }
    }
}

/// Typed value returned from an Automation 4 configuration dialog control.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ConfigValue {
    String(String),
    Int(i64),
    Float(f64),
    Bool(bool),
    Nil,
}

/// A button entry in an Automation 4 dialog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DialogButton {
    /// Optional standard button role (`"ok"`, `"yes"`, `"save"`, `"apply"`, `"close"`,
    /// `"no"`, `"cancel"`, `"help"`, `"context_help"`).
    pub id: Option<String>,
    /// Display label returned to Lua when pressed.
    pub label: String,
}

/// Complete specification of an Automation 4 configuration dialog.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConfigDialogSpec {
    pub controls: Vec<ConfigDialogControl>,
    pub buttons: Vec<DialogButton>,
    pub use_buttons: bool,
}

impl ConfigDialogSpec {
    /// Produce a [`DialogResponse`] containing every control's current/default value and
    /// selecting the first non-cancel button (or `""` if default OK/Cancel buttons apply).
    pub fn default_response(&self) -> DialogResponse {
        let mut values = HashMap::with_capacity(self.controls.len());
        for c in &self.controls {
            if !c.name.is_empty() {
                values.insert(c.name.clone(), c.current_value());
            }
        }
        let button = if !self.use_buttons {
            Some(String::new())
        } else if self.buttons.is_empty() {
            Some(String::new())
        } else {
            self.buttons
                .iter()
                .find(|b| b.id.as_deref() != Some("cancel"))
                .map(|b| b.label.clone())
        };
        DialogResponse { button, values }
    }
}

/// User response from displaying a [`ConfigDialogSpec`].
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct DialogResponse {
    /// Label of the button pressed, or `None` if cancelled (returns `false` to Lua).
    pub button: Option<String>,
    /// Map of control `name` -> value.
    pub values: HashMap<String, ConfigValue>,
}

/// Progress/logging events emitted by running Automation 4 scripts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ProgressEvent {
    Progress(f64),
    Task(String),
    Title(String),
    Log(String),
}

/// Text bounding metrics returned by `aegisub.text_extents(style, text)`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TextExtents {
    pub width: f64,
    pub height: f64,
    pub descent: f64,
    pub extlead: f64,
}

/// Video geometry returned by `aegisub.video_size()`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct VideoSize {
    pub width: i32,
    pub height: i32,
    pub aspect_ratio: f64,
    pub aspect_ratio_type: i32,
}

/// Result of executing a Lua macro against an [`aegisub_ass::AssFile`].
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacroRunResult {
    /// `true` if the macro aborted via `aegisub.cancel()` (file was rolled back).
    pub cancelled: bool,
    /// Optional new selected dialogue rows (0-based indices into `AssFile::events`).
    pub selected_rows: Option<Vec<usize>>,
    /// Optional new active dialogue row (0-based index into `AssFile::events`).
    pub active_row: Option<usize>,
    /// Undo point descriptions recorded by `aegisub.set_undo_point`.
    pub undo_points: Vec<String>,
    /// Bitmask of `aegisub_ass::CommitType` changes applied.
    pub commit_bits: u32,
    /// Messages emitted via `aegisub.log` / `aegisub.debug.out`.
    pub logs: Vec<String>,
}

/// Host environment callbacks supplied to Automation 4 scripts by the GUI (`aegisub-app`),
/// CLI (`aegisub-cli`), or headless unit tests.
pub trait AutomationHost: Send + Sync {
    /// Return `(width, height, aspect_ratio, aspect_ratio_type)` if video is loaded.
    fn video_size(&self) -> Option<VideoSize> {
        None
    }

    /// Return loaded video keyframes (frame indices), or `None` if unavailable.
    fn keyframes(&self) -> Option<Vec<i32>> {
        None
    }

    /// Convert milliseconds to frame index using loaded timecodes/VFR.
    fn frame_from_ms(&self, _ms: i32) -> Option<i32> {
        None
    }

    /// Convert frame index to milliseconds using loaded timecodes/VFR.
    fn ms_from_frame(&self, _frame: i32) -> Option<i32> {
        None
    }

    /// Measure text extents for `text` rendered with `style`.
    ///
    /// Default implementation provides a deterministic font-metric approximation suitable
    /// for headless CLI & unit tests; GUI hosts may override with `ab_glyph`/`fontdb`.
    fn text_extents(&self, style: &AssStyle, text: &str) -> Result<TextExtents> {
        let fontsize = style.fontsize.max(1.0);
        let scale_x = style.scalex / 100.0;
        let scale_y = style.scaley / 100.0;
        let char_count = text.chars().count();
        let mut advance = 0.0f64;
        for ch in text.chars() {
            // Wide CJK glyphs approximate 1.0 em; Latin/ASCII approximate 0.55 em.
            let em_ratio = if ch.is_ascii() { 0.55 } else { 1.0 };
            advance += fontsize * em_ratio * scale_x;
        }
        if char_count > 1 {
            advance += (char_count as f64 - 1.0) * style.spacing * scale_x;
        }
        let height = fontsize * scale_y;
        let descent = height * 0.2;
        let extlead = height * 0.05;
        Ok(TextExtents {
            width: advance,
            height,
            descent,
            extlead,
        })
    }

    /// Decode an Aegisub `?`-prefixed path token (e.g. `?data/...`, `?user/...`, `?script/...`).
    fn decode_path(&self, path: &str) -> String {
        path.to_string()
    }

    /// Resolve `path` relative to `base_token` (used by `aegisub.project_properties()`).
    fn make_absolute_path(&self, path: &str, _base_token: &str) -> String {
        path.to_string()
    }

    /// Return the current subtitle file's base filename (e.g. `"ep01.ass"`), if any.
    fn file_name(&self) -> Option<String> {
        None
    }

    /// Read UTF-8 text from the clipboard.
    fn clipboard_get(&self) -> Option<String> {
        None
    }

    /// Write UTF-8 text to the clipboard. Returns `true` on success.
    fn clipboard_set(&self, _text: &str) -> bool {
        false
    }

    /// Display a modal configuration dialog and return the user's button choice & field values.
    fn display_dialog(&self, spec: &ConfigDialogSpec) -> DialogResponse {
        spec.default_response()
    }

    /// Display a file-open dialog. Returns `None` if cancelled or `Some(paths)`.
    fn open_dialog(
        &self,
        _message: &str,
        _dir: &str,
        _file: &str,
        _wildcard: &str,
        _multiple: bool,
        _must_exist: bool,
    ) -> Option<Vec<String>> {
        None
    }

    /// Display a file-save dialog. Returns `None` if cancelled or `Some(path)`.
    fn save_dialog(
        &self,
        _message: &str,
        _dir: &str,
        _file: &str,
        _wildcard: &str,
        _prompt_overwrite: bool,
    ) -> Option<String> {
        None
    }

    /// Receive progress/task/title/log events during script execution.
    fn progress_callback(&self, _event: ProgressEvent) {}

    /// Return `true` if the user requested cancellation of the running script.
    fn is_progress_cancelled(&self) -> bool {
        false
    }

    /// Current trace/debug log level (default `3`, matching upstream Aegisub).
    fn trace_level(&self) -> i32 {
        3
    }

    /// Update the main window status bar text (`aegisub.set_status_text`).
    fn status_text(&self, _text: &str) {}

    /// Return the active audio selection range `(start_ms, end_ms)`, if any.
    fn audio_selection(&self) -> Option<(i32, i32)> {
        None
    }

    /// Return the active project's `[Aegisub Project Garbage]` properties, if any.
    fn project_properties(&self) -> Option<ProjectProperties> {
        None
    }

    /// Translate a message string (`aegisub.gettext`).
    fn gettext(&self, msgid: &str) -> String {
        aegisub_i18n::tr(msgid)
    }
}

/// Sensible headless [`AutomationHost`] implementation for CLI execution and unit tests.
pub struct DefaultAutomationHost {
    pub path_manager: Mutex<PathManager>,
    pub clipboard: Mutex<Option<String>>,
    pub progress_events: Mutex<Vec<ProgressEvent>>,
    pub status_messages: Mutex<Vec<String>>,
    pub cancelled: AtomicBool,
    pub trace_level_val: i32,
    pub video_size_val: Option<VideoSize>,
    pub keyframes_val: Option<Vec<i32>>,
    pub fps: Option<f64>,
    pub file_name_val: Option<String>,
    pub audio_selection_val: Option<(i32, i32)>,
    pub project_properties_val: Option<ProjectProperties>,
}

impl Default for DefaultAutomationHost {
    fn default() -> Self {
        Self::new()
    }
}

impl DefaultAutomationHost {
    /// Create a new headless host with default `PathManager` and empty state.
    pub fn new() -> Self {
        Self {
            path_manager: Mutex::new(PathManager::new()),
            clipboard: Mutex::new(None),
            progress_events: Mutex::new(Vec::new()),
            status_messages: Mutex::new(Vec::new()),
            cancelled: AtomicBool::new(false),
            trace_level_val: 3,
            video_size_val: None,
            keyframes_val: None,
            fps: None,
            file_name_val: None,
            audio_selection_val: None,
            project_properties_val: None,
        }
    }

    /// Mark progress as cancelled so `aegisub.progress.is_cancelled()` returns `true`.
    pub fn set_cancelled(&self, cancelled: bool) {
        self.cancelled.store(cancelled, Ordering::SeqCst);
    }

    /// Return a snapshot of recorded progress events.
    pub fn take_progress_events(&self) -> Vec<ProgressEvent> {
        std::mem::take(&mut *self.progress_events.lock())
    }

    /// Return a snapshot of recorded status bar messages.
    pub fn take_status_messages(&self) -> Vec<String> {
        std::mem::take(&mut *self.status_messages.lock())
    }
}

impl AutomationHost for DefaultAutomationHost {
    fn video_size(&self) -> Option<VideoSize> {
        self.video_size_val
    }

    fn keyframes(&self) -> Option<Vec<i32>> {
        self.keyframes_val.clone()
    }

    fn frame_from_ms(&self, ms: i32) -> Option<i32> {
        self.fps.map(|fps| ((ms as f64) * fps / 1000.0).floor() as i32)
    }

    fn ms_from_frame(&self, frame: i32) -> Option<i32> {
        self.fps
            .map(|fps| ((frame as f64) * 1000.0 / fps).round() as i32)
    }

    fn decode_path(&self, path: &str) -> String {
        self.path_manager
            .lock()
            .decode(path)
            .to_string_lossy()
            .into_owned()
    }

    fn make_absolute_path(&self, path: &str, base_token: &str) -> String {
        if path.is_empty() {
            return String::new();
        }
        self.path_manager
            .lock()
            .make_absolute(std::path::Path::new(path), base_token)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| path.to_string())
    }

    fn file_name(&self) -> Option<String> {
        self.file_name_val.clone()
    }

    fn clipboard_get(&self) -> Option<String> {
        self.clipboard.lock().clone()
    }

    fn clipboard_set(&self, text: &str) -> bool {
        *self.clipboard.lock() = Some(text.to_string());
        true
    }

    fn progress_callback(&self, event: ProgressEvent) {
        self.progress_events.lock().push(event);
    }

    fn is_progress_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    fn trace_level(&self) -> i32 {
        self.trace_level_val
    }

    fn status_text(&self, text: &str) {
        self.status_messages.lock().push(text.to_string());
    }

    fn audio_selection(&self) -> Option<(i32, i32)> {
        self.audio_selection_val
    }

    fn project_properties(&self) -> Option<ProjectProperties> {
        self.project_properties_val.clone()
    }
}

/// Parse leading signed integer prefix matching C `atoi` behavior.
fn parse_c_int(s: &str) -> i64 {
    let bytes = s.trim_start().as_bytes();
    let mut i = 0;
    let neg = if bytes.first() == Some(&b'-') {
        i = 1;
        true
    } else if bytes.first() == Some(&b'+') {
        i = 1;
        false
    } else {
        false
    };
    let mut acc: i64 = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        acc = acc
            .saturating_mul(10)
            .saturating_add((bytes[i] - b'0') as i64);
        i += 1;
    }
    if neg {
        -acc
    } else {
        acc
    }
}
