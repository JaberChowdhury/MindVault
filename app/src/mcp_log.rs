//! Structured MCP activity log: one JSON object per line in
//! `<vault>/.mindvault/mcp-log.jsonl`, appended by the `mindvault-mcp`
//! server process on every request and tailed live by the GUI's MCP
//! log modal (Settings → General → MCP server → View log, the
//! `open-mcp-log` command, or the status-bar MCP indicator).
//!
//! The file is the IPC: the server is a separate process launched by
//! the MCP client, so there is no socket to the GUI to stream over —
//! and a file survives both processes restarting, which is what you
//! want when debugging "what did the agent just do to my vault?".
//! Entries are capped (arguments/result truncated, secrets redacted)
//! and the file rotates by truncation once it passes [`MAX_LOG_BYTES`]
//! (keeping the newest half), so a chatty client cannot fill the disk.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Rotate (keep newest half) past this size.
pub(crate) const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;
/// Per-field cap for stored arguments/result JSON text.
const MAX_FIELD_CHARS: usize = 4000;

/// One MCP request as the log modal shows it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct McpLogEntry {
    /// RFC 3339 local time the request finished.
    pub(crate) time: String,
    /// Tool name, or the protocol method (`initialize`,
    /// `resources/read`, `prompts/get`, …).
    pub(crate) tool: String,
    /// Client name/version from `initialize`, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) client: Option<String>,
    /// Wall time of the call.
    pub(crate) duration_ms: u64,
    /// `ok` or `error`.
    pub(crate) status: String,
    /// Capability tier the tool needed (`read`/`write`/`destructive`/`admin`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) tier: Option<String>,
    /// Pretty-printed arguments (redacted + truncated), when any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) args: Option<String>,
    /// Pretty-printed result or error message (truncated).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) result: Option<String>,
}

impl McpLogEntry {
    pub(crate) fn is_error(&self) -> bool {
        self.status == "error"
    }

    /// Does this entry match a free-text filter (tool/client/status/
    /// args/result, case-insensitive)?
    pub(crate) fn matches(&self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return true;
        }
        let haystack = format!(
            "{} {} {} {} {}",
            self.tool,
            self.client.as_deref().unwrap_or_default(),
            self.status,
            self.args.as_deref().unwrap_or_default(),
            self.result.as_deref().unwrap_or_default()
        )
        .to_lowercase();
        haystack.contains(&query)
    }
}

/// `<vault>/.mindvault/mcp-log.jsonl`.
pub(crate) fn log_path(vault: &Path) -> PathBuf {
    crate::vault_config::vault_config_dir(vault).join("mcp-log.jsonl")
}

/// Redact secret-looking values and truncate, for storage/display.
/// Keys containing token/password/secret/key (case-insensitive) have
/// their values replaced, recursively.
pub(crate) fn sanitize(value: &Value) -> String {
    fn redact(value: &Value) -> Value {
        match value {
            Value::Object(map) => Value::Object(
                map.iter()
                    .map(|(key, value)| {
                        let lower = key.to_lowercase();
                        if ["token", "password", "secret", "api_key", "apikey"]
                            .iter()
                            .any(|needle| lower.contains(needle))
                        {
                            (key.clone(), Value::String("<redacted>".to_string()))
                        } else {
                            (key.clone(), redact(value))
                        }
                    })
                    .collect(),
            ),
            Value::Array(items) => Value::Array(items.iter().map(redact).collect()),
            other @ (Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)) => {
                other.clone()
            }
        }
    }
    let text = serde_json::to_string_pretty(&redact(value)).unwrap_or_else(|_| value.to_string());
    truncate(&text)
}

pub(crate) fn truncate(text: &str) -> String {
    if text.chars().count() <= MAX_FIELD_CHARS {
        return text.to_string();
    }
    let mut out: String = text.chars().take(MAX_FIELD_CHARS).collect();
    out.push_str("\n… (truncated)");
    out
}

/// Append one entry. Best-effort: logging must never fail a tool call.
pub(crate) fn append(vault: &Path, entry: &McpLogEntry) {
    let path = log_path(vault);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    rotate_if_needed(&path);
    let Ok(line) = serde_json::to_string(entry) else {
        return;
    };
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(file, "{line}");
    }
}

fn rotate_if_needed(path: &Path) {
    let Ok(meta) = std::fs::metadata(path) else {
        return;
    };
    if meta.len() <= MAX_LOG_BYTES {
        return;
    }
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    // Keep the newest half, aligned to a line boundary.
    let half = text.len() / 2;
    let start = text[half..]
        .find('\n')
        .map(|offset| half + offset + 1)
        .unwrap_or(text.len());
    let _ = crate::save::atomic_write(path, &text[start..]);
}

/// Read the newest `limit` entries (oldest first). Malformed lines are
/// skipped — a torn final line from a killed server must not hide the
/// rest of the log.
pub(crate) fn read_tail(vault: &Path, limit: usize) -> Vec<McpLogEntry> {
    let Ok(text) = std::fs::read_to_string(log_path(vault)) else {
        return Vec::new();
    };
    let mut entries: Vec<McpLogEntry> = text
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    if entries.len() > limit {
        entries.drain(..entries.len() - limit);
    }
    entries
}

/// File size + mtime fingerprint, so the GUI can cheaply tell whether
/// the log changed since the last poll.
pub(crate) fn fingerprint(vault: &Path) -> (u64, Option<std::time::SystemTime>) {
    match std::fs::metadata(log_path(vault)) {
        Ok(meta) => (meta.len(), meta.modified().ok()),
        Err(_) => (0, None),
    }
}

/// Clear the log (the modal's Clear button).
pub(crate) fn clear(vault: &Path) -> Result<(), String> {
    let path = log_path(vault);
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("could not clear MCP log: {error}")),
    }
}

/// Export entries as pretty JSON (the modal's Export button writes
/// this beside the vault root / chosen path).
pub(crate) fn export_json(entries: &[McpLogEntry]) -> String {
    serde_json::to_string_pretty(entries).unwrap_or_else(|_| "[]".to_string())
}

/// Now, RFC 3339 local — the timestamp format entries carry.
pub(crate) fn now_stamp() -> String {
    chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn entry(tool: &str, status: &str) -> McpLogEntry {
        McpLogEntry {
            time: "2026-12-23T23:30:00+06:00".to_string(),
            tool: tool.to_string(),
            client: Some("claude-code 1.0".to_string()),
            duration_ms: 12,
            status: status.to_string(),
            tier: Some("read".to_string()),
            args: Some("{\"query\": \"plan\"}".to_string()),
            result: Some("{\"count\": 1}".to_string()),
        }
    }

    #[test]
    fn append_read_clear_round_trip() {
        let vault =
            std::env::temp_dir().join(format!("mindvault-mcp-log-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&vault);
        std::fs::create_dir_all(&vault).unwrap();
        append(&vault, &entry("search_notes", "ok"));
        append(&vault, &entry("delete_note", "error"));
        let entries = read_tail(&vault, 10);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].tool, "search_notes");
        assert!(entries[1].is_error());
        assert!(entries[0].matches("PLAN"));
        assert!(!entries[0].matches("delete"));
        assert_eq!(read_tail(&vault, 1).len(), 1);
        clear(&vault).unwrap();
        assert!(read_tail(&vault, 10).is_empty());
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn sanitize_redacts_secrets_and_truncates() {
        let value = serde_json::json!({
            "token": "abc123",
            "nested": { "api_key": "xyz", "path": "Plan.md" }
        });
        let text = sanitize(&value);
        assert!(!text.contains("abc123"), "{text}");
        assert!(!text.contains("xyz"), "{text}");
        assert!(text.contains("Plan.md"));
        let long = sanitize(&serde_json::json!({ "content": "x".repeat(9000) }));
        assert!(long.contains("truncated"));
    }
}
