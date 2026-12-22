//! Reading view: the third way a tab can show a note (Wave 10).
//!
//! Obsidian has three faces for a markdown tab — Reading view
//! (rendered, read-only), Live Preview (rendered, editable) and
//! Source mode (the markdown itself, editable) — and remembers the
//! choice per tab. Bezel's editor owns the two editing faces
//! (`editor::Mode::Blocks` / `Mode::Source`); reading is not an
//! editing face at all, so it lives here at the app layer on top of
//! Bezel's read-only renderer (`markdown::render::selectable`):
//! the editor entity stays mounted in the tab (caret, undo history
//! and folds intact) but is not painted, focused or fed input
//! while the tab reads. Links, embeds, tables, callouts, math and
//! mermaid all render through the same `markdown::render_with`
//! path live preview uses, minus the caret, the gutter handle,
//! table controls and every other editing affordance.
//!
//! [`ViewMode`] is the per-tab truth; the editor's own mode is
//! derived from it (reading keeps the document in blocks form).
//! The choice persists in the per-vault layout (`layout.rs`,
//! `PaneLayout::modes`), written through on every switch like the
//! rest of the workspace state.

use std::collections::HashMap;

use gpui::FocusHandle;
use markdown::{BlockLayouts, Cursor, Selection};

/// How one tab shows its note.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ViewMode {
    /// Rendered and editable (the editor's blocks form).
    #[default]
    LivePreview,
    /// The markdown text itself, editable.
    Source,
    /// Rendered and read-only: no caret, no editing, links live.
    Reading,
}

impl ViewMode {
    #[cfg(test)]
    pub(crate) const ALL: [Self; 3] = [Self::Reading, Self::LivePreview, Self::Source];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Reading => "Reading view",
            Self::LivePreview => "Live preview",
            Self::Source => "Source mode",
        }
    }

    /// The persisted spelling (layout state files).
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Reading => "reading",
            Self::LivePreview => "live-preview",
            Self::Source => "source",
        }
    }

    /// Read a persisted spelling back. Anything unrecognized (a
    /// hand-edited or future state file) is live preview, the
    /// default a new tab opens in — never a guess at reading.
    pub(crate) fn parse(stored: &str) -> Self {
        match stored {
            "reading" => Self::Reading,
            "source" => Self::Source,
            _ => Self::LivePreview,
        }
    }

    pub(crate) fn is_reading(self) -> bool {
        self == Self::Reading
    }

    pub(crate) fn is_editing(self) -> bool {
        self != Self::Reading
    }

    /// The form the tab's editor holds while the tab shows this
    /// mode. Reading keeps the blocks form so the read-only render
    /// and a return to live preview both see the document as it
    /// reads, and the caret survives the round trip.
    pub(crate) fn editor_mode(self) -> editor::Mode {
        match self {
            Self::Source => editor::Mode::Source,
            Self::LivePreview | Self::Reading => editor::Mode::Blocks,
        }
    }

    /// Obsidian's Ctrl/Cmd+E: reading <-> editing, returning to
    /// whichever editing face the tab last used (`edit_mode`).
    pub(crate) fn toggled_reading(self, edit_mode: Self) -> Self {
        match self {
            Self::Reading => edit_mode.editing_or_default(),
            Self::LivePreview | Self::Source => Self::Reading,
        }
    }

    /// The live-preview/source toggle. From reading it goes to
    /// source (the face the toggle names), so the chord always
    /// lands somewhere editable and predictable.
    pub(crate) fn toggled_source(self) -> Self {
        match self {
            Self::Source => Self::LivePreview,
            Self::LivePreview | Self::Reading => Self::Source,
        }
    }

    /// The next face in reading -> live preview -> source order
    /// (the status-bar mode chip cycles).
    pub(crate) fn cycled(self) -> Self {
        match self {
            Self::Reading => Self::LivePreview,
            Self::LivePreview => Self::Source,
            Self::Source => Self::Reading,
        }
    }

    fn editing_or_default(self) -> Self {
        if self.is_editing() {
            self
        } else {
            Self::LivePreview
        }
    }
}

/// One tab's view state: its mode, the editing face reading
/// returns to, and the read-only surface's own selection/focus/
/// fold state (kept per tab so switching away and back does not
/// lose a selection or a callout fold).
#[derive(Clone)]
pub(crate) struct TabView {
    pub(crate) mode: ViewMode,
    /// Last editing face (live preview or source); what leaving
    /// reading returns to. Never `Reading`.
    pub(crate) edit_mode: ViewMode,
    /// Text selection in reading view (pointer only; no caret).
    pub(crate) selection: Option<Selection>,
    pub(crate) dragging: bool,
    /// The unit (char/word/line) the current drag started on, so
    /// extending keeps the whole unit selected either direction.
    pub(crate) drag_anchor: Option<(Cursor, Cursor)>,
    /// Painted-block layouts for hit-testing the selection.
    pub(crate) layouts: BlockLayouts,
    /// Callout/`<details>` fold overrides by starting block.
    pub(crate) callout_folds: HashMap<usize, bool>,
    /// Keyboard focus for the read-only surface (copy chord).
    pub(crate) focus: FocusHandle,
}

impl TabView {
    pub(crate) fn new(cx: &mut gpui::App) -> Self {
        Self {
            mode: ViewMode::default(),
            edit_mode: ViewMode::LivePreview,
            selection: None,
            dragging: false,
            drag_anchor: None,
            layouts: BlockLayouts::default(),
            callout_folds: HashMap::new(),
            focus: cx.focus_handle(),
        }
    }

    /// A second pane's view of the same tab: same face, its own
    /// selection/layouts/focus.
    pub(crate) fn mirroring(other: &Self, cx: &mut gpui::App) -> Self {
        Self {
            mode: other.mode,
            edit_mode: other.edit_mode,
            ..Self::new(cx)
        }
    }

    /// Switch faces, remembering the editing face for the return
    /// from reading. Returns whether anything changed.
    pub(crate) fn set(&mut self, mode: ViewMode) -> bool {
        if mode.is_editing() {
            self.edit_mode = mode;
        }
        if self.mode == mode {
            return false;
        }
        self.mode = mode;
        if mode != ViewMode::Reading {
            // A stale reading selection must not reappear over
            // text that may have been edited since.
            self.selection = None;
            self.dragging = false;
            self.drag_anchor = None;
        }
        true
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn persisted_spellings_round_trip_and_default_safely() {
        for mode in ViewMode::ALL {
            assert_eq!(ViewMode::parse(mode.as_str()), mode);
        }
        assert_eq!(ViewMode::parse(""), ViewMode::LivePreview);
        assert_eq!(ViewMode::parse("preview"), ViewMode::LivePreview);
        assert_eq!(ViewMode::parse("READING"), ViewMode::LivePreview);
        assert_eq!(ViewMode::default(), ViewMode::LivePreview);
    }

    #[test]
    fn reading_keeps_the_blocks_form_in_the_editor() {
        assert_eq!(ViewMode::Reading.editor_mode(), editor::Mode::Blocks);
        assert_eq!(ViewMode::LivePreview.editor_mode(), editor::Mode::Blocks);
        assert_eq!(ViewMode::Source.editor_mode(), editor::Mode::Source);
    }

    #[test]
    fn ctrl_e_returns_to_the_last_editing_face() {
        // Live preview -> reading -> live preview.
        assert_eq!(
            ViewMode::LivePreview.toggled_reading(ViewMode::LivePreview),
            ViewMode::Reading
        );
        assert_eq!(
            ViewMode::Reading.toggled_reading(ViewMode::LivePreview),
            ViewMode::LivePreview
        );
        // Source -> reading -> source (not live preview).
        assert_eq!(
            ViewMode::Source.toggled_reading(ViewMode::Source),
            ViewMode::Reading
        );
        assert_eq!(
            ViewMode::Reading.toggled_reading(ViewMode::Source),
            ViewMode::Source
        );
        // A corrupt edit_mode can never strand the tab in reading.
        assert_eq!(
            ViewMode::Reading.toggled_reading(ViewMode::Reading),
            ViewMode::LivePreview
        );
    }

    #[test]
    fn source_toggle_and_cycle_cover_all_three_faces() {
        assert_eq!(ViewMode::LivePreview.toggled_source(), ViewMode::Source);
        assert_eq!(ViewMode::Source.toggled_source(), ViewMode::LivePreview);
        assert_eq!(ViewMode::Reading.toggled_source(), ViewMode::Source);
        assert_eq!(ViewMode::Reading.cycled(), ViewMode::LivePreview);
        assert_eq!(ViewMode::LivePreview.cycled(), ViewMode::Source);
        assert_eq!(ViewMode::Source.cycled(), ViewMode::Reading);
    }
}
