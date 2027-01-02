//! Shared modal shell (MD, 2026-12-22): every dialog matches the
//! Settings modal — opaque card (no ghosting text through glass),
//! a topbar row like the main app topbar (title left, close X
//! top-right), same radius/border/scrim/spacing/typography.

use gpui::{Div, Stateful, prelude::*, px};
use theme::Theme;
use ui::icons::glyph;
use ui::stack;

use crate::shell;

pub const TOPBAR_H: f32 = 48.0;
pub const NAV_W: f32 = 248.0;
pub const RADIUS: f32 = 12.0;

/// Close X for the modal topbar: 32px ghost icon button, tooltip,
/// caller attaches `on_click`.
pub fn close_button(
    theme: &Theme,
    painter: motion::Painter,
    id: &'static str,
    tooltip: &'static str,
) -> Stateful<Div> {
    topbar_button(theme, painter, id, glyph::X, tooltip)
}

/// Any other topbar icon button (e.g. Settings' pop-out), same
/// 32px ghost shape as the close X.
pub fn topbar_button(
    theme: &Theme,
    painter: motion::Painter,
    id: &'static str,
    icon: &'static [u8],
    tooltip: &'static str,
) -> Stateful<Div> {
    shell::icon(theme, painter, id, icon, false)
        .flex_none()
        .border_1()
        .border_color(gpui::transparent_black())
        .tooltip(move |window, cx| ui::tooltip::Tooltip::text(tooltip, window, cx))
}

/// Modal topbar: full-width row, title left, close X top-right.
/// `close` is the caller's close button (see [`close_button`]).
pub fn topbar(theme: &Theme, title: &str, close: impl IntoElement) -> Div {
    topbar_with(theme, title, gpui::div().flex_1(), close)
}

/// Topbar with a caller-supplied middle: the settings window
/// puts its drag grip there, the modal a plain spacer. `actions`
/// is the right-hand cluster (pop-out, close X, …).
pub fn topbar_with(
    theme: &Theme,
    title: &str,
    middle: impl IntoElement,
    actions: impl IntoElement,
) -> Div {
    stack::row()
        .flex_none()
        .w_full()
        .h(px(TOPBAR_H))
        .items_center()
        .gap(px(theme::layout::space_8()))
        .pl(px(theme::layout::space_16()))
        .pr(px(theme::layout::space_8()))
        .bg(theme.sidebar_bg())
        .border_b_1()
        .border_color(theme.border_faint)
        .child(
            gpui::div()
                .flex_none()
                .truncate()
                .text_size(crate::ui_tokens::TEXT_HEADLINE)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child(title.to_string()),
        )
        .child(middle)
        .child(actions)
}

/// Content header under the topbar (tab title + description), the
/// Settings proportions. No close button here — that's the topbar's.
pub fn content_header(theme: &Theme, title: &str, description: &str) -> Div {
    stack::row()
        .flex_none()
        .w_full()
        .items_start()
        .px(px(theme::layout::space_28()))
        .pt(px(theme::layout::space_22()))
        .pb(px(theme::layout::space_16()))
        .border_b_1()
        .border_color(theme.border_faint)
        .child(
            stack::column()
                .gap(px(theme::layout::space_4()))
                .child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_TITLE_LG)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(title.to_string()),
                )
                .child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_BODY)
                        .text_color(theme.text_muted)
                        .child(description.to_string()),
                ),
        )
}

/// Opaque modal card shell: column, caller adds topbar + body.
pub fn card(theme: &Theme) -> Div {
    stack::column()
        .gap(px(theme::layout::space_0()))
        .rounded(px(theme::corner::radius(RADIUS)))
        .border_1()
        .border_color(theme.border_strong)
        .overflow_hidden()
        .bg(theme.modal_bg())
        .shadow(theme::hig::Elevation::Dialog.shadows())
}

/// Full-window scrim backdrop centering the card. Caller attaches
/// the close-on-click listener. Occludes: overlays render above
/// the window frame, so without it a click on the scrim (or a
/// card control near a corner) also hits the caption buttons /
/// app underneath — the presentation-exit bug. Backdrop-click
/// dismiss still works: it is this element's own handler.
pub fn backdrop(theme: &Theme, id: &'static str) -> Stateful<Div> {
    gpui::div()
        .id(id)
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .p(px(theme::layout::space_24()))
        .bg(theme.scrim())
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    /// Regression (presentation-exit bug, audited app-wide): every
    /// full-window scrim overlay renders above the window frame,
    /// so its root must `.occlude()` or clicks fall through to the
    /// caption buttons / app underneath. No GPUI click-through
    /// harness exists, so guard the property at the source, like
    /// the slides overlay test. The which-key panel is the one
    /// deliberate exception (passive hint, not a modal).
    #[test]
    fn every_scrim_overlay_root_occludes() {
        let overlays: &[(&str, &str)] = &[
            (include_str!("modal.rs"), "pub fn backdrop"),
            (
                include_str!("app/bases_pane.rs"),
                "\"mermaid-viewer-backdrop\"",
            ),
            (include_str!("app/import_pane.rs"), "fn overlay_backdrop("),
            (include_str!("app/inspector.rs"), "\"help-overlay\""),
            (include_str!("app/organise.rs"), "\"tag-rename-overlay\""),
            (include_str!("app/paint.rs"), "\"tab-group-editor-overlay\""),
            (
                include_str!("app/paint.rs"),
                "\"workspace-switcher-overlay\"",
            ),
            (include_str!("app/vault.rs"), "\"snapshot-browser-overlay\""),
            (
                include_str!("app/vault_changes.rs"),
                "\"delete-confirm-overlay\"",
            ),
            (include_str!("commands.rs"), "\"command-palette-overlay\""),
            (include_str!("git_panel.rs"), "\"{id}-overlay\""),
            (include_str!("iconize.rs"), "\"icon-picker-overlay\""),
            (
                include_str!("quick_capture.rs"),
                "\"quick-capture-overlay\"",
            ),
            (include_str!("switcher.rs"), "\"quick-switcher-overlay\""),
            (include_str!("sync_panel.rs"), "\"sync-dialog-backdrop\""),
            (include_str!("tasks.rs"), "\"task-dialog-overlay\""),
            (include_str!("templater.rs"), "\"template-prompt-overlay\""),
            (
                include_str!("vault_replace.rs"),
                "\"vault-replace-overlay\"",
            ),
        ];
        for (source, id) in overlays {
            let root = source.split(id).nth(1).expect("overlay root present");
            assert!(
                root[..root.len().min(400)].contains(".occlude()"),
                "{id} root must occlude"
            );
        }
    }
}
