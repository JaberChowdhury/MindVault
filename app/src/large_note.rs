//! Large-note mode (Wave 6.5 editor/render stress).
//!
//! The scenario audit found a 1.25 MB note roughly tripling shot wall
//! time with no indication anything was different. Past
//! [`LARGE_NOTE_BYTES`] a note gets a slim banner saying rendering is
//! reduced, and the renderer caps in `markdown::render::caps` are
//! what that means concretely: huge fences paint a bounded preview
//! without syntax highlighting, huge tables paint bounded rows with
//! estimated column widths, embeds past a per-note count do not
//! expand, and a transcluded note previews a bounded prefix. Every
//! cap lifts while the selection is in the block, so editing is
//! never truncated — only reading is.
//!
//! The banner is not dismissible: it is the indicator that the caps
//! are in play, the way VS Code keeps its large-file notice. It is
//! one line and costs one `len()` per frame.

use gpui::{AnyElement, div, prelude::*, px};
use theme::{TextStyle, Theme};

use crate::app::NotesApp;
use crate::shell;

/// Notes larger than this are "large": banner + reduced rendering.
/// Matches the vault index's per-note body cap, so a note the index
/// truncates is also a note the editor treats as large.
pub(crate) const LARGE_NOTE_BYTES: usize = 1024 * 1024;

pub(crate) fn is_large(bytes: usize) -> bool {
    bytes > LARGE_NOTE_BYTES
}

fn format_mib(bytes: usize) -> String {
    format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
}

/// The banner for `note`, or `None` when it is not large. Size is
/// the committed body plus frontmatter; uncommitted typing can lag
/// it by an edit, which only delays the banner, never truncates.
pub(crate) fn banner(app: &NotesApp, note: usize, theme: &Theme) -> Option<AnyElement> {
    let note = app.notes.get(note)?;
    let bytes = note.source.len() + note.frontmatter.as_deref().map_or(0, str::len);
    if !is_large(bytes) {
        return None;
    }
    Some(
        div()
            .flex_none()
            .w_full()
            .px(px(theme::layout::space_12()))
            .py(px(theme::layout::space_6()))
            .bg(theme.surface_raised)
            .border_b_1()
            .border_color(theme.border)
            .child(
                shell::text(
                    TextStyle::Callout,
                    theme.text_muted,
                    format!(
                        "Large note ({}) — reduced rendering: huge code blocks, tables \
                         and embeds paint bounded previews. Click into a block to edit it in full.",
                        format_mib(bytes)
                    ),
                )
                .w_full(),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_threshold_is_strictly_over_a_mebibyte() {
        assert!(!is_large(0));
        assert!(!is_large(LARGE_NOTE_BYTES));
        assert!(is_large(LARGE_NOTE_BYTES + 1));
    }

    #[test]
    fn sizes_format_in_mebibytes() {
        assert_eq!(format_mib(1024 * 1024), "1.0 MiB");
        assert_eq!(format_mib(5 * 1024 * 1024 + 512 * 1024), "5.5 MiB");
    }
}
