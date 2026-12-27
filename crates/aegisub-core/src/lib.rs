//! `aegisub-core`: Pure-Rust equivalent of `libaegisub` for `aegisub-rust` (SGMY Fork v3.5.1).
//!
//! Cross-platform across Windows, macOS, Linux, and Android (`aarch64-linux-android`).

pub mod calltip;
pub mod character_count;
pub mod charset;
pub mod color;
pub mod dialogue_parser;
pub mod hotkey;
pub mod kana;
pub mod karaoke;
pub mod keyframe;
pub mod language_match;
pub mod line_wrap;
pub mod log;
pub mod mru;
pub mod options;
pub mod path;
pub mod signal;
pub mod string_codec;
pub mod text_util;
pub mod thesaurus;
pub mod time;
pub mod update_checker;
pub mod uuencode;
pub mod vfr;
pub mod ycbcr;

use thiserror::Error;

/// Unified error type for `aegisub-core`.
#[derive(Debug, Error)]
pub enum Error {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("Invalid color: {0}")]
    InvalidColor(String),

    #[error("Encoding error: {0}")]
    Encoding(String),

    #[error("Invalid framerate: {0}")]
    InvalidFramerate(String),

    #[error("Invalid colorspace: {0}")]
    InvalidColorspace(String),

    #[error("Invalid keyframe file: {0}")]
    InvalidKeyframe(String),

    #[error("Configuration error: {0}")]
    Config(String),

    #[error("MRU error: {0}")]
    Mru(String),

    #[error("Invalid path token: {0}")]
    InvalidPathToken(String),

    #[error("Thesaurus error: {0}")]
    Thesaurus(String),

    #[error("Update check error: {0}")]
    UpdateCheck(String),
}

/// Convenience `Result` alias using [`Error`].
pub type Result<T> = std::result::Result<T, Error>;

// Top-level re-exports of the most frequently used core primitives
pub use calltip::{get_calltip, Calltip};
pub use character_count::{character_count, index_of_character, max_line_length, IgnoreFlags};
pub use charset::{
    decode_bytes, detect_encoding, detect_encoding_file, encode_string, iso6937_decode,
    iso6937_encode, DetectReason,
};
pub use color::{hsl_to_hsv, hsl_to_rgb, hsv_to_hsl, hsv_to_rgb, rgb_to_hsl, rgb_to_hsv, Color};
pub use dialogue_parser::{
    mark_drawings, split_words, syntax_highlight, tokenize_dialogue_body, DialogueToken,
    DialogueTokenType, SyntaxStyle, SyntaxToken,
};
pub use hotkey::{Combo, HotkeyMap};
pub use kana::{
    auto_match_karaoke, kana_to_romaji, romaji_to_kana, KanaPair, KaraokeMatchResult,
    KaraokeMatcher, MatchGroupRange,
};
pub use karaoke::{Karaoke, KaraokeSyllable};
pub use keyframe::{load_keyframes, load_keyframes_str, save_keyframes};
pub use language_match::{languages_match, LanguageInfo};
pub use line_wrap::{wrap_lines, WrapMode};
pub use log::{JsonEmitter, LogEmitter, LogSink, Severity, SinkMessage};
pub use mru::{MruManager, MRU_KEYS};
pub use options::{OptionValue, Options};
pub use path::{normalize_path, PathManager, PATH_TOKENS};
pub use signal::{Connection, ConnectionScope, Signal};
pub use string_codec::{inline_string_decode, inline_string_encode};
pub use text_util::{fold_case, ifind, is_unicode_whitespace, TaglessFindHelper};
pub use thesaurus::{Thesaurus, ThesaurusEntry};
pub use time::{SmpteFormatter, Time, MAX_TIME_MS};
pub use update_checker::{is_build_commit, is_newer_release, parse_release, Release};
pub use uuencode::{uu_decode, uu_decode_str, uu_encode};
pub use vfr::{Framerate, TimeMode};
pub use ycbcr::{guess_colorspace, HeaderColorspace, YCbCrConverter, YCbCrMatrix, YCbCrRange};
