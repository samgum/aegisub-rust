//! Live GUI-integrated Control Bridge handler (`GuiBridgeState`) with upstream-faithful
//! main-thread marshaling.
//!
//! Matches upstream `src/control_bridge.cpp`'s threading contract:
//! - Background HTTP worker threads send [`BridgeUiRequest`]s over an `mpsc` channel,
//!   immediately request a repaint via `egui::Context::request_repaint()`, and block on a
//!   per-request `SyncSender<BridgeUiReply>` with a 10-second timeout.
//! - The UI main thread drains pending requests on every `AegisubApp::update` tick (or via
//!   `AegisubAppState::drain_bridge_requests()` in headless tests), mutating the live
//!   [`AppContext`] and syncing the renderer, grid selection, audio timing, and video position.
//! - Long-running `/api/ai/translate` network calls run off the UI thread (preparing a line
//!   snapshot on the UI thread, calling the LLM API on the HTTP worker thread, and committing
//!   the results back on the UI thread) so the GUI never freezes.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::sync::{mpsc, Arc};
use std::time::Duration;

use aegisub_ai::{
    get_session_api_key, sanitize_model_id, AiClient, TranslateConfig, TranslateItem,
    TranslateOutputMode, TranslateService, TranslatedLine,
};
use aegisub_ass::{AssDialogue, AssFile, AssStyle, CommitType};
use aegisub_commands::AppContext;
use aegisub_core::{Color, Time, TimeMode};
use aegisub_formats::{AssSubtitleFormat, SubtitleFormat};
use aegisub_render::SubtitlesProvider;
use aegisub_tools::{
    run_qa_check, BridgeAiConfig, ControlBridgeHandler, QaCheckConfig, BRIDGE_VERSION,
};
use aegisub_video::VideoFrame;
use parking_lot::Mutex;
use serde_json::{json, Value};

/// Default timeout waited by Control Bridge HTTP threads for the UI main thread to process a call.
pub const DEFAULT_BRIDGE_UI_TIMEOUT: Duration = Duration::from_secs(10);

/// Prepared snapshot for executing `/api/ai/translate` off the UI thread.
#[derive(Debug)]
pub struct AiTranslatePrepared {
    pub config: TranslateConfig,
    pub items: Vec<TranslateItem>,
    pub dry_run: bool,
    pub output_mode: TranslateOutputMode,
    pub dual_style: String,
}

/// Command marshaled from a Control Bridge HTTP worker thread onto the UI main thread.
#[derive(Debug)]
pub enum BridgeUiCommand {
    Status,
    LinesList(Value),
    LinesBatchEdit(Value),
    LinesSelect(Value),
    StylesList,
    StylesUpsert(Value),
    ScriptInfoSet(Value),
    FileOpen(Value),
    FileSave(Value),
    Undo,
    Redo,
    VideoSeek(Value),
    VideoCapture(Value),
    QaCheck(Value),
    AiTranslatePrepare(Value),
    AiTranslateApply {
        output_mode: TranslateOutputMode,
        dual_style: String,
        translations: Vec<TranslatedLine>,
        used_compat_fallback: bool,
    },
}

/// Reply returned from the UI main thread back to the waiting Control Bridge HTTP worker thread.
#[derive(Debug)]
pub enum BridgeUiReply {
    Json(Value),
    TranslatePrepared(Result<AiTranslatePrepared, String>),
}

/// Request packet queued by [`GuiBridgeState`] and drained by the UI thread.
pub struct BridgeUiRequest {
    pub command: BridgeUiCommand,
    pub reply_tx: mpsc::SyncSender<BridgeUiReply>,
}

/// Main-thread marshaling [`ControlBridgeHandler`] embedded inside [`crate::AegisubApp`].
pub struct GuiBridgeState {
    req_tx: Mutex<mpsc::Sender<BridgeUiRequest>>,
    repaint_ctx: Arc<Mutex<Option<egui::Context>>>,
    timeout: Duration,
}

impl GuiBridgeState {
    /// Create a linked `(Arc<GuiBridgeState>, mpsc::Receiver<BridgeUiRequest>)` pair.
    pub fn new() -> (Arc<Self>, mpsc::Receiver<BridgeUiRequest>) {
        Self::with_timeout(DEFAULT_BRIDGE_UI_TIMEOUT)
    }

    /// Create a pair with a custom UI response timeout (helpful for deterministic unit tests).
    pub fn with_timeout(timeout: Duration) -> (Arc<Self>, mpsc::Receiver<BridgeUiRequest>) {
        let (tx, rx) = mpsc::channel();
        let handler = Arc::new(Self {
            req_tx: Mutex::new(tx),
            repaint_ctx: Arc::new(Mutex::new(None)),
            timeout,
        });
        (handler, rx)
    }

    /// Attach the live `egui::Context` so incoming HTTP requests immediately wake the UI loop.
    pub fn set_egui_ctx(&self, ctx: egui::Context) {
        *self.repaint_ctx.lock() = Some(ctx);
    }

    fn dispatch(&self, command: BridgeUiCommand) -> Result<BridgeUiReply, String> {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        let send_res = self.req_tx.lock().send(BridgeUiRequest { command, reply_tx });
        if send_res.is_err() {
            return Err("GUI application is shutting down.".to_string());
        }
        if let Some(ref ctx) = *self.repaint_ctx.lock() {
            ctx.request_repaint();
        }
        reply_rx.recv_timeout(self.timeout).map_err(|e| match e {
            mpsc::RecvTimeoutError::Timeout => {
                "UI thread did not respond within timeout.".to_string()
            }
            mpsc::RecvTimeoutError::Disconnected => "UI thread channel closed.".to_string(),
        })
    }

    fn dispatch_json(&self, command: BridgeUiCommand) -> Value {
        match self.dispatch(command) {
            Ok(BridgeUiReply::Json(v)) => v,
            Ok(_) => make_error("Unexpected internal bridge reply variant."),
            Err(msg) => make_error(msg),
        }
    }
}

impl ControlBridgeHandler for GuiBridgeState {
    fn handle_status(&self) -> Value {
        self.dispatch_json(BridgeUiCommand::Status)
    }

    fn handle_lines_list(&self, body: &Value) -> Value {
        self.dispatch_json(BridgeUiCommand::LinesList(body.clone()))
    }

    fn handle_lines_batch_edit(&self, body: &Value) -> Value {
        self.dispatch_json(BridgeUiCommand::LinesBatchEdit(body.clone()))
    }

    fn handle_lines_select(&self, body: &Value) -> Value {
        self.dispatch_json(BridgeUiCommand::LinesSelect(body.clone()))
    }

    fn handle_styles_list(&self) -> Value {
        self.dispatch_json(BridgeUiCommand::StylesList)
    }

    fn handle_styles_upsert(&self, body: &Value) -> Value {
        self.dispatch_json(BridgeUiCommand::StylesUpsert(body.clone()))
    }

    fn handle_script_info_set(&self, body: &Value) -> Value {
        self.dispatch_json(BridgeUiCommand::ScriptInfoSet(body.clone()))
    }

    fn handle_file_open(&self, body: &Value) -> Value {
        self.dispatch_json(BridgeUiCommand::FileOpen(body.clone()))
    }

    fn handle_file_save(&self, body: &Value) -> Value {
        self.dispatch_json(BridgeUiCommand::FileSave(body.clone()))
    }

    fn handle_undo(&self) -> Value {
        self.dispatch_json(BridgeUiCommand::Undo)
    }

    fn handle_redo(&self) -> Value {
        self.dispatch_json(BridgeUiCommand::Redo)
    }

    fn handle_video_seek(&self, body: &Value) -> Value {
        self.dispatch_json(BridgeUiCommand::VideoSeek(body.clone()))
    }

    fn handle_video_capture(&self, body: &Value) -> Value {
        self.dispatch_json(BridgeUiCommand::VideoCapture(body.clone()))
    }

    fn handle_qa_check(&self, body: &Value) -> Value {
        self.dispatch_json(BridgeUiCommand::QaCheck(body.clone()))
    }

    fn handle_ai_translate(&self, body: &Value) -> Value {
        let prep = match self.dispatch(BridgeUiCommand::AiTranslatePrepare(body.clone())) {
            Ok(BridgeUiReply::TranslatePrepared(Ok(p))) => p,
            Ok(BridgeUiReply::TranslatePrepared(Err(e))) => return make_error(e),
            Ok(BridgeUiReply::Json(v)) => return v,
            Err(e) => return make_error(e),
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

        let report = match rt.block_on(service.translate_lines(&prep.config, &prep.items, None)) {
            Ok(r) => r,
            Err(e) => return make_error(e.to_string()),
        };

        if prep.dry_run {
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

        self.dispatch_json(BridgeUiCommand::AiTranslateApply {
            output_mode: prep.output_mode,
            dual_style: prep.dual_style,
            translations: report.translations,
            used_compat_fallback: report.used_compat_fallback,
        })
    }
}

/// Execute a single marshaled [`BridgeUiCommand`] directly against the live GUI [`AppContext`].
pub fn execute_bridge_command(
    cmd: BridgeUiCommand,
    ctx: &mut AppContext,
    ai_defaults: &BridgeAiConfig,
) -> BridgeUiReply {
    match cmd {
        BridgeUiCommand::Status => BridgeUiReply::Json(exec_status(ctx, ai_defaults)),
        BridgeUiCommand::LinesList(body) => BridgeUiReply::Json(exec_lines_list(ctx, &body)),
        BridgeUiCommand::LinesBatchEdit(body) => {
            BridgeUiReply::Json(exec_lines_batch_edit(ctx, &body))
        }
        BridgeUiCommand::LinesSelect(body) => BridgeUiReply::Json(exec_lines_select(ctx, &body)),
        BridgeUiCommand::StylesList => BridgeUiReply::Json(exec_styles_list(ctx)),
        BridgeUiCommand::StylesUpsert(body) => BridgeUiReply::Json(exec_styles_upsert(ctx, &body)),
        BridgeUiCommand::ScriptInfoSet(body) => {
            BridgeUiReply::Json(exec_script_info_set(ctx, &body))
        }
        BridgeUiCommand::FileOpen(body) => BridgeUiReply::Json(exec_file_open(ctx, &body)),
        BridgeUiCommand::FileSave(body) => BridgeUiReply::Json(exec_file_save(ctx, &body)),
        BridgeUiCommand::Undo => BridgeUiReply::Json(exec_undo(ctx)),
        BridgeUiCommand::Redo => BridgeUiReply::Json(exec_redo(ctx)),
        BridgeUiCommand::VideoSeek(body) => BridgeUiReply::Json(exec_video_seek(ctx, &body)),
        BridgeUiCommand::VideoCapture(body) => BridgeUiReply::Json(exec_video_capture(ctx, &body)),
        BridgeUiCommand::QaCheck(body) => BridgeUiReply::Json(exec_qa_check(ctx, &body)),
        BridgeUiCommand::AiTranslatePrepare(body) => {
            BridgeUiReply::TranslatePrepared(exec_ai_translate_prepare(ctx, ai_defaults, &body))
        }
        BridgeUiCommand::AiTranslateApply {
            output_mode,
            dual_style,
            translations,
            used_compat_fallback,
        } => BridgeUiReply::Json(exec_ai_translate_apply(
            ctx,
            output_mode,
            &dual_style,
            &translations,
            used_compat_fallback,
        )),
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

fn exec_status(ctx: &AppContext, ai_cfg: &BridgeAiConfig) -> Value {
    let file = ctx.subs.file();
    let (play_w, play_h) = file.get_resolution();
    let styles = file.get_styles();
    let mut script_info = serde_json::Map::new();
    for info in &file.info {
        script_info.insert(info.key.clone(), Value::String(info.value.clone()));
    }

    let active_row = ctx.selection.active_line_idx.map(|i| i + 1).unwrap_or(0);
    let selected_rows: Vec<usize> = ctx
        .selection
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
        json!(ctx
            .subs
            .filename()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default()),
    );
    obj.insert("modified".into(), json!(ctx.subs.is_modified()));
    obj.insert("line_count".into(), json!(file.events.len()));
    obj.insert("script_width".into(), json!(play_w));
    obj.insert("script_height".into(), json!(play_h));
    obj.insert("styles".into(), json!(styles));
    obj.insert("script_info".into(), Value::Object(script_info));
    obj.insert("active_row".into(), json!(active_row));
    obj.insert("selected_rows".into(), json!(selected_rows));

    let has_video = ctx.video.is_loaded();
    obj.insert("video_loaded".into(), json!(has_video));
    if has_video {
        if let Some(ap) = ctx.video.async_provider() {
            let prov = ap.provider();
            let frame = ctx.video.frame_n();
            obj.insert("video_width".into(), json!(prov.width()));
            obj.insert("video_height".into(), json!(prov.height()));
            obj.insert("video_frame_count".into(), json!(prov.frame_count()));
            obj.insert("video_frame".into(), json!(frame));
            obj.insert(
                "video_time_ms".into(),
                json!(ctx.video.time_at_frame(frame, TimeMode::Exact)),
            );
            obj.insert("video_fps".into(), json!(ctx.video.timecodes().fps()));
        }
    }
    obj.insert("audio_loaded".into(), json!(ctx.audio.provider().is_some()));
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

fn exec_lines_list(ctx: &AppContext, body: &Value) -> Value {
    let from_row = json_i64(body, "from", 1).max(1) as usize;
    let to_row = json_i64(body, "to", 0).max(0) as usize;
    let limit = json_i64(body, "limit", 500).max(0) as usize;
    let style_filter = json_str(body, "style", "");
    let search = json_str(body, "search", "").to_lowercase();
    let include_comments = json_bool(body, "include_comments", true);
    let selected_only = json_bool(body, "selected_only", false);

    let file = ctx.subs.file();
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
        if selected_only && !ctx.selection.is_selected(idx) {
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

fn exec_lines_batch_edit(ctx: &mut AppContext, body: &Value) -> Value {
    let Some(ops) = body.get("ops").and_then(Value::as_array) else {
        return make_error("Missing 'ops' array.");
    };
    let commit_msg = json_str(body, "commit_message", "CLI/MCP batch edit").to_string();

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
                if let Some(idx) = find_dialogue_index(ctx.subs.file(), id, row) {
                    let d = &mut ctx.subs.file_mut().events[idx];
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
                let end_ms = json_i64(item, "end_ms", (start_ms as i64) + 2000)
                    .max(start_ms as i64) as i32;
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
                    let pos = ((before_row - 1) as usize).min(ctx.subs.file().events.len());
                    ctx.subs.file_mut().events.insert(pos, d);
                } else {
                    ctx.subs.file_mut().events.push(d);
                }
                commit_flags |= CommitType::DIAG_ADDREM;
                inserted += 1;
            }
            "delete" => {
                let id = json_i64(item, "id", 0);
                let row = json_i64(item, "row", 0);
                if let Some(idx) = find_dialogue_index(ctx.subs.file(), id, row) {
                    to_delete_ids.insert(ctx.subs.file().events[idx].id);
                }
            }
            "shift" => {
                let delta_ms = json_i64(item, "delta_ms", 0);
                let sel_only = json_bool(item, "selected_only", false);
                let target_row = json_i64(item, "row", 0);
                let target_id = json_i64(item, "id", 0);
                let mut local_shifted = 0usize;
                for (idx, d) in ctx.subs.file_mut().events.iter_mut().enumerate() {
                    let row = (idx + 1) as i64;
                    if target_id > 0 && d.id as i64 != target_id {
                        continue;
                    }
                    if target_row > 0 && row != target_row {
                        continue;
                    }
                    if sel_only && !ctx.selection.is_selected(idx) {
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
        let before = ctx.subs.file().events.len();
        ctx.subs
            .file_mut()
            .events
            .retain(|d| !to_delete_ids.contains(&d.id));
        deleted = before - ctx.subs.file().events.len();
        if deleted > 0 {
            commit_flags |= CommitType::DIAG_ADDREM;
        }
    }

    if !commit_flags.is_empty() {
        ctx.subs.commit(commit_msg, commit_flags, None);
        ctx.clamp_selection();
        ctx.refresh_original_text();
        ctx.sync_subtitles_provider();
        ctx.sync_audio_timing_from_selection();
    }

    json!({
        "ok": true,
        "updated": updated,
        "inserted": inserted,
        "deleted": deleted,
        "shifted": shifted,
        "line_count": ctx.subs.file().events.len(),
    })
}

fn exec_lines_select(ctx: &mut AppContext, body: &Value) -> Value {
    let active_row = json_i64(body, "active_row", 0);
    let mut rows: Vec<i64> = body
        .get("rows")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default();
    if rows.is_empty() && active_row > 0 {
        rows.push(active_row);
    }

    let total = ctx.subs.file().events.len();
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
        ctx.selection.set_selection(new_set, new_active);
        ctx.refresh_original_text();
        ctx.sync_audio_timing_from_selection();
    }

    json!({
        "ok": true,
        "selected_count": ctx.selection.selected_indices.len(),
    })
}

fn exec_styles_list(ctx: &AppContext) -> Value {
    let arr: Vec<Value> = ctx
        .subs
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

fn exec_styles_upsert(ctx: &mut AppContext, body: &Value) -> Value {
    let name = json_str(body, "name", "").trim().to_string();
    if name.is_empty() {
        return make_error("Missing style 'name'.");
    }

    let created = ctx.subs.file().get_style(&name).is_none();
    if created {
        let mut st = AssStyle::default();
        st.name = name.clone();
        ctx.subs.file_mut().styles.push(st);
    }

    if let Some(st) = ctx.subs.file_mut().get_style_mut(&name) {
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

    ctx.subs
        .commit("CLI/MCP style update", CommitType::STYLES, None);
    ctx.sync_subtitles_provider();

    json!({
        "ok": true,
        "created": created,
        "name": name,
    })
}

fn exec_script_info_set(ctx: &mut AppContext, body: &Value) -> Value {
    let Some(map) = body.as_object() else {
        return make_error("Request body must be a JSON object.");
    };

    let mut updated = 0usize;
    for (k, v) in map {
        if let Some(val_str) = v.as_str() {
            ctx.subs.file_mut().set_script_info(k, val_str);
            updated += 1;
        }
    }
    if updated > 0 {
        ctx.subs
            .commit("CLI/MCP script info update", CommitType::SCRIPTINFO, None);
        ctx.sync_subtitles_provider();
    }

    json!({
        "ok": true,
        "updated": updated,
    })
}

fn exec_file_open(ctx: &mut AppContext, body: &Value) -> Value {
    let path_str = json_str(body, "path", "");
    if path_str.is_empty() {
        return make_error("Missing 'path'.");
    }
    let path = PathBuf::from(path_str);
    if !path.exists() {
        return make_error(format!("File does not exist: {path_str}"));
    }

    // Use the same media routes as dropping a file onto the editor.
    let extension = path.extension().and_then(|s|s.to_str()).unwrap_or_default().to_ascii_lowercase();
    let result = match extension.as_str() {
        "mp4" | "m4v" | "avi" | "mov" | "flv" | "webm" | "y4m" | "ts" | "m2ts" => ctx.load_video(path_str),
        "mkv" if json_str(body, "kind", "video") != "subtitles" => ctx.load_video(path_str),
        "wav" | "w64" | "flac" | "mp3" | "aac" | "m4a" | "ogg" | "opus" => ctx.load_audio(path_str),
        _ if ctx.subs.is_modified() => return make_error("Save the current document before opening another subtitle file."),
        _ => ctx.load_subtitles(&path, None),
    };
    match result {
        Ok(()) => json!({
            "ok": true,
            "path": path.to_string_lossy(),
            "line_count": ctx.subs.file().events.len(),
        }),
        Err(e) => make_error(e.to_string()),
    }
}

fn exec_file_save(ctx: &mut AppContext, body: &Value) -> Value {
    let path_str = json_str(body, "path", "");
    let encoding = json_str(body, "encoding", "UTF-8");

    let target = if path_str.is_empty() {
        match ctx.subs.filename() {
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

    let fps = ctx.active_framerate();
    let ext = target
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    let write_res = if ext == "ass" {
        AssSubtitleFormat::default().write_file(ctx.subs.file(), &target, &fps, Some(encoding))
    } else {
        match ctx.format_registry.get_writer(&target) {
            Ok(writer) => writer.write_file(ctx.subs.file(), &target, &fps, Some(encoding)),
            Err(e) => Err(e),
        }
    };

    if let Err(e) = write_res {
        return make_error(e.to_string());
    }

    if ext == "ass" || ext == "ssa" {
        ctx.subs.set_filename(Some(target.clone()));
        ctx.subs.mark_saved();
    }

    json!({
        "ok": true,
        "path": target.to_string_lossy(),
    })
}

fn exec_undo(ctx: &mut AppContext) -> Value {
    let undone = ctx.subs.undo();
    if undone {
        ctx.clamp_selection();
        ctx.refresh_original_text();
        ctx.sync_subtitles_provider();
        ctx.sync_audio_timing_from_selection();
    }
    json!({
        "ok": true,
        "undone": undone,
        "line_count": ctx.subs.file().events.len(),
    })
}

fn exec_redo(ctx: &mut AppContext) -> Value {
    let redone = ctx.subs.redo();
    if redone {
        ctx.clamp_selection();
        ctx.refresh_original_text();
        ctx.sync_subtitles_provider();
        ctx.sync_audio_timing_from_selection();
    }
    json!({
        "ok": true,
        "redone": redone,
        "line_count": ctx.subs.file().events.len(),
    })
}

fn exec_video_seek(ctx: &mut AppContext, body: &Value) -> Value {
    let has_frame = body.get("frame").is_some();
    let has_time = body.get("time_ms").is_some();
    let frame = json_i64(body, "frame", 0) as i32;
    let time_ms = json_i64(body, "time_ms", 0) as i32;

    if !ctx.video.is_loaded() {
        return make_error("No video is currently loaded.");
    }

    if has_frame {
        ctx.video.jump_to_frame(frame);
    } else if has_time {
        ctx.video.jump_to_time(time_ms, TimeMode::Exact);
    } else {
        return make_error("Provide 'frame' or 'time_ms'.");
    }
    ctx.sync_video_position();

    let cur = ctx.video.frame_n();
    json!({
        "ok": true,
        "frame": cur,
        "time_ms": ctx.video.time_at_frame(cur, TimeMode::Exact),
    })
}

fn exec_video_capture(ctx: &mut AppContext, body: &Value) -> Value {
    let output_path = json_str(body, "output_path", "");
    let has_frame = body.get("frame").is_some();
    let has_time = body.get("time_ms").is_some();
    let req_frame = json_i64(body, "frame", 0) as i32;
    let req_time = json_i64(body, "time_ms", 0) as i32;
    let raw = json_bool(body, "raw", false);
    let subs_only = json_bool(body, "subs_only", false);

    if !ctx.video.is_loaded() {
        return make_error("No video is currently loaded.");
    }
    if has_frame {
        ctx.video.jump_to_frame(req_frame);
    } else if has_time {
        ctx.video.jump_to_time(req_time, TimeMode::Exact);
    }
    ctx.sync_video_position();

    let cur_frame = ctx.video.frame_n();
    let cur_ms = ctx.video.time_at_frame(cur_frame, TimeMode::Exact);
    let Some(ap) = ctx.video.async_provider() else {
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
    let mut frame = match decoded {
        Ok(f) => f,
        Err(e) => return make_error(format!("Failed to decode video frame: {e}")),
    };

    if !raw || subs_only {
        ctx.subs_provider
            .render(&mut frame, cur_ms as f64 / 1000.0);
    }

    let out_path = if output_path.is_empty() {
        std::env::temp_dir().join(format!("aegisub_frame_{cur_frame}.png"))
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

fn exec_qa_check(ctx: &AppContext, body: &Value) -> Value {
    let cfg = QaCheckConfig {
        max_cps: json_f64(body, "max_cps", 22.0),
        min_dur_ms: json_i64(body, "min_dur_ms", 500) as i32,
        max_dur_ms: json_i64(body, "max_dur_ms", 7000) as i32,
        check_overlaps: json_bool(body, "check_overlaps", true),
    };
    let issues = run_qa_check(ctx.subs.file(), &cfg);
    json!({
        "ok": true,
        "issue_count": issues.len(),
        "issues": issues,
    })
}

fn exec_ai_translate_prepare(
    ctx: &AppContext,
    defaults: &BridgeAiConfig,
    body: &Value,
) -> Result<AiTranslatePrepared, String> {
    let target_lang = json_str(body, "target_language", &defaults.target_language).to_string();
    let source_lang = json_str(body, "source_language", "Auto-detect").to_string();
    let base_url_raw = json_str(body, "base_url", "");
    let base_url = if base_url_raw.is_empty() {
        defaults.base_url.clone()
    } else {
        base_url_raw.to_string()
    };
    let model_raw = json_str(body, "model", "");
    let model = sanitize_model_id(if model_raw.is_empty() {
        &defaults.model
    } else {
        model_raw
    });
    // A caller selecting a different destination must supply its own credentials.
    let session_key = if base_url.trim_end_matches('/') == defaults.base_url.trim_end_matches('/') {
        get_session_api_key()
    } else { String::new() };
    let api_key = body
        .get("api_key")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(ToString::to_string)
        .or_else(|| {
            if session_key.trim().is_empty() {
                None
            } else {
                Some(session_key)
            }
        });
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

    let items: Vec<TranslateItem> = ctx
        .subs
        .file()
        .events
        .iter()
        .enumerate()
        .filter(|(idx, d)| {
            !d.comment
                && (!selected_only || ctx.selection.is_selected(*idx))
                && !d.get_stripped_text().trim().is_empty()
        })
        .map(|(_, d)| TranslateItem {
            id: d.id as i64,
            text: d.text.clone(),
            style: d.style.clone(),
            actor: d.actor.clone(),
        })
        .collect();

    if items.is_empty() {
        return Err("No translatable lines found.".to_string());
    }

    let config = TranslateConfig {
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

    Ok(AiTranslatePrepared {
        config,
        items,
        dry_run,
        output_mode,
        dual_style,
    })
}

fn exec_ai_translate_apply(
    ctx: &mut AppContext,
    output_mode: TranslateOutputMode,
    dual_style: &str,
    translations: &[TranslatedLine],
    used_compat_fallback: bool,
) -> Value {
    let by_id: BTreeMap<i64, &TranslatedLine> = translations.iter().map(|t| (t.id, t)).collect();

    if !translations.iter().all(|item| ctx.subs.file().events.iter().any(|line|
        line.id as i64 == item.id && line.text == item.original_raw)) {
        return make_error("Subtitle text changed during translation. Refresh the selection and retry.");
    }
    let mut applied = 0usize;
    let is_dual = output_mode == TranslateOutputMode::DualTrack;

    if is_dual {
        let mut new_events = Vec::with_capacity(ctx.subs.file().events.len() + by_id.len());
        for ev in ctx.subs.file().events.iter() {
            new_events.push(ev.clone());
            if let Some(tr) = by_id.get(&(ev.id as i64)) {
                let mut dup = ev.duplicate();
                if !dual_style.is_empty() {
                    dup.style = dual_style.to_string();
                }
                if dup.actor.is_empty() {
                    dup.actor = "translation".to_string();
                }
                dup.text = tr.formatted_output.clone();
                new_events.push(dup);
                applied += 1;
            }
        }
        ctx.subs.file_mut().events = new_events;
    } else {
        for ev in ctx.subs.file_mut().events.iter_mut() {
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
        ctx.subs.commit("AI translate subtitles", flags, None);
        ctx.clamp_selection();
        ctx.refresh_original_text();
        ctx.sync_subtitles_provider();
    }

    json!({
        "ok": true,
        "applied": applied,
        "used_compat_fallback": used_compat_fallback,
        "line_count": ctx.subs.file().events.len(),
    })
}
