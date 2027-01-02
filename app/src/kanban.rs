//! Kanban boards, built in: an Obsidian Kanban-plugin board is a plain
//! markdown note — `kanban-plugin: basic` in the frontmatter, one `##`
//! heading per list, one `- [ ]` item per card, and a
//! `%% kanban:settings %%` JSON block at the end — so MindVault opens
//! such a note as a board and writes it back in exactly that format.
//! A board made here opens in Obsidian, and vice versa.
//!
//! Byte preservation is the load-bearing property: the parser keeps
//! every line it does not understand verbatim (preamble prose, raw
//! lines between cards, card continuation lines, unknown settings
//! keys, the untouched settings block itself), and an edit regenerates
//! only the line(s) it touches. Parsing and re-serializing an
//! untouched board is the identity (pinned by tests), so merely
//! opening a board can never dirty or rewrite the file.
//!
//! Dragging is Bezel's `ui::drag`: one [`drag::Domain`] whose regions
//! are the lanes (vertical) and whose handles are the cards. The drop
//! event names the card's new neighbours, which is all
//! [`Board::move_card`] needs. A per-card "Move to…" menu covers the
//! same move without a pointer drag (keyboard/touch honesty, and the
//! fallback if a drag ever proves infeasible in some layout).
//!
//! The board edits the note body through the app's normal document
//! path (`apply_task_source`), so dirty tracking, autosave, crash
//! recovery, undo-in-markdown and the external-change guard all apply
//! exactly as they do to typing. Frontmatter is never touched here:
//! the app keeps it aside and rejoins it on save.

use std::cell::Cell;

use gpui::{
    AnyElement, Axis, Context, Entity, Focusable as _, MouseButton, ScrollHandle, SharedString,
    Window, actions, div, prelude::*, px,
};
use theme::{TextStyle, Theme};
use ui::drag::{self, Domain};
use ui::icons::glyph;
use ui::input::TextField;
use ui::scroll::{self, Axes};
use ui::stack;
use ui::tooltip::Tooltip;

use crate::app::NotesApp;
use crate::shell;

actions!(mindvault_kanban, [CommitKanbanEdit, CancelKanbanEdit]);

/// The edit field's key context, so `enter` commits and `escape`
/// cancels only while a board field holds the keyboard.
pub(crate) const KANBAN_CONTEXT: &str = "MindVaultKanban";

/// The frontmatter key/value pair that marks a note as a board.
const PLUGIN_KEY: &str = "kanban-plugin";
const PLUGIN_VALUE: &str = "basic";
/// The lane archived cards land in (the plugin's name).
const ARCHIVE_LANE: &str = "Archive";
/// Default lane width, the plugin's.
const DEFAULT_LANE_WIDTH: f32 = 272.0;

// ---------------------------------------------------------------------
// Format: detection, parse, serialize
// ---------------------------------------------------------------------

/// True when a frontmatter block (fences included, as the app stores
/// it) declares `kanban-plugin: basic`. Quotes and spacing are
/// tolerated; other values (`kanban-plugin: table` is not a thing the
/// plugin writes, but a future one must not be hijacked) are not.
pub(crate) fn is_kanban_frontmatter(frontmatter: Option<&str>) -> bool {
    let Some(block) = frontmatter else {
        return false;
    };
    block.lines().any(|line| {
        let Some((key, value)) = line.split_once(':') else {
            return false;
        };
        key.trim() == PLUGIN_KEY && value.trim().trim_matches(['"', '\'']) == PLUGIN_VALUE
    })
}

/// One card: its raw lines (first line plus indented continuations,
/// verbatim) and a session id the drag domain and menus address it by.
/// The id is never serialized.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Card {
    pub(crate) id: u64,
    lines: Vec<String>,
}

impl Card {
    /// The card's first line, the one that carries checkbox + title.
    fn head(&self) -> &str {
        self.lines.first().map_or("", String::as_str)
    }

    /// The title text after the bullet/checkbox, verbatim (dates and
    /// tags included — this is what the edit field shows).
    pub(crate) fn title(&self) -> String {
        parse_card_line(self.head()).title.to_string()
    }

    /// The checkbox character, when the card has one (`' '`, `'x'`, …).
    pub(crate) fn checkbox(&self) -> Option<char> {
        parse_card_line(self.head()).checkbox
    }

    pub(crate) fn checked(&self) -> bool {
        matches!(self.checkbox(), Some('x' | 'X'))
    }

    /// Continuation lines under the title (sub-items, notes), trimmed
    /// of their indent for display. Empty when the card is one line.
    fn detail_lines(&self) -> Vec<String> {
        self.lines
            .iter()
            .skip(1)
            .map(|line| line.trim().to_string())
            .filter(|line| !line.is_empty())
            .collect()
    }

    fn set_title(&mut self, title: &str) {
        let parts = parse_card_line(self.head());
        let checkbox = match parts.checkbox {
            Some(mark) => format!("[{mark}] "),
            None => String::new(),
        };
        let head = format!("{}{} {}{}", parts.indent, parts.bullet, checkbox, title);
        match self.lines.first_mut() {
            Some(first) => *first = head,
            None => self.lines.push(head),
        }
    }

    fn set_checked(&mut self, checked: bool) {
        let mark = if checked { 'x' } else { ' ' };
        let parts = parse_card_line(self.head());
        let head = format!(
            "{}{} [{}] {}",
            parts.indent, parts.bullet, mark, parts.title
        );
        match self.lines.first_mut() {
            Some(first) => *first = head,
            None => self.lines.push(head),
        }
    }
}

/// The pieces of a card's first line.
struct CardLine<'a> {
    indent: &'a str,
    bullet: char,
    checkbox: Option<char>,
    title: &'a str,
}

/// Split `- [ ] Title` (also `*`, `+`, other checkbox marks, and
/// checkbox-less `- Title`, which the plugin also treats as a card).
/// A line that is not a list item parses as an empty card line; callers
/// only feed it lines the parser already accepted as cards.
fn parse_card_line(line: &str) -> CardLine<'_> {
    let indent_len = line.len() - line.trim_start_matches([' ', '\t']).len();
    let (indent, rest) = line.split_at(indent_len);
    let mut chars = rest.chars();
    let bullet = chars.next().unwrap_or('-');
    let after_bullet = chars.as_str().trim_start_matches([' ', '\t']);
    let bytes = after_bullet.as_bytes();
    if bytes.len() >= 3 && bytes[0] == b'[' && bytes[2] == b']' {
        // The mark is one byte in every form the plugin writes; a
        // multi-byte mark falls through to checkbox-less.
        let mark = bytes[1] as char;
        let title = after_bullet[3..].trim_start_matches([' ', '\t']);
        return CardLine {
            indent,
            bullet,
            checkbox: Some(mark),
            title,
        };
    }
    CardLine {
        indent,
        bullet,
        checkbox: None,
        title: after_bullet,
    }
}

/// Is this line a top-level list item (a card, inside a lane)?
fn is_card_line(line: &str) -> bool {
    let bytes = line.as_bytes();
    bytes.len() >= 2
        && matches!(bytes[0], b'-' | b'*' | b'+')
        && matches!(bytes[1], b' ' | b'\t')
        && !line[2..].trim().is_empty()
}

/// A lane's contents, in file order: cards interleaved with the raw
/// lines between them (blank lines, `**Complete**`, prose), so an
/// untouched lane serializes byte-for-byte.
#[derive(Clone, Debug, PartialEq)]
enum LaneItem {
    Card(Card),
    Raw(String),
}

/// One `## List`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Lane {
    pub(crate) title: String,
    header: String,
    items: Vec<LaneItem>,
}

impl Lane {
    fn new(title: &str) -> Self {
        Self {
            title: title.to_string(),
            header: format!("## {title}"),
            items: Vec::new(),
        }
    }

    pub(crate) fn cards(&self) -> impl Iterator<Item = &Card> {
        self.items.iter().filter_map(|item| match item {
            LaneItem::Card(card) => Some(card),
            LaneItem::Raw(_) => None,
        })
    }

    pub(crate) fn card_count(&self) -> usize {
        self.cards().count()
    }

    /// A lane the plugin marks complete (`**Complete**` under the
    /// heading): cards landing in it check themselves, cards leaving
    /// uncheck.
    fn is_complete(&self) -> bool {
        self.items.iter().any(|item| match item {
            LaneItem::Raw(line) => line.trim() == "**Complete**",
            LaneItem::Card(_) => false,
        })
    }

    fn is_archive(&self) -> bool {
        self.title.trim().eq_ignore_ascii_case(ARCHIVE_LANE)
    }

    fn rename(&mut self, title: &str) {
        self.title = title.to_string();
        self.header = format!("## {title}");
    }
}

/// The `%% kanban:settings %%` block: raw lines for byte-exact
/// round-trip, plus the parsed JSON object (unknown keys ride along
/// untouched). Only a settings edit marks it dirty and regenerates it,
/// in the plugin's own compact-JSON shape.
#[derive(Clone, Debug, PartialEq)]
struct SettingsBlock {
    raw: Vec<String>,
    value: serde_json::Value,
    dirty: bool,
}

impl SettingsBlock {
    fn lines(&self) -> Vec<String> {
        if self.dirty {
            vec![
                "%% kanban:settings".to_string(),
                "```".to_string(),
                self.value.to_string(),
                "```".to_string(),
                "%%".to_string(),
            ]
        } else {
            self.raw.clone()
        }
    }
}

/// A board body in file order. Segments keep the settings block and
/// any trailing prose exactly where they were.
#[derive(Clone, Debug, PartialEq)]
enum Segment {
    Raw(Vec<String>),
    Lane(Lane),
    Settings(SettingsBlock),
}

/// A parsed board (the note body; frontmatter lives with the app).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Board {
    segments: Vec<Segment>,
    /// Line ending the file uses; preserved on write.
    eol: &'static str,
    final_newline: bool,
    next_id: u64,
}

impl Board {
    /// Parse a note body as a board. Never fails: anything that is
    /// not a lane, a card or the settings block is kept as raw lines.
    pub(crate) fn parse(body: &str) -> Self {
        let eol = if body.contains("\r\n") { "\r\n" } else { "\n" };
        let final_newline = body.ends_with('\n') || body.ends_with('\r');
        let mut segments: Vec<Segment> = Vec::new();
        let mut next_id = 1u64;
        let mut lines = body.lines().peekable();
        while let Some(line) = lines.next() {
            if line.trim() == "%% kanban:settings" {
                // Capture through the closing %% (or EOF, for a
                // truncated block — kept raw either way).
                let mut raw = vec![line.to_string()];
                for next in lines.by_ref() {
                    let done = next.trim() == "%%";
                    raw.push(next.to_string());
                    if done {
                        break;
                    }
                }
                let value = settings_value(&raw);
                segments.push(Segment::Settings(SettingsBlock {
                    raw,
                    value,
                    dirty: false,
                }));
            } else if let Some(title) = lane_title(line) {
                segments.push(Segment::Lane(Lane {
                    title: title.to_string(),
                    header: line.to_string(),
                    items: Vec::new(),
                }));
            } else if let Some(Segment::Lane(lane)) = segments.last_mut() {
                if is_card_line(line) {
                    lane.items.push(LaneItem::Card(Card {
                        id: next_id,
                        lines: vec![line.to_string()],
                    }));
                    next_id += 1;
                } else if (line.starts_with(' ') || line.starts_with('\t'))
                    && matches!(lane.items.last(), Some(LaneItem::Card(_)))
                {
                    // Indented continuation of the card above it.
                    if let Some(LaneItem::Card(card)) = lane.items.last_mut() {
                        card.lines.push(line.to_string());
                    }
                } else {
                    lane.items.push(LaneItem::Raw(line.to_string()));
                }
            } else {
                match segments.last_mut() {
                    Some(Segment::Raw(raw)) => raw.push(line.to_string()),
                    _ => segments.push(Segment::Raw(vec![line.to_string()])),
                }
            }
        }
        Self {
            segments,
            eol,
            final_newline,
            next_id,
        }
    }

    /// The body as it would be written. Identity for an untouched
    /// board (modulo a lone-`\r` file, which normalizes to `\n`).
    pub(crate) fn serialize(&self) -> String {
        let mut lines: Vec<String> = Vec::new();
        for segment in &self.segments {
            match segment {
                Segment::Raw(raw) => lines.extend(raw.iter().cloned()),
                Segment::Settings(settings) => lines.extend(settings.lines()),
                Segment::Lane(lane) => {
                    lines.push(lane.header.clone());
                    for item in &lane.items {
                        match item {
                            LaneItem::Raw(line) => lines.push(line.clone()),
                            LaneItem::Card(card) => lines.extend(card.lines.iter().cloned()),
                        }
                    }
                }
            }
        }
        let mut out = lines.join(self.eol);
        if self.final_newline {
            out.push_str(self.eol);
        }
        out
    }

    pub(crate) fn lanes(&self) -> Vec<&Lane> {
        self.segments
            .iter()
            .filter_map(|segment| match segment {
                Segment::Lane(lane) => Some(lane),
                Segment::Raw(_) | Segment::Settings(_) => None,
            })
            .collect()
    }

    fn lane_mut(&mut self, index: usize) -> Option<&mut Lane> {
        self.segments
            .iter_mut()
            .filter_map(|segment| match segment {
                Segment::Lane(lane) => Some(lane),
                Segment::Raw(_) | Segment::Settings(_) => None,
            })
            .nth(index)
    }

    fn find_card(&self, id: u64) -> Option<(usize, &Card)> {
        for (index, lane) in self.lanes().into_iter().enumerate() {
            if let Some(card) = lane.cards().find(|card| card.id == id) {
                return Some((index, card));
            }
        }
        None
    }

    fn card_mut(&mut self, id: u64) -> Option<&mut Card> {
        for segment in &mut self.segments {
            if let Segment::Lane(lane) = segment {
                for item in &mut lane.items {
                    if let LaneItem::Card(card) = item
                        && card.id == id
                    {
                        return Some(card);
                    }
                }
            }
        }
        None
    }

    // ---- settings ---------------------------------------------------

    fn settings_value(&self) -> Option<&serde_json::Value> {
        self.segments.iter().find_map(|segment| match segment {
            Segment::Settings(settings) => Some(&settings.value),
            Segment::Raw(_) | Segment::Lane(_) => None,
        })
    }

    /// Lane width in px (`lane-width`), clamped to something usable.
    pub(crate) fn lane_width(&self) -> f32 {
        self.settings_value()
            .and_then(|value| value.get("lane-width"))
            .and_then(serde_json::Value::as_f64)
            .map(|width| width as f32)
            .filter(|width| width.is_finite())
            .unwrap_or(DEFAULT_LANE_WIDTH)
            .clamp(180.0, 520.0)
    }

    /// `hide-card-count`: lane headers show no card count.
    pub(crate) fn hide_card_count(&self) -> bool {
        self.settings_value()
            .and_then(|value| value.get("hide-card-count"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    }

    /// `show-checkboxes` (the plugin defaults it on).
    pub(crate) fn show_checkboxes(&self) -> bool {
        self.settings_value()
            .and_then(|value| value.get("show-checkboxes"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true)
    }

    /// Set one settings key, creating the settings block (at the end,
    /// where the plugin puts it) when the board has none. Unknown
    /// keys already in the block are preserved.
    fn set_setting(&mut self, key: &str, value: serde_json::Value) {
        if !self
            .segments
            .iter()
            .any(|segment| matches!(segment, Segment::Settings(_)))
        {
            // A blank separator line before the block, as the plugin
            // writes, unless the body already ends with one.
            let needs_blank = !matches!(
                self.segments.last(),
                Some(Segment::Raw(raw)) if raw.last().is_some_and(|line| line.trim().is_empty())
            );
            if needs_blank && !self.segments.is_empty() {
                self.segments.push(Segment::Raw(vec![String::new()]));
            }
            self.segments.push(Segment::Settings(SettingsBlock {
                raw: Vec::new(),
                value: serde_json::json!({ PLUGIN_KEY: PLUGIN_VALUE }),
                dirty: true,
            }));
            self.final_newline = true;
        }
        for segment in &mut self.segments {
            if let Segment::Settings(settings) = segment {
                if !settings.value.is_object() {
                    settings.value = serde_json::json!({ PLUGIN_KEY: PLUGIN_VALUE });
                }
                if let Some(object) = settings.value.as_object_mut() {
                    object.insert(key.to_string(), value);
                }
                settings.dirty = true;
                return;
            }
        }
    }

    pub(crate) fn set_lane_width(&mut self, width: f32) {
        let width = width.clamp(180.0, 520.0).round();
        self.set_setting("lane-width", serde_json::json!(width as i64));
    }

    pub(crate) fn set_hide_card_count(&mut self, hide: bool) {
        self.set_setting("hide-card-count", serde_json::json!(hide));
    }

    pub(crate) fn set_show_checkboxes(&mut self, show: bool) {
        self.set_setting("show-checkboxes", serde_json::json!(show));
    }

    // ---- edits --------------------------------------------------------

    pub(crate) fn add_card(&mut self, lane: usize, title: &str) -> Option<u64> {
        let id = self.next_id;
        self.next_id += 1;
        let lane = self.lane_mut(lane)?;
        // After the last card, before any trailing raw lines (the
        // blank line before the next heading stays last).
        let at = lane
            .items
            .iter()
            .rposition(|item| matches!(item, LaneItem::Card(_)))
            .map_or(lane.items.len(), |last| last + 1);
        lane.items.insert(
            at,
            LaneItem::Card(Card {
                id,
                lines: vec![format!("- [ ] {title}")],
            }),
        );
        Some(id)
    }

    pub(crate) fn edit_card(&mut self, id: u64, title: &str) -> bool {
        match self.card_mut(id) {
            Some(card) => {
                card.set_title(title);
                true
            }
            None => false,
        }
    }

    pub(crate) fn toggle_card(&mut self, id: u64) -> bool {
        match self.card_mut(id) {
            Some(card) => {
                let checked = card.checked();
                card.set_checked(!checked);
                true
            }
            None => false,
        }
    }

    pub(crate) fn delete_card(&mut self, id: u64) -> bool {
        for segment in &mut self.segments {
            if let Segment::Lane(lane) = segment {
                let before = lane.items.len();
                lane.items.retain(|item| match item {
                    LaneItem::Card(card) => card.id != id,
                    LaneItem::Raw(_) => true,
                });
                if lane.items.len() != before {
                    return true;
                }
            }
        }
        false
    }

    /// Move card `id` into lane `to_lane`, landing after card `after`
    /// (or before card `before`, or at the lane's end) — the shape of
    /// a `ui::drag` drop event and of the move menu alike. Landing in
    /// a complete lane checks the card; leaving one unchecks it.
    pub(crate) fn move_card(
        &mut self,
        id: u64,
        to_lane: usize,
        after: Option<u64>,
        before: Option<u64>,
    ) -> bool {
        let Some((from_lane, _)) = self.find_card(id) else {
            return false;
        };
        let from_complete = self
            .lanes()
            .get(from_lane)
            .is_some_and(|lane| lane.is_complete());
        // Take the card out of its lane.
        let mut taken: Option<Card> = None;
        if let Some(lane) = self.lane_mut(from_lane) {
            let mut kept = Vec::with_capacity(lane.items.len());
            for item in lane.items.drain(..) {
                match item {
                    LaneItem::Card(card) if card.id == id => taken = Some(card),
                    other @ (LaneItem::Card(_) | LaneItem::Raw(_)) => kept.push(other),
                }
            }
            lane.items = kept;
        }
        let Some(mut card) = taken else {
            return false;
        };
        let to_complete = self
            .lanes()
            .get(to_lane)
            .is_some_and(|lane| lane.is_complete());
        if to_complete && !card.checked() {
            card.set_checked(true);
        } else if from_complete && !to_complete && card.checked() {
            card.set_checked(false);
        }
        let Some(lane) = self.lane_mut(to_lane) else {
            // Nowhere to land: put it back rather than lose it.
            if let Some(home) = self.lane_mut(from_lane) {
                home.items.push(LaneItem::Card(card));
            }
            return false;
        };
        let at = after
            .and_then(|after| {
                lane.items.iter().position(|item| match item {
                    LaneItem::Card(card) => card.id == after,
                    LaneItem::Raw(_) => false,
                })
            })
            .map(|at| at + 1)
            .or_else(|| {
                before.and_then(|before| {
                    lane.items.iter().position(|item| match item {
                        LaneItem::Card(card) => card.id == before,
                        LaneItem::Raw(_) => false,
                    })
                })
            })
            .unwrap_or_else(|| {
                lane.items
                    .iter()
                    .rposition(|item| matches!(item, LaneItem::Card(_)))
                    .map_or(lane.items.len(), |last| last + 1)
            });
        lane.items.insert(at, LaneItem::Card(card));
        true
    }

    pub(crate) fn add_lane(&mut self, title: &str) {
        // Before the settings block (and any trailing raw segment
        // after it), where the plugin keeps lanes.
        let at = self
            .segments
            .iter()
            .position(|segment| matches!(segment, Segment::Settings(_)))
            .unwrap_or(self.segments.len());
        // A blank line before the new heading when the previous
        // segment does not already end with one.
        let mut lane = Lane::new(title);
        lane.items.push(LaneItem::Raw(String::new()));
        let needs_blank = at > 0
            && !matches!(
                self.segments.get(at - 1),
                Some(Segment::Raw(raw)) if raw.last().is_some_and(|line| line.trim().is_empty())
            );
        if needs_blank {
            self.segments.insert(at, Segment::Raw(vec![String::new()]));
            self.segments.insert(at + 1, Segment::Lane(lane));
        } else {
            self.segments.insert(at, Segment::Lane(lane));
        }
        self.final_newline = true;
    }

    pub(crate) fn rename_lane(&mut self, index: usize, title: &str) -> bool {
        match self.lane_mut(index) {
            Some(lane) => {
                lane.rename(title);
                true
            }
            None => false,
        }
    }

    /// Archive one card: move it to the Archive lane (created at the
    /// end when absent), checked, as the plugin does.
    pub(crate) fn archive_card(&mut self, id: u64) -> bool {
        let archive = self.ensure_archive_lane();
        if self.find_card(id).is_some_and(|(lane, _)| lane == archive) {
            return false;
        }
        let moved = self.move_card(id, archive, None, None);
        if moved && let Some(card) = self.card_mut(id) {
            card.set_checked(true);
        }
        moved
    }

    /// Archive a whole list: its cards move to the Archive lane and
    /// the list itself goes away. Archiving the Archive lane clears
    /// its cards (the plugin's "archive all cards" on Archive).
    pub(crate) fn archive_lane(&mut self, index: usize) -> bool {
        let Some(lane) = self.lanes().get(index).copied() else {
            return false;
        };
        if lane.is_archive() {
            if let Some(lane) = self.lane_mut(index) {
                lane.items.retain(|item| matches!(item, LaneItem::Raw(_)));
            }
            return true;
        }
        let ids: Vec<u64> = lane.cards().map(|card| card.id).collect();
        for id in ids {
            self.archive_card(id);
        }
        // The lane index may have shifted if the Archive lane was
        // created before it — it is created after, so it has not;
        // still, remove by identity of position among lanes.
        let mut seen = 0usize;
        let mut remove_at = None;
        for (at, segment) in self.segments.iter().enumerate() {
            if matches!(segment, Segment::Lane(_)) {
                if seen == index {
                    remove_at = Some(at);
                    break;
                }
                seen += 1;
            }
        }
        match remove_at {
            Some(at) => {
                self.segments.remove(at);
                true
            }
            None => false,
        }
    }

    fn ensure_archive_lane(&mut self) -> usize {
        if let Some(index) = self.lanes().iter().position(|lane| lane.is_archive()) {
            return index;
        }
        self.add_lane(ARCHIVE_LANE);
        self.lanes().len().saturating_sub(1)
    }
}

/// The title of a `## Lane` heading line, or `None` for anything else
/// (including `###` sub-headings, which stay raw).
fn lane_title(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("## ")?;
    if rest.starts_with('#') {
        return None;
    }
    let title = rest.trim().trim_end_matches('#').trim();
    (!title.is_empty()).then_some(title)
}

/// The JSON object inside a settings block's raw lines: the fenced
/// code block's contents, parsed. Anything unparseable is an empty
/// object — the raw lines still round-trip untouched, and only an
/// explicit settings edit would replace them.
fn settings_value(raw: &[String]) -> serde_json::Value {
    let inner: Vec<&str> = raw
        .iter()
        .map(String::as_str)
        .filter(|line| {
            let line = line.trim();
            line != "%% kanban:settings" && line != "%%" && !line.starts_with("```")
        })
        .collect();
    serde_json::from_str(&inner.join("\n"))
        .unwrap_or_else(|_| serde_json::json!({ PLUGIN_KEY: PLUGIN_VALUE }))
}

/// A fresh board's full file contents, in the plugin's format.
pub(crate) fn new_board_contents() -> String {
    format!(
        "---\n{PLUGIN_KEY}: {PLUGIN_VALUE}\n---\n\n\
         ## Backlog\n\n- [ ] First card\n\n\
         ## Doing\n\n\
         ## Done\n\n\
         %% kanban:settings\n```\n\
         {{\"kanban-plugin\":\"basic\",\"lane-width\":272,\"show-checkboxes\":true,\"hide-card-count\":false}}\n\
         ```\n%%\n"
    )
}

// ---------------------------------------------------------------------
// Card title metadata: dates and tags
// ---------------------------------------------------------------------

/// What a card title carries besides its words: `@{2026-12-24}` /
/// `@@{09:30}` (the plugin's date/time triggers), a Tasks-plugin
/// `📅 2026-12-24`, and `#tags`. Rendered as chips under the title;
/// the title itself is shown with the date tokens lifted out.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct CardMeta {
    pub(crate) display: String,
    pub(crate) dates: Vec<String>,
    pub(crate) tags: Vec<String>,
}

pub(crate) fn card_meta(title: &str) -> CardMeta {
    let mut display = String::with_capacity(title.len());
    let mut dates = Vec::new();
    let mut tags = Vec::new();
    let mut rest = title;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("@{").or_else(|| rest.strip_prefix("@@{"))
            && let Some(end) = after.find('}')
        {
            dates.push(after[..end].trim().to_string());
            rest = &after[end + 1..];
            continue;
        }
        if let Some(after) = rest.strip_prefix('\u{1f4c5}') {
            let after = after.trim_start();
            let date: String = after
                .chars()
                .take_while(|ch| ch.is_ascii_digit() || *ch == '-')
                .collect();
            if date.len() == 10 {
                dates.push(date.clone());
                rest = &after[date.len()..];
                continue;
            }
        }
        // Wikilinks display as their target (or alias).
        if let Some(after) = rest.strip_prefix("[[")
            && let Some(end) = after.find("]]")
        {
            let inner = &after[..end];
            let shown = inner.rsplit('|').next().unwrap_or(inner);
            display.push_str(shown);
            rest = &after[end + 2..];
            continue;
        }
        let mut chars = rest.chars();
        let ch = chars.next().unwrap_or(' ');
        if ch == '#'
            && (display.is_empty() || display.ends_with(char::is_whitespace))
            && chars
                .clone()
                .next()
                .is_some_and(|next| next.is_alphabetic())
        {
            let tag: String = chars
                .by_ref()
                .take_while(|next| next.is_alphanumeric() || matches!(next, '-' | '_' | '/'))
                .collect();
            // take_while consumed one char too many when it stopped
            // on a delimiter; recompute the remainder from lengths.
            let consumed = 1 + tag.len();
            tags.push(tag);
            rest = &rest[consumed..];
            continue;
        }
        display.push(ch);
        rest = chars.as_str();
    }
    CardMeta {
        display: display.split_whitespace().collect::<Vec<_>>().join(" "),
        dates,
        tags,
    }
}

/// True when a `YYYY-MM-DD` date token is before today.
fn date_overdue(token: &str) -> bool {
    let Some(date) = token.get(..10) else {
        return false;
    };
    match chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d") {
        Ok(date) => date < chrono::Local::now().date_naive(),
        Err(_) => false,
    }
}

// ---------------------------------------------------------------------
// Board state + app integration
// ---------------------------------------------------------------------

/// Which face of a kanban note is showing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KanbanMode {
    Board,
    Markdown,
}

/// What the single inline edit field is currently editing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edit {
    Card(u64),
    NewCard(usize),
    Lane(usize),
    NewLane,
}

/// One open board: the parsed body of `note`, the drag domain, and
/// the transient menu/edit state. The note's document stays the
/// source of truth — every edit here is written straight back into
/// it, and re-entering board view re-parses from it.
pub(crate) struct KanbanState {
    pub(crate) note: usize,
    board: Board,
    pub(crate) mode: KanbanMode,
    domain: Domain<usize, u64>,
    field: Entity<TextField>,
    edit: Option<Edit>,
    focus_field: Cell<bool>,
    lane_scrolls: Vec<ScrollHandle>,
    board_scroll: ScrollHandle,
    settings_open: bool,
    /// Card whose move menu is open (the drag fallback).
    move_menu: Option<u64>,
    /// Lane whose menu is open.
    lane_menu: Option<usize>,
    /// Card awaiting delete confirmation (second click deletes).
    confirm_delete: Option<u64>,
}

impl KanbanState {
    fn new(note: usize, body: &str, cx: &mut Context<NotesApp>) -> Self {
        let board = Board::parse(body);
        let lanes = board.lanes().len();
        Self {
            note,
            board,
            mode: KanbanMode::Board,
            domain: Domain::with_ghost(|id, _window, _cx| {
                drag::ghost_label(SharedString::from(format!("kanban-ghost-{id}")), "Card")
                    .into_any_element()
            }),
            field: cx.new(|cx| {
                TextField::new(cx)
                    .with_placeholder("Card title…  @{2026-12-24}  #tag")
                    .with_key_context(KANBAN_CONTEXT)
            }),
            edit: None,
            focus_field: Cell::new(false),
            lane_scrolls: (0..lanes).map(|_| ScrollHandle::new()).collect(),
            board_scroll: ScrollHandle::new(),
            settings_open: false,
            move_menu: None,
            lane_menu: None,
            confirm_delete: None,
        }
    }

    fn ensure_scrolls(&mut self) {
        let lanes = self.board.lanes().len();
        while self.lane_scrolls.len() < lanes {
            self.lane_scrolls.push(ScrollHandle::new());
        }
    }
}

impl NotesApp {
    /// Keep the board state in step with the active note: a kanban
    /// note opens as a board; leaving it (or it stopping being a
    /// board) drops the state. Called from navigation and startup.
    pub(crate) fn kanban_sync(&mut self, cx: &mut Context<Self>) {
        let Some(note) = self.active_note() else {
            self.kanban = None;
            return;
        };
        if self.kanban.as_ref().is_some_and(|state| state.note == note) {
            return;
        }
        self.kanban = None;
        self.kanban_open(note, cx);
    }

    /// Open `note` as a board when it is one. The editor's live text
    /// is committed first, so unsaved markdown edits are what parse.
    fn kanban_open(&mut self, note: usize, cx: &mut Context<Self>) {
        self.kanban_commit_note(note, cx);
        let Some((frontmatter, body)) = self.kanban_note_parts(note) else {
            return;
        };
        if is_kanban_frontmatter(frontmatter.as_deref()) {
            self.kanban = Some(KanbanState::new(note, &body, cx));
        }
    }

    /// True when the board face should paint instead of the editor.
    pub(crate) fn kanban_showing(&self) -> bool {
        self.kanban.as_ref().is_some_and(|state| {
            state.mode == KanbanMode::Board && Some(state.note) == self.active_note()
        })
    }

    /// True when the active note is a board (either face) — the
    /// editor-nav toggle shows only then.
    pub(crate) fn kanban_active(&self) -> bool {
        self.kanban
            .as_ref()
            .is_some_and(|state| Some(state.note) == self.active_note())
    }

    /// Toggle board/markdown for the active board. Entering the
    /// board re-parses from the document, so markdown edits made in
    /// the other face (or another pane) are what the board shows.
    pub(crate) fn kanban_toggle(&mut self, cx: &mut Context<Self>) {
        let Some(note) = self.active_note() else {
            return;
        };
        if !self.kanban_active() {
            self.kanban_open(note, cx);
            if self.kanban.is_none() {
                self.show_notice("This note is not a kanban board", cx);
            }
            cx.notify();
            return;
        }
        let to_board = self
            .kanban
            .as_ref()
            .is_some_and(|state| state.mode == KanbanMode::Markdown);
        if to_board {
            self.kanban_commit_note(note, cx);
            if let Some((_, body)) = self.kanban_note_parts(note)
                && let Some(state) = &mut self.kanban
            {
                state.board = Board::parse(&body);
                state.ensure_scrolls();
            }
        }
        if let Some(state) = &mut self.kanban {
            state.mode = if to_board {
                KanbanMode::Board
            } else {
                KanbanMode::Markdown
            };
            state.edit = None;
            state.move_menu = None;
            state.lane_menu = None;
            state.settings_open = false;
        }
        cx.notify();
    }

    /// "Create kanban board": a new note in the plugin's format,
    /// opened as a board.
    pub(crate) fn kanban_create_board(&mut self, cx: &mut Context<Self>) {
        match self.kanban_create_note(&new_board_contents(), cx) {
            Ok(note) => {
                self.kanban = None;
                self.kanban_open(note, cx);
                cx.notify();
            }
            Err(error) => self.show_notice(error, cx),
        }
    }

    /// Write the board back into its note's document. The document
    /// edit is what marks the note dirty and arms autosave — the
    /// same path typing takes.
    fn kanban_write(&mut self, cx: &mut Context<Self>) {
        let Some(state) = &mut self.kanban else {
            return;
        };
        state.ensure_scrolls();
        let note = state.note;
        let body = state.board.serialize();
        self.apply_task_source(note, &body, cx);
        cx.notify();
    }

    fn kanban_begin_edit(&mut self, edit: Edit, text: &str, cx: &mut Context<Self>) {
        let Some(state) = &mut self.kanban else {
            return;
        };
        state.edit = Some(edit);
        state.move_menu = None;
        state.lane_menu = None;
        state.confirm_delete = None;
        state.focus_field.set(true);
        let field = state.field.clone();
        let text = text.to_string();
        field.update(cx, |field, cx| {
            field.set_content(text, cx);
            let end = field.content().len();
            field.select(0..end, cx);
        });
        cx.notify();
    }

    pub(crate) fn kanban_commit_edit(&mut self, cx: &mut Context<Self>) {
        let Some(state) = &mut self.kanban else {
            return;
        };
        let Some(edit) = state.edit.take() else {
            return;
        };
        let text = state.field.read(cx).content().trim().to_string();
        if text.is_empty() {
            cx.notify();
            return;
        }
        let changed = match edit {
            Edit::Card(id) => state.board.edit_card(id, &text),
            Edit::NewCard(lane) => state.board.add_card(lane, &text).is_some(),
            Edit::Lane(lane) => state.board.rename_lane(lane, &text),
            Edit::NewLane => {
                state.board.add_lane(&text);
                true
            }
        };
        if changed {
            self.kanban_write(cx);
        } else {
            cx.notify();
        }
    }

    pub(crate) fn kanban_cancel_edit(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.kanban {
            state.edit = None;
            state.move_menu = None;
            state.lane_menu = None;
            state.confirm_delete = None;
        }
        cx.notify();
    }

    fn kanban_drop(&mut self, drop: &drag::Drop<usize, u64>, cx: &mut Context<Self>) {
        let Some(state) = &mut self.kanban else {
            return;
        };
        if state
            .board
            .move_card(drop.item, drop.region, drop.after, drop.before)
        {
            self.kanban_write(cx);
        }
    }
}

// ---------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------

fn chip(theme: &Theme, id: SharedString, label: String, active: bool) -> gpui::Stateful<gpui::Div> {
    let bg = if active {
        theme.accent
    } else {
        theme.surface_raised
    };
    let fg = if active {
        theme.on_accent
    } else {
        theme.text_muted
    };
    let hover = theme.element_hover;
    div()
        .id(id)
        .px(px(theme::layout::space_10()))
        .py(px(theme::layout::space_5()))
        .rounded(px(theme::corner::radius(6.0)))
        .text_size(crate::ui_tokens::TEXT_LABEL)
        .cursor_pointer()
        .flex_none()
        .bg(bg)
        .text_color(fg)
        .hover(move |style| style.bg(hover))
        .child(label)
}

fn small_button(theme: &Theme, id: SharedString, label: &str) -> gpui::Stateful<gpui::Div> {
    let hover = theme.element_hover;
    div()
        .id(id)
        .px(px(theme::layout::space_8()))
        .py(px(theme::layout::space_4()))
        .rounded(px(theme::corner::radius(5.0)))
        .text_size(crate::ui_tokens::TEXT_LABEL)
        .cursor_pointer()
        .flex_none()
        .text_color(theme.text_muted)
        .hover(move |style| style.bg(hover))
        .child(label.to_string())
}

/// Paint the board face: header (title, face toggle, add list,
/// settings), then the lanes side by side, each a drag region.
pub(crate) fn render(
    app: &NotesApp,
    theme: &Theme,
    window: &mut Window,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let Some(state) = &app.kanban else {
        return div().into_any_element();
    };
    if state.focus_field.replace(false) {
        let handle = state.field.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    }
    let board = &state.board;
    let lane_width = board.lane_width();
    let hide_count = board.hide_card_count();
    let show_checkboxes = board.show_checkboxes();
    let lanes = board.lanes();
    let title = app.kanban_note_title(state.note);

    let header_row = stack::row()
        .flex_none()
        .items_center()
        .gap(px(theme::layout::space_6()))
        .px(px(theme::layout::space_12()))
        .py(px(theme::layout::space_8()))
        .border_b_1()
        .border_color(theme.border_faint)
        .child(
            div()
                .text_size(crate::ui_tokens::TEXT_BODY)
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text)
                .child(title),
        )
        .child(chip(
            theme,
            "kanban-face-board".into(),
            "Board".to_string(),
            true,
        ))
        .child(
            chip(
                theme,
                "kanban-face-markdown".into(),
                "Markdown".to_string(),
                false,
            )
            .on_click(cx.listener(|this, _, _, cx| this.kanban_toggle(cx))),
        )
        .child(shell::spacer())
        .child(
            chip(
                theme,
                "kanban-add-list".into(),
                "+ Add list".to_string(),
                false,
            )
            .on_click(cx.listener(|this, _, _, cx| this.kanban_begin_edit(Edit::NewLane, "", cx))),
        )
        .child(
            chip(
                theme,
                "kanban-settings-toggle".into(),
                "Board settings".to_string(),
                state.settings_open,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(state) = &mut this.kanban {
                    state.settings_open = !state.settings_open;
                }
                cx.notify();
            })),
        );
    let mut header = stack::column()
        .flex_none()
        .gap(px(theme::layout::space_0()))
        .child(header_row);
    if state.settings_open {
        header = header.child(
            div()
                .px(px(theme::layout::space_12()))
                .py(px(theme::layout::space_6()))
                .border_b_1()
                .border_color(theme.border_faint)
                .child(settings_bar(app, theme, cx)),
        );
    }

    let mut lane_row = stack::row()
        .items_start()
        .gap(px(theme::layout::space_12()))
        .p(px(theme::layout::space_12()))
        .h_full();
    for (index, lane) in lanes.iter().enumerate() {
        lane_row = lane_row.child(render_lane(
            app,
            theme,
            state,
            index,
            lane,
            lane_width,
            hide_count,
            show_checkboxes,
            cx,
        ));
    }
    if matches!(state.edit, Some(Edit::NewLane)) {
        lane_row = lane_row.child(
            div()
                .w(px(lane_width))
                .flex_none()
                .rounded(px(theme::corner::radius(10.0)))
                .border_1()
                .border_color(theme.border_faint)
                .bg(theme.sidebar_bg())
                .p(px(theme::layout::space_10()))
                .child(edit_field(app, theme, "Add list", cx)),
        );
    }
    if lanes.is_empty() && !matches!(state.edit, Some(Edit::NewLane)) {
        lane_row = lane_row.child(shell::hint(
            theme,
            "No lists yet — “+ Add list” creates the first one.",
        ));
    }

    let body = scroll::pane("kanban-board-scroll", Axes::Horizontal)
        .flex_1()
        .min_h_0()
        .track_scroll(&state.board_scroll)
        .child(lane_row);

    shell::page(theme)
        .on_action(cx.listener(|this, _: &CommitKanbanEdit, _, cx| {
            this.kanban_commit_edit(cx)
        }))
        .on_action(cx.listener(|this, _: &CancelKanbanEdit, _, cx| {
            this.kanban_cancel_edit(cx)
        }))
        .child(header)
        .child(body)
        .child(
            div()
                .flex_none()
                .px(px(theme::layout::space_12()))
                .py(px(theme::layout::space_6()))
                .border_t_1()
                .border_color(theme.border_faint)
                .child(shell::text(
                    TextStyle::Callout,
                    theme.text_muted,
                    "Drag cards between lists · click a card to edit · Markdown face edits the same file",
                )),
        )
        .into_any_element()
}

/// The board-settings strip: lane width, card counts, checkboxes.
/// Every change writes through to the settings block immediately.
fn settings_bar(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let Some(state) = &app.kanban else {
        return div().into_any_element();
    };
    let width = state.board.lane_width();
    let hide = state.board.hide_card_count();
    let boxes = state.board.show_checkboxes();
    stack::row()
        .items_center()
        .gap(px(theme::layout::space_6()))
        .child(shell::text(
            TextStyle::Callout,
            theme.text_muted,
            format!("Lane width {width:.0}"),
        ))
        .child(
            small_button(theme, "kanban-width-narrow".into(), "−")
                .tooltip(|window, cx| Tooltip::text("Narrower lanes", window, cx))
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(state) = &mut this.kanban {
                        let width = state.board.lane_width() - 24.0;
                        state.board.set_lane_width(width);
                    }
                    this.kanban_write(cx);
                })),
        )
        .child(
            small_button(theme, "kanban-width-wide".into(), "+")
                .tooltip(|window, cx| Tooltip::text("Wider lanes", window, cx))
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(state) = &mut this.kanban {
                        let width = state.board.lane_width() + 24.0;
                        state.board.set_lane_width(width);
                    }
                    this.kanban_write(cx);
                })),
        )
        .child(
            chip(
                theme,
                "kanban-hide-counts".into(),
                if hide {
                    "Counts hidden".to_string()
                } else {
                    "Counts shown".to_string()
                },
                hide,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(state) = &mut this.kanban {
                    let hide = state.board.hide_card_count();
                    state.board.set_hide_card_count(!hide);
                }
                this.kanban_write(cx);
            })),
        )
        .child(
            chip(
                theme,
                "kanban-show-checkboxes".into(),
                if boxes {
                    "Checkboxes shown".to_string()
                } else {
                    "Checkboxes hidden".to_string()
                },
                boxes,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(state) = &mut this.kanban {
                    let boxes = state.board.show_checkboxes();
                    state.board.set_show_checkboxes(!boxes);
                }
                this.kanban_write(cx);
            })),
        )
        .into_any_element()
}

/// The inline edit field plus Save/Cancel, wherever it is mounted
/// (in a lane for a card, in the header area for a list).
fn edit_field(
    app: &NotesApp,
    theme: &Theme,
    save_label: &str,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let Some(state) = &app.kanban else {
        return div().into_any_element();
    };
    stack::column()
        .gap(px(theme::layout::space_6()))
        .child(state.field.clone())
        .child(
            stack::row()
                .gap(px(theme::layout::space_6()))
                .child(
                    chip(
                        theme,
                        "kanban-edit-save".into(),
                        save_label.to_string(),
                        true,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.kanban_commit_edit(cx))),
                )
                .child(
                    chip(
                        theme,
                        "kanban-edit-cancel".into(),
                        "Cancel".to_string(),
                        false,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.kanban_cancel_edit(cx))),
                ),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_lane(
    app: &NotesApp,
    theme: &Theme,
    state: &KanbanState,
    index: usize,
    lane: &Lane,
    lane_width: f32,
    hide_count: bool,
    show_checkboxes: bool,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let archive = lane.is_archive();
    let mut head = stack::row()
        .flex_none()
        .items_center()
        .gap(px(theme::layout::space_6()))
        .px(px(theme::layout::space_4()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(crate::ui_tokens::TEXT_BODY)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(if archive {
                    theme.text_muted
                } else {
                    theme.text
                })
                .child(lane.title.clone()),
        );
    if lane.is_complete() {
        head = head.child(meta_chip(theme, "Complete", true));
    }
    if !hide_count {
        head = head.child(
            div()
                .flex_none()
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_faint)
                .child(format!("{}", lane.card_count())),
        );
    }
    head = head.child(
        small_button(
            theme,
            SharedString::from(format!("kanban-lane-menu-{index}")),
            "···",
        )
        .tooltip(|window, cx| Tooltip::text("List actions", window, cx))
        .on_click(cx.listener(move |this, _, _, cx| {
            if let Some(state) = &mut this.kanban {
                state.lane_menu = if state.lane_menu == Some(index) {
                    None
                } else {
                    Some(index)
                };
                state.move_menu = None;
            }
            cx.notify();
        })),
    );

    let mut column = stack::column()
        .w(px(lane_width))
        .flex_none()
        .h_full()
        .min_h_0()
        .rounded(px(theme::corner::radius(10.0)))
        .border_1()
        .border_color(theme.border_faint)
        .bg(theme.sidebar_bg())
        .p(px(theme::layout::space_8()))
        .gap(px(theme::layout::space_8()))
        .child(head);
    if state.lane_menu == Some(index) {
        column = column.child(lane_menu(app, theme, index, lane, cx));
    }
    if state.edit == Some(Edit::Lane(index)) {
        column = column.child(edit_field(app, theme, "Rename list", cx));
    }

    // The drag region: the lane's cards, vertical. The host lays the
    // cards out; the domain measures the handles painted inside.
    let mut cards = stack::column()
        .gap(px(theme::layout::space_8()))
        .w_full()
        .min_h(px(theme::layout::HEIGHT_48));
    for card in lane.cards() {
        cards = cards.child(render_card(app, theme, state, card, show_checkboxes, cx));
    }
    if lane.card_count() == 0 {
        cards = cards.child(
            div()
                .px(px(theme::layout::space_4()))
                .py(px(theme::layout::space_10()))
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_faint)
                .child("No cards — drop one here"),
        );
    }
    let handle = cx.entity().downgrade();
    let scroll_handle = state.lane_scrolls.get(index).cloned().unwrap_or_default();
    let region = state
        .domain
        .region(
            SharedString::from(format!("kanban-lane-{index}")),
            index,
            Axis::Vertical,
            div()
                .id(SharedString::from(format!("kanban-lane-scroll-{index}")))
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&scroll_handle)
                .child(cards),
        )
        .track_scroll(scroll_handle)
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .flex_col()
        .on_drop(move |drop: &drag::Drop<usize, u64>, _window, cx| {
            let drop = drop.clone();
            handle
                .update(cx, |this, cx| this.kanban_drop(&drop, cx))
                .ok();
        });
    column = column.child(region);

    if state.edit == Some(Edit::NewCard(index)) {
        column = column.child(edit_field(app, theme, "Add card", cx));
    } else {
        column = column.child(
            small_button(
                theme,
                SharedString::from(format!("kanban-add-card-{index}")),
                "+ Add a card",
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.kanban_begin_edit(Edit::NewCard(index), "", cx)
            })),
        );
    }
    column.into_any_element()
}

fn lane_menu(
    _app: &NotesApp,
    theme: &Theme,
    index: usize,
    lane: &Lane,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let title = lane.title.clone();
    stack::column()
        .gap(px(theme::layout::space_2()))
        .rounded(px(theme::corner::radius(8.0)))
        .border_1()
        .border_color(theme.border_faint)
        .bg(theme.surface_raised)
        .p(px(theme::layout::space_6()))
        .child(
            small_button(
                theme,
                SharedString::from(format!("kanban-lane-rename-{index}")),
                "Rename list",
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.kanban_begin_edit(Edit::Lane(index), &title, cx)
            })),
        )
        .child(
            small_button(
                theme,
                SharedString::from(format!("kanban-lane-archive-{index}")),
                if lane.is_archive() {
                    "Archive all cards (clear)"
                } else {
                    "Archive list"
                },
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(state) = &mut this.kanban {
                    state.board.archive_lane(index);
                    state.lane_menu = None;
                }
                this.kanban_write(cx);
            })),
        )
        .into_any_element()
}

fn meta_chip(theme: &Theme, label: &str, accent: bool) -> AnyElement {
    div()
        .flex_none()
        .px(px(theme::layout::space_7()))
        .py(px(theme::layout::space_2()))
        .rounded(px(theme::corner::radius(999.0)))
        .text_size(crate::ui_tokens::TEXT_CAPTION_PLUS)
        .bg(if accent {
            theme.accent
        } else {
            theme.element_hover
        })
        .text_color(if accent {
            theme.on_accent
        } else {
            theme.text_muted
        })
        .child(label.to_string())
        .into_any_element()
}

fn render_card(
    app: &NotesApp,
    theme: &Theme,
    state: &KanbanState,
    card: &Card,
    show_checkboxes: bool,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let id = card.id;
    if state.edit == Some(Edit::Card(id)) {
        return div()
            .w_full()
            .rounded(px(theme::corner::radius(8.0)))
            .border_1()
            .border_color(theme.accent)
            .bg(theme.surface_raised)
            .p(px(theme::layout::space_8()))
            .child(edit_field(app, theme, "Save card", cx))
            .into_any_element();
    }
    let meta = card_meta(&card.title());
    let checked = card.checked();
    let mut title_row = stack::row().items_start().gap(px(theme::layout::space_7()));
    if show_checkboxes {
        let mark = if checked { "✓" } else { "" };
        title_row = title_row.child(
            div()
                .id(SharedString::from(format!("kanban-card-check-{id}")))
                .flex_none()
                .w(px(theme::layout::WIDTH_16))
                .h(px(theme::layout::HEIGHT_16))
                .mt(px(theme::layout::space_1()))
                .rounded(px(theme::corner::radius(4.0)))
                .border_1()
                .border_color(if checked {
                    theme.accent
                } else {
                    theme.border_strong
                })
                .bg(if checked {
                    theme.accent
                } else {
                    theme.surface_raised
                })
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.on_accent)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .child(mark)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(state) = &mut this.kanban {
                            state.board.toggle_card(id);
                        }
                        this.kanban_write(cx);
                    }),
                ),
        );
    }
    title_row = title_row.child(
        div()
            .flex_1()
            .min_w_0()
            .text_size(crate::ui_tokens::TEXT_BODY)
            .line_height(px(theme::layout::TEXT_18))
            .text_color(if checked {
                theme.text_muted
            } else {
                theme.text
            })
            .child(if meta.display.is_empty() {
                card.title()
            } else {
                meta.display.clone()
            }),
    );

    let mut body = stack::column()
        .gap(px(theme::layout::space_6()))
        .child(title_row);
    for line in card.detail_lines() {
        body = body.child(
            div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .line_height(px(theme::layout::TEXT_16))
                .text_color(theme.text_muted)
                .child(line),
        );
    }
    if !meta.dates.is_empty() || !meta.tags.is_empty() {
        let mut chips = stack::row().gap(px(theme::layout::space_5())).flex_wrap();
        for date in &meta.dates {
            chips = chips.child(meta_chip(
                theme,
                &format!("\u{1f4c5} {date}"),
                date_overdue(date) && !checked,
            ));
        }
        for tag in &meta.tags {
            chips = chips.child(meta_chip(theme, &format!("#{tag}"), false));
        }
        body = body.child(chips);
    }
    // Card actions: edit / move menu / archive / delete. Small and
    // always visible — a board you cannot operate without discovering
    // hover states is a board that looks broken in a screenshot.
    let confirming = state.confirm_delete == Some(id);
    body = body.child(
        stack::row()
            .gap(px(theme::layout::space_2()))
            .child(
                small_button(
                    theme,
                    SharedString::from(format!("kanban-card-edit-{id}")),
                    "Edit",
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let title = this
                            .kanban
                            .as_ref()
                            .and_then(|state| state.board.find_card(id))
                            .map(|(_, card)| card.title())
                            .unwrap_or_default();
                        this.kanban_begin_edit(Edit::Card(id), &title, cx);
                    }),
                ),
            )
            .child(
                small_button(
                    theme,
                    SharedString::from(format!("kanban-card-move-{id}")),
                    "Move to…",
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(state) = &mut this.kanban {
                            state.move_menu = if state.move_menu == Some(id) {
                                None
                            } else {
                                Some(id)
                            };
                            state.lane_menu = None;
                        }
                        cx.notify();
                    }),
                ),
            )
            .child(
                small_button(
                    theme,
                    SharedString::from(format!("kanban-card-archive-{id}")),
                    "Archive",
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(state) = &mut this.kanban {
                            state.board.archive_card(id);
                            state.move_menu = None;
                        }
                        this.kanban_write(cx);
                    }),
                ),
            )
            .child(
                small_button(
                    theme,
                    SharedString::from(format!("kanban-card-delete-{id}")),
                    if confirming { "Delete?" } else { "Delete" },
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let confirmed = this
                            .kanban
                            .as_ref()
                            .is_some_and(|state| state.confirm_delete == Some(id));
                        if confirmed {
                            if let Some(state) = &mut this.kanban {
                                state.board.delete_card(id);
                                state.confirm_delete = None;
                                state.move_menu = None;
                            }
                            this.kanban_write(cx);
                        } else {
                            if let Some(state) = &mut this.kanban {
                                state.confirm_delete = Some(id);
                            }
                            cx.notify();
                        }
                    }),
                ),
            ),
    );
    if state.move_menu == Some(id) {
        body = body.child(move_menu(app, theme, state, id, cx));
    }

    let element = div()
        .id(SharedString::from(format!("kanban-card-{id}")))
        .w_full()
        .rounded(px(theme::corner::radius(8.0)))
        .border_1()
        .border_color(theme.border_faint)
        .bg(theme.surface_raised)
        .p(px(theme::layout::space_9()))
        .cursor_pointer()
        .child(body);
    // The whole card is the drag handle; the buttons above stop
    // mouse-down propagation so their presses do not start a drag.
    state.domain.handle(id, element).into_any_element()
}

/// The move fallback: one row per lane. Same `move_card` the drag
/// drop calls, landing at the lane's end.
fn move_menu(
    _app: &NotesApp,
    theme: &Theme,
    state: &KanbanState,
    card_id: u64,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let current = state.board.find_card(card_id).map(|(lane, _)| lane);
    let mut menu = stack::column()
        .gap(px(theme::layout::space_2()))
        .rounded(px(theme::corner::radius(8.0)))
        .border_1()
        .border_color(theme.border_faint)
        .bg(theme.sidebar_bg())
        .p(px(theme::layout::space_6()))
        .child(shell::text(
            TextStyle::Callout,
            theme.text_faint,
            "Move to list",
        ));
    for (index, lane) in state.board.lanes().into_iter().enumerate() {
        if Some(index) == current {
            continue;
        }
        let label = lane.title.clone();
        menu = menu.child(
            small_button(
                theme,
                SharedString::from(format!("kanban-move-{card_id}-to-{index}")),
                &label,
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if let Some(state) = &mut this.kanban {
                        state.board.move_card(card_id, index, None, None);
                        state.move_menu = None;
                    }
                    this.kanban_write(cx);
                }),
            ),
        );
    }
    menu.into_any_element()
}

/// The editor-nav toggle icon for a board note (board ⇄ markdown).
pub(crate) fn nav_toggle(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let showing = app.kanban_showing();
    shell::icon(
        theme,
        app.painter(),
        "tab-kanban",
        glyph::LayoutGrid,
        showing,
    )
    .id("tab-kanban")
    .tooltip(move |window: &mut Window, cx| {
        Tooltip::text(
            if showing {
                "View as markdown"
            } else {
                "View as kanban board"
            },
            window,
            cx,
        )
    })
    .on_click(cx.listener(|this, _, _, cx| this.kanban_toggle(cx)))
    .into_any_element()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// A board as the Obsidian plugin writes it: frontmatter is the
    /// app's, this is the body — preamble, complete lane, archived
    /// cards, unknown settings keys, prose between cards.
    const OBSIDIAN: &str = "\n## Backlog\n\n- [ ] Write the spec @{2026-12-24} #work\n- [ ] Plain card without a date\n  - [ ] a sub-item that stays with its card\n- [x] Already done\n\nSome prose the plugin ignores.\n\n## Doing\n\n- [/] In progress @@{09:30}\n\n## Done\n\n**Complete**\n\n- [x] Shipped #release\n\n## Archive\n\n***\n\n- [x] Old card\n\n%% kanban:settings\n```\n{\"kanban-plugin\":\"basic\",\"lane-width\":300,\"hide-card-count\":true,\"tag-colors\":[{\"tagKey\":\"#work\",\"color\":\"#ffffff\",\"backgroundColor\":\"#000000\"}],\"future-key\":{\"nested\":[1,2]}}\n```\n%%\n";

    #[test]
    fn untouched_board_round_trips_byte_for_byte() {
        let board = Board::parse(OBSIDIAN);
        assert_eq!(board.serialize(), OBSIDIAN);
        // And again through a second parse (ids differ, bytes do not).
        assert_eq!(Board::parse(&board.serialize()).serialize(), OBSIDIAN);
    }

    #[test]
    fn round_trip_edge_cases() {
        for body in [
            "",
            "\n",
            "## Only\n",
            "## Only\n\n- [ ] a",
            "preamble\n\n## A\n- [ ] x\n\ntrailing prose\n",
            "## A\r\n\r\n- [ ] x\r\n",
            "## A\n- no checkbox card\n* [ ] star bullet\n+ [+] plus bullet\n",
            "## A\n\n%% kanban:settings\n```\nnot json\n```\n%%\n",
            "## A\n- [ ] x\n\n%% kanban:settings\n```\n{\"kanban-plugin\":\"basic\"}\n```\n",
        ] {
            assert_eq!(Board::parse(body).serialize(), body, "body: {body:?}");
        }
    }

    #[test]
    fn detects_only_basic_kanban_frontmatter() {
        assert!(is_kanban_frontmatter(Some(
            "---\nkanban-plugin: basic\n---\n"
        )));
        assert!(is_kanban_frontmatter(Some(
            "---\ntitle: Board\nkanban-plugin: \"basic\"\ntags: [x]\n---\n"
        )));
        assert!(!is_kanban_frontmatter(Some("---\ntitle: Note\n---\n")));
        assert!(!is_kanban_frontmatter(Some(
            "---\nkanban-plugin: table\n---\n"
        )));
        assert!(!is_kanban_frontmatter(None));
    }

    #[test]
    fn parses_lanes_cards_and_settings() {
        let board = Board::parse(OBSIDIAN);
        let lanes = board.lanes();
        assert_eq!(lanes.len(), 4);
        assert_eq!(lanes[0].title, "Backlog");
        assert_eq!(lanes[0].card_count(), 3);
        assert_eq!(lanes[1].card_count(), 1);
        assert!(lanes[2].is_complete());
        assert!(lanes[3].is_archive());
        assert_eq!(board.lane_width(), 300.0);
        assert!(board.hide_card_count());
        assert!(board.show_checkboxes());
        let first = lanes[0].cards().next().unwrap();
        assert_eq!(first.title(), "Write the spec @{2026-12-24} #work");
        assert!(!first.checked());
        // The sub-item rides with its card, not as its own card.
        let second = lanes[0].cards().nth(1).unwrap();
        assert_eq!(
            second.detail_lines(),
            vec!["- [ ] a sub-item that stays with its card"]
        );
    }

    #[test]
    fn new_board_is_a_valid_board() {
        let contents = new_board_contents();
        let (frontmatter, body) = crate::frontmatter::split(&contents);
        assert!(is_kanban_frontmatter(frontmatter.as_deref()));
        let board = Board::parse(&body);
        assert_eq!(board.lanes().len(), 3);
        assert_eq!(board.serialize(), body);
    }

    #[test]
    fn move_card_between_and_within_lanes() {
        let mut board = Board::parse(OBSIDIAN);
        let spec = board.lanes()[0].cards().next().unwrap().id;
        let doing_card = board.lanes()[1].cards().next().unwrap().id;
        // Between lanes, before the Doing card.
        assert!(board.move_card(spec, 1, None, Some(doing_card)));
        let doing: Vec<String> = board.lanes()[1].cards().map(|card| card.title()).collect();
        assert_eq!(doing[0], "Write the spec @{2026-12-24} #work");
        assert_eq!(board.lanes()[0].card_count(), 2);
        // Within a lane: move it after the other card.
        assert!(board.move_card(spec, 1, Some(doing_card), None));
        let doing: Vec<String> = board.lanes()[1].cards().map(|card| card.title()).collect();
        assert_eq!(doing[1], "Write the spec @{2026-12-24} #work");
        // Untouched lanes/settings are byte-identical still.
        let out = board.serialize();
        assert!(out.contains("\"future-key\":{\"nested\":[1,2]}"));
        assert!(out.contains("Some prose the plugin ignores."));
        assert!(out.contains("***\n\n- [x] Old card"));
    }

    #[test]
    fn complete_lane_checks_and_unchecks() {
        let mut board = Board::parse(OBSIDIAN);
        let spec = board.lanes()[0].cards().next().unwrap().id;
        assert!(board.move_card(spec, 2, None, None));
        assert!(board.find_card(spec).unwrap().1.checked());
        assert!(board.serialize().contains("- [x] Write the spec"));
        assert!(board.move_card(spec, 0, None, None));
        assert!(!board.find_card(spec).unwrap().1.checked());
    }

    #[test]
    fn card_crud_and_checkbox_toggle() {
        let mut board = Board::parse(OBSIDIAN);
        let id = board.add_card(1, "New card #fresh").unwrap();
        assert!(
            board
                .serialize()
                .contains("## Doing\n\n- [/] In progress @@{09:30}\n- [ ] New card #fresh")
        );
        assert!(board.edit_card(id, "Renamed @{2027-01-01}"));
        assert!(board.serialize().contains("- [ ] Renamed @{2027-01-01}"));
        assert!(board.toggle_card(id));
        assert!(board.serialize().contains("- [x] Renamed"));
        assert!(board.toggle_card(id));
        assert!(board.serialize().contains("- [ ] Renamed"));
        assert!(board.delete_card(id));
        assert!(!board.serialize().contains("Renamed"));
        // Back to the original bytes.
        assert_eq!(board.serialize(), OBSIDIAN);
    }

    #[test]
    fn lane_add_rename_archive() {
        let mut board = Board::parse(OBSIDIAN);
        board.add_lane("Review");
        let out = board.serialize();
        // New lane lands before the settings block.
        assert!(out.find("## Review").unwrap() < out.find("%% kanban:settings").unwrap());
        let review = board.lanes().len() - 1;
        assert!(board.rename_lane(review, "In review"));
        assert!(board.serialize().contains("## In review"));
        // Archive the Doing list: its card lands in Archive, checked,
        // and the list is gone.
        assert!(board.archive_lane(1));
        let titles: Vec<&str> = board
            .lanes()
            .iter()
            .map(|lane| lane.title.as_str())
            .collect();
        assert!(!titles.contains(&"Doing"));
        let archive = board
            .lanes()
            .into_iter()
            .find(|lane| lane.is_archive())
            .unwrap();
        assert!(
            archive
                .cards()
                .any(|card| card.title().starts_with("In progress") && card.checked())
        );
    }

    #[test]
    fn archive_card_creates_archive_lane() {
        let mut board = Board::parse("## A\n\n- [ ] x\n");
        let id = board.lanes()[0].cards().next().unwrap().id;
        assert!(board.archive_card(id));
        assert_eq!(board.lanes().len(), 2);
        assert!(board.lanes()[1].is_archive());
        assert!(board.serialize().contains("## Archive\n\n- [x] x"));
    }

    #[test]
    fn settings_edits_preserve_unknown_keys() {
        let mut board = Board::parse(OBSIDIAN);
        board.set_lane_width(320.0);
        board.set_hide_card_count(false);
        let out = board.serialize();
        assert!(out.contains("\"lane-width\":320"), "{out}");
        assert!(out.contains("\"hide-card-count\":false"), "{out}");
        assert!(out.contains("\"future-key\""), "{out}");
        assert!(out.contains("\"tag-colors\""), "{out}");
        // Re-parsing the regenerated block reads the same settings.
        let reread = Board::parse(&out);
        assert_eq!(reread.lane_width(), 320.0);
        assert!(!reread.hide_card_count());
    }

    #[test]
    fn settings_block_created_when_missing() {
        let mut board = Board::parse("## A\n\n- [ ] x\n");
        board.set_hide_card_count(true);
        let out = board.serialize();
        assert!(out.contains("%% kanban:settings"), "{out}");
        assert!(Board::parse(&out).hide_card_count());
        assert_eq!(Board::parse(&out).serialize(), out);
    }

    #[test]
    fn card_meta_extracts_dates_tags_links() {
        let meta =
            card_meta("Ship [[Roadmap|the roadmap]] @{2026-12-24} @@{09:30} #work/release #urgent");
        assert_eq!(meta.display, "Ship the roadmap");
        assert_eq!(meta.dates, vec!["2026-12-24", "09:30"]);
        assert_eq!(meta.tags, vec!["work/release", "urgent"]);
        let meta = card_meta("C# notes and a #tag");
        assert_eq!(meta.display, "C# notes and a");
        assert_eq!(meta.tags, vec!["tag"]);
        let meta = card_meta("Due \u{1f4c5} 2026-12-24 soon");
        assert_eq!(meta.dates, vec!["2026-12-24"]);
        assert_eq!(meta.display, "Due soon");
    }
}
