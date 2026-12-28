//! The `.todo` board file format and its in-memory model.
//!
//! A `.todo` file is one board: plain UTF-8 JSON, pretty-printed
//! with two-space indent, default-valued fields omitted, a trailing
//! newline. See `docs/todo-format.md` for the full spec and for the
//! measured size comparison behind choosing plain JSON over a
//! compressed container (short version: a 1000-card board is ~609 KB
//! of JSON, git stores it at ~81 KB — the same as gzip — and text
//! keeps diffs, merges, grep and hand repair working, while a
//! compressed blob defeats git's delta packing and turns every
//! one-card edit into a fresh ~81 KB blob).
//!
//! Compatibility rules (all pinned by tests below):
//!
//! * `version` is the schema version. Missing/`0` means a pre-version
//!   file and is migrated to [`CURRENT_VERSION`] on parse, filling
//!   defaults for absent fields. A *newer* version still parses:
//!   known fields are read, everything else is preserved verbatim in
//!   the `extra` maps, and the version number is kept as-is so a
//!   save never silently downgrades the file.
//! * Unknown fields at board, column and card level round-trip
//!   losslessly through `extra` (`#[serde(flatten)]`). Known fields
//!   are emitted first in declaration order, `extra` keys after them
//!   in sorted order, so output is deterministic and diffs are small.
//! * Unknown `priority` values (a future `"critical"`, a number, …)
//!   are mapped to [`Priority::None`] for display and the original
//!   value is preserved in the card's `extra["priority_unknown"]`,
//!   re-emitted on save until a known priority is set. `color` is a
//!   free-form string, so unknown colours are preserved verbatim.
//! * Corruption is all-or-nothing: [`TodoBoard::parse`] either
//!   returns a complete board or an `Err` naming the problem — never
//!   a partial board. Structurally valid but semantically odd boards
//!   (dangling column ids, duplicate ids, bad due dates, WIP over
//!   limit) parse fine and are reported by [`TodoBoard::validate`].
//! * [`TodoBoard::parse`] also accepts a gzip container (magic bytes
//!   `1f 8b`) holding the same JSON, so a compressed board produced
//!   by another tool — or by [`TodoBoard::to_bytes_gzip`] — still
//!   opens. Writing always produces plain JSON (see the doc above).
//!
//! This module is pure model + (de)serialisation: no file IO, no
//! GPUI. Callers save `to_bytes()` through `crate::save::atomic_write_bytes`
//! so a crash mid-save leaves the previous board untouched.

use std::collections::HashSet;
use std::io::Read as _;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Schema version written by this build.
pub const CURRENT_VERSION: u32 = 1;

/// File extension (without the dot) of a todo board.
pub const TODO_EXTENSION: &str = "todo";

/// Whether a typed name/path ends in `.todo`, case-insensitively
/// (new-note dialog, rename field, wikilink, URI, CLI title).
pub fn is_todo_name(name: &str) -> bool {
    let name = name.trim();
    name.len() > TODO_EXTENSION.len() + 1
        && name[name.len() - TODO_EXTENSION.len() - 1..].eq_ignore_ascii_case(".todo")
}

/// Board title for a `.todo` file name: the stem, extension
/// stripped whatever its case.
pub fn todo_title_for_path(path: &Path) -> String {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.trim().is_empty())
        .unwrap_or("Board")
        .to_string()
}

/// Empty or whitespace-only (BOM tolerated): a board file that
/// was created but never initialised — `touch x.todo`, an
/// editor's new-file, a rename of an empty note. Such a file
/// auto-initialises to the basic board on open/create instead
/// of erroring (MD 2026-12-24); corrupt *non-empty* content is
/// still an error and is never overwritten.
pub fn is_blank_board_bytes(bytes: &[u8]) -> bool {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    bytes.iter().all(|byte| byte.is_ascii_whitespace())
}

/// Upper bound on decompressed size accepted from a gzip container,
/// so a hostile/corrupt `.todo` cannot expand without limit.
const MAX_DECOMPRESSED: u64 = 64 * 1024 * 1024;

/// Extra key under which an unrecognised `priority` value is kept.
const PRIORITY_UNKNOWN_KEY: &str = "priority_unknown";

// ---------------------------------------------------------------------
// Model
// ---------------------------------------------------------------------

/// One board: an ordered set of columns and the cards in them.
/// Cards reference their column by `column_id`; display order inside
/// a column is the card's fractional `order` (see
/// [`TodoBoard::move_card`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TodoBoard {
    /// Schema version; see the module docs for migration rules.
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub columns: Vec<TodoColumn>,
    #[serde(default)]
    pub cards: Vec<TodoCard>,
    /// Saved filter/view presets (additive, v2 UI; older builds
    /// preserve via `extra`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub saved_views: Vec<SavedView>,
    /// Board background: preset id (`tint-coral`, `gradient-dusk`,
    /// …) or `#hex`; theme-safe rendering in the UI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    /// Card density preference: `"compact"` | `"comfortable"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub density: Option<String>,
    /// Unknown top-level fields, preserved verbatim (flattened).
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// One lane on the board.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TodoColumn {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    /// Free-form colour (e.g. `"#e5484d"` or a theme name); unknown
    /// values are preserved verbatim for forward compatibility.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Soft work-in-progress limit; exceeding it is a
    /// [`TodoBoard::validate`] warning, never a hard error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wip_limit: Option<usize>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub collapsed: bool,
    /// Cards landing in a done column get `completed` stamped;
    /// leaving one clears it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub done: bool,
    /// On-enter automation (labels/priority applied when a card
    /// lands in this column).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automation: Option<ColumnAutomation>,
    /// Unknown column fields, preserved verbatim (flattened).
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// One card. `description` is markdown (checklists included — see
/// [`checklist_progress`]); `due` is `YYYY-MM-DD`; `created`,
/// `updated` and `completed` are RFC 3339 timestamps.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TodoCard {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub column_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "Priority::is_none")]
    pub priority: Priority,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Fractional position inside the column; smaller sorts first.
    #[serde(default)]
    pub order: f64,
    #[serde(default)]
    pub created: String,
    #[serde(default)]
    pub updated: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub archived: bool,
    /// Assignee display name (avatar initials in UI).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_assignee"
    )]
    pub assignee: Option<String>,
    /// Cover: `#hex` colour strip or vault-relative image path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subtasks: Vec<Subtask>,
    /// Recurrence rule: `daily`|`weekly`|`monthly`|`every:Nd`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recurrence: Option<String>,
    /// Card ids this card is blocked by.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_by: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimate_minutes: Option<u32>,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub tracked_seconds: u64,
    /// RFC3339 timer start while time tracking runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timer_started: Option<String>,
    /// Timeline start `YYYY-MM-DD` (due is the end).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_date: Option<String>,
    /// Linked note: vault-relative path or wikilink target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_link: Option<String>,
    /// Card comments (e.g. carried over by the Trello importer),
    /// oldest first. Additive: omitted when empty, unknown keys
    /// inside a comment round-trip via its `extra` map.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comments: Vec<CardComment>,
    /// Unknown card fields, preserved verbatim (flattened).
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Assignee accepts `"MD"` or a future `{"name": "MD"}` object.
fn de_assignee<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(match value {
        Some(Value::String(text)) => Some(text),
        Some(Value::Object(map)) => map.get("name").and_then(Value::as_str).map(str::to_string),
        _ => None,
    })
}

fn is_zero_u64(value: &u64) -> bool {
    *value == 0
}

/// One subtask on a card (structured, unlike description
/// checklists; progress combines both).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Subtask {
    #[serde(default)]
    pub title: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub done: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// One comment on a card.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CardComment {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default)]
    pub text: String,
    /// RFC 3339 creation stamp when the source knew it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A saved board view: filter + grouping + sort preset.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedView {
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub query: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// `overdue`|`today`|`week`|`none`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_filter: Option<String>,
    /// `label`|`priority`|`assignee`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swimlane: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Column on-enter automation.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ColumnAutomation {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub add_labels: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remove_labels: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set_priority: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Card priority. Serialised as `"low" | "medium" | "high" |
/// "urgent"`; [`Priority::None`] is omitted from the file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Priority {
    #[default]
    None,
    Low,
    Medium,
    High,
    Urgent,
}

impl Priority {
    /// Human label for menus/badges (`"None"`, `"Low"`, …).
    pub fn label(self) -> &'static str {
        match self {
            Priority::None => "None",
            Priority::Low => "Low",
            Priority::Medium => "Medium",
            Priority::High => "High",
            Priority::Urgent => "Urgent",
        }
    }

    /// The string stored in the file (`"none"`, `"low"`, …).
    pub fn as_str(self) -> &'static str {
        match self {
            Priority::None => "none",
            Priority::Low => "low",
            Priority::Medium => "medium",
            Priority::High => "high",
            Priority::Urgent => "urgent",
        }
    }

    /// Parse a stored or user-typed priority, case-insensitively.
    /// Accepts a few obvious aliases (`"med"`, `"normal"`, `"p1"`…);
    /// anything else is `None` (the caller decides whether that is
    /// an error or, in [`TodoBoard::parse`], a value to preserve).
    pub fn parse(text: &str) -> Option<Priority> {
        match text.trim().to_ascii_lowercase().as_str() {
            "none" | "" => Some(Priority::None),
            "low" | "p4" | "lowest" => Some(Priority::Low),
            "medium" | "med" | "normal" | "p3" => Some(Priority::Medium),
            "high" | "p2" => Some(Priority::High),
            "urgent" | "highest" | "p1" => Some(Priority::Urgent),
            _ => None,
        }
    }

    pub fn is_none(&self) -> bool {
        matches!(self, Priority::None)
    }
}

impl Serialize for Priority {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Priority {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // `parse` pre-screens unknown values into `extra`, so an
        // unrecognised string reaching here (direct serde use) maps
        // safely to `None` instead of failing the whole board.
        let text = String::deserialize(deserializer)?;
        Ok(Priority::parse(&text).unwrap_or_default())
    }
}

// ---------------------------------------------------------------------
// Board: construction, parsing, serialising
// ---------------------------------------------------------------------

impl TodoBoard {
    /// A fresh board with the default `Todo` / `In Progress` /
    /// `Finished` columns (the last one `done`).
    pub fn new(title: impl Into<String>) -> Self {
        let column = |title: &str, done: bool| TodoColumn {
            id: new_id("col"),
            title: title.to_string(),
            color: None,
            wip_limit: None,
            collapsed: false,
            done,
            automation: None,
            extra: Map::new(),
        };
        Self {
            version: CURRENT_VERSION,
            title: title.into(),
            columns: vec![
                column("Todo", false),
                column("In Progress", false),
                column("Finished", true),
            ],
            cards: Vec::new(),
            saved_views: Vec::new(),
            background: None,
            density: None,
            extra: Map::new(),
        }
    }

    /// Parse a `.todo` file's bytes. Accepts plain JSON (the format
    /// we write) and a gzip container holding the same JSON. Any
    /// corruption is an `Err` with a human-readable reason; a
    /// partial board is never returned.
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
        if bytes.starts_with(&[0x1F, 0x8B]) {
            let mut decoder = flate2::read::GzDecoder::new(bytes);
            let mut json = Vec::new();
            decoder
                .by_ref()
                .take(MAX_DECOMPRESSED + 1)
                .read_to_end(&mut json)
                .map_err(|error| format!("todo board: corrupt gzip container: {error}"))?;
            if json.len() as u64 > MAX_DECOMPRESSED {
                return Err(format!(
                    "todo board: decompressed size exceeds {} MiB; refusing to open",
                    MAX_DECOMPRESSED / (1024 * 1024)
                ));
            }
            return Self::parse_json(&json);
        }
        Self::parse_json(bytes)
    }

    /// Open-validation parse: blank bytes initialise to the
    /// basic board (schema version + the default three
    /// columns, titled `title`) and the caller writes the
    /// returned bytes back so the file on disk becomes that
    /// JSON; valid bytes parse with no write needed; corrupt
    /// non-empty bytes are an `Err` and must never be
    /// overwritten (error view / `.bak` copy instead).
    pub fn parse_or_init(
        bytes: &[u8],
        title: impl Into<String>,
    ) -> Result<(Self, Option<Vec<u8>>), String> {
        if is_blank_board_bytes(bytes) {
            let board = Self::new(title);
            let init = board.to_bytes();
            return Ok((board, Some(init)));
        }
        Self::parse(bytes).map(|board| (board, None))
    }

    fn parse_json(bytes: &[u8]) -> Result<Self, String> {
        if bytes.iter().all(|byte| byte.is_ascii_whitespace()) {
            return Err("todo board: file is empty".to_string());
        }
        let mut value: Value = serde_json::from_slice(bytes).map_err(|error| {
            format!(
                "todo board: invalid JSON at line {}, column {}: {}",
                error.line(),
                error.column(),
                error
            )
        })?;
        let Some(object) = value.as_object_mut() else {
            return Err(
                "todo board: top level must be a JSON object with \"columns\" and \"cards\""
                    .to_string(),
            );
        };
        // A known-shape sanity check before serde, so a random JSON
        // file (package.json dropped in the vault) fails with a
        // clear message instead of opening as an empty board. A
        // board with neither key but a version/title is still a
        // board (empty, pre-version files included).
        if !object.contains_key("columns")
            && !object.contains_key("cards")
            && !object.contains_key("version")
        {
            return Err(
                "todo board: not a todo board (no \"version\", \"columns\" or \"cards\" key)"
                    .to_string(),
            );
        }
        preserve_unknown_priorities(object);
        let mut board: TodoBoard = serde_json::from_value(value)
            .map_err(|error| format!("todo board: invalid board structure: {error}"))?;
        if board.version == 0 {
            // Pre-version file: defaults were filled by serde.
            board.version = CURRENT_VERSION;
        }
        Ok(board)
    }

    /// Import a board from plain JSON text (the `export` output of
    /// this or another tool). Same leniency and preservation rules
    /// as [`TodoBoard::parse`].
    pub fn from_json_import(text: &str) -> Result<Self, String> {
        Self::parse(text.as_bytes())
    }

    /// The board as a JSON value, with stale `priority_unknown`
    /// markers dropped once a known priority has been set.
    fn to_value(&self) -> Value {
        // Serialising our own model into a Value cannot fail; fall
        // back to an empty object rather than panicking if it did.
        let mut value = serde_json::to_value(self).unwrap_or_else(|_| Value::Object(Map::new()));
        if let Some(cards) = value.get_mut("cards").and_then(Value::as_array_mut) {
            for card in cards {
                if let Some(object) = card.as_object_mut()
                    && object.contains_key("priority")
                {
                    object.remove(PRIORITY_UNKNOWN_KEY);
                }
            }
        }
        value
    }

    /// Pretty JSON (two-space indent, trailing newline) — the exact
    /// bytes [`TodoBoard::to_bytes`] writes.
    pub fn to_json_pretty(&self) -> String {
        let mut text =
            serde_json::to_string_pretty(&self.to_value()).unwrap_or_else(|_| "{}".to_string());
        text.push('\n');
        text
    }

    /// Serialise for saving: plain pretty JSON. Save atomically
    /// (`crate::save::atomic_write_bytes`) so an interrupted write
    /// never truncates the previous board.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.to_json_pretty().into_bytes()
    }

    /// The same JSON in a gzip container. Not what we write by
    /// default (see `docs/todo-format.md`); provided so exporters
    /// can offer it and so [`TodoBoard::parse`]'s container support
    /// is exercised. Falls back to plain bytes if compression fails.
    pub fn to_bytes_gzip(&self) -> Vec<u8> {
        use std::io::Write as _;
        let plain = self.to_bytes();
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        if encoder.write_all(&plain).is_err() {
            return plain;
        }
        encoder.finish().unwrap_or(plain)
    }

    /// Human-readable markdown export: `# title`, one `##` section
    /// per column, `- [ ]`/`- [x]` cards with priority/due/label
    /// metadata and the description verbatim, archived cards last.
    pub fn to_markdown(&self) -> String {
        let mut out = String::new();
        let title = if self.title.trim().is_empty() {
            "Untitled board"
        } else {
            self.title.trim()
        };
        out.push_str(&format!("# {title}\n"));
        for column in &self.columns {
            out.push_str(&format!("\n## {}\n", column.title));
            let cards: Vec<&TodoCard> = self
                .cards_in(&column.id)
                .into_iter()
                .filter(|card| !card.archived)
                .collect();
            if cards.is_empty() {
                out.push_str("\n_(empty)_\n");
            }
            for card in cards {
                push_card_markdown(&mut out, card, column.done);
            }
        }
        let archived: Vec<&TodoCard> = self.cards.iter().filter(|card| card.archived).collect();
        if !archived.is_empty() {
            out.push_str("\n## Archived\n");
            for card in archived {
                push_card_markdown(&mut out, card, card.completed.is_some());
            }
        }
        out
    }

    /// Flat text for the search index: board title, column titles,
    /// and every card's title, description, labels, assignee,
    /// subtask titles, linked note and comments (author + text).
    pub fn search_text(&self) -> String {
        let mut parts: Vec<&str> = vec![self.title.as_str()];
        for column in &self.columns {
            parts.push(column.title.as_str());
        }
        for card in &self.cards {
            parts.push(card.title.as_str());
            if !card.description.is_empty() {
                parts.push(card.description.as_str());
            }
            for label in &card.labels {
                parts.push(label.as_str());
            }
            if let Some(assignee) = &card.assignee {
                parts.push(assignee.as_str());
            }
            for subtask in &card.subtasks {
                parts.push(subtask.title.as_str());
            }
            if let Some(note_link) = &card.note_link {
                parts.push(note_link.as_str());
            }
            for comment in &card.comments {
                if let Some(author) = &comment.author {
                    parts.push(author.as_str());
                }
                parts.push(comment.text.as_str());
            }
        }
        parts
            .into_iter()
            .filter(|part| !part.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Semantic warnings (never errors): the board opens regardless,
    /// the UI/CLI surfaces these so odd data is visible, not silent.
    pub fn validate(&self) -> Vec<String> {
        let mut warnings = Vec::new();
        if self.version > CURRENT_VERSION {
            warnings.push(format!(
                "board version {} is newer than this app understands ({}); unknown fields are preserved",
                self.version, CURRENT_VERSION
            ));
        }
        if self.columns.is_empty() {
            warnings.push("board has no columns".to_string());
        }
        let mut column_ids = HashSet::new();
        for column in &self.columns {
            if column.id.is_empty() {
                warnings.push(format!("column {:?} has an empty id", column.title));
            } else if !column_ids.insert(column.id.as_str()) {
                warnings.push(format!("duplicate column id {:?}", column.id));
            }
            if let Some(limit) = column.wip_limit {
                let count = self
                    .cards
                    .iter()
                    .filter(|card| card.column_id == column.id && !card.archived)
                    .count();
                if count > limit {
                    warnings.push(format!(
                        "column {:?} has {count} cards, over its WIP limit of {limit}",
                        column.title
                    ));
                }
            }
        }
        let mut card_ids = HashSet::new();
        for card in &self.cards {
            if card.id.is_empty() {
                warnings.push(format!("card {:?} has an empty id", card.title));
            } else if !card_ids.insert(card.id.as_str()) {
                warnings.push(format!("duplicate card id {:?}", card.id));
            }
            if !column_ids.contains(card.column_id.as_str()) {
                warnings.push(format!(
                    "card {:?} points at missing column {:?}",
                    card.title, card.column_id
                ));
            }
            if !card.order.is_finite() {
                warnings.push(format!("card {:?} has a non-finite order", card.title));
            }
            if let Some(due) = &card.due
                && !is_valid_due(due)
            {
                warnings.push(format!(
                    "card {:?} has an invalid due date {:?} (want YYYY-MM-DD)",
                    card.title, due
                ));
            }
        }
        warnings
    }
}

/// Move unrecognised `priority` values aside into
/// `priority_unknown` before serde sees them, so they survive a
/// round-trip instead of being silently dropped.
fn preserve_unknown_priorities(board: &mut Map<String, Value>) {
    let Some(cards) = board.get_mut("cards").and_then(Value::as_array_mut) else {
        return;
    };
    for card in cards {
        let Some(object) = card.as_object_mut() else {
            continue;
        };
        let unknown = match object.get("priority") {
            Some(Value::String(text)) if Priority::parse(text).is_none() => {
                object.remove("priority")
            }
            Some(Value::String(_)) | None => None,
            Some(_) => object.remove("priority"),
        };
        if let Some(value) = unknown {
            object
                .entry(PRIORITY_UNKNOWN_KEY.to_string())
                .or_insert(value);
        }
    }
}

fn push_card_markdown(out: &mut String, card: &TodoCard, done: bool) {
    let check = if done || card.completed.is_some() {
        "x"
    } else {
        " "
    };
    out.push_str(&format!("\n- [{check}] {}", card.title));
    let mut meta: Vec<String> = Vec::new();
    if !card.priority.is_none() {
        meta.push(format!("priority: {}", card.priority.as_str()));
    }
    if let Some(due) = &card.due {
        meta.push(format!("due: {due}"));
    }
    for label in &card.labels {
        meta.push(format!("#{label}"));
    }
    if let Some((done_count, total)) = checklist_progress(&card.description) {
        meta.push(format!("checklist: {done_count}/{total}"));
    }
    if !meta.is_empty() {
        out.push_str(&format!(" ({})", meta.join(", ")));
    }
    out.push('\n');
    if !card.description.trim().is_empty() {
        for line in card.description.trim_end().lines() {
            if line.is_empty() {
                out.push('\n');
            } else {
                out.push_str(&format!("  {line}\n"));
            }
        }
    }
    // Indented so an Obsidian-Kanban re-import reads them back as
    // subtasks of this card.
    for subtask in &card.subtasks {
        out.push_str(&format!(
            "  - [{}] {}\n",
            if subtask.done { "x" } else { " " },
            subtask.title
        ));
    }
    for comment in &card.comments {
        let who = comment.author.as_deref().unwrap_or("unknown");
        let when = comment
            .created
            .as_deref()
            .map(|date| format!(" ({date})"))
            .unwrap_or_default();
        for (index, line) in comment.text.lines().enumerate() {
            if index == 0 {
                out.push_str(&format!("  Comment by {who}{when}: {line}\n"));
            } else {
                out.push_str(&format!("  {line}\n"));
            }
        }
    }
}

/// `YYYY-MM-DD` with real calendar ranges (month 1–12, day valid
/// for the month, leap years honoured via chrono).
fn is_valid_due(due: &str) -> bool {
    chrono::NaiveDate::parse_from_str(due, "%Y-%m-%d").is_ok()
        && due.len() == 10
        && due.as_bytes().get(4) == Some(&b'-')
        && due.as_bytes().get(7) == Some(&b'-')
}

// ---------------------------------------------------------------------
// Board: columns and cards
// ---------------------------------------------------------------------

impl TodoBoard {
    pub fn column(&self, column_id: &str) -> Option<&TodoColumn> {
        self.columns.iter().find(|column| column.id == column_id)
    }

    pub fn column_mut(&mut self, column_id: &str) -> Option<&mut TodoColumn> {
        self.columns
            .iter_mut()
            .find(|column| column.id == column_id)
    }

    pub fn card(&self, card_id: &str) -> Option<&TodoCard> {
        self.cards.iter().find(|card| card.id == card_id)
    }

    pub fn card_mut(&mut self, card_id: &str) -> Option<&mut TodoCard> {
        self.cards.iter_mut().find(|card| card.id == card_id)
    }

    /// Append a column; returns its new id.
    pub fn add_column(&mut self, title: impl Into<String>) -> String {
        let id = new_id("col");
        self.columns.push(TodoColumn {
            id: id.clone(),
            title: title.into(),
            color: None,
            wip_limit: None,
            collapsed: false,
            done: false,
            automation: None,
            extra: Map::new(),
        });
        id
    }

    pub fn rename_column(&mut self, column_id: &str, title: impl Into<String>) -> bool {
        match self.column_mut(column_id) {
            Some(column) => {
                column.title = title.into();
                true
            }
            None => false,
        }
    }

    /// Delete a column. With `move_cards_to`, its cards are appended
    /// to that column in their current order (timestamps untouched);
    /// without, its cards are deleted with it. `false` when the
    /// column (or a named target) does not exist, or the target is
    /// the column itself.
    pub fn delete_column(&mut self, column_id: &str, move_cards_to: Option<&str>) -> bool {
        if self.column(column_id).is_none() {
            return false;
        }
        match move_cards_to {
            Some(target) => {
                if target == column_id || self.column(target).is_none() {
                    return false;
                }
                let mut next = self.next_order(target);
                // Preserve display order of the rescued cards.
                let mut rescued: Vec<String> = self
                    .cards_in(column_id)
                    .iter()
                    .map(|card| card.id.clone())
                    .collect();
                rescued.dedup();
                for card_id in rescued {
                    if let Some(card) = self.card_mut(&card_id) {
                        card.column_id = target.to_string();
                        card.order = next;
                        next += 1.0;
                    }
                }
            }
            None => self.cards.retain(|card| card.column_id != column_id),
        }
        self.columns.retain(|column| column.id != column_id);
        true
    }

    /// Move a column to `to_index` (clamped to the ends).
    pub fn move_column(&mut self, column_id: &str, to_index: usize) -> bool {
        let Some(from) = self
            .columns
            .iter()
            .position(|column| column.id == column_id)
        else {
            return false;
        };
        let column = self.columns.remove(from);
        let to = to_index.min(self.columns.len());
        self.columns.insert(to, column);
        true
    }

    /// Cards in a column (archived included; filter on `archived`
    /// for display), sorted by fractional `order`, ties broken by
    /// creation time then id so the order is always stable.
    pub fn cards_in(&self, column_id: &str) -> Vec<&TodoCard> {
        let mut cards: Vec<&TodoCard> = self
            .cards
            .iter()
            .filter(|card| card.column_id == column_id)
            .collect();
        cards.sort_by(|a, b| {
            a.order
                .partial_cmp(&b.order)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.created.cmp(&b.created))
                .then_with(|| a.id.cmp(&b.id))
        });
        cards
    }

    fn next_order(&self, column_id: &str) -> f64 {
        self.cards
            .iter()
            .filter(|card| card.column_id == column_id && card.order.is_finite())
            .map(|card| card.order)
            .fold(0.0, f64::max)
            + 1.0
    }

    /// Append a card to a column; returns its id, or `None` when
    /// the column does not exist. Landing in a done column stamps
    /// `completed` immediately.
    pub fn add_card(
        &mut self,
        column_id: &str,
        title: impl Into<String>,
        now_rfc3339: &str,
    ) -> Option<String> {
        let done = self.column(column_id)?.done;
        let id = new_id("card");
        let order = self.next_order(column_id);
        self.cards.push(TodoCard {
            id: id.clone(),
            column_id: column_id.to_string(),
            title: title.into(),
            description: String::new(),
            priority: Priority::None,
            due: None,
            labels: Vec::new(),
            color: None,
            order,
            created: now_rfc3339.to_string(),
            updated: now_rfc3339.to_string(),
            completed: done.then(|| now_rfc3339.to_string()),
            archived: false,
            assignee: None,
            cover: None,
            subtasks: Vec::new(),
            recurrence: None,
            blocked_by: Vec::new(),
            estimate_minutes: None,
            tracked_seconds: 0,
            timer_started: None,
            start_date: None,
            note_link: None,
            comments: Vec::new(),
            extra: Map::new(),
        });
        Some(id)
    }

    /// Edit a card in place and bump `updated`. The closure gets
    /// the whole card (title, description, priority, due, labels,
    /// colour, …); id/column/order changes made here are the
    /// caller's responsibility — prefer [`TodoBoard::move_card`]
    /// for column changes so `completed` stays consistent.
    pub fn update_card(
        &mut self,
        card_id: &str,
        now_rfc3339: &str,
        edit: impl FnOnce(&mut TodoCard),
    ) -> bool {
        match self.card_mut(card_id) {
            Some(card) => {
                edit(card);
                card.updated = now_rfc3339.to_string();
                true
            }
            None => false,
        }
    }

    pub fn delete_card(&mut self, card_id: &str) -> bool {
        let before = self.cards.len();
        self.cards.retain(|card| card.id != card_id);
        self.cards.len() != before
    }

    /// Duplicate a card directly below the original (same column,
    /// `" (copy)"` title suffix, fresh id/timestamps, unarchived).
    /// Returns the new card's id.
    pub fn duplicate_card(&mut self, card_id: &str, now_rfc3339: &str) -> Option<String> {
        let original = self.card(card_id)?.clone();
        let column_id = original.column_id.clone();
        // Fractional slot right after the original.
        let siblings = self.cards_in(&column_id);
        let position = siblings.iter().position(|card| card.id == card_id)?;
        let order = match siblings.get(position + 1) {
            Some(next) if next.order > original.order => (original.order + next.order) / 2.0,
            _ => original.order + 1.0,
        };
        let id = new_id("card");
        let mut copy = original;
        copy.id = id.clone();
        if !copy.title.trim().is_empty() {
            copy.title = format!("{} (copy)", copy.title);
        }
        copy.order = order;
        copy.created = now_rfc3339.to_string();
        copy.updated = now_rfc3339.to_string();
        copy.archived = false;
        self.cards.push(copy);
        Some(id)
    }

    /// Archive a card (hidden from the board, kept in the file).
    pub fn archive_card(&mut self, card_id: &str, now_rfc3339: &str) -> bool {
        self.set_archived(card_id, true, now_rfc3339)
    }

    pub fn set_archived(&mut self, card_id: &str, archived: bool, now_rfc3339: &str) -> bool {
        match self.card_mut(card_id) {
            Some(card) => {
                card.archived = archived;
                card.updated = now_rfc3339.to_string();
                true
            }
            None => false,
        }
    }

    /// Move a card into `column_id`, directly before
    /// `before_card_id` in that column (`None` appends at the end).
    /// Order is fractional: the card takes the midpoint of its new
    /// neighbours, so a move rewrites one card, not the column;
    /// when neighbours get too close to split, the column's orders
    /// are renormalised to 1, 2, 3, …. Entering a done column
    /// stamps `completed` (keeping an existing stamp), leaving one
    /// clears it; `updated` is always bumped. `false` when the
    /// card, column, or a `before_card_id` outside the target
    /// column does not exist.
    pub fn move_card(
        &mut self,
        card_id: &str,
        column_id: &str,
        before_card_id: Option<&str>,
        now_rfc3339: &str,
    ) -> bool {
        let Some(target_done) = self.column(column_id).map(|column| column.done) else {
            return false;
        };
        if self.card(card_id).is_none() {
            return false;
        }
        if before_card_id == Some(card_id) {
            // Dropping a card onto itself: still honour a column
            // change only if it is already in that column.
            return self
                .card(card_id)
                .is_some_and(|card| card.column_id == column_id);
        }
        // Neighbour orders in the target column, ignoring the
        // moving card itself.
        let siblings: Vec<(String, f64)> = self
            .cards_in(column_id)
            .iter()
            .filter(|card| card.id != card_id)
            .map(|card| (card.id.clone(), card.order))
            .collect();
        let order = match before_card_id {
            None => siblings.last().map_or(1.0, |(_, order)| order + 1.0),
            Some(before) => {
                let Some(position) = siblings.iter().position(|(id, _)| id == before) else {
                    return false;
                };
                let next = siblings[position].1;
                match position.checked_sub(1).and_then(|prev| siblings.get(prev)) {
                    None => next - 1.0,
                    Some((_, prev)) if next - prev > 1e-9 => (prev + next) / 2.0,
                    Some(_) => {
                        // No room to split: renormalise the column,
                        // then take the midpoint of the fresh gap.
                        self.renormalise_orders(column_id, card_id);
                        let fresh: Vec<(String, f64)> = self
                            .cards_in(column_id)
                            .iter()
                            .filter(|card| card.id != card_id)
                            .map(|card| (card.id.clone(), card.order))
                            .collect();
                        let Some(position) = fresh.iter().position(|(id, _)| id == before) else {
                            return false;
                        };
                        let next = fresh[position].1;
                        match position.checked_sub(1).and_then(|prev| fresh.get(prev)) {
                            None => next - 1.0,
                            Some((_, prev)) => (prev + next) / 2.0,
                        }
                    }
                }
            }
        };
        let Some(card) = self.card_mut(card_id) else {
            return false;
        };
        card.column_id = column_id.to_string();
        card.order = order;
        card.updated = now_rfc3339.to_string();
        if target_done {
            if card.completed.is_none() {
                card.completed = Some(now_rfc3339.to_string());
            }
        } else {
            card.completed = None;
        }
        true
    }

    /// Rewrite a column's orders as 1, 2, 3, … in display order
    /// (skipping `except`, the card being moved into it).
    fn renormalise_orders(&mut self, column_id: &str, except: &str) {
        let ids: Vec<String> = self
            .cards_in(column_id)
            .iter()
            .filter(|card| card.id != except)
            .map(|card| card.id.clone())
            .collect();
        for (index, id) in ids.iter().enumerate() {
            if let Some(card) = self.card_mut(id) {
                card.order = index as f64 + 1.0;
            }
        }
    }
}

// ---------------------------------------------------------------------
// Free helpers
// ---------------------------------------------------------------------

/// A stable, unique id like `card-m3k9x2-7f4a1c9e02b8`. No new
/// dependencies: millisecond time + a process-wide counter + a
/// splitmix64 mix of time/pid/counter, base-36 encoded. Unique
/// within a process by construction (the counter), and across
/// processes/machines by the time+pid mix — collisions would need
/// the same millisecond, counter value and pid hash.
pub fn new_id(prefix: &str) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let millis = now.as_millis() as u64;
    let mut mix = millis
        ^ (u64::from(std::process::id()) << 32)
        ^ counter.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ u64::from(now.subsec_nanos());
    // splitmix64 finaliser.
    mix = (mix ^ (mix >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    mix = (mix ^ (mix >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    mix ^= mix >> 31;
    let prefix: String = prefix
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    let prefix = if prefix.is_empty() { "id" } else { &prefix };
    format!(
        "{prefix}-{}-{}",
        base36(millis),
        base36(mix ^ counter.wrapping_mul(0x2545_F491_4F6C_DD1D))
    )
}

fn base36(mut value: u64) -> String {
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if value == 0 {
        return "0".to_string();
    }
    let mut out = Vec::new();
    while value > 0 {
        out.push(DIGITS[(value % 36) as usize]);
        value /= 36;
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_else(|_| "0".to_string())
}

/// Current local time as RFC 3339 with offset, second precision
/// (e.g. `2026-12-23T18:37:54+06:00`).
pub fn now_rfc3339() -> String {
    chrono::Local::now()
        .format("%Y-%m-%dT%H:%M:%S%:z")
        .to_string()
}

/// Today in local time, `YYYY-MM-DD` (the `due` date format).
pub fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// True when `path` names a todo board (`.todo`, any case:
/// `Board.TODO` is a board, never a note). The one predicate
/// every open/create/rename/index path routes by, so a `.todo`
/// can never slip into the note editor through a side door.
pub fn is_todo_path(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case(TODO_EXTENSION))
}

/// First free board file name: `Untitled.todo`, then
/// `Untitled 2.todo`, `Untitled 3.todo`, … `taken` reports whether
/// a candidate name is already in use (filesystem, vault index, …).
pub fn new_todo_name(taken: impl Fn(&str) -> bool) -> String {
    let first = format!("Untitled.{TODO_EXTENSION}");
    if !taken(&first) {
        return first;
    }
    let mut number = 2;
    loop {
        let candidate = format!("Untitled {number}.{TODO_EXTENSION}");
        if !taken(&candidate) {
            return candidate;
        }
        number += 1;
    }
}

/// `(done, total)` markdown checklist items in a card description
/// (`- [ ]`, `* [x]`, `+ [X]`, indented or not), or `None` when the
/// description has no checklist.
pub fn checklist_progress(description: &str) -> Option<(usize, usize)> {
    let mut done = 0;
    let mut total = 0;
    for line in description.lines() {
        let line = line.trim_start();
        let mut chars = line.chars();
        let bullet = chars.next();
        if !matches!(bullet, Some('-' | '*' | '+')) {
            continue;
        }
        let rest = chars.as_str();
        let Some(rest) = rest.strip_prefix(' ') else {
            continue;
        };
        let rest = rest.trim_start();
        let mut chars = rest.chars();
        if chars.next() != Some('[') {
            continue;
        }
        match (chars.next(), chars.next()) {
            (Some(' '), Some(']')) => total += 1,
            (Some('x' | 'X'), Some(']')) => {
                total += 1;
                done += 1;
            }
            _ => {}
        }
    }
    (total > 0).then_some((done, total))
}

// ---------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const NOW: &str = "2026-12-23T18:00:00+06:00";
    const LATER: &str = "2026-12-24T09:30:00+06:00";

    fn sample_board() -> TodoBoard {
        let mut board = TodoBoard::new("Release");
        let todo = board.columns[0].id.clone();
        let finished = board.columns[2].id.clone();
        let card = board.add_card(&todo, "Ship it", NOW).unwrap();
        board.update_card(&card, NOW, |card| {
            card.description = "Notes\n\n- [x] build\n- [ ] announce".to_string();
            card.priority = Priority::High;
            card.due = Some("2026-12-31".to_string());
            card.labels = vec!["release".to_string()];
            card.color = Some("#e5484d".to_string());
        });
        board.add_card(&finished, "Old task", NOW).unwrap();
        board
    }

    #[test]
    fn new_board_defaults() {
        let board = TodoBoard::new("Mine");
        assert_eq!(board.version, CURRENT_VERSION);
        let titles: Vec<&str> = board.columns.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, ["Todo", "In Progress", "Finished"]);
        assert!(!board.columns[0].done && !board.columns[1].done && board.columns[2].done);
        assert!(board.validate().is_empty());
    }

    #[test]
    fn round_trip_lossless_including_extra_fields() {
        let text = r#"{
          "version": 1,
          "title": "Future board",
          "future_board_field": {"nested": [1, 2.5, "x", null, true]},
          "columns": [
            {"id": "c1", "title": "Todo", "color": "neon-ultraviolet", "wip_limit": 3,
             "collapsed": true, "future_col": "kept"},
            {"id": "c2", "title": "Finished", "done": true}
          ],
          "cards": [
            {"id": "k1", "column_id": "c1", "title": "Card", "description": "md **bold**",
             "priority": "critical", "due": "2027-01-01", "labels": ["a"],
             "color": "oklch(0.7 0.1 20)", "order": 1.5,
             "created": "2026-12-23T10:00:00+06:00", "updated": "2026-12-23T10:00:00+06:00",
             "assignee": {"name": "MD"}, "estimate_hours": 2.5}
          ]
        }"#;
        let board = TodoBoard::parse(text.as_bytes()).unwrap();
        // Unknown priority mapped safely, original preserved.
        assert_eq!(board.cards[0].priority, Priority::None);
        assert_eq!(board.cards[0].extra["priority_unknown"], "critical");
        assert_eq!(board.columns[0].color.as_deref(), Some("neon-ultraviolet"));
        let reparsed = TodoBoard::parse(&board.to_bytes()).unwrap();
        assert_eq!(board, reparsed);
        // Every unknown field survived, byte-stable second save.
        assert_eq!(reparsed.extra["future_board_field"]["nested"][1], 2.5);
        assert_eq!(reparsed.columns[0].extra["future_col"], "kept");
        assert_eq!(reparsed.cards[0].assignee.as_deref(), Some("MD"));
        assert_eq!(board.to_bytes(), reparsed.to_bytes());
        // Setting a known priority drops the stale unknown marker.
        let mut edited = board;
        edited.update_card("k1", LATER, |card| card.priority = Priority::Urgent);
        let saved = edited.to_json_pretty();
        assert!(saved.contains("\"priority\": \"urgent\""), "{saved}");
        assert!(!saved.contains("priority_unknown"), "{saved}");
    }

    #[test]
    fn corruption_is_an_error_never_partial() {
        for (bytes, needle) in [
            (&b""[..], "empty"),
            (b"   \n", "empty"),
            (b"not json", "invalid JSON"),
            (b"{\"version\":1,\"columns\":[", "invalid JSON"),
            (b"[1,2,3]", "top level"),
            (b"{\"name\":\"package\"}", "not a todo board"),
            (
                b"{\"version\":1,\"cards\":\"nope\"}",
                "invalid board structure",
            ),
            (
                b"{\"version\":1,\"cards\":[{\"order\":\"high\"}]}",
                "invalid board structure",
            ),
            (&[0x1F, 0x8B, 0x08, 0x00, 0xFF, 0xFF][..], "gzip"),
        ] {
            let error = TodoBoard::parse(bytes).unwrap_err();
            assert!(error.contains(needle), "{error} should mention {needle}");
        }
    }

    #[test]
    fn blank_board_auto_inits_basic_json() {
        // Empty/whitespace (created externally, renamed empty
        // note): basic schema + default 3 columns, and the
        // init bytes are exactly what gets written back.
        for bytes in [&b""[..], b"   \n\t ", &[0xEF, 0xBB, 0xBF][..]] {
            let (board, init) = TodoBoard::parse_or_init(bytes, "Release").unwrap();
            assert_eq!(board.version, CURRENT_VERSION);
            assert_eq!(board.title, "Release");
            let titles: Vec<&str> = board.columns.iter().map(|c| c.title.as_str()).collect();
            assert_eq!(titles, ["Todo", "In Progress", "Finished"]);
            assert!(board.columns[2].done);
            assert!(board.cards.is_empty());
            let init = init.expect("blank board yields init bytes");
            assert_eq!(TodoBoard::parse(&init).unwrap(), board);
            let json: Value = serde_json::from_slice(&init).unwrap();
            assert_eq!(json["version"], CURRENT_VERSION);
            assert_eq!(json["columns"].as_array().unwrap().len(), 3);
        }
        // Valid board: no init write. Corrupt non-empty: error,
        // never an init (the caller must not overwrite it).
        let board = TodoBoard::new("B");
        let (_, init) = TodoBoard::parse_or_init(&board.to_bytes(), "B").unwrap();
        assert!(init.is_none());
        assert!(TodoBoard::parse_or_init(b"{not json", "B").is_err());
        assert!(TodoBoard::parse_or_init(b"# markdown note", "B").is_err());
    }

    #[test]
    fn todo_path_and_name_are_case_insensitive() {
        for path in ["Board.todo", "a/b/Board.TODO", "x.ToDo"] {
            assert!(is_todo_path(Path::new(path)), "{path}");
            assert!(is_todo_name(path), "{path}");
        }
        for path in ["Board.md", "Board.todo.md", "todo", ".todo", "Board.tod"] {
            assert!(!is_todo_path(Path::new(path)), "{path}");
        }
        assert!(!is_todo_name("Board.todo.md"));
        assert!(!is_todo_name(".todo"));
        assert_eq!(todo_title_for_path(Path::new("a/Release.TODO")), "Release");
    }

    #[test]
    fn migration_and_future_versions() {
        // Pre-version file: missing fields default, version stamped.
        let old = r#"{"title":"Old","columns":[{"id":"c1","title":"Todo"}],
                      "cards":[{"id":"k1","column_id":"c1","title":"Hi"}]}"#;
        let board = TodoBoard::parse(old.as_bytes()).unwrap();
        assert_eq!(board.version, CURRENT_VERSION);
        assert_eq!(board.cards[0].priority, Priority::None);
        assert!(board.cards[0].description.is_empty());
        // Future version: parses, version + unknowns preserved.
        let future = r#"{"version":99,"title":"F","columns":[],"cards":[],"new_thing":1}"#;
        let board = TodoBoard::parse(future.as_bytes()).unwrap();
        assert_eq!(board.version, 99);
        assert_eq!(board.extra["new_thing"], 1);
        assert!(board.validate().iter().any(|w| w.contains("newer")));
        assert!(board.to_json_pretty().contains("\"version\": 99"));
    }

    #[test]
    fn gzip_container_and_json_import() {
        let board = sample_board();
        let gzipped = board.to_bytes_gzip();
        assert!(gzipped.starts_with(&[0x1F, 0x8B]));
        assert_eq!(TodoBoard::parse(&gzipped).unwrap(), board);
        assert_eq!(
            TodoBoard::from_json_import(&board.to_json_pretty()).unwrap(),
            board
        );
        // BOM tolerated.
        let mut bom = vec![0xEF, 0xBB, 0xBF];
        bom.extend_from_slice(&board.to_bytes());
        assert_eq!(TodoBoard::parse(&bom).unwrap(), board);
    }

    #[test]
    fn column_and_card_crud() {
        let mut board = TodoBoard::new("B");
        let todo = board.columns[0].id.clone();
        let review = board.add_column("Review");
        assert!(board.rename_column(&review, "In Review"));
        assert!(!board.rename_column("nope", "X"));
        assert!(board.move_column(&review, 0));
        assert_eq!(board.columns[0].id, review);
        assert!(board.move_column(&review, 99));
        assert_eq!(board.columns.last().unwrap().id, review);

        let a = board.add_card(&todo, "A", NOW).unwrap();
        let b = board.add_card(&todo, "B", NOW).unwrap();
        assert!(board.add_card("missing", "X", NOW).is_none());
        assert!(board.update_card(&a, LATER, |card| card.title = "A2".to_string()));
        assert_eq!(board.card(&a).unwrap().updated, LATER);
        assert!(!board.update_card("nope", LATER, |_| {}));

        // Deleting a column rescues its cards into the target.
        assert!(!board.delete_column(&todo, Some(&todo)));
        assert!(!board.delete_column(&todo, Some("missing")));
        assert!(board.delete_column(&todo, Some(&review)));
        let rescued: Vec<&str> = board
            .cards_in(&review)
            .iter()
            .map(|card| card.id.as_str())
            .collect();
        assert_eq!(rescued, [a.as_str(), b.as_str()]);
        // Deleting without a target deletes the cards too.
        assert!(board.delete_column(&review, None));
        assert!(board.cards.is_empty());
        assert!(!board.delete_column(&review, None));
        assert!(!board.delete_card(&a));
    }

    #[test]
    fn move_card_order_and_completed() {
        let mut board = TodoBoard::new("B");
        let (todo, doing, finished) = (
            board.columns[0].id.clone(),
            board.columns[1].id.clone(),
            board.columns[2].id.clone(),
        );
        let a = board.add_card(&todo, "A", NOW).unwrap();
        let b = board.add_card(&todo, "B", NOW).unwrap();
        let c = board.add_card(&todo, "C", NOW).unwrap();
        // Reorder inside the column: C before B (fractional order).
        assert!(board.move_card(&c, &todo, Some(&b), LATER));
        let ids: Vec<&str> = board
            .cards_in(&todo)
            .iter()
            .map(|k| k.id.as_str())
            .collect();
        assert_eq!(ids, [a.as_str(), c.as_str(), b.as_str()]);
        // To the front, then append.
        assert!(board.move_card(&b, &todo, Some(&a), LATER));
        assert_eq!(board.cards_in(&todo)[0].id, b);
        assert!(board.move_card(&b, &todo, None, LATER));
        assert_eq!(board.cards_in(&todo).last().unwrap().id, b);
        // Into a done column stamps completed; out again clears it.
        assert!(board.move_card(&a, &finished, None, LATER));
        assert_eq!(board.card(&a).unwrap().completed.as_deref(), Some(LATER));
        assert_eq!(board.card(&a).unwrap().updated, LATER);
        assert!(board.move_card(&a, &doing, None, NOW));
        assert_eq!(board.card(&a).unwrap().completed, None);
        // Bad targets fail without mutating.
        assert!(!board.move_card(&a, "missing", None, NOW));
        assert!(!board.move_card("missing", &todo, None, NOW));
        assert!(!board.move_card(&a, &todo, Some(&a), NOW));
        assert_eq!(board.card(&a).unwrap().column_id, doing);
        // Many inserts into the same gap renormalise instead of
        // collapsing onto a neighbour.
        let first = board.cards_in(&todo)[0].id.clone();
        for index in 0..80 {
            let id = board.add_card(&doing, format!("gap {index}"), NOW).unwrap();
            assert!(board.move_card(&id, &todo, Some(&first), NOW));
        }
        let orders: Vec<f64> = board.cards_in(&todo).iter().map(|k| k.order).collect();
        assert!(
            orders.windows(2).all(|pair| pair[0] < pair[1]),
            "{orders:?}"
        );
    }

    #[test]
    fn duplicate_and_archive() {
        let mut board = sample_board();
        let original = board.cards[0].id.clone();
        let copy = board.duplicate_card(&original, LATER).unwrap();
        let copy_card = board.card(&copy).unwrap();
        assert_eq!(copy_card.title, "Ship it (copy)");
        assert_eq!(
            copy_card.description,
            board.card(&original).unwrap().description
        );
        assert!(!copy_card.archived);
        // Copy sits directly below the original.
        let column = board.card(&original).unwrap().column_id.clone();
        let ids: Vec<&str> = board
            .cards_in(&column)
            .iter()
            .map(|k| k.id.as_str())
            .collect();
        assert_eq!(ids, [original.as_str(), copy.as_str()]);
        assert!(board.duplicate_card("missing", LATER).is_none());

        assert!(board.archive_card(&copy, LATER));
        assert!(board.card(&copy).unwrap().archived);
        assert!(board.to_markdown().contains("## Archived"));
        assert!(board.set_archived(&copy, false, LATER));
        assert!(!board.archive_card("missing", LATER));
    }

    #[test]
    fn checklist_and_helpers() {
        assert_eq!(checklist_progress("no list here"), None);
        assert_eq!(
            checklist_progress("- [ ] a\n- [x] b\n  * [X] c\n+ [ ] d\n- not a task\n- [] e"),
            Some((2, 4))
        );
        assert_eq!(Priority::parse("HIGH"), Some(Priority::High));
        assert_eq!(Priority::parse("critical"), None);
        assert_eq!(Priority::Urgent.label(), "Urgent");
        assert_eq!(Priority::Urgent.as_str(), "urgent");
        assert!(is_todo_path(Path::new("a/b/Board.todo")));
        assert!(is_todo_path(Path::new("Board.TODO")));
        assert!(!is_todo_path(Path::new("Board.md")));
        assert_eq!(new_todo_name(|_| false), "Untitled.todo");
        assert_eq!(
            new_todo_name(|name| name == "Untitled.todo" || name == "Untitled 2.todo"),
            "Untitled 3.todo"
        );
        // Ids are unique and prefixed.
        let ids: HashSet<String> = (0..1000).map(|_| new_id("card")).collect();
        assert_eq!(ids.len(), 1000);
        assert!(ids.iter().all(|id| id.starts_with("card-")));
        assert_eq!(today().len(), 10);
        assert!(now_rfc3339().contains('T'));
    }

    #[test]
    fn markdown_export_and_search_text() {
        let board = sample_board();
        let markdown = board.to_markdown();
        assert!(markdown.contains("# Release"), "{markdown}");
        assert!(markdown.contains("## Todo"), "{markdown}");
        assert!(markdown.contains("- [ ] Ship it"), "{markdown}");
        assert!(markdown.contains("priority: high"), "{markdown}");
        assert!(markdown.contains("due: 2026-12-31"), "{markdown}");
        assert!(markdown.contains("#release"), "{markdown}");
        assert!(markdown.contains("checklist: 1/2"), "{markdown}");
        assert!(markdown.contains("- [x] build"), "{markdown}");
        assert!(markdown.contains("- [x] Old task"), "{markdown}");
        let search = board.search_text();
        for needle in ["Release", "Todo", "Ship it", "announce", "release"] {
            assert!(search.contains(needle), "{search} missing {needle}");
        }
    }

    #[test]
    fn validate_reports_semantic_problems() {
        let text = r#"{"version":1,"title":"X",
          "columns":[{"id":"c1","title":"Todo","wip_limit":1},{"id":"c1","title":"Dup"}],
          "cards":[
            {"id":"k1","column_id":"c1","title":"A","due":"2026-13-40"},
            {"id":"k2","column_id":"c1","title":"C"},
            {"id":"k1","column_id":"ghost","title":"B"}]}"#;
        let board = TodoBoard::parse(text.as_bytes()).unwrap();
        let warnings = board.validate().join("\n");
        for needle in [
            "duplicate column id",
            "duplicate card id",
            "missing column",
            "WIP limit",
            "invalid due date",
        ] {
            assert!(warnings.contains(needle), "{warnings} missing {needle}");
        }
    }

    /// Size/perf evidence for `docs/todo-format.md`: a realistic
    /// 1000-card board (titles, markdown descriptions with
    /// checklists, priorities, dues, labels) in every candidate
    /// encoding. Prints the numbers; asserts only sanity bounds.
    #[test]
    #[allow(clippy::print_stderr)]
    fn thousand_card_size_benchmark() {
        use std::io::Write as _;
        const WORDS: &[&str] = &[
            "release",
            "editor",
            "vault",
            "markdown",
            "sync",
            "search",
            "graph",
            "canvas",
            "plugin",
            "theme",
            "export",
            "import",
            "backup",
            "review",
            "design",
            "fix",
            "test",
            "ship",
            "docs",
            "user",
            "note",
            "folder",
            "tag",
            "link",
            "daily",
            "weekly",
            "project",
            "task",
            "bug",
            "feature",
            "polish",
            "performance",
            "keyboard",
            "shortcut",
            "window",
            "panel",
            "sidebar",
        ];
        // Deterministic LCG so the numbers are reproducible.
        let mut state = 0x2545_F491_4F6C_DD1D_u64;
        let mut next = move || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as usize
        };
        let sentence = |next: &mut dyn FnMut() -> usize, words: usize| {
            let mut text = (0..words)
                .map(|_| WORDS[next() % WORDS.len()])
                .collect::<Vec<_>>()
                .join(" ");
            text[..1].make_ascii_uppercase();
            text
        };

        let mut board = TodoBoard::new("Big board");
        let review = board.add_column("Review");
        board.move_column(&review, 2);
        let column_ids: Vec<String> = board.columns.iter().map(|c| c.id.clone()).collect();
        for index in 0..1000 {
            let column = &column_ids[index % column_ids.len()];
            let title = sentence(&mut next, 5);
            let id = board.add_card(column, title, NOW).unwrap();
            let description = format!(
                "{}.\n\n- [ ] {}.\n- [x] {}.",
                sentence(&mut next, 18),
                sentence(&mut next, 4),
                sentence(&mut next, 4)
            );
            let labels = vec![
                WORDS[next() % WORDS.len()].to_string(),
                WORDS[next() % WORDS.len()].to_string(),
            ];
            board.update_card(&id, NOW, |card| {
                card.description = description;
                card.labels = labels;
                card.priority = [
                    Priority::Low,
                    Priority::Medium,
                    Priority::High,
                    Priority::Urgent,
                ][index % 4];
                card.due = Some(format!("2027-01-{:02}", index % 28 + 1));
            });
        }

        let pretty = board.to_bytes();
        let minified = serde_json::to_vec(&board.to_value()).unwrap();
        let gzip = board.to_bytes_gzip();
        let mut zlib_encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        zlib_encoder.write_all(&pretty).unwrap();
        let zlib = zlib_encoder.finish().unwrap();
        // gzip+base64 envelope: base64 inflates by 4/3 plus wrapper.
        let envelope = gzip.len() * 4 / 3 + 64;

        let started = std::time::Instant::now();
        let reparsed = TodoBoard::parse(&pretty).unwrap();
        let parse_elapsed = started.elapsed();
        assert_eq!(reparsed.cards.len(), 1000);
        assert_eq!(reparsed, board);

        eprintln!(
            "todo-format 1000-card sizes: pretty={} minified={} gzip={} gzip+b64-envelope~={} zlib(pretty)~git-loose={} parse={parse_elapsed:?}",
            pretty.len(),
            minified.len(),
            gzip.len(),
            envelope,
            zlib.len()
        );
        // Sanity bounds only (exact numbers live in the doc): even
        // this extreme board is well under a megabyte of JSON, and
        // parsing it is far below interactive latency.
        assert!(pretty.len() < 1024 * 1024, "pretty={}", pretty.len());
        assert!(gzip.len() < pretty.len() / 4, "gzip={}", gzip.len());
        assert!(
            parse_elapsed < std::time::Duration::from_secs(2),
            "{parse_elapsed:?}"
        );
    }
}
