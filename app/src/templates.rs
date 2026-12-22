//! Templates, Obsidian-core style: markdown files in a templates folder
//! (default `Templates/` in the vault) that can be inserted into the
//! current note or used to create a new one.
//!
//! Supported variables, expanded at insert/create time:
//!
//! * `{{title}}` — the destination note's title.
//! * `{{date}}` / `{{date:FORMAT}}` — the date, `YYYY-MM-DD` by default.
//! * `{{time}}` / `{{time:FORMAT}}` — the time, `HH:mm` by default.
//! * `{{cursor}}` — where the caret lands after insertion/creation
//!   (first occurrence wins; later ones are removed). Not an Obsidian
//!   core variable, but the one everybody asks for.
//!
//! `FORMAT` is a moment.js-style format string (the dialect Obsidian
//! uses), rendered by [`format_moment`]. Unknown variables are left
//! verbatim rather than silently deleted, so a template written for a
//! richer engine degrades visibly. Dynamic `<% tp.* %>` blocks are
//! expanded by [`crate::templater`] before this pass, so a template
//! may mix both syntaxes.

use std::path::{Component, Path, PathBuf};

use chrono::{Datelike, NaiveDateTime, Timelike};
use gpui::{AnyElement, Context, SharedString, prelude::*, px};
use theme::Theme;
use ui::icons::glyph;
use ui::scroll::{self, Axes};
use ui::stack;

use crate::app::NotesApp;
use crate::shell;

/// Where templates live when the vault has not configured a folder,
/// relative to the vault root.
pub(crate) const DEFAULT_FOLDER: &str = "Templates";

/// One template file found in the templates folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Template {
    /// Display name: the file stem (`Daily` for `Templates/Daily.md`).
    pub(crate) name: String,
    /// Path relative to the templates folder, without `.md`, `/`-joined
    /// (`journal/Daily`). This is what periodic-note settings name.
    pub(crate) relative: String,
    /// Absolute path of the template file.
    pub(crate) path: PathBuf,
}

/// Resolve the configured templates folder against the vault. An empty
/// setting means [`DEFAULT_FOLDER`]; an absolute path is taken as-is; a
/// relative path that would escape the vault (`../…`) is refused.
pub(crate) fn resolve_folder(vault: &Path, setting: &str) -> Option<PathBuf> {
    let setting = setting.trim();
    if setting.is_empty() {
        return Some(vault.join(DEFAULT_FOLDER));
    }
    let path = Path::new(setting);
    if path.is_absolute() {
        return Some(path.to_path_buf());
    }
    if path
        .components()
        .any(|component| !matches!(component, Component::Normal(_) | Component::CurDir))
    {
        return None;
    }
    Some(vault.join(path))
}

/// Every `.md` template under the configured folder, recursively,
/// sorted by relative path. Hidden files/folders and symlinked
/// directories are skipped, matching the vault scan's rules. A missing
/// or refused folder is an empty list, not an error: the picker says
/// where it looked.
pub(crate) fn list_templates(vault: &Path, setting: &str) -> Vec<Template> {
    let Some(folder) = resolve_folder(vault, setting) else {
        return Vec::new();
    };
    let mut templates = Vec::new();
    let mut stack = vec![folder.clone()];
    while let Some(dir) = stack.pop() {
        // Bounded like every other vault walk: a templates folder
        // with a pathological number of files must not make listing
        // unbounded work. (Symlinked dirs are already skipped via
        // file_type, so loops cannot recurse.)
        if templates.len() >= 10_000 {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if file_name.starts_with('.') {
                continue;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                stack.push(path);
            } else if file_type.is_file()
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
            {
                let relative = path
                    .strip_prefix(&folder)
                    .map(|relative| {
                        relative
                            .with_extension("")
                            .components()
                            .filter_map(|component| component.as_os_str().to_str())
                            .collect::<Vec<_>>()
                            .join("/")
                    })
                    .unwrap_or_default();
                templates.push(Template {
                    name: path
                        .file_stem()
                        .and_then(|stem| stem.to_str())
                        .unwrap_or_default()
                        .to_string(),
                    relative,
                    path,
                });
            }
        }
    }
    templates.sort_by(|a, b| {
        a.relative
            .to_lowercase()
            .cmp(&b.relative.to_lowercase())
            .then_with(|| a.relative.cmp(&b.relative))
    });
    templates
}

/// Find a template by the name a setting holds: its relative path
/// (`journal/Daily`), its bare stem (`Daily`), with or without `.md`,
/// case-insensitively.
pub(crate) fn find_template(vault: &Path, setting: &str, name: &str) -> Option<Template> {
    let wanted = name.trim().trim_end_matches(".md").trim();
    if wanted.is_empty() {
        return None;
    }
    list_templates(vault, setting).into_iter().find(|template| {
        template.relative.eq_ignore_ascii_case(wanted) || template.name.eq_ignore_ascii_case(wanted)
    })
}

/// A template after variable expansion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Expanded {
    pub(crate) text: String,
    /// Byte offset of `{{cursor}}` in `text`, if the template had one.
    pub(crate) cursor: Option<usize>,
}

/// Expand `{{title}}`, `{{date[:FORMAT]}}`, `{{time[:FORMAT]}}` and
/// `{{cursor}}` in `template`. `now` supplies both date and time, so a
/// periodic note for another day can pass that day with the current
/// time and get `{{date}}` for the note's day, `{{time}}` for now.
pub(crate) fn expand(template: &str, title: &str, now: NaiveDateTime) -> Expanded {
    let mut text = String::with_capacity(template.len());
    let mut cursor = None;
    let mut rest = template;
    while let Some(open) = rest.find("{{") {
        text.push_str(&rest[..open]);
        let after = &rest[open + 2..];
        let Some(close) = after.find("}}") else {
            // Unclosed: the rest is literal text.
            text.push_str(&rest[open..]);
            rest = "";
            break;
        };
        let inner = after[..close].trim();
        let (key, format) = match inner.split_once(':') {
            Some((key, format)) => (key.trim(), Some(format.trim())),
            None => (inner, None),
        };
        match key {
            "title" => text.push_str(title),
            "date" => text.push_str(&format_moment(now, format.unwrap_or("YYYY-MM-DD"))),
            "time" => text.push_str(&format_moment(now, format.unwrap_or("HH:mm"))),
            "cursor" => {
                if cursor.is_none() {
                    cursor = Some(text.len());
                }
            }
            _ => {
                // Unknown variable: keep it verbatim.
                text.push_str(&rest[open..open + 2 + close + 2]);
            }
        }
        rest = &after[close + 2..];
    }
    text.push_str(rest);
    Expanded { text, cursor }
}

/// Splice `insertion` into `source` over the byte range
/// `start..end` (clamped to char boundaries), returning the new source
/// and where the caret lands: the insertion's `{{cursor}}` offset if
/// it had one, else just past the inserted text.
pub(crate) fn splice(
    source: &str,
    start: usize,
    end: usize,
    insertion: &Expanded,
) -> (String, usize) {
    let clamp = |offset: usize| {
        let mut offset = offset.min(source.len());
        while offset > 0 && !source.is_char_boundary(offset) {
            offset -= 1;
        }
        offset
    };
    let (start, end) = (clamp(start), clamp(end));
    let (start, end) = if start <= end {
        (start, end)
    } else {
        (end, start)
    };
    let mut out = String::with_capacity(source.len() + insertion.text.len());
    out.push_str(&source[..start]);
    out.push_str(&insertion.text);
    out.push_str(&source[end..]);
    let caret = start + insertion.cursor.unwrap_or(insertion.text.len());
    (out, caret)
}

const MONTHS_SHORT: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const MONTHS_LONG: [&str; 12] = [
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
/// Sunday first, moment's `d` numbering.
const DAYS_SHORT: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const DAYS_LONG: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const DAYS_MIN: [&str; 7] = ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"];

fn ordinal(number: u32) -> String {
    let suffix = match (number % 100, number % 10) {
        (11..=13, _) => "th",
        (_, 1) => "st",
        (_, 2) => "nd",
        (_, 3) => "rd",
        _ => "th",
    };
    format!("{number}{suffix}")
}

/// Render a moment.js-style format string for `now`.
///
/// Supported tokens: `YYYY YY Y`, `MMMM MMM MM M Mo`, `DD D Do`,
/// `DDD DDDD DDDo` (day of year), `dddd ddd dd d E e` (weekday),
/// `HH H hh h`, `mm m`, `ss s`, `SSS SS S`, `A a`, `Q Qo`,
/// `WW W Wo` (ISO week), `gggg gg GGGG GG` (ISO week-year),
/// `w ww wo` (week of year — ISO week here; moment's locale week
/// differs only around New Year), `X x` (unix seconds/milliseconds,
/// the naive time read as UTC), `Z ZZ` (the local UTC offset), and
/// `[literal]` bracket escapes. Anything else is copied verbatim, as
/// moment does with unrecognised characters — bracket literal words
/// that contain token letters (`[at]`, not `at`).
pub(crate) fn format_moment(now: NaiveDateTime, format: &str) -> String {
    let date = now.date();
    let iso = date.iso_week();
    let weekday_sun0 = date.weekday().num_days_from_sunday();
    let hour12 = match now.hour() % 12 {
        0 => 12,
        hour => hour,
    };
    let quarter = (date.month() - 1) / 3 + 1;
    let millis = now.and_utc().timestamp_subsec_millis();

    // Longest first, so `MMMM` wins over `MM` over `M`.
    let tokens: &[(&str, String)] = &[
        ("YYYY", format!("{:04}", date.year())),
        ("MMMM", MONTHS_LONG[(date.month() - 1) as usize].to_string()),
        ("dddd", DAYS_LONG[weekday_sun0 as usize].to_string()),
        ("DDDo", ordinal(date.ordinal())),
        ("gggg", format!("{:04}", iso.year())),
        ("GGGG", format!("{:04}", iso.year())),
        ("SSS", format!("{:03}", millis)),
        ("MMM", MONTHS_SHORT[(date.month() - 1) as usize].to_string()),
        ("ddd", DAYS_SHORT[weekday_sun0 as usize].to_string()),
        ("DDD", date.ordinal().to_string()),
        ("YY", format!("{:02}", date.year().rem_euclid(100))),
        ("MM", format!("{:02}", date.month())),
        ("Mo", ordinal(date.month())),
        ("DD", format!("{:02}", date.day())),
        ("Do", ordinal(date.day())),
        ("dd", DAYS_MIN[weekday_sun0 as usize].to_string()),
        ("HH", format!("{:02}", now.hour())),
        ("hh", format!("{hour12:02}")),
        ("mm", format!("{:02}", now.minute())),
        ("ss", format!("{:02}", now.second())),
        ("SS", format!("{:02}", millis / 10)),
        ("Qo", ordinal(quarter)),
        ("WW", format!("{:02}", iso.week())),
        ("Wo", ordinal(iso.week())),
        ("ww", format!("{:02}", iso.week())),
        ("wo", ordinal(iso.week())),
        ("gg", format!("{:02}", iso.year().rem_euclid(100))),
        ("GG", format!("{:02}", iso.year().rem_euclid(100))),
        ("ZZ", local_offset(false)),
        ("Y", date.year().to_string()),
        ("M", date.month().to_string()),
        ("D", date.day().to_string()),
        ("d", weekday_sun0.to_string()),
        ("E", date.weekday().number_from_monday().to_string()),
        ("e", weekday_sun0.to_string()),
        ("H", now.hour().to_string()),
        ("h", hour12.to_string()),
        ("m", now.minute().to_string()),
        ("s", now.second().to_string()),
        ("S", (millis / 100).to_string()),
        ("A", if now.hour() < 12 { "AM" } else { "PM" }.to_string()),
        ("a", if now.hour() < 12 { "am" } else { "pm" }.to_string()),
        ("Q", quarter.to_string()),
        ("W", iso.week().to_string()),
        ("w", iso.week().to_string()),
        ("X", now.and_utc().timestamp().to_string()),
        ("x", now.and_utc().timestamp_millis().to_string()),
        ("Z", local_offset(true)),
    ];

    let mut out = String::with_capacity(format.len());
    let mut rest = format;
    while !rest.is_empty() {
        if let Some(literal) = rest.strip_prefix('[') {
            match literal.find(']') {
                Some(close) => {
                    out.push_str(&literal[..close]);
                    rest = &literal[close + 1..];
                    continue;
                }
                None => {
                    out.push('[');
                    rest = literal;
                    continue;
                }
            }
        }
        match tokens.iter().find(|(token, _)| rest.starts_with(token)) {
            Some((token, value)) => {
                out.push_str(value);
                rest = &rest[token.len()..];
            }
            None => {
                let mut chars = rest.chars();
                if let Some(ch) = chars.next() {
                    out.push(ch);
                    rest = chars.as_str();
                }
            }
        }
    }
    out
}

/// The local UTC offset as `+05:30` (`Z`) or `+0530` (`ZZ`). Taken
/// from the current instant: a naive datetime carries no offset of
/// its own, and the offset on the formatted day can differ only
/// across a DST boundary.
fn local_offset(colon: bool) -> String {
    let offset = chrono::Local::now().offset().to_string();
    if colon {
        offset
    } else {
        offset.replace(':', "")
    }
}

// ---- template picker -------------------------------------------------------

/// The template picker overlay: every template in the folder, each
/// with Insert (into the current note, at the caret) and New note
/// (create a note from it) actions.
pub(crate) fn render_picker(
    app: &NotesApp,
    theme: &Theme,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let painter = app.painter();
    let templates = app.template_list();
    let folder = app.templates_folder_display();

    let mut list = stack::column().gap(px(4.0));
    if templates.is_empty() {
        list = list.child(
            gpui::div()
                .py(px(16.0))
                .text_size(crate::ui_tokens::TEXT_BODY)
                .text_color(theme.text_muted)
                .child(format!(
                    "No templates found in {folder}. Add markdown files there, \
                     or change the templates folder in Settings."
                )),
        );
    }
    for template in templates {
        let insert_path = template.path.clone();
        let create_path = template.path.clone();
        let hover = theme.element_hover;
        list = list.child(
            stack::row()
                .id(SharedString::from(format!(
                    "template-row-{}",
                    template.relative
                )))
                .w_full()
                .items_center()
                .gap(px(10.0))
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(theme.border_faint)
                .hover(move |style| style.bg(hover))
                .child(
                    ui::icons::icon(glyph::FileText)
                        .size(crate::ui_tokens::ICON_15)
                        .text_color(theme.text_muted),
                )
                .child(
                    stack::column()
                        .flex_1()
                        .min_w_0()
                        .gap(px(1.0))
                        .child(
                            gpui::div()
                                .text_size(crate::ui_tokens::TEXT_BODY)
                                .text_color(theme.text)
                                .child(template.name.clone()),
                        )
                        .child(
                            gpui::div()
                                .text_size(crate::ui_tokens::TEXT_LABEL)
                                .text_color(theme.text_faint)
                                .child(template.relative.clone()),
                        ),
                )
                .child(picker_button(
                    theme,
                    format!("template-insert-{}", template.relative),
                    "Insert",
                    cx.listener(move |this, _, _, cx| {
                        this.insert_template(&insert_path, cx);
                    }),
                ))
                .child(picker_button(
                    theme,
                    format!("template-create-{}", template.relative),
                    "New note",
                    cx.listener(move |this, _, _, cx| {
                        this.create_note_from_template(&create_path, cx);
                    }),
                )),
        );
    }

    let card = stack::column()
        .w(px(560.0))
        .max_w(px(560.0))
        .max_h(px(640.0))
        .rounded(px(12.0))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface_overlay)
        .p(px(24.0))
        .gap(px(12.0))
        .child(
            stack::row()
                .items_center()
                .gap(px(8.0))
                .child(
                    gpui::div()
                        .flex_1()
                        .text_size(crate::ui_tokens::TEXT_TITLE)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child("Templates"),
                )
                .child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .text_color(theme.text_faint)
                        .child(folder),
                )
                .child(
                    shell::icon(theme, painter, "templates-close", glyph::X, false)
                        .id("templates-close")
                        .tooltip(|window, cx| {
                            ui::tooltip::Tooltip::text("Close templates", window, cx)
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.close_template_picker(cx))),
                ),
        )
        .child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(
                    "Insert expands {{title}}, {{date}}, {{time}} and dynamic \
                     <% tp.* %> blocks into the current note at the caret; \
                     New note creates a note from the template.",
                ),
        )
        .child(
            scroll::pane("template-picker-list", Axes::Vertical)
                .flex_1()
                .min_h_0()
                .child(list),
        )
        .child(stack::row().justify_end().child(picker_button(
            theme,
            "template-picker-settings".to_string(),
            "Template settings…",
            cx.listener(|this, _, _, cx| this.open_templates_settings(cx)),
        )));

    gpui::div()
        .id("templates-overlay")
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(theme.scrim())
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|this, _, _, cx| this.close_template_picker(cx)),
        )
        .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
        .child(
            gpui::div()
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(card),
        )
        .into_any_element()
}

fn picker_button(
    theme: &Theme,
    id: String,
    label: &'static str,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let hover = theme.element_hover;
    gpui::div()
        .id(SharedString::from(id))
        .flex_none()
        .px(px(12.0))
        .py(px(6.0))
        .rounded(px(8.0))
        .bg(theme.surface_raised)
        .border_1()
        .border_color(theme.border_faint)
        .text_size(crate::ui_tokens::TEXT_BODY)
        .text_color(theme.text)
        .hover(move |style| style.bg(hover))
        .cursor_pointer()
        .on_click(on_click)
        .child(label)
        .into_any_element()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use chrono::NaiveDate;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn at(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(year, month, day)
            .unwrap()
            .and_hms_opt(hour, minute, second)
            .unwrap()
    }

    fn temp_dir(tag: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "mindvault-templates-{tag}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn expands_title_date_time_and_cursor() {
        let now = at(2026, 12, 21, 15, 44, 9);
        let expanded = expand(
            "# {{title}}\n\n{{date}} {{time}}\n\n{{cursor}}Start.\n",
            "2026-12-21",
            now,
        );
        assert_eq!(
            expanded.text,
            "# 2026-12-21\n\n2026-12-21 15:44\n\nStart.\n"
        );
        assert_eq!(expanded.cursor, Some(32));
    }

    #[test]
    fn expands_custom_date_and_time_formats() {
        let now = at(2026, 12, 21, 15, 44, 9);
        let expanded = expand(
            "{{date:dddd, MMMM Do YYYY}} at {{time:h:mm:ss A}}",
            "Note",
            now,
        );
        // 2026-12-21 is a Monday.
        assert_eq!(expanded.text, "Monday, December 21st 2026 at 3:44:09 PM");
        assert_eq!(expanded.cursor, None);
    }

    #[test]
    fn whitespace_inside_braces_is_tolerated() {
        let now = at(2026, 1, 5, 9, 5, 0);
        assert_eq!(
            expand("{{ title }} {{ date }}", "Hi", now).text,
            "Hi 2026-01-05"
        );
    }

    #[test]
    fn unknown_and_unclosed_variables_survive() {
        let now = at(2026, 1, 5, 9, 5, 0);
        let expanded = expand("{{author}} and {{date", "Hi", now);
        assert_eq!(expanded.text, "{{author}} and {{date");
        assert_eq!(expanded.cursor, None);
    }

    #[test]
    fn only_the_first_cursor_marker_counts() {
        let now = at(2026, 1, 5, 9, 5, 0);
        let expanded = expand("a{{cursor}}b{{cursor}}c", "Hi", now);
        assert_eq!(expanded.text, "abc");
        assert_eq!(expanded.cursor, Some(1));
    }

    #[test]
    fn moment_tokens_render_like_moment() {
        // 2021-01-01: a Friday, ISO week 53 of ISO year 2020.
        let now = at(2021, 1, 1, 0, 5, 9);
        assert_eq!(format_moment(now, "YYYY-MM-DD"), "2021-01-01");
        assert_eq!(format_moment(now, "YY-M-D"), "21-1-1");
        assert_eq!(format_moment(now, "MMM MMMM Mo"), "Jan January 1st");
        assert_eq!(format_moment(now, "ddd dddd dd d E"), "Fri Friday Fr 5 5");
        assert_eq!(format_moment(now, "gggg-[W]WW"), "2020-W53");
        assert_eq!(format_moment(now, "Q Qo"), "1 1st");
        assert_eq!(format_moment(now, "HH:mm:ss"), "00:05:09");
        assert_eq!(format_moment(now, "h:mm a"), "12:05 am");
        assert_eq!(format_moment(now, "DDD"), "1");
        assert_eq!(format_moment(now, "[Week] WW [of] gggg"), "Week 53 of 2020");
    }

    #[test]
    fn moment_ordinals_and_quarters() {
        let cases = [
            (1, "1st"),
            (2, "2nd"),
            (3, "3rd"),
            (4, "4th"),
            (11, "11th"),
            (12, "12th"),
            (13, "13th"),
            (21, "21st"),
            (22, "22nd"),
            (23, "23rd"),
            (31, "31st"),
        ];
        for (day, expected) in cases {
            assert_eq!(format_moment(at(2026, 1, day, 12, 0, 0), "Do"), expected);
        }
        assert_eq!(
            format_moment(at(2026, 11, 15, 12, 0, 0), "[Q]Q YYYY"),
            "Q4 2026"
        );
    }

    #[test]
    fn splice_replaces_selection_and_places_caret() {
        let insertion = Expanded {
            text: "XY".to_string(),
            cursor: Some(1),
        };
        let (out, caret) = splice("abcd", 1, 3, &insertion);
        assert_eq!(out, "aXYd");
        assert_eq!(caret, 2);
        // No cursor marker: caret lands past the insertion; reversed
        // and out-of-range offsets are clamped, not panics.
        let plain = Expanded {
            text: "Z".to_string(),
            cursor: None,
        };
        let (out, caret) = splice("abcd", 3, 1, &plain);
        assert_eq!(out, "aZd");
        assert_eq!(caret, 2);
        let (out, caret) = splice("ab", 99, 99, &plain);
        assert_eq!(out, "abZ");
        assert_eq!(caret, 3);
    }

    #[test]
    fn folder_resolution_defaults_and_refuses_escapes() {
        let vault = Path::new("/vault");
        assert_eq!(
            resolve_folder(vault, ""),
            Some(PathBuf::from("/vault/Templates"))
        );
        assert_eq!(
            resolve_folder(vault, "meta/tpl"),
            Some(PathBuf::from("/vault/meta/tpl"))
        );
        assert_eq!(
            resolve_folder(vault, "/shared/tpl"),
            Some(PathBuf::from("/shared/tpl"))
        );
        assert_eq!(resolve_folder(vault, "../outside"), None);
        assert_eq!(resolve_folder(vault, "a/../../outside"), None);
    }

    #[test]
    fn lists_templates_recursively_sorted() {
        let vault = temp_dir("list");
        let folder = vault.join("Templates");
        std::fs::create_dir_all(folder.join("journal")).unwrap();
        std::fs::create_dir_all(folder.join(".hidden")).unwrap();
        std::fs::write(folder.join("Meeting.md"), "m").unwrap();
        std::fs::write(folder.join("journal/Daily.md"), "d").unwrap();
        std::fs::write(folder.join("notes.txt"), "not a template").unwrap();
        std::fs::write(folder.join(".hidden/Secret.md"), "s").unwrap();
        std::fs::write(folder.join(".Draft.md"), "s").unwrap();

        let templates = list_templates(&vault, "");
        let relatives: Vec<&str> = templates.iter().map(|t| t.relative.as_str()).collect();
        assert_eq!(relatives, vec!["journal/Daily", "Meeting"]);
        assert_eq!(templates[0].name, "Daily");

        // Lookup by relative path, bare stem, either case, with .md.
        assert!(find_template(&vault, "", "journal/Daily").is_some());
        assert!(find_template(&vault, "", "daily").is_some());
        assert!(find_template(&vault, "", "Meeting.md").is_some());
        assert!(find_template(&vault, "", "Nope").is_none());
        assert!(find_template(&vault, "", "  ").is_none());
        std::fs::remove_dir_all(&vault).ok();
    }
}
