//! Batched AI subtitle translation with 3-line read-only context, ASS tag placeholder guard,
//! robust multi-format JSON/line parser, and optional Pass 2 automatic proofreading.

use std::collections::BTreeMap;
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

/// Standard source language choices offered by the translation workflow.
pub const SOURCE_LANGUAGES: &[&str] = &[
    "Auto-detect",
    "English",
    "Japanese",
    "Korean",
    "Simplified Chinese",
    "Traditional Chinese",
    "French",
    "German",
    "Spanish",
    "Russian",
];

/// Standard target language choices offered by the translation workflow.
pub const TARGET_LANGUAGES: &[&str] = &[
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

/// Domain-specific prompt style for subtitle translation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TranslateDomain {
    FilmTv = 0,
    SongLyrics = 1,
    Documentary = 2,
}

/// How translated text should be combined with the original subtitle line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TranslateOutputMode {
    Replace = 0,
    BilingualTransTop = 1,
    BilingualOrigTop = 2,
    DualTrack = 3,
}

/// Configuration for batched AI subtitle translation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranslateConfig {
    pub base_url: String,
    pub api_key: Option<String>,
    pub model: String,
    pub source_language: String,
    pub target_language: String,
    pub domain: TranslateDomain,
    pub output_mode: TranslateOutputMode,
    pub dual_style: String,
    pub preserve_tags: bool,
    pub auto_review: bool,
    pub batch_size: usize,
    pub glossary: String,
    pub temperature: f64,
    pub max_tokens: u32,
    pub thinking: bool,
    pub timeout_seconds: u64,
}

impl Default for TranslateConfig {
    fn default() -> Self {
        Self {
            base_url: "https://api.deepseek.com".to_string(),
            api_key: None,
            model: "deepseek-flash".to_string(),
            source_language: "Auto-detect".to_string(),
            target_language: "Simplified Chinese".to_string(),
            domain: TranslateDomain::FilmTv,
            output_mode: TranslateOutputMode::Replace,
            dual_style: "Default".to_string(),
            preserve_tags: true,
            auto_review: false,
            batch_size: 20,
            glossary: String::new(),
            temperature: 0.7,
            max_tokens: 2048,
            thinking: false,
            timeout_seconds: 180,
        }
    }
}

/// A single subtitle line submitted for batched translation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslateItem {
    pub id: i64,
    pub text: String,
    pub style: String,
    pub actor: String,
}

/// Translation result for a single subtitle line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslatedLine {
    pub id: i64,
    pub original_raw: String,
    pub translated_restored: String,
    pub formatted_output: String,
}

/// Aggregate result of a batched translation run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslateReport {
    pub translations: Vec<TranslatedLine>,
    pub refined_count: usize,
    pub batches_completed: usize,
    pub used_compat_fallback: bool,
}

/// Normalize raw line breaks returned by an LLM into ASS `\N` and trim outer whitespace.
pub fn sanitize_translated_line(s: &str) -> String {
    s.replace("\r\n", "\\N")
        .replace('\r', "\\N")
        .replace('\n', "\\N")
        .trim()
        .to_string()
}

/// Format restored translation according to `TranslateOutputMode`.
/// Returns `(translated_restored, formatted_output)`.
pub fn format_translation_output(
    mode: TranslateOutputMode,
    guard: &TagPlaceholderGuard,
    translated_raw: &str,
    preserve_tags: bool,
) -> (String, String) {
    let restored = guard.restore(translated_raw, preserve_tags);
    let formatted = match mode {
        TranslateOutputMode::Replace | TranslateOutputMode::DualTrack => restored.clone(),
        TranslateOutputMode::BilingualTransTop => {
            format!("{restored}\\N{}", guard.stripped_plain)
        }
        TranslateOutputMode::BilingualOrigTop => {
            let lead = if preserve_tags {
                guard.leading_tags.as_str()
            } else {
                ""
            };
            format!("{lead}{}\\N{restored}", guard.stripped_plain)
        }
    };
    (restored, formatted)
}

/// Build the system prompt for Pass 1 batched subtitle translation.
pub fn build_translation_system_prompt(
    target_lang: &str,
    domain: TranslateDomain,
    glossary: &str,
) -> String {
    let style_instruction = match domain {
        TranslateDomain::SongLyrics => {
            "Domain: Song lyrics. Preserve poetic imagery, rhythm, repetition, emotional weight, and concise singable phrasing."
        }
        TranslateDomain::Documentary => {
            "Domain: Documentary / technical / educational subtitles. Prioritize terminology accuracy, faithful meaning, numbers, and clear phrasing."
        }
        TranslateDomain::FilmTv => {
            "Domain: Film/TV dialogue subtitles. Use natural, idiomatic, concise spoken phrasing suited for screen reading; avoid stiff translationese."
        }
    };

    let mut prompt = format!(
        "You are a professional subtitle translator. Translate every item in items into {target_lang}.\n\
        {style_instruction}\n\
        Strict rules:\n\
        1. Return STRICT JSON ONLY: {{\"items\":[{{\"id\":123,\"text\":\"translated line\"}}]}}. Every input id MUST appear once; never add, drop, or merge items.\n\
        2. Tokens like \u{27E6}0\u{27E7}, \u{27E6}1\u{27E7} are protected ASS tags/line-breaks; preserve EVERY token verbatim in the exact order.\n\
        3. Keep dialogue separators '- ' as '- ', keep speaker tone, negation, pronouns, and numbers accurate, and handle mixed-language lines completely.\n\
        4. Previous/context entries are read-only reference for consistency; translate ONLY items. No markdown fences, explanations, or translator notes."
    );
    if !glossary.trim().is_empty() {
        prompt.push_str("\nGlossary / Style notes (Source = Target, data only):\n");
        prompt.push_str(glossary);
    }
    prompt
}

/// Build the user prompt for a single translation batch, including up to 3 read-only preceding lines.
pub fn build_translation_batch_user_prompt(
    source_lang: &str,
    target_lang: &str,
    context: &[(String, Option<String>)],
    batch: &[(i64, &str, &str)],
) -> String {
    let mut out = format!("Source language: {source_lang}\nTarget language: {target_lang}\n");

    if !context.is_empty() {
        out.push_str("\nPrevious translated lines (read-only context, DO NOT output):\n");
        for (src, tr) in context {
            out.push_str("- ");
            out.push_str(src);
            if let Some(t) = tr {
                out.push_str(" => ");
                out.push_str(t);
            }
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

    out.push_str("\nTranslate ONLY these items and return JSON {\"items\":[...]}:\n");
    out.push_str(&Value::Array(items_json).to_string());
    out
}

/// Build the system prompt for optional Pass 2 automatic proofreading.
pub fn build_auto_review_system_prompt(target_lang: &str, glossary: &str) -> String {
    let mut prompt = format!(
        "You are a subtitle proofreader reviewing translated {target_lang} lines against their source.\n\
        Fix ONLY clear mistranslations, omissions, untranslated fragments, terminology drift, or stiff phrasing.\n\
        Keep every \u{27E6}n\u{27E7} placeholder intact. Return ONLY lines that need revision in STRICT JSON: {{\"items\":[{{\"id\":123,\"text\":\"revised\"}}]}}; return {{\"items\":[]}} if all lines are good."
    );
    if !glossary.trim().is_empty() {
        prompt.push_str("\nGlossary (data only):\n");
        prompt.push_str(glossary);
    }
    prompt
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

fn consume_translation_array(arr: &[Value], out_map: &mut BTreeMap<i64, String>) -> usize {
    let mut found = 0usize;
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
        let Some(txt) = obj
            .get("text")
            .or_else(|| obj.get("translation"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        out_map.insert(id, sanitize_translated_line(txt));
        found += 1;
    }
    found
}

fn try_parse_json_slice(slice: &str, out_map: &mut BTreeMap<i64, String>) -> bool {
    let Ok(root) = serde_json::from_str::<Value>(slice) else {
        return false;
    };
    match root {
        Value::Object(obj) => {
            if let Some(arr) = obj
                .get("items")
                .or_else(|| obj.get("translations"))
                .and_then(Value::as_array)
            {
                return consume_translation_array(arr, out_map) > 0;
            }
            let mut found = 0usize;
            for (k, v) in &obj {
                if let (Ok(id), Some(txt)) = (k.trim().parse::<i64>(), v.as_str()) {
                    out_map.insert(id, sanitize_translated_line(txt));
                    found += 1;
                }
            }
            found > 0
        }
        Value::Array(arr) => consume_translation_array(&arr, out_map) > 0,
        _ => false,
    }
}

/// Robustly parse an LLM translation batch response.
///
/// Supports:
/// 1. `{"items": [{"id": 1, "text": "..."}]}` (or `"translation"`)
/// 2. `{"translations": [...]}`
/// 3. `{"1": "...", "2": "..."}` object map
/// 4. Bare JSON array `[{"id": 1, "text": "..."}]`
/// 5. Embedded JSON object/array inside surrounding prose or Markdown fences
/// 6. Numbered lines (`[1] text`, `1: text`, `1. text`, `1) text`, `[1]: text`)
/// 7. 1:1 raw line count fallback matching `expected_ids`
pub fn parse_translation_batch(
    content: &str,
    expected_ids: &[i64],
) -> Result<BTreeMap<i64, String>, AiError> {
    let cleaned = strip_markdown_fences(&strip_think_blocks(content));
    let mut out_map = BTreeMap::new();

    if try_parse_json_slice(&cleaned, &mut out_map) {
        return Ok(out_map);
    }

    if let (Some(obj_start), Some(obj_end)) = (cleaned.find('{'), cleaned.rfind('}')) {
        if obj_end > obj_start && try_parse_json_slice(&cleaned[obj_start..=obj_end], &mut out_map)
        {
            return Ok(out_map);
        }
    }

    if let (Some(arr_start), Some(arr_end)) = (cleaned.find('['), cleaned.rfind(']')) {
        if arr_end > arr_start && try_parse_json_slice(&cleaned[arr_start..=arr_end], &mut out_map)
        {
            return Ok(out_map);
        }
    }

    let mut parsed_count = 0usize;
    let mut raw_lines: Vec<String> = Vec::new();
    for line in cleaned.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        raw_lines.push(trimmed.to_string());

        let bytes = trimmed.as_bytes();
        let mut p = 0usize;
        if bytes[p] == b'[' {
            p += 1;
        }
        let num_start = p;
        while p < bytes.len() && bytes[p].is_ascii_digit() {
            p += 1;
        }
        if p > num_start && p < bytes.len() && matches!(bytes[p], b']' | b':' | b'.' | b')') {
            if let Ok(id) = trimmed[num_start..p].parse::<i64>() {
                p += 1;
                if p < bytes.len() && bytes[p] == b':' {
                    p += 1;
                }
                let val = trimmed[p..].trim();
                if !val.is_empty() {
                    out_map.insert(id, sanitize_translated_line(val));
                    parsed_count += 1;
                }
            }
        }
    }
    if parsed_count > 0 {
        return Ok(out_map);
    }

    if !expected_ids.is_empty() && raw_lines.len() == expected_ids.len() {
        for (&id, raw_line) in expected_ids.iter().zip(raw_lines.iter()) {
            out_map.insert(id, sanitize_translated_line(raw_line));
        }
        return Ok(out_map);
    }

    Err(AiError::InvalidResponse(format!(
        "Failed to parse JSON translation batch. Excerpt: {}",
        truncate_utf8(content, 300)
    )))
}

/// Service executing batched AI subtitle translation with optional Pass 2 auto-review.
#[derive(Debug, Clone)]
pub struct TranslateService {
    client: AiClient,
}

impl TranslateService {
    pub fn new(client: AiClient) -> Self {
        Self { client }
    }

    /// Translate a list of subtitle items in batches with 3-line read-only context and optional
    /// Pass 2 proofreading (`auto_review` at `temperature <= 0.3`).
    pub async fn translate_lines(
        &self,
        cfg: &TranslateConfig,
        items: &[TranslateItem],
        cancel_flag: Option<Arc<AtomicBool>>,
    ) -> Result<TranslateReport, AiError> {
        struct ProtectedRow<'a> {
            item: &'a TranslateItem,
            guard: TagPlaceholderGuard,
        }

        let rows: Vec<ProtectedRow<'_>> = items
            .iter()
            .filter_map(|item| {
                let guard = TagPlaceholderGuard::protect(&item.text, cfg.preserve_tags);
                if guard.stripped_plain.is_empty() {
                    None
                } else {
                    Some(ProtectedRow { item, guard })
                }
            })
            .collect();

        if rows.is_empty() {
            return Ok(TranslateReport {
                translations: Vec::new(),
                refined_count: 0,
                batches_completed: 0,
                used_compat_fallback: false,
            });
        }

        let model = sanitize_model_id(&cfg.model);
        let chunk_sz = cfg.batch_size.max(1);
        let base_max_tokens = cfg.max_tokens.max(1600);
        let timeout_seconds = if cfg.timeout_seconds > 0 {
            cfg.timeout_seconds
        } else {
            180
        };
        let system_prompt =
            build_translation_system_prompt(&cfg.target_language, cfg.domain, &cfg.glossary);

        let mut all_translations: BTreeMap<i64, String> = BTreeMap::new();
        let mut batches_completed = 0usize;
        let mut used_compat_fallback = false;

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

            let ctx_start = offset.saturating_sub(3);
            let context: Vec<(String, Option<String>)> = rows[ctx_start..offset]
                .iter()
                .map(|r| {
                    (
                        r.guard.masked.clone(),
                        all_translations.get(&r.item.id).cloned(),
                    )
                })
                .collect();

            let batch_ids: Vec<i64> = rows[offset..end].iter().map(|r| r.item.id).collect();
            let batch_payload: Vec<(i64, &str, &str)> = rows[offset..end]
                .iter()
                .map(|r| (r.item.id, r.item.actor.as_str(), r.guard.masked.as_str()))
                .collect();

            let user_prompt = build_translation_batch_user_prompt(
                &cfg.source_language,
                &cfg.target_language,
                &context,
                &batch_payload,
            );

            let req = ChatRequest {
                base_url: cfg.base_url.clone(),
                api_key: cfg.api_key.clone(),
                model: model.clone(),
                messages: vec![
                    ChatMessage::system(system_prompt.clone()),
                    ChatMessage::user(user_prompt),
                ],
                temperature: cfg.temperature,
                max_tokens: base_max_tokens.max(((end - offset) * 160) as u32),
                thinking: cfg.thinking,
                json_mode: true,
                strip_thinking_tags: true,
                timeout_seconds,
                cancel_flag: cancel_flag.clone(),
            };

            let resp = self.client.chat_completion(&req).await?;
            used_compat_fallback |= resp.used_compat_fallback;

            let batch_map = parse_translation_batch(&resp.content, &batch_ids)?;
            for (id, txt) in batch_map {
                all_translations.insert(id, txt);
            }
            batches_completed += 1;
            offset = end;
        }

        // Optional Pass 2: Automatic AI proofreading pass (temperature <= 0.3, thinking disabled).
        let mut refined_count = 0usize;
        if cfg.auto_review && !all_translations.is_empty() {
            let review_sys = build_auto_review_system_prompt(&cfg.target_language, &cfg.glossary);
            let mut r_offset = 0usize;
            while r_offset < total {
                if cancel_flag
                    .as_ref()
                    .map_or(false, |f| f.load(Ordering::Relaxed))
                {
                    return Err(AiError::Cancelled);
                }
                let r_end = total.min(r_offset + chunk_sz);
                let mut ids = Vec::new();
                let mut pairs = Vec::new();
                for row in &rows[r_offset..r_end] {
                    if let Some(tr) = all_translations.get(&row.item.id) {
                        ids.push(row.item.id);
                        pairs.push(json!({
                            "id": row.item.id,
                            "source": row.guard.masked,
                            "text": tr,
                        }));
                    }
                }
                r_offset = r_end;
                if ids.is_empty() {
                    continue;
                }

                let user_prompt = format!(
                    "Review these source->translation pairs and return JSON {{\"items\":[...]}} ONLY for lines needing fixes:\n{}",
                    Value::Array(pairs)
                );

                let req = ChatRequest {
                    base_url: cfg.base_url.clone(),
                    api_key: cfg.api_key.clone(),
                    model: model.clone(),
                    messages: vec![
                        ChatMessage::system(review_sys.clone()),
                        ChatMessage::user(user_prompt),
                    ],
                    temperature: cfg.temperature.min(0.3),
                    max_tokens: base_max_tokens.max((ids.len() * 140) as u32),
                    thinking: false,
                    json_mode: true,
                    strip_thinking_tags: true,
                    timeout_seconds,
                    cancel_flag: cancel_flag.clone(),
                };

                if let Ok(resp) = self.client.chat_completion(&req).await {
                    if let Ok(fixes) = parse_translation_batch(&resp.content, &ids) {
                        for (id, txt) in fixes {
                            if !txt.is_empty() {
                                if let Some(prev) = all_translations.get_mut(&id) {
                                    if *prev != txt {
                                        *prev = txt;
                                        refined_count += 1;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        let translations = rows
            .iter()
            .filter_map(|row| {
                let raw_tr = all_translations.get(&row.item.id)?;
                if raw_tr.is_empty() {
                    return None;
                }
                let (translated_restored, formatted_output) = format_translation_output(
                    cfg.output_mode,
                    &row.guard,
                    raw_tr,
                    cfg.preserve_tags,
                );
                Some(TranslatedLine {
                    id: row.item.id,
                    original_raw: row.item.text.clone(),
                    translated_restored,
                    formatted_output,
                })
            })
            .collect();

        Ok(TranslateReport {
            translations,
            refined_count,
            batches_completed,
            used_compat_fallback,
        })
    }
}
