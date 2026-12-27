//! Task reminders, pure logic (no GPUI, no IO beyond string
//! (de)serialisation): parse due dates from Tasks-plugin emoji
//! (`📅 2027-01-15`), inline fields (`due:: 2027-01-15 09:30`) and
//! `.todo` board cards, then decide what fires now given lead
//! time, quiet hours, dedupe and snooze state.
//!
//! Time is injected as (day number, minute of day) in the user's
//! local timezone; the app converts. Date-only dues are treated
//! as 09:00 local. A reminder fires once per (task, due, lead)
//! key — rescheduling the task or changing the lead re-arms it,
//! snoozing pushes that one firing out. Quiet hours defer (never
//! drop, never mark fired), including windows wrapping midnight.
//! Honest limit: reminders only fire while MindVault is running;
//! there is no OS scheduler registration.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub fn day_number(year: i64, month: u32, day: u32) -> Option<i64> {
    if !(1..=12).contains(&month) || day == 0 || day > 31 {
        return None;
    }
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = i64::from((month + 9) % 12);
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    (civil_from_day(days) == (year, month, day)).then_some(days)
}

pub fn civil_from_day(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { y + 1 } else { y }, month, day)
}

pub fn parse_day(text: &str) -> Option<i64> {
    let text = text.trim();
    let mut parts = text.splitn(3, '-');
    let year: i64 = parts.next()?.parse().ok()?;
    let month: u32 = parts.next()?.parse().ok()?;
    let day: u32 = parts
        .next()?
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .ok()?;
    day_number(year, month, day)
}

pub fn format_day(days: i64) -> String {
    let (year, month, day) = civil_from_day(days);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Absolute minute stamp for comparisons: day * 1440 + minute.
pub fn stamp(day: i64, minute: u32) -> i64 {
    day * 1440 + i64::from(minute)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReminderKind {
    Task,
    TodoCard,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reminder {
    /// Stable id: hash of source + title (due changes re-arm via
    /// the dedupe key, not the id, so snooze survives reschedule
    /// only until the new trigger — see `evaluate`).
    pub id: String,
    pub title: String,
    pub due_day: i64,
    /// Minute of day; `None` = date-only (treated as 09:00).
    pub due_minute: Option<u32>,
    pub source: String,
    pub kind: ReminderKind,
}

impl Reminder {
    pub fn due_stamp(&self) -> i64 {
        stamp(self.due_day, self.due_minute.unwrap_or(9 * 60))
    }

    pub fn due_label(&self) -> String {
        match self.due_minute {
            Some(minute) => format!(
                "{} {:02}:{:02}",
                format_day(self.due_day),
                minute / 60,
                minute % 60
            ),
            None => format_day(self.due_day),
        }
    }
}

fn hash_id(source: &str, title: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in source.bytes().chain([0]).chain(title.bytes()) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Find `YYYY-MM-DD` optionally followed by ` HH:MM` / `THH:MM`
/// in `text`, starting the scan at byte `from`.
fn find_datetime(text: &str, from: usize) -> Option<(i64, Option<u32>, usize, usize)> {
    let bytes = text.as_bytes();
    let mut i = from;
    while i + 10 <= text.len() {
        // Byte-window only: slicing &str here panics when i+10
        // lands inside a multibyte char (Bengali/CJK/emoji notes).
        let Some(window) = text.get(i..i + 10) else {
            i += text[i..].chars().next().map_or(1, char::len_utf8);
            continue;
        };
        let shape = window.as_bytes()[4] == b'-'
            && window.as_bytes()[7] == b'-'
            && window
                .bytes()
                .enumerate()
                .all(|(n, b)| n == 4 || n == 7 || b.is_ascii_digit());
        if shape && let Some(day) = parse_day(window) {
            let mut end = i + 10;
            let mut minute = None;
            // Optional time: separator then HH:MM.
            let rest = &text[end..];
            let time_at = if rest.starts_with([' ', 'T']) { 1 } else { 0 };
            if rest.len() >= time_at + 5
                && let Some(candidate) = rest.get(time_at..time_at + 5)
            {
                let cb = candidate.as_bytes();
                if cb[2] == b':'
                    && cb
                        .iter()
                        .enumerate()
                        .all(|(n, b)| n == 2 || b.is_ascii_digit())
                    && let (Ok(hour), Ok(min)) =
                        (candidate[..2].parse::<u32>(), candidate[3..].parse::<u32>())
                    && hour < 24
                    && min < 60
                {
                    minute = Some(hour * 60 + min);
                    end += time_at + 5;
                }
            }
            let _ = bytes;
            return Some((day, minute, i, end));
        }
        i += text[i..].chars().next().map_or(1, char::len_utf8);
    }
    None
}

/// Parse open checkbox tasks with a due date from one note body.
/// Done (`[x]`) and cancelled (`[-]`) tasks never remind. Both
/// `📅 date` and `due:: date` spellings; code fences skipped.
pub fn parse_tasks(source: &str, body: &str) -> Vec<Reminder> {
    let mut out = Vec::new();
    let mut in_fence = false;
    for raw in body.lines() {
        let line = raw.trim();
        if line.starts_with("```") || line.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence || !(line.contains('📅') || line.to_lowercase().contains("due::")) {
            continue;
        }
        // Must be an open checkbox task.
        let Some(text) = open_task_text(line) else {
            continue;
        };
        let found = line
            .find('📅')
            .and_then(|at| find_datetime(line, at + '📅'.len_utf8()))
            .or_else(|| {
                // Offsets must come from the original string:
                // lowercasing can expand chars (İ) and shift them.
                line.char_indices()
                    .find(|(at, _)| line[*at..].to_lowercase().starts_with("due::"))
                    .and_then(|(at, _)| find_datetime(line, at + 5))
            });
        let Some((due_day, due_minute, _, _)) = found else {
            continue;
        };
        let title = clean_title(&text);
        if title.is_empty() {
            continue;
        }
        out.push(Reminder {
            id: hash_id(source, &title),
            title,
            due_day,
            due_minute,
            source: source.to_string(),
            kind: ReminderKind::Task,
        });
    }
    out
}

fn open_task_text(line: &str) -> Option<String> {
    let rest = line
        .strip_prefix("- ")
        .or_else(|| line.strip_prefix("* "))
        .or_else(|| line.strip_prefix("+ "))
        .unwrap_or(line);
    let rest = rest.strip_prefix('[')?;
    let (mark, tail) = rest.split_at_checked(1)?;
    if mark != " " {
        return None; // done / cancelled / in-progress markers
    }
    tail.strip_prefix(']').map(|text| text.trim().to_string())
}

/// Strip Tasks emoji metadata + inline fields from the title.
fn clean_title(text: &str) -> String {
    let mut title = text.to_string();
    for marker in ['📅', '⏳', '🛫', '➕', '✅', '❌', '🔁'] {
        if let Some(at) = title.find(marker) {
            // Drop the marker and a following date token.
            let after = at + marker.len_utf8();
            let tail = title[after..].trim_start();
            let skip = tail
                .split_whitespace()
                .next()
                .filter(|token| parse_day(token).is_some())
                .map_or(0, |token| tail.len() - tail[token.len()..].len());
            title = format!("{}{}", &title[..at], &tail[skip..]);
        }
    }
    // Case-insensitive search on the original: offsets from a
    // lowercased copy shift when lowercase expands (e.g. İ) and
    // truncate() would panic mid-char.
    if let Some(at) = title
        .char_indices()
        .find(|(at, _)| title[*at..].to_lowercase().starts_with("due::"))
        .map(|(at, _)| at)
    {
        title.truncate(at);
    }
    title.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Parse `.todo` board JSON: cards with a `due` date/datetime,
/// skipping completed and archived cards. Unknown fields are
/// ignored (the board format round-trips them; we only read).
pub fn parse_todo_board(source: &str, json: &str) -> Vec<Reminder> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(json) else {
        return Vec::new();
    };
    let Some(cards) = value.get("cards").and_then(|cards| cards.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for card in cards {
        if card.get("completed").is_some_and(|v| !v.is_null())
            || card.get("archived").and_then(|v| v.as_bool()) == Some(true)
        {
            continue;
        }
        let Some(title) = card.get("title").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(due) = card.get("due").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some((due_day, due_minute, _, _)) = find_datetime(due, 0) else {
            continue;
        };
        let title = title.trim().to_string();
        if title.is_empty() {
            continue;
        }
        out.push(Reminder {
            id: hash_id(source, &title),
            title,
            due_day,
            due_minute,
            source: source.to_string(),
            kind: ReminderKind::TodoCard,
        });
    }
    out
}

// ---- settings + state ------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReminderSettings {
    /// Fire this many minutes before the due time (0 = at due).
    #[serde(default)]
    pub lead_minutes: u32,
    /// Also send an OS notification (plugin settings row).
    /// Default off on Windows (v0.0.11 hotfix: OS notification
    /// show() is a suspect in the crash ~3s after vault open;
    /// users can still opt in). Persisted settings are kept.
    #[serde(default = "system_notifications_default")]
    pub system_notifications: bool,
    /// Hold firings during quiet hours (plugin settings row).
    #[serde(default = "yes")]
    pub quiet_hours_enabled: bool,
    /// Quiet window start/end, minute of day. Wraps midnight
    /// when start > end (default 22:00–07:00).
    #[serde(default = "quiet_start")]
    pub quiet_start_minute: u32,
    #[serde(default = "quiet_end")]
    pub quiet_end_minute: u32,
    /// Snooze length in minutes.
    #[serde(default = "snooze_default")]
    pub snooze_minutes: u32,
}

fn yes() -> bool {
    true
}
fn system_notifications_default() -> bool {
    !cfg!(windows)
}
fn quiet_start() -> u32 {
    22 * 60
}
fn quiet_end() -> u32 {
    7 * 60
}
fn snooze_default() -> u32 {
    60
}

impl Default for ReminderSettings {
    fn default() -> Self {
        Self {
            lead_minutes: 0,
            system_notifications: system_notifications_default(),
            quiet_hours_enabled: true,
            quiet_start_minute: quiet_start(),
            quiet_end_minute: quiet_end(),
            snooze_minutes: snooze_default(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ReminderState {
    #[serde(default = "one")]
    pub version: u32,
    #[serde(default)]
    pub settings: ReminderSettings,
    /// Dedupe keys already fired: `id@due_stamp#lead`.
    #[serde(default)]
    pub fired: Vec<String>,
    /// Reminder id -> stamp until which it is snoozed.
    #[serde(default)]
    pub snoozed_until: BTreeMap<String, i64>,
}

fn one() -> u32 {
    1
}

impl ReminderState {
    pub fn from_json(text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|error| error.to_string())
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".to_string())
    }

    pub fn snooze(&mut self, reminder_id: &str, now_stamp: i64) {
        let until = now_stamp + i64::from(self.settings.snooze_minutes.max(1));
        self.snoozed_until.insert(reminder_id.to_string(), until);
        // Un-fire so it can fire again after the snooze.
        let prefix = format!("{reminder_id}@");
        self.fired.retain(|key| !key.starts_with(&prefix));
    }
}

pub fn in_quiet_hours(settings: &ReminderSettings, minute: u32) -> bool {
    if !settings.quiet_hours_enabled {
        return false;
    }
    let (start, end) = (settings.quiet_start_minute, settings.quiet_end_minute);
    if start == end {
        return false;
    }
    if start < end {
        minute >= start && minute < end
    } else {
        minute >= start || minute < end
    }
}

/// Decide what fires at (`today`, `minute`). Mutates `state`:
/// fired keys are recorded (capped, oldest dropped), expired
/// snoozes cleared. Quiet hours and snooze defer without marking
/// fired. Overdue reminders still fire once (the app may have
/// been closed at the due time) — dedupe keeps it to once.
pub fn evaluate(
    reminders: &[Reminder],
    today: i64,
    minute: u32,
    state: &mut ReminderState,
) -> Vec<Reminder> {
    let now = stamp(today, minute);
    state.snoozed_until.retain(|_, until| *until > now);
    if in_quiet_hours(&state.settings, minute) {
        return Vec::new();
    }
    let lead = i64::from(state.settings.lead_minutes);
    let mut firing = Vec::new();
    for reminder in reminders {
        let trigger = reminder.due_stamp() - lead;
        if now < trigger {
            continue;
        }
        if state
            .snoozed_until
            .get(&reminder.id)
            .is_some_and(|until| now < *until)
        {
            continue;
        }
        let key = format!("{}@{}#{}", reminder.id, reminder.due_stamp(), lead);
        if state.fired.contains(&key) {
            continue;
        }
        state.fired.push(key);
        firing.push(reminder.clone());
    }
    // Cap the dedupe log; keys for long-past dues are useless.
    if state.fired.len() > 500 {
        let excess = state.fired.len() - 500;
        state.fired.drain(..excess);
    }
    firing.sort_by_key(|reminder| reminder.due_stamp());
    firing
}

/// Upcoming reminders (trigger within `within_minutes`, not yet
/// fired), for the dashboard list. Pure read, no state change.
pub fn upcoming(
    reminders: &[Reminder],
    today: i64,
    minute: u32,
    state: &ReminderState,
    within_minutes: i64,
) -> Vec<Reminder> {
    let now = stamp(today, minute);
    let lead = i64::from(state.settings.lead_minutes);
    let mut list: Vec<Reminder> = reminders
        .iter()
        .filter(|reminder| {
            let trigger = reminder.due_stamp() - lead;
            trigger > now && trigger - now <= within_minutes
        })
        .cloned()
        .collect();
    list.sort_by_key(|reminder| reminder.due_stamp());
    list
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn system_notifications_default_off_on_windows() {
        // v0.0.11 hotfix; persisted true still loads as true.
        assert_eq!(
            ReminderSettings::default().system_notifications,
            !cfg!(windows)
        );
        let loaded =
            ReminderState::from_json(r#"{"settings":{"system_notifications":true}}"#).unwrap();
        assert!(loaded.settings.system_notifications);
        let missing = ReminderState::from_json(r#"{"settings":{}}"#).unwrap();
        assert_eq!(missing.settings.system_notifications, !cfg!(windows));
    }

    #[test]
    fn multibyte_titles_do_not_panic() {
        // Regression: byte-window slicing panicked mid-char.
        let body = "- [ ] 日本語テスト বাংলা কাজ 📅 2027-01-15\n- [ ] İ İ İ due:: 2027-01-16\n";
        let reminders = parse_tasks("Tasks.md", body);
        assert_eq!(reminders.len(), 2);
    }

    #[test]
    fn parses_emoji_and_inline_due_skips_done() {
        let body = "- [ ] Submit assignment 📅 2027-01-15\n- [x] Done thing 📅 2027-01-15\n- [ ] Call advisor due:: 2027-01-16 09:30\n- [-] Cancelled 📅 2027-01-15\n- [ ] No date here\n```\n- [ ] Fenced 📅 2027-01-15\n```\n";
        let reminders = parse_tasks("Tasks.md", body);
        assert_eq!(reminders.len(), 2);
        assert_eq!(reminders[0].title, "Submit assignment");
        assert_eq!(reminders[0].due_minute, None);
        assert_eq!(reminders[1].title, "Call advisor");
        assert_eq!(reminders[1].due_minute, Some(9 * 60 + 30));
    }

    #[test]
    fn parses_todo_cards_skips_completed_archived() {
        let json = r#"{"version":1,"title":"Board","columns":[],"cards":[
            {"id":"1","title":"Pay fees","due":"2027-01-20"},
            {"id":"2","title":"Done card","due":"2027-01-20","completed":"2027-01-01"},
            {"id":"3","title":"Old card","due":"2027-01-20","archived":true},
            {"id":"4","title":"Timed","due":"2027-01-21T14:00"},
            {"id":"5","title":"No due"}
        ]}"#;
        let reminders = parse_todo_board("Board.todo", json);
        assert_eq!(reminders.len(), 2);
        assert_eq!(reminders[0].kind, ReminderKind::TodoCard);
        assert_eq!(reminders[1].due_minute, Some(14 * 60));
        assert!(parse_todo_board("B.todo", "not json").is_empty());
    }

    fn reminder(due_day: i64, minute: Option<u32>) -> Reminder {
        Reminder {
            id: "abc".into(),
            title: "Thing".into(),
            due_day,
            due_minute: minute,
            source: "Tasks.md".into(),
            kind: ReminderKind::Task,
        }
    }

    #[test]
    fn lead_time_dedupe_and_reschedule_rearm() {
        let day = parse_day("2027-01-15").unwrap();
        let mut state = ReminderState::default();
        state.settings.lead_minutes = 60;
        state.settings.quiet_hours_enabled = false;
        let due = reminder(day, Some(10 * 60));
        // 08:59: before trigger (09:00). 09:00: fires. Again: deduped.
        assert!(evaluate(std::slice::from_ref(&due), day, 8 * 60 + 59, &mut state).is_empty());
        assert_eq!(
            evaluate(std::slice::from_ref(&due), day, 9 * 60, &mut state).len(),
            1
        );
        assert!(evaluate(std::slice::from_ref(&due), day, 10 * 60, &mut state).is_empty());
        // Rescheduled to tomorrow: new dedupe key, fires then.
        let moved = reminder(day + 1, Some(10 * 60));
        assert!(evaluate(std::slice::from_ref(&moved), day, 12 * 60, &mut state).is_empty());
        assert_eq!(evaluate(&[moved], day + 1, 9 * 60, &mut state).len(), 1);
        // Overdue (app was closed) still fires once.
        let mut fresh = ReminderState::default();
        fresh.settings.quiet_hours_enabled = false;
        assert_eq!(evaluate(&[due], day + 2, 12 * 60, &mut fresh).len(), 1);
    }

    #[test]
    fn quiet_hours_wrap_and_defer_not_drop() {
        let day = parse_day("2027-01-15").unwrap();
        let mut state = ReminderState::default(); // quiet 22:00-07:00
        assert!(in_quiet_hours(&state.settings, 23 * 60));
        assert!(in_quiet_hours(&state.settings, 3 * 60));
        assert!(!in_quiet_hours(&state.settings, 12 * 60));
        let due = reminder(day, Some(23 * 60));
        // 23:30 is quiet: deferred, not marked fired.
        assert!(evaluate(std::slice::from_ref(&due), day, 23 * 60 + 30, &mut state).is_empty());
        assert!(state.fired.is_empty());
        // Next morning it fires (overdue once).
        assert_eq!(evaluate(&[due], day + 1, 7 * 60, &mut state).len(), 1);
        // Disabled quiet hours never hold.
        state.settings.quiet_hours_enabled = false;
        assert!(!in_quiet_hours(&state.settings, 23 * 60));
    }

    #[test]
    fn snooze_defers_and_refires() {
        let day = parse_day("2027-01-15").unwrap();
        let mut state = ReminderState::default();
        state.settings.quiet_hours_enabled = false;
        state.settings.snooze_minutes = 30;
        let due = reminder(day, Some(10 * 60));
        assert_eq!(
            evaluate(std::slice::from_ref(&due), day, 10 * 60, &mut state).len(),
            1
        );
        state.snooze("abc", stamp(day, 10 * 60));
        assert!(evaluate(std::slice::from_ref(&due), day, 10 * 60 + 15, &mut state).is_empty());
        assert_eq!(evaluate(&[due], day, 10 * 60 + 30, &mut state).len(), 1);
        let loaded = ReminderState::from_json(&state.to_json()).unwrap();
        assert_eq!(loaded.settings.snooze_minutes, 30);
    }

    #[test]
    fn date_only_due_is_nine_am_and_upcoming_window() {
        let day = parse_day("2027-01-15").unwrap();
        let mut state = ReminderState::default();
        state.settings.quiet_hours_enabled = false;
        let due = reminder(day, None);
        assert!(evaluate(std::slice::from_ref(&due), day, 8 * 60 + 59, &mut state).is_empty());
        assert_eq!(
            upcoming(std::slice::from_ref(&due), day, 8 * 60, &state, 120).len(),
            1
        );
        assert_eq!(evaluate(&[due], day, 9 * 60, &mut state).len(), 1);
    }
}
