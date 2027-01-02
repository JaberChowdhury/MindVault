//! Tasks: the Obsidian Tasks plugin's format, built in.
//!
//! A task is a checkbox line carrying emoji metadata —
//! `- [ ] Ship it ⏫ #work 📅 2026-12-24 🔁 every week` — and a
//! ` ```tasks ` fence is a live query over every task in the vault:
//!
//! ```text
//! not done
//! due before tomorrow
//! path includes Projects
//! tag includes #work
//! sort by due
//! limit 20
//! ```
//!
//! The pure half ([`parse_line`], [`collect`], [`parse_query`],
//! [`run_query`], [`toggle_line`], [`stamp_toggles`]) knows nothing
//! about GPUI and is unit-tested. The impure half is the fence
//! renderer installed through `markdown::AppExt::set_block_renderer`
//! (the one block-renderer slot: a second fence language would chain
//! through here), the create/edit dialog (Bezel's `ui::date::Calendar`
//! picker), and the `NotesApp` methods both drive.
//!
//! Rows come from the vault index (every note on disk) with live
//! buffers overriding it, so an unsaved checkbox flip is reflected
//! before the save lands. Results are cached against the index
//! revision plus a hash of the open buffers: painting happens every
//! frame and scanning the vault per frame is not a price worth paying.
//!
//! Completing a task — in its note, or from a query row's checkbox —
//! stamps `✅ <today>`; un-completing removes it. A recurring task
//! additionally spawns its next occurrence above the completed line,
//! the way the plugin does it.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use chrono::{Datelike, Months, NaiveDate};
use gpui::{
    AnyElement, App, Context, CursorStyle, Entity, Global, MouseButton, WeakEntity, Window, div,
    prelude::*, px,
};
use theme::Theme;
use ui::input::TextField;
use ui::stack;

use crate::app::NotesApp;

// The plugin's emoji vocabulary. Written as escapes so the source
// survives any editor's idea of how these glyphs compose.
pub(crate) const DUE: &str = "\u{1f4c5}"; // 📅
pub(crate) const SCHEDULED: &str = "\u{23f3}"; // ⏳
pub(crate) const START: &str = "\u{1f6eb}"; // 🛫
pub(crate) const DONE_ON: &str = "\u{2705}"; // ✅
pub(crate) const CANCELLED_ON: &str = "\u{274c}"; // ❌
pub(crate) const CREATED: &str = "\u{2795}"; // ➕
pub(crate) const RECURRING: &str = "\u{1f501}"; // 🔁

/// A task's checkbox state. The plugin lets users define more; the
/// four with semantics here are todo / done / cancelled / in-progress,
/// anything else is carried through untouched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Todo,
    Done,
    Cancelled,
    InProgress,
    Other(char),
}

impl Status {
    pub(crate) fn from_char(c: char) -> Self {
        match c {
            ' ' => Self::Todo,
            'x' | 'X' => Self::Done,
            '-' => Self::Cancelled,
            '/' => Self::InProgress,
            other => Self::Other(other),
        }
    }

    pub(crate) fn to_char(self) -> char {
        match self {
            Self::Todo => ' ',
            Self::Done => 'x',
            Self::Cancelled => '-',
            Self::InProgress => '/',
            Self::Other(c) => c,
        }
    }

    pub(crate) fn is_done(self) -> bool {
        self == Self::Done
    }

    /// Open work: what `not done` means. Cancelled is closed, like done.
    pub(crate) fn is_open(self) -> bool {
        matches!(self, Self::Todo | Self::InProgress | Self::Other(_))
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Todo => "Todo",
            Self::Done => "Done",
            Self::Cancelled => "Cancelled",
            Self::InProgress => "In progress",
            Self::Other(_) => "Other",
        }
    }
}

/// The plugin's six priorities, highest first. `None` is the absence
/// of an emoji, and sorts between medium and low, as the plugin does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Priority {
    Highest,
    High,
    Medium,
    #[default]
    None,
    Low,
    Lowest,
}

impl Priority {
    /// Sort rank: lower is more urgent.
    pub(crate) fn rank(self) -> u8 {
        match self {
            Self::Highest => 0,
            Self::High => 1,
            Self::Medium => 2,
            Self::None => 3,
            Self::Low => 4,
            Self::Lowest => 5,
        }
    }

    pub(crate) fn emoji(self) -> Option<&'static str> {
        match self {
            Self::Highest => Some("\u{1f53a}"), // 🔺
            Self::High => Some("\u{23eb}"),     // ⏫
            Self::Medium => Some("\u{1f53c}"),  // 🔼
            Self::None => None,
            Self::Low => Some("\u{1f53d}"),   // 🔽
            Self::Lowest => Some("\u{23ec}"), // ⏬
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Highest => "Highest",
            Self::High => "High",
            Self::Medium => "Medium",
            Self::None => "None",
            Self::Low => "Low",
            Self::Lowest => "Lowest",
        }
    }

    pub(crate) fn from_label(label: &str) -> Option<Self> {
        match label.trim().to_ascii_lowercase().as_str() {
            "highest" => Some(Self::Highest),
            "high" => Some(Self::High),
            "medium" => Some(Self::Medium),
            "none" | "normal" => Some(Self::None),
            "low" => Some(Self::Low),
            "lowest" => Some(Self::Lowest),
            _ => None,
        }
    }

    /// The dialog's cycle: none → high → medium → low → highest →
    /// lowest → none (the common three first).
    pub(crate) fn next(self) -> Self {
        match self {
            Self::None => Self::High,
            Self::High => Self::Medium,
            Self::Medium => Self::Low,
            Self::Low => Self::Highest,
            Self::Highest => Self::Lowest,
            Self::Lowest => Self::None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unit {
    Day,
    Week,
    Month,
    Year,
}

/// A parsed `🔁 every …` rule. Basic by design: `every day|week|
/// month|year`, `every N units`, an optional weekday (`every week on
/// Monday`), and the `when done` suffix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Recurrence {
    pub(crate) every: u32,
    pub(crate) unit: Unit,
    /// 0 = Monday … 6 = Sunday (`chrono`'s `num_days_from_monday`).
    pub(crate) weekday: Option<u32>,
    pub(crate) when_done: bool,
    /// The rule as written, for round-tripping through the dialog.
    pub(crate) raw: String,
}

impl Recurrence {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let raw = text.trim().to_string();
        let lower = raw.to_ascii_lowercase();
        let mut rest = lower.strip_prefix("every")?.trim_start();
        let when_done = rest.ends_with("when done");
        if when_done {
            rest = rest[..rest.len() - "when done".len()].trim_end();
        }
        let mut words = rest.split_whitespace();
        let first = words.next()?;
        let (every, unit_word) = match first.parse::<u32>() {
            Ok(n) if n > 0 => (n, words.next()?),
            _ => (1, first),
        };
        let unit = match unit_word {
            "day" | "days" => Unit::Day,
            "week" | "weeks" => Unit::Week,
            "month" | "months" => Unit::Month,
            "year" | "years" => Unit::Year,
            _ => return None,
        };
        let mut weekday = None;
        let tail: Vec<&str> = words.collect();
        if tail.first() == Some(&"on") {
            weekday = tail.get(1).and_then(|day| weekday_number(day));
        }
        Some(Self {
            every,
            unit,
            weekday,
            when_done,
            raw,
        })
    }

    /// The next occurrence after `base` (the due date, or the
    /// completion date for a `when done` rule).
    pub(crate) fn next_after(&self, base: NaiveDate) -> Option<NaiveDate> {
        let n = i64::from(self.every);
        match self.unit {
            Unit::Day => base.checked_add_days(chrono::Days::new(self.every.into())),
            Unit::Week => {
                let stepped = base.checked_add_days(chrono::Days::new((7 * n) as u64))?;
                match self.weekday {
                    // Land on the named weekday in the target week:
                    // step whole weeks, then walk to the weekday,
                    // never backwards past the base.
                    Some(wanted) => {
                        let mut date =
                            base.checked_add_days(chrono::Days::new((7 * (n - 1)) as u64))?;
                        loop {
                            date = date.checked_add_days(chrono::Days::new(1))?;
                            if date.weekday().num_days_from_monday() == wanted {
                                return Some(date);
                            }
                        }
                    }
                    None => Some(stepped),
                }
            }
            Unit::Month => base.checked_add_months(Months::new(self.every)),
            Unit::Year => base.checked_add_months(Months::new(self.every * 12)),
        }
    }
}

fn weekday_number(day: &str) -> Option<u32> {
    match day {
        "monday" | "mon" => Some(0),
        "tuesday" | "tue" | "tues" => Some(1),
        "wednesday" | "wed" => Some(2),
        "thursday" | "thu" | "thur" | "thurs" => Some(3),
        "friday" | "fri" => Some(4),
        "saturday" | "sat" => Some(5),
        "sunday" | "sun" => Some(6),
        _ => None,
    }
}

/// One task, with where it lives. `line` is 0-based within the note
/// body (frontmatter already split off, as the index stores it).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Task {
    pub(crate) status: Status,
    /// The description with emoji metadata and tags stripped.
    pub(crate) description: String,
    pub(crate) raw_line: String,
    pub(crate) indent: String,
    pub(crate) line: usize,
    pub(crate) path: Option<PathBuf>,
    /// Vault-relative path with `/` separators (`Projects/Plan.md`),
    /// or the title for a note with no file yet. What `path includes`
    /// matches against.
    pub(crate) relative: String,
    pub(crate) title: String,
    pub(crate) due: Option<NaiveDate>,
    pub(crate) scheduled: Option<NaiveDate>,
    pub(crate) start: Option<NaiveDate>,
    pub(crate) done_date: Option<NaiveDate>,
    pub(crate) cancelled_date: Option<NaiveDate>,
    pub(crate) created: Option<NaiveDate>,
    pub(crate) priority: Priority,
    pub(crate) recurrence: Option<Recurrence>,
    /// `#tags` without the `#`, as written.
    pub(crate) tags: Vec<String>,
}

impl Task {
    pub(crate) fn date(&self, field: DateField) -> Option<NaiveDate> {
        match field {
            DateField::Due => self.due,
            DateField::Scheduled => self.scheduled,
            DateField::Start => self.start,
            DateField::Done => self.done_date,
            DateField::Cancelled => self.cancelled_date,
            DateField::Created => self.created,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DateField {
    Due,
    Scheduled,
    Start,
    Done,
    Cancelled,
    Created,
}

/// The shape of a checkbox line, before metadata is read out of it.
pub(crate) struct ParsedLine<'a> {
    pub(crate) indent: &'a str,
    pub(crate) status: Status,
    /// Byte index of the status character inside the line.
    pub(crate) status_at: usize,
    /// Everything after `] `.
    pub(crate) rest: &'a str,
}

/// Is this line a task? `- [ ] …`, `* [x] …`, `1. [/] …`, also inside
/// a blockquote (`> - [ ] …`). The checkbox must hold exactly one
/// character, as in Obsidian.
pub(crate) fn parse_line(line: &str) -> Option<ParsedLine<'_>> {
    let mut rest = line;
    // Blockquote markers: `> `, possibly nested.
    loop {
        let trimmed = rest.trim_start_matches([' ', '\t']);
        match trimmed.strip_prefix('>') {
            Some(after) => rest = after.strip_prefix(' ').unwrap_or(after),
            None => break,
        }
    }
    let indent_len = rest.len() - rest.trim_start_matches([' ', '\t']).len();
    let indent = &rest[..indent_len];
    let body = &rest[indent_len..];
    // Bullet `-`/`*`/`+`, or an ordered marker `1.` / `1)`.
    let after_marker = if let Some(after) = body
        .strip_prefix("- ")
        .or_else(|| body.strip_prefix("* "))
        .or_else(|| body.strip_prefix("+ "))
    {
        after
    } else {
        let digits = body.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        let after = &body[digits..];
        after
            .strip_prefix(". ")
            .or_else(|| after.strip_prefix(") "))?
    };
    let mut chars = after_marker.char_indices();
    if chars.next()?.1 != '[' {
        return None;
    }
    let (status_at_in_marker, status_char) = chars.next()?;
    let (close_at, close) = chars.next()?;
    if close != ']' {
        return None;
    }
    let after_close = &after_marker[close_at + 1..];
    // `] ` then text, or a bare `- [ ]` at end of line.
    let text = if after_close.is_empty() {
        after_close
    } else {
        after_close.strip_prefix(' ')?
    };
    Some(ParsedLine {
        indent,
        status: Status::from_char(status_char),
        status_at: line.len() - after_marker.len() + status_at_in_marker,
        rest: text,
    })
}

const DATE_MARKERS: [(&str, DateField); 6] = [
    (DUE, DateField::Due),
    (SCHEDULED, DateField::Scheduled),
    (START, DateField::Start),
    (DONE_ON, DateField::Done),
    (CANCELLED_ON, DateField::Cancelled),
    (CREATED, DateField::Created),
];

/// Every emoji that starts a metadata token, for bounding a
/// recurrence rule's text.
fn marker_at(text: &str) -> Option<usize> {
    DATE_MARKERS
        .iter()
        .map(|(emoji, _)| *emoji)
        .chain([
            RECURRING,
            "\u{1f53a}",
            "\u{23eb}",
            "\u{1f53c}",
            "\u{1f53d}",
            "\u{23ec}",
            "\u{1f194}", // 🆔 id
            "\u{26d4}",  // ⛔ depends on
            "\u{1f3c1}", // 🏁 on completion
        ])
        .filter_map(|emoji| text.find(emoji))
        .min()
}

/// Parse `YYYY-MM-DD` at the start of `text`; returns the date and
/// how many bytes it took.
fn parse_iso_date(text: &str) -> Option<(NaiveDate, usize)> {
    let bytes = text.as_bytes();
    if bytes.len() < 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !bytes[..4].iter().all(u8::is_ascii_digit)
        || !bytes[5..7].iter().all(u8::is_ascii_digit)
        || !bytes[8..10].iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    let date = NaiveDate::parse_from_str(&text[..10], "%Y-%m-%d").ok()?;
    Some((date, 10))
}

/// Read the metadata out of a task line's text. Returns the task
/// fields; the caller supplies identity (path/line/title).
fn parse_rest(
    rest: &str,
) -> (
    String,
    [Option<NaiveDate>; 6],
    Priority,
    Option<Recurrence>,
    Vec<String>,
) {
    let mut dates: [Option<NaiveDate>; 6] = [None; 6];
    let mut priority = Priority::None;
    let mut recurrence = None;
    let mut tags: Vec<String> = Vec::new();
    // Spans of `rest` that are metadata, removed from the description.
    let mut cut: Vec<(usize, usize)> = Vec::new();

    let mut at = 0;
    while at < rest.len() {
        let tail = &rest[at..];
        let mut consumed = None;
        for (emoji, field) in DATE_MARKERS {
            if let Some(after) = strip_emoji(tail, emoji) {
                let after = after.trim_start_matches(' ');
                if let Some((date, len)) = parse_iso_date(after) {
                    dates[field as usize] = Some(date);
                    consumed = Some(rest.len() - after.len() + len - at);
                }
                break;
            }
        }
        if consumed.is_none() {
            if let Some(after) = strip_emoji(tail, RECURRING) {
                // The rule runs until the next metadata emoji or tag.
                let mut end = marker_at(after).unwrap_or(after.len());
                if let Some(tag_at) = after.find(" #") {
                    end = end.min(tag_at);
                }
                let rule = after[..end].trim();
                if let Some(parsed) = Recurrence::parse(rule) {
                    recurrence = Some(parsed);
                    consumed = Some(rest.len() - after.len() + end - at);
                }
            } else if let Some(found) = [
                Priority::Highest,
                Priority::High,
                Priority::Medium,
                Priority::Low,
                Priority::Lowest,
            ]
            .into_iter()
            .find(|candidate| {
                candidate
                    .emoji()
                    .is_some_and(|emoji| strip_emoji(tail, emoji).is_some())
            }) {
                priority = found;
                consumed = found.emoji().map(str::len);
            } else if strip_emoji(tail, "\u{1f194}").is_some()
                || strip_emoji(tail, "\u{26d4}").is_some()
            {
                // 🆔 / ⛔ take a bare id token; not modelled, just not
                // part of the description.
                let after = tail
                    .trim_start_matches(['\u{1f194}', '\u{26d4}', '\u{fe0f}'])
                    .trim_start_matches(' ');
                let token_len = after.find(char::is_whitespace).unwrap_or(after.len());
                consumed = Some(rest.len() - after.len() + token_len - at);
            } else if tail.starts_with('#')
                && (at == 0 || rest[..at].ends_with(char::is_whitespace))
            {
                let tag_len = tail[1..]
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '/'))
                    .map(char::len_utf8)
                    .sum::<usize>();
                let tag = &tail[1..1 + tag_len];
                // `#123` is a number, not a tag (Obsidian's rule).
                if tag_len > 0 && tag.chars().any(|c| !c.is_ascii_digit()) {
                    if !tags.iter().any(|known| known.eq_ignore_ascii_case(tag)) {
                        tags.push(tag.to_string());
                    }
                    consumed = Some(1 + tag_len);
                }
            }
        }
        match consumed {
            Some(len) if len > 0 => {
                cut.push((at, at + len));
                at += len;
            }
            _ => {
                at += tail.chars().next().map_or(1, char::len_utf8);
            }
        }
    }

    let mut description = String::new();
    let mut from = 0;
    for (start, end) in cut {
        if start > from {
            description.push_str(&rest[from..start]);
        }
        from = from.max(end);
    }
    if from < rest.len() {
        description.push_str(&rest[from..]);
    }
    let description = description.split_whitespace().collect::<Vec<_>>().join(" ");
    (description, dates, priority, recurrence, tags)
}

/// `text` without the leading `emoji` (and its variation selector),
/// or `None` when it does not start with it.
fn strip_emoji<'a>(text: &'a str, emoji: &str) -> Option<&'a str> {
    let after = text.strip_prefix(emoji)?;
    Some(after.strip_prefix('\u{fe0f}').unwrap_or(after))
}

/// Parse one line into a [`Task`], or `None` when it is not a task.
pub(crate) fn parse_task(
    line: &str,
    line_number: usize,
    path: Option<PathBuf>,
    relative: &str,
    title: &str,
) -> Option<Task> {
    let parsed = parse_line(line)?;
    let (description, dates, priority, recurrence, tags) = parse_rest(parsed.rest);
    Some(Task {
        status: parsed.status,
        description,
        raw_line: line.to_string(),
        indent: parsed.indent.to_string(),
        line: line_number,
        path,
        relative: relative.to_string(),
        title: title.to_string(),
        due: dates[DateField::Due as usize],
        scheduled: dates[DateField::Scheduled as usize],
        start: dates[DateField::Start as usize],
        done_date: dates[DateField::Done as usize],
        cancelled_date: dates[DateField::Cancelled as usize],
        created: dates[DateField::Created as usize],
        priority,
        recurrence,
        tags,
    })
}

/// Every task in a note body, skipping fenced code blocks (a
/// ` ```tasks ` query's own lines are not tasks, and neither is a
/// code sample showing one).
pub(crate) fn collect(body: &str, path: Option<PathBuf>, relative: &str, title: &str) -> Vec<Task> {
    let mut tasks = Vec::new();
    let mut fence: Option<char> = None;
    for (number, line) in body.lines().enumerate() {
        let trimmed = line.trim_start();
        let fence_char = if trimmed.starts_with("```") {
            Some('`')
        } else if trimmed.starts_with("~~~") {
            Some('~')
        } else {
            None
        };
        if let Some(marker) = fence_char {
            match fence {
                None => fence = Some(marker),
                Some(open) if open == marker => fence = None,
                Some(_) => {}
            }
            continue;
        }
        if fence.is_some() {
            continue;
        }
        if let Some(task) = parse_task(line, number, path.clone(), relative, title) {
            tasks.push(task);
        }
    }
    tasks
}

// ---- the query language -----------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cmp {
    Before,
    After,
    On,
    OnOrBefore,
    OnOrAfter,
}

impl Cmp {
    fn test(self, date: NaiveDate, bound: NaiveDate) -> bool {
        match self {
            Self::Before => date < bound,
            Self::After => date > bound,
            Self::On => date == bound,
            Self::OnOrBefore => date <= bound,
            Self::OnOrAfter => date >= bound,
        }
    }
}

/// A date as a query writes it, resolved against today at run time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DateExpr {
    Today,
    Tomorrow,
    Yesterday,
    Date(NaiveDate),
}

impl DateExpr {
    fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "today" => Some(Self::Today),
            "tomorrow" => Some(Self::Tomorrow),
            "yesterday" => Some(Self::Yesterday),
            other => parse_iso_date(other)
                .filter(|(_, len)| *len == other.len())
                .map(|(date, _)| Self::Date(date)),
        }
    }

    fn resolve(self, today: NaiveDate) -> NaiveDate {
        match self {
            Self::Today => today,
            Self::Tomorrow => today
                .checked_add_days(chrono::Days::new(1))
                .unwrap_or(today),
            Self::Yesterday => today
                .checked_sub_days(chrono::Days::new(1))
                .unwrap_or(today),
            Self::Date(date) => date,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Filter {
    /// `done` / `not done` / `cancelled` / `not cancelled`.
    Status {
        done: bool,
        wanted: bool,
    },
    Date {
        field: DateField,
        cmp: Cmp,
        bound: DateExpr,
    },
    HasDate {
        field: DateField,
        wanted: bool,
    },
    PathIncludes {
        needle: String,
        wanted: bool,
    },
    TagIncludes {
        needle: String,
        wanted: bool,
    },
    DescriptionIncludes {
        needle: String,
        wanted: bool,
    },
    PriorityIs(Priority),
    /// `priority above medium`: strictly more urgent than the named.
    PriorityAbove(Priority),
    PriorityBelow(Priority),
}

impl Filter {
    fn test(&self, task: &Task, today: NaiveDate) -> bool {
        match self {
            Self::Status { done, wanted } => {
                let is = if *done {
                    task.status.is_done()
                } else {
                    task.status == Status::Cancelled
                };
                // `not done` is open work only: a cancelled task is
                // not done, but it is not waiting either.
                if *done && !wanted {
                    task.status.is_open()
                } else {
                    is == *wanted
                }
            }
            Self::Date { field, cmp, bound } => task
                .date(*field)
                .is_some_and(|date| cmp.test(date, bound.resolve(today))),
            Self::HasDate { field, wanted } => task.date(*field).is_some() == *wanted,
            Self::PathIncludes { needle, wanted } => {
                task.relative
                    .to_ascii_lowercase()
                    .contains(&needle.to_ascii_lowercase())
                    == *wanted
            }
            Self::TagIncludes { needle, wanted } => {
                let needle = needle.trim_start_matches('#');
                task.tags.iter().any(|tag| {
                    tag.eq_ignore_ascii_case(needle)
                        || tag
                            .to_ascii_lowercase()
                            .starts_with(&format!("{}/", needle.to_ascii_lowercase()))
                }) == *wanted
            }
            Self::DescriptionIncludes { needle, wanted } => {
                task.description
                    .to_ascii_lowercase()
                    .contains(&needle.to_ascii_lowercase())
                    == *wanted
            }
            Self::PriorityIs(priority) => task.priority == *priority,
            Self::PriorityAbove(priority) => task.priority.rank() < priority.rank(),
            Self::PriorityBelow(priority) => task.priority.rank() > priority.rank(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SortKey {
    Due,
    Scheduled,
    Start,
    Done,
    Created,
    Description,
    Path,
    Priority,
    Status,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GroupBy {
    Path,
    Due,
    Priority,
    Status,
}

/// A parsed ` ```tasks ` query. Lines that do not parse land in
/// `errors` and are shown in the rendered block, never silently
/// dropped — a typo'd filter that quietly matched everything would
/// be worse than no result.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Query {
    filters: Vec<Filter>,
    sort: Vec<(SortKey, bool)>,
    limit: Option<usize>,
    group: Option<GroupBy>,
    pub(crate) errors: Vec<String>,
}

fn date_field(word: &str) -> Option<DateField> {
    match word {
        "due" => Some(DateField::Due),
        "scheduled" => Some(DateField::Scheduled),
        "start" | "starts" => Some(DateField::Start),
        "done" => Some(DateField::Done),
        "cancelled" | "canceled" => Some(DateField::Cancelled),
        "created" => Some(DateField::Created),
        _ => None,
    }
}

/// Display-only lines the plugin accepts; honoured by ignoring them
/// (this renderer always shows dates and the source note).
fn is_display_line(lower: &str) -> bool {
    lower.starts_with("hide ")
        || lower.starts_with("show ")
        || lower == "short mode"
        || lower == "full mode"
        || lower == "explain"
}

pub(crate) fn parse_query(code: &str) -> Query {
    let mut query = Query::default();
    for raw in code.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') && !line.contains(' ') {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if is_display_line(&lower) {
            continue;
        }
        // `arg` slices the original line at the same byte offset the
        // lowercased prefix matched (prefixes are ASCII).
        let arg = |prefix: &str| line[prefix.len()..].trim().to_string();
        let mut words = lower.split_whitespace();
        let first = words.next().unwrap_or_default();
        let parsed = match lower.as_str() {
            "done" => Some(Filter::Status {
                done: true,
                wanted: true,
            }),
            "not done" => Some(Filter::Status {
                done: true,
                wanted: false,
            }),
            "cancelled" | "canceled" => Some(Filter::Status {
                done: false,
                wanted: true,
            }),
            "not cancelled" | "not canceled" => Some(Filter::Status {
                done: false,
                wanted: false,
            }),
            _ => None,
        };
        if let Some(filter) = parsed {
            query.filters.push(filter);
            continue;
        }
        if let Some(rest) = lower.strip_prefix("limit ") {
            let rest = rest.strip_prefix("tasks ").unwrap_or(rest);
            match rest.trim().parse::<usize>() {
                Ok(limit) => query.limit = Some(limit),
                Err(_) => query.errors.push(format!("Bad limit: {line}")),
            }
            continue;
        }
        if let Some(rest) = lower.strip_prefix("sort by ") {
            let reverse = rest.ends_with(" reverse");
            let key = rest.strip_suffix(" reverse").unwrap_or(rest).trim();
            let sort_key = match key {
                "due" | "due date" => Some(SortKey::Due),
                "scheduled" | "scheduled date" => Some(SortKey::Scheduled),
                "start" | "start date" => Some(SortKey::Start),
                "done" | "done date" => Some(SortKey::Done),
                "created" | "created date" => Some(SortKey::Created),
                "description" => Some(SortKey::Description),
                "path" => Some(SortKey::Path),
                "priority" => Some(SortKey::Priority),
                "status" => Some(SortKey::Status),
                _ => None,
            };
            match sort_key {
                Some(key) => query.sort.push((key, reverse)),
                None => query.errors.push(format!("Unknown sort: {line}")),
            }
            continue;
        }
        if let Some(rest) = lower.strip_prefix("group by ") {
            match rest.trim() {
                "path" | "filename" => query.group = Some(GroupBy::Path),
                "due" | "due date" => query.group = Some(GroupBy::Due),
                "priority" => query.group = Some(GroupBy::Priority),
                "status" => query.group = Some(GroupBy::Status),
                _ => query.errors.push(format!("Unknown grouping: {line}")),
            }
            continue;
        }
        if let Some(needle) = lower.strip_prefix("path includes ") {
            let _ = needle;
            query.filters.push(Filter::PathIncludes {
                needle: arg("path includes "),
                wanted: true,
            });
            continue;
        }
        if lower.starts_with("path does not include ") {
            query.filters.push(Filter::PathIncludes {
                needle: arg("path does not include "),
                wanted: false,
            });
            continue;
        }
        if lower.starts_with("filename includes ") {
            query.filters.push(Filter::PathIncludes {
                needle: arg("filename includes "),
                wanted: true,
            });
            continue;
        }
        if lower.starts_with("tag includes ") || lower.starts_with("tags include ") {
            let prefix = if lower.starts_with("tag includes ") {
                "tag includes "
            } else {
                "tags include "
            };
            query.filters.push(Filter::TagIncludes {
                needle: arg(prefix),
                wanted: true,
            });
            continue;
        }
        if lower.starts_with("tag does not include ") {
            query.filters.push(Filter::TagIncludes {
                needle: arg("tag does not include "),
                wanted: false,
            });
            continue;
        }
        if lower.starts_with("description includes ") {
            query.filters.push(Filter::DescriptionIncludes {
                needle: arg("description includes "),
                wanted: true,
            });
            continue;
        }
        if lower.starts_with("description does not include ") {
            query.filters.push(Filter::DescriptionIncludes {
                needle: arg("description does not include "),
                wanted: false,
            });
            continue;
        }
        if let Some(rest) = lower.strip_prefix("priority ") {
            let filter = if let Some(name) = rest.strip_prefix("is ") {
                Priority::from_label(name).map(Filter::PriorityIs)
            } else if let Some(name) = rest.strip_prefix("above ") {
                Priority::from_label(name).map(Filter::PriorityAbove)
            } else if let Some(name) = rest.strip_prefix("below ") {
                Priority::from_label(name).map(Filter::PriorityBelow)
            } else {
                None
            };
            match filter {
                Some(filter) => query.filters.push(filter),
                None => query
                    .errors
                    .push(format!("Unknown priority filter: {line}")),
            }
            continue;
        }
        // `has due date` / `no due date` and friends.
        let has = lower
            .strip_prefix("has ")
            .map(|rest| (rest, true))
            .or_else(|| lower.strip_prefix("no ").map(|rest| (rest, false)));
        if let Some((rest, wanted)) = has {
            let field = rest.strip_suffix(" date").and_then(date_field);
            match field {
                Some(field) => {
                    query.filters.push(Filter::HasDate { field, wanted });
                    continue;
                }
                None => {
                    query.errors.push(format!("Unknown query line: {line}"));
                    continue;
                }
            }
        }
        // `<field> before|after|on|on or before|on or after <date>`,
        // plus the shorthand `<field> today|tomorrow|yesterday`.
        if let Some(field) = date_field(first) {
            let rest = lower[first.len()..].trim();
            let (cmp, date_text) = if let Some(date) = rest.strip_prefix("on or before ") {
                (Cmp::OnOrBefore, date)
            } else if let Some(date) = rest.strip_prefix("on or after ") {
                (Cmp::OnOrAfter, date)
            } else if let Some(date) = rest.strip_prefix("before ") {
                (Cmp::Before, date)
            } else if let Some(date) = rest.strip_prefix("after ") {
                (Cmp::After, date)
            } else if let Some(date) = rest.strip_prefix("on ") {
                (Cmp::On, date)
            } else {
                (Cmp::On, rest)
            };
            match DateExpr::parse(date_text) {
                Some(bound) => query.filters.push(Filter::Date { field, cmp, bound }),
                None => query.errors.push(format!("Bad date in: {line}")),
            }
            continue;
        }
        query.errors.push(format!("Unknown query line: {line}"));
    }
    query
}

fn group_key(task: &Task, group: GroupBy) -> String {
    match group {
        GroupBy::Path => task.relative.clone(),
        GroupBy::Due => task
            .due
            .map_or_else(|| "No due date".to_string(), |date| date.to_string()),
        GroupBy::Priority => task.priority.label().to_string(),
        GroupBy::Status => task.status.label().to_string(),
    }
}

/// Run a query: filter, group (group key first, then the sort keys
/// within a group), sort, limit. With no `sort by`, the plugin's
/// default: due date (undated last), then priority, then path/line.
pub(crate) fn run_query(tasks: Vec<Task>, query: &Query, today: NaiveDate) -> Vec<Task> {
    let mut matched: Vec<Task> = tasks
        .into_iter()
        .filter(|task| query.filters.iter().all(|filter| filter.test(task, today)))
        .collect();
    let sort = if query.sort.is_empty() {
        vec![(SortKey::Due, false), (SortKey::Priority, false)]
    } else {
        query.sort.clone()
    };
    matched.sort_by(|a, b| {
        if let Some(group) = query.group {
            let order = group_key(a, group).cmp(&group_key(b, group));
            if order != std::cmp::Ordering::Equal {
                return order;
            }
        }
        for (key, reverse) in &sort {
            let order = match key {
                SortKey::Due => cmp_dates(a.due, b.due),
                SortKey::Scheduled => cmp_dates(a.scheduled, b.scheduled),
                SortKey::Start => cmp_dates(a.start, b.start),
                SortKey::Done => cmp_dates(a.done_date, b.done_date),
                SortKey::Created => cmp_dates(a.created, b.created),
                SortKey::Description => a
                    .description
                    .to_ascii_lowercase()
                    .cmp(&b.description.to_ascii_lowercase()),
                SortKey::Path => a.relative.cmp(&b.relative),
                SortKey::Priority => a.priority.rank().cmp(&b.priority.rank()),
                SortKey::Status => (a.status.to_char()).cmp(&b.status.to_char()),
            };
            if order != std::cmp::Ordering::Equal {
                return if *reverse { order.reverse() } else { order };
            }
        }
        a.relative.cmp(&b.relative).then(a.line.cmp(&b.line))
    });
    if let Some(limit) = query.limit {
        matched.truncate(limit);
    }
    matched
}

/// Dates ascending, undated last (either direction of a query's
/// `reverse` still wants undated out of the way first — the caller
/// reverses the whole comparison, which puts them first; that is
/// the plugin's behaviour too).
fn cmp_dates(a: Option<NaiveDate>, b: Option<NaiveDate>) -> std::cmp::Ordering {
    match (a, b) {
        (Some(a), Some(b)) => a.cmp(&b),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    }
}

// ---- rewriting task lines ---------------------------------------------------

/// The byte span of `<emoji> YYYY-MM-DD` in `line`, if present.
fn date_span(line: &str, emoji: &str) -> Option<(usize, usize)> {
    let at = line.find(emoji)?;
    let after = strip_emoji(&line[at..], emoji)?;
    let after = after.trim_start_matches(' ');
    let (_, len) = parse_iso_date(after)?;
    Some((at, line.len() - after.len() + len))
}

fn remove_date(line: &str, emoji: &str) -> String {
    match date_span(line, emoji) {
        Some((start, end)) => {
            // Swallow one separating space before the token too.
            let start = if start > 0 && line[..start].ends_with(' ') {
                start - 1
            } else {
                start
            };
            format!("{}{}", &line[..start], &line[end..])
        }
        None => line.to_string(),
    }
}

fn set_date(line: &str, emoji: &str, date: NaiveDate) -> String {
    let token = format!("{emoji} {date}");
    match date_span(line, emoji) {
        Some((start, end)) => format!("{}{token}{}", &line[..start], &line[end..]),
        None => append_token(line, &token),
    }
}

/// Append a metadata token at the end of the line, before a trailing
/// `^block-id` anchor if there is one.
fn append_token(line: &str, token: &str) -> String {
    let trimmed = line.trim_end();
    if let Some(at) = trimmed.rfind(" ^") {
        let anchor = &trimmed[at + 2..];
        if !anchor.is_empty()
            && anchor
                .chars()
                .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
        {
            return format!("{} {token} ^{anchor}", &trimmed[..at]);
        }
    }
    format!("{trimmed} {token}")
}

fn with_status(line: &str, status: Status) -> Option<String> {
    let parsed = parse_line(line)?;
    let mut out = line.to_string();
    out.replace_range(
        parsed.status_at..parsed.status_at + 1,
        &status.to_char().to_string(),
    );
    Some(out)
}

/// Complete a task line: check the box, stamp `✅ today` (unless a
/// done date is already there), drop any cancelled date. A recurring
/// task also yields its next occurrence, returned *before* the
/// completed line — where the plugin inserts it.
pub(crate) fn complete_line(line: &str, today: NaiveDate) -> Option<Vec<String>> {
    let task = parse_task(line, 0, None, "", "")?;
    let mut completed = with_status(line, Status::Done)?;
    completed = remove_date(&completed, CANCELLED_ON);
    if task.done_date.is_none() {
        completed = append_token(&completed, &format!("{DONE_ON} {today}"));
    }
    let Some(recurrence) = &task.recurrence else {
        return Some(vec![completed]);
    };
    let mut next = with_status(line, Status::Todo)?;
    next = remove_date(&next, DONE_ON);
    next = remove_date(&next, CANCELLED_ON);
    // Shift the dates. `when done` counts from the completion; the
    // plain rule counts from each date itself, so finishing late
    // does not drift the schedule.
    let due_base = if recurrence.when_done {
        today
    } else {
        task.due.unwrap_or(today)
    };
    if let Some(next_due) = recurrence.next_after(due_base) {
        let delta = (next_due - task.due.unwrap_or(due_base)).num_days();
        next = set_date(&next, DUE, next_due);
        for (emoji, date) in [(SCHEDULED, task.scheduled), (START, task.start)] {
            if let Some(date) = date {
                let shifted = if recurrence.when_done {
                    date.checked_add_days(chrono::Days::new(delta.unsigned_abs()))
                        .filter(|_| delta >= 0)
                        .or_else(|| date.checked_sub_days(chrono::Days::new(delta.unsigned_abs())))
                } else {
                    recurrence.next_after(date)
                };
                if let Some(shifted) = shifted {
                    next = set_date(&next, emoji, shifted);
                }
            }
        }
    }
    Some(vec![next, completed])
}

/// Un-complete: uncheck and remove the done date. A spawned next
/// occurrence is left alone — deleting it is the user's call.
pub(crate) fn uncomplete_line(line: &str) -> Option<Vec<String>> {
    let reopened = with_status(line, Status::Todo)?;
    Some(vec![remove_date(&reopened, DONE_ON)])
}

/// Toggle a task line either way (the query checkbox). Cancelled
/// tasks reopen to todo.
pub(crate) fn toggle_line(line: &str, today: NaiveDate) -> Option<Vec<String>> {
    let parsed = parse_line(line)?;
    match parsed.status {
        Status::Done | Status::Cancelled => uncomplete_line(line),
        Status::Todo | Status::InProgress | Status::Other(_) => complete_line(line, today),
    }
}

/// After an edit, stamp any checkbox flips it made: a line that only
/// changed its status character, todo→done, gains `✅ today` (and a
/// spawned recurrence); done→todo loses the done date. Anything else
/// — typing, pasting a whole task already checked — is left exactly
/// as written. `None` when nothing needs stamping.
pub(crate) fn stamp_toggles(old: &str, new: &str, today: NaiveDate) -> Option<String> {
    let old_lines: Vec<&str> = old.lines().collect();
    let new_lines: Vec<&str> = new.lines().collect();
    if old_lines.len() != new_lines.len() {
        return None;
    }
    let mut out: Vec<String> = Vec::with_capacity(new_lines.len());
    let mut stamped = false;
    for (before, after) in old_lines.iter().zip(&new_lines) {
        if before == after {
            out.push((*after).to_string());
            continue;
        }
        let flip = (|| {
            let old_parsed = parse_line(before)?;
            let new_parsed = parse_line(after)?;
            // Same line apart from the status character?
            let blank = |line: &str, at: usize| {
                let mut line = line.to_string();
                line.replace_range(at..at + 1, "?");
                line
            };
            if blank(before, old_parsed.status_at) != blank(after, new_parsed.status_at) {
                return None;
            }
            match (old_parsed.status, new_parsed.status) {
                (Status::Todo | Status::InProgress, Status::Done) => complete_line(after, today),
                (Status::Done, Status::Todo) => uncomplete_line(after),
                _ => None,
            }
        })();
        match flip {
            Some(lines) => {
                stamped = true;
                out.extend(lines);
            }
            None => out.push((*after).to_string()),
        }
    }
    if !stamped {
        return None;
    }
    let mut joined = out.join("\n");
    if new.ends_with('\n') {
        joined.push('\n');
    }
    Some(joined)
}

/// Build a task line in the plugin's canonical order: description,
/// priority, recurrence, start, scheduled, due, done. Tags ride in
/// the description text, as the dialog leaves them.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_line(
    indent: &str,
    status: Status,
    description: &str,
    priority: Priority,
    recurrence: Option<&str>,
    start: Option<NaiveDate>,
    scheduled: Option<NaiveDate>,
    due: Option<NaiveDate>,
    done_date: Option<NaiveDate>,
) -> String {
    let mut line = format!("{indent}- [{}] {}", status.to_char(), description.trim());
    if let Some(emoji) = priority.emoji() {
        line.push_str(&format!(" {emoji}"));
    }
    if let Some(rule) = recurrence.filter(|rule| !rule.trim().is_empty()) {
        line.push_str(&format!(" {RECURRING} {}", rule.trim()));
    }
    for (emoji, date) in [
        (START, start),
        (SCHEDULED, scheduled),
        (DUE, due),
        (DONE_ON, done_date),
    ] {
        if let Some(date) = date {
            line.push_str(&format!(" {emoji} {date}"));
        }
    }
    line
}

/// Replace the task at `line_number` in `body` with `replacement`
/// lines, verifying the line still says `expected` (or finding it
/// elsewhere if the note moved under us). `None` when the task is
/// gone — the caller says so instead of writing blind.
pub(crate) fn replace_task_line(
    body: &str,
    line_number: usize,
    expected: &str,
    replacement: &[String],
) -> Option<String> {
    let mut lines: Vec<String> = body.lines().map(str::to_string).collect();
    let at = if lines.get(line_number).is_some_and(|line| line == expected) {
        line_number
    } else {
        lines.iter().position(|line| line == expected)?
    };
    lines.splice(at..=at, replacement.iter().cloned());
    let mut joined = lines.join("\n");
    if body.ends_with('\n') || !joined.is_empty() {
        joined.push('\n');
    }
    Some(joined)
}

// ---- the running app ----------------------------------------------------------

pub(crate) fn today() -> NaiveDate {
    chrono::Local::now().date_naive()
}

impl NotesApp {
    fn task_relative(&self, path: Option<&Path>, title: &str) -> String {
        match (self.vault_path.as_deref(), path) {
            (Some(vault), Some(path)) => crate::vault_config::relativize(vault, path),
            (_, Some(path)) => path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(title)
                .to_string(),
            (_, None) => title.to_string(),
        }
    }

    /// Every task in the vault: the index's copy of each note, with
    /// open buffers (unsaved edits included) overriding it.
    pub(crate) fn all_tasks(&self) -> Vec<Task> {
        let open_paths: HashSet<PathBuf> = self
            .open
            .keys()
            .filter_map(|note| self.notes.get(*note).and_then(|note| note.path.clone()))
            .collect();
        let mut tasks = Vec::new();
        let mut indexed: HashSet<PathBuf> = HashSet::new();
        for entry in self.index.entries() {
            indexed.insert(entry.path.clone());
            if open_paths.contains(&entry.path) {
                continue;
            }
            let relative = self.task_relative(Some(&entry.path), &entry.title);
            tasks.extend(collect(
                &entry.body,
                Some(entry.path.clone()),
                &relative,
                &entry.title,
            ));
        }
        for (index, note) in self.notes.iter().enumerate() {
            let live = self.open.contains_key(&index);
            let unindexed_with_source = note
                .path
                .as_ref()
                .is_none_or(|path| !indexed.contains(path))
                && !note.source.is_empty();
            if !live && !unindexed_with_source {
                continue;
            }
            let relative = self.task_relative(note.path.as_deref(), &note.title);
            tasks.extend(collect(
                &note.source,
                note.path.clone(),
                &relative,
                &note.title,
            ));
        }
        tasks
    }

    /// What a rendered query depends on, hashed: the index revision,
    /// the note list's size, and every open buffer's text. Equal keys
    /// mean the cached rows are still exact.
    pub(crate) fn task_cache_key(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.index.revision().hash(&mut hasher);
        self.notes.len().hash(&mut hasher);
        self.vault_path.hash(&mut hasher);
        let mut open: Vec<usize> = self.open.keys().copied().collect();
        open.sort_unstable();
        for index in open {
            index.hash(&mut hasher);
            if let Some(note) = self.notes.get(index) {
                note.source.hash(&mut hasher);
                note.path.hash(&mut hasher);
            }
        }
        hasher.finish()
    }

    fn note_index_for_task(&self, task: &Task) -> Option<usize> {
        match &task.path {
            Some(path) => self
                .notes
                .iter()
                .position(|note| note.path.as_deref() == Some(path.as_path())),
            None => self
                .notes
                .iter()
                .position(|note| note.path.is_none() && note.title == task.title),
        }
    }

    /// A query row's checkbox: toggle the task in its own note,
    /// through the editor document when it is open (one undo step,
    /// autosave and dirty state as usual) and by opening it in the
    /// background when it is not — the query stays on screen.
    pub(crate) fn toggle_task_row(&mut self, task: &Task, cx: &mut Context<Self>) {
        let Some(note) = self.note_index_for_task(task) else {
            self.task_notice("That task's note is no longer in the vault", cx);
            return;
        };
        self.ensure_task_note_open(note, cx);
        let Some(body) = self.notes.get(note).map(|note| note.source.clone()) else {
            return;
        };
        let Some(replacement) = toggle_line(&task.raw_line, today()) else {
            self.task_notice("That line is no longer a task", cx);
            return;
        };
        match replace_task_line(&body, task.line, &task.raw_line, &replacement) {
            Some(new_body) => {
                self.apply_task_source(note, &new_body, cx);
            }
            None => self.task_notice("That task changed since the query ran", cx),
        }
    }

    pub(crate) fn open_task_row(&mut self, task: &Task, cx: &mut Context<Self>) {
        self.open_task_note(task.path.as_deref(), &task.title, cx);
    }
}

// ---- the ```tasks fence -------------------------------------------------------

struct Host(WeakEntity<NotesApp>);

impl Global for Host {}

/// Wire the fence renderer. Called from `NotesApp::new` beside the
/// wikilink install. This claims markdown's one block-renderer slot
/// and dispatches it: tasks render here, dataview/dataviewjs chain
/// to crate::dataview, chart fences chain to crate::chart, a language a loaded plugin claimed renders
/// through the plugin host (fence body as data, text back; see
/// `plugins.rs`), and everything else returns None and paints as code.
pub(crate) fn install(app: WeakEntity<NotesApp>, cx: &mut App) {
    cx.set_global(Host(app));
    markdown::AppExt::set_block_renderer(cx, render_fence);
}

thread_local! {
    /// Rendered query rows by (query hash, app state key, day).
    /// Painting is per-frame; scanning the vault is not.
    static CACHE: RefCell<HashMap<(u64, u64, NaiveDate), (Vec<Task>, Vec<String>, Option<GroupBy>)>> =
        RefCell::new(HashMap::new());
    /// Plugin fence results by (language, code hash, plugin host
    /// generation): painting never re-runs plugin JS per frame, and
    /// a plugin reload (generation bump) invalidates every entry.
    static PLUGIN_FENCE_CACHE: RefCell<HashMap<(String, u64, u64), Result<String, String>>> =
        RefCell::new(HashMap::new());
}

/// A plugin-claimed fence, painted as a text card. `None` when no
/// loaded plugin claims the language (ordinary code block then).
fn render_plugin_fence(
    fence: &markdown::Fence<'_>,
    host: &WeakEntity<NotesApp>,
    cx: &mut App,
) -> Option<AnyElement> {
    let mut code_hasher = DefaultHasher::new();
    fence.code.hash(&mut code_hasher);
    let code_key = code_hasher.finish();
    let language = fence.language.to_ascii_lowercase();
    // On a hit the cached generation must still be the host's
    // current one (a plugin reload invalidates); checked below.
    let cached = PLUGIN_FENCE_CACHE.with(|cache| {
        cache
            .borrow()
            .iter()
            .find(|((lang, code, _), _)| *lang == language && *code == code_key)
            .map(|((_, _, generation), result)| (*generation, result.clone()))
    });
    let (generation, result) = match cached {
        Some((generation, result)) => {
            // Verify the generation is still current; a reload since
            // the entry was cached re-renders below.
            let current = host.read_with(cx, |app, _| app.plugin_generation()).ok()?;
            if current == generation {
                (generation, result)
            } else {
                host.read_with(cx, |app, _| app.render_plugin_fence(&language, fence.code))
                    .ok()??
            }
        }
        None => host
            .read_with(cx, |app, _| app.render_plugin_fence(&language, fence.code))
            .ok()??,
    };
    PLUGIN_FENCE_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() >= 32 {
            cache.clear();
        }
        cache.insert((language.clone(), code_key, generation), result.clone());
    });
    let theme = Theme::of(cx).clone();
    let (text, color) = match &result {
        Ok(text) => (text.clone(), theme.text),
        Err(error) => (format!("Plugin fence error: {error}"), theme.danger),
    };
    let mut card = div()
        .flex()
        .flex_col()
        .gap(px(theme::layout::space_4()))
        .rounded(px(theme::corner::radius(8.0)))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface_card)
        .px(px(theme::layout::space_12()))
        .py(px(theme::layout::space_10()))
        .child(
            div()
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text_faint)
                .child(language),
        );
    for line in text.lines() {
        card = card.child(
            div()
                .text_size(crate::ui_tokens::TEXT_BODY)
                .text_color(color)
                .child(line.to_string()),
        );
    }
    Some(card.into_any_element())
}

fn render_fence(
    fence: &markdown::Fence<'_>,
    _window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    if fence.language == "chart" {
        return crate::chart::render_fence(fence, _window, cx);
    }
    // Inside NotesApp::render the app entity is leased and every
    // host read below would panic; paint the plain code block.
    // (Slides/editor render as child entities and never hit this.)
    if crate::wikilinks::host_leased() {
        return None;
    }
    let host = cx.try_global::<Host>().map(|host| host.0.clone())?;
    if !matches!(fence.language, "tasks" | "dataview" | "dataviewjs") {
        return render_plugin_fence(fence, &host, cx);
    }
    if fence.language != "tasks" {
        return crate::dataview::render_fence(fence, &host, _window, cx);
    }
    let theme = Theme::of(cx).clone();
    let day = today();
    let mut code_hasher = DefaultHasher::new();
    fence.code.hash(&mut code_hasher);
    let code_key = code_hasher.finish();
    let state_key = host.read_with(cx, |app, _| app.task_cache_key()).ok()?;
    let cached = CACHE.with(|cache| cache.borrow().get(&(code_key, state_key, day)).cloned());
    let (rows, errors, group) = match cached {
        Some(hit) => hit,
        None => {
            let query = parse_query(fence.code);
            let all = host.read_with(cx, |app, _| app.all_tasks()).ok()?;
            let rows = run_query(all, &query, day);
            let entry = (rows, query.errors.clone(), query.group);
            CACHE.with(|cache| {
                let mut cache = cache.borrow_mut();
                if cache.len() >= 16 {
                    cache.clear();
                }
                cache.insert((code_key, state_key, day), entry.clone());
            });
            entry
        }
    };
    Some(query_element(&host, &theme, rows, &errors, group, day))
}

fn query_element(
    host: &WeakEntity<NotesApp>,
    theme: &Theme,
    rows: Vec<Task>,
    errors: &[String],
    group: Option<GroupBy>,
    day: NaiveDate,
) -> AnyElement {
    let mut card = div()
        .flex()
        .flex_col()
        .gap(px(theme::layout::space_2()))
        .rounded(px(theme::corner::radius(8.0)))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface_card)
        .px(px(theme::layout::space_12()))
        .py(px(theme::layout::space_10()))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(theme::layout::space_8()))
                .child(
                    div()
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text_muted)
                        .child("Tasks"),
                )
                .child(
                    div()
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .text_color(theme.text_faint)
                        .child(format!("{}", rows.len())),
                ),
        );
    for error in errors {
        card = card.child(
            div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.danger)
                .child(error.clone()),
        );
    }
    if rows.is_empty() {
        card = card.child(
            div()
                .text_size(crate::ui_tokens::TEXT_BODY)
                .text_color(theme.text_faint)
                .child("No tasks match this query."),
        );
    }
    let mut last_group: Option<String> = None;
    for task in &rows {
        if let Some(group) = group {
            let key = group_key(task, group);
            if last_group.as_deref() != Some(key.as_str()) {
                card = card.child(
                    div()
                        .pt(px(theme::layout::space_6()))
                        .text_size(crate::ui_tokens::TEXT_LABEL)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text_faint)
                        .child(key.clone()),
                );
                last_group = Some(key);
            }
        }
        card = card.child(task_row(host, theme, task, day));
    }
    card.into_any_element()
}

/// Global tasks view sections (Wave 14): every open task in the
/// vault bucketed by due date, done/cancelled last. Pure so the
/// bucketing/sort is unit-tested; the panel below only paints it.
/// Sort inside a bucket: due, then priority (highest first), then
/// description — the order a person triages in.
pub(crate) fn global_sections(tasks: Vec<Task>, day: NaiveDate) -> Vec<(&'static str, Vec<Task>)> {
    let mut buckets: [Vec<Task>; 5] = Default::default();
    for task in tasks {
        let bucket = if task.status.is_done() || task.status == Status::Cancelled {
            4
        } else {
            match task.due {
                Some(due) if due < day => 0,
                Some(due) if due == day => 1,
                Some(_) => 2,
                None => 3,
            }
        };
        buckets[bucket].push(task);
    }
    let labels = ["Overdue", "Today", "Upcoming", "No due date", "Done"];
    buckets
        .into_iter()
        .zip(labels)
        .filter_map(|(mut rows, label)| {
            if rows.is_empty() {
                return None;
            }
            rows.sort_by(|a, b| {
                cmp_dates(a.due, b.due)
                    .then_with(|| a.priority.rank().cmp(&b.priority.rank()))
                    .then_with(|| a.description.cmp(&b.description))
            });
            Some((label, rows))
        })
        .collect()
}

/// The global tasks panel (right sidebar): all vault tasks grouped
/// by due bucket, rows toggle/open exactly like ```tasks query rows.
/// Capped per section so a 10k-task vault cannot paint unbounded.
pub(crate) fn render_global_panel(
    host: &WeakEntity<NotesApp>,
    theme: &Theme,
    tasks: Vec<Task>,
    day: NaiveDate,
) -> AnyElement {
    const CAP: usize = 200;
    let sections = global_sections(tasks, day);
    let open: usize = sections
        .iter()
        .filter(|(label, _)| *label != "Done")
        .map(|(_, rows)| rows.len())
        .sum();
    let mut col = div()
        .flex()
        .flex_col()
        .gap(px(theme::layout::space_2()))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(theme::layout::space_8()))
                .px(px(theme::layout::space_6()))
                .py(px(theme::layout::space_4()))
                .child(
                    div()
                        .text_size(crate::ui_tokens::TEXT_BODY)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child("Tasks"),
                )
                .child(
                    div()
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .text_color(theme.text_faint)
                        .child(format!("{open} open")),
                ),
        );
    if sections.is_empty() {
        col = col.child(
            div()
                .px(px(theme::layout::space_6()))
                .text_size(crate::ui_tokens::TEXT_BODY)
                .text_color(theme.text_faint)
                .child("No tasks in this vault yet. Add one with Create task, or write - [ ] in a note."),
        );
    }
    for (label, rows) in sections {
        col = col.child(
            div()
                .pt(px(theme::layout::space_8()))
                .px(px(theme::layout::space_6()))
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(if label == "Overdue" {
                    theme.danger
                } else {
                    theme.text_faint
                })
                .child(format!("{label} ({})", rows.len())),
        );
        for task in rows.iter().take(CAP) {
            col = col.child(task_row(host, theme, task, day));
        }
        if rows.len() > CAP {
            col = col.child(
                div()
                    .px(px(theme::layout::space_6()))
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(theme.text_faint)
                    .child(format!(
                        "…and {} more (use a ```tasks query to filter)",
                        rows.len() - CAP
                    )),
            );
        }
    }
    col.into_any_element()
}

pub(crate) fn task_row(
    host: &WeakEntity<NotesApp>,
    theme: &Theme,
    task: &Task,
    day: NaiveDate,
) -> AnyElement {
    let done = task.status.is_done();
    let cancelled = task.status == Status::Cancelled;
    let mut meta: Vec<(String, gpui::Hsla)> = Vec::new();
    if let Some(emoji) = task.priority.emoji() {
        meta.push((emoji.to_string(), theme.text_muted));
    }
    if let Some(due) = task.due {
        let color = if done || cancelled {
            theme.text_faint
        } else if due < day {
            theme.danger
        } else if due == day {
            theme.accent
        } else {
            theme.text_muted
        };
        meta.push((format!("{DUE} {due}"), color));
    }
    if let Some(scheduled) = task.scheduled {
        meta.push((format!("{SCHEDULED} {scheduled}"), theme.text_faint));
    }
    if let Some(recurrence) = &task.recurrence {
        meta.push((format!("{RECURRING} {}", recurrence.raw), theme.text_faint));
    }
    for tag in &task.tags {
        meta.push((format!("#{tag}"), theme.accent));
    }
    meta.push((task.title.clone(), theme.text_faint));

    let id_seed = format!("{}:{}:{}", task.relative, task.line, task.raw_line);
    let mut hasher = DefaultHasher::new();
    id_seed.hash(&mut hasher);
    let id = hasher.finish();

    let toggle_host = host.clone();
    let toggle_task = task.clone();
    let checkbox = div()
        .id(gpui::ElementId::Name(format!("task-check-{id}").into()))
        .flex_none()
        .w(px(theme::layout::WIDTH_16))
        .h(px(theme::layout::HEIGHT_16))
        .rounded(px(theme::corner::radius(4.0)))
        .border_1()
        .border_color(if done {
            theme.accent
        } else {
            theme.border_strong
        })
        .when(done, |el| el.bg(theme.accent))
        .flex()
        .items_center()
        .justify_center()
        .text_size(crate::ui_tokens::TEXT_LABEL)
        .text_color(theme.on_accent)
        .cursor(CursorStyle::PointingHand)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, cx| {
            let task = toggle_task.clone();
            toggle_host
                .update(cx, |app, cx| app.toggle_task_row(&task, cx))
                .ok();
        })
        .child(if done {
            "\u{2713}"
        } else if cancelled {
            "\u{2715}"
        } else {
            ""
        });

    let open_host = host.clone();
    let open_task = task.clone();
    let mut text = div()
        .id(gpui::ElementId::Name(format!("task-open-{id}").into()))
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(theme::layout::space_1()))
        .cursor(CursorStyle::PointingHand)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, cx| {
            let task = open_task.clone();
            open_host
                .update(cx, |app, cx| app.open_task_row(&task, cx))
                .ok();
        })
        .child(
            div()
                .truncate()
                .text_size(crate::ui_tokens::TEXT_BODY)
                .text_color(if done || cancelled {
                    theme.text_faint
                } else {
                    theme.text
                })
                .when(done || cancelled, |el| el.line_through())
                .child(if task.description.is_empty() {
                    "(no description)".to_string()
                } else {
                    task.description.clone()
                }),
        );
    let mut meta_row = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(theme::layout::space_8()));
    for (label, color) in meta {
        meta_row = meta_row.child(
            div()
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(color)
                .child(label),
        );
    }
    text = text.child(meta_row);

    let edit_host = host.clone();
    let edit_task = task.clone();
    let edit = div()
        .id(gpui::ElementId::Name(format!("task-edit-{id}").into()))
        .flex_none()
        .px(px(theme::layout::space_4()))
        .text_size(crate::ui_tokens::TEXT_SMALL)
        .text_color(theme.text_faint)
        .cursor(CursorStyle::PointingHand)
        .hover(|el| el.text_color(theme.accent))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, cx| {
            let task = edit_task.clone();
            edit_host
                .update(cx, |app, cx| app.open_edit_task(&task, cx))
                .ok();
        })
        .child("\u{270e}");

    div()
        .flex()
        .flex_row()
        .items_start()
        .gap(px(theme::layout::space_8()))
        .py(px(theme::layout::space_3()))
        .child(checkbox)
        .child(text)
        .child(edit)
        .into_any_element()
}

// ---- create / edit dialog -----------------------------------------------------

enum DialogMode {
    Create { note: usize },
    Edit { note: usize, task: Task },
}

pub(crate) struct TaskDialog {
    mode: DialogMode,
    pub(crate) description: Entity<TextField>,
    pub(crate) due_picker: Entity<ui::date::Calendar>,
    pub(crate) priority: Priority,
    /// The picker has no "none" state, so clearing the due date is
    /// this flag; picking a day clears it (see the subscription).
    pub(crate) clear_due: bool,
    pub(crate) error: Option<String>,
}

impl NotesApp {
    fn make_task_dialog(
        &mut self,
        mode: DialogMode,
        description: String,
        due: Option<NaiveDate>,
        priority: Priority,
        cx: &mut Context<Self>,
    ) {
        let field =
            cx.new(|cx| TextField::new(cx).with_placeholder("Task description, #tags welcome"));
        field.update(cx, |field, cx| field.set_content(description, cx));
        // The shared Bezel date picker (see calendar_view::make_picker).
        let picker = crate::calendar_view::make_picker(due, "Due date", cx);
        cx.subscribe(&picker, |this, _, event, cx| {
            if let ui::date::CalendarEvent::Selected(_) = event
                && let Some(dialog) = &mut this.task_dialog
            {
                dialog.clear_due = false;
                cx.notify();
            }
        })
        .detach();
        self.task_dialog = Some(TaskDialog {
            mode,
            description: field,
            due_picker: picker,
            priority,
            clear_due: due.is_none(),
            error: None,
        });
        cx.notify();
    }

    pub(crate) fn open_create_task(&mut self, cx: &mut Context<Self>) {
        let Some(note) = self.active_note() else {
            self.task_notice("Open a note first — the task goes in it", cx);
            return;
        };
        self.make_task_dialog(
            DialogMode::Create { note },
            String::new(),
            None,
            Priority::None,
            cx,
        );
    }

    /// Edit the task under the caret in the active note.
    pub(crate) fn open_edit_task_at_cursor(&mut self, cx: &mut Context<Self>) {
        let Some((note, line_number)) = self.active_cursor_line(cx) else {
            self.task_notice("Open a note and put the caret on a task", cx);
            return;
        };
        let Some(line) = self
            .notes
            .get(note)
            .and_then(|note| note.source.lines().nth(line_number))
            .map(str::to_string)
        else {
            self.task_notice("Put the caret on a task line", cx);
            return;
        };
        let title = self
            .notes
            .get(note)
            .map(|note| note.title.clone())
            .unwrap_or_default();
        let path = self.notes.get(note).and_then(|note| note.path.clone());
        let relative = self.task_relative(path.as_deref(), &title);
        match parse_task(&line, line_number, path, &relative, &title) {
            Some(task) => self.open_edit_task_for(note, task, cx),
            None => self.task_notice("Put the caret on a task line", cx),
        }
    }

    /// Edit a task named by a query row.
    pub(crate) fn open_edit_task(&mut self, task: &Task, cx: &mut Context<Self>) {
        match self.note_index_for_task(task) {
            Some(note) => self.open_edit_task_for(note, task.clone(), cx),
            None => self.task_notice("That task's note is no longer in the vault", cx),
        }
    }

    fn open_edit_task_for(&mut self, note: usize, task: Task, cx: &mut Context<Self>) {
        let mut description = task.description.clone();
        for tag in &task.tags {
            description.push_str(&format!(" #{tag}"));
        }
        let due = task.due;
        let priority = task.priority;
        self.make_task_dialog(
            DialogMode::Edit { note, task },
            description,
            due,
            priority,
            cx,
        );
    }

    pub(crate) fn close_task_dialog(&mut self, cx: &mut Context<Self>) {
        self.task_dialog = None;
        cx.notify();
    }

    pub(crate) fn cycle_task_priority(&mut self, cx: &mut Context<Self>) {
        if let Some(dialog) = &mut self.task_dialog {
            dialog.priority = dialog.priority.next();
            cx.notify();
        }
    }

    pub(crate) fn toggle_task_clear_due(&mut self, cx: &mut Context<Self>) {
        if let Some(dialog) = &mut self.task_dialog {
            dialog.clear_due = !dialog.clear_due;
            cx.notify();
        }
    }

    pub(crate) fn submit_task_dialog(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = &self.task_dialog else {
            return;
        };
        let description = dialog.description.read(cx).content().trim().to_string();
        if description.is_empty() {
            if let Some(dialog) = &mut self.task_dialog {
                dialog.error = Some("Give the task a description".to_string());
            }
            cx.notify();
            return;
        }
        let due = if dialog.clear_due {
            None
        } else {
            dialog.due_picker.read(cx).selection().and_then(|date| {
                NaiveDate::from_ymd_opt(date.year(), u32::from(date.month()), u32::from(date.day()))
            })
        };
        let priority = dialog.priority;
        // Take the dialog out so the note edit below does not fight
        // its borrow; put it back only on failure.
        let Some(dialog) = self.task_dialog.take() else {
            return;
        };
        let result = match &dialog.mode {
            DialogMode::Create { note } => {
                let note = *note;
                self.ensure_task_note_open(note, cx);
                match self.notes.get(note).map(|note| note.source.clone()) {
                    Some(body) => {
                        let line = build_line(
                            "",
                            Status::Todo,
                            &description,
                            priority,
                            None,
                            None,
                            None,
                            due,
                            None,
                        );
                        let mut new_body = body;
                        if !new_body.is_empty() && !new_body.ends_with('\n') {
                            new_body.push('\n');
                        }
                        new_body.push_str(&line);
                        new_body.push('\n');
                        self.apply_task_source(note, &new_body, cx)
                            .then_some("Task added")
                    }
                    None => None,
                }
            }
            DialogMode::Edit { note, task } => {
                let note = *note;
                self.ensure_task_note_open(note, cx);
                let body = self.notes.get(note).map(|note| note.source.clone());
                let line = build_line(
                    &task.indent,
                    task.status,
                    &description,
                    priority,
                    task.recurrence.as_ref().map(|rule| rule.raw.as_str()),
                    task.start,
                    task.scheduled,
                    due,
                    task.done_date,
                );
                body.and_then(|body| replace_task_line(&body, task.line, &task.raw_line, &[line]))
                    .filter(|new_body| self.apply_task_source(note, new_body, cx))
                    .map(|_| "Task updated")
            }
        };
        match result {
            Some(message) => self.task_notice(message, cx),
            None => {
                let mut dialog = dialog;
                dialog.error = Some("That task changed or its note went away".to_string());
                self.task_dialog = Some(dialog);
                cx.notify();
            }
        }
    }
}

fn dialog_button(
    theme: &Theme,
    id: &'static str,
    label: String,
    primary: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    use ui::widgets::{ButtonStyle, Buttons as _};
    let style = if primary {
        ButtonStyle::Prominent
    } else {
        ButtonStyle::Secondary
    };
    theme
        .button(label, style, None)
        .id(id)
        .on_click(on_click)
        .into_any_element()
}

pub(crate) fn render_dialog(
    app: &NotesApp,
    theme: &Theme,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let Some(dialog) = &app.task_dialog else {
        return div().into_any_element();
    };
    let title = match dialog.mode {
        DialogMode::Create { .. } => "Create task",
        DialogMode::Edit { .. } => "Edit task",
    };
    let priority_label = match dialog.priority.emoji() {
        Some(emoji) => format!("Priority: {} {emoji}", dialog.priority.label()),
        None => "Priority: None".to_string(),
    };
    let mut card = div()
        .id("task-dialog-card")
        .w(px(theme::layout::WIDTH_480))
        .rounded(px(theme::corner::radius(12.0)))
        .border_1()
        .border_color(theme.border)
        .bg(theme.modal_bg())
        .shadow(theme::hig::Elevation::Dialog.shadows())
        .p(px(theme::layout::space_20()))
        .flex()
        .flex_col()
        .gap(px(theme::layout::space_12()))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .text_size(crate::ui_tokens::TEXT_HEADLINE)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child(title),
        )
        .child(dialog.description.clone())
        .child(
            stack::row()
                .items_center()
                .gap(px(theme::layout::space_8()))
                .child(dialog.due_picker.clone())
                .child(dialog_button(
                    theme,
                    "task-no-due",
                    if dialog.clear_due {
                        "No due date \u{2713}".to_string()
                    } else {
                        "No due date".to_string()
                    },
                    false,
                    cx.listener(|this, _, _, cx| this.toggle_task_clear_due(cx)),
                ))
                .child(dialog_button(
                    theme,
                    "task-priority",
                    priority_label,
                    false,
                    cx.listener(|this, _, _, cx| this.cycle_task_priority(cx)),
                )),
        );
    if let Some(error) = &dialog.error {
        card = card.child(
            div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.danger)
                .child(error.clone()),
        );
    }
    card = card.child(
        stack::row()
            .items_center()
            .gap(px(theme::layout::space_8()))
            .child(div().flex_1())
            .child(dialog_button(
                theme,
                "task-cancel",
                "Cancel".to_string(),
                false,
                cx.listener(|this, _, _, cx| this.close_task_dialog(cx)),
            ))
            .child(dialog_button(
                theme,
                "task-save",
                "Save task".to_string(),
                true,
                cx.listener(|this, _, _, cx| this.submit_task_dialog(cx)),
            )),
    );
    div()
        .id("task-dialog-overlay")
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .bg(theme.scrim())
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| this.close_task_dialog(cx)),
        )
        .child(card)
        .into_any_element()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn date(text: &str) -> NaiveDate {
        NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap()
    }

    fn task(line: &str) -> Task {
        parse_task(line, 0, None, "Note.md", "Note").unwrap()
    }

    #[test]
    fn parses_emoji_metadata() {
        let parsed = task(
            "- [ ] Ship the thing \u{23eb} #work/release \u{1f4c5} 2026-12-24 \
             \u{23f3} 2026-12-22 \u{1f6eb} 2026-12-21 \u{1f501} every week",
        );
        assert_eq!(parsed.status, Status::Todo);
        assert_eq!(parsed.description, "Ship the thing");
        assert_eq!(parsed.priority, Priority::High);
        assert_eq!(parsed.tags, vec!["work/release"]);
        assert_eq!(parsed.due, Some(date("2026-12-24")));
        assert_eq!(parsed.scheduled, Some(date("2026-12-22")));
        assert_eq!(parsed.start, Some(date("2026-12-21")));
        let recurrence = parsed.recurrence.unwrap();
        assert_eq!(recurrence.every, 1);
        assert_eq!(recurrence.unit, Unit::Week);
    }

    #[test]
    fn parses_statuses_and_done_dates() {
        assert_eq!(task("- [x] Done \u{2705} 2026-12-20").status, Status::Done);
        assert_eq!(
            task("- [x] Done \u{2705} 2026-12-20").done_date,
            Some(date("2026-12-20"))
        );
        assert_eq!(
            task("- [-] Nope \u{274c} 2026-12-20").status,
            Status::Cancelled
        );
        assert_eq!(
            task("- [-] Nope \u{274c} 2026-12-20").cancelled_date,
            Some(date("2026-12-20"))
        );
        assert_eq!(task("  * [/] Doing").status, Status::InProgress);
        assert_eq!(task("> - [ ] Quoted").description, "Quoted");
        assert_eq!(task("1. [ ] Ordered").description, "Ordered");
        assert!(parse_line("- [ ]no space").is_none());
        assert!(parse_line("- not a task").is_none());
        assert!(parse_line("# Heading").is_none());
    }

    #[test]
    fn priorities_parse_and_rank() {
        assert_eq!(task("- [ ] a \u{1f53a}").priority, Priority::Highest);
        assert_eq!(task("- [ ] a \u{1f53c}").priority, Priority::Medium);
        assert_eq!(task("- [ ] a \u{1f53d}").priority, Priority::Low);
        assert_eq!(task("- [ ] a \u{23ec}").priority, Priority::Lowest);
        assert_eq!(task("- [ ] a").priority, Priority::None);
        assert!(Priority::High.rank() < Priority::None.rank());
        assert!(Priority::None.rank() < Priority::Low.rank());
    }

    #[test]
    fn collect_skips_fences() {
        let body =
            "- [ ] real\n\n```tasks\nnot done\n```\n\n```\n- [ ] sample\n```\n- [x] also real\n";
        let tasks = collect(body, None, "N.md", "N");
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0].description, "real");
        assert_eq!(tasks[1].line, 9);
    }

    fn vault() -> Vec<Task> {
        let lines = [
            ("Projects/Plan.md", "- [ ] Alpha #work \u{1f4c5} 2026-12-23"),
            ("Projects/Plan.md", "- [ ] Beta #home \u{1f4c5} 2026-12-21"),
            ("Inbox.md", "- [x] Gamma #work \u{2705} 2026-12-20"),
            ("Inbox.md", "- [-] Delta"),
            ("Inbox.md", "- [ ] Epsilon \u{23eb}"),
        ];
        lines
            .iter()
            .enumerate()
            .map(|(line, (path, text))| {
                parse_task(text, line, Some(PathBuf::from(path)), path, "T").unwrap()
            })
            .collect()
    }

    fn descriptions(tasks: &[Task]) -> Vec<&str> {
        tasks.iter().map(|task| task.description.as_str()).collect()
    }

    #[test]
    fn query_filters_and_sorts() {
        let today = date("2026-12-21");
        let query = parse_query("not done\nsort by due");
        assert!(query.errors.is_empty());
        assert_eq!(
            descriptions(&run_query(vault(), &query, today)),
            vec!["Beta", "Alpha", "Epsilon"]
        );

        let query = parse_query("done");
        assert_eq!(
            descriptions(&run_query(vault(), &query, today)),
            vec!["Gamma"]
        );

        let query = parse_query("due before tomorrow");
        assert_eq!(
            descriptions(&run_query(vault(), &query, today)),
            vec!["Beta"]
        );

        let query = parse_query("due on or after 2026-12-23");
        assert_eq!(
            descriptions(&run_query(vault(), &query, today)),
            vec!["Alpha"]
        );

        let query = parse_query("path includes projects\ntag includes #work");
        assert_eq!(
            descriptions(&run_query(vault(), &query, today)),
            vec!["Alpha"]
        );

        let query = parse_query("not done\nno due date\nlimit 1");
        assert_eq!(
            descriptions(&run_query(vault(), &query, today)),
            vec!["Epsilon"]
        );

        let query = parse_query("priority above medium");
        assert_eq!(
            descriptions(&run_query(vault(), &query, today)),
            vec!["Epsilon"]
        );

        // Reverse due: undated tasks come first (plugin behaviour),
        // tie-broken by path/line, then latest due date.
        let query = parse_query("sort by due reverse");
        assert_eq!(
            descriptions(&run_query(vault(), &query, today)),
            vec!["Gamma", "Delta", "Epsilon", "Alpha", "Beta"]
        );
    }

    #[test]
    fn query_errors_are_reported_not_dropped() {
        let query = parse_query("not done\nfrobnicate the thing\ndue before someday");
        assert_eq!(query.errors.len(), 2);
        // The good line still applies.
        let rows = run_query(vault(), &query, date("2026-12-21"));
        assert_eq!(rows.len(), 3);
    }

    #[test]
    fn completing_stamps_done_date() {
        let today = date("2026-12-21");
        let lines = toggle_line("- [ ] Alpha \u{1f4c5} 2026-12-23", today).unwrap();
        assert_eq!(
            lines,
            vec!["- [x] Alpha \u{1f4c5} 2026-12-23 \u{2705} 2026-12-21"]
        );
        // And back.
        let lines = toggle_line(&lines[0], today).unwrap();
        assert_eq!(lines, vec!["- [ ] Alpha \u{1f4c5} 2026-12-23"]);
    }

    #[test]
    fn recurrence_spawns_next_occurrence() {
        let today = date("2026-12-21");
        let lines = complete_line(
            "- [ ] Water plants \u{1f501} every week \u{1f4c5} 2026-12-21",
            today,
        )
        .unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!(
            lines[0],
            "- [ ] Water plants \u{1f501} every week \u{1f4c5} 2026-12-28"
        );
        assert!(lines[1].starts_with("- [x]"));
        assert!(lines[1].contains("\u{2705} 2026-12-21"));

        // `when done` counts from completion, not the old due date.
        let lines = complete_line(
            "- [ ] Gym \u{1f501} every 2 days when done \u{1f4c5} 2026-12-01",
            today,
        )
        .unwrap();
        assert!(lines[0].contains("\u{1f4c5} 2026-12-23"), "{}", lines[0]);

        // Monthly clamps at month end via chrono.
        let rule = Recurrence::parse("every month").unwrap();
        assert_eq!(
            rule.next_after(date("2026-01-31")),
            Some(date("2026-02-28"))
        );
        // Weekday rule lands on the named day.
        let rule = Recurrence::parse("every week on Monday").unwrap();
        // 2026-12-21 is a Monday; next is a week later.
        assert_eq!(
            rule.next_after(date("2026-12-21")),
            Some(date("2026-12-28"))
        );
    }

    #[test]
    fn stamp_toggles_only_flips() {
        let today = date("2026-12-21");
        let old = "# Note\n\n- [ ] Alpha\n- [ ] Beta\n";
        let new = "# Note\n\n- [x] Alpha\n- [ ] Beta\n";
        assert_eq!(
            stamp_toggles(old, new, today).unwrap(),
            "# Note\n\n- [x] Alpha \u{2705} 2026-12-21\n- [ ] Beta\n"
        );
        // Typing is not a flip.
        assert!(stamp_toggles(old, "# Note\n\n- [ ] Alpha!\n- [ ] Beta\n", today).is_none());
        // Pasting a checked task (line count changes) is not a flip.
        assert!(stamp_toggles(old, &format!("{new}- [x] Pasted\n"), today).is_none());
        // Unchecking removes the stamp.
        let old = "- [x] Alpha \u{2705} 2026-12-20\n";
        let new = "- [ ] Alpha \u{2705} 2026-12-20\n";
        assert_eq!(stamp_toggles(old, new, today).unwrap(), "- [ ] Alpha\n");
    }

    #[test]
    fn build_and_replace_round_trip() {
        let line = build_line(
            "",
            Status::Todo,
            "Ship it #work",
            Priority::High,
            Some("every week"),
            None,
            None,
            Some(date("2026-12-24")),
            None,
        );
        let parsed = task(&line);
        assert_eq!(parsed.description, "Ship it");
        assert_eq!(parsed.tags, vec!["work"]);
        assert_eq!(parsed.due, Some(date("2026-12-24")));

        let body = "intro\n- [ ] old\noutro\n";
        let replaced = replace_task_line(body, 1, "- [ ] old", &["- [x] old".to_string()]).unwrap();
        assert_eq!(replaced, "intro\n- [x] old\noutro\n");
        // Moved line is found by content; vanished line is refused.
        assert!(replace_task_line(body, 0, "- [ ] old", &["- [x] old".into()]).is_some());
        assert!(replace_task_line(body, 1, "- [ ] gone", &["x".into()]).is_none());
    }

    #[test]
    fn global_sections_bucket_by_due() {
        // vault(): Alpha due 23rd, Beta due 21st, Gamma done,
        // Delta cancelled, Epsilon high-priority no due date.
        let sections = global_sections(vault(), date("2026-12-22"));
        let labels: Vec<&str> = sections.iter().map(|(label, _)| *label).collect();
        assert_eq!(labels, ["Overdue", "Upcoming", "No due date", "Done"]);
        assert_eq!(descriptions(&sections[0].1), ["Beta"]);
        assert_eq!(descriptions(&sections[1].1), ["Alpha"]);
        assert_eq!(descriptions(&sections[2].1), ["Epsilon"]);
        // Done + cancelled share the last bucket.
        assert_eq!(sections[3].1.len(), 2);
        // Today bucket + priority order within a day.
        let today = vec![
            task("- [ ] Low \u{1f53d} \u{1f4c5} 2026-12-22"),
            task("- [ ] Urgent \u{1f53a} \u{1f4c5} 2026-12-22"),
        ];
        let sections = global_sections(today, date("2026-12-22"));
        assert_eq!(sections[0].0, "Today");
        assert_eq!(descriptions(&sections[0].1), ["Urgent", "Low"]);
        assert!(global_sections(Vec::new(), date("2026-12-22")).is_empty());
    }
}
