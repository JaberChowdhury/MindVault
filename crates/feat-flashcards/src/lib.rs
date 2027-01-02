//! Flashcards + SM-2 spaced repetition, pure logic (no GPUI, no IO
//! beyond string (de)serialisation; the app owns files and paint).
//!
//! Cards are parsed from ordinary notes, three syntaxes:
//!
//! * `Q:: question` line followed by `A:: answer` line (answer may
//!   continue over following non-blank lines), or both on one line:
//!   `Q:: question A:: answer`.
//! * A line ending in `#flashcard`: the text before the tag is the
//!   front, the following non-blank lines are the back.
//! * Cloze deletions `{{c1::hidden}}` / `{{c1::hidden::hint}}`: one
//!   card per cloze number in the line; the front blanks that
//!   number (showing the hint if given), the back is the full line.
//!
//! Fenced code blocks are skipped. Scheduling state is keyed by a
//! stable card id (hash of source path + front + occurrence), so
//! editing an answer keeps its schedule; editing the question
//! starts a fresh card (honest SM-2 behaviour, stated in the UI).
//! Dates are day numbers (days since 1970-01-01) supplied by the
//! caller, so every function here is deterministic and testable.

pub mod apkg;
pub use apkg::{ImportedCard, ImportedDeck, export_apkg, import_apkg};

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

// ---- dates (day numbers) ---------------------------------------------------

/// Days since 1970-01-01 for a civil date (Howard Hinnant's
/// algorithm). Returns `None` for impossible dates.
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
    // Round-trip rejects overflow dates like 2026-02-31.
    (civil_from_day(days) == (year, month, day)).then_some(days)
}

/// Inverse of [`day_number`].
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

/// Parse `YYYY-MM-DD` (a trailing time part is ignored).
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

/// `YYYY-MM-DD` for a day number.
pub fn format_day(days: i64) -> String {
    let (year, month, day) = civil_from_day(days);
    format!("{year:04}-{month:02}-{day:02}")
}

// ---- cards -----------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CardKind {
    Qa,
    FlashcardTag,
    Cloze,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    /// Stable id: hash of source + front + occurrence in the note.
    pub id: String,
    pub front: String,
    pub back: String,
    /// Vault-relative source path (`Biology/Cells.md`).
    pub source: String,
    /// Top folder of the source, empty for vault-root notes.
    pub folder: String,
    /// Note tags, without `#`.
    pub tags: Vec<String>,
    pub kind: CardKind,
}

fn hash_id(source: &str, front: &str, occurrence: usize) -> String {
    // FNV-1a 64: stable across runs/platforms, no dependency.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in source
        .bytes()
        .chain([0])
        .chain(front.bytes())
        .chain([0])
        .chain(occurrence.to_string().bytes())
    {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn folder_of(source: &str) -> String {
    match source.rsplit_once('/') {
        Some((dir, _)) => dir.split('/').next().unwrap_or_default().to_string(),
        None => String::new(),
    }
}

/// Parse every card in one note body. `tags` are the note's tags
/// (frontmatter + inline, no `#`), attached to each card for deck
/// filtering. Code fences are skipped.
pub fn parse_note(source: &str, body: &str, tags: &[String]) -> Vec<Card> {
    let mut cards: Vec<Card> = Vec::new();
    let mut seen_fronts: BTreeMap<String, usize> = BTreeMap::new();
    let mut push = |front: String, back: String, kind: CardKind, cards: &mut Vec<Card>| {
        let front = front.trim().to_string();
        let back = back.trim().to_string();
        if front.is_empty() || back.is_empty() {
            return;
        }
        let occurrence = {
            let entry = seen_fronts.entry(front.clone()).or_insert(0);
            let n = *entry;
            *entry += 1;
            n
        };
        cards.push(Card {
            id: hash_id(source, &front, occurrence),
            front,
            back,
            source: source.to_string(),
            folder: folder_of(source),
            tags: tags.to_vec(),
            kind,
        });
    };

    let lines: Vec<&str> = body.lines().collect();
    let mut i = 0;
    let mut in_fence = false;
    while i < lines.len() {
        let line = lines[i].trim();
        if line.starts_with("```") || line.starts_with("~~~") {
            in_fence = !in_fence;
            i += 1;
            continue;
        }
        if in_fence || line.is_empty() {
            i += 1;
            continue;
        }
        // Q:: ... [A:: ...] with the answer possibly on later lines.
        if let Some(rest) = strip_marker(line, "Q::") {
            if let Some(at) = rest.find(" A::") {
                let (front, back) = rest.split_at(at);
                push(
                    front.to_string(),
                    back[4..].to_string(),
                    CardKind::Qa,
                    &mut cards,
                );
                i += 1;
                continue;
            }
            // Answer: the next A:: line plus its continuation lines.
            let mut j = i + 1;
            while j < lines.len() && lines[j].trim().is_empty() {
                j += 1;
            }
            if j < lines.len()
                && let Some(first) = strip_marker(lines[j].trim(), "A::")
            {
                let mut back = first.to_string();
                j += 1;
                while j < lines.len()
                    && !lines[j].trim().is_empty()
                    && strip_marker(lines[j].trim(), "Q::").is_none()
                {
                    back.push('\n');
                    back.push_str(lines[j].trim());
                    j += 1;
                }
                push(rest.to_string(), back, CardKind::Qa, &mut cards);
                i = j;
                continue;
            }
            i += 1;
            continue;
        }
        // Front #flashcard, back on the following non-blank lines.
        if let Some(front) = flashcard_front(line) {
            let mut back_lines = Vec::new();
            let mut j = i + 1;
            while j < lines.len() && !lines[j].trim().is_empty() {
                back_lines.push(lines[j].trim());
                j += 1;
            }
            if !back_lines.is_empty() {
                push(
                    front,
                    back_lines.join("\n"),
                    CardKind::FlashcardTag,
                    &mut cards,
                );
                i = j;
                continue;
            }
            // No back lines: fall through so cloze deletions on
            // the same line still parse.
        }
        // Cloze deletions anywhere in the line.
        for (front, back) in cloze_cards(line) {
            push(front, back, CardKind::Cloze, &mut cards);
        }
        i += 1;
    }
    cards
}

fn strip_marker<'a>(line: &'a str, marker: &str) -> Option<&'a str> {
    // Allow list/quote prefixes: "- Q:: ...", "> Q:: ...".
    let mut rest = line;
    loop {
        let trimmed = rest.trim_start_matches(['-', '*', '>', ' ']);
        if trimmed == rest {
            break;
        }
        rest = trimmed;
    }
    rest.strip_prefix(marker).map(str::trim)
}

fn flashcard_front(line: &str) -> Option<String> {
    let at = line.find("#flashcard")?;
    let after = &line[at + "#flashcard".len()..];
    // The tag must end the line (nested #flashcard/biology counts).
    let after = after.strip_prefix('/').map_or(after, |rest| {
        rest.trim_start_matches(|c: char| c.is_alphanumeric() || c == '-' || c == '_')
    });
    if !after.trim().is_empty() {
        return None;
    }
    let front = line[..at].trim().trim_end_matches(['-', '*', '>']).trim();
    (!front.is_empty()).then(|| front.to_string())
}

/// One (front, back) per cloze number in the line.
fn cloze_cards(line: &str) -> Vec<(String, String)> {
    // Collect (number, hidden, hint, span) for every {{cN::...}}.
    let mut spans: Vec<(u32, String, Option<String>, usize, usize)> = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0;
    while i + 4 < line.len() {
        if bytes[i] == b'{' && bytes[i + 1] == b'{' && bytes[i + 2] == b'c' {
            let mut j = i + 3;
            while j < line.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j > i + 3 && line[j..].starts_with("::") {
                if let Some(end) = line[j + 2..].find("}}") {
                    let inner = &line[j + 2..j + 2 + end];
                    let (hidden, hint) = match inner.split_once("::") {
                        Some((hidden, hint)) => (hidden, Some(hint.trim().to_string())),
                        None => (inner, None),
                    };
                    if let Ok(number) = line[i + 3..j].parse::<u32>() {
                        spans.push((number, hidden.trim().to_string(), hint, i, j + 2 + end + 2));
                    }
                    i = j + 2 + end + 2;
                    continue;
                }
            }
        }
        i += line[i..].chars().next().map_or(1, char::len_utf8);
    }
    if spans.is_empty() {
        return Vec::new();
    }
    let render = |blank: Option<u32>| -> String {
        let mut out = String::new();
        let mut last = 0;
        for (number, hidden, hint, start, end) in &spans {
            out.push_str(&line[last..*start]);
            if blank == Some(*number) {
                match hint {
                    Some(hint) if !hint.is_empty() => out.push_str(&format!("[{hint}]")),
                    _ => out.push_str("[...]"),
                }
            } else {
                out.push_str(hidden);
            }
            last = *end;
        }
        out.push_str(&line[last..]);
        out.trim().to_string()
    };
    let back = render(None);
    let mut numbers: Vec<u32> = spans.iter().map(|span| span.0).collect();
    numbers.sort_unstable();
    numbers.dedup();
    numbers
        .into_iter()
        .map(|number| (render(Some(number)), back.clone()))
        .collect()
}

// ---- SM-2 ------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grade {
    Again,
    Hard,
    Good,
    Easy,
}

impl Grade {
    pub const ALL: [Grade; 4] = [Grade::Again, Grade::Hard, Grade::Good, Grade::Easy];

    pub fn label(self) -> &'static str {
        match self {
            Grade::Again => "Again",
            Grade::Hard => "Hard",
            Grade::Good => "Good",
            Grade::Easy => "Easy",
        }
    }

    /// SM-2 quality 0..=5. Again is a lapse (q<3 resets the card).
    fn quality(self) -> f64 {
        match self {
            Grade::Again => 1.0,
            Grade::Hard => 3.0,
            Grade::Good => 4.0,
            Grade::Easy => 5.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Schedule {
    /// Easiness factor, SM-2 floor 1.3, starts at 2.5.
    pub easiness: f64,
    /// Consecutive successful repetitions.
    pub repetitions: u32,
    /// Current interval in days.
    pub interval_days: u32,
    /// Day number the card is next due.
    pub due_day: i64,
    pub lapses: u32,
    pub reviews: u32,
}

impl Schedule {
    pub fn new(today: i64) -> Self {
        Self {
            easiness: 2.5,
            repetitions: 0,
            interval_days: 0,
            due_day: today,
            lapses: 0,
            reviews: 0,
        }
    }

    /// Apply one review on `today`, returning the new schedule.
    /// Classic SM-2: intervals 1d, 6d, then previous × easiness;
    /// a lapse resets repetitions and re-dues the card today so it
    /// re-enters this session's queue.
    pub fn review(self, grade: Grade, today: i64) -> Self {
        let q = grade.quality();
        let easiness = (self.easiness + (0.1 - (5.0 - q) * (0.08 + (5.0 - q) * 0.02))).max(1.3);
        if grade == Grade::Again {
            return Self {
                easiness,
                repetitions: 0,
                interval_days: 0,
                due_day: today,
                lapses: self.lapses + 1,
                reviews: self.reviews + 1,
            };
        }
        let repetitions = self.repetitions + 1;
        let interval_days = match repetitions {
            1 => 1,
            2 => 6,
            _ => ((f64::from(self.interval_days.max(1)) * easiness).round() as u32).max(1),
        };
        Self {
            easiness,
            repetitions,
            interval_days,
            due_day: today + i64::from(interval_days),
            lapses: self.lapses,
            reviews: self.reviews + 1,
        }
    }
}

// ---- persisted state -------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FlashcardState {
    #[serde(default = "one")]
    pub version: u32,
    /// Card id -> schedule. Cards deleted from notes keep their
    /// entry (harmless; re-adding the card restores its schedule).
    #[serde(default)]
    pub schedules: BTreeMap<String, Schedule>,
    /// Include cloze cards in review (plugin settings row).
    #[serde(default = "yes")]
    pub include_cloze: bool,
}

fn one() -> u32 {
    1
}
fn yes() -> bool {
    true
}

impl Default for FlashcardState {
    fn default() -> Self {
        Self {
            version: 1,
            schedules: BTreeMap::new(),
            include_cloze: true,
        }
    }
}

impl FlashcardState {
    pub fn from_json(text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|error| error.to_string())
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".to_string())
    }

    pub fn schedule(&self, card: &Card, today: i64) -> Schedule {
        self.schedules
            .get(&card.id)
            .copied()
            .unwrap_or_else(|| Schedule::new(today))
    }

    pub fn is_new(&self, card: &Card) -> bool {
        !self.schedules.contains_key(&card.id)
    }

    pub fn grade(&mut self, card: &Card, grade: Grade, today: i64) -> Schedule {
        let next = self.schedule(card, today).review(grade, today);
        self.schedules.insert(card.id.clone(), next);
        next
    }
}

// ---- decks / due queue -----------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum DeckFilter {
    #[default]
    All,
    Tag(String),
    Folder(String),
}

impl DeckFilter {
    pub fn label(&self) -> String {
        match self {
            DeckFilter::All => "All decks".to_string(),
            DeckFilter::Tag(tag) => format!("#{tag}"),
            DeckFilter::Folder(folder) => {
                if folder.is_empty() {
                    "Vault root".to_string()
                } else {
                    folder.clone()
                }
            }
        }
    }

    pub fn matches(&self, card: &Card) -> bool {
        match self {
            DeckFilter::All => true,
            DeckFilter::Tag(tag) => card.tags.iter().any(|held| held.eq_ignore_ascii_case(tag)),
            DeckFilter::Folder(folder) => &card.folder == folder,
        }
    }
}

/// Cards due on or before `today` (new cards count as due),
/// oldest due first, then new cards, each group in source order.
pub fn due_cards<'a>(
    cards: &'a [Card],
    state: &FlashcardState,
    today: i64,
    filter: &DeckFilter,
) -> Vec<&'a Card> {
    let mut due: Vec<(&Card, i64, bool)> = cards
        .iter()
        .filter(|card| filter.matches(card))
        .filter(|card| state.include_cloze || card.kind != CardKind::Cloze)
        .filter_map(|card| {
            let schedule = state.schedules.get(&card.id);
            match schedule {
                Some(schedule) if schedule.due_day <= today => {
                    Some((card, schedule.due_day, false))
                }
                Some(_) => None,
                None => Some((card, today, true)),
            }
        })
        .collect();
    due.sort_by(|a, b| {
        (a.2, a.1, &a.0.source, &a.0.front).cmp(&(b.2, b.1, &b.0.source, &b.0.front))
    });
    due.into_iter().map(|(card, _, _)| card).collect()
}

pub fn due_count(cards: &[Card], state: &FlashcardState, today: i64, filter: &DeckFilter) -> usize {
    due_cards(cards, state, today, filter).len()
}

/// Distinct deck names present in the cards: (tags, folders),
/// sorted, for the filter chips.
pub fn decks(cards: &[Card]) -> (Vec<String>, Vec<String>) {
    let mut tags: Vec<String> = Vec::new();
    let mut folders: Vec<String> = Vec::new();
    for card in cards {
        for tag in &card.tags {
            if !tags.iter().any(|held| held.eq_ignore_ascii_case(tag)) {
                tags.push(tag.clone());
            }
        }
        if !folders.contains(&card.folder) {
            folders.push(card.folder.clone());
        }
    }
    tags.sort_by_key(|tag| tag.to_lowercase());
    folders.sort();
    (tags, folders)
}

// ---- Anki export -----------------------------------------------------------

/// Anki-importable CSV (front, back, tags) with Anki's header
/// directives. Kept alongside the real `.apkg` export
/// ([`export_apkg`]) for tools that prefer plain text.
pub fn anki_csv(cards: &[Card]) -> String {
    let mut out = String::from("#separator:comma\n#html:false\n#columns:Front,Back,Tags\n");
    for card in cards {
        let mut tags: Vec<String> = card.tags.iter().map(|tag| tag.replace(' ', "_")).collect();
        if !card.folder.is_empty() {
            tags.push(card.folder.replace(' ', "_"));
        }
        out.push_str(&csv_field(&card.front));
        out.push(',');
        out.push_str(&csv_field(&card.back));
        out.push(',');
        out.push_str(&csv_field(&tags.join(" ")));
        out.push('\n');
    }
    out
}

fn csv_field(text: &str) -> String {
    if text.contains([',', '"', '\n']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_string()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn cloze_scan_survives_multibyte_lines() {
        // Regression: &line[i..i+2] panicked mid-char on Bengali /
        // emoji lines, crashing the app from the reminder snapshot.
        let cards = parse_note("n.md", "বাংলা নোট 🎓 {{c1::ঢাকা}} শহর\n日本語テスト\n", &[]);
        assert_eq!(cards.len(), 1);
        assert!(cards[0].front.contains("[...]"));
    }

    #[test]
    fn dates_round_trip_and_reject_impossible() {
        assert_eq!(parse_day("1970-01-01"), Some(0));
        assert_eq!(format_day(0), "1970-01-01");
        let day = parse_day("2026-12-26").unwrap();
        assert_eq!(format_day(day), "2026-12-26");
        assert_eq!(parse_day("2026-02-31"), None);
        assert_eq!(
            parse_day("2024-02-29").map(format_day).as_deref(),
            Some("2024-02-29")
        );
        assert_eq!(parse_day("not a date"), None);
    }

    #[test]
    fn parses_qa_block_inline_and_list_prefix() {
        let body = "Q:: What is 2+2?\nA:: Four\n(yes really)\n\n- Q:: Capital of France? A:: Paris\n\nQ:: orphan with no answer\n\nSome prose.\n";
        let cards = parse_note("Maths.md", body, &["maths".to_string()]);
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0].front, "What is 2+2?");
        assert_eq!(cards[0].back, "Four\n(yes really)");
        assert_eq!(cards[1].back, "Paris");
        assert_eq!(cards[0].tags, ["maths"]);
        assert_eq!(cards[0].folder, "");
    }

    #[test]
    fn parses_flashcard_tag_and_skips_fences() {
        let body = "Mitochondria function #flashcard\nProduces ATP\nvia respiration\n\n```\nQ:: in code\nA:: skipped\n```\n\nNested #flashcard/biology\nBack line\n";
        let cards = parse_note("Bio/Cells.md", body, &[]);
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0].front, "Mitochondria function");
        assert_eq!(cards[0].back, "Produces ATP\nvia respiration");
        assert_eq!(cards[0].folder, "Bio");
        assert_eq!(cards[1].front, "Nested");
    }

    #[test]
    fn parses_cloze_per_number_with_hint() {
        let body = "The {{c1::mitochondria}} makes {{c2::ATP::energy currency}}.\n";
        let cards = parse_note("Bio.md", body, &[]);
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0].front, "The [...] makes ATP.");
        assert_eq!(cards[1].front, "The mitochondria makes [energy currency].");
        assert_eq!(cards[0].back, "The mitochondria makes ATP.");
        assert_eq!(cards[0].kind, CardKind::Cloze);
    }

    #[test]
    fn ids_stable_across_answer_edits_not_question_edits() {
        let a = parse_note("N.md", "Q:: one?\nA:: first\n", &[]);
        let b = parse_note("N.md", "Q:: one?\nA:: edited\n", &[]);
        let c = parse_note("N.md", "Q:: changed?\nA:: first\n", &[]);
        assert_eq!(a[0].id, b[0].id);
        assert_ne!(a[0].id, c[0].id);
    }

    #[test]
    fn sm2_intervals_easiness_and_lapse() {
        let today = parse_day("2026-12-26").unwrap();
        let mut s = Schedule::new(today);
        s = s.review(Grade::Good, today);
        assert_eq!(
            (s.repetitions, s.interval_days, s.due_day),
            (1, 1, today + 1)
        );
        s = s.review(Grade::Good, today + 1);
        assert_eq!((s.repetitions, s.interval_days), (2, 6));
        let ef = s.easiness;
        s = s.review(Grade::Easy, today + 7);
        assert!(s.easiness > ef, "easy raises easiness");
        assert_eq!(s.interval_days, (6.0 * s.easiness).round() as u32);
        // Hard lowers easiness but still advances.
        let hard = Schedule::new(today).review(Grade::Hard, today);
        assert!(hard.easiness < 2.5 && hard.interval_days == 1);
        // Again lapses: reset, due today again, easiness floored.
        let lapsed = s.review(Grade::Again, today + 30);
        assert_eq!(
            (lapsed.repetitions, lapsed.interval_days, lapsed.due_day),
            (0, 0, today + 30)
        );
        assert_eq!(lapsed.lapses, 1);
        let mut floor = Schedule::new(today);
        for _ in 0..20 {
            floor = floor.review(Grade::Again, today);
        }
        assert!(floor.easiness >= 1.3);
    }

    #[test]
    fn due_queue_filters_and_orders() {
        let today = 20_000;
        let cards = parse_note(
            "Bio/Cells.md",
            "Q:: a?\nA:: 1\n\nQ:: b?\nA:: 2\n\nThe {{c1::x}} y.\n",
            &["exam".to_string()],
        );
        let mut state = FlashcardState::default();
        // a reviewed Good yesterday: due today. b reviewed: due later.
        state.grade(&cards[0], Grade::Good, today - 1);
        state.grade(&cards[1], Grade::Good, today);
        let due = due_cards(&cards, &state, today, &DeckFilter::All);
        assert_eq!(due.len(), 2, "a (due) + cloze (new)");
        assert_eq!(due[0].front, "a?");
        assert_eq!(
            due_count(&cards, &state, today, &DeckFilter::Tag("EXAM".into())),
            2
        );
        assert_eq!(
            due_count(&cards, &state, today, &DeckFilter::Folder("Bio".into())),
            2
        );
        assert_eq!(
            due_count(&cards, &state, today, &DeckFilter::Folder("Chem".into())),
            0
        );
        state.include_cloze = false;
        assert_eq!(due_count(&cards, &state, today, &DeckFilter::All), 1);
        let (tags, folders) = decks(&cards);
        assert_eq!(tags, ["exam"]);
        assert_eq!(folders, ["Bio"]);
    }

    #[test]
    fn state_json_round_trip_and_anki_csv_quoting() {
        let cards = parse_note(
            "Bio/Cells.md",
            "Q:: a, b?\nA:: \"quoted\"\n",
            &["exam prep".into()],
        );
        let mut state = FlashcardState::default();
        state.grade(&cards[0], Grade::Easy, 100);
        let loaded = FlashcardState::from_json(&state.to_json()).unwrap();
        assert_eq!(loaded, state);
        let csv = anki_csv(&cards);
        assert!(csv.starts_with("#separator:comma\n"));
        assert!(csv.contains("\"a, b?\",\"\"\"quoted\"\"\",exam_prep Bio"));
    }
}
