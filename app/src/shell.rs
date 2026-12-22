//! The app's own chrome: the panes, bars and rows the shell repeats, each one
//! built on the library's wrappers so no place in the app restates a metric
//! the theme already owns.
//!
//! A row is `stack::row`, a control is `theme.icon_button`, a list entry is
//! `theme.ghost` or `tree::tree_row`. What is left as a number is Obsidian's,
//! not the theme's: the pitch of a file-tree row was measured from its default
//! dark theme at 100% (screenshot 2026-12-08 11-31-16) and is the host's
//! deliberate override.

use gpui::{AnyElement, Context, Div, Hsla, SharedString, Stateful, prelude::*, px};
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
    stack::row().flex_none().w_full().px(px(6.0))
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
        .w(px(32.0))
        .h(px(32.0))
        .when(active, |button| button.bg(theme.element_hover))
}

/// A clickable row: the library's ghost, which already carries the pointer, the
/// corner and the hover wash.
pub fn item(theme: &Theme, id: impl Into<gpui::ElementId>) -> Stateful<Div> {
    theme.ghost(id)
}

/// One of the window's caption buttons, drawn the way dbdelve draws them on a
/// client-decorated window: a compact chip in the control radius, washed on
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
        .size(px(24.0))
        .rounded(px(Theme::control_radius()))
        .cursor_pointer()
        .hover(move |chip| chip.bg(wash))
        .child(ui::icons::icon(icon).size(px(14.0)).text_color(theme.text))
}

/// The diff panes' Wrap toggle chip: one control, both headers
/// (version history + Git diff), persisted via `toggle_diff_wrap`.
pub fn diff_wrap_chip(
    theme: &Theme,
    wrap: bool,
    cx: &mut Context<crate::app::NotesApp>,
) -> AnyElement {
    gpui::div()
        .id("diff-wrap")
        .role(gpui::Role::Switch)
        .aria_label("Wrap long lines")
        .aria_toggled(if wrap {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .px(px(10.0))
        .py(px(5.0))
        .rounded(px(6.0))
        .text_size(px(11.0))
        .cursor_pointer()
        .bg(if wrap {
            theme.accent
        } else {
            theme.surface_raised
        })
        .text_color(if wrap {
            theme.on_accent
        } else {
            theme.text_muted
        })
        .hover(|s| s.bg(theme.element_hover))
        .tooltip(|window, cx| {
            ui::tooltip::Tooltip::text("Wrap long lines instead of cutting them off", window, cx)
        })
        .on_click(cx.listener(|this, _, _, cx| this.toggle_diff_wrap(cx)))
        .child("Wrap")
        .into_any_element()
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
    stack::column()
        .p(px(10.0))
        .child(text(TextStyle::Callout, theme.text_muted, copy))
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
