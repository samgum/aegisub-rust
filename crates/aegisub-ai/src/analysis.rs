//! AI Grammar Analysis service with thread-safe in-memory session caching.

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::client::{AiClient, AiError, ChatMessage, ChatRequest};
use crate::presets::sanitize_model_id;
use crate::tag_guard::strip_ass_tags;

/// Configuration for an AI grammar analysis request.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalysisConfig {
    pub base_url: String,
    pub api_key: Option<String>,
    pub model: String,
    pub target_language: String,
    pub temperature: f64,
    pub max_tokens: u32,
    pub thinking: bool,
    pub cache_enabled: bool,
    pub timeout_seconds: u64,
}

impl Default for AnalysisConfig {
    fn default() -> Self {
        Self {
            base_url: "https://api.deepseek.com".to_string(),
            api_key: None,
            model: "deepseek-flash".to_string(),
            target_language: "English".to_string(),
            temperature: 0.7,
            max_tokens: 2048,
            thinking: false,
            cache_enabled: true,
            timeout_seconds: 60,
        }
    }
}

/// Output from `GrammarAnalysisService::analyze`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnalysisResult {
    pub content: String,
    pub reasoning: String,
    pub from_cache: bool,
    pub used_compat_fallback: bool,
    pub compat_note: String,
}

/// Subtitle grammar & translation analysis service with an in-memory session cache.
#[derive(Debug, Clone)]
pub struct GrammarAnalysisService {
    client: AiClient,
    cache: Arc<Mutex<HashMap<String, String>>>,
}

impl GrammarAnalysisService {
    /// Create a new `GrammarAnalysisService` backed by `client`.
    pub fn new(client: AiClient) -> Self {
        Self {
            client,
            cache: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Compute the exact upstream session cache key:
    /// `base_url\nmodel\ntarget\ntext\nthinking` (`"1"` or `"0"`).
    pub fn cache_key(
        base_url: &str,
        model: &str,
        target_language: &str,
        text: &str,
        thinking: bool,
    ) -> String {
        format!(
            "{base_url}\n{model}\n{target_language}\n{text}\n{}",
            if thinking { "1" } else { "0" }
        )
    }

    /// Map an application UI locale tag (e.g. `"zh_CN"`, `"ja_JP"`) to a default analysis target language.
    pub fn default_target_language_for_locale(app_lang: &str) -> &'static str {
        let lower = app_lang.trim().to_ascii_lowercase();
        if lower.starts_with("zh") {
            "Chinese"
        } else if lower.starts_with("ja") {
            "Japanese"
        } else if lower.starts_with("ko") {
            "Korean"
        } else if lower.starts_with("fr") {
            "French"
        } else if lower.starts_with("de") {
            "German"
        } else if lower.starts_with("es") {
            "Spanish"
        } else {
            "English"
        }
    }

    /// Build the system and user messages for subtitle grammar analysis.
    pub fn build_analysis_messages(target_language: &str, text: &str) -> Vec<ChatMessage> {
        let system = "You are a professional subtitle grammar and translation assistant. \
            Analyze only the provided subtitle line. Ignore ASS override tags if any are present. \
            Write every heading and every explanation in the requested target language. \
            Be complete but practical for subtitle editing: include source meaning, grammar structure, \
            word/phrase notes, particles or function words when relevant, nuance and tone, \
            subtitle-localization notes, recommended translation, and optional alternatives.";
        let user = format!(
            "Target language for the entire analysis and translation: {target_language}\nSubtitle text:\n{text}"
        );
        vec![ChatMessage::system(system), ChatMessage::user(user)]
    }

    /// Look up a cached analysis response by key.
    pub fn get_cached(&self, key: &str) -> Option<String> {
        self.cache.lock().get(key).cloned()
    }

    /// Insert an entry directly into the in-memory session cache.
    pub fn insert_cached(&self, key: String, value: String) {
        self.cache.lock().insert(key, value);
    }

    /// Clear all cached analysis responses in this session.
    pub fn clear_cache(&self) {
        self.cache.lock().clear();
    }

    /// Return the number of entries currently held in the session cache.
    pub fn cache_len(&self) -> usize {
        self.cache.lock().len()
    }

    /// Analyze a plain-text subtitle line (checks and populates the session cache when enabled).
    pub async fn analyze(
        &self,
        cfg: &AnalysisConfig,
        subtitle_text: &str,
        cancel_flag: Option<Arc<AtomicBool>>,
    ) -> Result<AnalysisResult, AiError> {
        let model = sanitize_model_id(&cfg.model);
        let key = Self::cache_key(
            &cfg.base_url,
            &model,
            &cfg.target_language,
            subtitle_text,
            cfg.thinking,
        );

        if cfg.cache_enabled {
            if let Some(cached) = self.get_cached(&key) {
                return Ok(AnalysisResult {
                    content: cached,
                    reasoning: String::new(),
                    from_cache: true,
                    used_compat_fallback: false,
                    compat_note: String::new(),
                });
            }
        }

        let req = ChatRequest {
            base_url: cfg.base_url.clone(),
            api_key: cfg.api_key.clone(),
            model,
            messages: Self::build_analysis_messages(&cfg.target_language, subtitle_text),
            temperature: cfg.temperature.clamp(0.0, 2.0),
            max_tokens: cfg.max_tokens.max(128),
            thinking: cfg.thinking,
            json_mode: false,
            strip_thinking_tags: false,
            timeout_seconds: if cfg.timeout_seconds > 0 {
                cfg.timeout_seconds
            } else {
                60
            },
            cancel_flag,
        };

        let resp = self.client.chat_completion(&req).await?;
        if cfg.cache_enabled && !resp.content.is_empty() {
            self.insert_cached(key, resp.content.clone());
        }

        Ok(AnalysisResult {
            content: resp.content,
            reasoning: resp.reasoning,
            from_cache: false,
            used_compat_fallback: resp.used_compat_fallback,
            compat_note: resp.compat_note,
        })
    }

    /// Strip ASS `{...}` override blocks from `raw_ass_text` and analyze the resulting plain text.
    pub async fn analyze_raw(
        &self,
        cfg: &AnalysisConfig,
        raw_ass_text: &str,
        cancel_flag: Option<Arc<AtomicBool>>,
    ) -> Result<AnalysisResult, AiError> {
        let plain = strip_ass_tags(raw_ass_text);
        self.analyze(cfg, &plain, cancel_flag).await
    }
}
