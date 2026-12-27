//! Unified error types for `aegisub-audio`.

use thiserror::Error;

/// Error type for all audio subsystem operations.
#[derive(Debug, Error)]
pub enum AudioError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Audio file not found: {0}")]
    FileNotFound(String),

    #[error("Audio data not found: {0}")]
    DataNotFound(String),

    #[error("Audio provider error: {0}")]
    Provider(String),

    #[error("Audio decode error: {0}")]
    Decode(String),

    #[error("Audio player open error: {0}")]
    PlayerOpen(String),

    #[error("Invalid audio parameter: {0}")]
    InvalidParameter(String),
}

/// Convenience `Result` alias using [`AudioError`].
pub type Result<T> = std::result::Result<T, AudioError>;
