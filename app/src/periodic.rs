//! Periodic notes — daily, weekly, monthly, quarterly and yearly —
//! after Obsidian's Daily notes core plugin and the Periodic Notes
//! community plugin, built in.
//!
//! Each period has its own per-vault configuration (enabled, folder,
//! filename format, template), persisted in the vault's
//! `.mindvault/state.json` (see `vault_config`). Filename formats are
//! moment-style, like Obsidian's, and may contain `/` to file notes
//! into subfolders (`YYYY/MM/YYYY-MM-DD`).
//!
//! This module is the pure half: configuration shapes, period
//! arithmetic and filename derivation. Opening/creating the note is
//! the app's job (`NotesApp::open_period_note`).

use std::path::{Component, Path, PathBuf};

use chrono::{Datelike, Days, NaiveDate};

use crate::templates::format_moment;

/// One periodic-note cadence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Period {
    Daily,
    Weekly,
    Monthly,
    Quarterly,
    Yearly,
}

impl Period {
    pub(crate) const ALL: [Self; 5] = [
        Self::Daily,
        Self::Weekly,
        Self::Monthly,
        Self::Quarterly,
        Self::Yearly,
    ];

    /// Short name for buttons and notices ("Daily").
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Daily => "Daily",
            Self::Weekly => "Weekly",
            Self::Monthly => "Monthly",
            Self::Quarterly => "Quarterly",
            Self::Yearly => "Yearly",
        }
    }

    /// Lowercase noun for sentences ("daily note").
    pub(crate) fn noun(self) -> &'static str {
        match self {
            Self::Daily => "daily",
            Self::Weekly => "weekly",
            Self::Monthly => "monthly",
            Self::Quarterly => "quarterly",
            Self::Yearly => "yearly",
        }
    }

    /// The filename format a fresh vault starts with, moment-style.
    /// Weekly uses the ISO week-year (`gggg`), so the week containing
    /// New Year files under the year it mostly belongs to.
    pub(crate) fn default_format(self) -> &'static str {
        match self {
            Self::Daily => "YYYY-MM-DD",
            Self::Weekly => "gggg-[W]WW",
            Self::Monthly => "YYYY-MM",
            Self::Quarterly => "YYYY-[Q]Q",
            Self::Yearly => "YYYY",
        }
    }
}

/// Which text field of a period's settings row is being edited.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PeriodField {
    Folder,
    Format,
}

/// One period's configuration. An empty `folder` means the vault root
/// (for daily notes, the legacy rule applies instead: `Daily/` when
/// the vault has one — see `NotesApp::period_note_candidates`). An
/// empty `format` means the period's default format. An empty
/// `template` means new notes start as a plain heading.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct PeriodConfig {
    #[serde(default = "default_enabled")]
    pub(crate) enabled: bool,
    #[serde(default)]
    pub(crate) folder: String,
    #[serde(default)]
    pub(crate) format: String,
    #[serde(default)]
    pub(crate) template: String,
}

fn default_enabled() -> bool {
    true
}

impl PeriodConfig {
    pub(crate) fn for_period(_period: Period) -> Self {
        Self {
            enabled: true,
            folder: String::new(),
            format: String::new(),
            template: String::new(),
        }
    }

    /// The format actually used: the configured one, or the default
    /// when the field is blank.
    pub(crate) fn effective_format(&self, period: Period) -> &str {
        let format = self.format.trim();
        if format.is_empty() {
            period.default_format()
        } else {
            format
        }
    }

    pub(crate) fn field(&self, field: PeriodField) -> &str {
        match field {
            PeriodField::Folder => &self.folder,
            PeriodField::Format => &self.format,
        }
    }

    pub(crate) fn set_field(&mut self, field: PeriodField, value: String) {
        match field {
            PeriodField::Folder => self.folder = value,
            PeriodField::Format => self.format = value,
        }
    }
}

/// Every period's configuration, as persisted per vault. Missing
/// periods in an older/hand-edited state file fall back to defaults
/// individually, so adding a period later never invalidates a vault.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct PeriodicConfig {
    #[serde(default = "default_daily")]
    pub(crate) daily: PeriodConfig,
    #[serde(default = "default_weekly")]
    pub(crate) weekly: PeriodConfig,
    #[serde(default = "default_monthly")]
    pub(crate) monthly: PeriodConfig,
    #[serde(default = "default_quarterly")]
    pub(crate) quarterly: PeriodConfig,
    #[serde(default = "default_yearly")]
    pub(crate) yearly: PeriodConfig,
}

fn default_daily() -> PeriodConfig {
    PeriodConfig::for_period(Period::Daily)
}
fn default_weekly() -> PeriodConfig {
    PeriodConfig::for_period(Period::Weekly)
}
fn default_monthly() -> PeriodConfig {
    PeriodConfig::for_period(Period::Monthly)
}
fn default_quarterly() -> PeriodConfig {
    PeriodConfig::for_period(Period::Quarterly)
}
fn default_yearly() -> PeriodConfig {
    PeriodConfig::for_period(Period::Yearly)
}

impl Default for PeriodicConfig {
    fn default() -> Self {
        Self {
            daily: default_daily(),
            weekly: default_weekly(),
            monthly: default_monthly(),
            quarterly: default_quarterly(),
            yearly: default_yearly(),
        }
    }
}

impl PeriodicConfig {
    pub(crate) fn get(&self, period: Period) -> &PeriodConfig {
        match period {
            Period::Daily => &self.daily,
            Period::Weekly => &self.weekly,
            Period::Monthly => &self.monthly,
            Period::Quarterly => &self.quarterly,
            Period::Yearly => &self.yearly,
        }
    }

    pub(crate) fn get_mut(&mut self, period: Period) -> &mut PeriodConfig {
        match period {
            Period::Daily => &mut self.daily,
            Period::Weekly => &mut self.weekly,
            Period::Monthly => &mut self.monthly,
            Period::Quarterly => &mut self.quarterly,
            Period::Yearly => &mut self.yearly,
        }
    }
}

/// The first day of the period containing `date`: the day itself,
/// the week's Monday (ISO weeks), the month's/quarter's/year's first.
pub(crate) fn period_start(period: Period, date: NaiveDate) -> NaiveDate {
    match period {
        Period::Daily => date,
        Period::Weekly => {
            let back = u64::from(date.weekday().num_days_from_monday());
            date.checked_sub_days(Days::new(back)).unwrap_or(date)
        }
        Period::Monthly => first_of_month(date.year(), date.month()).unwrap_or(date),
        Period::Quarterly => {
            let month = (date.month() - 1) / 3 * 3 + 1;
            first_of_month(date.year(), month).unwrap_or(date)
        }
        Period::Yearly => first_of_month(date.year(), 1).unwrap_or(date),
    }
}

/// The start of the period `delta` steps from the one containing
/// `date` (negative goes back). Month-based steps land on the first
/// of the target month, so Jan 31 + 1 month is February's note, not
/// a clamped Jan-31-plus-a-month date that then drifts.
pub(crate) fn shift(period: Period, date: NaiveDate, delta: i64) -> Option<NaiveDate> {
    let start = period_start(period, date);
    match period {
        Period::Daily => shift_days(start, delta),
        Period::Weekly => shift_days(start, delta.checked_mul(7)?),
        Period::Monthly => add_months(start, delta),
        Period::Quarterly => add_months(start, delta.checked_mul(3)?),
        Period::Yearly => add_months(start, delta.checked_mul(12)?),
    }
}

fn shift_days(date: NaiveDate, delta: i64) -> Option<NaiveDate> {
    if delta >= 0 {
        date.checked_add_days(Days::new(delta as u64))
    } else {
        date.checked_sub_days(Days::new(delta.unsigned_abs()))
    }
}

fn first_of_month(year: i32, month: u32) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt(year, month, 1)
}

/// `date` moved by whole months, day clamped to the target month's
/// length (Jan 31 + 1 month = Feb 28/29). Period starts are always
/// the 1st, so clamping only matters for direct callers/tests.
pub(crate) fn add_months(date: NaiveDate, months: i64) -> Option<NaiveDate> {
    let total = i64::from(date.year()) * 12 + i64::from(date.month()) - 1 + months;
    let year = i32::try_from(total.div_euclid(12)).ok()?;
    let month = u32::try_from(total.rem_euclid(12)).ok()? + 1;
    let day = date.day().min(days_in_month(year, month));
    NaiveDate::from_ymd_opt(year, month, day)
}

pub(crate) fn days_in_month(year: i32, month: u32) -> u32 {
    let (next_year, next_month) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    match (
        first_of_month(year, month),
        first_of_month(next_year, next_month),
    ) {
        (Some(first), Some(next)) => u32::try_from((next - first).num_days()).unwrap_or(30),
        _ => 30,
    }
}

/// The note's name for `date` under `config`: the format rendered at
/// the period's start, as a `/`-joined relative path without `.md`
/// (formats may file into subfolders). `None` when the rendered name
/// is empty or would escape its folder (`..`, absolute, empty
/// components) — a format typo must not write outside the vault.
pub(crate) fn note_name(period: Period, config: &PeriodConfig, date: NaiveDate) -> Option<String> {
    let start = period_start(period, date);
    let rendered = format_moment(start.and_hms_opt(0, 0, 0)?, config.effective_format(period));
    let rendered = rendered.trim().trim_end_matches(".md").trim();
    if rendered.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    for part in rendered.split('/') {
        let part = part.trim();
        if part.is_empty() || part == "." || part == ".." {
            return None;
        }
        parts.push(part);
    }
    Some(parts.join("/"))
}

/// Where the period note for `date` lives: the configured folder
/// (vault-relative, or absolute; escaping the vault is refused)
/// plus [`note_name`] plus `.md`.
pub(crate) fn note_path(
    vault: &Path,
    period: Period,
    config: &PeriodConfig,
    date: NaiveDate,
) -> Option<PathBuf> {
    let name = note_name(period, config, date)?;
    let folder = config.folder.trim();
    let base = if folder.is_empty() {
        vault.to_path_buf()
    } else {
        let path = Path::new(folder);
        if path.is_absolute() {
            path.to_path_buf()
        } else if path
            .components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
        {
            return None;
        } else {
            vault.join(path)
        }
    };
    let mut path = base;
    for part in name.split('/') {
        path.push(part);
    }
    path.set_extension("md");
    Some(path)
}

/// Recognise a periodic note from its file stem under the *default*
/// formats — `2026-12-21`, `2026-W52`, `2026-12`, `2026-Q4`, `2026` —
/// returning the period and a date inside it (its start). This is
/// what lets previous/next navigation work from a note the user
/// opened by hand. Custom formats are not parsed back; navigation
/// from those uses the last period note the app opened instead.
pub(crate) fn detect_period(stem: &str) -> Option<(Period, NaiveDate)> {
    let stem = stem.trim();
    let digits = |text: &str| -> Option<i64> {
        if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
            None
        } else {
            text.parse().ok()
        }
    };
    // YYYY
    if stem.len() == 4 {
        let year = i32::try_from(digits(stem)?).ok()?;
        return first_of_month(year, 1).map(|date| (Period::Yearly, date));
    }
    let (year_text, rest) = stem.split_once('-')?;
    if year_text.len() != 4 {
        return None;
    }
    let year = i32::try_from(digits(year_text)?).ok()?;
    // YYYY-Www (ISO week)
    if let Some(week_text) = rest.strip_prefix('W') {
        let week = u32::try_from(digits(week_text)?).ok()?;
        let monday = NaiveDate::from_isoywd_opt(year, week, chrono::Weekday::Mon)?;
        return Some((Period::Weekly, monday));
    }
    // YYYY-Qq
    if let Some(quarter_text) = rest.strip_prefix('Q') {
        let quarter = u32::try_from(digits(quarter_text)?).ok()?;
        if !(1..=4).contains(&quarter) {
            return None;
        }
        let month = (quarter - 1) * 3 + 1;
        return first_of_month(year, month).map(|date| (Period::Quarterly, date));
    }
    // YYYY-MM and YYYY-MM-DD
    let mut parts = rest.split('-');
    let month = u32::try_from(digits(parts.next()?)?).ok()?;
    match parts.next() {
        None => first_of_month(year, month).map(|date| (Period::Monthly, date)),
        Some(day_text) => {
            if parts.next().is_some() {
                return None;
            }
            let day = u32::try_from(digits(day_text)?).ok()?;
            NaiveDate::from_ymd_opt(year, month, day).map(|date| (Period::Daily, date))
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn date(year: i32, month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).unwrap()
    }

    fn name(period: Period, on: NaiveDate) -> Option<String> {
        note_name(period, &PeriodConfig::for_period(period), on)
    }

    #[test]
    fn default_names_for_each_period() {
        // 2026-12-21 is a Monday in ISO week 52.
        let on = date(2026, 12, 21);
        assert_eq!(name(Period::Daily, on).as_deref(), Some("2026-12-21"));
        assert_eq!(name(Period::Weekly, on).as_deref(), Some("2026-W52"));
        assert_eq!(name(Period::Monthly, on).as_deref(), Some("2026-12"));
        assert_eq!(name(Period::Quarterly, on).as_deref(), Some("2026-Q4"));
        assert_eq!(name(Period::Yearly, on).as_deref(), Some("2026"));
    }

    #[test]
    fn weekly_name_uses_iso_week_year_at_new_year() {
        // 2021-01-01 belongs to ISO week 53 of 2020; 2019-12-30 opens
        // ISO week 1 of 2020.
        assert_eq!(
            name(Period::Weekly, date(2021, 1, 1)).as_deref(),
            Some("2020-W53")
        );
        assert_eq!(
            name(Period::Weekly, date(2019, 12, 30)).as_deref(),
            Some("2020-W01")
        );
        // Every day of the same week names the same note.
        for offset in 0..7 {
            let day = date(2026, 12, 21) + Days::new(offset);
            assert_eq!(name(Period::Weekly, day).as_deref(), Some("2026-W52"));
        }
    }

    #[test]
    fn period_starts() {
        // Sunday 2026-12-27 still belongs to the week of Mon 21st.
        assert_eq!(
            period_start(Period::Weekly, date(2026, 12, 27)),
            date(2026, 12, 21)
        );
        assert_eq!(
            period_start(Period::Monthly, date(2026, 12, 27)),
            date(2026, 12, 1)
        );
        assert_eq!(
            period_start(Period::Quarterly, date(2026, 11, 15)),
            date(2026, 10, 1)
        );
        assert_eq!(
            period_start(Period::Quarterly, date(2026, 2, 15)),
            date(2026, 1, 1)
        );
        assert_eq!(
            period_start(Period::Yearly, date(2026, 6, 15)),
            date(2026, 1, 1)
        );
    }

    #[test]
    fn shifts_cross_month_and_year_boundaries() {
        assert_eq!(
            shift(Period::Daily, date(2026, 12, 31), 1),
            Some(date(2027, 1, 1))
        );
        assert_eq!(
            shift(Period::Daily, date(2026, 1, 1), -1),
            Some(date(2025, 12, 31))
        );
        // Weekly: the week after Mon 2026-12-28 starts in 2027.
        assert_eq!(
            shift(Period::Weekly, date(2026, 12, 30), 1),
            Some(date(2027, 1, 4))
        );
        assert_eq!(
            shift(Period::Weekly, date(2027, 1, 1), -1),
            Some(date(2026, 12, 21))
        );
        // Monthly from Jan 31 goes to February's note, and back.
        assert_eq!(
            shift(Period::Monthly, date(2026, 1, 31), 1),
            Some(date(2026, 2, 1))
        );
        assert_eq!(
            shift(Period::Monthly, date(2026, 12, 15), 1),
            Some(date(2027, 1, 1))
        );
        assert_eq!(
            shift(Period::Monthly, date(2026, 1, 15), -1),
            Some(date(2025, 12, 1))
        );
        // Quarterly Q4 -> next year's Q1, and back across the year.
        assert_eq!(
            shift(Period::Quarterly, date(2026, 11, 15), 1),
            Some(date(2027, 1, 1))
        );
        assert_eq!(
            shift(Period::Quarterly, date(2026, 2, 15), -1),
            Some(date(2025, 10, 1))
        );
        // Yearly, including from a leap day.
        assert_eq!(
            shift(Period::Yearly, date(2024, 2, 29), 1),
            Some(date(2025, 1, 1))
        );
        assert_eq!(
            shift(Period::Yearly, date(2026, 6, 15), -2),
            Some(date(2024, 1, 1))
        );
    }

    #[test]
    fn add_months_clamps_to_short_months() {
        assert_eq!(add_months(date(2026, 1, 31), 1), Some(date(2026, 2, 28)));
        assert_eq!(add_months(date(2024, 1, 31), 1), Some(date(2024, 2, 29)));
        assert_eq!(add_months(date(2026, 3, 31), -1), Some(date(2026, 2, 28)));
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
        assert_eq!(days_in_month(2026, 12), 31);
    }

    #[test]
    fn custom_format_files_into_subfolders() {
        let mut config = PeriodConfig::for_period(Period::Daily);
        config.folder = "Journal".to_string();
        config.format = "YYYY/MM/YYYY-MM-DD".to_string();
        assert_eq!(
            note_path(
                Path::new("/vault"),
                Period::Daily,
                &config,
                date(2026, 12, 21)
            ),
            Some(PathBuf::from("/vault/Journal/2026/12/2026-12-21.md"))
        );
        // Blank format falls back to the period default.
        config.format = "  ".to_string();
        assert_eq!(
            note_name(Period::Daily, &config, date(2026, 12, 21)).as_deref(),
            Some("2026-12-21")
        );
    }

    #[test]
    fn escaping_formats_and_folders_are_refused() {
        let mut config = PeriodConfig::for_period(Period::Daily);
        config.format = "../YYYY-MM-DD".to_string();
        assert_eq!(note_name(Period::Daily, &config, date(2026, 12, 21)), None);
        config.format = "YYYY//MM".to_string();
        assert_eq!(note_name(Period::Daily, &config, date(2026, 12, 21)), None);
        config.format = String::new();
        config.folder = "../outside".to_string();
        assert_eq!(
            note_path(
                Path::new("/vault"),
                Period::Daily,
                &config,
                date(2026, 12, 21)
            ),
            None
        );
    }

    #[test]
    fn detects_periods_from_default_stems() {
        assert_eq!(
            detect_period("2026-12-21"),
            Some((Period::Daily, date(2026, 12, 21)))
        );
        assert_eq!(
            detect_period("2020-W53"),
            Some((Period::Weekly, date(2020, 12, 28)))
        );
        assert_eq!(
            detect_period("2026-12"),
            Some((Period::Monthly, date(2026, 12, 1)))
        );
        assert_eq!(
            detect_period("2026-Q4"),
            Some((Period::Quarterly, date(2026, 10, 1)))
        );
        assert_eq!(
            detect_period("2026"),
            Some((Period::Yearly, date(2026, 1, 1)))
        );
        assert_eq!(detect_period("Meeting notes"), None);
        assert_eq!(detect_period("2026-13-01"), None);
        assert_eq!(detect_period("2026-Q5"), None);
        assert_eq!(detect_period("2026-W54"), None);
        assert_eq!(detect_period("26-12-21"), None);
    }

    #[test]
    fn config_defaults_fill_missing_json() {
        let config: PeriodicConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(config, PeriodicConfig::default());
        assert!(config.daily.enabled);
        // A partial config keeps the other periods' defaults.
        let config: PeriodicConfig =
            serde_json::from_str(r#"{"daily":{"enabled":false,"folder":"Journal"}}"#).unwrap();
        assert!(!config.daily.enabled);
        assert_eq!(config.daily.folder, "Journal");
        assert_eq!(config.weekly, PeriodConfig::for_period(Period::Weekly));
        // Round-trips.
        let json = serde_json::to_string(&config).unwrap();
        let back: PeriodicConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back, config);
    }
}
