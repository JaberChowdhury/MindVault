//! Study mode, pure logic (no GPUI, no IO beyond string
//! (de)serialisation): exam countdowns from note frontmatter or a
//! settings list, syllabus checklists, revision-due assembly, and
//! a pomodoro timer state machine driven by injected seconds.
//!
//! Dates are day numbers (days since 1970-01-01) supplied by the
//! caller. Frontmatter exam syntax, in any note:
//!
//! ```yaml
//! ---
//! subject: DBMS          # optional; falls back to course/title
//! exam: 2027-01-15       # also exam_date / exam-date
//! ---
//! ```
//!
//! A syllabus is any note with `- [ ]` / `- [x]` checklist lines;
//! progress is done/total. Revision-due combines flashcards due
//! (a count from the flashcards crate), exams within a fortnight,
//! unfinished syllabi and stale notes (by last-modified day — the
//! app labels it as such; there is no per-note "last studied"
//! tracking and this crate does not pretend otherwise).

use serde::{Deserialize, Serialize};

// ---- dates (day numbers; same scheme as feat-flashcards) -------------------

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
    let text = text.trim().trim_matches(['"', '\'']);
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

// ---- exams -----------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Exam {
    pub subject: String,
    /// Day number of the exam.
    pub day: i64,
    /// Vault-relative note it came from, or "settings".
    pub source: String,
}

impl Exam {
    pub fn days_left(&self, today: i64) -> i64 {
        self.day - today
    }

    pub fn countdown_label(&self, today: i64) -> String {
        match self.days_left(today) {
            0 => "today".to_string(),
            1 => "tomorrow".to_string(),
            n if n > 1 => format!("in {n} days"),
            -1 => "yesterday".to_string(),
            n => format!("{} days ago", -n),
        }
    }
}

/// Extract an exam from a note's raw frontmatter block (fences
/// included, as the index stores it). `title` is the fallback
/// subject. Only flat `key: value` lines are read — nested YAML
/// exam lists are out of scope and simply do not parse.
pub fn exam_from_frontmatter(source: &str, title: &str, frontmatter: &str) -> Option<Exam> {
    let mut subject: Option<String> = None;
    let mut day: Option<i64> = None;
    for line in frontmatter.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim().to_lowercase();
        let value = value.trim().trim_matches(['"', '\'']);
        match key.as_str() {
            "subject" | "course" if subject.is_none() && !value.is_empty() => {
                subject = Some(value.to_string());
            }
            "exam" | "exam_date" | "exam-date" if day.is_none() => {
                day = parse_day(value);
            }
            _ => {}
        }
    }
    day.map(|day| Exam {
        subject: subject.unwrap_or_else(|| title.to_string()),
        day,
        source: source.to_string(),
    })
}

/// Merge frontmatter exams with the settings list, de-duplicated
/// by (subject, day), soonest first. Past exams are kept (the UI
/// dims them) but sort after upcoming ones.
pub fn merge_exams(mut exams: Vec<Exam>, today: i64) -> Vec<Exam> {
    exams.sort_by(|a, b| {
        (a.subject.to_lowercase(), a.day).cmp(&(b.subject.to_lowercase(), b.day))
    });
    exams.dedup_by(|a, b| a.subject.eq_ignore_ascii_case(&b.subject) && a.day == b.day);
    exams.sort_by_key(|exam| (exam.day < today, exam.day));
    exams
}

// ---- syllabus checklists ---------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChecklistItem {
    pub text: String,
    pub done: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Syllabus {
    pub source: String,
    pub title: String,
    pub items: Vec<ChecklistItem>,
}

impl Syllabus {
    pub fn done(&self) -> usize {
        self.items.iter().filter(|item| item.done).count()
    }

    pub fn total(&self) -> usize {
        self.items.len()
    }

    /// 0..=100, integer percent.
    pub fn percent(&self) -> usize {
        if self.items.is_empty() {
            0
        } else {
            self.done() * 100 / self.items.len()
        }
    }

    pub fn next_open(&self) -> Option<&str> {
        self.items
            .iter()
            .find(|item| !item.done)
            .map(|item| item.text.as_str())
    }
}

/// Parse `- [ ]` / `- [x]` lines (also `*`, `+`, numbered, and
/// indented). Code fences are skipped.
pub fn parse_checklist(source: &str, title: &str, body: &str) -> Option<Syllabus> {
    let mut items = Vec::new();
    let mut in_fence = false;
    for raw in body.lines() {
        let line = raw.trim();
        if line.starts_with("```") || line.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let Some(rest) = checklist_rest(line) else {
            continue;
        };
        let (mark, text) = rest.split_at(1);
        let text = text.strip_prefix(']').unwrap_or(text).trim();
        if text.is_empty() {
            continue;
        }
        items.push(ChecklistItem {
            text: text.to_string(),
            done: matches!(mark, "x" | "X"),
        });
    }
    (!items.is_empty()).then(|| Syllabus {
        source: source.to_string(),
        title: title.to_string(),
        items,
    })
}

fn checklist_rest(line: &str) -> Option<&str> {
    // Strip a list marker: -, *, +, or "1." / "1)".
    let rest = if let Some(rest) = line
        .strip_prefix("- ")
        .or_else(|| line.strip_prefix("* "))
        .or_else(|| line.strip_prefix("+ "))
    {
        rest
    } else {
        let digits = line.chars().take_while(char::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        line[digits..]
            .strip_prefix(". ")
            .or_else(|| line[digits..].strip_prefix(") "))?
    };
    let rest = rest.strip_prefix('[')?;
    let (mark, tail) = rest.split_at_checked(1)?;
    if !matches!(mark, " " | "x" | "X") {
        return None;
    }
    tail.strip_prefix(']').map(|_| rest)
}

// ---- revision due ----------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RevisionItem {
    pub title: String,
    pub detail: String,
    pub source: Option<String>,
    /// Lower sorts first.
    pub priority: u8,
}

/// A note the caller considers stale (last modified long ago).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StaleNote {
    pub source: String,
    pub title: String,
    pub modified_day: i64,
}

/// Assemble the revision list: flashcards due, exams within
/// `exam_window_days`, unfinished syllabi, then stale notes
/// (untouched for `stale_after_days`, oldest first, capped).
pub fn revision_due(
    flashcards_due: usize,
    exams: &[Exam],
    syllabi: &[Syllabus],
    stale: &[StaleNote],
    today: i64,
    exam_window_days: i64,
    stale_after_days: i64,
) -> Vec<RevisionItem> {
    let mut items = Vec::new();
    if flashcards_due > 0 {
        items.push(RevisionItem {
            title: format!("{flashcards_due} flashcard(s) due"),
            detail: "Spaced repetition review is waiting".to_string(),
            source: None,
            priority: 0,
        });
    }
    for exam in exams {
        let left = exam.days_left(today);
        if (0..=exam_window_days).contains(&left) {
            items.push(RevisionItem {
                title: format!("{} exam {}", exam.subject, exam.countdown_label(today)),
                detail: format!("Exam on {}", format_day(exam.day)),
                source: (exam.source != "settings").then(|| exam.source.clone()),
                priority: 1,
            });
        }
    }
    for syllabus in syllabi {
        if syllabus.done() < syllabus.total() {
            items.push(RevisionItem {
                title: format!(
                    "{} syllabus {}% done",
                    syllabus.title,
                    syllabus.percent()
                ),
                detail: match syllabus.next_open() {
                    Some(next) => format!("Next: {next}"),
                    None => String::new(),
                },
                source: Some(syllabus.source.clone()),
                priority: 2,
            });
        }
    }
    let mut stale: Vec<&StaleNote> = stale
        .iter()
        .filter(|note| today - note.modified_day >= stale_after_days)
        .collect();
    stale.sort_by_key(|note| note.modified_day);
    for note in stale.into_iter().take(10) {
        items.push(RevisionItem {
            title: note.title.clone(),
            detail: format!(
                "Not modified in {} days (last-modified, not last-studied)",
                today - note.modified_day
            ),
            source: Some(note.source.clone()),
            priority: 3,
        });
    }
    items.sort_by_key(|item| item.priority);
    items
}

// ---- pomodoro --------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Idle,
    Focus,
    Break,
    LongBreak,
}

impl Phase {
    pub fn label(self) -> &'static str {
        match self {
            Phase::Idle => "Idle",
            Phase::Focus => "Focus",
            Phase::Break => "Break",
            Phase::LongBreak => "Long break",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PomodoroConfig {
    pub focus_secs: u64,
    pub break_secs: u64,
    pub long_break_secs: u64,
    /// Long break after this many focus sessions.
    pub long_break_every: u32,
}

impl Default for PomodoroConfig {
    fn default() -> Self {
        Self {
            focus_secs: 25 * 60,
            break_secs: 5 * 60,
            long_break_secs: 15 * 60,
            long_break_every: 4,
        }
    }
}

impl PomodoroConfig {
    pub fn duration(&self, phase: Phase) -> u64 {
        match phase {
            Phase::Idle => 0,
            Phase::Focus => self.focus_secs,
            Phase::Break => self.break_secs,
            Phase::LongBreak => self.long_break_secs,
        }
    }
}

/// What a `tick` finished, for the app to toast/notify.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PomodoroEvent {
    FocusComplete { completed: u32 },
    BreakComplete,
}

/// Timer state machine. Time is injected as monotonic seconds
/// (the app passes its own clock), so pause/resume and phase
/// transitions are exact and testable. `note` ties a focus
/// session to the note it was started from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pomodoro {
    pub config: PomodoroConfig,
    pub phase: Phase,
    pub running: bool,
    /// Seconds left when paused / at phase start.
    pub remaining_secs: u64,
    /// Deadline (injected clock) while running.
    #[serde(skip)]
    pub deadline: Option<u64>,
    pub completed_focus: u32,
    pub note: Option<String>,
    /// Advance to the break automatically when focus ends
    /// (plugin settings row); off = stop and wait.
    pub auto_break: bool,
}

impl Default for Pomodoro {
    fn default() -> Self {
        Self {
            config: PomodoroConfig::default(),
            phase: Phase::Idle,
            running: false,
            remaining_secs: 0,
            deadline: None,
            completed_focus: 0,
            note: None,
            auto_break: true,
        }
    }
}

impl Pomodoro {
    pub fn start_focus(&mut self, now: u64, note: Option<String>) {
        self.phase = Phase::Focus;
        self.note = note;
        self.remaining_secs = self.config.focus_secs;
        self.deadline = Some(now + self.remaining_secs);
        self.running = true;
    }

    pub fn pause(&mut self, now: u64) {
        if self.running {
            self.remaining_secs = self.remaining(now);
            self.deadline = None;
            self.running = false;
        }
    }

    pub fn resume(&mut self, now: u64) {
        if !self.running && self.phase != Phase::Idle {
            self.deadline = Some(now + self.remaining_secs);
            self.running = true;
        }
    }

    pub fn reset(&mut self) {
        self.phase = Phase::Idle;
        self.running = false;
        self.remaining_secs = 0;
        self.deadline = None;
        self.note = None;
    }

    pub fn remaining(&self, now: u64) -> u64 {
        match (self.running, self.deadline) {
            (true, Some(deadline)) => deadline.saturating_sub(now),
            _ => self.remaining_secs,
        }
    }

    /// Advance the machine. Returns an event when a phase ended
    /// at or before `now`; the next phase starts from `now` (no
    /// catch-up debt after the app slept).
    pub fn tick(&mut self, now: u64) -> Option<PomodoroEvent> {
        if !self.running || self.remaining(now) > 0 {
            return None;
        }
        match self.phase {
            Phase::Focus => {
                self.completed_focus += 1;
                let completed = self.completed_focus;
                if self.auto_break {
                    let every = self.config.long_break_every.max(1);
                    self.phase = if completed % every == 0 {
                        Phase::LongBreak
                    } else {
                        Phase::Break
                    };
                    self.remaining_secs = self.config.duration(self.phase);
                    self.deadline = Some(now + self.remaining_secs);
                } else {
                    self.phase = Phase::Idle;
                    self.running = false;
                    self.remaining_secs = 0;
                    self.deadline = None;
                }
                Some(PomodoroEvent::FocusComplete { completed })
            }
            Phase::Break | Phase::LongBreak => {
                self.phase = Phase::Idle;
                self.running = false;
                self.remaining_secs = 0;
                self.deadline = None;
                Some(PomodoroEvent::BreakComplete)
            }
            Phase::Idle => None,
        }
    }
}

pub fn format_mm_ss(secs: u64) -> String {
    format!("{:02}:{:02}", secs / 60, secs % 60)
}

// ---- persisted settings ----------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StudySettings {
    #[serde(default = "one")]
    pub version: u32,
    /// Exams added in settings (frontmatter exams are read live).
    #[serde(default)]
    pub exams: Vec<Exam>,
    #[serde(default)]
    pub pomodoro: Pomodoro,
}

fn one() -> u32 {
    1
}

impl Default for StudySettings {
    fn default() -> Self {
        Self {
            version: 1,
            exams: Vec::new(),
            pomodoro: Pomodoro::default(),
        }
    }
}

impl StudySettings {
    pub fn from_json(text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|error| error.to_string())
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".to_string())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn exam_frontmatter_and_countdown() {
        let today = parse_day("2026-12-26").unwrap();
        let exam = exam_from_frontmatter(
            "DBMS.md",
            "DBMS notes",
            "---\nsubject: DBMS\nexam: 2027-01-15\ntags: [exam]\n---\n",
        )
        .unwrap();
        assert_eq!(exam.subject, "DBMS");
        assert_eq!(exam.days_left(today), 20);
        assert_eq!(exam.countdown_label(today), "in 20 days");
        assert_eq!(exam.countdown_label(exam.day), "today");
        // Fallbacks: course, then title; exam_date spelling.
        let other = exam_from_frontmatter("OS.md", "OS", "---\nexam_date: \"2027-01-02\"\n---\n")
            .unwrap();
        assert_eq!(other.subject, "OS");
        assert!(exam_from_frontmatter("X.md", "X", "---\ntags: [a]\n---\n").is_none());
        let merged = merge_exams(vec![exam.clone(), exam, other], today);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].subject, "OS", "soonest first");
    }

    #[test]
    fn checklist_progress_skips_fences() {
        let body = "# Syllabus\n- [x] Normalisation\n- [ ] Indexing\n  - [X] B-trees\n1. [ ] Transactions\n```\n- [ ] not real\n```\n- plain bullet\n";
        let syllabus = parse_checklist("DBMS.md", "DBMS", body).unwrap();
        assert_eq!((syllabus.done(), syllabus.total(), syllabus.percent()), (2, 4, 50));
        assert_eq!(syllabus.next_open(), Some("Indexing"));
        assert!(parse_checklist("X.md", "X", "no tasks here").is_none());
    }

    #[test]
    fn revision_due_prioritises_and_caps_stale() {
        let today = parse_day("2026-12-26").unwrap();
        let exams = vec![Exam {
            subject: "DBMS".into(),
            day: today + 3,
            source: "DBMS.md".into(),
        }];
        let syllabi = vec![parse_checklist("DBMS.md", "DBMS", "- [ ] Indexing\n").unwrap()];
        let stale: Vec<StaleNote> = (0..15)
            .map(|n| StaleNote {
                source: format!("Old{n}.md"),
                title: format!("Old {n}"),
                modified_day: today - 30 - n,
            })
            .collect();
        let items = revision_due(5, &exams, &syllabi, &stale, today, 14, 14);
        assert_eq!(items[0].priority, 0);
        assert!(items[0].title.contains("5 flashcard"));
        assert_eq!(items[1].priority, 1);
        assert_eq!(items[2].priority, 2);
        assert_eq!(items.iter().filter(|i| i.priority == 3).count(), 10);
        assert!(revision_due(0, &[], &[], &[], today, 14, 14).is_empty());
    }

    #[test]
    fn pomodoro_focus_break_long_break_and_pause() {
        let mut pomo = Pomodoro {
            config: PomodoroConfig {
                focus_secs: 100,
                break_secs: 10,
                long_break_secs: 30,
                long_break_every: 2,
            },
            ..Pomodoro::default()
        };
        pomo.start_focus(0, Some("DBMS.md".into()));
        assert_eq!(pomo.remaining(40), 60);
        pomo.pause(40);
        assert_eq!(pomo.remaining(10_000), 60, "paused clock does not run");
        assert_eq!(pomo.tick(10_000), None);
        pomo.resume(1000);
        assert_eq!(pomo.tick(1059), None);
        assert_eq!(
            pomo.tick(1060),
            Some(PomodoroEvent::FocusComplete { completed: 1 })
        );
        assert_eq!(pomo.phase, Phase::Break);
        assert_eq!(pomo.remaining(1060), 10);
        assert_eq!(pomo.tick(1070), Some(PomodoroEvent::BreakComplete));
        assert_eq!(pomo.phase, Phase::Idle);
        // Second focus earns the long break.
        pomo.start_focus(2000, None);
        assert_eq!(
            pomo.tick(2100),
            Some(PomodoroEvent::FocusComplete { completed: 2 })
        );
        assert_eq!(pomo.phase, Phase::LongBreak);
        pomo.reset();
        assert_eq!(pomo.phase, Phase::Idle);
        assert_eq!(format_mm_ss(25 * 60), "25:00");
    }

    #[test]
    fn pomodoro_without_auto_break_stops() {
        let mut pomo = Pomodoro {
            config: PomodoroConfig {
                focus_secs: 5,
                ..PomodoroConfig::default()
            },
            auto_break: false,
            ..Pomodoro::default()
        };
        pomo.start_focus(0, None);
        assert!(pomo.tick(5).is_some());
        assert_eq!(pomo.phase, Phase::Idle);
        assert!(!pomo.running);
        let settings = StudySettings::from_json(&StudySettings::default().to_json()).unwrap();
        assert_eq!(settings, StudySettings::default());
    }
}
