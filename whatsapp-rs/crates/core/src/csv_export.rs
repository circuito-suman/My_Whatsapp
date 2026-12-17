//! Chat CSV exporter with CWE-1236 formula-injection defense.

use crate::CoreError;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

/// A single extracted chat message ready for CSV export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatMessage {
    /// Timestamp string from the `WhatsApp` DOM.
    pub timestamp: String,
    /// Sender display name (`Me`, `Contact`, or contact name).
    pub sender: String,
    /// Message text or attachment placeholder.
    pub content: String,
}

/// Mitigates CWE-1236 (CSV Formula Injection) by prefixing cells that begin
/// with formula triggers (`=`, `+`, `-`, `@`, `\t`, `\r`) with an apostrophe `'`.
#[must_use]
pub fn sanitize_csv_cell(text: &str) -> String {
    if text.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{text}")
    } else {
        text.to_owned()
    }
}

/// Formats a slice of `ChatMessage` rows into RFC-4180 CSV with CWE-1236 sanitization.
#[must_use]
pub fn format_csv(messages: &[ChatMessage]) -> String {
    let mut out = String::from("Timestamp,Sender,Message\n");
    for msg in messages {
        let ts = escape_and_sanitize(&msg.timestamp);
        let sender = escape_and_sanitize(&msg.sender);
        let content = escape_and_sanitize(&msg.content);
        out.push('"');
        out.push_str(&ts);
        out.push_str("\",\"");
        out.push_str(&sender);
        out.push_str("\",\"");
        out.push_str(&content);
        out.push_str("\"\n");
    }
    out
}

fn escape_and_sanitize(raw: &str) -> String {
    // Sanitize formula prefix BEFORE doubling quotes so a leading `"` cannot hide
    // a formula trigger when stripped or unescaped, while also keeping quotes escaped.
    let sanitized = sanitize_csv_cell(raw);
    sanitized.replace('"', "\"\"")
}

/// Exports `messages` to `path` as CSV with private `0600` file permissions.
///
/// # Errors
///
/// Returns `CoreError::Io` if creating, writing, or setting permissions on `path` fails.
pub fn export_csv_to_file(path: &Path, messages: &[ChatMessage]) -> Result<(), CoreError> {
    let csv = format_csv(messages);
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .map_err(|source| CoreError::Io {
            path: Some(path.to_path_buf()),
            source,
        })?;
    file.write_all(csv.as_bytes())
        .map_err(|source| CoreError::Io {
            path: Some(path.to_path_buf()),
            source,
        })?;
    drop(file);

    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(|source| {
        CoreError::Io {
            path: Some(path.to_path_buf()),
            source,
        }
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cwe_1236_neutralizes_all_formula_prefixes() {
        for prefix in ['=', '+', '-', '@', '\t', '\r'] {
            let payload = format!("{prefix}CMD|'/C calc'!A0");
            let safe = sanitize_csv_cell(&payload);
            assert!(
                safe.starts_with('\''),
                "payload {payload:?} was not prefixed"
            );
        }
        assert_eq!(sanitize_csv_cell("Hello, world!"), "Hello, world!");
    }

    #[test]
    fn quoted_field_splitting_payload_remains_single_cell() {
        let msgs = vec![ChatMessage {
            timestamp: "10:00".into(),
            sender: "Attacker".into(),
            content: "hello\",=HYPERLINK(\"http://evil\",\"click\")".into(),
        }];
        let csv = format_csv(&msgs);
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[1].contains("\"\""));
    }
}
