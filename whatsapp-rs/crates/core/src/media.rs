//! `wa-media://` scheme validation, origin gating, MIME magic sniffing, and caller payloads.

use crate::CoreError;
use crate::policy::is_trusted_host;
use base64::Engine;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use url::Url;

/// Transcoding parameters mirroring `MediaTranscodeOptions` in `mediaschemehandler.h`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaTranscodeOptions {
    /// Target video bitrate in kbps.
    pub video_bitrate_kbps: u32,
    /// `libvpx` CPU-used speed preset (`0..=16`).
    pub cpu_used: u8,
    /// Whether to attempt VA-API hardware acceleration before software fallback.
    pub hardware_acceleration: bool,
}

impl Default for MediaTranscodeOptions {
    fn default() -> Self {
        Self {
            video_bitrate_kbps: 1500,
            cpu_used: 8,
            hardware_acceleration: true,
        }
    }
}

/// Supported endpoints under `wa-media://`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaEndpoint {
    /// `wa-media://app/transcode` or `wa-media://transcode`
    Transcode,
    /// `wa-media://play`
    Play,
    /// `wa-media://caller`
    Caller,
}

/// Bounds-safe MIME magic-number detection over a byte slice.
#[must_use]
pub fn detect_mime_type(bytes: &[u8]) -> &'static str {
    if bytes.len() >= 4 {
        if bytes[..4] == [0x89, b'P', b'N', b'G'] {
            return "image/png";
        }
        if bytes[..3] == [0xFF, 0xD8, 0xFF] {
            return "image/jpeg";
        }
        if &bytes[..4] == b"OggS" {
            return "audio/ogg";
        }
    }
    if bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        return "image/gif";
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return "image/webp";
    }
    if bytes.len() >= 8 && &bytes[4..8] == b"ftyp" {
        return "video/mp4";
    }
    if bytes.len() >= 4 && bytes[..4] == [0x1A, 0x45, 0xDF, 0xA3] {
        return "video/webm";
    }
    "application/octet-stream"
}

/// Validates that a `wa-media://` request originates from a trusted `WhatsApp`
/// origin (or `wa-media://` itself) and routes to a known endpoint.
///
/// # Errors
///
/// Returns `CoreError::InvalidUrl` if `request_url` is malformed,
/// `CoreError::UntrustedOrigin` if `initiator_origin` is missing or not a
/// trusted `WhatsApp` host, or `CoreError::UnknownMediaEndpoint` if the endpoint
/// does not match `transcode`, `play`, or `caller`.
pub fn validate_scheme_request(
    request_url: &str,
    initiator_origin: Option<&str>,
) -> Result<MediaEndpoint, CoreError> {
    let origin = initiator_origin
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| CoreError::UntrustedOrigin("<missing>".into()))?;

    let parsed_origin =
        Url::parse(origin).map_err(|_| CoreError::UntrustedOrigin(origin.to_owned()))?;
    let origin_scheme = parsed_origin.scheme();
    let origin_host = parsed_origin.host_str().unwrap_or("");
    let origin_trusted =
        (origin_scheme == "https" && is_trusted_host(origin_host)) || origin_scheme == "wa-media";
    if !origin_trusted {
        return Err(CoreError::UntrustedOrigin(origin.to_owned()));
    }

    let parsed_req = Url::parse(request_url).map_err(|source| CoreError::InvalidUrl {
        input: request_url.to_owned(),
        source,
    })?;
    if parsed_req.scheme() != "wa-media" {
        return Err(CoreError::UnknownMediaEndpoint(request_url.to_owned()));
    }

    let host = parsed_req.host_str().unwrap_or("");
    let path = parsed_req.path();
    if host == "transcode" || path.contains("transcode") {
        Ok(MediaEndpoint::Transcode)
    } else if host == "play" || path.contains("play") {
        Ok(MediaEndpoint::Play)
    } else if host == "caller" || path.contains("caller") {
        Ok(MediaEndpoint::Caller)
    } else {
        Err(CoreError::UnknownMediaEndpoint(request_url.to_owned()))
    }
}

/// Computes lowercase hex SHA-256 digest of a media payload for content-addressed caching.
#[must_use]
pub fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex::encode(hasher.finalize())
}

/// Parsed incoming call metadata sent to `wa-media://caller`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallerInfo {
    /// Sanitized display name of the caller.
    pub name: String,
    /// Whether the incoming call is a video call.
    pub is_video: bool,
    /// Decoded avatar bytes if a valid image data URI was supplied.
    pub avatar_bytes: Option<Vec<u8>>,
}

#[derive(Deserialize)]
struct RawCallerPayload {
    #[serde(default)]
    name: String,
    #[serde(default, rename = "isVideo")]
    is_video: bool,
    #[serde(default)]
    avatar: String,
}

/// Parses and sanitizes a JSON payload posted to `wa-media://caller`.
///
/// # Errors
///
/// Returns `CoreError::Json` if `payload` is not valid JSON.
pub fn parse_caller_payload(payload: &[u8]) -> Result<CallerInfo, CoreError> {
    let raw: RawCallerPayload = serde_json::from_slice(payload)?;
    let clean_name: String = raw
        .name
        .trim()
        .chars()
        .take(200)
        .filter(|&c| !matches!(c, '<' | '>' | '&' | '"' | '\'') && !c.is_control())
        .collect();
    let name = if clean_name.is_empty() {
        "WhatsApp Contact".to_owned()
    } else {
        clean_name
    };

    let avatar_bytes = raw
        .avatar
        .split_once("base64,")
        .and_then(|(_, b64)| {
            base64::engine::general_purpose::STANDARD
                .decode(b64.trim())
                .ok()
        })
        .filter(|bytes| {
            !bytes.is_empty()
                && matches!(
                    detect_mime_type(bytes),
                    "image/png" | "image/jpeg" | "image/webp" | "image/gif"
                )
        });

    Ok(CallerInfo {
        name,
        is_video: raw.is_video,
        avatar_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mime_sniffing_matches_magic_bytes() {
        assert_eq!(
            detect_mime_type(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]),
            "image/png"
        );
        assert_eq!(
            detect_mime_type(&[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0x4A, 0x46]),
            "image/jpeg"
        );
        assert_eq!(
            detect_mime_type(&[0x00, 0x00, 0x00, 0x18, b'f', b't', b'y', b'p']),
            "video/mp4"
        );
        assert_eq!(detect_mime_type(b"RIFF\x00\x00\x00\x00WEBP"), "image/webp");
        assert_eq!(detect_mime_type(b"random"), "application/octet-stream");
    }

    #[test]
    fn origin_gating_rejects_untrusted_and_missing_origins() {
        assert!(matches!(
            validate_scheme_request("wa-media://app/transcode", Some("https://web.whatsapp.com")),
            Ok(MediaEndpoint::Transcode)
        ));
        assert!(matches!(
            validate_scheme_request("wa-media://play", Some("https://evil.com")),
            Err(CoreError::UntrustedOrigin(_))
        ));
        assert!(matches!(
            validate_scheme_request("wa-media://play", None),
            Err(CoreError::UntrustedOrigin(_))
        ));
    }
}
