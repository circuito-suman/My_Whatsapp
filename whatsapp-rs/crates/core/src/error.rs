//! Error types for `whatsapp-core`.

use std::path::PathBuf;
use thiserror::Error;

/// Errors returned by core domain operations.
#[derive(Debug, Error)]
pub enum CoreError {
    /// An I/O operation failed.
    #[error("I/O error at {path:?}: {source}")]
    Io {
        /// Associated filesystem path, if any.
        path: Option<PathBuf>,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },

    /// A URL could not be parsed.
    #[error("invalid URL '{input}': {source}")]
    InvalidUrl {
        /// Raw URL string.
        input: String,
        /// Parser error.
        #[source]
        source: url::ParseError,
    },

    /// A `wa-media://` request originated from an untrusted or missing origin.
    #[error("untrusted wa-media:// request origin: {0}")]
    UntrustedOrigin(String),

    /// A `wa-media://` endpoint was not recognized.
    #[error("unknown wa-media:// endpoint: {0}")]
    UnknownMediaEndpoint(String),

    /// A download destination attempted path traversal or symlink escape.
    #[error("unsafe download path rejected for {0:?}")]
    UnsafePath(PathBuf),

    /// Settings serialization or deserialization failed.
    #[error("settings parse error: {0}")]
    SettingsParse(#[from] toml::de::Error),

    /// Settings serialization failed.
    #[error("settings serialize error: {0}")]
    SettingsSerialize(#[from] toml::ser::Error),

    /// JSON payload parsing failed.
    #[error("JSON parse error: {0}")]
    Json(#[from] serde_json::Error),

    /// Base64 decoding failed.
    #[error("base64 decode error: {0}")]
    Base64(#[from] base64::DecodeError),
}
