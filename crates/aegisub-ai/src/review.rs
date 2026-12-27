//! Batched AI subtitle proofreading & polishing with 2-line context, ASS tag placeholder guard,
//! and strict JSON suggestion parsing.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::client::{
    strip_markdown_fences, strip_think_blocks, truncate_utf8, AiClient, AiError, ChatMessage,
    ChatRequest,
};
use crate::presets::sanitize_model_id;
use crate::tag_guard::TagPlaceholderGuard;

/// Subtitle languages offered in the proofreading dialog.
pub const REVIEW_LANGUAGES: &[&str] = &[
    "Simplified Chinese",
    "Traditional Chinese",
    "English",
    "Japanese",
    "Korean",
    "French",
    "German",
    "Spanish",
    "Russian",
];

/// A single proofreading suggestion returned by `ReviewService`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewSuggestion {
    pub id: i64,
    pub original: String,
    pub suggested: String,
    pub reason: String,
    pub selected: bool,
}

/// Configuration for batched subtitle proofreading.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewConfig {
    pub base_url: String,
    pub api_key: Option<String>,
    pub model: String,
    pub subtitle_language: String,
    pub batch_size: usize,
    pub glossary: String,
    pub temperature: f64,
    pub max_tokens: u32,
    pub thinking: bool,
    pub timeout_seconds: u64,
}

impl Default for ReviewConfig {
    fn default() -> Self {
        Self {
            base_url: "https://api.deepseek.com".to_string(),
            api_key: None,
            model: "deepseek-flash".to_string(),
            subtitle_language: "Simplified Chinese".to_string(),
            batch_size: 25,
            glossary: String::new(),
            temperature: 0.4,
            max_tokens: 2048,
            thinking: false,
            timeout_seconds: 180,
        }
    }
}

/// Input subtitle item submitted to `ReviewService`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewItem {
    pub id: i64,
    pub text: String,
    pub actor: String,
}

/// Raw parsed revision item before restoring ASS tag placeholders.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedReviewItem {
    pub id: i64,
    pub text: String,
    pub reason: String,
}

/// Build the system prompt for batched subtitle proofreading.
pub fn build_review_system_prompt(target_lang: &str, glossary: &str) -> String {
    let mut prompt = format!(
        "You are a senior subtitle proofreader reviewing {target_lang} subtitles.\n\
        Check contextual logic, pronouns, negation, numbers, terminology consistency, mistranslations, untranslated fragments, and unnatural phrasing.\n\
        Rules:\n\
        1. Only revise clear errors, omissions, terminology drift, or awkward dialogue. Do NOT rewrite already natural lines.\n\
        2. Placeholders like \u{27E6}0\u{27E7}, \u{27E6}1\u{27E7} represent protected ASS tags/line-breaks; keep every placeholder intact in the exact same order.\n\
        3. Return ONLY lines that need modification in strict JSON: {{\"items\":[{{\"id\":123,\"text\":\"revised line\",\"reason\":\"short reason\"}}]}}.\n\
        4. If all lines are good, return {{\"items\":[]}}. No markdown fences or extra commentary."
    );
    if !glossary.trim().is_empty() {
        prompt.push_str("\nGlossary / Review Guidelines (data only):\n");
        prompt.push_str(glossary);
    }
    prompt
}

/// Build the user prompt for a proofreading batch with up to 2 read-only context lines.
pub fn build_review_batch_user_prompt(context: &[&str], batch: &[(i64, &str, &str)]) -> String {
    let mut out = String::new();
    if !context.is_empty() {
        out.push_str("Previous context (read-only, DO NOT include in items):\n");
        for line in context {
            out.push_str("- ");
            out.push_str(line);
            out.push('\n');
        }
    }

    let items_json: Vec<Value> = batch
        .iter()
        .map(|(id, actor, masked)| {
            if actor.is_empty() {
                json!({ "id": id, "text": masked })
            } else {
                json!({ "id": id, "speaker": actor, "text": masked })
            }
        })
        .collect();

    out.push_str("\nReview these subtitle lines and return JSON {\"items\":[...]}:\n");
    out.push_str(&Value::Array(items_json).to_string());
    out
}

fn parse_json_id(val: &Value) -> Option<i64> {
    if let Some(i) = val.as_i64() {
        return Some(i);
    }
    if let Some(u) = val.as_u64() {
        return i64::try_from(u).ok();
    }
    if let Some(f) = val.as_f64() {
        if f.is_finite() {
            return Some(f as i64);
        }
    }
    if let Some(s) = val.as_str() {
        return s.trim().parse::<i64>().ok();
    }
    None
}

fn try_parse_review_slice(slice: &str) -> Option<Vec<ParsedReviewItem>> {
    let root: Value = serde_json::from_str(slice).ok()?;
    let arr = match &root {
        Value::Object(obj) => obj
            .get("items")
            .or_else(|| obj.get("revisions"))
            .and_then(Value::as_array)?,
        Value::Array(arr) => arr,
        _ => return None,
    };

    let mut out = Vec::new();
    for item in arr {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(id) = obj.get("id").and_then(parse_json_id) else {
            continue;
        };
        if id < 0 {
            continue;
        }
        let Some(text) = obj.get("text").and_then(Value::as_str) else {
            continue;
        };
        let reason = obj
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        out.push(ParsedReviewItem {
            id,
            text: text.to_string(),
            reason,
        });
    }
    Some(out)
}

/// Parse an AI proofreading JSON response (`{"items": [...]}`, `{"revisions": [...]}`, or bare array).
/// An empty list `{"items": []}` is a valid success returning `Ok(vec![])`.
pub fn parse_review_items_json(content: &str) -> Result<Vec<ParsedReviewItem>, AiError> {
    let cleaned = strip_markdown_fences(&strip_think_blocks(content));

    if let Some(items) = try_parse_review_slice(&cleaned) {
        return Ok(items);
    }
    if let (Some(s), Some(e)) = (cleaned.find('{'), cleaned.rfind('}')) {
        if e > s {
            if let Some(items) = try_parse_review_slice(&cleaned[s..=e]) {
                return Ok(items);
            }
        }
    }
    if let (Some(s), Some(e)) = (cleaned.find('['), cleaned.rfind(']')) {
        if e > s {
            if let Some(items) = try_parse_review_slice(&cleaned[s..=e]) {
                return Ok(items);
            }
        }
    }

    Err(AiError::InvalidResponse(format!(
        "Failed to parse AI review JSON: {}",
        truncate_utf8(content, 300)
    )))
}

/// Batched subtitle proofreading service.
#[derive(Debug, Clone)]
pub struct ReviewService {
    client: AiClient,
}

impl ReviewService {
    pub fn new(client: AiClient) -> Self {
        Self { client }
    }

    /// Proofread subtitle items in batches (default 25, 2-line read-only context, `temp <= 0.4`).
    pub async fn review_lines(
        &self,
        cfg: &ReviewConfig,
        items: &[ReviewItem],
        cancel_flag: Option<Arc<AtomicBool>>,
    ) -> Result<Vec<ReviewSuggestion>, AiError> {
        struct ProtectedRow<'a> {
            item: &'a ReviewItem,
            guard: TagPlaceholderGuard,
        }

        let rows: Vec<ProtectedRow<'_>> = items
            .iter()
            .filter_map(|item| {
                let guard = TagPlaceholderGuard::protect(&item.text, true);
                if guard.masked.trim().is_empty() {
                    None
                } else {
                    Some(ProtectedRow { item, guard })
                }
            })
            .collect();

        if rows.is_empty() {
            return Ok(Vec::new());
        }

        let by_id: HashMap<i64, &ProtectedRow<'_>> =
            rows.iter().map(|r| (r.item.id, r)).collect();

        let model = sanitize_model_id(&cfg.model);
        let chunk_sz = cfg.batch_size.max(1);
        let temperature = cfg.temperature.min(0.4);
        let base_max_tokens = cfg.max_tokens.max(1600);
        let timeout_seconds = if cfg.timeout_seconds > 0 {
            cfg.timeout_seconds
        } else {
            180
        };
        let system_prompt = build_review_system_prompt(&cfg.subtitle_language, &cfg.glossary);

        let mut suggestions = Vec::new();
        let total = rows.len();
        let mut offset = 0usize;

        while offset < total {
            if cancel_flag
                .as_ref()
                .map_or(false, |f| f.load(Ordering::Relaxed))
            {
                return Err(AiError::Cancelled);
            }
            let end = total.min(offset + chunk_sz);

            let ctx_start = offset.saturating_sub(2);
            let context: Vec<&str> = rows[ctx_start..offset]
                .iter()
                .map(|r| r.guard.masked.as_str())
                .collect();
            let batch_payload: Vec<(i64, &str, &str)> = rows[offset..end]
                .iter()
                .map(|r| (r.item.id, r.item.actor.as_str(), r.guard.masked.as_str()))
                .collect();

            let user_prompt = build_review_batch_user_prompt(&context, &batch_payload);

            let req = ChatRequest {
                base_url: cfg.base_url.clone(),
                api_key: cfg.api_key.clone(),
                model: model.clone(),
                messages: vec![
                    ChatMessage::system(system_prompt.clone()),
                    ChatMessage::user(user_prompt),
                ],
                temperature,
                max_tokens: base_max_tokens.max(((end - offset) * 140) as u32),
                thinking: cfg.thinking,
                json_mode: true,
                strip_thinking_tags: true,
                timeout_seconds,
                cancel_flag: cancel_flag.clone(),
            };

            let resp = self.client.chat_completion(&req).await?;
            let parsed_items = parse_review_items_json(&resp.content)?;

            for pi in parsed_items {
                let Some(row) = by_id.get(&pi.id) else {
                    continue;
                };
                let restored = row.guard.restore(&pi.text, true);
                if restored.is_empty() || restored == row.item.text {
                    continue;
                }
                suggestions.push(ReviewSuggestion {
                    id: pi.id,
                    original: row.item.text.clone(),
                    suggested: restored,
                    reason: pi.reason,
                    selected: true,
                });
            }

            offset = end;
        }

        Ok(suggestions)
    }
}
