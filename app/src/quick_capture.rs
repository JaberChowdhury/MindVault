//! Quick capture (QuickAdd-lite) and the unique-note creator.
//!
//! A capture is a named *choice*: where the text goes (today's daily
//! note, an inbox note, a chosen/existing note optionally under a
//! heading, or a brand-new note titled from its first line), whether it
//! is appended or prepended, and a format string the text is poured
//! into (`{{VALUE}}`, `{{date}}`, `{{time}}`, `{{date:YYYY-MM-DD}}`, …).
//! Choices and the unique-note settings are per-vault, persisted in
//! `<vault>/.mindvault/quick-capture.json` — its own file, so this
//! feature never has to touch the workspace state shape in
//! `vault_config`. The file is hand-editable; a corrupt one is renamed
//! aside (`.bak`) and defaults take over rather than being overwritten.
//!
//! Bezel-first: the dialog reuses the vendored `ui` crate's
//! primitives wherever they fit — the multi-line `input::TextField`
//! for the capture text (and every settings field), `combobox::Combobox`
//! for picking the target note, `popover::menu_row` (the palette /
//! search-list row) for the choice list, plus `scroll::pane`, `stack`,
//! Lucide `glyph`s and `theme.button`. The one primitive not used is
//! `palette::CommandPalette` itself: it is a fixed-width card owning a
//! single query whose Enter confirms a command, with no API to show a
//! preselected row, so it cannot host a multi-line capture form with a
//! visible, preselected choice list; its row primitive is reused
//! instead. What is built here is only the dialog frame (scrim + card,
//! as the settings/delete dialogs do) and the settings section layout.
//!
//! This module owns the pure parts (format expansion, heading-aware
//! insertion, name generation, config load/save) and the dialog /
//! settings rendering. The writes themselves live in `app.rs`, next to
//! the note buffers they have to respect: a dirty target is captured
//! into its buffer (the next save carries it), a clean or closed target
//! is written through atomically with the watcher told it was us.
//!
//! Unique notes are Obsidian's Zettelkasten-style creator: a timestamp
//! ID filename from a configurable format and folder, created with
//! `create_new` so a collision can never overwrite an existing note —
//! the next candidate (`-2`, `-3`, …) is tried instead.

use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

use chrono::NaiveDateTime;
use gpui::{AnyElement, Context, Entity, SharedString, prelude::*, px};
use theme::Theme;
use ui::combobox::Combobox;
use ui::icons::glyph;
use ui::input::{Shape, TextField};
use ui::scroll::{self, Axes};
use ui::stack;
use ui::widgets::{ButtonStyle, Buttons as _};

use crate::app::NotesApp;

/// Key context the capture text field claims, so Ctrl/Cmd+Enter can mean
/// "capture" only while the dialog's field holds the keyboard (plain
/// Enter stays a newline in the multi-line field).
pub(crate) const CAPTURE_CONTEXT: &str = "BezelNotesQuickCapture";

/// The config file inside `<vault>/.mindvault/`.
const CONFIG_FILE: &str = "quick-capture.json";

/// Where a capture choice sends its text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CaptureTarget {
    /// Today's daily note (the app's daily-note path rules).
    #[default]
    DailyNote,
    /// A fixed inbox note (`target_path`, default `Inbox.md`).
    InboxNote,
    /// An existing note: `target_path` when set, otherwise the note
    /// picked in the capture dialog.
    ExistingNote,
    /// A new note titled from the capture's first line; `target_path`
    /// is the folder it is created in (vault root when unset).
    NewNote,
}

impl CaptureTarget {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::DailyNote => "Daily note",
            Self::InboxNote => "Inbox note",
            Self::ExistingNote => "Existing note",
            Self::NewNote => "New note",
        }
    }
}

/// Whether a capture lands at the end or the start of its target (or of
/// the target heading's section).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CapturePosition {
    #[default]
    Append,
    Prepend,
}

impl CapturePosition {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Append => "Append",
            Self::Prepend => "Prepend",
        }
    }
}

fn default_format() -> String {
    "{{VALUE}}".to_string()
}

/// One named capture choice, as persisted.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct CaptureChoice {
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) target: CaptureTarget,
    /// Vault-relative target note (inbox/existing) or folder (new
    /// note). `None` means the target kind's default: `Inbox.md`, the
    /// dialog's note picker, or the vault root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) target_path: Option<String>,
    /// Heading the capture goes under, created at the end of the note
    /// when missing. Leading `#`s set the level when creating
    /// (`## Log`); matching an existing heading is by text, any level.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) heading: Option<String>,
    #[serde(default = "default_format")]
    pub(crate) format: String,
    #[serde(default)]
    pub(crate) position: CapturePosition,
}

impl CaptureChoice {
    fn new(
        name: &str,
        target: CaptureTarget,
        heading: Option<&str>,
        format: &str,
        position: CapturePosition,
    ) -> Self {
        Self {
            name: name.to_string(),
            target,
            target_path: None,
            heading: heading.map(str::to_string),
            format: format.to_string(),
            position,
        }
    }

    /// One-line destination summary for the dialog and settings list,
    /// e.g. `Existing note · under “Captures” · append`.
    pub(crate) fn describe(&self) -> String {
        let mut parts = vec![match self.target {
            CaptureTarget::DailyNote => "Today's daily note".to_string(),
            CaptureTarget::InboxNote => format!(
                "Inbox: {}",
                self.target_path.as_deref().unwrap_or("Inbox.md")
            ),
            CaptureTarget::ExistingNote => match self.target_path.as_deref() {
                Some(path) => format!("Note: {path}"),
                None => "Pick a note below".to_string(),
            },
            CaptureTarget::NewNote => match self.target_path.as_deref() {
                Some(folder) => format!("New note in {folder}/"),
                None => "New note from first line".to_string(),
            },
        }];
        // Heading/position only mean something when capturing into an
        // existing file; a new note is just created.
        if self.target != CaptureTarget::NewNote {
            if let Some(heading) = self.heading.as_deref().filter(|h| !h.trim().is_empty()) {
                parts.push(format!("under \u{201c}{}\u{201d}", heading_text(heading)));
            }
            parts.push(self.position.label().to_lowercase());
        }
        parts.join(" \u{b7} ")
    }
}

/// The choices a fresh vault starts with.
pub(crate) fn default_choices() -> Vec<CaptureChoice> {
    vec![
        CaptureChoice::new(
            "Daily note",
            CaptureTarget::DailyNote,
            None,
            "- {{time}} {{VALUE}}",
            CapturePosition::Append,
        ),
        CaptureChoice::new(
            "Daily note (prepend)",
            CaptureTarget::DailyNote,
            None,
            "- {{time}} {{VALUE}}",
            CapturePosition::Prepend,
        ),
        CaptureChoice::new(
            "Inbox",
            CaptureTarget::InboxNote,
            None,
            "- [ ] {{VALUE}}",
            CapturePosition::Append,
        ),
        CaptureChoice::new(
            "Existing note",
            CaptureTarget::ExistingNote,
            Some("Captures"),
            "{{VALUE}}",
            CapturePosition::Append,
        ),
        CaptureChoice::new(
            "New note",
            CaptureTarget::NewNote,
            None,
            "{{VALUE}}",
            CapturePosition::Append,
        ),
    ]
}

fn default_unique_format() -> String {
    "{{date:YYYYMMDDHHmmss}}".to_string()
}

/// Unique-note (Zettelkasten ID) settings.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct UniqueNoteConfig {
    /// Filename format; same placeholders as capture formats, minus
    /// `{{VALUE}}` (there is no capture text for a bare unique note).
    #[serde(default = "default_unique_format")]
    pub(crate) format: String,
    /// Vault-relative folder; empty means the vault root.
    #[serde(default)]
    pub(crate) folder: String,
}

impl Default for UniqueNoteConfig {
    fn default() -> Self {
        Self {
            format: default_unique_format(),
            folder: String::new(),
        }
    }
}

/// Everything quick capture persists per vault.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct QuickCaptureConfig {
    #[serde(default = "default_choices")]
    pub(crate) choices: Vec<CaptureChoice>,
    #[serde(default)]
    pub(crate) unique: UniqueNoteConfig,
}

impl Default for QuickCaptureConfig {
    fn default() -> Self {
        Self {
            choices: default_choices(),
            unique: UniqueNoteConfig::default(),
        }
    }
}

impl QuickCaptureConfig {
    /// Repair hand-edited config: no choices means the defaults (an
    /// empty dialog would be a dead end), blank names/formats get
    /// usable stand-ins.
    fn sanitized(mut self) -> Self {
        if self.choices.is_empty() {
            self.choices = default_choices();
        }
        for choice in &mut self.choices {
            if choice.name.trim().is_empty() {
                choice.name = choice.target.label().to_string();
            }
            if choice.format.trim().is_empty() {
                choice.format = default_format();
            }
            choice.target_path = choice
                .target_path
                .take()
                .filter(|path| !path.trim().is_empty());
            choice.heading = choice
                .heading
                .take()
                .filter(|heading| !heading.trim().is_empty());
        }
        if self.unique.format.trim().is_empty() {
            self.unique.format = default_unique_format();
        }
        self
    }
}

/// `<vault>/.mindvault/quick-capture.json`.
pub(crate) fn config_file(vault: &Path) -> PathBuf {
    crate::vault_config::vault_config_dir(vault).join(CONFIG_FILE)
}

/// Load a vault's capture config; defaults when missing. A corrupt file
/// is renamed aside first (never silently overwritten by the next
/// save), mirroring `vault_config`'s state-file handling.
pub(crate) fn load_config(vault: &Path) -> QuickCaptureConfig {
    let file = config_file(vault);
    let Ok(bytes) = std::fs::read(&file) else {
        return QuickCaptureConfig::default();
    };
    match serde_json::from_slice::<QuickCaptureConfig>(&bytes) {
        Ok(config) => config.sanitized(),
        Err(_) => {
            for n in 0..100 {
                let backup = if n == 0 {
                    file.with_extension("json.bak")
                } else {
                    file.with_extension(format!("json.bak.{n}"))
                };
                if !backup.exists() && std::fs::rename(&file, &backup).is_ok() {
                    break;
                }
            }
            QuickCaptureConfig::default()
        }
    }
}

/// Persist a vault's capture config atomically.
pub(crate) fn save_config(vault: &Path, config: &QuickCaptureConfig) -> io::Result<()> {
    let file = config_file(vault);
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_vec_pretty(config)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    crate::save::atomic_write_bytes(&file, &json)
}

// ---- format expansion -------------------------------------------------------

/// Expand a capture format: `{{VALUE}}` is the captured text,
/// `{{date}}`/`{{time}}`/`{{datetime}}` are today/now, and
/// `{{date:FORMAT}}` / `{{time:FORMAT}}` take a token format
/// (`YYYY YY MM M DD D HH H mm ss`). Placeholder names are
/// case-insensitive; unknown placeholders are left literal so a typo
/// is visible in the note instead of silently eating text. `\n` and
/// `\t` in the format become a newline/tab (the settings fields are
/// single-line, so that is how multi-line formats are written there);
/// escapes inside the captured value itself are never touched.
///
/// A format with no `{{VALUE}}` still gets the value appended — a
/// capture must never lose the text it was given.
pub(crate) fn expand_format(format: &str, value: &str, now: NaiveDateTime) -> String {
    let mut out = String::with_capacity(format.len() + value.len());
    let mut saw_value = false;
    let mut rest = format;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("{{")
            && let Some(end) = after.find("}}")
        {
            let inner = after[..end].trim();
            match expand_placeholder(inner, value, now) {
                Some(expanded) => {
                    if inner.eq_ignore_ascii_case("value") {
                        saw_value = true;
                    }
                    out.push_str(&expanded);
                }
                None => {
                    out.push_str("{{");
                    out.push_str(&after[..end]);
                    out.push_str("}}");
                }
            }
            rest = &after[end + 2..];
            continue;
        }
        // One char at a time so `\n`/`\t`/`\\` escapes in the format
        // (never in the value, which is inserted whole above) expand.
        let mut chars = rest.chars();
        let Some(first) = chars.next() else { break };
        if first == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
            rest = chars.as_str();
        } else {
            out.push(first);
            rest = &rest[first.len_utf8()..];
        }
    }
    if !saw_value && !value.is_empty() {
        if !out.is_empty() && !out.ends_with(char::is_whitespace) {
            out.push('\n');
        }
        out.push_str(value);
    }
    out
}

fn expand_placeholder(inner: &str, value: &str, now: NaiveDateTime) -> Option<String> {
    let (name, arg) = match inner.split_once(':') {
        Some((name, arg)) => (name.trim(), Some(arg.trim())),
        None => (inner, None),
    };
    if name.eq_ignore_ascii_case("value") && arg.is_none() {
        return Some(value.to_string());
    }
    if name.eq_ignore_ascii_case("date") {
        return Some(format_datetime(arg.unwrap_or("YYYY-MM-DD"), now));
    }
    if name.eq_ignore_ascii_case("time") {
        return Some(format_datetime(arg.unwrap_or("HH:mm"), now));
    }
    if name.eq_ignore_ascii_case("datetime") && arg.is_none() {
        return Some(format_datetime("YYYY-MM-DD HH:mm", now));
    }
    None
}

/// Token-format a datetime: `YYYY YY MM M DD D HH H mm ss`; every
/// other character passes through. Longest token wins, so `MM` is the
/// month and `mm` the minutes, as in Obsidian/QuickAdd formats.
fn format_datetime(format: &str, now: NaiveDateTime) -> String {
    use chrono::{Datelike, Timelike};
    let mut out = String::with_capacity(format.len());
    let mut rest = format;
    while !rest.is_empty() {
        // (token, rendered) pairs, longest first so MM (month) wins
        // over M and mm (minutes) is never read as two months.
        let tokens: [(&str, String); 10] = [
            ("YYYY", format!("{:04}", now.year())),
            ("YY", format!("{:02}", now.year().rem_euclid(100))),
            ("MM", format!("{:02}", now.month())),
            ("DD", format!("{:02}", now.day())),
            ("HH", format!("{:02}", now.hour())),
            ("mm", format!("{:02}", now.minute())),
            ("ss", format!("{:02}", now.second())),
            ("M", now.month().to_string()),
            ("D", now.day().to_string()),
            ("H", now.hour().to_string()),
        ];
        match tokens
            .iter()
            .find_map(|(token, text)| rest.strip_prefix(token).map(|after| (after, text)))
        {
            Some((after, text)) => {
                out.push_str(text);
                rest = after;
            }
            None => {
                let mut chars = rest.chars();
                match chars.next() {
                    Some(first) => {
                        out.push(first);
                        rest = chars.as_str();
                    }
                    None => break,
                }
            }
        }
    }
    out
}

// ---- insertion --------------------------------------------------------------

/// The heading text a config heading names: leading `#`s and spaces
/// stripped (`## Log` → `Log`).
pub(crate) fn heading_text(heading: &str) -> &str {
    heading.trim().trim_start_matches('#').trim()
}

/// The level a config heading asks for when it has to be created:
/// its leading `#` count, clamped to 1..=6, defaulting to 2.
fn heading_level(heading: &str) -> usize {
    let hashes = heading.trim().chars().take_while(|c| *c == '#').count();
    if hashes == 0 { 2 } else { hashes.clamp(1, 6) }
}

struct LineInfo {
    /// Byte offset of the line's first character.
    start: usize,
    /// Byte offset just past the line's text (before its terminator).
    text_end: usize,
    /// Byte offset just past the terminator (the next line's start).
    next: usize,
    /// ATX heading level and text, when this line is one (outside a
    /// fenced code block).
    heading: Option<(usize, String)>,
}

fn scan_lines(body: &str) -> Vec<LineInfo> {
    let mut lines = Vec::new();
    let mut offset = 0;
    let mut fence: Option<char> = None;
    while offset < body.len() {
        let rest = &body[offset..];
        let (text, next) = match rest.find('\n') {
            Some(index) => {
                let text = rest[..index].strip_suffix('\r').unwrap_or(&rest[..index]);
                (text, offset + index + 1)
            }
            None => (rest.strip_suffix('\r').unwrap_or(rest), body.len()),
        };
        let trimmed = text.trim_start();
        let heading = if fence.is_some() {
            None
        } else {
            parse_atx_heading(text)
        };
        // Fence state flips on ``` / ~~~ lines (three or more of the
        // same marker, indented at most three spaces like headings).
        let indent = text.len() - trimmed.len();
        if indent <= 3 {
            for marker in ['`', '~'] {
                if trimmed.starts_with(&marker.to_string().repeat(3)) {
                    fence = match fence {
                        Some(open) if open == marker => None,
                        Some(open) => Some(open),
                        None => Some(marker),
                    };
                    break;
                }
            }
        }
        lines.push(LineInfo {
            start: offset,
            text_end: offset + text.len(),
            next,
            heading,
        });
        offset = next;
    }
    lines
}

/// Parse an ATX heading line (`## Text ##` → level 2, `Text`). Up to
/// three leading spaces; the `#` run must be followed by a space or
/// end-of-line, so `#tag` is not a heading.
fn parse_atx_heading(line: &str) -> Option<(usize, String)> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    let level = rest.chars().take_while(|c| *c == '#').count();
    if level == 0 || level > 6 {
        return None;
    }
    let after = &rest[level..];
    if !after.is_empty() && !after.starts_with([' ', '\t']) {
        return None;
    }
    let text = after.trim().trim_end_matches('#').trim();
    Some((level, text.to_string()))
}

/// Insert `entry` into a note body (frontmatter already split off by
/// the caller), honouring the choice's heading and position. Existing
/// bytes are preserved; only the separators around the entry are
/// added, using the body's own line ending. The result always ends
/// with exactly one newline.
///
/// With a heading: append goes at the end of that heading's section
/// (before the next heading of the same or higher level), prepend
/// goes directly under the heading line. A missing heading is created
/// at the end of the note with the entry under it, whichever position
/// was asked for — that is where a reader looks for a new section.
pub(crate) fn insert_capture(
    body: &str,
    entry: &str,
    heading: Option<&str>,
    position: CapturePosition,
) -> String {
    let nl = if body.contains("\r\n") { "\r\n" } else { "\n" };
    let entry = entry.trim_end().replace('\n', nl);
    let heading = heading.filter(|h| !heading_text(h).is_empty());

    let Some(heading) = heading else {
        return match position {
            CapturePosition::Append => {
                let core = body.trim_end();
                if core.is_empty() {
                    format!("{entry}{nl}")
                } else {
                    format!("{core}{nl}{nl}{entry}{nl}")
                }
            }
            CapturePosition::Prepend => {
                let rest = body.trim_start_matches(['\n', '\r']);
                if rest.is_empty() {
                    format!("{entry}{nl}")
                } else {
                    format!("{entry}{nl}{nl}{}", ensure_trailing_newline(rest, nl))
                }
            }
        };
    };

    let wanted = heading_text(heading).to_lowercase();
    let lines = scan_lines(body);
    let found = lines.iter().position(|line| {
        line.heading
            .as_ref()
            .is_some_and(|(_, text)| text.to_lowercase() == wanted)
    });

    let Some(index) = found else {
        // Create the heading at the end of the note.
        let hashes = "#".repeat(heading_level(heading));
        let core = body.trim_end();
        if core.is_empty() {
            return format!("{hashes} {}{nl}{nl}{entry}{nl}", heading_text(heading));
        }
        return format!(
            "{core}{nl}{nl}{hashes} {}{nl}{nl}{entry}{nl}",
            heading_text(heading)
        );
    };

    let line = &lines[index];
    let level = line.heading.as_ref().map_or(2, |(level, _)| *level);
    match position {
        CapturePosition::Prepend => {
            let rest = body[line.next..].trim_start_matches(['\n', '\r']);
            let mut out = format!("{}{nl}{nl}{entry}{nl}", &body[..line.text_end]);
            if !rest.is_empty() {
                out.push_str(nl);
                out.push_str(&ensure_trailing_newline(rest, nl));
            }
            out
        }
        CapturePosition::Append => {
            // The section runs until the next heading of the same or
            // higher level (or EOF).
            let section_end = lines[index + 1..]
                .iter()
                .find(|later| {
                    later
                        .heading
                        .as_ref()
                        .is_some_and(|(later_level, _)| *later_level <= level)
                })
                .map_or(body.len(), |later| later.start);
            let segment = &body[line.next..section_end];
            let core_end = if segment.trim().is_empty() {
                line.text_end
            } else {
                line.next + segment.trim_end().len()
            };
            let mut out = format!("{}{nl}{nl}{entry}{nl}", &body[..core_end]);
            let suffix = &body[section_end..];
            if !suffix.is_empty() {
                out.push_str(nl);
                out.push_str(&ensure_trailing_newline(suffix, nl));
            }
            out
        }
    }
}

fn ensure_trailing_newline(text: &str, nl: &str) -> String {
    if text.ends_with('\n') {
        text.to_string()
    } else {
        format!("{text}{nl}")
    }
}

// ---- naming -----------------------------------------------------------------

/// Make arbitrary text safe as a filename stem: path separators and
/// other hostiles become `-`, whitespace collapses, leading/trailing
/// dots and dashes go, and the result is capped at `max_chars`.
pub(crate) fn sanitize_stem(text: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_was_space = false;
    for ch in text.chars() {
        let ch = if matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
            || ch.is_control()
        {
            '-'
        } else {
            ch
        };
        if ch.is_whitespace() {
            if !last_was_space && !out.is_empty() {
                out.push(' ');
            }
            last_was_space = true;
        } else {
            out.push(ch);
            last_was_space = false;
        }
    }
    let trimmed = out.trim().trim_matches(['.', '-']).trim();
    trimmed
        .chars()
        .take(max_chars)
        .collect::<String>()
        .trim_end()
        .to_string()
}

/// The base stem for a unique note: the configured format expanded
/// (no capture value) and sanitized. An empty result falls back to a
/// plain timestamp ID so creation can always proceed.
pub(crate) fn unique_stem(format: &str, now: NaiveDateTime) -> String {
    let stem = sanitize_stem(&expand_format(format, "", now), 100);
    if stem.is_empty() {
        format_datetime("YYYYMMDDHHmmss", now)
    } else {
        stem
    }
}

/// Collision candidates for a unique note: `base`, `base-2`, `base-3`, …
pub(crate) fn unique_candidate(base: &str, attempt: usize) -> String {
    if attempt == 0 {
        base.to_string()
    } else {
        format!("{base}-{}", attempt + 1)
    }
}

/// The title (and filename stem) for a new note from capture text: its
/// first non-empty line, with heading/list markers stripped. `None`
/// when the text has no usable line.
pub(crate) fn title_from_capture(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    let line = line.trim_start_matches('#').trim();
    let line = line
        .strip_prefix("- [ ] ")
        .or_else(|| line.strip_prefix("- [x] "))
        .or_else(|| line.strip_prefix("- "))
        .or_else(|| line.strip_prefix("* "))
        .unwrap_or(line);
    let stem = sanitize_stem(line, 80);
    (!stem.is_empty()).then_some(stem)
}

/// Collision candidates for a titled note: `Title`, `Title 2`, …
pub(crate) fn title_candidate(base: &str, attempt: usize) -> String {
    if attempt == 0 {
        base.to_string()
    } else {
        format!("{base} {}", attempt + 1)
    }
}

// ---- paths ------------------------------------------------------------------

/// Resolve a vault-relative path from config, refusing anything that
/// would leave the vault (absolute paths, `..`). An empty path is the
/// vault root itself.
pub(crate) fn resolve_in_vault(vault: &Path, relative: &str) -> Option<PathBuf> {
    let relative = relative.trim();
    if relative.is_empty() {
        return Some(vault.to_path_buf());
    }
    let mut out = vault.to_path_buf();
    for component in Path::new(relative).components() {
        match component {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(out)
}

/// Resolve a configured target *note* path: vault-relative, `.md`
/// appended when no extension is given, other extensions refused so a
/// capture never lands in a file the vault does not treat as a note.
pub(crate) fn resolve_note_path(vault: &Path, relative: &str) -> Option<PathBuf> {
    let path = resolve_in_vault(vault, relative)?;
    match path.extension().and_then(|ext| ext.to_str()) {
        None => Some(path.with_extension("md")),
        Some(ext) if ext.eq_ignore_ascii_case("md") => Some(path),
        Some(_) => None,
    }
}

/// Create a brand-new file, refusing to overwrite: `AlreadyExists` is
/// the collision signal the unique/new-note creators retry on, so two
/// captures in the same second can never clobber each other. (Unlike
/// `save::atomic_write` this writes in place — there is no previous
/// version to protect, and `create_new` is the atomicity that matters
/// here.)
pub(crate) fn create_new_file(path: &Path, contents: &str) -> io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(contents.as_bytes())?;
    file.sync_all()
}

// ---- dialog / settings state ------------------------------------------------

/// Everything quick capture keeps in the app: the loaded per-vault
/// config, the dialog's fields and selection, and the settings
/// section's add-choice form.
pub(crate) struct CaptureState {
    pub(crate) config: QuickCaptureConfig,
    pub(crate) open: bool,
    /// Index into `config.choices` of the dialog's selected choice.
    pub(crate) selected: usize,
    pub(crate) text: Entity<TextField>,
    /// Bezel combobox for picking the target note, shown when the
    /// selected choice needs one picked in the dialog. Rebuilt on
    /// every dialog open (its items are fixed at construction), with
    /// `picker_paths` parallel to its item list.
    pub(crate) note_picker: Entity<Combobox>,
    pub(crate) picker_paths: Vec<PathBuf>,
    /// The note picked in the dialog, by path (indexes shift as notes
    /// come and go; paths do not).
    pub(crate) picked_note: Option<PathBuf>,
    /// Why the last capture attempt failed, shown in the dialog; the
    /// dialog stays open with its text intact.
    pub(crate) error: Option<String>,
    pub(crate) focus_next: bool,
    // Settings: add-choice form.
    pub(crate) add_name: Entity<TextField>,
    pub(crate) add_target: Entity<TextField>,
    pub(crate) add_heading: Entity<TextField>,
    pub(crate) add_format: Entity<TextField>,
    pub(crate) add_kind: CaptureTarget,
    pub(crate) add_position: CapturePosition,
    /// Settings: the add-choice form's Advanced disclosure (target
    /// path, heading, entry format) is expanded. Session only.
    pub(crate) settings_advanced_open: bool,
    // Settings: unique-note form.
    pub(crate) unique_format: Entity<TextField>,
    pub(crate) unique_folder: Entity<TextField>,
    /// Outcome of the last settings action, shown in the section
    /// (the status bar is behind the settings modal).
    pub(crate) settings_message: Option<String>,
    /// True while `sync_unique_fields` is writing the fields from the
    /// config, so the write-through subscription does not read the
    /// half-synced pair back into the config.
    pub(crate) syncing_unique: bool,
}

impl CaptureState {
    pub(crate) fn new(cx: &mut Context<NotesApp>) -> Self {
        let config = QuickCaptureConfig::default();
        let text = cx.new(|cx| {
            TextField::new(cx)
                .with_placeholder("Capture a thought\u{2026}")
                .with_shape(Shape::Grow { min: 3, max: 8 })
                .with_key_context(CAPTURE_CONTEXT)
        });
        let note_picker = cx.new(|cx| Combobox::new(Vec::new(), "Pick a note\u{2026}", cx));
        let add_name = cx.new(|cx| TextField::new(cx).with_placeholder("e.g. Meeting note"));
        let add_target = cx.new(|cx| TextField::new(cx).with_placeholder("e.g. Notes/Inbox.md"));
        let add_heading = cx.new(|cx| TextField::new(cx).with_placeholder("e.g. Log"));
        let add_format = cx.new(|cx| TextField::new(cx).with_placeholder("- [ ] {{VALUE}}"));
        let unique_format = cx.new(|cx| {
            let mut field = TextField::new(cx).with_placeholder("{{date:YYYYMMDDHHmmss}}");
            field.set_content(config.unique.format.clone(), cx);
            field
        });
        let unique_folder = cx.new(|cx| TextField::new(cx).with_placeholder("Vault root"));
        Self {
            config,
            open: false,
            selected: 0,
            text,
            note_picker,
            picker_paths: Vec::new(),
            picked_note: None,
            error: None,
            focus_next: false,
            add_name,
            add_target,
            add_heading,
            add_format,
            add_kind: CaptureTarget::ExistingNote,
            add_position: CapturePosition::Append,
            settings_advanced_open: false,
            unique_format,
            unique_folder,
            settings_message: None,
            syncing_unique: false,
        }
    }

    /// Point the settings fields at the loaded config (vault switch).
    pub(crate) fn sync_unique_fields(&mut self, cx: &mut Context<NotesApp>) {
        let format = self.config.unique.format.clone();
        let folder = self.config.unique.folder.clone();
        self.syncing_unique = true;
        self.unique_format
            .update(cx, |field, cx| field.set_content(format, cx));
        self.unique_folder
            .update(cx, |field, cx| field.set_content(folder, cx));
        self.syncing_unique = false;
    }

    /// The dialog's selected choice, clamped to the list.
    pub(crate) fn selected_choice(&self) -> Option<&CaptureChoice> {
        self.config
            .choices
            .get(self.selected)
            .or_else(|| self.config.choices.first())
    }
}

// ---- rendering --------------------------------------------------------------

/// A Bezel button (`theme.button`): Prominent for the primary action,
/// Secondary otherwise — the same pair the conflict banner uses.
fn button(
    theme: &Theme,
    id: String,
    label: String,
    primary: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let style = if primary {
        ButtonStyle::Prominent
    } else {
        ButtonStyle::Secondary
    };
    theme
        .button(label, style, None)
        .id(SharedString::from(id))
        .on_click(on_click)
        .into_any_element()
}

fn field_label(theme: &Theme, label: &str) -> AnyElement {
    gpui::div()
        .text_size(crate::ui_tokens::TEXT_SMALL)
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.text)
        .child(label.to_string())
        .into_any_element()
}

/// One form row inside a group card: plain-language label and a
/// short helper line on the left, the field (or control) on the
/// right at a fixed readable width — never a full-width text box
/// with only a placeholder to explain it.
fn form_row(theme: &Theme, label: &str, helper: &str, control: AnyElement) -> AnyElement {
    stack::row()
        .w_full()
        .min_h(px(theme::layout::HEIGHT_52))
        .items_center()
        .flex_wrap()
        .gap(px(theme::layout::space_24()))
        .px(px(theme::layout::space_16()))
        .py(px(theme::layout::space_12()))
        .child(
            stack::column()
                .flex_1()
                .min_w(px(theme::layout::WIDTH_200))
                .gap(px(theme::layout::space_2()))
                .child(field_label(theme, label))
                .when(!helper.is_empty(), |col| {
                    col.child(
                        gpui::div()
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .text_color(theme.text_muted)
                            .child(helper.to_string()),
                    )
                }),
        )
        .child(
            gpui::div()
                .w(px(theme::layout::WIDTH_300))
                .max_w_full()
                .child(control),
        )
        .into_any_element()
}

/// A form row whose control needs the full card width (the
/// destination segmented control): label above, control below.
fn form_row_stacked(theme: &Theme, label: &str, helper: &str, control: AnyElement) -> AnyElement {
    stack::column()
        .w_full()
        .gap(px(theme::layout::space_8()))
        .px(px(theme::layout::space_16()))
        .py(px(theme::layout::space_12()))
        .child(field_label(theme, label))
        .when(!helper.is_empty(), |col| {
            col.child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(theme.text_muted)
                    .child(helper.to_string()),
            )
        })
        .child(control)
        .into_any_element()
}

/// The capture dialog: text field, choice list, note picker when the
/// selected choice needs one, and Capture / Unique note / Cancel.
pub(crate) fn render(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let state = app.capture_state();
    let hover = theme.element_hover;
    let modifier = if cfg!(target_os = "macos") {
        "Cmd"
    } else {
        "Ctrl"
    };

    let mut choices = stack::column().gap(px(theme::layout::space_4()));
    for (index, choice) in state.config.choices.iter().enumerate() {
        let active = index == state.selected;
        choices = choices.child(
            // The palette/search-list row primitive, with the check
            // marking the selected choice.
            ui::popover::menu_row(theme, active, None)
                .id(SharedString::from(format!("capture-choice-{index}")))
                .w_full()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select_capture_choice(index, cx);
                }))
                .child(
                    ui::icons::icon(if active { glyph::Check } else { glyph::Circle })
                        .size(crate::ui_tokens::icon_14())
                        .text_color(if active {
                            theme.accent
                        } else {
                            theme.text_faint
                        }),
                )
                .child(
                    stack::column()
                        .flex_1()
                        .min_w_0()
                        .gap(px(theme::layout::space_1()))
                        .child(
                            gpui::div()
                                .text_size(crate::ui_tokens::TEXT_BODY)
                                .text_color(theme.text)
                                .child(choice.name.clone()),
                        )
                        .child(
                            gpui::div()
                                .text_size(crate::ui_tokens::TEXT_LABEL)
                                .text_color(theme.text_muted)
                                .child(choice.describe()),
                        ),
                ),
        );
    }
    let choices_height = (state.config.choices.len() as f32 * 52.0).clamp(52.0, 208.0);

    let mut card = gpui::div()
        .id("quick-capture-card")
        .w(px(theme::layout::WIDTH_560))
        // Compact windows: never wider/taller than the window.
        .max_w_full()
        .max_h_full()
        .rounded(px(theme::corner::radius(12.0)))
        .border_1()
        .border_color(theme.border)
        .bg(theme.modal_bg())
        .shadow(theme::hig::Elevation::Dialog.shadows())
        .p(px(theme::layout::space_20()))
        .flex()
        .flex_col()
        .gap(px(theme::layout::space_12()))
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
        .child(
            stack::row()
                .items_center()
                .gap(px(theme::layout::space_8()))
                .child(
                    ui::icons::icon(glyph::Zap)
                        .size(crate::ui_tokens::icon_16())
                        .text_color(theme.accent),
                )
                .child(
                    gpui::div()
                        .flex_1()
                        .text_size(crate::ui_tokens::TEXT_HEADLINE)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child("Quick capture"),
                )
                .child(
                    gpui::div()
                        .id("quick-capture-close")
                        .px(px(theme::layout::space_6()))
                        .py(px(theme::layout::space_4()))
                        .rounded(px(theme::corner::radius(6.0)))
                        .cursor_pointer()
                        .hover(move |style| style.bg(hover))
                        .tooltip(|window, cx| {
                            ui::tooltip::Tooltip::text("Close quick capture", window, cx)
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.close_quick_capture(cx)))
                        .child(
                            ui::icons::icon(glyph::X)
                                .size(crate::ui_tokens::icon_14())
                                .text_color(theme.text_muted),
                        ),
                ),
        )
        .child(state.text.clone())
        .child(
            scroll::pane("quick-capture-choices", Axes::Vertical)
                .h(px(choices_height))
                .child(choices),
        );

    // Note picker (Bezel combobox), only when the selected choice
    // targets a note the config does not name.
    let needs_pick = state.selected_choice().is_some_and(|choice| {
        choice.target == CaptureTarget::ExistingNote && choice.target_path.is_none()
    });
    if needs_pick {
        card = card.child(
            stack::column()
                .gap(px(theme::layout::space_4()))
                .child(field_label(theme, "Target note"))
                .child(state.note_picker.clone()),
        );
    }

    if let Some(error) = &state.error {
        card = card.child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.danger)
                .child(error.clone()),
        );
    }

    card = card
        .child(
            stack::row()
                .items_center()
                .gap(px(theme::layout::space_8()))
                .child(button(
                    theme,
                    "quick-capture-unique".to_string(),
                    "Unique note".to_string(),
                    false,
                    cx.listener(|this, _, _, cx| this.capture_unique_note(cx)),
                ))
                .child(gpui::div().flex_1())
                .child(button(
                    theme,
                    "quick-capture-cancel".to_string(),
                    "Cancel".to_string(),
                    false,
                    cx.listener(|this, _, _, cx| this.close_quick_capture(cx)),
                ))
                .child(button(
                    theme,
                    "quick-capture-submit".to_string(),
                    "Capture".to_string(),
                    true,
                    cx.listener(|this, _, _, cx| this.submit_quick_capture(cx)),
                )),
        )
        .child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_faint)
                .child(format!(
                    "{modifier}+Enter to capture \u{b7} Enter for a new line \u{b7} Esc to close. \
                     Unique note creates a timestamp-ID note (with this text, if any) and opens it."
                )),
        );

    gpui::div()
        .id("quick-capture-overlay")
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .bg(theme.scrim())
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|this, _, _, cx| this.close_quick_capture(cx)),
        )
        .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
        .child(card)
        .into_any_element()
}

/// The Settings → Editor quick-capture section: the choice list with
/// delete, an add-choice form, and the unique-note settings. Choices
/// persist per vault in `.mindvault/quick-capture.json`, which can
/// also be edited by hand.
///
/// Layout (HIG pass): grouped cards like the rest of Settings — the
/// choices as one list card, the add form as a card whose advanced
/// fields (target path, heading, entry format) hide behind an
/// Advanced disclosure, and unique-note settings as their own card
/// with a live filename example.
pub(crate) fn settings_section(
    app: &NotesApp,
    theme: &Theme,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    use crate::settings::{Scope, group_card, group_footnote, group_header, segment, segmented};

    let state = app.capture_state();
    let hover = theme.element_hover;
    let mut col = stack::column().gap(px(theme::layout::space_0()));

    // ---- choices ----------------------------------------------------
    col = col.child(group_header(
        theme,
        "Quick capture",
        Some(Scope::Vault),
        Some("Choices shown in the quick-capture dialog. Each one sends your text to a note in this vault."),
    ));

    let mut choice_rows: Vec<AnyElement> = Vec::new();
    if app.vault_path().is_none() {
        choice_rows.push(
            gpui::div()
                .px(px(theme::layout::space_16()))
                .py(px(theme::layout::space_14()))
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child("Open a vault to configure its capture choices.")
                .into_any_element(),
        );
    }
    for (index, choice) in state.config.choices.iter().enumerate() {
        choice_rows.push(
            stack::row()
                .w_full()
                .min_h(px(theme::layout::HEIGHT_52))
                .items_center()
                .gap(px(theme::layout::space_12()))
                .py(px(theme::layout::space_10()))
                .px(px(theme::layout::space_16()))
                .child(
                    stack::column()
                        .flex_1()
                        .min_w_0()
                        .gap(px(theme::layout::space_2()))
                        .child(
                            gpui::div()
                                .text_size(crate::ui_tokens::TEXT_SUBHEAD)
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(theme.text)
                                .child(choice.name.clone()),
                        )
                        .child(
                            gpui::div()
                                .text_size(crate::ui_tokens::TEXT_SMALL)
                                .text_color(theme.text_muted)
                                .child(format!("{} \u{b7} {}", choice.describe(), choice.format)),
                        ),
                )
                .child(
                    gpui::div()
                        .id(SharedString::from(format!("capture-choice-delete-{index}")))
                        .px(px(theme::layout::space_6()))
                        .py(px(theme::layout::space_5()))
                        .rounded(px(theme::corner::radius(8.0)))
                        .cursor_pointer()
                        .hover(move |style| style.bg(hover))
                        .tooltip(|window, cx| {
                            ui::tooltip::Tooltip::text("Delete this choice", window, cx)
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.delete_capture_choice(index, cx);
                        }))
                        .child(
                            ui::icons::icon(glyph::Trash)
                                .size(crate::ui_tokens::icon_14())
                                .text_color(theme.text_muted),
                        ),
                )
                .into_any_element(),
        );
    }
    col = col
        .child(group_card(theme, choice_rows))
        .child(group_footnote(
            theme,
            "Stored per vault in .mindvault/quick-capture.json, which you can also edit by hand.",
        ));

    // ---- add a choice -----------------------------------------------
    let destinations = segmented(
        theme,
        [
            CaptureTarget::DailyNote,
            CaptureTarget::InboxNote,
            CaptureTarget::ExistingNote,
            CaptureTarget::NewNote,
        ]
        .into_iter()
        .map(|kind| {
            segment(
                theme,
                SharedString::from(format!("capture-add-kind-{}", kind.label())),
                kind.label(),
                state.add_kind == kind,
                cx.listener(move |this, _, _, cx| this.set_capture_add_kind(kind, cx)),
            )
        })
        .collect(),
    );
    let positions = segmented(
        theme,
        [CapturePosition::Append, CapturePosition::Prepend]
            .into_iter()
            .map(|position| {
                segment(
                    theme,
                    SharedString::from(format!("capture-add-position-{}", position.label())),
                    position.label(),
                    state.add_position == position,
                    cx.listener(move |this, _, _, cx| this.set_capture_add_position(position, cx)),
                )
            })
            .collect(),
    );

    let advanced_open = state.settings_advanced_open;
    let mut form_rows: Vec<AnyElement> = vec![
        form_row(
            theme,
            "Name",
            "Shown in the quick-capture dialog.",
            state.add_name.clone().into_any_element(),
        ),
        form_row_stacked(
            theme,
            "Destination",
            "Where the captured text goes.",
            destinations,
        ),
        form_row(
            theme,
            "Position",
            "Add to the end of the note, or the start.",
            positions,
        ),
        // Advanced disclosure: target path, heading and entry format
        // are power-user fields; the common case never sees them.
        stack::row()
            .id("capture-advanced-toggle")
            .w_full()
            .min_h(px(theme::layout::HEIGHT_52))
            .items_center()
            .gap(px(theme::layout::space_12()))
            .px(px(theme::layout::space_16()))
            .py(px(theme::layout::space_12()))
            .hover(move |style| style.bg(hover))
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| this.toggle_capture_advanced(cx)))
            .child(
                stack::column()
                    .flex_1()
                    .min_w_0()
                    .gap(px(theme::layout::space_2()))
                    .child(field_label(theme, "Advanced"))
                    .child(
                        gpui::div()
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .text_color(theme.text_muted)
                            .child("Target path, heading and entry format."),
                    ),
            )
            .child(
                ui::icons::icon(if advanced_open {
                    glyph::ChevronDown
                } else {
                    glyph::ChevronRight
                })
                .size(crate::ui_tokens::icon_14())
                .text_color(theme.text_faint),
            )
            .into_any_element(),
    ];
    if advanced_open {
        form_rows.push(form_row(
            theme,
            "Target path",
            "The note for inbox/existing (blank = Inbox.md, or pick in the dialog), the folder for a new note. Ignored for daily notes.",
            state.add_target.clone().into_any_element(),
        ));
        form_rows.push(form_row(
            theme,
            "Heading",
            "Put the entry under this heading, creating it if needed. Leave blank for none.",
            state.add_heading.clone().into_any_element(),
        ));
        form_rows.push(form_row(
            theme,
            "Entry format",
            "How the text is written. {{VALUE}} is your text; {{date}} and {{time}} also work, and \\n is a new line.",
            state.add_format.clone().into_any_element(),
        ));
    }
    form_rows.push(
        stack::row()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(theme::layout::space_12()))
            .px(px(theme::layout::space_16()))
            .py(px(theme::layout::space_12()))
            .child(button(
                theme,
                "capture-reset-choices".to_string(),
                "Reset to defaults".to_string(),
                false,
                cx.listener(|this, _, _, cx| this.reset_capture_choices(cx)),
            ))
            .child(button(
                theme,
                "capture-add-choice".to_string(),
                "Add choice".to_string(),
                true,
                cx.listener(|this, _, _, cx| this.add_capture_choice(cx)),
            ))
            .into_any_element(),
    );
    col = col
        .child(group_header(theme, "Add a choice", None, None))
        .child(group_card(theme, form_rows));

    // ---- unique note --------------------------------------------------
    let unique_format = state.unique_format.read(cx).content().to_string();
    let unique_folder = state.unique_folder.read(cx).content().to_string();
    let example_name = format!(
        "{}.md",
        unique_stem(&unique_format, chrono::Local::now().naive_local())
    );
    let example = if unique_folder.trim().is_empty() {
        example_name
    } else {
        format!(
            "{}/{example_name}",
            unique_folder.trim().trim_end_matches('/')
        )
    };
    col = col
        .child(group_header(
            theme,
            "Unique note",
            Some(Scope::Vault),
            Some("Create a note named from the current time — handy for Zettelkasten-style IDs. A name that is taken gets -2, -3, … and never overwrites."),
        ))
        .child(group_card(
            theme,
            [
                form_row(
                    theme,
                    "Filename format",
                    &format!("Example: {example}"),
                    state.unique_format.clone().into_any_element(),
                ),
                form_row(
                    theme,
                    "Folder",
                    "Where unique notes are created. Leave blank for the vault root.",
                    state.unique_folder.clone().into_any_element(),
                ),
                stack::row()
                    .w_full()
                    .items_center()
                    .justify_end()
                    .px(px(theme::layout::space_16()))
                    .py(px(theme::layout::space_12()))
                    .child(button(
                        theme,
                        "capture-save-unique".to_string(),
                        "Save".to_string(),
                        true,
                        cx.listener(|this, _, _, cx| this.save_unique_settings(cx)),
                    ))
                    .into_any_element(),
            ],
        ))
        .child(group_footnote(
            theme,
            "Formats use the same tokens as captures: {{date:YYYYMMDDHHmmss}}, {{date}}, {{time}}. Changes save as you type; Save checks the folder is inside the vault.",
        ));

    if let Some(message) = &state.settings_message {
        col = col.child(group_footnote(theme, message));
    }

    col.into_any_element()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn now() -> NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 12, 21)
            .unwrap()
            .and_hms_opt(15, 44, 5)
            .unwrap()
    }

    #[test]
    fn format_expands_value_date_and_time() {
        assert_eq!(
            expand_format("- [ ] {{VALUE}}", "buy milk", now()),
            "- [ ] buy milk"
        );
        assert_eq!(
            expand_format("{{date}} {{time}} {{VALUE}}", "x", now()),
            "2026-12-21 15:44 x"
        );
        assert_eq!(expand_format("{{datetime}}", "", now()), "2026-12-21 15:44");
        // Case-insensitive names, spaces inside the braces.
        assert_eq!(expand_format("{{ value }}", "x", now()), "x");
        assert_eq!(expand_format("{{DATE}}", "", now()), "2026-12-21");
    }

    #[test]
    fn format_expands_token_dates() {
        assert_eq!(
            expand_format("{{date:YYYYMMDDHHmmss}}", "", now()),
            "20261221154405"
        );
        assert_eq!(
            expand_format("{{date:D/M/YY}} {{time:H:mm}}", "", now()),
            "21/12/26 15:44"
        );
        // Literal text around tokens passes through.
        assert_eq!(
            expand_format("{{date:YYYY-[log]}}", "", now()),
            "2026-[log]"
        );
    }

    #[test]
    fn format_escapes_and_unknown_placeholders() {
        assert_eq!(
            expand_format("## {{date}}\\n- {{VALUE}}", "x", now()),
            "## 2026-12-21\n- x"
        );
        // Escapes in the value are the user's text, left alone.
        assert_eq!(expand_format("{{VALUE}}", "a\\nb", now()), "a\\nb");
        // Unknown placeholders stay literal so typos are visible.
        assert_eq!(
            expand_format("{{bogus}} {{VALUE}}", "x", now()),
            "{{bogus}} x"
        );
        assert_eq!(expand_format("{{VALUE", "x", now()), "{{VALUE\nx");
    }

    #[test]
    fn format_without_value_still_keeps_the_text() {
        assert_eq!(expand_format("- [ ]", "task", now()), "- [ ]\ntask");
        assert_eq!(expand_format("- [ ] ", "task", now()), "- [ ] task");
        assert_eq!(expand_format("", "task", now()), "task");
        // Repeated VALUE replaces every time.
        assert_eq!(expand_format("{{VALUE}} / {{VALUE}}", "x", now()), "x / x");
    }

    #[test]
    fn append_and_prepend_without_heading() {
        assert_eq!(
            insert_capture("# Day\n", "- a", None, CapturePosition::Append),
            "# Day\n\n- a\n"
        );
        assert_eq!(
            insert_capture("# Day\n\ntext\n\n\n", "- a", None, CapturePosition::Append),
            "# Day\n\ntext\n\n- a\n"
        );
        assert_eq!(
            insert_capture("", "- a", None, CapturePosition::Append),
            "- a\n"
        );
        assert_eq!(
            insert_capture("# Day\n\ntext\n", "- a", None, CapturePosition::Prepend),
            "- a\n\n# Day\n\ntext\n"
        );
        assert_eq!(
            insert_capture("", "- a", None, CapturePosition::Prepend),
            "- a\n"
        );
    }

    #[test]
    fn append_under_existing_heading_stays_in_section() {
        let body = "# Day\n\n## Log\n\n- one\n\n## Notes\n\nkeep\n";
        assert_eq!(
            insert_capture(body, "- two", Some("Log"), CapturePosition::Append),
            "# Day\n\n## Log\n\n- one\n\n- two\n\n## Notes\n\nkeep\n"
        );
        // Case-insensitive, and config `#`s are not part of the text.
        assert_eq!(
            insert_capture(body, "- two", Some("## log"), CapturePosition::Append),
            "# Day\n\n## Log\n\n- one\n\n- two\n\n## Notes\n\nkeep\n"
        );
        // A deeper subheading does not end the section.
        let nested = "## Log\n\n### Morning\n\n- one\n\n## Notes\n";
        assert_eq!(
            insert_capture(nested, "- two", Some("Log"), CapturePosition::Append),
            "## Log\n\n### Morning\n\n- one\n\n- two\n\n## Notes\n"
        );
    }

    #[test]
    fn append_under_heading_at_eof_and_empty_section() {
        assert_eq!(
            insert_capture(
                "# Day\n\n## Log\n\n- one\n",
                "- two",
                Some("Log"),
                CapturePosition::Append
            ),
            "# Day\n\n## Log\n\n- one\n\n- two\n"
        );
        // Empty section: entry goes directly under the heading.
        assert_eq!(
            insert_capture(
                "## Log\n\n## Notes\n\nkeep\n",
                "- one",
                Some("Log"),
                CapturePosition::Append
            ),
            "## Log\n\n- one\n\n## Notes\n\nkeep\n"
        );
        assert_eq!(
            insert_capture("## Log\n", "- one", Some("Log"), CapturePosition::Append),
            "## Log\n\n- one\n"
        );
    }

    #[test]
    fn prepend_under_heading() {
        let body = "# Day\n\n## Log\n\n- old\n\n## Notes\n";
        assert_eq!(
            insert_capture(body, "- new", Some("Log"), CapturePosition::Prepend),
            "# Day\n\n## Log\n\n- new\n\n- old\n\n## Notes\n"
        );
        assert_eq!(
            insert_capture("## Log\n", "- new", Some("Log"), CapturePosition::Prepend),
            "## Log\n\n- new\n"
        );
    }

    #[test]
    fn missing_heading_is_created_at_end() {
        assert_eq!(
            insert_capture(
                "# Day\n\ntext\n",
                "- a",
                Some("Log"),
                CapturePosition::Append
            ),
            "# Day\n\ntext\n\n## Log\n\n- a\n"
        );
        // Prepend with a missing heading still creates it at the end.
        assert_eq!(
            insert_capture("# Day\n", "- a", Some("### Log"), CapturePosition::Prepend),
            "# Day\n\n### Log\n\n- a\n"
        );
        assert_eq!(
            insert_capture("", "- a", Some("Log"), CapturePosition::Append),
            "## Log\n\n- a\n"
        );
    }

    #[test]
    fn headings_in_code_fences_are_not_matched() {
        let body = "# Day\n\n```md\n## Log\n```\n\ntext\n";
        assert_eq!(
            insert_capture(body, "- a", Some("Log"), CapturePosition::Append),
            "# Day\n\n```md\n## Log\n```\n\ntext\n\n## Log\n\n- a\n"
        );
        // `#tag` is not a heading.
        assert_eq!(
            insert_capture("#log\n", "- a", Some("log"), CapturePosition::Append),
            "#log\n\n## log\n\n- a\n"
        );
    }

    #[test]
    fn insertion_preserves_crlf() {
        assert_eq!(
            insert_capture(
                "# Day\r\n\r\ntext\r\n",
                "- a",
                None,
                CapturePosition::Append
            ),
            "# Day\r\n\r\ntext\r\n\r\n- a\r\n"
        );
    }

    #[test]
    fn unique_names_and_collisions() {
        assert_eq!(
            unique_stem("{{date:YYYYMMDDHHmmss}}", now()),
            "20261221154405"
        );
        assert_eq!(
            unique_stem("{{date:YYYY-MM-DD}} note", now()),
            "2026-12-21 note"
        );
        // A format that expands to nothing falls back to a timestamp.
        assert_eq!(unique_stem("", now()), "20261221154405");
        assert_eq!(unique_stem("///", now()), "20261221154405");
        assert_eq!(unique_candidate("20261221154405", 0), "20261221154405");
        assert_eq!(unique_candidate("20261221154405", 1), "20261221154405-2");
        assert_eq!(unique_candidate("20261221154405", 2), "20261221154405-3");
    }

    #[test]
    fn titles_from_capture_text() {
        assert_eq!(
            title_from_capture("My idea\n\nbody").as_deref(),
            Some("My idea")
        );
        assert_eq!(
            title_from_capture("\n\n# Heading title\nbody").as_deref(),
            Some("Heading title")
        );
        assert_eq!(
            title_from_capture("- [ ] a task").as_deref(),
            Some("a task")
        );
        assert_eq!(title_from_capture("a/b: c?").as_deref(), Some("a-b- c"));
        assert_eq!(title_from_capture("   \n\n"), None);
        assert_eq!(title_candidate("Idea", 0), "Idea");
        assert_eq!(title_candidate("Idea", 1), "Idea 2");
    }

    #[test]
    fn paths_stay_inside_the_vault() {
        let vault = Path::new("/vault");
        assert_eq!(
            resolve_in_vault(vault, "sub/notes"),
            Some(PathBuf::from("/vault/sub/notes"))
        );
        assert_eq!(resolve_in_vault(vault, ""), Some(PathBuf::from("/vault")));
        assert_eq!(resolve_in_vault(vault, "../outside"), None);
        assert_eq!(resolve_in_vault(vault, "/etc/passwd"), None);
        assert_eq!(
            resolve_note_path(vault, "Inbox"),
            Some(PathBuf::from("/vault/Inbox.md"))
        );
        assert_eq!(
            resolve_note_path(vault, "notes/Log.md"),
            Some(PathBuf::from("/vault/notes/Log.md"))
        );
        assert_eq!(resolve_note_path(vault, "notes/Log.txt"), None);
    }

    #[test]
    fn create_new_refuses_to_overwrite() {
        let dir = std::env::temp_dir().join(format!(
            "mindvault-quick-capture-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("20261221154405.md");
        let _ = std::fs::remove_file(&path);
        create_new_file(&path, "first").unwrap();
        let second = create_new_file(&path, "second");
        assert_eq!(
            second.map_err(|error| error.kind()),
            Err(io::ErrorKind::AlreadyExists)
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "first");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn config_round_trips_and_defaults() {
        let dir = std::env::temp_dir().join(format!(
            "mindvault-quick-capture-config-{}",
            std::process::id()
        ));
        let vault = dir.join("vault");
        std::fs::create_dir_all(&vault).unwrap();
        // Missing file: defaults.
        assert_eq!(load_config(&vault), QuickCaptureConfig::default());
        // Saved config loads back.
        let mut config = QuickCaptureConfig::default();
        config.choices.truncate(1);
        config.unique.folder = "Zettelkasten".to_string();
        save_config(&vault, &config).unwrap();
        assert_eq!(load_config(&vault), config);
        // Corrupt file: backed up, defaults returned.
        std::fs::write(config_file(&vault), "{ nope").unwrap();
        assert_eq!(load_config(&vault), QuickCaptureConfig::default());
        assert!(config_file(&vault).with_extension("json.bak").exists());
        // Empty choice list sanitizes back to defaults.
        std::fs::write(config_file(&vault), r#"{"choices": []}"#).unwrap();
        assert_eq!(load_config(&vault).choices, default_choices());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn default_choices_cover_the_dialog() {
        let choices = default_choices();
        assert!(
            choices
                .iter()
                .any(|c| c.target == CaptureTarget::DailyNote
                    && c.position == CapturePosition::Append)
        );
        assert!(
            choices
                .iter()
                .any(|c| c.position == CapturePosition::Prepend)
        );
        assert!(choices.iter().any(|c| c.target == CaptureTarget::InboxNote));
        assert!(
            choices
                .iter()
                .any(|c| c.target == CaptureTarget::ExistingNote && c.heading.is_some())
        );
        assert!(choices.iter().any(|c| c.target == CaptureTarget::NewNote));
    }
}
