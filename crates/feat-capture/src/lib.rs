//! Global quick capture (optional feature 4): a timestamped,
//! source-tagged entry appended to `Inbox.md`, plus triage — list
//! the untriaged entries and move one into a note / daily note.
//!
//! Entry format (one checkbox line, continuation lines indented):
//!
//! ```markdown
//! - [ ] <!-- mv-capture ts=2026-12-26T20:49:00+06:00 source=cli --> buy milk
//!   second line of the same capture
//! ```
//!
//! The HTML comment is invisible in rendered markdown but carries
//! the machine-readable timestamp + source (`cli`, `app`, `hotkey`,
//! …). Untriaged = still an unchecked `mv-capture` checkbox; the
//! user can also just tick/delete lines by hand and triage agrees.
//!
//! Global hotkey: on Wayland, [`hotkey`] registers through the
//! XDG GlobalShortcuts portal (the compositor owns the binding;
//! GNOME 45+/KDE 6 implement it). Where the portal is missing —
//! wlroots, X11, Windows, macOS — the status says so and the
//! fallback is the CLI, `mindvault capture --inbox "text"` bound
//! to any key in the OS shortcut settings. In-app, the mini
//! capture modal covers the rest.

pub mod hotkey;
pub use hotkey::{GlobalHotkey, HotkeyStatus};

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Default inbox note, vault root.
pub const INBOX_FILE: &str = "Inbox.md";
const MARKER: &str = "mv-capture";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// ISO-8601-ish timestamp as written (`2026-12-26T20:49:00+06:00`).
    pub timestamp: String,
    /// Where the capture came from (`cli`, `app`, …).
    pub source: String,
    /// Capture text, continuation lines rejoined with `\n`.
    pub text: String,
    /// 0-based line index of the checkbox line in the inbox.
    pub line: usize,
}

fn sanitize_token(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '+' | '.' | 'T') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let cleaned = cleaned.trim_matches('-').to_string();
    if cleaned.is_empty() {
        "unknown".to_string()
    } else {
        cleaned
    }
}

/// Format one capture entry (no trailing newline).
pub fn format_entry(timestamp: &str, source: &str, text: &str) -> String {
    let mut lines = text.trim().lines();
    let first = lines.next().unwrap_or("").trim_end();
    let mut out = format!(
        "- [ ] <!-- {MARKER} ts={} source={} --> {first}",
        sanitize_token(timestamp),
        sanitize_token(source),
    );
    for line in lines {
        out.push_str("\n  ");
        out.push_str(line.trim_end());
    }
    out
}

/// Append an entry to inbox `content`, creating the `# Inbox`
/// header when the note is empty/new. Pure; see
/// [`append_to_inbox`] for the file version.
pub fn append_entry(content: &str, timestamp: &str, source: &str, text: &str) -> String {
    let entry = format_entry(timestamp, source, text);
    if content.trim().is_empty() {
        return format!("# Inbox\n\n{entry}\n");
    }
    let mut out = content.to_string();
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&entry);
    out.push('\n');
    out
}

fn parse_marker(line: &str) -> Option<(String, String, String)> {
    let rest = line.strip_prefix("- [ ] <!-- ")?;
    let (meta, text) = rest.split_once(" --> ")?;
    let mut timestamp = String::new();
    let mut source = String::new();
    let mut parts = meta.split_whitespace();
    if parts.next()? != MARKER {
        return None;
    }
    for part in parts {
        if let Some(value) = part.strip_prefix("ts=") {
            timestamp = value.to_string();
        } else if let Some(value) = part.strip_prefix("source=") {
            source = value.to_string();
        }
    }
    if timestamp.is_empty() {
        return None;
    }
    Some((timestamp, source, text.to_string()))
}

/// All untriaged entries in inbox `content`, in file order.
/// Checked (`- [x]`) or hand-written lines are not entries.
pub fn parse_untriaged(content: &str) -> Vec<Entry> {
    let lines: Vec<&str> = content.lines().collect();
    let mut entries = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        if let Some((timestamp, source, first)) = parse_marker(lines[index]) {
            let mut text = first;
            let mut next = index + 1;
            while next < lines.len()
                && lines[next].starts_with("  ")
                && !lines[next].trim().is_empty()
            {
                text.push('\n');
                text.push_str(lines[next].trim());
                next += 1;
            }
            entries.push(Entry {
                timestamp,
                source,
                text,
                line: index,
            });
            index = next;
        } else {
            index += 1;
        }
    }
    entries
}

/// Move untriaged entry `entry_index` (index into
/// [`parse_untriaged`]) out of the inbox into `target` content.
/// Returns `(new_inbox, new_target)`, or `None` if there is no
/// such entry. The target gets the plain text (marker stripped)
/// appended as its own paragraph/block.
pub fn triage_move(inbox: &str, entry_index: usize, target: &str) -> Option<(String, String)> {
    let entries = parse_untriaged(inbox);
    let entry = entries.get(entry_index)?;
    let lines: Vec<&str> = inbox.lines().collect();
    let mut end = entry.line + 1;
    while end < lines.len() && lines[end].starts_with("  ") && !lines[end].trim().is_empty() {
        end += 1;
    }
    let mut kept: Vec<&str> = Vec::new();
    kept.extend_from_slice(&lines[..entry.line]);
    kept.extend_from_slice(&lines[end..]);
    let mut new_inbox = kept.join("\n");
    if !new_inbox.is_empty() {
        new_inbox.push('\n');
    }
    let mut new_target = target.to_string();
    if !new_target.is_empty() && !new_target.ends_with('\n') {
        new_target.push('\n');
    }
    if !new_target.is_empty() && !new_target.ends_with("\n\n") {
        new_target.push('\n');
    }
    new_target.push_str(entry.text.trim());
    new_target.push('\n');
    Some((new_inbox, new_target))
}

fn atomic_write(path: &Path, content: &str) -> io::Result<()> {
    let tmp = path.with_extension("md.mv-tmp");
    fs::write(&tmp, content)?;
    fs::rename(&tmp, path)
}

/// Append a capture to `<vault>/Inbox.md` (created if missing).
/// Returns the inbox path.
pub fn append_to_inbox(
    vault: &Path,
    timestamp: &str,
    source: &str,
    text: &str,
) -> io::Result<PathBuf> {
    if text.trim().is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "empty capture"));
    }
    let path = vault.join(INBOX_FILE);
    let content = match fs::read_to_string(&path) {
        Ok(content) => content,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error),
    };
    atomic_write(&path, &append_entry(&content, timestamp, source, text))?;
    Ok(path)
}

/// File version of [`triage_move`]: move entry `entry_index` from
/// the vault inbox into `target` (created with a title header if
/// missing). Returns the moved entry.
pub fn triage_move_files(vault: &Path, entry_index: usize, target: &Path) -> io::Result<Entry> {
    let inbox_path = vault.join(INBOX_FILE);
    let inbox = fs::read_to_string(&inbox_path)?;
    let entry = parse_untriaged(&inbox)
        .get(entry_index)
        .cloned()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such inbox entry"))?;
    let target_content = match fs::read_to_string(target) {
        Ok(content) => content,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let title = target
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Note".to_string());
            format!("# {title}\n")
        }
        Err(error) => return Err(error),
    };
    let (new_inbox, new_target) = triage_move(&inbox, entry_index, &target_content)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such inbox entry"))?;
    // Target first: if the inbox write then fails, the text exists
    // in both places (recoverable) rather than in neither.
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    atomic_write(target, &new_target)?;
    atomic_write(&inbox_path, &new_inbox)?;
    Ok(entry)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn temp_vault(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("feat-capture-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn append_creates_inbox_and_parses_back() {
        let vault = temp_vault("append");
        append_to_inbox(&vault, "2026-12-26T20:49:00+06:00", "cli", "buy milk").unwrap();
        append_to_inbox(
            &vault,
            "2026-12-26T21:00:00+06:00",
            "app",
            "idea\nsecond line",
        )
        .unwrap();
        let content = fs::read_to_string(vault.join(INBOX_FILE)).unwrap();
        assert!(content.starts_with("# Inbox\n"));
        let entries = parse_untriaged(&content);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].source, "cli");
        assert_eq!(entries[0].timestamp, "2026-12-26T20:49:00+06:00");
        assert_eq!(entries[1].text, "idea\nsecond line");
        // Checked / hand-written lines are not untriaged entries.
        let mixed = format!("{content}- [x] <!-- mv-capture ts=x source=cli --> done\n- plain\n");
        assert_eq!(parse_untriaged(&mixed).len(), 2);
        assert!(append_to_inbox(&vault, "t", "cli", "  ").is_err());
        let _ = fs::remove_dir_all(&vault);
    }

    #[test]
    fn triage_moves_entry_to_target_and_keeps_rest() {
        let inbox = append_entry("", "2026-12-26T20:49:00+06:00", "cli", "first");
        let inbox = append_entry(&inbox, "2026-12-26T21:00:00+06:00", "app", "keep\n  me");
        let (new_inbox, new_target) = triage_move(&inbox, 0, "# Daily\n").expect("entry exists");
        assert!(!new_inbox.contains("first"));
        assert_eq!(parse_untriaged(&new_inbox).len(), 1);
        assert!(new_target.ends_with("\nfirst\n"), "{new_target}");
        assert!(triage_move(&inbox, 9, "").is_none());

        let vault = temp_vault("triage");
        append_to_inbox(&vault, "2026-12-26T20:49:00+06:00", "cli", "move me").unwrap();
        let target = vault.join("Daily.md");
        let moved = triage_move_files(&vault, 0, &target).unwrap();
        assert_eq!(moved.text, "move me");
        assert!(fs::read_to_string(&target).unwrap().contains("move me"));
        let inbox = fs::read_to_string(vault.join(INBOX_FILE)).unwrap();
        assert!(parse_untriaged(&inbox).is_empty());
        let _ = fs::remove_dir_all(&vault);
    }
}
