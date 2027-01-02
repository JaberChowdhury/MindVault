//! Shared plumbing for the Wave 10 visual surfaces (slides, mind map,
//! chart blocks): the per-vault settings they write through, and the
//! save-prompt export every one of them offers.
//!
//! Bezel-first check (Wave 10): `crates/ui` has no chart, presentation
//! or mind-map component — `ui::stats` is a performance meter, and the
//! canvas crate's mindmap layout is for `.canvas` boards, not a
//! read-only heading tree. So the three surfaces paint natively with
//! GPUI canvas/divs in the graph pane's idiom, reusing Bezel theme
//! tokens, chips and icon buttons for their chrome.

use std::path::{Path, PathBuf};

use gpui::{Context, SharedString, prelude::*, px};
use serde::{Deserialize, Serialize};
use theme::Theme;

use crate::app::NotesApp;

/// Per-vault visual-surface settings, persisted in
/// `.mindvault/state.json` and written through on every change, like
/// the graph settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct VisualSettings {
    /// Mind map: show wikilink children under their heading.
    #[serde(default = "default_true")]
    pub(crate) mindmap_links: bool,
    /// Slides: open straight into the speaker view.
    #[serde(default)]
    pub(crate) slides_speaker: bool,
}

fn default_true() -> bool {
    true
}

impl Default for VisualSettings {
    fn default() -> Self {
        Self {
            mindmap_links: true,
            slides_speaker: false,
        }
    }
}

/// A small pill button in the graph pane's chip idiom, shared by the
/// slides and mind-map headers.
pub(crate) fn chip(
    theme: &Theme,
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    active: bool,
) -> gpui::Stateful<gpui::Div> {
    let bg = if active {
        theme.accent_strong
    } else {
        theme.surface_raised
    };
    let fg = if active {
        theme.on_accent
    } else {
        theme.text_muted
    };
    let hover_bg = if active {
        theme.accent_strong
    } else {
        theme.element_hover
    };
    gpui::div()
        .id(id.into())
        .px(px(theme::layout::space_10()))
        .py(px(theme::layout::space_5()))
        .rounded(px(theme::corner::radius(6.0)))
        .text_size(crate::ui_tokens::TEXT_LABEL)
        .cursor_pointer()
        .bg(bg)
        .text_color(fg)
        .hover(move |s| s.bg(hover_bg))
        .child(label.into())
}

/// In-app save prompt (name + vault folder; "Save as…" inside it
/// is the only OS dialog) and write `contents` there atomically.
/// The one export path for slides HTML/PDF and mind-map SVG/PNG.
pub(crate) fn export_file(
    app: &mut NotesApp,
    suggested: String,
    contents: Vec<u8>,
    cx: &mut Context<NotesApp>,
) {
    let dir = app
        .vault_path()
        .map(PathBuf::from)
        .or_else(crate::platform::home_dir)
        .unwrap_or_else(|| PathBuf::from("."));
    let extension = Path::new(&suggested)
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_default();
    app.open_save_prompt(
        "Export",
        dir,
        suggested,
        extension,
        crate::app::file_ops::SaveAction::Bytes { contents },
        cx,
    );
}
