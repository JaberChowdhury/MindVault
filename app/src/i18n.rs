//! Internationalisation: interface-string extraction, first locales,
//! and locale-aware date/number formatting (Wave 14).
//!
//! Strings live in `app/locales/<code>.toml` — one flat
//! `key = "value"` per line, `{name}` placeholders filled by
//! [`tf`] — and are embedded with `include_str!`, so a translator
//! edits a locale file and never touches Rust. English is the
//! source of truth: a key missing from another locale falls back
//! to English, and a key missing everywhere renders as the key
//! itself (visible in the UI, never a panic or a blank).
//!
//! Wired surfaces today: the settings nav/headers, the language
//! picker (Settings → General), the About/updates/changelog tab,
//! and the ribbon + window-control tooltips. Long-tail surfaces
//! (editor, dialogs, command titles beyond the pinned aliases in
//! the locale files) still paint English until their strings are
//! extracted key by key — the framework, fallback and coverage
//! test are what make that incremental instead of a rewrite.

use std::collections::BTreeMap;
use std::sync::OnceLock;

/// The user's language choice. `System` follows the OS locale
/// (`LC_ALL`/`LC_MESSAGES`/`LANG`); the rest pin a language.
/// Persisted by [`Locale::id`] in the global state file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Locale {
    #[default]
    System,
    En,
    Bn,
    Es,
    De,
}

impl Locale {
    pub const ALL: &'static [Self] = &[Self::System, Self::En, Self::Bn, Self::Es, Self::De];

    /// Stable persisted id.
    pub fn id(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::En => "en",
            Self::Bn => "bn",
            Self::Es => "es",
            Self::De => "de",
        }
    }

    /// Picker label: each language names itself (plus "System",
    /// which the settings row localises separately when needed).
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::En => "English",
            Self::Bn => "বাংলা",
            Self::Es => "Español",
            Self::De => "Deutsch",
        }
    }

    /// Parse a persisted id; unknown ids (a locale removed in a
    /// later build, a hand-edited state file) fall back to System
    /// rather than failing the restore.
    pub fn from_id(id: &str) -> Self {
        Self::ALL
            .iter()
            .copied()
            .find(|locale| locale.id() == id)
            .unwrap_or(Self::System)
    }

    /// The concrete language to paint with: `System` resolved
    /// against the environment, everything else itself.
    pub fn resolved(self) -> Self {
        match self {
            Self::System => detect_system_locale(),
            other @ (Self::En | Self::Bn | Self::Es | Self::De) => other,
        }
    }
}

/// Resolve the OS locale from the POSIX variables, in precedence
/// order. `bn_BD.UTF-8`, `es-ES`, `de_DE@euro` all parse by their
/// language subtag; anything unrecognised (including `C`/`POSIX`)
/// is English, the fallback language.
fn detect_system_locale() -> Locale {
    let vars: Vec<String> = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .collect();
    detect_from(vars.iter().map(String::as_str))
}

/// [`detect_system_locale`] over explicit values, for tests.
fn detect_from<'a>(vars: impl Iterator<Item = &'a str>) -> Locale {
    for value in vars {
        let lang = value
            .split(['_', '-', '.', '@'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        match lang.as_str() {
            "bn" => return Locale::Bn,
            "es" => return Locale::Es,
            "de" => return Locale::De,
            "en" => return Locale::En,
            // C / POSIX / empty / unsupported: keep looking at the
            // next variable, then fall through to English.
            _ => {}
        }
    }
    Locale::En
}

// ---- string tables ---------------------------------------------------------

const EN_TOML: &str = include_str!("../locales/en.toml");
const BN_TOML: &str = include_str!("../locales/bn.toml");
const ES_TOML: &str = include_str!("../locales/es.toml");
const DE_TOML: &str = include_str!("../locales/de.toml");

type Table = BTreeMap<String, String>;

fn table(locale: Locale) -> &'static Table {
    static EN: OnceLock<Table> = OnceLock::new();
    static BN: OnceLock<Table> = OnceLock::new();
    static ES: OnceLock<Table> = OnceLock::new();
    static DE: OnceLock<Table> = OnceLock::new();
    match locale.resolved() {
        Locale::Bn => BN.get_or_init(|| parse_locale(BN_TOML)),
        Locale::Es => ES.get_or_init(|| parse_locale(ES_TOML)),
        Locale::De => DE.get_or_init(|| parse_locale(DE_TOML)),
        Locale::System | Locale::En => EN.get_or_init(|| parse_locale(EN_TOML)),
    }
}

/// Parse one locale file: `#` comments and blank lines ignored,
/// `key = "value"` with `\"`, `\\` and `\n` escapes. Malformed
/// lines are skipped (a translator's typo loses one string to the
/// English fallback, not the whole table).
pub fn parse_locale(text: &str) -> Table {
    let mut table = Table::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, rest)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let rest = rest.trim();
        let Some(quoted) = rest.strip_prefix('"').and_then(|r| r.strip_suffix('"')) else {
            continue;
        };
        if key.is_empty() {
            continue;
        }
        let mut value = String::with_capacity(quoted.len());
        let mut chars = quoted.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.next() {
                    Some('n') => value.push('\n'),
                    Some(other) => value.push(other),
                    None => value.push('\\'),
                }
            } else {
                value.push(ch);
            }
        }
        table.insert(key.to_string(), value);
    }
    table
}

/// Look `key` up in an explicit table, then English, then the key
/// itself. Split from [`t`] so the fallback chain is testable
/// without touching the embedded tables.
fn lookup<'a>(primary: &'a Table, key: &'a str) -> &'a str {
    primary
        .get(key)
        .map(String::as_str)
        .or_else(|| table(Locale::En).get(key).map(String::as_str))
        .unwrap_or(key)
}

/// The interface string for `key` in `locale`, English fallback.
/// Returns `&'static str` (the tables are process-lifetime), so
/// call sites that took string literals keep their shape.
pub fn t(locale: Locale, key: &'static str) -> &'static str {
    lookup(table(locale), key)
}

/// Like [`t`], but `fallback` (usually the English literal already
/// at the call site) wins over rendering the raw key — for
/// surfaces like pinned-command tooltips whose titles come from a
/// registry and are only sometimes extracted.
#[allow(dead_code)]
pub fn t_or(locale: Locale, key: &str, fallback: &'static str) -> &'static str {
    match table(locale)
        .get(key)
        .or_else(|| table(Locale::En).get(key))
    {
        Some(value) => value.as_str(),
        None => fallback,
    }
}

/// [`t`] with `{name}` placeholders filled from `args`. Unknown
/// placeholders are left as-is so a missing argument is visible.
pub fn tf(locale: Locale, key: &'static str, args: &[(&str, &str)]) -> String {
    let mut out = t(locale, key).to_string();
    for (name, value) in args {
        out = out.replace(&format!("{{{name}}}"), value);
    }
    out
}

/// Pluralised count: `key.one` for exactly 1, `key.other`
/// otherwise, with `{count}` filled by the locale-formatted
/// number. (Bengali/Spanish/German all split one/other the same
/// way for these counts; a language needing more forms adds keys
/// and a branch here.)
#[allow(dead_code)]
pub fn plural(locale: Locale, key: &str, count: i64) -> String {
    let form = if count == 1 { "one" } else { "other" };
    let full = format!("{key}.{form}");
    let template = lookup(table(locale), &full);
    template.replace("{count}", &format_integer(locale, count))
}

/// Every extracted key (the English table is the registry).
#[allow(dead_code)]
pub fn keys() -> Vec<&'static str> {
    table(Locale::En).keys().map(String::as_str).collect()
}

/// `(translated, total)` for `locale`: how many English keys the
/// locale's own table carries. Shown in the language picker so a
/// partial translation is honest about its coverage.
pub fn coverage(locale: Locale) -> (usize, usize) {
    let total = table(Locale::En).len();
    let translated = table(locale)
        .keys()
        .filter(|key| table(Locale::En).contains_key(*key))
        .count();
    (translated, total)
}

// ---- number formatting -----------------------------------------------------

/// Bengali digits ০-৯ for `bn`; other locales keep ASCII digits.
fn localise_digits(locale: Locale, text: &str) -> String {
    if locale.resolved() != Locale::Bn {
        return text.to_string();
    }
    const BN_DIGITS: [char; 10] = ['০', '১', '২', '৩', '৪', '৫', '৬', '৭', '৮', '৯'];
    text.chars()
        .map(|ch| match ch.to_digit(10) {
            Some(digit) => BN_DIGITS[digit as usize],
            None => ch,
        })
        .collect()
}

/// Group an unsigned digit string: thousands for en/es/de
/// (`1,234,567` / `1.234.567`), lakh-style for bn (`12,34,567`).
fn group_digits(locale: Locale, digits: &str) -> String {
    let separator = match locale.resolved() {
        Locale::Es | Locale::De => '.',
        Locale::System | Locale::En | Locale::Bn => ',',
    };
    let bytes: Vec<char> = digits.chars().collect();
    let mut out = String::new();
    // bn: last group of 3, then groups of 2 (Indian system, used
    // in Bangladesh). Others: groups of 3 throughout.
    let first_group = if locale.resolved() == Locale::Bn && bytes.len() > 3 {
        if (bytes.len() - 3).is_multiple_of(2) {
            2
        } else {
            1
        }
    } else {
        match bytes.len() % 3 {
            0 => 3,
            rest => rest,
        }
    };
    let mut index = 0;
    let mut group = first_group.min(bytes.len());
    while index < bytes.len() {
        if index > 0 {
            out.push(separator);
        }
        for ch in &bytes[index..index + group] {
            out.push(*ch);
        }
        index += group;
        group = if locale.resolved() == Locale::Bn && bytes.len() - index > 3 {
            2
        } else {
            3
        }
        .min(bytes.len() - index);
    }
    out
}

/// `1234567` → `1,234,567` (en), `১২,৩৪,৫৬৭` (bn),
/// `1.234.567` (es/de). Sign preserved.
pub fn format_integer(locale: Locale, value: i64) -> String {
    let sign = if value < 0 { "-" } else { "" };
    let grouped = group_digits(locale, &value.unsigned_abs().to_string());
    localise_digits(locale, &format!("{sign}{grouped}"))
}

/// Fixed-point decimal with the locale's decimal separator
/// (`1,234.50` en/bn digits aside, `1.234,50` es/de).
pub fn format_decimal(locale: Locale, value: f64, places: usize) -> String {
    if !value.is_finite() {
        return value.to_string();
    }
    let raw = format!("{:.*}", places, value.abs());
    let (int_part, frac_part) = match raw.split_once('.') {
        Some((int, frac)) => (int.to_string(), Some(frac.to_string())),
        None => (raw, None),
    };
    let decimal_sep = match locale.resolved() {
        Locale::Es | Locale::De => ',',
        Locale::System | Locale::En | Locale::Bn => '.',
    };
    let sign = if value < 0.0 { "-" } else { "" };
    let mut out = format!("{sign}{}", group_digits(locale, &int_part));
    if let Some(frac) = frac_part {
        out.push(decimal_sep);
        out.push_str(&frac);
    }
    localise_digits(locale, &out)
}

/// `0.42` → `42%` (en/bn), `42 %` (de, DIN style), `42 %` (es).
#[allow(dead_code)]
pub fn format_percent(locale: Locale, fraction: f64) -> String {
    let number = format_decimal(locale, fraction * 100.0, 0);
    match locale.resolved() {
        Locale::Es | Locale::De => format!("{number} %"),
        Locale::System | Locale::En | Locale::Bn => format!("{number}%"),
    }
}

// ---- date / time formatting ------------------------------------------------

const MONTHS_EN: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const MONTHS_BN: [&str; 12] = [
    "জানুয়ারি",
    "ফেব্রুয়ারি",
    "মার্চ",
    "এপ্রিল",
    "মে",
    "জুন",
    "জুলাই",
    "আগস্ট",
    "সেপ্টেম্বর",
    "অক্টোবর",
    "নভেম্বর",
    "ডিসেম্বর",
];
const MONTHS_ES: [&str; 12] = [
    "enero",
    "febrero",
    "marzo",
    "abril",
    "mayo",
    "junio",
    "julio",
    "agosto",
    "septiembre",
    "octubre",
    "noviembre",
    "diciembre",
];
const MONTHS_DE: [&str; 12] = [
    "Januar",
    "Februar",
    "März",
    "April",
    "Mai",
    "Juni",
    "Juli",
    "August",
    "September",
    "Oktober",
    "November",
    "Dezember",
];

/// Long date: `December 22, 2026` (en), `২২ ডিসেম্বর ২০২৬` (bn),
/// `22 de diciembre de 2026` (es), `22. Dezember 2026` (de).
/// An out-of-range month/day renders ISO-style rather than
/// guessing — callers pass real calendar dates.
pub fn format_date(locale: Locale, year: i32, month: u32, day: u32) -> String {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return format!("{year:04}-{month:02}-{day:02}");
    }
    let index = (month - 1) as usize;
    let text = match locale.resolved() {
        Locale::Bn => format!("{day} {} {year}", MONTHS_BN[index]),
        Locale::Es => format!("{day} de {} de {year}", MONTHS_ES[index]),
        Locale::De => format!("{day}. {} {year}", MONTHS_DE[index]),
        Locale::System | Locale::En => format!("{} {day}, {year}", MONTHS_EN[index]),
    };
    localise_digits(locale, &text)
}

/// Short numeric date in the locale's field order:
/// `12/22/2026` (en), `২২/১২/২০২৬` (bn), `22/12/2026` (es),
/// `22.12.2026` (de).
#[allow(dead_code)]
pub fn format_date_short(locale: Locale, year: i32, month: u32, day: u32) -> String {
    let text = match locale.resolved() {
        Locale::Es | Locale::Bn => format!("{day:02}/{month:02}/{year}"),
        Locale::De => format!("{day:02}.{month:02}.{year}"),
        Locale::System | Locale::En => format!("{month:02}/{day:02}/{year}"),
    };
    localise_digits(locale, &text)
}

/// Time of day: 12-hour with AM/PM for en, 24-hour elsewhere
/// (Bengali digits for bn).
#[allow(dead_code)]
pub fn format_time(locale: Locale, hour: u32, minute: u32) -> String {
    let text = match locale.resolved() {
        Locale::System | Locale::En => {
            let suffix = if hour < 12 { "AM" } else { "PM" };
            let hour12 = match hour % 12 {
                0 => 12,
                h => h,
            };
            format!("{hour12}:{minute:02} {suffix}")
        }
        Locale::Bn | Locale::Es | Locale::De => format!("{hour:02}:{minute:02}"),
    };
    localise_digits(locale, &text)
}

/// Date + time, comma-joined the way each locale writes it.
#[allow(dead_code)]
pub fn format_datetime(
    locale: Locale,
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
) -> String {
    format!(
        "{}, {}",
        format_date(locale, year, month, day),
        format_time(locale, hour, minute)
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn every_locale_covers_every_english_key() {
        // The Wave 14 bar: ~80 core strings, all four locales
        // complete, no orphan keys a rename left behind.
        assert!(
            keys().len() >= 80,
            "only {} strings extracted",
            keys().len()
        );
        for locale in [Locale::Bn, Locale::Es, Locale::De] {
            let (translated, total) = coverage(locale);
            assert_eq!(
                translated, total,
                "{locale:?} covers {translated}/{total} strings"
            );
            for key in table(locale).keys() {
                assert!(
                    table(Locale::En).contains_key(key),
                    "{locale:?} has orphan key {key}"
                );
            }
        }
    }

    #[test]
    fn translations_actually_differ_from_english() {
        // Guards against a locale file quietly shipping English
        // copy: the chrome strings a user sees first must differ.
        for locale in [Locale::Bn, Locale::Es, Locale::De] {
            for key in [
                "settings.title",
                "settings.tab.appearance",
                "ribbon.files",
                "about.check_updates",
                "menu.new_note",
            ] {
                assert_ne!(t(locale, key), t(Locale::En, key), "{locale:?} {key}");
            }
        }
    }

    #[test]
    fn missing_keys_fall_back_to_english_then_the_key() {
        let partial = parse_locale("settings.title = \"সেটিংস\"\n");
        assert_eq!(lookup(&partial, "settings.title"), "সেটিংস");
        assert_eq!(lookup(&partial, "ribbon.files"), "Files");
        assert_eq!(lookup(&partial, "no.such.key"), "no.such.key");
        assert_eq!(
            t_or(Locale::Bn, "no.such.key", "Registry title"),
            "Registry title"
        );
        assert_eq!(t_or(Locale::Bn, "ribbon.files", "Files"), "ফাইল");
    }

    #[test]
    fn locale_file_parser_handles_comments_escapes_and_junk() {
        let table = parse_locale(
            "# comment\n\n a.b = \"x \\\"y\\\" \\\\ z\\nw\" \nnot a line\nc.d = unquoted\n= \"nokey\"\n",
        );
        assert_eq!(
            table.get("a.b").map(String::as_str),
            Some("x \"y\" \\ z\nw")
        );
        assert_eq!(table.len(), 1);
    }

    #[test]
    fn placeholders_and_plurals_fill_in() {
        assert_eq!(
            tf(
                Locale::En,
                "about.update_available",
                &[("version", "0.0.2")]
            ),
            "Update available: v0.0.2. Use the update prompt to download and install it."
        );
        // Unknown placeholder stays visible.
        assert!(tf(Locale::En, "about.update_available", &[]).contains("{version}"));
        assert_eq!(plural(Locale::En, "count.notes", 1), "1 note");
        assert_eq!(plural(Locale::En, "count.notes", 1234), "1,234 notes");
        assert_eq!(plural(Locale::De, "count.words", 2), "2 Wörter");
        assert_eq!(plural(Locale::Bn, "count.notes", 3), "৩টি নোট");
    }

    #[test]
    fn system_locale_detection_parses_posix_values() {
        assert_eq!(detect_from(["bn_BD.UTF-8"].into_iter()), Locale::Bn);
        assert_eq!(detect_from(["es-ES"].into_iter()), Locale::Es);
        assert_eq!(detect_from(["de_DE@euro"].into_iter()), Locale::De);
        assert_eq!(detect_from(["en_US.UTF-8"].into_iter()), Locale::En);
        // C/POSIX and unsupported languages fall through to the
        // next variable, then English.
        assert_eq!(detect_from(["C", "es_ES"].into_iter()), Locale::Es);
        assert_eq!(detect_from(["fr_FR.UTF-8"].into_iter()), Locale::En);
        assert_eq!(detect_from([].into_iter()), Locale::En);
        assert_eq!(Locale::from_id("bn"), Locale::Bn);
        assert_eq!(Locale::from_id("klingon"), Locale::System);
        for locale in Locale::ALL {
            assert_eq!(Locale::from_id(locale.id()), *locale);
        }
    }

    #[test]
    fn numbers_group_and_separate_per_locale() {
        assert_eq!(format_integer(Locale::En, 1_234_567), "1,234,567");
        assert_eq!(format_integer(Locale::De, 1_234_567), "1.234.567");
        assert_eq!(format_integer(Locale::Es, -1234), "-1.234");
        // Bengali: lakh grouping + Bengali digits.
        assert_eq!(format_integer(Locale::Bn, 1_234_567), "১২,৩৪,৫৬৭");
        assert_eq!(format_integer(Locale::Bn, 12_345), "১২,৩৪৫");
        assert_eq!(format_integer(Locale::En, 42), "42");
        assert_eq!(format_integer(Locale::En, 0), "0");
        assert_eq!(format_decimal(Locale::En, 1234.5, 2), "1,234.50");
        assert_eq!(format_decimal(Locale::De, 1234.5, 2), "1.234,50");
        assert_eq!(format_decimal(Locale::Bn, 1234.5, 1), "১,২৩৪.৫");
        assert_eq!(format_percent(Locale::En, 0.42), "42%");
        assert_eq!(format_percent(Locale::De, 0.42), "42 %");
    }

    #[test]
    fn dates_and_times_follow_the_locale() {
        assert_eq!(format_date(Locale::En, 2026, 12, 22), "December 22, 2026");
        assert_eq!(format_date(Locale::Bn, 2026, 12, 22), "২২ ডিসেম্বর ২০২৬");
        assert_eq!(
            format_date(Locale::Es, 2026, 12, 22),
            "22 de diciembre de 2026"
        );
        assert_eq!(format_date(Locale::De, 2026, 12, 22), "22. Dezember 2026");
        assert_eq!(format_date_short(Locale::En, 2026, 12, 22), "12/22/2026");
        assert_eq!(format_date_short(Locale::De, 2026, 12, 22), "22.12.2026");
        assert_eq!(format_date_short(Locale::Bn, 2026, 12, 22), "২২/১২/২০২৬");
        assert_eq!(format_time(Locale::En, 15, 5), "3:05 PM");
        assert_eq!(format_time(Locale::En, 0, 5), "12:05 AM");
        assert_eq!(format_time(Locale::De, 15, 5), "15:05");
        assert_eq!(format_time(Locale::Bn, 15, 5), "১৫:০৫");
        assert_eq!(
            format_datetime(Locale::De, 2026, 12, 22, 15, 5),
            "22. Dezember 2026, 15:05"
        );
        // Out-of-range input renders ISO, never panics.
        assert_eq!(format_date(Locale::En, 2026, 13, 40), "2026-13-40");
    }
}
