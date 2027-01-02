//! The calendar pane: a month grid in the left sidebar, after the
//! Obsidian Calendar plugin, built in.
//!
//! Days with a daily note carry a dot; today is highlighted; clicking
//! a day opens (creating if needed, template-aware) that day's daily
//! note. The ISO week number at each row's left opens that week's
//! weekly note. Below the grid: shortcuts to the current daily /
//! weekly / monthly / quarterly / yearly notes and previous/next
//! navigation for whichever period note is current.
//!
//! Bezel-first: the grid itself is `ui::date::month_grid` (the same
//! six-row Monday-first block the Bezel date picker draws), with
//! `ui::date::MONTHS` / `weekday_labels` for headings. The Bezel
//! `Calendar` entity is a popover date *picker* — a closed select
//! face — so it cannot be the always-open sidebar pane with note
//! dots and week numbers; this module is that pane, built on the
//! reusable half, and the pane embeds the picker itself as its
//! jump-to-date control (Wave 11). Date properties and the task
//! dialog share the same picker via [`make_picker`]. Rendering asks
//! the app for note existence and routes clicks back to it.

use chrono::{Datelike, NaiveDate};
use gpui::{AnyElement, Context, SharedString, prelude::*, px};
use theme::{TextStyle, Theme};
use ui::icons::glyph;
use ui::stack;
use ui::tooltip::Tooltip;

use crate::app::NotesApp;
use crate::periodic::{self, Period};
use crate::shell;

/// Which month the pane is showing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CalendarState {
    pub(crate) year: i32,
    pub(crate) month: u32,
}

impl CalendarState {
    pub(crate) fn today() -> Self {
        let today = chrono::Local::now().date_naive();
        Self {
            year: today.year(),
            month: today.month(),
        }
    }

    pub(crate) fn shift_months(&mut self, delta: i64) {
        if let Some(first) = NaiveDate::from_ymd_opt(self.year, self.month, 1)
            .and_then(|first| periodic::add_months(first, delta))
        {
            self.year = first.year();
            self.month = first.month();
        }
    }

    pub(crate) fn title(&self) -> String {
        match ui::date::MONTHS.get((self.month.saturating_sub(1)) as usize) {
            Some(name) => format!("{name} {}", self.year),
            None => format!("{}-{:02}", self.year, self.month),
        }
    }
}

impl Default for CalendarState {
    fn default() -> Self {
        Self::today()
    }
}

/// One cell of the month grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DayCell {
    pub(crate) date: NaiveDate,
    /// False for the leading/trailing days of neighbouring months
    /// that pad the first/last week rows.
    pub(crate) in_month: bool,
    pub(crate) is_today: bool,
    /// A daily note exists for this day (the dot).
    pub(crate) has_note: bool,
}

/// The month grid: six Monday-first week rows covering `year`-`month`
/// (six always, so the pane height does not jump between months).
/// `has_note` decides each day's dot.
pub(crate) fn month_grid(
    year: i32,
    month: u32,
    today: NaiveDate,
    has_note: impl Fn(NaiveDate) -> bool,
) -> Vec<Vec<DayCell>> {
    let Some(first) = ui::date::Date::new(year, u8::try_from(month).unwrap_or(0), 1) else {
        return Vec::new();
    };
    ui::date::month_grid(first, ui::date::Weekday::Monday)
        .chunks(7)
        .map(|week| {
            week.iter()
                .filter_map(|day| {
                    let date = NaiveDate::from_ymd_opt(
                        day.year(),
                        u32::from(day.month()),
                        u32::from(day.day()),
                    )?;
                    Some(DayCell {
                        date,
                        in_month: date.month() == month && date.year() == year,
                        is_today: date == today,
                        has_note: has_note(date),
                    })
                })
                .collect()
        })
        .collect()
}

/// `chrono` → Bezel civil date. `None` only for years Bezel cannot
/// represent, which a real `NaiveDate` from the UI never is.
pub(crate) fn bezel_date(date: NaiveDate) -> Option<ui::date::Date> {
    ui::date::Date::new(
        date.year(),
        u8::try_from(date.month()).ok()?,
        u8::try_from(date.day()).ok()?,
    )
}

/// Bezel civil date → `chrono`.
pub(crate) fn naive_date(date: ui::date::Date) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt(date.year(), u32::from(date.month()), u32::from(date.day()))
}

/// The one date picker every surface shares (Wave 11): Bezel's
/// `ui::date::Calendar`, seeded with today and an optional selection.
/// The calendar pane's jump-to-date, date properties, and the task
/// dialog all build theirs here so the picker cannot drift.
pub(crate) fn make_picker(
    selected: Option<NaiveDate>,
    placeholder: &'static str,
    cx: &mut gpui::App,
) -> gpui::Entity<ui::date::Calendar> {
    let today = chrono::Local::now().date_naive();
    cx.new(|cx| {
        let calendar = ui::date::Calendar::new(
            bezel_date(today).unwrap_or_else(|| ui::date::Date::from_days(0)),
            cx,
        )
        .with_placeholder(placeholder);
        match selected.and_then(bezel_date) {
            Some(date) => calendar.with_selection(date),
            None => calendar,
        }
    })
}

/// Render the calendar pane (the left sidebar's Calendar view).
pub(crate) fn render(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let state = *app.calendar_state();
    let today = chrono::Local::now().date_naive();
    let grid = month_grid(state.year, state.month, today, |date| {
        app.daily_note_exists(date)
    });
    let painter = app.painter();

    let header = stack::row()
        .flex_none()
        .items_center()
        .gap(px(theme::layout::space_2()))
        .px(px(theme::layout::space_10()))
        .py(px(theme::layout::space_8()))
        .child(
            shell::icon(
                theme,
                painter,
                "calendar-prev-month",
                glyph::ChevronLeft,
                false,
            )
            .id("calendar-prev-month")
            .tooltip(|window, cx| Tooltip::text("Previous month", window, cx))
            .on_click(cx.listener(|this, _, _, cx| this.calendar_shift_month(-1, cx))),
        )
        .child(
            gpui::div()
                .flex_1()
                .text_size(crate::ui_tokens::TEXT_SUBHEAD)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child(state.title()),
        )
        .child(
            shell::icon(
                theme,
                painter,
                "calendar-next-month",
                glyph::ChevronRight,
                false,
            )
            .id("calendar-next-month")
            .tooltip(|window, cx| Tooltip::text("Next month", window, cx))
            .on_click(cx.listener(|this, _, _, cx| this.calendar_shift_month(1, cx))),
        )
        .child(
            gpui::div()
                .id("calendar-today")
                .px(px(theme::layout::space_8()))
                .py(px(theme::layout::space_4()))
                .rounded(px(theme::corner::radius(6.0)))
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .hover(|style| style.bg(theme.element_hover))
                .cursor_pointer()
                .tooltip(|window, cx| Tooltip::text("Go to the current month", window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.calendar_go_today(cx)))
                .child("Today"),
        );

    // Weekday header, aligned with the grid: a blank over the week
    // numbers, then Mo..Su.
    let mut weekday_row = stack::row()
        .flex_none()
        .gap(px(theme::layout::space_2()))
        .px(px(theme::layout::space_10()));
    weekday_row = weekday_row.child(gpui::div().w(px(theme::layout::WIDTH_30)).flex_none());
    for label in ui::date::weekday_labels(ui::date::Weekday::Monday) {
        weekday_row = weekday_row.child(
            gpui::div()
                .flex_1()
                .text_center()
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_faint)
                .child(label),
        );
    }

    let mut weeks = stack::column()
        .flex_none()
        .gap(px(theme::layout::space_2()))
        .px(px(theme::layout::space_10()));
    for week in &grid {
        let Some(monday) = week.first().map(|cell| cell.date) else {
            continue;
        };
        let week_number = monday.iso_week().week();
        let mut row = stack::row()
            .gap(px(theme::layout::space_2()))
            .items_stretch();
        row = row.child(
            gpui::div()
                .id(SharedString::from(format!("calendar-week-{monday}")))
                .w(px(theme::layout::WIDTH_30))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(theme::corner::radius(6.0)))
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_faint)
                .hover(|style| style.bg(theme.element_hover))
                .cursor_pointer()
                .tooltip(move |window, cx| {
                    Tooltip::text(format!("Open weekly note (week {week_number})"), window, cx)
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_period_note(Period::Weekly, monday, cx);
                }))
                .child(format!("W{week_number}")),
        );
        for cell in week {
            row = row.child(day_cell(theme, *cell, cx));
        }
        weeks = weeks.child(row);
    }

    // Current-period shortcuts + previous/next navigation.
    let mut shortcuts = stack::row()
        .flex_none()
        .flex_wrap()
        .gap(px(theme::layout::space_4()))
        .px(px(theme::layout::space_10()));
    for period in Period::ALL {
        let enabled = app.periodic_config().get(period).enabled;
        shortcuts = shortcuts.child(
            gpui::div()
                .id(SharedString::from(format!(
                    "calendar-open-{}",
                    period.noun()
                )))
                .px(px(theme::layout::space_9()))
                .py(px(theme::layout::space_5()))
                .rounded(px(theme::corner::radius(7.0)))
                .border_1()
                .border_color(theme.border_faint)
                .bg(theme.surface_raised)
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(if enabled {
                    theme.text
                } else {
                    theme.text_faint
                })
                .hover(|style| style.bg(theme.element_hover))
                .cursor_pointer()
                .tooltip(move |window, cx| {
                    Tooltip::text(
                        if enabled {
                            format!("Open current {} note", period.noun())
                        } else {
                            format!("{} notes are disabled in Settings", period.label())
                        },
                        window,
                        cx,
                    )
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_period_note_current(period, cx);
                }))
                .child(period.label()),
        );
    }

    let period_label = app.current_period_label();
    let nav = stack::row()
        .flex_none()
        .items_center()
        .gap(px(theme::layout::space_4()))
        .px(px(theme::layout::space_10()))
        .child(
            shell::icon(
                theme,
                painter,
                "calendar-prev-period",
                glyph::ChevronLeft,
                false,
            )
            .id("calendar-prev-period")
            .tooltip(|window, cx| Tooltip::text("Previous period note", window, cx))
            .on_click(cx.listener(|this, _, _, cx| this.period_nav(-1, cx))),
        )
        .child(
            gpui::div()
                .flex_1()
                .text_center()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(period_label),
        )
        .child(
            shell::icon(
                theme,
                painter,
                "calendar-next-period",
                glyph::ChevronRight,
                false,
            )
            .id("calendar-next-period")
            .tooltip(|window, cx| Tooltip::text("Next period note", window, cx))
            .on_click(cx.listener(|this, _, _, cx| this.period_nav(1, cx))),
        );

    stack::column()
        .flex_1()
        .min_h_0()
        .gap(px(theme::layout::space_8()))
        .child(header)
        // Jump to a date with the same Bezel picker date properties
        // use: choosing a day moves the pane to its month and opens
        // that day's daily note.
        .child(
            stack::column()
                .flex_none()
                .gap(px(theme::layout::space_4()))
                .px(px(theme::layout::space_10()))
                .child(shell::text(
                    TextStyle::Caption,
                    theme.text_faint,
                    "JUMP TO DATE",
                ))
                .child(app.calendar_jump_picker()),
        )
        .child(weekday_row)
        .child(weeks)
        .child(
            gpui::div()
                .px(px(theme::layout::space_10()))
                .pt(px(theme::layout::space_6()))
                .child(shell::text(
                    TextStyle::Caption,
                    theme.text_faint,
                    "PERIODIC NOTES",
                )),
        )
        .child(shortcuts)
        .child(nav)
        .child(shell::hint(
            theme,
            "Click a day for its daily note; click a week number for the weekly note.",
        ))
        .into_any_element()
}

fn day_cell(theme: &Theme, cell: DayCell, cx: &mut Context<NotesApp>) -> AnyElement {
    let date = cell.date;
    let text_color = if cell.is_today {
        theme.on_accent
    } else if cell.in_month {
        theme.text
    } else {
        theme.text_faint
    };
    let dot_color = if cell.is_today {
        theme.on_accent
    } else {
        theme.accent
    };
    let mut element = gpui::div()
        .id(SharedString::from(format!("calendar-day-{date}")))
        .flex_1()
        .h(px(theme::layout::HEIGHT_34))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(theme::layout::space_2()))
        .rounded(px(theme::corner::radius(7.0)))
        .cursor_pointer()
        .hover(|style| style.bg(theme.element_hover))
        .tooltip(move |window, cx| Tooltip::text(format!("Daily note for {date}"), window, cx))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.open_daily_for_date(date, cx);
        }))
        .child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_BODY)
                .font_weight(if cell.is_today {
                    gpui::FontWeight::SEMIBOLD
                } else {
                    gpui::FontWeight::NORMAL
                })
                .text_color(text_color)
                .child(date.day().to_string()),
        )
        .child(
            gpui::div()
                .w(px(theme::layout::WIDTH_5))
                .h(px(theme::layout::HEIGHT_5))
                .rounded(px(theme::corner::radius(999.0)))
                .when(cell.has_note, |dot| dot.bg(dot_color)),
        );
    if cell.is_today {
        element = element.bg(theme.accent);
    }
    element.into_any_element()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn date(year: i32, month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).unwrap()
    }

    #[test]
    fn grid_is_six_monday_first_weeks() {
        // December 2026: the 1st is a Tuesday, so the grid opens on
        // Monday Nov 30 and runs six weeks to Sunday Jan 10.
        let grid = month_grid(2026, 12, date(2026, 12, 21), |_| false);
        assert_eq!(grid.len(), 6);
        assert!(grid.iter().all(|week| week.len() == 7));
        assert_eq!(grid[0][0].date, date(2026, 11, 30));
        assert!(!grid[0][0].in_month);
        assert_eq!(grid[0][1].date, date(2026, 12, 1));
        assert!(grid[0][1].in_month);
        assert_eq!(grid[5][6].date, date(2027, 1, 10));
        assert!(!grid[5][6].in_month);
        // Consecutive days throughout, Mondays down the first column.
        for week in &grid {
            assert_eq!(week[0].date.weekday(), chrono::Weekday::Mon);
            for pair in week.windows(2) {
                assert_eq!((pair[1].date - pair[0].date).num_days(), 1);
            }
        }
        let in_month = grid.iter().flatten().filter(|cell| cell.in_month).count();
        assert_eq!(in_month, 31);
    }

    #[test]
    fn grid_marks_today_and_note_dots() {
        let noted = [date(2026, 12, 21), date(2026, 12, 25)];
        let grid = month_grid(2026, 12, date(2026, 12, 21), |day| noted.contains(&day));
        let cells: Vec<&DayCell> = grid.iter().flatten().collect();
        let today: Vec<&&DayCell> = cells.iter().filter(|cell| cell.is_today).collect();
        assert_eq!(today.len(), 1);
        assert_eq!(today[0].date, date(2026, 12, 21));
        assert!(today[0].has_note);
        let dotted: Vec<NaiveDate> = cells
            .iter()
            .filter(|cell| cell.has_note)
            .map(|cell| cell.date)
            .collect();
        assert_eq!(dotted, noted);
    }

    #[test]
    fn grid_handles_leap_february_and_monday_first() {
        // Feb 2024 (leap): 29 in-month days, 1st is a Thursday.
        let grid = month_grid(2024, 2, date(2024, 2, 29), |_| false);
        assert_eq!(grid[0][0].date, date(2024, 1, 29));
        assert_eq!(
            grid.iter().flatten().filter(|cell| cell.in_month).count(),
            29
        );
        // Sep 2025 starts on a Monday: no leading pad days.
        let grid = month_grid(2025, 9, date(2025, 9, 1), |_| false);
        assert_eq!(grid[0][0].date, date(2025, 9, 1));
        assert!(grid[0][0].in_month);
        assert_eq!(
            grid.iter().flatten().filter(|cell| cell.in_month).count(),
            30
        );
    }

    #[test]
    fn state_shifts_across_years() {
        let mut state = CalendarState {
            year: 2026,
            month: 12,
        };
        assert_eq!(state.title(), "December 2026");
        state.shift_months(1);
        assert_eq!((state.year, state.month), (2027, 1));
        state.shift_months(-2);
        assert_eq!((state.year, state.month), (2026, 11));
        state.shift_months(13);
        assert_eq!((state.year, state.month), (2027, 12));
    }
}
