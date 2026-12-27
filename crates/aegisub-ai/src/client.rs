//! Async HTTP client for OpenAI-compatible chat completions, Whisper ASR transcription,
//! multimodal audio chat (Gemini native + OpenAI `input_audio`), and local forced aligners.

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine as _;
use reqwest::header::ACCEPT;
use reqwest::multipart::{Form, Part};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use thiserror::Error;
use tracing::{debug, warn};

use crate::presets::{
    audio_transcriptions_url, chat_completions_url, gemini_generate_content_url,
    is_deepseek_endpoint, is_gemini_native_endpoint, is_local_endpoint, is_openai_o_series,
    is_qwen_thinking_capable, is_reasoning_model_id, local_aligner_url, models_url,
    resolve_api_key,
};

/// Errors produced by `AiClient` and higher-level AI services.
#[derive(Debug, Error)]
pub enum AiError {
    #[error("invalid configuration: {0}")]
    InvalidConfig(String),
    #[error("API key is required for remote endpoint: {0}")]
    MissingApiKey(String),
    #[error("request cancelled by user")]
    Cancelled,
    #[error("HTTP {status}: {body}")]
    HttpStatus { status: u16, body: String },
    #[error("network/transport error: {0}")]
    Transport(#[from] reqwest::Error),
    #[error("unexpected response format: {0}")]
    InvalidResponse(String),
    #[error("JSON parse error: {0}")]
    Json(#[from] serde_json::Error),
}

/// A single message in a chat completion request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

impl ChatMessage {
    pub fn new(role: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: role.into(),
            content: content.into(),
        }
    }

    pub fn system(content: impl Into<String>) -> Self {
        Self::new("system", content)
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self::new("user", content)
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self::new("assistant", content)
    }
}

/// Request payload for `AiClient::chat_completion`.
#[derive(Debug, Clone)]
pub struct ChatRequest {
    pub base_url: String,
    pub api_key: Option<String>,
    pub model: String,
    pub messages: Vec<ChatMessage>,
    pub temperature: f64,
    pub max_tokens: u32,
    pub thinking: bool,
    pub json_mode: bool,
    pub strip_thinking_tags: bool,
    pub timeout_seconds: u64,
    pub cancel_flag: Option<Arc<AtomicBool>>,
}

impl Default for ChatRequest {
    fn default() -> Self {
        Self {
            base_url: String::new(),
            api_key: None,
            model: String::new(),
            messages: Vec::new(),
            temperature: 0.7,
            max_tokens: 2048,
            thinking: false,
            json_mode: false,
            strip_thinking_tags: false,
            timeout_seconds: 120,
            cancel_flag: None,
        }
    }
}

/// Parsed response from a chat completion or multimodal audio chat call.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatResponse {
    pub content: String,
    pub reasoning: String,
    pub raw_body: String,
    pub http_status: u16,
    pub used_compat_fallback: bool,
    pub compat_note: String,
}

/// Word-level timestamp extracted from Whisper ASR verbose JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimedWord {
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
}

/// Segment-level timestamp extracted from Whisper ASR verbose JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimedSegment {
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
    pub words: Vec<TimedWord>,
}

/// Request payload for `AiClient::transcribe_audio_whisper`.
#[derive(Debug, Clone)]
pub struct WhisperTranscriptionRequest {
    pub base_url: String,
    pub api_key: Option<String>,
    pub model: String,
    pub wav_bytes: Vec<u8>,
    pub filename: String,
    /// ISO-639-1 language code (e.g. `"zh"`, `"en"`, `"ja"`), or `None` for auto-detect.
    pub language: Option<String>,
    pub prompt: Option<String>,
    pub word_timestamps: bool,
    pub timeout_seconds: u64,
    pub cancel_flag: Option<Arc<AtomicBool>>,
}

impl Default for WhisperTranscriptionRequest {
    fn default() -> Self {
        Self {
            base_url: String::new(),
            api_key: None,
            model: "whisper-1".to_string(),
            wav_bytes: Vec::new(),
            filename: "chunk.wav".to_string(),
            language: None,
            prompt: None,
            word_timestamps: false,
            timeout_seconds: 300,
            cancel_flag: None,
        }
    }
}

/// Parsed Whisper ASR transcription result.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WhisperTranscriptionResponse {
    pub full_text: String,
    pub segments: Vec<TimedSegment>,
    pub words: Vec<TimedWord>,
    pub raw_body: String,
    pub http_status: u16,
}

/// Request payload for `AiClient::chat_completion_with_audio`.
#[derive(Debug, Clone)]
pub struct MultimodalAudioRequest {
    pub base_url: String,
    pub api_key: Option<String>,
    pub model: String,
    pub prompt: String,
    pub wav_bytes: Vec<u8>,
    pub temperature: f64,
    pub max_tokens: u32,
    pub timeout_seconds: u64,
    pub cancel_flag: Option<Arc<AtomicBool>>,
}

impl Default for MultimodalAudioRequest {
    fn default() -> Self {
        Self {
            base_url: String::new(),
            api_key: None,
            model: String::new(),
            prompt: String::new(),
            wav_bytes: Vec::new(),
            temperature: 0.2,
            max_tokens: 8192,
            timeout_seconds: 300,
            cancel_flag: None,
        }
    }
}

/// Request payload for `AiClient::run_local_forced_aligner`.
#[derive(Debug, Clone)]
pub struct LocalAlignerRequest {
    pub base_url: String,
    pub transcript: String,
    pub wav_bytes: Vec<u8>,
    pub language: Option<String>,
    pub word_timing: bool,
    pub timeout_seconds: u64,
    pub cancel_flag: Option<Arc<AtomicBool>>,
}

impl Default for LocalAlignerRequest {
    fn default() -> Self {
        Self {
            base_url: "http://127.0.0.1:17890".to_string(),
            transcript: String::new(),
            wav_bytes: Vec::new(),
            language: None,
            word_timing: false,
            timeout_seconds: 300,
            cancel_flag: None,
        }
    }
}

/// Compatibility flags controlled by the 3-attempt auto-compat fallback loop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompatFlags {
    pub send_temperature: bool,
    pub use_max_completion_tokens: bool,
    pub send_max_tokens: bool,
    pub send_reasoning_effort: bool,
    pub send_deepseek_thinking: bool,
    pub send_enable_thinking: bool,
    pub send_json_mode: bool,
}

impl CompatFlags {
    /// Compute initial compatibility flags from request parameters, endpoint URL, and model ID.
    pub fn initial_for(req: &ChatRequest) -> Self {
        let mut flags = Self {
            send_temperature: true,
            use_max_completion_tokens: false,
            send_max_tokens: true,
            send_reasoning_effort: false,
            send_deepseek_thinking: false,
            send_enable_thinking: false,
            send_json_mode: req.json_mode,
        };

        if is_reasoning_model_id(&req.model) && is_openai_o_series(&req.model) {
            flags.send_temperature = false;
            flags.use_max_completion_tokens = true;
        }
        if req.thinking {
            flags.send_reasoning_effort = true;
            if is_deepseek_endpoint(&req.base_url) {
                flags.send_deepseek_thinking = true;
            }
        }
        if is_qwen_thinking_capable(&req.base_url, &req.model) {
            flags.send_enable_thinking = true;
        }
        flags
    }

    /// Adjust compatibility flags in response to an HTTP 400/422 error message.
    /// Returns `true` if any flag was modified and the request should be retried.
    pub fn apply_error_fallback(&mut self, error_body: &str, compat_note: &mut String) -> bool {
        let lower_err = error_body.to_ascii_lowercase();
        let mut adjusted = false;

        if !self.use_max_completion_tokens && lower_err.contains("max_completion_tokens") {
            self.use_max_completion_tokens = true;
            adjusted = true;
            compat_note.push_str("switched to max_completion_tokens; ");
        }
        if self.send_temperature && lower_err.contains("temperature") {
            self.send_temperature = false;
            adjusted = true;
            compat_note.push_str("omitted temperature; ");
        }
        if self.send_reasoning_effort
            && (lower_err.contains("reasoning_effort") || lower_err.contains("reasoning"))
        {
            self.send_reasoning_effort = false;
            adjusted = true;
            compat_note.push_str("omitted reasoning_effort; ");
        }
        if self.send_deepseek_thinking && lower_err.contains("thinking") {
            self.send_deepseek_thinking = false;
            adjusted = true;
            compat_note.push_str("omitted thinking; ");
        }
        if self.send_enable_thinking && lower_err.contains("enable_thinking") {
            self.send_enable_thinking = false;
            adjusted = true;
            compat_note.push_str("omitted enable_thinking; ");
        }
        if self.send_json_mode
            && (lower_err.contains("response_format") || lower_err.contains("json_object"))
        {
            self.send_json_mode = false;
            adjusted = true;
            compat_note.push_str("disabled response_format json_object; ");
        }
        if !adjusted
            && (self.send_reasoning_effort
                || self.send_deepseek_thinking
                || self.send_enable_thinking
                || self.send_json_mode)
        {
            // Broad safe retry: strip optional extension parameters.
            self.send_reasoning_effort = false;
            self.send_deepseek_thinking = false;
            self.send_enable_thinking = false;
            self.send_json_mode = false;
            adjusted = true;
            compat_note.push_str("stripped optional params; ");
        }
        adjusted
    }
}

/// Build the JSON payload for an OpenAI-compatible chat completion request.
pub fn build_chat_body(req: &ChatRequest, flags: &CompatFlags) -> Value {
    let mut obj = Map::new();
    obj.insert("model".to_string(), Value::String(req.model.clone()));
    obj.insert(
        "messages".to_string(),
        Value::Array(
            req.messages
                .iter()
                .map(|m| {
                    json!({
                        "role": m.role,
                        "content": m.content,
                    })
                })
                .collect(),
        ),
    );

    if flags.send_temperature {
        obj.insert("temperature".to_string(), json!(req.temperature));
    }
    if flags.send_max_tokens && req.max_tokens > 0 {
        if flags.use_max_completion_tokens {
            obj.insert("max_completion_tokens".to_string(), json!(req.max_tokens));
        } else {
            obj.insert("max_tokens".to_string(), json!(req.max_tokens));
        }
    }
    if flags.send_json_mode {
        obj.insert("response_format".to_string(), json!({ "type": "json_object" }));
    }
    if flags.send_reasoning_effort {
        obj.insert(
            "reasoning_effort".to_string(),
            Value::String("low".to_string()),
        );
    }
    if flags.send_deepseek_thinking {
        obj.insert("thinking".to_string(), json!({ "type": "enabled" }));
    }
    if flags.send_enable_thinking {
        obj.insert("enable_thinking".to_string(), Value::Bool(req.thinking));
    }

    Value::Object(obj)
}

/// UTF-8-safe byte truncation helper (MSRV 1.80 compatible).
pub(crate) fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Remove `<think>...</think>` blocks (and any trailing unclosed `<think>...`) and trim.
pub fn strip_think_blocks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pos = 0usize;
    while pos < text.len() {
        match text[pos..].find("<think>") {
            None => {
                out.push_str(&text[pos..]);
                break;
            }
            Some(rel_open) => {
                let open = pos + rel_open;
                out.push_str(&text[pos..open]);
                let after_open = open + "<think>".len();
                match text[after_open..].find("</think>") {
                    None => break,
                    Some(rel_close) => {
                        pos = after_open + rel_close + "</think>".len();
                    }
                }
            }
        }
    }
    out.trim().to_string()
}

/// Strip leading/trailing Markdown code fences (e.g. ```` ```json ... ``` ````).
pub fn strip_markdown_fences(text: &str) -> String {
    let mut s = text.trim();
    if s.starts_with("```") {
        if let Some(nl) = s.find('\n') {
            s = &s[nl + 1..];
        }
        if let Some(end_fence) = s.rfind("```") {
            s = &s[..end_fence];
        }
    }
    s.trim().to_string()
}

/// Extract `(content, reasoning)` from an OpenAI-compatible chat completion JSON response.
/// Supports both string `message.content` and array-of-parts `[{"type": "text", "text": "..."}]`,
/// as well as `message.reasoning_content`.
pub fn extract_content_from_chat_json(raw_json: &str) -> Option<(String, String)> {
    let root: Value = serde_json::from_str(raw_json).ok()?;
    let choices = root.get("choices")?.as_array()?;
    let first = choices.first()?.as_object()?;
    let msg = first.get("message")?.as_object()?;

    let reasoning = msg
        .get("reasoning_content")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();

    let mut content = String::new();
    if let Some(cval) = msg.get("content") {
        if let Some(s) = cval.as_str() {
            content.push_str(s);
        } else if let Some(parts) = cval.as_array() {
            for part in parts {
                if let Some(txt) = part.get("text").and_then(Value::as_str) {
                    content.push_str(txt);
                }
            }
        }
    }

    if !content.is_empty() || !reasoning.is_empty() {
        Some((content, reasoning))
    } else {
        None
    }
}

/// Extract concatenated text parts from a native Google Gemini `generateContent` JSON response.
pub fn extract_gemini_native_content(raw_json: &str) -> Option<String> {
    let root: Value = serde_json::from_str(raw_json).ok()?;
    let parts = root
        .get("candidates")?
        .as_array()?
        .first()?
        .get("content")?
        .get("parts")?
        .as_array()?;

    let mut content = String::new();
    for part in parts {
        if let Some(txt) = part.get("text").and_then(Value::as_str) {
            if !content.is_empty() {
                content.push('\n');
            }
            content.push_str(txt);
        }
    }

    if content.is_empty() {
        None
    } else {
        Some(content)
    }
}

/// Parse an OpenAI-compatible `GET /models` JSON payload into sorted, unique model IDs.
pub fn parse_models_list_json(raw_json: &str) -> Option<Vec<String>> {
    let root: Value = serde_json::from_str(raw_json).ok()?;
    let data = root.get("data")?.as_array()?;

    let mut models: Vec<String> = Vec::new();
    for item in data {
        if let Some(id) = item.get("id").and_then(Value::as_str) {
            let trimmed = id.trim();
            if !trimmed.is_empty() {
                models.push(trimmed.to_string());
            }
        }
    }
    models.sort();
    models.dedup();
    if models.is_empty() {
        None
    } else {
        Some(models)
    }
}

fn json_number_as_f64(v: &Value) -> Option<f64> {
    if let Some(f) = v.as_f64() {
        return Some(f);
    }
    if let Some(i) = v.as_i64() {
        return Some(i as f64);
    }
    if let Some(u) = v.as_u64() {
        return Some(u as f64);
    }
    if let Some(s) = v.as_str() {
        return s.trim().parse::<f64>().ok();
    }
    None
}

fn parse_whisper_word(obj: &Map<String, Value>) -> Option<TimedWord> {
    let text = obj
        .get("word")
        .or_else(|| obj.get("text"))
        .and_then(Value::as_str)?;
    if text.is_empty() {
        return None;
    }
    let s_sec = json_number_as_f64(obj.get("start")?)?;
    let e_sec = obj
        .get("end")
        .and_then(json_number_as_f64)
        .unwrap_or(s_sec + 0.1);

    let start_ms = ((s_sec * 1000.0) + 0.5).floor() as i64;
    let start_ms = start_ms.max(0);
    let end_ms = (((e_sec * 1000.0) + 0.5).floor() as i64).max(start_ms);

    Some(TimedWord {
        start_ms,
        end_ms,
        text: text.to_string(),
    })
}

/// Parse a Whisper `verbose_json` response into full text, segments, and word timestamps (ms).
pub fn parse_whisper_verbose_json(raw_json: &str) -> Option<WhisperTranscriptionResponse> {
    let root: Value = serde_json::from_str(raw_json).ok()?;
    let obj = root.as_object()?;

    let mut out = WhisperTranscriptionResponse {
        full_text: obj
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        ..Default::default()
    };

    if let Some(words_arr) = obj.get("words").and_then(Value::as_array) {
        for item in words_arr {
            if let Some(wo) = item.as_object() {
                if let Some(w) = parse_whisper_word(wo) {
                    out.words.push(w);
                }
            }
        }
    }

    let collect_top_words = out.words.is_empty();

    if let Some(segs_arr) = obj.get("segments").and_then(Value::as_array) {
        for item in segs_arr {
            let Some(so) = item.as_object() else {
                continue;
            };
            let Some(raw_text) = so.get("text").and_then(Value::as_str) else {
                continue;
            };
            let trimmed_text = raw_text.trim();
            if trimmed_text.is_empty() {
                continue;
            }
            let Some(s_sec) = so.get("start").and_then(json_number_as_f64) else {
                continue;
            };
            let Some(e_sec) = so.get("end").and_then(json_number_as_f64) else {
                continue;
            };

            let start_ms = (((s_sec * 1000.0) + 0.5).floor() as i64).max(0);
            let end_ms = (((e_sec * 1000.0) + 0.5).floor() as i64).max(start_ms + 100);

            let mut seg_words = Vec::new();
            if let Some(w_arr) = so.get("words").and_then(Value::as_array) {
                for wi in w_arr {
                    if let Some(wo) = wi.as_object() {
                        if let Some(w) = parse_whisper_word(wo) {
                            if collect_top_words {
                                out.words.push(w.clone());
                            }
                            seg_words.push(w);
                        }
                    }
                }
            }

            out.segments.push(TimedSegment {
                start_ms,
                end_ms,
                text: trimmed_text.to_string(),
                words: seg_words,
            });
        }
    }

    if !out.segments.is_empty() || !out.words.is_empty() || !out.full_text.is_empty() {
        Some(out)
    } else {
        None
    }
}

fn is_cancelled(flag: Option<&Arc<AtomicBool>>) -> bool {
    flag.map_or(false, |f| f.load(Ordering::Relaxed))
}

async fn run_cancellable<F, T, E>(
    fut: F,
    cancel_flag: Option<&Arc<AtomicBool>>,
) -> Result<T, AiError>
where
    F: Future<Output = Result<T, E>>,
    E: Into<AiError>,
{
    if is_cancelled(cancel_flag) {
        return Err(AiError::Cancelled);
    }
    match cancel_flag {
        Some(flag) => {
            let flag_clone = Arc::clone(flag);
            let cancel_fut = async move {
                loop {
                    if flag_clone.load(Ordering::Relaxed) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            };
            tokio::select! {
                biased;
                _ = cancel_fut => Err(AiError::Cancelled),
                res = fut => res.map_err(Into::into),
            }
        }
        None => fut.await.map_err(Into::into),
    }
}

/// Reusable async AI HTTP client built on `reqwest` (rustls).
#[derive(Debug, Clone)]
pub struct AiClient {
    http: reqwest::Client,
}

impl AiClient {
    /// Construct a new `AiClient` with rustls TLS and a 20s connect timeout.
    pub fn new() -> Result<Self, AiError> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(20))
            .build()?;
        Ok(Self { http })
    }

    /// Construct an `AiClient` wrapping an existing `reqwest::Client`.
    pub fn with_client(http: reqwest::Client) -> Self {
        Self { http }
    }

    /// Borrow the underlying `reqwest::Client`.
    pub fn inner(&self) -> &reqwest::Client {
        &self.http
    }

    /// Execute an OpenAI-compatible chat completion with automatic 3-attempt parameter
    /// compatibility fallback on HTTP 400/422.
    pub async fn chat_completion(&self, req: &ChatRequest) -> Result<ChatResponse, AiError> {
        if req.base_url.trim().is_empty() {
            return Err(AiError::InvalidConfig("AI Base URL is empty.".to_string()));
        }
        if req.model.trim().is_empty() {
            return Err(AiError::InvalidConfig("AI Model ID is empty.".to_string()));
        }
        let api_key = resolve_api_key(&req.base_url, req.api_key.as_deref());
        if api_key.is_none() && !is_local_endpoint(&req.base_url) {
            return Err(AiError::MissingApiKey(req.base_url.clone()));
        }

        let url = chat_completions_url(&req.base_url);
        let timeout = Duration::from_secs(if req.timeout_seconds > 0 {
            req.timeout_seconds
        } else {
            120
        });
        let mut flags = CompatFlags::initial_for(req);
        let mut used_compat_fallback = false;
        let mut compat_note = String::new();

        for attempt in 0..3 {
            let body = build_chat_body(req, &flags);
            debug!(%url, attempt, model = %req.model, "Sending AI chat completion request");

            let mut builder = self
                .http
                .post(&url)
                .timeout(timeout)
                .header(ACCEPT, "application/json")
                .json(&body);
            if let Some(ref key) = api_key {
                builder = builder.bearer_auth(key);
            }

            let resp = run_cancellable(builder.send(), req.cancel_flag.as_ref()).await?;
            let status = resp.status().as_u16();
            let raw = run_cancellable(resp.text(), req.cancel_flag.as_ref()).await?;

            if (200..300).contains(&status) {
                let Some((mut content, reasoning)) = extract_content_from_chat_json(&raw) else {
                    return Err(AiError::InvalidResponse(format!(
                        "Unexpected AI response format: {}",
                        truncate_utf8(&raw, 600)
                    )));
                };
                if req.strip_thinking_tags {
                    content = strip_think_blocks(&content);
                }
                return Ok(ChatResponse {
                    content,
                    reasoning,
                    raw_body: raw,
                    http_status: status,
                    used_compat_fallback,
                    compat_note,
                });
            }

            if (status == 400 || status == 422)
                && attempt < 2
                && flags.apply_error_fallback(&raw, &mut compat_note)
            {
                used_compat_fallback = true;
                warn!(status, attempt, note = %compat_note, "Retrying chat completion with compat fallback");
                continue;
            }

            return Err(AiError::HttpStatus {
                status,
                body: truncate_utf8(&raw, 1000).to_string(),
            });
        }

        Err(AiError::InvalidResponse(
            "Exhausted chat completion retry attempts.".to_string(),
        ))
    }

    /// Transcribe WAV audio via an OpenAI/Whisper-compatible `/audio/transcriptions` endpoint.
    /// Automatically retries once without `timestamp_granularities[]` on HTTP 400/422.
    pub async fn transcribe_audio_whisper(
        &self,
        req: &WhisperTranscriptionRequest,
    ) -> Result<WhisperTranscriptionResponse, AiError> {
        if req.base_url.trim().is_empty() {
            return Err(AiError::InvalidConfig("ASR Base URL is empty.".to_string()));
        }
        if req.wav_bytes.is_empty() {
            return Err(AiError::InvalidConfig("Audio buffer is empty.".to_string()));
        }
        let api_key = resolve_api_key(&req.base_url, req.api_key.as_deref());
        if api_key.is_none() && !is_local_endpoint(&req.base_url) {
            return Err(AiError::MissingApiKey(req.base_url.clone()));
        }

        let url = audio_transcriptions_url(&req.base_url);
        let timeout = Duration::from_secs(if req.timeout_seconds > 0 {
            req.timeout_seconds
        } else {
            300
        });
        let filename = if req.filename.is_empty() {
            "chunk.wav".to_string()
        } else {
            req.filename.clone()
        };
        let model = if req.model.trim().is_empty() {
            "whisper-1".to_string()
        } else {
            req.model.clone()
        };

        let build_form = |include_granularities: bool| -> Result<Form, AiError> {
            let file_part = Part::bytes(req.wav_bytes.clone())
                .file_name(filename.clone())
                .mime_str("audio/wav")?;
            let mut form = Form::new()
                .part("file", file_part)
                .text("model", model.clone())
                .text("response_format", "verbose_json");
            if let Some(ref lang) = req.language {
                if !lang.trim().is_empty() {
                    form = form.text("language", lang.clone());
                }
            }
            if include_granularities {
                if let Some(ref prompt) = req.prompt {
                    if !prompt.trim().is_empty() {
                        form = form.text("prompt", prompt.clone());
                    }
                }
                if req.word_timestamps {
                    form = form
                        .text("timestamp_granularities[]", "word")
                        .text("timestamp_granularities[]", "segment");
                } else {
                    form = form.text("timestamp_granularities[]", "segment");
                }
            }
            Ok(form)
        };

        let mut last_status = 0u16;
        let mut last_raw = String::new();

        for attempt in 0..2 {
            let form = build_form(attempt == 0)?;
            let mut builder = self
                .http
                .post(&url)
                .timeout(timeout)
                .header(ACCEPT, "application/json")
                .multipart(form);
            if let Some(ref key) = api_key {
                builder = builder.bearer_auth(key);
            }

            let resp = run_cancellable(builder.send(), req.cancel_flag.as_ref()).await?;
            let status = resp.status().as_u16();
            let raw = run_cancellable(resp.text(), req.cancel_flag.as_ref()).await?;

            if (200..300).contains(&status) {
                let Some(mut parsed) = parse_whisper_verbose_json(&raw) else {
                    return Err(AiError::InvalidResponse(format!(
                        "Unexpected ASR response format: {}",
                        truncate_utf8(&raw, 600)
                    )));
                };
                parsed.http_status = status;
                parsed.raw_body = raw;
                return Ok(parsed);
            }

            last_status = status;
            last_raw = raw;
            if (status == 400 || status == 422) && attempt == 0 {
                warn!(
                    status,
                    "Whisper transcription rejected granularities; retrying without timestamp_granularities[]"
                );
                continue;
            }
            break;
        }

        Err(AiError::HttpStatus {
            status: last_status,
            body: truncate_utf8(&last_raw, 1000).to_string(),
        })
    }

    /// Send WAV audio + prompt to either Google Gemini native `generateContent` (`inlineData` +
    /// `x-goog-api-key`) or an OpenAI/OpenRouter-compatible endpoint (`input_audio`).
    pub async fn chat_completion_with_audio(
        &self,
        req: &MultimodalAudioRequest,
    ) -> Result<ChatResponse, AiError> {
        if req.base_url.trim().is_empty() || req.model.trim().is_empty() {
            return Err(AiError::InvalidConfig(
                "Audio AI Base URL or Model ID is empty.".to_string(),
            ));
        }
        if req.wav_bytes.is_empty() {
            return Err(AiError::InvalidConfig("Audio buffer is empty.".to_string()));
        }
        let api_key = resolve_api_key(&req.base_url, req.api_key.as_deref());
        if api_key.is_none() && !is_local_endpoint(&req.base_url) {
            return Err(AiError::MissingApiKey(req.base_url.clone()));
        }

        let b64 = BASE64_STANDARD.encode(&req.wav_bytes);
        let timeout = Duration::from_secs(if req.timeout_seconds > 0 {
            req.timeout_seconds
        } else {
            300
        });

        if is_gemini_native_endpoint(&req.base_url) {
            let url = gemini_generate_content_url(&req.base_url, &req.model);
            let mut gen_cfg = Map::new();
            gen_cfg.insert("temperature".to_string(), json!(req.temperature));
            if req.max_tokens > 0 {
                gen_cfg.insert("maxOutputTokens".to_string(), json!(req.max_tokens));
            }
            let body = json!({
                "contents": [{
                    "role": "user",
                    "parts": [
                        { "text": req.prompt },
                        {
                            "inlineData": {
                                "mimeType": "audio/wav",
                                "data": b64
                            }
                        }
                    ]
                }],
                "generationConfig": Value::Object(gen_cfg),
            });

            let mut builder = self
                .http
                .post(&url)
                .timeout(timeout)
                .header(ACCEPT, "application/json")
                .json(&body);
            if let Some(ref key) = api_key {
                builder = builder.header("x-goog-api-key", key);
            }

            let resp = run_cancellable(builder.send(), req.cancel_flag.as_ref()).await?;
            let status = resp.status().as_u16();
            let raw = run_cancellable(resp.text(), req.cancel_flag.as_ref()).await?;

            if !(200..300).contains(&status) {
                return Err(AiError::HttpStatus {
                    status,
                    body: truncate_utf8(&raw, 1000).to_string(),
                });
            }

            let Some(content) = extract_gemini_native_content(&raw) else {
                return Err(AiError::InvalidResponse(format!(
                    "Unexpected Gemini multimodal response: {}",
                    truncate_utf8(&raw, 600)
                )));
            };

            return Ok(ChatResponse {
                content: strip_think_blocks(&content),
                reasoning: String::new(),
                raw_body: raw,
                http_status: status,
                used_compat_fallback: false,
                compat_note: String::new(),
            });
        }

        // OpenAI / OpenRouter compatible multimodal chat completions with `input_audio`.
        let url = chat_completions_url(&req.base_url);
        let mut send_temp = true;
        let mut send_max = true;
        let mut used_compat_fallback = false;

        for attempt in 0..2 {
            let mut obj = Map::new();
            obj.insert("model".to_string(), Value::String(req.model.clone()));
            obj.insert(
                "messages".to_string(),
                json!([{
                    "role": "user",
                    "content": [
                        { "type": "text", "text": req.prompt },
                        {
                            "type": "input_audio",
                            "input_audio": {
                                "data": b64,
                                "format": "wav"
                            }
                        }
                    ]
                }]),
            );
            if send_temp {
                obj.insert("temperature".to_string(), json!(req.temperature));
            }
            if send_max && req.max_tokens > 0 {
                obj.insert("max_tokens".to_string(), json!(req.max_tokens));
            }
            let body = Value::Object(obj);

            let mut builder = self
                .http
                .post(&url)
                .timeout(timeout)
                .header(ACCEPT, "application/json")
                .json(&body);
            if let Some(ref key) = api_key {
                builder = builder.bearer_auth(key);
            }

            let resp = run_cancellable(builder.send(), req.cancel_flag.as_ref()).await?;
            let status = resp.status().as_u16();
            let raw = run_cancellable(resp.text(), req.cancel_flag.as_ref()).await?;

            if (200..300).contains(&status) {
                let Some((content, reasoning)) = extract_content_from_chat_json(&raw) else {
                    return Err(AiError::InvalidResponse(format!(
                        "Unexpected multimodal audio chat response: {}",
                        truncate_utf8(&raw, 600)
                    )));
                };
                return Ok(ChatResponse {
                    content: strip_think_blocks(&content),
                    reasoning,
                    raw_body: raw,
                    http_status: status,
                    used_compat_fallback,
                    compat_note: if used_compat_fallback {
                        "omitted temperature and max_tokens; ".to_string()
                    } else {
                        String::new()
                    },
                });
            }

            if (status == 400 || status == 422) && attempt == 0 {
                send_temp = false;
                send_max = false;
                used_compat_fallback = true;
                continue;
            }

            return Err(AiError::HttpStatus {
                status,
                body: truncate_utf8(&raw, 1000).to_string(),
            });
        }

        Err(AiError::InvalidResponse(
            "Exhausted multimodal audio chat retry attempts.".to_string(),
        ))
    }

    /// Submit audio + transcript to a local forced aligner HTTP service (`POST /align`).
    pub async fn run_local_forced_aligner(
        &self,
        req: &LocalAlignerRequest,
    ) -> Result<String, AiError> {
        if req.base_url.trim().is_empty() {
            return Err(AiError::InvalidConfig(
                "Local aligner URL is empty.".to_string(),
            ));
        }
        if req.wav_bytes.is_empty() {
            return Err(AiError::InvalidConfig("Audio buffer is empty.".to_string()));
        }

        let url = local_aligner_url(&req.base_url);
        let timeout = Duration::from_secs(if req.timeout_seconds > 0 {
            req.timeout_seconds
        } else {
            300
        });

        let audio_part = Part::bytes(req.wav_bytes.clone())
            .file_name("chunk.wav")
            .mime_str("audio/wav")?;
        let mut form = Form::new()
            .part("audio", audio_part)
            .text("transcript", req.transcript.clone())
            .text("word_timing", if req.word_timing { "true" } else { "false" });
        if let Some(ref lang) = req.language {
            if !lang.trim().is_empty() {
                form = form.text("language", lang.clone());
            }
        }

        let builder = self
            .http
            .post(&url)
            .timeout(timeout)
            .header(ACCEPT, "application/json, text/plain")
            .multipart(form);

        let resp = run_cancellable(builder.send(), req.cancel_flag.as_ref()).await?;
        let status = resp.status().as_u16();
        let raw = run_cancellable(resp.text(), req.cancel_flag.as_ref()).await?;

        if !(200..300).contains(&status) {
            return Err(AiError::HttpStatus {
                status,
                body: truncate_utf8(&raw, 1000).to_string(),
            });
        }

        let trimmed = raw.trim();
        if trimmed.starts_with('{') {
            if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
                if let Some(lrc) = val
                    .get("lrc")
                    .or_else(|| val.get("text"))
                    .and_then(Value::as_str)
                {
                    if !lrc.is_empty() {
                        return Ok(lrc.to_string());
                    }
                }
            }
        }

        if trimmed.is_empty() {
            return Err(AiError::InvalidResponse(
                "Local aligner returned an empty response.".to_string(),
            ));
        }
        Ok(trimmed.to_string())
    }

    /// Fetch available model IDs from `GET /models`, sorted and deduplicated.
    pub async fn fetch_models(
        &self,
        base_url: &str,
        api_key: Option<&str>,
        timeout_seconds: u64,
    ) -> Result<Vec<String>, AiError> {
        if base_url.trim().is_empty() {
            return Err(AiError::InvalidConfig("AI Base URL is empty.".to_string()));
        }
        let resolved = resolve_api_key(base_url, api_key);
        if resolved.is_none() && !is_local_endpoint(base_url) {
            return Err(AiError::MissingApiKey(base_url.to_string()));
        }

        let url = models_url(base_url);
        let timeout = Duration::from_secs(if timeout_seconds > 0 {
            timeout_seconds
        } else {
            20
        });

        let mut builder = self
            .http
            .get(&url)
            .timeout(timeout)
            .header(ACCEPT, "application/json");
        if let Some(ref key) = resolved {
            builder = builder.bearer_auth(key);
        }

        let resp = builder.send().await?;
        let status = resp.status().as_u16();
        let raw = resp.text().await?;

        if !(200..300).contains(&status) {
            return Err(AiError::HttpStatus {
                status,
                body: truncate_utf8(&raw, 1000).to_string(),
            });
        }

        parse_models_list_json(&raw).ok_or_else(|| {
            AiError::InvalidResponse(format!(
                "Endpoint returned no model IDs: {}",
                truncate_utf8(&raw, 400)
            ))
        })
    }

    /// Perform a lightweight `ping` -> `OK` connectivity test against the configured endpoint/model.
    pub async fn test_connection(
        &self,
        base_url: &str,
        api_key: Option<&str>,
        model: &str,
    ) -> Result<String, AiError> {
        let req = ChatRequest {
            base_url: base_url.to_string(),
            api_key: api_key.map(str::to_string),
            model: model.to_string(),
            messages: vec![
                ChatMessage::system("Reply with OK only."),
                ChatMessage::user("ping"),
            ],
            temperature: 0.0,
            max_tokens: 32,
            thinking: false,
            json_mode: false,
            strip_thinking_tags: true,
            timeout_seconds: 30,
            cancel_flag: None,
        };
        let resp = self.chat_completion(&req).await?;
        let mut info = format!(
            "OK (HTTP {}, reply: {})",
            resp.http_status,
            truncate_utf8(&resp.content, 80)
        );
        if resp.used_compat_fallback {
            info.push_str(&format!(" [auto-compat: {}]", resp.compat_note));
        }
        Ok(info)
    }
}
