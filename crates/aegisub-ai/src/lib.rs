//! `aegisub-ai`: Cross-platform AI client and subtitle workflow services for `aegisub-rust`
//! (SGMY Fork v3.5.1 parity).
//!
//! Provides:
//! - [`presets`]: 10 LLM provider presets, 8 audio timing presets, model ID migration, URL
//!   normalization, and session-only in-memory API key resolution.
//! - [`client`]: Async `reqwest` (rustls) [`AiClient`] with 3-attempt auto-compat fallback,
//!   Whisper ASR multipart upload, Gemini native + OpenAI `input_audio` multimodal chat, and
//!   local forced aligner HTTP support.
//! - [`tag_guard`]: [`TagPlaceholderGuard`] preserving `{...}` override blocks and `\N`/`\n`/`\h`
//!   using `⟦0⟧`, `⟦1⟧`, ... placeholders with dropped leading-tag recovery.
//! - [`analysis`]: [`GrammarAnalysisService`] with thread-safe in-memory session cache.
//! - [`translate`]: [`TranslateService`] batched translation with 3-line read-only context,
//!   multi-format JSON/line parser, 4 output modes, and optional Pass 2 auto-review.
//! - [`review`]: [`ReviewService`] batched subtitle proofreading with 2-line context.
//! - [`timing`]: [`TimingService`], Enhanced LRC parser, proportional chunk line partitioning,
//!   and monotonic Whisper word-to-script forced alignment with `\kf` karaoke generation.

pub mod analysis;
pub mod client;
pub mod presets;
pub mod review;
pub mod tag_guard;
pub mod timing;
pub mod translate;

pub use analysis::{AnalysisConfig, AnalysisResult, GrammarAnalysisService};
pub use client::{
    extract_content_from_chat_json, extract_gemini_native_content, parse_models_list_json,
    parse_whisper_verbose_json, strip_markdown_fences, strip_think_blocks, AiClient, AiError,
    ChatMessage, ChatRequest, ChatResponse, CompatFlags, LocalAlignerRequest,
    MultimodalAudioRequest, TimedSegment, TimedWord, WhisperTranscriptionRequest,
    WhisperTranscriptionResponse,
};
pub use presets::{
    audio_timing_presets, audio_transcriptions_url, chat_completions_url, clear_session_api_key,
    gemini_generate_content_url, get_session_api_key, is_gemini_native_endpoint, is_local_endpoint,
    local_aligner_url, model_suggestions_for_audio_preset, models_url, provider_presets,
    resolve_api_key, resolve_api_key_with_env, sanitize_model_id, set_session_api_key,
    AudioEngineKind, AudioTimingPreset, ProviderPreset, AUDIO_TIMING_PRESETS,
    EXTRA_MODEL_SUGGESTIONS, PROVIDER_PRESETS,
};
pub use review::{
    parse_review_items_json, ParsedReviewItem, ReviewConfig, ReviewItem, ReviewService,
    ReviewSuggestion, REVIEW_LANGUAGES,
};
pub use tag_guard::{strip_ass_tags, TagPlaceholderGuard, PLACEHOLDER_CLOSE, PLACEHOLDER_OPEN};
pub use timing::{
    align_script_to_whisper_words, build_multimodal_prompt, format_hms, parse_bracket_ts,
    parse_lrc_to_lines, parse_time_input_ms, partition_lines_across_chunks, split_display_units,
    tokenize_for_alignment, AlignedLine, ChunkSpan, TimingConfig, TimingOutputMode,
    TimingRangeMode, TimingService, TimingTaskMode, WhisperWord, TIMING_LANGUAGES,
};
pub use translate::{
    format_translation_output, parse_translation_batch, sanitize_translated_line, TranslateConfig,
    TranslateDomain, TranslateItem, TranslateOutputMode, TranslateReport, TranslateService,
    TranslatedLine, SOURCE_LANGUAGES, TARGET_LANGUAGES,
};

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use crate::analysis::{AnalysisConfig, GrammarAnalysisService};
    use crate::client::{
        build_chat_body, extract_content_from_chat_json, extract_gemini_native_content,
        parse_models_list_json, parse_whisper_verbose_json, strip_markdown_fences,
        strip_think_blocks, AiClient, ChatMessage, ChatRequest, CompatFlags,
    };
    use crate::presets::{
        audio_timing_presets, audio_transcriptions_url, chat_completions_url,
        clear_session_api_key, gemini_generate_content_url, get_session_api_key,
        is_gemini_native_endpoint, is_local_endpoint, local_aligner_url,
        model_suggestions_for_audio_preset, models_url, provider_presets, resolve_api_key_with_env,
        sanitize_model_id, set_session_api_key, AudioEngineKind,
    };
    use crate::review::{build_review_batch_user_prompt, parse_review_items_json};
    use crate::tag_guard::{strip_ass_tags, TagPlaceholderGuard};
    use crate::timing::{
        align_script_to_whisper_words, build_multimodal_prompt, format_hms, parse_lrc_to_lines,
        parse_time_input_ms, partition_lines_across_chunks, split_display_units,
        tokenize_for_alignment, ChunkSpan, TimingTaskMode, WhisperWord,
    };
    use crate::translate::{
        build_translation_batch_user_prompt, build_translation_system_prompt,
        format_translation_output, parse_translation_batch, TranslateDomain, TranslateOutputMode,
    };

    // ---------------------------------------------------------------------
    // Presets, Model Migration, URL Normalization & API Key Resolution
    // ---------------------------------------------------------------------

    #[test]
    fn provider_and_audio_presets_match_upstream_counts() {
        let llm = provider_presets();
        assert_eq!(llm.len(), 10);
        assert_eq!(llm[0].name, "DeepSeek");
        assert_eq!(llm[0].model, "deepseek-flash");
        assert!(llm[0].requires_api_key);
        assert_eq!(llm[1].model, "deepseek-v4-pro");
        assert_eq!(llm[7].name, "Ollama (Local)");
        assert!(!llm[7].requires_api_key);
        assert_eq!(llm[8].name, "LM Studio (Local)");
        assert!(!llm[8].requires_api_key);
        assert_eq!(llm[9].name, "OpenAI-compatible custom");

        let audio = audio_timing_presets();
        assert_eq!(audio.len(), 8);
        assert_eq!(audio[0].engine, AudioEngineKind::Multimodal);
        assert_eq!(audio[2].engine, AudioEngineKind::Whisper);
        assert_eq!(audio[6].engine, AudioEngineKind::Whisper);
        assert!(!audio[6].requires_api_key);
        assert_eq!(audio[7].engine, AudioEngineKind::LocalAligner);
        assert!(!audio[7].requires_api_key);

        let gemini_models = model_suggestions_for_audio_preset(0);
        assert!(gemini_models.contains(&"gemini-4-neon"));
        assert!(gemini_models.contains(&"gemini-4-hydrogen"));
    }

    #[test]
    fn sanitize_model_id_migrates_retired_models() {
        assert_eq!(sanitize_model_id("deepseek-chat"), "deepseek-flash");
        assert_eq!(sanitize_model_id("  DeepSeek-Reasoner "), "deepseek-v4-pro");
        assert_eq!(sanitize_model_id("gemini-2.5-flash"), "gemini-4-neon");
        assert_eq!(
            sanitize_model_id("gemini-2.5-flash-preview"),
            "gemini-4-neon"
        );
        assert_eq!(sanitize_model_id("gemini-4-argon"), "gemini-4-neon");
        assert_eq!(sanitize_model_id("gemini-2.5-pro"), "gemini-4-hydrogen");
        assert_eq!(
            sanitize_model_id("google/gemini-2.5-flash"),
            "google/gemini-4-neon"
        );
        assert_eq!(
            sanitize_model_id("google/gemini-4-argon"),
            "google/gemini-4-neon"
        );
        assert_eq!(
            sanitize_model_id("google/gemini-2.5-pro"),
            "google/gemini-4-hydrogen"
        );
        assert_eq!(sanitize_model_id("  qwen3.8-max  "), "qwen3.8-max");
    }

    #[test]
    fn url_normalization_and_endpoint_detection() {
        assert!(is_local_endpoint("http://127.0.0.1:11434/v1"));
        assert!(is_local_endpoint("http://LOCALHOST:1234/v1"));
        assert!(is_local_endpoint("http://[::1]:8000/v1"));
        assert!(!is_local_endpoint("https://api.openai.com/v1"));

        assert!(is_gemini_native_endpoint(
            "https://generativelanguage.googleapis.com/v1beta"
        ));
        assert!(!is_gemini_native_endpoint(
            "https://generativelanguage.googleapis.com/v1beta/openai"
        ));

        assert_eq!(
            chat_completions_url("https://api.deepseek.com/"),
            "https://api.deepseek.com/chat/completions"
        );
        assert_eq!(
            chat_completions_url("https://api.openai.com/v1/chat/completions/"),
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(
            models_url("https://api.openai.com/v1/chat/completions"),
            "https://api.openai.com/v1/models"
        );
        assert_eq!(
            models_url("https://api.openai.com/v1/models/"),
            "https://api.openai.com/v1/models"
        );
        assert_eq!(
            audio_transcriptions_url("https://api.openai.com/v1/chat/completions"),
            "https://api.openai.com/v1/audio/transcriptions"
        );
        assert_eq!(
            audio_transcriptions_url("https://api.openai.com/v1/models"),
            "https://api.openai.com/v1/audio/transcriptions"
        );
        assert_eq!(
            audio_transcriptions_url("https://api.openai.com/v1/audio/transcriptions"),
            "https://api.openai.com/v1/audio/transcriptions"
        );
        assert_eq!(
            gemini_generate_content_url(
                "https://generativelanguage.googleapis.com/v1beta/",
                "models/gemini-4-neon"
            ),
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-4-neon:generateContent"
        );
        assert_eq!(
            local_aligner_url("http://127.0.0.1:17890/"),
            "http://127.0.0.1:17890/align"
        );
        assert_eq!(
            local_aligner_url("http://127.0.0.1:17890/api/align"),
            "http://127.0.0.1:17890/api/align"
        );
    }

    #[test]
    fn api_key_resolution_precedence() {
        let mut env: HashMap<&str, &str> = HashMap::new();
        env.insert("AEGISUB_AI_API_KEY", "global-key");
        env.insert("DEEPSEEK_API_KEY", "ds-key");
        env.insert("GEMINI_API_KEY", "gem-key");
        env.insert("DASHSCOPE_API_KEY", "qwen-key");
        env.insert("OPENAI_API_KEY", "oa-key");
        env.insert("GROQ_API_KEY", "groq-key");
        env.insert("OPENROUTER_API_KEY", "or-key");
        env.insert("XAI_API_KEY", "xai-key");
        env.insert("SILICONFLOW_API_KEY", "sf-key");

        let lookup = |k: &str| env.get(k).map(|s| (*s).to_string());

        // 1. Explicit wins over everything
        assert_eq!(
            resolve_api_key_with_env(
                "https://api.deepseek.com",
                Some(" explicit "),
                Some("session"),
                lookup
            ),
            Some("explicit".to_string())
        );

        // 2. Session key wins over env
        assert_eq!(
            resolve_api_key_with_env("https://api.deepseek.com", None, Some(" session "), lookup),
            Some("session".to_string())
        );

        // 3. AEGISUB_AI_API_KEY wins over host-specific env
        assert_eq!(
            resolve_api_key_with_env("https://api.deepseek.com", None, None, lookup),
            Some("global-key".to_string())
        );

        // 4. Host-specific env vars when AEGISUB_AI_API_KEY is absent
        let lookup_no_global = |k: &str| {
            if k == "AEGISUB_AI_API_KEY" {
                None
            } else {
                env.get(k).map(|s| (*s).to_string())
            }
        };
        assert_eq!(
            resolve_api_key_with_env("https://api.deepseek.com", None, None, lookup_no_global),
            Some("ds-key".to_string())
        );
        assert_eq!(
            resolve_api_key_with_env(
                "https://generativelanguage.googleapis.com/v1beta/openai",
                None,
                None,
                lookup_no_global
            ),
            Some("gem-key".to_string())
        );
        assert_eq!(
            resolve_api_key_with_env(
                "https://dashscope.aliyuncs.com/compatible-mode/v1",
                None,
                None,
                lookup_no_global
            ),
            Some("qwen-key".to_string())
        );
        assert_eq!(
            resolve_api_key_with_env("https://api.openai.com/v1", None, None, lookup_no_global),
            Some("oa-key".to_string())
        );
        assert_eq!(
            resolve_api_key_with_env(
                "https://api.groq.com/openai/v1",
                None,
                None,
                lookup_no_global
            ),
            Some("groq-key".to_string())
        );
        assert_eq!(
            resolve_api_key_with_env("https://openrouter.ai/api/v1", None, None, lookup_no_global),
            Some("or-key".to_string())
        );
        assert_eq!(
            resolve_api_key_with_env("https://api.x.ai/v1", None, None, lookup_no_global),
            Some("xai-key".to_string())
        );
        assert_eq!(
            resolve_api_key_with_env(
                "https://api.siliconflow.cn/v1",
                None,
                None,
                lookup_no_global
            ),
            Some("sf-key".to_string())
        );
        assert_eq!(
            resolve_api_key_with_env("http://127.0.0.1:11434/v1", None, None, lookup_no_global),
            None
        );

        // Session key in-memory round-trip
        set_session_api_key("  mem-secret-key  ");
        assert_eq!(get_session_api_key(), "mem-secret-key");
        clear_session_api_key();
        assert_eq!(get_session_api_key(), "");
    }

    // ---------------------------------------------------------------------
    // Client Helpers: <think> stripping, JSON extraction, CompatFlags
    // ---------------------------------------------------------------------

    #[test]
    fn strip_think_blocks_and_fences() {
        assert_eq!(
            strip_think_blocks("<think>chain of thought</think>\nFinal answer"),
            "Final answer"
        );
        assert_eq!(
            strip_think_blocks("A<think>x</think>B<think>y</think>C"),
            "ABC"
        );
        assert_eq!(
            strip_think_blocks("Before <think>unclosed reasoning"),
            "Before"
        );
        assert_eq!(strip_think_blocks("  你好世界  "), "你好世界");

        assert_eq!(
            strip_markdown_fences("```json\n{\"items\":[]}\n```"),
            "{\"items\":[]}"
        );
    }

    #[test]
    fn extract_chat_and_gemini_and_models_and_whisper_json() {
        let chat_str = r#"{"choices":[{"message":{"content":"Hello!","reasoning_content":"step 1"}}]}"#;
        let (c, r) = extract_content_from_chat_json(chat_str).unwrap();
        assert_eq!(c, "Hello!");
        assert_eq!(r, "step 1");

        let chat_arr = r#"{"choices":[{"message":{"content":[{"type":"text","text":"Part 1 "},{"type":"text","text":"Part 2"}]}}]}"#;
        let (c2, _) = extract_content_from_chat_json(chat_arr).unwrap();
        assert_eq!(c2, "Part 1 Part 2");

        let gemini = r#"{"candidates":[{"content":{"parts":[{"text":"Line 1"},{"text":"Line 2"}]}}]}"#;
        assert_eq!(
            extract_gemini_native_content(gemini).as_deref(),
            Some("Line 1\nLine 2")
        );

        let models = r#"{"data":[{"id":"gpt-6"},{"id":" deepseek-flash "},{"id":"gpt-6"},{"id":""}]}"#;
        assert_eq!(
            parse_models_list_json(models).unwrap(),
            vec!["deepseek-flash".to_string(), "gpt-6".to_string()]
        );

        let whisper = r#"{
            "text": "Hello world",
            "segments": [{
                "start": 0.5,
                "end": 1.8,
                "text": " Hello world ",
                "words": [
                    {"word": "Hello", "start": 0.5, "end": 1.0},
                    {"word": "world", "start": 1.1, "end": 1.8}
                ]
            }]
        }"#;
        let parsed = parse_whisper_verbose_json(whisper).unwrap();
        assert_eq!(parsed.full_text, "Hello world");
        assert_eq!(parsed.segments.len(), 1);
        assert_eq!(parsed.segments[0].start_ms, 500);
        assert_eq!(parsed.segments[0].end_ms, 1800);
        assert_eq!(parsed.words.len(), 2);
        assert_eq!(parsed.words[0].text, "Hello");
        assert_eq!(parsed.words[1].text, "world");
    }

    #[test]
    fn compat_flags_and_auto_fallback() {
        let o3_req = ChatRequest {
            base_url: "https://api.openai.com/v1".to_string(),
            model: "o3-mini".to_string(),
            messages: vec![ChatMessage::user("hi")],
            thinking: true,
            json_mode: true,
            ..Default::default()
        };
        let mut flags = CompatFlags::initial_for(&o3_req);
        assert!(!flags.send_temperature);
        assert!(flags.use_max_completion_tokens);
        assert!(flags.send_reasoning_effort);
        assert!(!flags.send_deepseek_thinking);
        assert!(!flags.send_enable_thinking);
        let body = build_chat_body(&o3_req, &flags);
        assert!(body.get("temperature").is_none());
        assert!(body.get("max_completion_tokens").is_some());
        assert!(body.get("max_tokens").is_none());

        let mut note = String::new();
        assert!(flags.apply_error_fallback(
            "Unsupported parameter: reasoning_effort and response_format json_object",
            &mut note
        ));
        assert!(!flags.send_reasoning_effort);
        assert!(!flags.send_json_mode);
        assert!(note.contains("omitted reasoning_effort"));
        assert!(note.contains("disabled response_format json_object"));

        let qwen_req = ChatRequest {
            base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1".to_string(),
            model: "qwen3.8-max".to_string(),
            messages: vec![ChatMessage::user("hi")],
            thinking: false,
            ..Default::default()
        };
        let qflags = CompatFlags::initial_for(&qwen_req);
        assert!(qflags.send_enable_thinking);
        let qbody = build_chat_body(&qwen_req, &qflags);
        assert_eq!(qbody.get("enable_thinking").and_then(|v| v.as_bool()), Some(false));

        let ds_req = ChatRequest {
            base_url: "https://api.deepseek.com".to_string(),
            model: "deepseek-v4-pro".to_string(),
            messages: vec![ChatMessage::user("hi")],
            thinking: true,
            ..Default::default()
        };
        let dflags = CompatFlags::initial_for(&ds_req);
        assert!(dflags.send_deepseek_thinking);
        let dbody = build_chat_body(&ds_req, &dflags);
        assert_eq!(
            dbody
                .get("thinking")
                .and_then(|v| v.get("type"))
                .and_then(|v| v.as_str()),
            Some("enabled")
        );
    }

    // ---------------------------------------------------------------------
    // TagPlaceholderGuard
    // ---------------------------------------------------------------------

    #[test]
    fn tag_placeholder_guard_round_trip_and_dropped_leading_tag_recovery() {
        let raw = r"{\an8}{\pos(640,50)}Hello {\i1}world{\i0}\NNext\hLine";
        let guard = TagPlaceholderGuard::protect(raw, true);

        assert_eq!(guard.leading_tags, r"{\an8}{\pos(640,50)}");
        assert_eq!(guard.stripped_plain, r"Hello world\NNext\hLine");
        assert_eq!(
            guard.masked,
            "\u{27E6}0\u{27E7}\u{27E6}1\u{27E7}Hello \u{27E6}2\u{27E7}world\u{27E6}3\u{27E7}\u{27E6}4\u{27E7}Next\u{27E6}5\u{27E7}Line"
        );
        assert_eq!(guard.tokens.len(), 6);

        // Perfect round-trip
        let restored = guard.restore(&guard.masked, true);
        assert_eq!(restored, raw);

        // Translated response preserving placeholders + raw newline normalization
        let llm_ok = "\u{27E6}0\u{27E7}\u{27E6}1\u{27E7}你好 \u{27E6}2\u{27E7}世界\u{27E6}3\u{27E7}\n下一行";
        assert_eq!(
            guard.restore(llm_ok, true),
            r"{\an8}{\pos(640,50)}你好 {\i1}世界{\i0}\N下一行"
        );

        // Weak LLM dropped ALL placeholders -> leading_tags are safely re-attached
        let llm_dropped = "你好世界\r\n下一行";
        assert_eq!(
            guard.restore(llm_dropped, true),
            r"{\an8}{\pos(640,50)}你好世界\N下一行"
        );

        // preserve_tags = false strips all tags
        let no_tags = TagPlaceholderGuard::protect(raw, false);
        assert_eq!(no_tags.masked, r"Hello world\NNext\hLine");
        assert!(no_tags.tokens.is_empty());
        assert_eq!(strip_ass_tags(raw), r"Hello world\NNext\hLine");
    }

    // ---------------------------------------------------------------------
    // GrammarAnalysisService Cache
    // ---------------------------------------------------------------------

    #[tokio::test]
    async fn grammar_analysis_cache_key_and_session_hit() {
        assert_eq!(
            GrammarAnalysisService::cache_key(
                "https://api.deepseek.com",
                "deepseek-flash",
                "Chinese",
                "こんにちは",
                true
            ),
            "https://api.deepseek.com\ndeepseek-flash\nChinese\nこんにちは\n1"
        );
        assert_eq!(
            GrammarAnalysisService::default_target_language_for_locale("zh_CN"),
            "Chinese"
        );
        assert_eq!(
            GrammarAnalysisService::default_target_language_for_locale("ja_JP"),
            "Japanese"
        );
        assert_eq!(
            GrammarAnalysisService::default_target_language_for_locale("en_US"),
            "English"
        );

        let svc = GrammarAnalysisService::new(AiClient::new().unwrap());
        let cfg = AnalysisConfig {
            base_url: "https://api.deepseek.com".to_string(),
            model: "deepseek-chat".to_string(), // will migrate to deepseek-flash
            target_language: "Chinese".to_string(),
            thinking: false,
            cache_enabled: true,
            ..Default::default()
        };
        let key = GrammarAnalysisService::cache_key(
            "https://api.deepseek.com",
            "deepseek-flash",
            "Chinese",
            "Hello world",
            false,
        );
        svc.insert_cached(key, "Cached grammar breakdown".to_string());
        assert_eq!(svc.cache_len(), 1);

        // Hits cache without touching the network
        let res = svc.analyze(&cfg, "Hello world", None).await.unwrap();
        assert!(res.from_cache);
        assert_eq!(res.content, "Cached grammar breakdown");

        svc.clear_cache();
        assert_eq!(svc.cache_len(), 0);
    }

    // ---------------------------------------------------------------------
    // Translation Batch Parser & Output Modes
    // ---------------------------------------------------------------------

    #[test]
    fn parse_translation_batch_all_fallback_formats() {
        let ids = vec![10, 20];

        // 1. Standard {"items": [...]} wrapped in <think> + markdown fences
        let r1 = "<think>hmm</think>\n```json\n{\"items\":[{\"id\":10,\"text\":\"你好\"},{\"id\":\"20\",\"text\":\"世界\\n第二行\"}]}\n```";
        let m1 = parse_translation_batch(r1, &ids).unwrap();
        assert_eq!(m1[&10], "你好");
        assert_eq!(m1[&20], r"世界\N第二行");

        // 2. {"translations": [{"id": ..., "translation": ...}]}
        let r2 = r#"Here is the JSON: {"translations":[{"id":10,"translation":"Alpha"},{"id":20,"translation":"Beta"}]} Hope this helps!"#;
        let m2 = parse_translation_batch(r2, &ids).unwrap();
        assert_eq!(m2[&10], "Alpha");
        assert_eq!(m2[&20], "Beta");

        // 3. Object map {"10": "...", "20": "..."}
        let r3 = r#"{"10": "一", "20": "二"}"#;
        let m3 = parse_translation_batch(r3, &ids).unwrap();
        assert_eq!(m3[&10], "一");
        assert_eq!(m3[&20], "二");

        // 4. Bare JSON array
        let r4 = r#"[{"id": 10, "text": "First"}, {"id": 20, "text": "Second"}]"#;
        let m4 = parse_translation_batch(r4, &ids).unwrap();
        assert_eq!(m4[&10], "First");
        assert_eq!(m4[&20], "Second");

        // 5. Numbered lines fallback
        let r5 = "[10]: Line Ten\n20) Line Twenty";
        let m5 = parse_translation_batch(r5, &ids).unwrap();
        assert_eq!(m5[&10], "Line Ten");
        assert_eq!(m5[&20], "Line Twenty");

        // 6. 1:1 line count fallback
        let r6 = "Plain line one\nPlain line two";
        let m6 = parse_translation_batch(r6, &ids).unwrap();
        assert_eq!(m6[&10], "Plain line one");
        assert_eq!(m6[&20], "Plain line two");
    }

    #[test]
    fn translation_output_modes_and_prompts() {
        let guard = TagPlaceholderGuard::protect(r"{\an8}Good morning", true);
        let tr = "\u{27E6}0\u{27E7}早上好";

        let (_, rep) = format_translation_output(TranslateOutputMode::Replace, &guard, tr, true);
        assert_eq!(rep, r"{\an8}早上好");

        let (_, top) =
            format_translation_output(TranslateOutputMode::BilingualTransTop, &guard, tr, true);
        assert_eq!(top, r"{\an8}早上好\NGood morning");

        let (_, orig) =
            format_translation_output(TranslateOutputMode::BilingualOrigTop, &guard, tr, true);
        assert_eq!(orig, r"{\an8}Good morning\N{\an8}早上好");

        let (_, dual) = format_translation_output(TranslateOutputMode::DualTrack, &guard, tr, true);
        assert_eq!(dual, r"{\an8}早上好");

        let sys = build_translation_system_prompt(
            "Simplified Chinese",
            TranslateDomain::SongLyrics,
            "Sakura = 樱花",
        );
        assert!(sys.contains("Song lyrics"));
        assert!(sys.contains("Sakura = 樱花"));

        let user = build_translation_batch_user_prompt(
            "Japanese",
            "Simplified Chinese",
            &[("前の行".to_string(), Some("上一行".to_string()))],
            &[(1, "Hero", "こんにちは")],
        );
        assert!(user.contains("前の行 => 上一行"));
        assert!(user.contains("\"speaker\":\"Hero\""));
    }

    // ---------------------------------------------------------------------
    // Review JSON Parser
    // ---------------------------------------------------------------------

    #[test]
    fn parse_review_items_handles_empty_and_revisions() {
        assert!(parse_review_items_json(r#"{"items":[]}"#).unwrap().is_empty());

        let raw = "<think>checking</think>\n```json\n{\"revisions\":[{\"id\":42,\"text\":\"修正后的台词\",\"reason\":\"typo\"}]}\n```";
        let items = parse_review_items_json(raw).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, 42);
        assert_eq!(items[0].text, "修正后的台词");
        assert_eq!(items[0].reason, "typo");

        let prompt = build_review_batch_user_prompt(&["ctx1", "ctx2"], &[(7, "Alice", "Hello")]);
        assert!(prompt.contains("- ctx1\n- ctx2\n"));
        assert!(prompt.contains("\"speaker\":\"Alice\""));
    }

    // ---------------------------------------------------------------------
    // Timing: LRC / Enhanced LRC & Whisper Forced Alignment
    // ---------------------------------------------------------------------

    #[test]
    fn lrc_and_enhanced_lrc_parsing_and_chunk_partitioning() {
        assert_eq!(format_hms(65_000), "01:05");
        assert_eq!(format_hms(3_661_000), "01:01:01");
        assert_eq!(parse_time_input_ms("01:02.500"), Some(62_500));
        assert_eq!(parse_time_input_ms("1:02:03.25"), Some(3_723_250));

        let lrc = r#"```lrc
[ar:Test Artist]
[00:01.000]First line
[00:00.500]Out of order line
[00:05.000]Third line
```"#;
        let lines = parse_lrc_to_lines(lrc, 10_000, 20_000, false);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].start_ms, 11_000);
        // Out-of-order second line is monotonically clamped after line 0
        assert!(lines[1].start_ms >= lines[0].start_ms + 20);
        assert_eq!(lines[2].start_ms, 15_000);

        let elrc = "[00:01.000]<00:01.000>Hel<00:01.500>lo <00:02.000>world<00:02.600>";
        let klines = parse_lrc_to_lines(elrc, 0, 10_000, true);
        assert_eq!(klines.len(), 1);
        assert_eq!(klines[0].start_ms, 1_000);
        assert_eq!(klines[0].end_ms, 2_600);
        assert_eq!(klines[0].text, r"{\kf50}Hel{\kf50}lo {\kf60}world");

        // Malformed non-timestamp '<' must terminate cleanly without hanging
        let malformed = "[00:01.000]<not-ts>Hello <00:02.000>world<00:02.500>";
        let mlines = parse_lrc_to_lines(malformed, 0, 10_000, true);
        assert_eq!(mlines.len(), 1);
        assert!(mlines[0].text.contains("<not-ts>Hello "));
        assert!(mlines[0].text.contains("world"));

        let chunks = vec![
            ChunkSpan {
                start_ms: 0,
                end_ms: 30_000,
            },
            ChunkSpan {
                start_ms: 30_000,
                end_ms: 90_000,
            },
        ];
        let slices = partition_lines_across_chunks(9, &chunks, 0, 90_000);
        assert_eq!(slices, vec![(0, 3), (3, 9)]);

        let mp = build_multimodal_prompt(TimingTaskMode::WordKaraoke, Some("ja"), "桜が咲く");
        assert!(mp.contains("Enhanced LRC"));
        assert!(mp.contains("桜が咲く"));
    }

    #[test]
    fn align_script_to_whisper_words_english_cjk_and_bilingual() {
        assert_eq!(
            tokenize_for_alignment("Hello, 世界！123。"),
            vec!["hello", "世", "界", "123"]
        );
        assert_eq!(
            split_display_units("Hello world你好"),
            vec!["Hello ", "world", "你", "好"]
        );

        // 1. English + karaoke \kf
        let en_lines = vec![
            (1, "Hello my friend".to_string()),
            (2, "Welcome back home".to_string()),
        ];
        let en_words = vec![
            WhisperWord { start_ms: 1000, end_ms: 1400, text: "Hello".into() },
            WhisperWord { start_ms: 1450, end_ms: 1700, text: "my".into() },
            WhisperWord { start_ms: 1750, end_ms: 2300, text: "friend".into() },
            WhisperWord { start_ms: 3000, end_ms: 3500, text: "Welcome".into() },
            WhisperWord { start_ms: 3550, end_ms: 3900, text: "back".into() },
            WhisperWord { start_ms: 3950, end_ms: 4500, text: "home".into() },
        ];
        let en_aligned = align_script_to_whisper_words(&en_lines, &en_words, 0, 6000, true);
        assert_eq!(en_aligned.len(), 2);
        assert_eq!(en_aligned[0].source_line_id, 1);
        assert_eq!(en_aligned[0].start_ms, 1000);
        assert_eq!(en_aligned[0].end_ms, 2300);
        assert!(en_aligned[0].text.contains(r"{\kf"));
        assert!(en_aligned[0].text.contains("Hello "));
        assert_eq!(en_aligned[1].start_ms, 3000);
        assert_eq!(en_aligned[1].end_ms, 4500);

        // 2. CJK lyrics with multi-character Whisper words
        let cjk_lines = vec![
            (10, "夜空中最亮的星".to_string()),
            (11, "能否听清".to_string()),
        ];
        let cjk_words = vec![
            WhisperWord { start_ms: 500, end_ms: 1500, text: "夜空中".into() },
            WhisperWord { start_ms: 1500, end_ms: 2500, text: "最亮的星".into() },
            WhisperWord { start_ms: 3200, end_ms: 4200, text: "能否听清".into() },
        ];
        let cjk_aligned = align_script_to_whisper_words(&cjk_lines, &cjk_words, 0, 5000, true);
        assert_eq!(cjk_aligned.len(), 2);
        assert_eq!(cjk_aligned[0].start_ms, 500);
        assert_eq!(cjk_aligned[0].end_ms, 2500);
        assert!(cjk_aligned[0].text.contains("夜"));
        assert!(cjk_aligned[0].text.contains(r"{\kf"));
        assert_eq!(cjk_aligned[1].start_ms, 3200);
        assert_eq!(cjk_aligned[1].end_ms, 4200);

        // 3. Bilingual lyrics with an unmatched middle line -> interpolated smoothly
        let bi_lines = vec![
            (100, "Starlight 闪耀着".to_string()),
            (101, "completely unheard instrumental bridge".to_string()),
            (102, "Forever 在心中".to_string()),
        ];
        let bi_words = vec![
            WhisperWord { start_ms: 1000, end_ms: 1500, text: "Starlight".into() },
            WhisperWord { start_ms: 1600, end_ms: 2400, text: "闪耀着".into() },
            WhisperWord { start_ms: 6000, end_ms: 6600, text: "Forever".into() },
            WhisperWord { start_ms: 6700, end_ms: 7500, text: "在心中".into() },
        ];
        let bi_aligned = align_script_to_whisper_words(&bi_lines, &bi_words, 0, 10_000, false);
        assert_eq!(bi_aligned.len(), 3);
        assert_eq!(bi_aligned[0].start_ms, 1000);
        assert_eq!(bi_aligned[0].end_ms, 2400);
        // Unmatched middle line linearly interpolated between 2400 and 6000
        assert_eq!(bi_aligned[1].start_ms, 2400);
        assert_eq!(bi_aligned[1].end_ms, 6000);
        assert_eq!(bi_aligned[2].start_ms, 6000);
        assert_eq!(bi_aligned[2].end_ms, 7500);
    }
}
