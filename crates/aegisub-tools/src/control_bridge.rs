//! Local Control Bridge HTTP REST Server (`127.0.0.1` loopback, Bearer token auth).
//!
//! Faithful port of `src/control_bridge.cpp` powering `aegisub-cli` and MCP integration:
//! - Loopback-only `tiny_http` server bound to `127.0.0.1:{port}` (0 = ephemeral OS port)
//! - 32-hex-character random Bearer token authentication on all `/api/*` endpoints
//! - 16 MiB request body safety cap
//! - `control_bridge.json` discovery file creation and PID-checked cleanup on `Drop`
//! - `GET /health` + ALL 15 `POST /api/*` endpoints:
//!   `status`, `lines/list`, `lines/batch_edit`, `lines/select`, `styles/list`, `styles/upsert`,
//!   `script_info/set`, `file/open`, `file/save`, `undo`, `redo`, `video/seek`, `video/capture`,
//!   `qa/check`, `ai/translate`
//! - [`DefaultBridgeState`] wrapping `Arc<Mutex<SubsController>>` + `Arc<Mutex<SelectionController>>`
//!   + optional `Arc<Mutex<Option<VideoController>>>`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use aegisub_ai::{
    sanitize_model_id, AiClient, TranslateConfig, TranslateItem, TranslateOutputMode,
    TranslateService,
};
use aegisub_ass::{
    AssDialogue, AssFile, AssStyle, CommitType, SelectionController, SubsController,
};
use aegisub_core::{Color, Framerate, Time, TimeMode};
use aegisub_formats::{AssSubtitleFormat, FormatRegistry, SubtitleFormat};
use aegisub_render::{PureRustSubtitlesProvider, SubtitlesProvider};
use aegisub_video::{VideoController, VideoFrame};
use parking_lot::Mutex;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{Result, ToolError};

/// Maximum HTTP request body size accepted by the Control Bridge (16 MiB).
pub const MAX_BRIDGE_BODY_BYTES: usize = 16 * 1024 * 1024;

/// Version string advertised by the Control Bridge.
pub const BRIDGE_VERSION: &str = "3.5.1 (SGMY Fork Rust)";

/// Configuration for starting [`ControlBridgeServer`].
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlBridgeConfig {
    /// Preferred TCP port on `127.0.0.1` (`0` picks an OS-assigned ephemeral port).
    pub preferred_port: u16,
    /// Optional explicit path for the `control_bridge.json` discovery file.
    /// If `None`, checks the `AEGISUB_CONTROL_FILE` environment variable.
    pub info_file_path: Option<PathBuf>,
}

/// Discovery metadata serialized to `control_bridge.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlBridgeInfo {
    pub pid: u32,
    pub port: u16,
    pub host: String,
    pub url: String,
    pub token: String,
    pub version: String,
}

// ============================================================================
// QA Check (used by `/api/qa/check` and standalone CLI/UI)
// ============================================================================

/// Configuration for [`run_qa_check`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct QaCheckConfig {
    pub max_cps: f64,
    pub min_dur_ms: i32,
    pub max_dur_ms: i32,
    pub check_overlaps: bool,
}

impl Default for QaCheckConfig {
    fn default() -> Self {
        Self {
            max_cps: 22.0,
            min_dur_ms: 500,
            max_dur_ms: 7000,
            check_overlaps: true,
        }
    }
}

/// A single QA issue detected on a dialogue line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QaIssue {
    /// 1-based row number in `AssFile::events`.
    pub row: usize,
    pub id: i32,
    pub kind: String,
    pub detail: String,
}

/// Returns `true` if `{` and `}` override braces are unbalanced in `text`.
pub fn has_unbalanced_braces(text: &str) -> bool {
    let mut depth = 0i32;
    for b in text.bytes() {
        if b == b'{' {
            depth += 1;
        } else if b == b'}' {
            depth -= 1;
            if depth < 0 {
                return true;
            }
        }
    }
    depth != 0
}

/// Run the Control Bridge subtitle QA checker over all non-comment lines of `file`.
///
/// Matches upstream `HandleQaCheck` in `src/control_bridge.cpp`:
/// - `empty_text`
/// - `invalid_duration`, `too_short`, `too_long`
/// - `high_cps` (UTF-8 codepoint count / duration)
/// - `unbalanced_tags`
/// - `overlap` (same style AND same actor, stably sorted by start time)
pub fn run_qa_check(file: &AssFile, config: &QaCheckConfig) -> Vec<QaIssue> {
    let mut issues = Vec::new();
    let mut active_rows: Vec<(usize, &AssDialogue)> = Vec::new();

    for (idx, d) in file.events.iter().enumerate() {
        let row = idx + 1;
        if d.comment {
            continue;
        }

        let dur = d.end.ms() - d.start.ms();
        let stripped = d.get_stripped_text();
        let trimmed = stripped.trim();

        if trimmed.is_empty() {
            issues.push(QaIssue {
                row,
                id: d.id,
                kind: "empty_text".to_string(),
                detail: "Dialogue line has no visible text.".to_string(),
            });
        }

        if dur <= 0 {
            issues.push(QaIssue {
                row,
                id: d.id,
                kind: "invalid_duration".to_string(),
                detail: format!("End time <= Start time ({dur} ms)."),
            });
        } else if dur < config.min_dur_ms {
            issues.push(QaIssue {
                row,
                id: d.id,
                kind: "too_short".to_string(),
                detail: format!("Duration {dur} ms < {} ms.", config.min_dur_ms),
            });
        } else if dur > config.max_dur_ms {
            issues.push(QaIssue {
                row,
                id: d.id,
                kind: "too_long".to_string(),
                detail: format!("Duration {dur} ms > {} ms.", config.max_dur_ms),
            });
        }

        if dur > 0 && !trimmed.is_empty() {
            let chars = trimmed.chars().count();
            let cps = (chars as f64) * 1000.0 / (dur as f64);
            if cps > config.max_cps {
                issues.push(QaIssue {
                    row,
                    id: d.id,
                    kind: "high_cps".to_string(),
                    detail: format!(
                        "CPS {cps:.1} > {:.1} ({chars} chars / {dur} ms)",
                        config.max_cps
                    ),
                });
            }
        }

        if has_unbalanced_braces(&d.text) {
            issues.push(QaIssue {
                row,
                id: d.id,
                kind: "unbalanced_tags".to_string(),
                detail: "Unbalanced '{' or '}' in ASS override tags.".to_string(),
            });
        }

        active_rows.push((row, d));
    }

    if config.check_overlaps && active_rows.len() > 1 {
        active_rows.sort_by_key(|&(_, d)| d.start.ms());
        for w in active_rows.windows(2) {
            let (row_a, a) = w[0];
            let (row_b, b) = w[1];
            if a.style == b.style && a.actor == b.actor && a.end.ms() > b.start.ms() {
                issues.push(QaIssue {
                    row: row_a,
                    id: a.id,
                    kind: "overlap".to_string(),
                    detail: format!("Overlaps with row {row_b}"),
                });
            }
        }
    }

    issues
}

// ============================================================================
// ControlBridgeHandler trait & DefaultBridgeState
// ============================================================================

/// Backend trait implementing all `/api/*` Control Bridge endpoints.
pub trait ControlBridgeHandler: Send + Sync {
    fn handle_status(&self) -> Value;
    fn handle_lines_list(&self, body: &Value) -> Value;
    fn handle_lines_batch_edit(&self, body: &Value) -> Value;
    fn handle_lines_select(&self, body: &Value) -> Value;
    fn handle_styles_list(&self) -> Value;
    fn handle_styles_upsert(&self, body: &Value) -> Value;
    fn handle_script_info_set(&self, body: &Value) -> Value;
    fn handle_file_open(&self, body: &Value) -> Value;
    fn handle_file_save(&self, body: &Value) -> Value;
    fn handle_undo(&self) -> Value;
    fn handle_redo(&self) -> Value;
    fn handle_video_seek(&self, body: &Value) -> Value;
    fn handle_video_capture(&self, body: &Value) -> Value;
    fn handle_qa_check(&self, body: &Value) -> Value;
    fn handle_ai_translate(&self, body: &Value) -> Value;
}

/// Default AI settings advertised by `/api/status` and used as defaults for `/api/ai/translate`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BridgeAiConfig {
    pub base_url: String,
    pub model: String,
    pub target_language: String,
    pub temperature: f64,
    pub max_tokens: u32,
    pub thinking: bool,
}

impl Default for BridgeAiConfig {
    fn default() -> Self {
        Self {
            base_url: "https://api.deepseek.com".to_string(),
            model: "deepseek-flash".to_string(),
            target_language: "Simplified Chinese".to_string(),
            temperature: 0.7,
            max_tokens: 2048,
            thinking: false,
        }
    }
}

/// Ready-to-use [`ControlBridgeHandler`] implementation backed by [`SubsController`],
/// [`SelectionController`], and an optional [`VideoController`].
pub struct DefaultBridgeState {
    pub subs: Arc<Mutex<SubsController>>,
    pub selection: Arc<Mutex<SelectionController>>,
    pub video: Arc<Mutex<Option<VideoController>>>,
    pub ai_config: Arc<Mutex<BridgeAiConfig>>,
    pub temp_dir: PathBuf,
}

impl Default for DefaultBridgeState {
    fn default() -> Self {
        Self::new(
            Arc::new(Mutex::new(SubsController::default())),
            Arc::new(Mutex::new(SelectionController::new())),
            Arc::new(Mutex::new(None)),
        )
    }
}

impl DefaultBridgeState {
    pub fn new(
        subs: Arc<Mutex<SubsController>>,
        selection: Arc<Mutex<SelectionController>>,
        video: Arc<Mutex<Option<VideoController>>>,
    ) -> Self {
        Self {
            subs,
            selection,
            video,
            ai_config: Arc::new(Mutex::new(BridgeAiConfig::default())),
            temp_dir: std::env::temp_dir(),
        }
    }
}

fn make_error(msg: impl Into<String>) -> Value {
    json!({
        "ok": false,
        "error": msg.into(),
    })
}

fn dialogue_to_json(d: &AssDialogue, row_1based: usize) -> Value {
    json!({
        "row": row_1based,
        "id": d.id,
        "comment": d.comment,
        "layer": d.layer,
        "start_ms": d.start.ms(),
        "end_ms": d.end.ms(),
        "start": d.start.ass_formatted(false),
        "end": d.end.ass_formatted(false),
        "style": d.style,
        "actor": d.actor,
        "effect": d.effect,
        "text": d.text,
        "stripped_text": d.get_stripped_text(),
    })
}

fn find_dialogue_index(file: &AssFile, id: i64, row_1based: i64) -> Option<usize> {
    if id > 0 {
        if let Some(pos) = file.events.iter().position(|d| d.id as i64 == id) {
            return Some(pos);
        }
    }
    if row_1based > 0 {
        let idx = (row_1based - 1) as usize;
        if idx < file.events.len() {
            return Some(idx);
        }
    }
    None
}

fn json_str<'a>(obj: &'a Value, key: &str, default: &'a str) -> &'a str {
    obj.get(key).and_then(Value::as_str).unwrap_or(default)
}

fn json_i64(obj: &Value, key: &str, default: i64) -> i64 {
    obj.get(key)
        .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)))
        .unwrap_or(default)
}

fn json_f64(obj: &Value, key: &str, default: f64) -> f64 {
    obj.get(key)
        .and_then(|v| v.as_f64().or_else(|| v.as_i64().map(|i| i as f64)))
        .unwrap_or(default)
}

fn json_bool(obj: &Value, key: &str, default: bool) -> bool {
    obj.get(key).and_then(Value::as_bool).unwrap_or(default)
}

impl ControlBridgeHandler for DefaultBridgeState {
    fn handle_status(&self) -> Value {
        let subs = self.subs.lock();
        let sel = self.selection.lock();
        let video_guard = self.video.lock();
        let ai_cfg = self.ai_config.lock().clone();

        let file = subs.file();
        let (play_w, play_h) = file.get_resolution();
        let styles = file.get_styles();
        let mut script_info = serde_json::Map::new();
        for info in &file.info {
            script_info.insert(info.key.clone(), Value::String(info.value.clone()));
        }

        let active_row = sel.active_line_idx.map(|i| i + 1).unwrap_or(0);
        let selected_rows: Vec<usize> = sel
            .selected_indices
            .iter()
            .filter(|&&i| i < file.events.len())
            .map(|&i| i + 1)
            .collect();

        let mut obj = serde_json::Map::new();
        obj.insert("ok".into(), json!(true));
        obj.insert("app".into(), json!("Aegisub"));
        obj.insert("version".into(), json!(BRIDGE_VERSION));
        obj.insert(
            "subtitle_path".into(),
            json!(subs
                .filename()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default()),
        );
        obj.insert("modified".into(), json!(subs.is_modified()));
        obj.insert("line_count".into(), json!(file.events.len()));
        obj.insert("script_width".into(), json!(play_w));
        obj.insert("script_height".into(), json!(play_h));
        obj.insert("styles".into(), json!(styles));
        obj.insert("script_info".into(), Value::Object(script_info));
        obj.insert("active_row".into(), json!(active_row));
        obj.insert("selected_rows".into(), json!(selected_rows));

        let has_video = video_guard.as_ref().is_some_and(VideoController::is_loaded);
        obj.insert("video_loaded".into(), json!(has_video));
        if let Some(vc) = video_guard.as_ref().filter(|v| v.is_loaded()) {
            if let Some(ap) = vc.async_provider() {
                let prov = ap.provider();
                let frame = vc.frame_n();
                obj.insert("video_width".into(), json!(prov.width()));
                obj.insert("video_height".into(), json!(prov.height()));
                obj.insert("video_frame_count".into(), json!(prov.frame_count()));
                obj.insert("video_frame".into(), json!(frame));
                obj.insert(
                    "video_time_ms".into(),
                    json!(vc.time_at_frame(frame, TimeMode::Exact)),
                );
                obj.insert("video_fps".into(), json!(vc.timecodes().fps()));
            }
        }
        obj.insert("audio_loaded".into(), json!(false));
        obj.insert(
            "ai".into(),
            json!({
                "base_url": ai_cfg.base_url,
                "model": ai_cfg.model,
                "target_language": ai_cfg.target_language,
            }),
        );

        Value::Object(obj)
    }

    fn handle_lines_list(&self, body: &Value) -> Value {
        let from_row = json_i64(body, "from", 1).max(1) as usize;
        let to_row = json_i64(body, "to", 0).max(0) as usize;
        let limit = json_i64(body, "limit", 500).max(0) as usize;
        let style_filter = json_str(body, "style", "");
        let search = json_str(body, "search", "").to_lowercase();
        let include_comments = json_bool(body, "include_comments", true);
        let selected_only = json_bool(body, "selected_only", false);

        let subs = self.subs.lock();
        let sel = self.selection.lock();
        let file = subs.file();

        let mut lines = Vec::new();
        let mut total_matched = 0usize;

        for (idx, d) in file.events.iter().enumerate() {
            let row = idx + 1;
            if row < from_row {
                continue;
            }
            if to_row > 0 && row > to_row {
                break;
            }
            if !include_comments && d.comment {
                continue;
            }
            if selected_only && !sel.is_selected(idx) {
                continue;
            }
            if !style_filter.is_empty() && d.style != style_filter {
                continue;
            }
            if !search.is_empty() && !d.text.to_lowercase().contains(&search) {
                continue;
            }
            total_matched += 1;
            if limit > 0 && lines.len() >= limit {
                continue;
            }
            lines.push(dialogue_to_json(d, row));
        }

        json!({
            "ok": true,
            "total_lines": file.events.len(),
            "matched": total_matched,
            "lines": lines,
        })
    }

    fn handle_lines_batch_edit(&self, body: &Value) -> Value {
        let Some(ops) = body.get("ops").and_then(Value::as_array) else {
            return make_error("Missing 'ops' array.");
        };
        let commit_msg = json_str(body, "commit_message", "CLI/MCP batch edit").to_string();

        let mut subs = self.subs.lock();
        let sel = self.selection.lock();
        let mut commit_flags = CommitType::empty();
        let mut updated = 0usize;
        let mut inserted = 0usize;
        let mut deleted = 0usize;
        let mut shifted = 0usize;
        let mut to_delete_ids: BTreeSet<i32> = BTreeSet::new();

        for item in ops {
            let op = json_str(item, "op", "").to_ascii_lowercase();
            match op.as_str() {
                "update" => {
                    let id = json_i64(item, "id", 0);
                    let row = json_i64(item, "row", 0);
                    if let Some(idx) = find_dialogue_index(subs.file(), id, row) {
                        let d = &mut subs.file_mut().events[idx];
                        if let Some(t) = item.get("text").and_then(Value::as_str) {
                            d.text = t.to_string();
                            commit_flags |= CommitType::DIAG_TEXT;
                        }
                        if item.get("start_ms").is_some() {
                            d.start = Time::new(json_i64(item, "start_ms", 0).max(0) as i32);
                            commit_flags |= CommitType::DIAG_TIME;
                        }
                        if item.get("end_ms").is_some() {
                            d.end = Time::new(json_i64(item, "end_ms", 0).max(0) as i32);
                            commit_flags |= CommitType::DIAG_TIME;
                        }
                        if let Some(s) = item.get("style").and_then(Value::as_str) {
                            d.style = s.to_string();
                            commit_flags |= CommitType::DIAG_META;
                        }
                        if let Some(a) = item.get("actor").and_then(Value::as_str) {
                            d.actor = a.to_string();
                            commit_flags |= CommitType::DIAG_META;
                        }
                        if let Some(e) = item.get("effect").and_then(Value::as_str) {
                            d.effect = e.to_string();
                            commit_flags |= CommitType::DIAG_META;
                        }
                        if item.get("layer").is_some() {
                            d.layer = json_i64(item, "layer", 0) as i32;
                            commit_flags |= CommitType::DIAG_META;
                        }
                        if item.get("comment").is_some() {
                            d.comment = json_bool(item, "comment", false);
                            commit_flags |= CommitType::DIAG_META;
                        }
                        updated += 1;
                    }
                }
                "insert" => {
                    let start_ms = json_i64(item, "start_ms", 0).max(0) as i32;
                    let end_ms =
                        json_i64(item, "end_ms", (start_ms as i64) + 2000).max(start_ms as i64)
                            as i32;
                    let mut d = AssDialogue::new();
                    d.start = Time::new(start_ms);
                    d.end = Time::new(end_ms);
                    d.style = json_str(item, "style", "Default").to_string();
                    d.actor = json_str(item, "actor", "").to_string();
                    d.effect = json_str(item, "effect", "").to_string();
                    d.layer = json_i64(item, "layer", 0) as i32;
                    d.comment = json_bool(item, "comment", false);
                    d.text = json_str(item, "text", "").to_string();

                    let before_row = json_i64(item, "before_row", 0);
                    if before_row > 0 {
                        let pos = ((before_row - 1) as usize).min(subs.file().events.len());
                        subs.file_mut().events.insert(pos, d);
                    } else {
                        subs.file_mut().events.push(d);
                    }
                    commit_flags |= CommitType::DIAG_ADDREM;
                    inserted += 1;
                }
                "delete" => {
                    let id = json_i64(item, "id", 0);
                    let row = json_i64(item, "row", 0);
                    if let Some(idx) = find_dialogue_index(subs.file(), id, row) {
                        to_delete_ids.insert(subs.file().events[idx].id);
                    }
                }
                "shift" => {
                    let delta_ms = json_i64(item, "delta_ms", 0);
                    let sel_only = json_bool(item, "selected_only", false);
                    let target_row = json_i64(item, "row", 0);
                    let target_id = json_i64(item, "id", 0);
                    let mut local_shifted = 0usize;
                    for (idx, d) in subs.file_mut().events.iter_mut().enumerate() {
                        let row = (idx + 1) as i64;
                        if target_id > 0 && d.id as i64 != target_id {
                            continue;
                        }
                        if target_row > 0 && row != target_row {
                            continue;
                        }
                        if sel_only && !sel.is_selected(idx) {
                            continue;
                        }
                        let ns = (d.start.ms() as i64 + delta_ms).max(0);
                        let ne = (d.end.ms() as i64 + delta_ms).max(ns);
                        d.start = Time::new(ns as i32);
                        d.end = Time::new(ne as i32);
                        local_shifted += 1;
                    }
                    if local_shifted > 0 {
                        shifted += local_shifted;
                        commit_flags |= CommitType::DIAG_TIME;
                    }
                }
                _ => {}
            }
        }

        if !to_delete_ids.is_empty() {
            let before = subs.file().events.len();
            subs.file_mut()
                .events
                .retain(|d| !to_delete_ids.contains(&d.id));
            deleted = before - subs.file().events.len();
            if deleted > 0 {
                commit_flags |= CommitType::DIAG_ADDREM;
            }
        }

        if !commit_flags.is_empty() {
            subs.commit(commit_msg, commit_flags, None);
        }

        json!({
            "ok": true,
            "updated": updated,
            "inserted": inserted,
            "deleted": deleted,
            "shifted": shifted,
            "line_count": subs.file().events.len(),
        })
    }

    fn handle_lines_select(&self, body: &Value) -> Value {
        let active_row = json_i64(body, "active_row", 0);
        let mut rows: Vec<i64> = body
            .get("rows")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(Value::as_i64).collect())
            .unwrap_or_default();
        if rows.is_empty() && active_row > 0 {
            rows.push(active_row);
        }

        let subs = self.subs.lock();
        let mut sel = self.selection.lock();
        let total = subs.file().events.len();
        let mut new_set = BTreeSet::new();
        let mut new_active = None;

        for &r in &rows {
            if r > 0 && ((r - 1) as usize) < total {
                let idx = (r - 1) as usize;
                new_set.insert(idx);
                if new_active.is_none() {
                    new_active = Some(idx);
                }
            }
        }
        if active_row > 0 && ((active_row - 1) as usize) < total {
            new_active = Some((active_row - 1) as usize);
        }
        if new_active.is_some() {
            sel.set_selection(new_set, new_active);
        }

        json!({
            "ok": true,
            "selected_count": sel.selected_indices.len(),
        })
    }

    fn handle_styles_list(&self) -> Value {
        let subs = self.subs.lock();
        let arr: Vec<Value> = subs
            .file()
            .styles
            .iter()
            .map(|st| {
                json!({
                    "name": st.name,
                    "font": st.font,
                    "fontsize": st.fontsize,
                    "bold": st.bold,
                    "italic": st.italic,
                    "alignment": st.alignment,
                    "outline_w": st.outline_w,
                    "shadow_w": st.shadow_w,
                    "primary": st.primary.ass_style_formatted(),
                    "secondary": st.secondary.ass_style_formatted(),
                    "outline": st.outline.ass_style_formatted(),
                    "shadow": st.shadow.ass_style_formatted(),
                })
            })
            .collect();

        json!({
            "ok": true,
            "styles": arr,
        })
    }

    fn handle_styles_upsert(&self, body: &Value) -> Value {
        let name = json_str(body, "name", "").trim().to_string();
        if name.is_empty() {
            return make_error("Missing style 'name'.");
        }

        let mut subs = self.subs.lock();
        let created = subs.file().get_style(&name).is_none();
        if created {
            let mut st = AssStyle::default();
            st.name = name.clone();
            subs.file_mut().styles.push(st);
        }

        if let Some(st) = subs.file_mut().get_style_mut(&name) {
            if let Some(f) = body.get("font").and_then(Value::as_str) {
                st.font = f.to_string();
            }
            if body.get("fontsize").is_some() {
                st.fontsize = json_f64(body, "fontsize", st.fontsize);
            }
            if body.get("bold").is_some() {
                st.bold = json_bool(body, "bold", st.bold);
            }
            if body.get("italic").is_some() {
                st.italic = json_bool(body, "italic", st.italic);
            }
            if body.get("alignment").is_some() {
                st.alignment = json_i64(body, "alignment", st.alignment as i64) as i32;
            }
            if body.get("outline_w").is_some() {
                st.outline_w = json_f64(body, "outline_w", st.outline_w);
            }
            if body.get("shadow_w").is_some() {
                st.shadow_w = json_f64(body, "shadow_w", st.shadow_w);
            }
            if let Some(c) = body.get("primary").and_then(Value::as_str) {
                if let Ok(parsed) = Color::parse(c) {
                    st.primary = parsed;
                }
            }
            if let Some(c) = body.get("secondary").and_then(Value::as_str) {
                if let Ok(parsed) = Color::parse(c) {
                    st.secondary = parsed;
                }
            }
            if let Some(c) = body.get("outline").and_then(Value::as_str) {
                if let Ok(parsed) = Color::parse(c) {
                    st.outline = parsed;
                }
            }
            if let Some(c) = body.get("shadow").and_then(Value::as_str) {
                if let Ok(parsed) = Color::parse(c) {
                    st.shadow = parsed;
                }
            }
            st.update_data();
        }

        subs.commit("CLI/MCP style update", CommitType::STYLES, None);

        json!({
            "ok": true,
            "created": created,
            "name": name,
        })
    }

    fn handle_script_info_set(&self, body: &Value) -> Value {
        let Some(map) = body.as_object() else {
            return make_error("Request body must be a JSON object.");
        };

        let mut subs = self.subs.lock();
        let mut updated = 0usize;
        for (k, v) in map {
            if let Some(val_str) = v.as_str() {
                subs.file_mut().set_script_info(k, val_str);
                updated += 1;
            }
        }
        if updated > 0 {
            subs.commit("CLI/MCP script info update", CommitType::SCRIPTINFO, None);
        }

        json!({
            "ok": true,
            "updated": updated,
        })
    }

    fn handle_file_open(&self, body: &Value) -> Value {
        let path_str = json_str(body, "path", "");
        if path_str.is_empty() {
            return make_error("Missing 'path'.");
        }
        let path = PathBuf::from(path_str);
        if !path.exists() {
            return make_error(format!("File does not exist: {path_str}"));
        }

        let reg = FormatRegistry::new();
        let reader = match reg.get_reader(&path, None) {
            Ok(r) => r,
            Err(e) => return make_error(e.to_string()),
        };

        let fps = self
            .video
            .lock()
            .as_ref()
            .map(|v| v.timecodes().clone())
            .unwrap_or_default();

        let mut loaded = AssFile::new();
        if let Err(e) = reader.read_file(&mut loaded, &path, &fps, None) {
            return make_error(e.to_string());
        }

        let line_count = loaded.events.len();
        let mut subs = self.subs.lock();
        subs.reset(loaded, Some(path.clone()));
        let mut sel = self.selection.lock();
        if line_count > 0 {
            let mut s = BTreeSet::new();
            s.insert(0);
            sel.set_selection(s, Some(0));
        } else {
            sel.set_selection(BTreeSet::new(), None);
        }

        json!({
            "ok": true,
            "path": path.to_string_lossy(),
            "line_count": line_count,
        })
    }

    fn handle_file_save(&self, body: &Value) -> Value {
        let path_str = json_str(body, "path", "");
        let encoding = json_str(body, "encoding", "UTF-8");

        let mut subs = self.subs.lock();
        let target = if path_str.is_empty() {
            match subs.filename() {
                Some(p) => p.to_path_buf(),
                None => return make_error("No file path specified and current file is untitled."),
            }
        } else {
            PathBuf::from(path_str)
        };

        if let Some(parent) = target.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = fs::create_dir_all(parent);
            }
        }

        let fps = self
            .video
            .lock()
            .as_ref()
            .map(|v| v.timecodes().clone())
            .unwrap_or_else(Framerate::default);

        let ext = target
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();

        let write_res = if ext == "ass" {
            AssSubtitleFormat::default().write_file(subs.file(), &target, &fps, Some(encoding))
        } else {
            let reg = FormatRegistry::new();
            match reg.get_writer(&target) {
                Ok(writer) => writer.write_file(subs.file(), &target, &fps, Some(encoding)),
                Err(e) => Err(e),
            }
        };

        if let Err(e) = write_res {
            return make_error(e.to_string());
        }

        if ext == "ass" || ext == "ssa" {
            subs.set_filename(Some(target.clone()));
            subs.mark_saved();
        }

        json!({
            "ok": true,
            "path": target.to_string_lossy(),
        })
    }

    fn handle_undo(&self) -> Value {
        let mut subs = self.subs.lock();
        let undone = subs.undo();
        json!({
            "ok": true,
            "undone": undone,
            "line_count": subs.file().events.len(),
        })
    }

    fn handle_redo(&self) -> Value {
        let mut subs = self.subs.lock();
        let redone = subs.redo();
        json!({
            "ok": true,
            "redone": redone,
            "line_count": subs.file().events.len(),
        })
    }

    fn handle_video_seek(&self, body: &Value) -> Value {
        let has_frame = body.get("frame").is_some();
        let has_time = body.get("time_ms").is_some();
        let frame = json_i64(body, "frame", 0) as i32;
        let time_ms = json_i64(body, "time_ms", 0) as i32;

        let mut video_guard = self.video.lock();
        let Some(vc) = video_guard.as_mut().filter(|v| v.is_loaded()) else {
            return make_error("No video is currently loaded.");
        };

        if has_frame {
            vc.jump_to_frame(frame);
        } else if has_time {
            vc.jump_to_time(time_ms, TimeMode::Exact);
        } else {
            return make_error("Provide 'frame' or 'time_ms'.");
        }

        let cur = vc.frame_n();
        json!({
            "ok": true,
            "frame": cur,
            "time_ms": vc.time_at_frame(cur, TimeMode::Exact),
        })
    }

    fn handle_video_capture(&self, body: &Value) -> Value {
        let output_path = json_str(body, "output_path", "");
        let has_frame = body.get("frame").is_some();
        let has_time = body.get("time_ms").is_some();
        let req_frame = json_i64(body, "frame", 0) as i32;
        let req_time = json_i64(body, "time_ms", 0) as i32;
        let raw = json_bool(body, "raw", false);
        let subs_only = json_bool(body, "subs_only", false);

        let (cur_frame, cur_ms, mut frame) = {
            let mut video_guard = self.video.lock();
            let Some(vc) = video_guard.as_mut().filter(|v| v.is_loaded()) else {
                return make_error("No video is currently loaded.");
            };
            if has_frame {
                vc.jump_to_frame(req_frame);
            } else if has_time {
                vc.jump_to_time(req_time, TimeMode::Exact);
            }
            let cur_frame = vc.frame_n();
            let cur_ms = vc.time_at_frame(cur_frame, TimeMode::Exact);
            let Some(ap) = vc.async_provider() else {
                return make_error("Video provider unavailable.");
            };
            let decoded = if subs_only {
                Ok(VideoFrame::new_blank(
                    ap.provider().width(),
                    ap.provider().height(),
                    false,
                ))
            } else {
                ap.get_frame_sync(cur_frame)
            };
            match decoded {
                Ok(f) => (cur_frame, cur_ms, f),
                Err(e) => return make_error(format!("Failed to decode video frame: {e}")),
            }
        };

        if !raw || subs_only {
            let file_copy = self.subs.lock().file().clone();
            let mut renderer = PureRustSubtitlesProvider::new();
            renderer.load_subtitles(&file_copy, Some(cur_ms));
            renderer.render(&mut frame, cur_ms as f64 / 1000.0);
        }

        let out_path = if output_path.is_empty() {
            self.temp_dir.join(format!("aegisub_frame_{cur_frame}.png"))
        } else {
            PathBuf::from(output_path)
        };
        if let Some(parent) = out_path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = fs::create_dir_all(parent);
            }
        }
        if let Err(e) = frame.save_png(&out_path) {
            return make_error(format!("Failed to save PNG file: {e}"));
        }

        json!({
            "ok": true,
            "path": out_path.to_string_lossy(),
            "frame": cur_frame,
            "time_ms": cur_ms,
            "width": frame.width,
            "height": frame.height,
        })
    }

    fn handle_qa_check(&self, body: &Value) -> Value {
        let cfg = QaCheckConfig {
            max_cps: json_f64(body, "max_cps", 22.0),
            min_dur_ms: json_i64(body, "min_dur_ms", 500) as i32,
            max_dur_ms: json_i64(body, "max_dur_ms", 7000) as i32,
            check_overlaps: json_bool(body, "check_overlaps", true),
        };
        let subs = self.subs.lock();
        let issues = run_qa_check(subs.file(), &cfg);
        json!({
            "ok": true,
            "issue_count": issues.len(),
            "issues": issues,
        })
    }

    fn handle_ai_translate(&self, body: &Value) -> Value {
        let defaults = self.ai_config.lock().clone();
        let target_lang = json_str(body, "target_language", &defaults.target_language).to_string();
        let source_lang = json_str(body, "source_language", "Auto-detect").to_string();
        let base_url_raw = json_str(body, "base_url", "");
        let base_url = if base_url_raw.is_empty() {
            defaults.base_url
        } else {
            base_url_raw.to_string()
        };
        let model_raw = json_str(body, "model", "");
        let model = sanitize_model_id(if model_raw.is_empty() {
            &defaults.model
        } else {
            model_raw
        });
        let api_key = body
            .get("api_key")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(ToString::to_string);
        let output_mode_str = json_str(body, "output_mode", "replace").to_ascii_lowercase();
        let output_mode = match output_mode_str.as_str() {
            "bilingual_trans_top" => TranslateOutputMode::BilingualTransTop,
            "bilingual_orig_top" => TranslateOutputMode::BilingualOrigTop,
            "dual_track" | "dual" => TranslateOutputMode::DualTrack,
            _ => TranslateOutputMode::Replace,
        };
        let dual_style = json_str(body, "dual_style", "Default").to_string();
        let glossary = json_str(body, "glossary", "").to_string();
        let preserve_tags = json_bool(body, "preserve_tags", true);
        let selected_only = json_bool(body, "selected_only", false);
        let dry_run = json_bool(body, "dry_run", false);
        let batch_size = json_i64(body, "batch_size", 20).clamp(1, 50) as usize;

        let items: Vec<TranslateItem> = {
            let subs = self.subs.lock();
            let sel = self.selection.lock();
            subs.file()
                .events
                .iter()
                .enumerate()
                .filter(|(idx, d)| {
                    !d.comment
                        && (!selected_only || sel.is_selected(*idx))
                        && !d.get_stripped_text().trim().is_empty()
                })
                .map(|(_, d)| TranslateItem {
                    id: d.id as i64,
                    text: d.text.clone(),
                    style: d.style.clone(),
                    actor: d.actor.clone(),
                })
                .collect()
        };

        if items.is_empty() {
            return make_error("No translatable lines found.");
        }

        let cfg = TranslateConfig {
            base_url,
            api_key,
            model,
            source_language: source_lang,
            target_language: target_lang,
            output_mode,
            dual_style: dual_style.clone(),
            preserve_tags,
            batch_size,
            glossary,
            temperature: defaults.temperature,
            max_tokens: defaults.max_tokens.max(1200),
            thinking: defaults.thinking,
            timeout_seconds: 120,
            ..TranslateConfig::default()
        };

        let client = match AiClient::new() {
            Ok(c) => c,
            Err(e) => return make_error(e.to_string()),
        };
        let service = TranslateService::new(client);

        let rt = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(r) => r,
            Err(e) => return make_error(format!("Failed to initialize async runtime: {e}")),
        };

        let report = match rt.block_on(service.translate_lines(&cfg, &items, None)) {
            Ok(r) => r,
            Err(e) => return make_error(e.to_string()),
        };

        if dry_run {
            let results: Vec<Value> = report
                .translations
                .iter()
                .map(|t| {
                    json!({
                        "id": t.id,
                        "original": t.original_raw,
                        "translation": t.translated_restored,
                    })
                })
                .collect();
            return json!({
                "ok": true,
                "dry_run": true,
                "translated_count": results.len(),
                "used_compat_fallback": report.used_compat_fallback,
                "results": results,
            });
        }

        let by_id: BTreeMap<i64, &aegisub_ai::TranslatedLine> =
            report.translations.iter().map(|t| (t.id, t)).collect();

        let mut subs = self.subs.lock();
        let mut applied = 0usize;
        let is_dual = output_mode == TranslateOutputMode::DualTrack;

        if is_dual {
            let mut new_events = Vec::with_capacity(subs.file().events.len() + by_id.len());
            for ev in subs.file().events.iter() {
                new_events.push(ev.clone());
                if let Some(tr) = by_id.get(&(ev.id as i64)) {
                    let mut dup = ev.duplicate();
                    if !dual_style.is_empty() {
                        dup.style = dual_style.clone();
                    }
                    if dup.actor.is_empty() {
                        dup.actor = "translation".to_string();
                    }
                    dup.text = tr.formatted_output.clone();
                    new_events.push(dup);
                    applied += 1;
                }
            }
            subs.file_mut().events = new_events;
        } else {
            for ev in subs.file_mut().events.iter_mut() {
                if let Some(tr) = by_id.get(&(ev.id as i64)) {
                    ev.text = tr.formatted_output.clone();
                    applied += 1;
                }
            }
        }

        if applied > 0 {
            let flags = if is_dual {
                CommitType::DIAG_ADDREM | CommitType::DIAG_FULL
            } else {
                CommitType::DIAG_TEXT
            };
            subs.commit("AI translate subtitles", flags, None);
        }

        json!({
            "ok": true,
            "applied": applied,
            "used_compat_fallback": report.used_compat_fallback,
            "line_count": subs.file().events.len(),
        })
    }
}

// ============================================================================
// ControlBridgeServer (tiny_http loopback REST server)
// ============================================================================

/// Generate a cryptographically random 32-character lowercase hex Bearer token.
pub fn generate_random_token() -> String {
    let mut bytes = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

/// Loopback-only (`127.0.0.1`) HTTP REST server for local CLI/MCP automation.
pub struct ControlBridgeServer {
    server: Arc<tiny_http::Server>,
    running: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    info: ControlBridgeInfo,
    info_path: Option<PathBuf>,
}

impl ControlBridgeServer {
    /// Start the Control Bridge on `127.0.0.1:{config.preferred_port}` backed by `handler`.
    pub fn start(
        config: ControlBridgeConfig,
        handler: Arc<dyn ControlBridgeHandler>,
    ) -> Result<Self> {
        let bind_addr = format!("127.0.0.1:{}", config.preferred_port);
        let server = tiny_http::Server::http(&bind_addr).map_err(|e| {
            ToolError::ControlBridge(format!("Failed to bind {bind_addr}: {e}"))
        })?;
        let port = server
            .server_addr()
            .to_ip()
            .map(|a| a.port())
            .ok_or_else(|| {
                ToolError::ControlBridge("Unable to determine bound TCP port".to_string())
            })?;

        let token = generate_random_token();
        let pid = std::process::id();
        let info = ControlBridgeInfo {
            pid,
            port,
            host: "127.0.0.1".to_string(),
            url: format!("http://127.0.0.1:{port}"),
            token: token.clone(),
            version: BRIDGE_VERSION.to_string(),
        };

        let info_path = resolve_info_path(config.info_file_path);
        if let Some(ref p) = info_path {
            write_info_file(p, &info)?;
        }

        let server = Arc::new(server);
        let running = Arc::new(AtomicBool::new(true));
        let stopping = Arc::new(AtomicBool::new(false));

        let srv_clone = Arc::clone(&server);
        let stop_clone = Arc::clone(&stopping);
        let expected_auth = format!("Bearer {token}");

        let worker = thread::Builder::new()
            .name("aegisub-control-bridge".to_string())
            .spawn(move || {
                while !stop_clone.load(Ordering::Acquire) {
                    match srv_clone.recv_timeout(Duration::from_millis(50)) {
                        Ok(Some(req)) => {
                            let h = Arc::clone(&handler);
                            let auth = expected_auth.clone();
                            thread::spawn(move || {
                                handle_http_request(req, &auth, h.as_ref());
                            });
                        }
                        Ok(None) => {}
                        Err(_) => {
                            if stop_clone.load(Ordering::Acquire) {
                                break;
                            }
                        }
                    }
                }
            })
            .map_err(|e| ToolError::ControlBridge(format!("Failed to spawn bridge thread: {e}")))?;

        tracing::info!("Local control bridge listening on {}", info.url);

        Ok(Self {
            server,
            running,
            stopping,
            worker: Some(worker),
            info,
            info_path,
        })
    }

    /// Returns `true` if the server is currently running.
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    /// Bound TCP port on `127.0.0.1`.
    pub fn port(&self) -> u16 {
        self.info.port
    }

    /// Random 32-hex-char Bearer token required in `Authorization: Bearer <token>`.
    pub fn token(&self) -> &str {
        &self.info.token
    }

    /// Base loopback URL (`http://127.0.0.1:{port}`).
    pub fn base_url(&self) -> &str {
        &self.info.url
    }

    /// Full discovery metadata struct.
    pub fn info(&self) -> &ControlBridgeInfo {
        &self.info
    }

    /// Path to the written `control_bridge.json` discovery file, if configured.
    pub fn info_file_path(&self) -> Option<&Path> {
        self.info_path.as_deref()
    }

    /// Stop the HTTP server, join its acceptor thread, and remove the PID-owned discovery file.
    pub fn stop(&mut self) {
        if self.stopping.swap(true, Ordering::AcqRel) {
            return;
        }
        self.server.unblock();
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
        if let Some(ref path) = self.info_path {
            remove_info_file_if_owned(path, self.info.pid);
        }
        self.running.store(false, Ordering::Release);
    }
}

impl Drop for ControlBridgeServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn resolve_info_path(explicit: Option<PathBuf>) -> Option<PathBuf> {
    if explicit.is_some() {
        return explicit;
    }
    if let Ok(env_val) = std::env::var("AEGISUB_CONTROL_FILE") {
        let trimmed = env_val.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    None
}

fn write_info_file(path: &Path, info: &ControlBridgeInfo) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let json = serde_json::to_string_pretty(info)?;
    fs::write(path, json)?;
    Ok(())
}

fn remove_info_file_if_owned(path: &Path, expected_pid: u32) {
    if let Ok(content) = fs::read_to_string(path) {
        if let Ok(parsed) = serde_json::from_str::<Value>(&content) {
            if parsed.get("pid").and_then(Value::as_u64) == Some(expected_pid as u64) {
                let _ = fs::remove_file(path);
            }
        }
    }
}

fn send_json_response(request: tiny_http::Request, status: u16, payload: &Value) {
    let body = serde_json::to_string(payload).unwrap_or_else(|_| "{\"ok\":false}".to_string());
    let mut resp = tiny_http::Response::from_string(body).with_status_code(status);
    if let Ok(h) = tiny_http::Header::from_bytes(
        &b"Content-Type"[..],
        &b"application/json; charset=utf-8"[..],
    ) {
        resp = resp.with_header(h);
    }
    if let Ok(h) = tiny_http::Header::from_bytes(&b"Server"[..], &b"Aegisub-ControlBridge"[..]) {
        resp = resp.with_header(h);
    }
    let _ = request.respond(resp);
}

fn handle_http_request(
    mut request: tiny_http::Request,
    expected_auth: &str,
    handler: &dyn ControlBridgeHandler,
) {
    let raw_url = request.url().to_string();
    let target = raw_url.split('?').next().unwrap_or(&raw_url);

    // Public unauthenticated health probe
    if target == "/health" {
        let payload = json!({
            "ok": true,
            "app": "Aegisub",
            "auth_required": true,
            "pid": std::process::id(),
        });
        send_json_response(request, 200, &payload);
        return;
    }

    // Bearer token check
    let auth_ok = request
        .headers()
        .iter()
        .find(|h| h.field.equiv("Authorization"))
        .is_some_and(|h| h.value.as_str() == expected_auth);
    if !auth_ok {
        send_json_response(
            request,
            401,
            &make_error("Unauthorized: missing or invalid Bearer token."),
        );
        return;
    }

    // Read body with strict 16 MiB cap
    let mut raw_body = Vec::new();
    {
        let mut limited = request
            .as_reader()
            .take((MAX_BRIDGE_BODY_BYTES as u64) + 1);
        if let Err(e) = limited.read_to_end(&mut raw_body) {
            send_json_response(
                request,
                400,
                &make_error(format!("Failed to read request body: {e}")),
            );
            return;
        }
    }
    if raw_body.len() > MAX_BRIDGE_BODY_BYTES {
        send_json_response(
            request,
            413,
            &make_error("Request body exceeds 16 MiB limit."),
        );
        return;
    }

    let body: Value = if raw_body.is_empty() {
        json!({})
    } else {
        match serde_json::from_slice(&raw_body) {
            Ok(v @ Value::Object(_)) => v,
            Ok(_) => {
                send_json_response(
                    request,
                    400,
                    &make_error("JSON request body must be an object."),
                );
                return;
            }
            Err(_) => {
                send_json_response(request, 400, &make_error("Invalid JSON request body."));
                return;
            }
        }
    };

    let result = match target {
        "/api/status" => handler.handle_status(),
        "/api/lines/list" => handler.handle_lines_list(&body),
        "/api/lines/batch_edit" => handler.handle_lines_batch_edit(&body),
        "/api/lines/select" => handler.handle_lines_select(&body),
        "/api/styles/list" => handler.handle_styles_list(),
        "/api/styles/upsert" => handler.handle_styles_upsert(&body),
        "/api/script_info/set" => handler.handle_script_info_set(&body),
        "/api/file/open" => handler.handle_file_open(&body),
        "/api/file/save" => handler.handle_file_save(&body),
        "/api/undo" => handler.handle_undo(),
        "/api/redo" => handler.handle_redo(),
        "/api/video/seek" => handler.handle_video_seek(&body),
        "/api/video/capture" => handler.handle_video_capture(&body),
        "/api/qa/check" => handler.handle_qa_check(&body),
        "/api/ai/translate" => handler.handle_ai_translate(&body),
        _ => {
            send_json_response(
                request,
                404,
                &make_error(format!("Unknown endpoint: {target}")),
            );
            return;
        }
    };

    let ok = result.get("ok").and_then(Value::as_bool).unwrap_or(false);
    send_json_response(request, if ok { 200 } else { 400 }, &result);
}
