//! Sandboxed download management, path-traversal sanitization, and `0644` permissions.

use crate::CoreError;
use std::cmp::Ordering;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use time::OffsetDateTime;
use time::macros::format_description;

/// Metadata for a single downloaded file tracked in download history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadItem {
    /// Unique identifier for the download.
    pub id: String,
    /// Sanitized file name.
    pub file_name: String,
    /// Full canonicalized destination path.
    pub full_path: PathBuf,
    /// Expected total bytes (`0` if unknown).
    pub total_bytes: u64,
    /// Bytes received so far.
    pub received_bytes: u64,
    /// Completion percentage (`0..=100`).
    pub progress: u8,
    /// Creation/start Unix timestamp in milliseconds.
    pub timestamp_ms: i64,
    /// Whether the download completed successfully.
    pub is_completed: bool,
    /// Whether the download failed or was cancelled.
    pub is_failed: bool,
    /// MIME type reported by the server/engine.
    pub mime_type: String,
}

impl DownloadItem {
    /// Three-way comparison matching C++20 `DownloadItem::operator<=>`:
    /// compares `timestamp_ms` first, then `progress`.
    #[must_use]
    pub fn cmp_order(&self, other: &Self) -> Ordering {
        self.timestamp_ms
            .cmp(&other.timestamp_ms)
            .then_with(|| self.progress.cmp(&other.progress))
    }
}

/// Sanitizes an untrusted filename against path traversal (`../`, `..\`),
/// control characters, NUL bytes, Unicode bidi overrides, and illegal filesystem
/// characters, and appends a MIME-derived extension if missing.
#[must_use]
pub fn sanitize_file_name(file_name: &str, mime_type: &str) -> String {
    // Strip illegal/control/bidi characters FIRST so stripping them cannot
    // re-assemble a `..` traversal sequence (e.g. `.>>.` -> `..`).
    let mut clean: String = file_name
        .chars()
        .filter(|&c| {
            !c.is_control()
                && !matches!(
                    c,
                    '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' | '\0'
                )
                // Strip Unicode directional override / zero-width spoofing chars
                && !matches!(
                    c,
                    '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}'
                )
        })
        .collect();

    while clean.contains("..") {
        clean = clean.replace("..", "");
    }

    clean = clean
        .trim()
        .trim_start_matches('.')
        .trim_end_matches('.')
        .to_string();

    if clean.is_empty() {
        let now = OffsetDateTime::now_utc();
        let fmt = format_description!("[year][month][day]_[hour][minute][second]");
        let stamp = now
            .format(&fmt)
            .unwrap_or_else(|_| "00000000_000000".into());
        clean = format!("WhatsApp_Media_{stamp}");
    }

    if !clean.contains('.') {
        let lower_mime = mime_type.to_ascii_lowercase();
        let ext = if lower_mime.contains("jpeg") || lower_mime.contains("jpg") {
            ".jpg"
        } else if lower_mime.contains("png") {
            ".png"
        } else if lower_mime.contains("webp") {
            ".webp"
        } else if lower_mime.contains("mp4") {
            ".mp4"
        } else if lower_mime.contains("ogg") || lower_mime.contains("opus") {
            ".ogg"
        } else if lower_mime.contains("mp3") || lower_mime.contains("mpeg") {
            ".mp3"
        } else if lower_mime.contains("pdf") {
            ".pdf"
        } else {
            ".bin"
        };
        clean.push_str(ext);
    }

    clean
}

/// Validates that `candidate_name` is a single safe normal filename and returns
/// a non-colliding canonicalized path inside `dir`.
///
/// # Errors
///
/// Returns `CoreError::Io` if `dir` cannot be created or canonicalized, or
/// `CoreError::UnsafePath` if the resolved destination escapes `dir`.
pub fn get_unique_file_path(dir: &Path, base_name: &str) -> Result<PathBuf, CoreError> {
    fs::create_dir_all(dir).map_err(|source| CoreError::Io {
        path: Some(dir.to_path_buf()),
        source,
    })?;
    let canonical_dir = fs::canonicalize(dir).map_err(|source| CoreError::Io {
        path: Some(dir.to_path_buf()),
        source,
    })?;

    // Reject anything other than a single Normal path component.
    let mut components = Path::new(base_name).components();
    let Some(Component::Normal(file_os)) = components.next() else {
        return Err(CoreError::UnsafePath(PathBuf::from(base_name)));
    };
    if components.next().is_some() {
        return Err(CoreError::UnsafePath(PathBuf::from(base_name)));
    }

    let safe_path = Path::new(file_os);
    let stem = safe_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| CoreError::UnsafePath(PathBuf::from(base_name)))?;
    let ext = safe_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{e}"))
        .unwrap_or_default();

    let mut candidate = canonical_dir.join(file_os);
    let mut counter: u32 = 1;
    while fs::symlink_metadata(&candidate).is_ok() {
        candidate = canonical_dir.join(format!("{stem} ({counter}){ext}"));
        counter = counter.saturating_add(1);
    }

    if candidate.parent() != Some(canonical_dir.as_path()) {
        return Err(CoreError::UnsafePath(candidate));
    }

    Ok(candidate)
}

/// Enforces strict non-executable `0644` permissions (`rw-r--r--`) on `file_path`.
///
/// # Errors
///
/// Returns `CoreError::Io` if metadata permissions cannot be updated.
pub fn apply_secure_file_permissions(file_path: &Path) -> Result<(), CoreError> {
    let perms = fs::Permissions::from_mode(0o644);
    fs::set_permissions(file_path, perms).map_err(|source| CoreError::Io {
        path: Some(file_path.to_path_buf()),
        source,
    })
}

/// Sanitizes `suggested_name`, resolves a unique path inside `download_dir`,
/// writes `bytes` using `create_new(true)` (refusing to follow symlinks), and
/// clamps the created file's permissions to `0644` regardless of process `umask`.
///
/// # Errors
///
/// Returns `CoreError` if directory creation, path validation, file write, or
/// `chmod` fails.
pub fn write_downloaded_bytes_secure(
    download_dir: &Path,
    suggested_name: &str,
    mime_type: &str,
    bytes: &[u8],
) -> Result<PathBuf, CoreError> {
    let sanitized = sanitize_file_name(suggested_name, mime_type);
    let dest = get_unique_file_path(download_dir, &sanitized)?;

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(&dest)
        .map_err(|source| CoreError::Io {
            path: Some(dest.clone()),
            source,
        })?;
    file.write_all(bytes).map_err(|source| CoreError::Io {
        path: Some(dest.clone()),
        source,
    })?;
    drop(file);

    apply_secure_file_permissions(&dest)?;
    Ok(dest)
}

/// In-memory download manager state and history tracker.
#[derive(Debug, Clone)]
pub struct DownloadManagerCore {
    download_directory: PathBuf,
    auto_download: bool,
    history: Vec<DownloadItem>,
}

impl DownloadManagerCore {
    /// Creates a new `DownloadManagerCore`, defaulting to `~/Downloads/WhatsApp`
    /// if no explicit directory is supplied.
    ///
    /// # Errors
    ///
    /// Returns `CoreError::Io` if the download directory cannot be created.
    pub fn new(download_directory: Option<PathBuf>) -> Result<Self, CoreError> {
        let dir = download_directory.unwrap_or_else(default_download_directory);
        fs::create_dir_all(&dir).map_err(|source| CoreError::Io {
            path: Some(dir.clone()),
            source,
        })?;
        Ok(Self {
            download_directory: dir,
            auto_download: true,
            history: Vec::new(),
        })
    }

    /// Returns the configured download directory.
    #[must_use]
    pub fn download_directory(&self) -> &Path {
        &self.download_directory
    }

    /// Updates the download directory and ensures it exists.
    ///
    /// # Errors
    ///
    /// Returns `CoreError::Io` if the directory cannot be created.
    pub fn set_download_directory(&mut self, dir: PathBuf) -> Result<(), CoreError> {
        if !dir.as_os_str().is_empty() {
            fs::create_dir_all(&dir).map_err(|source| CoreError::Io {
                path: Some(dir.clone()),
                source,
            })?;
            self.download_directory = dir;
        }
        Ok(())
    }

    /// Returns whether automatic downloads are enabled.
    #[must_use]
    pub const fn auto_download_enabled(&self) -> bool {
        self.auto_download
    }

    /// Sets whether automatic downloads are enabled.
    pub fn set_auto_download_enabled(&mut self, enabled: bool) {
        self.auto_download = enabled;
    }

    /// Prepends a download entry to history (most recent first).
    pub fn record_download(&mut self, item: DownloadItem) {
        self.history.insert(0, item);
    }

    /// Returns a slice of recorded downloads.
    #[must_use]
    pub fn history(&self) -> &[DownloadItem] {
        &self.history
    }

    /// Returns a mutable slice of recorded downloads.
    pub fn history_mut(&mut self) -> &mut [DownloadItem] {
        &mut self.history
    }

    /// Sorts download history using `DownloadItem::cmp_order` (`timestamp_ms`, then `progress`).
    pub fn sort_history_by_progress(&mut self) {
        self.history.sort_by(DownloadItem::cmp_order);
    }
}

/// Computes the default download folder (`$XDG_DOWNLOAD_DIR/WhatsApp` or `~/Downloads/WhatsApp`).
#[must_use]
pub fn default_download_directory() -> PathBuf {
    let base = directories::UserDirs::new()
        .and_then(|u| u.download_dir().map(Path::to_path_buf))
        .or_else(|| directories::BaseDirs::new().map(|b| b.home_dir().join("Downloads")))
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    base.join("WhatsApp")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn sanitize_blocks_traversal_and_special_chars() {
        let t1 = sanitize_file_name("../../etc/shadow", "image/jpeg");
        assert!(!t1.contains(".."));
        assert!(!t1.contains('/'));
        assert!(!t1.contains('\\'));
        assert!(
            std::path::Path::new(&t1)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("jpg"))
        );

        let t2 = sanitize_file_name("..\\..\\Windows\\System32\\cmd.exe", "video/mp4");
        assert!(!t2.contains(".."));
        assert!(!t2.contains('/'));
        assert!(!t2.contains('\\'));

        let special = sanitize_file_name("my<special>:file*name?test|\".pdf", "application/pdf");
        for ch in ['<', '>', ':', '*', '?', '|', '"'] {
            assert!(!special.contains(ch));
        }
        assert!(
            std::path::Path::new(&special)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
        );
    }

    #[test]
    fn secure_write_enforces_0644() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = write_downloaded_bytes_secure(
            dir.path(),
            "../../../evil_script.sh",
            "text/plain",
            b"echo hi",
        )
        .expect("write succeeds");
        let mode = fs::metadata(&path).expect("metadata").permissions().mode() & 0o777;
        assert_eq!(mode, 0o644);
    }
}
