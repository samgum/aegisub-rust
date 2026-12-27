//! AI provider presets, audio timing presets, model ID migration, URL normalization,
//! and session-only in-memory API key resolution.

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

/// Session-only API key stored strictly in memory (never persisted to disk).
static SESSION_API_KEY: Lazy<Mutex<String>> = Lazy::new(|| Mutex::new(String::new()));

/// Preset configuration for an OpenAI-compatible LLM chat endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ProviderPreset {
    pub name: &'static str,
    pub base_url: &'static str,
    pub model: &'static str,
    pub requires_api_key: bool,
}

/// Engine protocol used by an audio timing / forced alignment preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AudioEngineKind {
    Whisper = 0,
    Multimodal = 1,
    LocalAligner = 2,
}

/// Preset configuration for an AI audio timing / speech-to-subtitle / alignment endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct AudioTimingPreset {
    pub name: &'static str,
    pub base_url: &'static str,
    pub model: &'static str,
    pub engine: AudioEngineKind,
    pub requires_api_key: bool,
}

/// All 10 upstream LLM provider presets (SGMY Fork v3.5.1).
pub const PROVIDER_PRESETS: &[ProviderPreset] = &[
    ProviderPreset {
        name: "DeepSeek",
        base_url: "https://api.deepseek.com",
        model: "deepseek-flash",
        requires_api_key: true,
    },
    ProviderPreset {
        name: "DeepSeek Pro (V4)",
        base_url: "https://api.deepseek.com",
        model: "deepseek-v4-pro",
        requires_api_key: true,
    },
    ProviderPreset {
        name: "Google Gemini (OpenAI-compatible)",
        base_url: "https://generativelanguage.googleapis.com/v1beta/openai",
        model: "gemini-4-neon",
        requires_api_key: true,
    },
    ProviderPreset {
        name: "OpenRouter",
        base_url: "https://openrouter.ai/api/v1",
        model: "google/gemini-4-neon",
        requires_api_key: true,
    },
    ProviderPreset {
        name: "Alibaba Cloud Bailian (Qwen 3.8)",
        base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
        model: "qwen3.8-max",
        requires_api_key: true,
    },
    ProviderPreset {
        name: "OpenAI",
        base_url: "https://api.openai.com/v1",
        model: "gpt-6.3-astra",
        requires_api_key: true,
    },
    ProviderPreset {
        name: "xAI Grok",
        base_url: "https://api.x.ai/v1",
        model: "grok-4.7",
        requires_api_key: true,
    },
    ProviderPreset {
        name: "Ollama (Local)",
        base_url: "http://127.0.0.1:11434/v1",
        model: "qwen3:14b",
        requires_api_key: false,
    },
    ProviderPreset {
        name: "LM Studio (Local)",
        base_url: "http://127.0.0.1:1234/v1",
        model: "local-model",
        requires_api_key: false,
    },
    ProviderPreset {
        name: "OpenAI-compatible custom",
        base_url: "https://api.openai.com/v1",
        model: "gpt-6.3-astra",
        requires_api_key: true,
    },
];

/// Extra model IDs offered in the AI settings dropdown.
pub const EXTRA_MODEL_SUGGESTIONS: &[&str] = &[
    "gemini-4-hydrogen",
    "gemini-4-carbon",
    "gemini-3.8-flash",
    "gemini-3.5-flash-lite",
    "google/gemini-4-hydrogen",
    "google/gemini-4-carbon",
    "google/gemini-3.8-flash",
    "deepseek/deepseek-v4-pro",
    "deepseek/deepseek-flash",
    "qwen3.8-flash",
    "gpt-6-luna",
    "gpt-6-sol",
    "gpt-5.5",
];

/// All 8 upstream audio timing presets (SGMY Fork v3.5.1).
pub const AUDIO_TIMING_PRESETS: &[AudioTimingPreset] = &[
    AudioTimingPreset {
        name: "Gemini Multimodal Audio (Gemini 4)",
        base_url: "https://generativelanguage.googleapis.com/v1beta",
        model: "gemini-4-neon",
        engine: AudioEngineKind::Multimodal,
        requires_api_key: true,
    },
    AudioTimingPreset {
        name: "OpenRouter Multimodal Audio",
        base_url: "https://openrouter.ai/api/v1",
        model: "google/gemini-4-neon",
        engine: AudioEngineKind::Multimodal,
        requires_api_key: true,
    },
    AudioTimingPreset {
        name: "OpenAI Audio Transcribe",
        base_url: "https://api.openai.com/v1",
        model: "gpt-transcribe",
        engine: AudioEngineKind::Whisper,
        requires_api_key: true,
    },
    AudioTimingPreset {
        name: "Groq Whisper (Fast)",
        base_url: "https://api.groq.com/openai/v1",
        model: "whisper-large-v3-turbo",
        engine: AudioEngineKind::Whisper,
        requires_api_key: true,
    },
    AudioTimingPreset {
        name: "Alibaba Cloud Bailian (Qwen Omni Audio)",
        base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
        model: "qwen3-omni-flash",
        engine: AudioEngineKind::Multimodal,
        requires_api_key: true,
    },
    AudioTimingPreset {
        name: "SiliconFlow ASR",
        base_url: "https://api.siliconflow.cn/v1",
        model: "FunAudioLLM/SenseVoiceSmall",
        engine: AudioEngineKind::Whisper,
        requires_api_key: true,
    },
    AudioTimingPreset {
        name: "Local Whisper Server (whisper.cpp / faster-whisper)",
        base_url: "http://127.0.0.1:8000/v1",
        model: "whisper-1",
        engine: AudioEngineKind::Whisper,
        requires_api_key: false,
    },
    AudioTimingPreset {
        name: "Local Forced Aligner (HTTP)",
        base_url: "http://127.0.0.1:17890",
        model: "local-aligner",
        engine: AudioEngineKind::LocalAligner,
        requires_api_key: false,
    },
];

/// Return all built-in LLM provider presets.
pub fn provider_presets() -> &'static [ProviderPreset] {
    PROVIDER_PRESETS
}

/// Return all built-in audio timing presets.
pub fn audio_timing_presets() -> &'static [AudioTimingPreset] {
    AUDIO_TIMING_PRESETS
}

/// Return suggested model IDs for a given audio timing preset index.
pub fn model_suggestions_for_audio_preset(index: usize) -> Vec<&'static str> {
    let mut items: Vec<&'static str> = Vec::new();
    let mut push_unique = |m: &'static str| {
        if !items.contains(&m) {
            items.push(m);
        }
    };
    if let Some(preset) = AUDIO_TIMING_PRESETS.get(index) {
        push_unique(preset.model);
    }
    let extras: &[&str] = match index {
        0 => &[
            "gemini-4-neon",
            "gemini-4-hydrogen",
            "gemini-4-carbon",
            "gemini-3.8-flash",
            "gemini-3.5-flash-lite",
        ],
        1 => &[
            "google/gemini-4-neon",
            "google/gemini-4-hydrogen",
            "google/gemini-4-carbon",
            "google/gemini-3.8-flash",
            "openai/gpt-6.3-astra",
            "openai/gpt-audio",
            "qwen/qwen3.8-omni-flash",
        ],
        2 => &["gpt-transcribe", "whisper-1"],
        3 => &["whisper-large-v3-turbo", "whisper-large-v3"],
        4 => &["qwen3-omni-flash", "qwen3.8-omni-flash", "qwen3-asr-flash"],
        _ => &[],
    };
    for &m in extras {
        push_unique(m);
    }
    items
}

/// Migrate retired / sunsetting model IDs to their active replacements.
pub fn sanitize_model_id(model: &str) -> String {
    let trimmed = model.trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "deepseek-chat" => "deepseek-flash".to_string(),
        "deepseek-reasoner" => "deepseek-v4-pro".to_string(),
        "gemini-2.5-flash" | "gemini-2.5-flash-preview" | "gemini-4-argon" => {
            "gemini-4-neon".to_string()
        }
        "gemini-2.5-pro" => "gemini-4-hydrogen".to_string(),
        "google/gemini-2.5-flash" | "google/gemini-4-argon" => "google/gemini-4-neon".to_string(),
        "google/gemini-2.5-pro" => "google/gemini-4-hydrogen".to_string(),
        _ => trimmed.to_string(),
    }
}

/// Get the current in-memory session API key (empty string if unset).
pub fn get_session_api_key() -> String {
    SESSION_API_KEY.lock().clone()
}

/// Set the in-memory session API key (trimmed; never written to disk).
pub fn set_session_api_key(key: impl AsRef<str>) {
    let mut guard = SESSION_API_KEY.lock();
    *guard = key.as_ref().trim().to_string();
}

/// Clear the in-memory session API key.
pub fn clear_session_api_key() {
    SESSION_API_KEY.lock().clear();
}

/// Returns `true` if `base_url` points to a loopback endpoint (`127.0.0.1`, `localhost`, or `[::1]`)
/// that does not require an API key.
pub fn is_local_endpoint(base_url: &str) -> bool {
    let lower = base_url.to_ascii_lowercase();
    lower.contains("://127.0.0.1")
        || lower.contains("://localhost")
        || lower.contains("://[::1]")
}

/// Returns `true` if `base_url` is Google's native Gemini REST endpoint (non-OpenAI-compat).
pub fn is_gemini_native_endpoint(base_url: &str) -> bool {
    let lower = base_url.to_ascii_lowercase();
    lower.contains("generativelanguage.googleapis.com") && !lower.contains("/openai")
}

/// Return the host-specific environment variable name associated with `base_url`, if any.
pub fn host_api_key_env_var(base_url: &str) -> Option<&'static str> {
    let u = base_url.to_ascii_lowercase();
    if u.contains("deepseek") {
        Some("DEEPSEEK_API_KEY")
    } else if u.contains("openrouter") {
        Some("OPENROUTER_API_KEY")
    } else if u.contains("generativelanguage.googleapis.com") {
        Some("GEMINI_API_KEY")
    } else if u.contains("dashscope") || u.contains("aliyuncs") {
        Some("DASHSCOPE_API_KEY")
    } else if u.contains("api.x.ai") {
        Some("XAI_API_KEY")
    } else if u.contains("groq.com") {
        Some("GROQ_API_KEY")
    } else if u.contains("siliconflow") {
        Some("SILICONFLOW_API_KEY")
    } else if u.contains("openai.com") {
        Some("OPENAI_API_KEY")
    } else {
        None
    }
}

/// Resolve an API key using a caller-supplied environment lookup function (useful for deterministic testing).
///
/// Precedence:
/// 1. `explicit_key` (if non-empty after trimming)
/// 2. `session_key` (in-memory session key, if non-empty after trimming)
/// 3. `AEGISUB_AI_API_KEY`
/// 4. Host-specific env var (e.g. `DEEPSEEK_API_KEY`, `GEMINI_API_KEY`, `OPENAI_API_KEY`, ...)
pub fn resolve_api_key_with_env<F>(
    base_url: &str,
    explicit_key: Option<&str>,
    session_key: Option<&str>,
    mut env_lookup: F,
) -> Option<String>
where
    F: FnMut(&str) -> Option<String>,
{
    if let Some(k) = explicit_key {
        let t = k.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    if let Some(k) = session_key {
        let t = k.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    if let Some(v) = env_lookup("AEGISUB_AI_API_KEY") {
        let t = v.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    if let Some(var_name) = host_api_key_env_var(base_url) {
        if let Some(v) = env_lookup(var_name) {
            let t = v.trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
    }
    None
}

/// Resolve an API key from explicit parameter -> in-memory session key -> `AEGISUB_AI_API_KEY`
/// -> host-specific environment variable. Never reads from or writes to disk.
pub fn resolve_api_key(base_url: &str, explicit_key: Option<&str>) -> Option<String> {
    let session = get_session_api_key();
    let session_opt = if session.is_empty() {
        None
    } else {
        Some(session.as_str())
    };
    resolve_api_key_with_env(base_url, explicit_key, session_opt, |name| {
        std::env::var(name).ok()
    })
}

/// Normalize a base URL to an OpenAI-compatible `/chat/completions` URL.
pub fn chat_completions_url(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.ends_with("/chat/completions") {
        trimmed.to_string()
    } else {
        format!("{trimmed}/chat/completions")
    }
}

/// Normalize a base URL to an OpenAI-compatible `/models` URL.
pub fn models_url(base_url: &str) -> String {
    let mut trimmed = base_url.trim().trim_end_matches('/');
    if let Some(stripped) = trimmed.strip_suffix("/chat/completions") {
        trimmed = stripped;
    }
    if trimmed.ends_with("/models") {
        trimmed.to_string()
    } else {
        format!("{trimmed}/models")
    }
}

/// Normalize a base URL to an OpenAI/Whisper-compatible `/audio/transcriptions` URL.
pub fn audio_transcriptions_url(base_url: &str) -> String {
    let mut trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.ends_with("/audio/transcriptions") {
        return trimmed.to_string();
    }
    if let Some(stripped) = trimmed.strip_suffix("/chat/completions") {
        trimmed = stripped;
    } else if let Some(stripped) = trimmed.strip_suffix("/models") {
        trimmed = stripped;
    }
    format!("{trimmed}/audio/transcriptions")
}

/// Build the native Google Gemini `:generateContent` URL for `model`.
pub fn gemini_generate_content_url(base_url: &str, model: &str) -> String {
    let base = base_url.trim().trim_end_matches('/');
    let m = model.trim();
    let m = m.strip_prefix("models/").unwrap_or(m);
    format!("{base}/models/{m}:generateContent")
}

/// Normalize a local forced aligner base URL to its `/align` endpoint.
pub fn local_aligner_url(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.contains("/align") {
        trimmed.to_string()
    } else {
        format!("{trimmed}/align")
    }
}

pub(crate) fn is_openai_o_series(model: &str) -> bool {
    let m = model.to_ascii_lowercase();
    m.starts_with("o1")
        || m.starts_with("o3")
        || m.starts_with("o4")
        || m.contains("/o1")
        || m.contains("/o3")
        || m.contains("/o4")
}

pub(crate) fn is_reasoning_model_id(model: &str) -> bool {
    let m = model.to_ascii_lowercase();
    m.contains("deepseek-reasoner") || m.contains("deepseek-r1") || is_openai_o_series(&m)
}

pub(crate) fn is_qwen_thinking_capable(base_url: &str, model: &str) -> bool {
    let u = base_url.to_ascii_lowercase();
    let m = model.to_ascii_lowercase();
    (u.contains("dashscope") || u.contains("aliyuncs"))
        && (m.contains("qwen3") || m.contains("qwq"))
}

pub(crate) fn is_deepseek_endpoint(base_url: &str) -> bool {
    base_url.to_ascii_lowercase().contains("deepseek")
}
