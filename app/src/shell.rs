//! The app's own chrome: the panes, bars and rows the shell repeats, each one
//! built on the library's wrappers so no place in the app restates a metric
//! the theme already owns.
//!
//! A row is `stack::row`, a control is `theme.icon_button`, a list entry is
//! `theme.ghost` or `tree::tree_row`. What is left as a number is Obsidian's,
//! not the theme's: the pitch of a file-tree row was measured from its default
//! dark theme at 100% (screenshot 2026-12-08 11-31-16) and is the host's
//! deliberate override.

use gpui::{Div, Hsla, SharedString, Stateful, prelude::*, px};
use motion::{Fade, Painter};
use theme::{TextStyle, Theme, Typeset};
use ui::icons::Icon;
use ui::stack;
use ui::widgets::{ButtonStyle, Buttons};

/// The pitch of a tree row, measured from Obsidian's explorer: a 29px row on a
/// 31px step (screenshot 2026-12-08 11-31-16).
pub const TREE_ROW: f32 = 29.0;

/// A horizontal bar: full width, its children centred across the row.
pub fn bar() -> Div {
    stack::row()
        .flex_none()
        .w_full()
        .px(px(theme::layout::space_6()))
}

/// A vertical rail that hugs the width of its children — the ribbon, and the
/// action row under the sidebar's title.
pub fn rail() -> Div {
    stack::column().flex_none().items_center()
}

/// A side pane: the vault's explorer and the note's inspector share one tone.
/// The hairline that separates them from the page stays with the caller, which
/// knows which edge meets the page.
pub fn side_pane(theme: &Theme) -> Div {
    stack::column().flex_none().h_full().bg(theme.sidebar_bg())
}

/// The note pane: the page tone, holding the document and its strip.
pub fn page(theme: &Theme) -> Div {
    stack::column()
        .flex_1()
        .min_w_0()
        .h_full()
        .bg(theme.content_bg())
}

/// An accessible name from a control key/id: `sidebar-new-note` →
/// "Sidebar new note". Keys are already descriptive slugs; a screen
/// reader announcing the slug beats an unnamed button (Wave 11 a11y).
/// Callers with a better name chain `.aria_label(..)` after, which wins.
pub fn a11y_name(key: &str) -> String {
    let mut name = key.replace(['-', '_'], " ");
    if let Some(first) = name.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    name
}

/// A ghost icon control in the platform's hover fade. `active` paints the
/// resting wash a lit toggle keeps. Carries Button role + a name from
/// `key` for the accessibility tree; the caller adds id/click/tooltip.
pub fn icon(
    theme: &Theme,
    painter: Painter,
    key: impl Into<SharedString>,
    icon: impl Into<Icon>,
    active: bool,
) -> Stateful<Div> {
    let key: SharedString = key.into();
    let fade = Fade::new(painter, key.clone());
    theme
        .icon_button(icon, ButtonStyle::Ghost, Some(fade))
        .id(key.clone())
        .role(gpui::Role::Button)
        .aria_label(a11y_name(&key))
        .when(active, |button| button.aria_selected(true))
        // Transparent border so the keyboard focus ring
        // (`ui::focus::pressable` via `NotesApp::tab_press`) lands
        // on the control's own edge without moving the glyph.
        .border_1()
        .border_color(gpui::transparent_black())
        // Hit box follows the icon scale (clamped, so it never
        // shrinks below a usable target or balloons the ribbon).
        .w(crate::ui_tokens::icon_box(32.0))
        .h(crate::ui_tokens::icon_box(32.0))
        .when(active, |button| button.bg(theme.element_hover))
}

/// A clickable row: the library's ghost, which already carries the pointer, the
/// corner and the hover wash.
pub fn item(theme: &Theme, id: impl Into<gpui::ElementId>) -> Stateful<Div> {
    theme.ghost(id)
}

/// One of the window's caption buttons, drawn the way the
/// default theme draws them on a client-decorated window: a compact chip in the control radius, washed on
/// hover, red for close. Close takes the window down; the other two are the
/// window's own.
pub fn caption_button(
    theme: &Theme,
    id: &'static str,
    icon: impl Into<Icon>,
    danger: bool,
) -> Stateful<Div> {
    let wash = match danger {
        true => theme.danger,
        false => theme.element_hover,
    };
    gpui::div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(a11y_name(id))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(crate::ui_tokens::icon_box(24.0))
        .border_1()
        .border_color(gpui::transparent_black())
        .rounded(px(Theme::control_radius()))
        .cursor_pointer()
        .hover(move |chip| chip.bg(wash))
        .child(
            ui::icons::icon(icon)
                .size(crate::ui_tokens::icon_14())
                .text_color(theme.text),
        )
}

/// One diff-header chip (Wrap, Split/Unified, search steppers,
/// expand-context, copy-hash): the shared shape both diff panes
/// paint, as a bare element — the caller wires it through
/// `NotesApp::tab_press` so it is a tab stop whose Enter/Space
/// and click run the same closure. `active` paints the accent
/// plate a lit toggle keeps.
pub fn diff_chip(
    theme: &Theme,
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    tooltip: &'static str,
    active: bool,
) -> Stateful<Div> {
    let label: SharedString = label.into();
    gpui::div()
        .id(id.into())
        .role(gpui::Role::Button)
        .aria_label(label.clone())
        .px(px(theme::layout::space_10()))
        .py(px(theme::layout::space_5()))
        .rounded(px(theme::corner::radius(6.0)))
        .border_1()
        .border_color(gpui::transparent_black())
        .text_size(crate::ui_tokens::TEXT_LABEL)
        .cursor_pointer()
        .bg(if active {
            theme.accent
        } else {
            theme.surface_raised
        })
        .text_color(if active {
            theme.on_accent
        } else {
            theme.text_muted
        })
        .hover(|s| s.bg(theme.element_hover))
        .tooltip(move |window, cx| ui::tooltip::Tooltip::text(tooltip, window, cx))
        .child(label)
}

/// The diff panes' Wrap toggle chip: one control, both headers
/// (version history + Git diff), persisted via `toggle_diff_wrap`.
pub fn diff_wrap_chip(theme: &Theme, wrap: bool) -> Stateful<Div> {
    diff_chip(
        theme,
        "diff-wrap",
        "Wrap",
        "Wrap long lines instead of cutting them off",
        wrap,
    )
    .role(gpui::Role::Switch)
    .aria_label("Wrap long lines")
    .aria_toggled(if wrap {
        gpui::Toggled::True
    } else {
        gpui::Toggled::False
    })
}

/// The diff panes' second header row (Wave 14): search-in-diff
/// field with match count and prev/next steppers, the
/// expand-context chip, and (history only) copy-hash. Both panes
/// paint this one toolbar; they differ only in the callbacks.
/// Every chip is a tab stop via `NotesApp::tab_press`.
pub struct DiffTools {
    /// Id prefix so the two panes' controls never collide.
    pub prefix: &'static str,
    /// "3 matches" / "2 of 5" / "No matches" — computed by caller.
    pub match_label: String,
    /// Current context lines around hunks.
    pub context: u32,
    /// Short hash to offer copying; `None` hides the chip
    /// (the working diff has no commit to name).
    pub copy_label: Option<String>,
}

pub fn diff_toolbar(
    theme: &Theme,
    app: &crate::app::NotesApp,
    tools: DiffTools,
    field: gpui::Entity<ui::input::TextField>,
    cx: &mut gpui::Context<crate::app::NotesApp>,
    step: fn(&mut crate::app::NotesApp, i32, &mut gpui::Context<crate::app::NotesApp>),
    expand: fn(&mut crate::app::NotesApp, &mut gpui::Context<crate::app::NotesApp>),
    copy: fn(&mut crate::app::NotesApp, &mut gpui::Context<crate::app::NotesApp>),
) -> Div {
    let prefix = tools.prefix;
    let mut row = stack::row()
        .flex_none()
        .items_center()
        .gap(px(theme::layout::space_6()))
        .px(px(theme::layout::space_14()))
        .py(px(theme::layout::space_6()))
        .border_b_1()
        .border_color(theme.border_faint)
        .bg(theme.sidebar_bg())
        .child(
            gpui::div()
                .w(px(theme::layout::WIDTH_200))
                .flex_none()
                .child(field),
        )
        .child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_muted)
                .child(tools.match_label),
        )
        .child(app.tab_press(
            theme,
            &format!("{prefix}-search-prev"),
            diff_chip(
                theme,
                format!("{prefix}-search-prev"),
                "↑ Prev",
                "Previous search match in this diff",
                false,
            ),
            cx,
            move |this, _window, cx| step(this, -1, cx),
        ))
        .child(app.tab_press(
            theme,
            &format!("{prefix}-search-next"),
            diff_chip(
                theme,
                format!("{prefix}-search-next"),
                "↓ Next",
                "Next search match in this diff",
                false,
            ),
            cx,
            move |this, _window, cx| step(this, 1, cx),
        ))
        .child(spacer())
        .child(app.tab_press(
            theme,
            &format!("{prefix}-expand-context"),
            diff_chip(
                theme,
                format!("{prefix}-expand-context"),
                if tools.context >= 100 {
                    format!("Context {}", tools.context)
                } else {
                    format!("Context {} +", tools.context)
                },
                "Show more unchanged lines around each change",
                false,
            ),
            cx,
            move |this, _window, cx| expand(this, cx),
        ));
    if let Some(hash) = tools.copy_label {
        row = row.child(app.tab_press(
            theme,
            &format!("{prefix}-copy-hash"),
            diff_chip(
                theme,
                format!("{prefix}-copy-hash"),
                format!("Copy {hash}"),
                "Copy the full commit hash",
                false,
            ),
            cx,
            move |this, _window, cx| copy(this, cx),
        ));
    }
    row
}

/// Match-count label for [`diff_toolbar`]: `current` is the
/// 0-based stepper position within `matches`.
pub fn diff_match_label(query: &str, matches: usize, current: usize) -> String {
    if query.trim().is_empty() {
        "Search this diff".to_string()
    } else if matches == 0 {
        "No matches".to_string()
    } else {
        format!("{} of {matches}", current.min(matches - 1) + 1)
    }
}

/// A line of shell text: the ladder owns the size, the caller the tone.
pub fn text(role: TextStyle, tint: Hsla, value: impl Into<SharedString>) -> Div {
    gpui::div()
        .text_style(role)
        .text_color(tint)
        .child(value.into())
}

/// A line that takes the room left and truncates — a label in a row whose
/// trailing content must keep its place.
pub fn line(theme: &Theme, value: impl Into<SharedString>) -> Div {
    // Primary tone explicitly: a bare div inherits GPUI's default
    // (near-black) ink, which made tag/related/backlink row titles
    // unreadable on dark side panes (MD bug 2026-12-22).
    gpui::div()
        .flex_1()
        .min_w_0()
        .truncate()
        .text_style(TextStyle::Callout)
        .text_color(theme.text)
        .child(value.into())
}

/// What a panel says when it has nothing to paint. Muted, not
/// faint: this is the panel's only copy, at Callout size — the
/// same role `theme.empty_state` gives its hint — and faint
/// measured 1.7–3.3:1 across families before the ink floors.
pub fn hint(theme: &Theme, copy: impl Into<SharedString>) -> Div {
    stack::column().p(px(theme::layout::space_10())).child(text(
        TextStyle::Callout,
        theme.text_muted,
        copy,
    ))
}

/// placeholder a bar's clusters to its ends. `min_w_0`
/// matters: a flex child's automatic minimum is its content, and
/// without it the spacer refuses to shrink, pushing the trailing
/// cluster off a narrow bar instead of giving way (the status bar
/// at 760px, the ribbon in a short window).
pub fn spacer() -> Div {
    stack::row().flex_1().min_w_0().min_h_0()
}

/// A tooltip closure naming a control and, where its command is bound,
/// the effective chord — rebinding in Settings → Hotkeys moves the
/// hint with it. Unbound commands get the plain label. This is the
/// one way icon-only buttons should be labelled (see
/// `context/no-unwrap.md`, tooltip section).
pub fn command_tip(
    label: &'static str,
    command_id: &'static str,
    overrides: &crate::commands::Overrides,
) -> impl Fn(&mut gpui::Window, &mut gpui::App) -> gpui::AnyView + 'static {
    let chord = crate::commands::command(command_id)
        .and_then(|command| crate::commands::effective_chord(command, overrides))
        .map(|chord| chord.display());
    move |window, cx| match &chord {
        Some(chord) => ui::tooltip::Tooltip::with_keystroke(label, chord.clone(), window, cx),
        None => ui::tooltip::Tooltip::text(label, window, cx),
    }
}

#[cfg(test)]
mod tests {
    use super::a11y_name;

    #[test]
    fn a11y_name_humanises_keys() {
        assert_eq!(a11y_name("sidebar-new-note"), "Sidebar new note");
        assert_eq!(a11y_name("window-close"), "Window close");
        assert_eq!(a11y_name(""), "");
    }
}
