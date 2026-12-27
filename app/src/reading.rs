//! Per-tab view modes: the four ways a tab can show a note.
//!
//! MindVault has four faces for a markdown tab — Block editor
//! (rendered blocks, editable; the original WYSIWYG face), Live
//! preview (rendered in place, editable, markdown syntax revealed
//! around the caret, Obsidian-style), Source mode (the markdown
//! itself, editable) and Reading view (rendered, read-only) — and
//! remembers the choice per tab. Bezel's editor owns the three
//! editing faces (`editor::Mode::Blocks` / `Mode::LivePreview` /
//! `Mode::Source`); reading is not an editing face at all, so it
//! lives here at the app layer on top of Bezel's read-only
//! renderer (`markdown::render::selectable`): the editor entity
//! stays mounted in the tab (caret, undo history and folds
//! intact) but is not painted, focused or fed input while the tab
//! reads. Links, embeds, tables, callouts, math and mermaid all
//! render through the same `markdown::render_with` path the
//! rendered editing faces use, minus the caret, the gutter
//! handle, table controls and every other editing affordance.
//!
//! [`ViewMode`] is the per-tab truth; the editor's own mode is
//! derived from it (reading keeps the document in blocks form).
//! The choice persists in the per-vault layout (`layout.rs`,
//! `PaneLayout::modes`), written through on every switch like the
//! rest of the workspace state.
//!
//! Persisted spellings and the legacy migration: before the
//! block/live split there were three faces and the blocks face
//! was called "live preview", persisted as `live-preview` in
//! layout files and as the default-editing-mode id. Reusing that
//! spelling for the new true Live preview would silently move
//! every existing tab and default to a face the user never chose,
//! so the new face persists as `live` and a stored
//! `live-preview` is read back as [`ViewMode::Blocks`] — the face
//! it always meant in a MindVault file. (An Obsidian import is
//! the opposite case: there `livePreview` really means Obsidian
//! Live Preview, so the importer writes the new `live` id; see
//! `obsidian_import.rs`.) New writes only ever produce `blocks` /
//! `live` / `source` / `reading`.

use std::collections::HashMap;

use gpui::FocusHandle;
use markdown::{BlockLayouts, Cursor, Selection};

/// How one tab shows its note.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ViewMode {
    /// Rendered blocks, editable (the editor's blocks form).
    /// The default a new tab opens in, and what a legacy
    /// `live-preview` spelling in an old state file means.
    #[default]
    Blocks,
    /// Rendered in place, editable, with the markdown syntax
    /// revealed around the caret (Obsidian's Live Preview; the
    /// editor's live-preview form).
    LivePreview,
    /// The markdown text itself, editable.
    Source,
    /// Rendered and read-only: no caret, no editing, links live.
    Reading,
}

impl ViewMode {
    /// Every face, in status-chip cycle order.
    #[cfg(test)]
    pub(crate) const ALL: [Self; 4] =
        [Self::Blocks, Self::LivePreview, Self::Source, Self::Reading];

    #[cfg(test)]
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Blocks => "Block editor",
            Self::LivePreview => "Live preview",
            Self::Source => "Source mode",
            Self::Reading => "Reading view",
        }
    }

    /// One-word face name for the status bar chip.
    pub(crate) fn short_label(self) -> &'static str {
        match self {
            Self::Blocks => "Block",
            Self::LivePreview => "Live",
            Self::Source => "Source",
            Self::Reading => "Reading",
        }
    }

    /// The persisted spelling (layout state files). True Live
    /// preview is `live`, not `live-preview`: that spelling is
    /// the legacy name of the block editor (see the module docs),
    /// so writing it would resurrect the ambiguity on the next
    /// read.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Blocks => "blocks",
            Self::LivePreview => "live",
            Self::Source => "source",
            Self::Reading => "reading",
        }
    }

    /// Read a persisted spelling back. The legacy `live-preview`
    /// (written before the block/live split, when it named the
    /// blocks face) reads as [`ViewMode::Blocks`] so existing
    /// tabs keep the face they were left in. Anything
    /// unrecognized (a hand-edited or future state file) is the
    /// block editor, the default a new tab opens in — never a
    /// guess at reading.
    pub(crate) fn parse(stored: &str) -> Self {
        match stored {
            "live" => Self::LivePreview,
            "source" => Self::Source,
            "reading" => Self::Reading,
            // "blocks", the legacy "live-preview", and anything
            // unknown.
            _ => Self::Blocks,
        }
    }

    pub(crate) fn is_reading(self) -> bool {
        self == Self::Reading
    }

    pub(crate) fn is_editing(self) -> bool {
        self != Self::Reading
    }

    /// The form the tab's editor holds while the tab shows this
    /// mode. Reading keeps the blocks form so the read-only
    /// render sees the document as it reads and the caret
    /// survives the round trip; returning to the last editing
    /// face re-applies that face's own form.
    pub(crate) fn editor_mode(self) -> editor::Mode {
        match self {
            Self::Blocks | Self::Reading => editor::Mode::Blocks,
            Self::LivePreview => editor::Mode::LivePreview,
            Self::Source => editor::Mode::Source,
        }
    }

    /// Obsidian's Ctrl/Cmd+E: reading <-> editing, returning to
    /// whichever editing face the tab last used (`edit_mode` —
    /// block editor, live preview or source).
    pub(crate) fn toggled_reading(self, edit_mode: Self) -> Self {
        match self {
            Self::Reading => edit_mode.editing_or_default(),
            Self::Blocks | Self::LivePreview | Self::Source => Self::Reading,
        }
    }

    /// The source toggle (Ctrl/Cmd+Shift+E). From source it
    /// returns to the rendered editing face the tab came from
    /// (`return_to`: block editor or live preview), so the chord
    /// never strands a live-preview tab in the block editor or
    /// vice versa. From reading it goes to source (the face the
    /// toggle names), so the chord always lands somewhere
    /// editable and predictable.
    pub(crate) fn toggled_source(self, return_to: Self) -> Self {
        match self {
            Self::Source => match return_to {
                Self::Blocks | Self::LivePreview => return_to,
                Self::Source | Self::Reading => Self::Blocks,
            },
            Self::Blocks | Self::LivePreview | Self::Reading => Self::Source,
        }
    }

    /// The next face in block editor -> live preview -> source ->
    /// reading order (the status-bar mode chip cycles through
    /// all four).
    pub(crate) fn cycled(self) -> Self {
        match self {
            Self::Blocks => Self::LivePreview,
            Self::LivePreview => Self::Source,
            Self::Source => Self::Reading,
            Self::Reading => Self::Blocks,
        }
    }

    /// Faces for a tab opened fresh (or reopened after its tab
    /// closed): the configured default editing face, shown
    /// directly or under reading when the default view is
    /// reading. Returns (mode, edit_mode, pre_source_mode).
    /// A corrupt `edit` (reading) falls back to blocks.
    pub(crate) fn for_new_tab(edit: Self, open_in_reading: bool) -> (Self, Self, Self) {
        let edit = edit.editing_or_default();
        let pre_source = match edit {
            Self::Blocks | Self::LivePreview => edit,
            Self::Source | Self::Reading => Self::Blocks,
        };
        let mode = if open_in_reading { Self::Reading } else { edit };
        (mode, edit, pre_source)
    }

    /// Faces after the default editing mode changes under an
    /// open tab: (mode, edit_mode, pre_source_mode). An editing
    /// tab switches live to `new_edit`; a reading tab stays
    /// reading and only its return face moves. Switching to
    /// source keeps the rendered face the tab came from as the
    /// source-toggle return.
    pub(crate) fn live_default_faces(
        mode: Self,
        pre_source_mode: Self,
        new_edit: Self,
    ) -> (Self, Self, Self) {
        let new_edit = new_edit.editing_or_default();
        let pre_source = match new_edit {
            Self::Blocks | Self::LivePreview => new_edit,
            Self::Source | Self::Reading => match mode {
                Self::Blocks | Self::LivePreview => mode,
                Self::Source | Self::Reading => pre_source_mode,
            },
        };
        if mode.is_editing() {
            (new_edit, new_edit, pre_source)
        } else {
            (mode, new_edit, pre_source)
        }
    }

    fn editing_or_default(self) -> Self {
        if self.is_editing() {
            self
        } else {
            Self::Blocks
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
    /// Last editing face (block editor, live preview or
    /// source); what leaving reading returns to. Never
    /// `Reading`.
    pub(crate) edit_mode: ViewMode,
    /// Last rendered editing face (block editor or live
    /// preview); what leaving source via the source toggle
    /// returns to. Never `Source` or `Reading`.
    pub(crate) pre_source_mode: ViewMode,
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
            edit_mode: ViewMode::Blocks,
            pre_source_mode: ViewMode::Blocks,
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
            pre_source_mode: other.pre_source_mode,
            ..Self::new(cx)
        }
    }

    /// Adopt a new default editing face (Settings changed),
    /// live (MD 2026-12-24): a tab currently editing switches
    /// to the new face immediately; a tab in reading stays in
    /// reading, but leaving it returns to the new face, not
    /// the one stamped when the tab first opened. Returns
    /// whether the visible face changed (the caller then puts
    /// the editor entity in the new face's form).
    pub(crate) fn apply_default_editing(&mut self, edit: ViewMode) -> bool {
        let (mode, edit_mode, pre_source) =
            ViewMode::live_default_faces(self.mode, self.pre_source_mode, edit);
        self.edit_mode = edit_mode;
        self.pre_source_mode = pre_source;
        if mode == self.mode {
            return false;
        }
        self.mode = mode;
        // Same clearing `set` does: a stale reading selection
        // must not reappear over edited text.
        self.selection = None;
        self.dragging = false;
        self.drag_anchor = None;
        true
    }

    /// Switch faces, remembering the editing face for the return
    /// from reading and the rendered face for the return from
    /// source. Returns whether anything changed.
    pub(crate) fn set(&mut self, mode: ViewMode) -> bool {
        if mode.is_editing() {
            self.edit_mode = mode;
        }
        if matches!(mode, ViewMode::Blocks | ViewMode::LivePreview) {
            self.pre_source_mode = mode;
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
            assert_eq!(ViewMode::parse(mode.as_str()), mode, "{mode:?}");
        }
        assert_eq!(ViewMode::Blocks.as_str(), "blocks");
        // True live preview persists as `live`: `live-preview` is
        // the legacy spelling of the block editor, so writing it
        // for the new face would move old tabs on the next read.
        assert_eq!(ViewMode::LivePreview.as_str(), "live");
        assert_eq!(ViewMode::Source.as_str(), "source");
        assert_eq!(ViewMode::Reading.as_str(), "reading");
        assert_eq!(ViewMode::parse("live"), ViewMode::LivePreview);
        // Legacy files: `live-preview` meant the blocks face and
        // still opens there, preserving the tab as it was left.
        assert_eq!(ViewMode::parse("live-preview"), ViewMode::Blocks);
        assert_eq!(ViewMode::parse("blocks"), ViewMode::Blocks);
        assert_eq!(ViewMode::parse(""), ViewMode::Blocks);
        assert_eq!(ViewMode::parse("preview"), ViewMode::Blocks);
        assert_eq!(ViewMode::parse("READING"), ViewMode::Blocks);
        assert_eq!(ViewMode::default(), ViewMode::Blocks);
    }

    #[test]
    fn new_tab_faces_follow_default_editing_mode() {
        // Regression (MD 2026-12-24): Live preview selected as
        // default, but new tabs / leaving reading landed in the
        // block editor because the return face was stamped once
        // at first open and never followed the setting.
        for edit in [ViewMode::Blocks, ViewMode::LivePreview, ViewMode::Source] {
            assert_eq!(
                ViewMode::for_new_tab(edit, false).0,
                edit,
                "new tab opens in the default editing face: {edit:?}"
            );
            let (mode, edit_mode, _) = ViewMode::for_new_tab(edit, true);
            assert_eq!(mode, ViewMode::Reading);
            assert_eq!(
                mode.toggled_reading(edit_mode),
                edit,
                "leaving reading returns to the default: {edit:?}"
            );
        }
        // Source default keeps a rendered return face for Ctrl+Shift+E.
        assert_eq!(
            ViewMode::for_new_tab(ViewMode::Source, false).2,
            ViewMode::Blocks
        );
        assert_eq!(
            ViewMode::for_new_tab(ViewMode::LivePreview, false).2,
            ViewMode::LivePreview
        );
    }

    #[test]
    fn default_editing_change_switches_editing_tabs_live() {
        // Regression (MD 2026-12-24): changing Settings ->
        // Default editing mode left the visible editor in its
        // old face. Editing tabs switch immediately, in every
        // direction; reading tabs keep reading and only their
        // return face moves.
        for from in [ViewMode::Blocks, ViewMode::LivePreview, ViewMode::Source] {
            for to in [ViewMode::Blocks, ViewMode::LivePreview, ViewMode::Source] {
                let (mode, edit_mode, _) = ViewMode::live_default_faces(from, ViewMode::Blocks, to);
                assert_eq!(mode, to, "editing {from:?} -> {to:?} live");
                assert_eq!(edit_mode, to);
            }
            let (mode, edit_mode, _) =
                ViewMode::live_default_faces(ViewMode::Reading, ViewMode::Blocks, from);
            assert_eq!(mode, ViewMode::Reading, "reading stays reading");
            assert_eq!(
                mode.toggled_reading(edit_mode),
                from,
                "leaving reading returns to the new default {from:?}"
            );
        }
        // Live-switching to source keeps the rendered return
        // face for the source toggle.
        let (_, _, pre) = ViewMode::live_default_faces(
            ViewMode::LivePreview,
            ViewMode::LivePreview,
            ViewMode::Source,
        );
        assert_eq!(pre, ViewMode::LivePreview);
        let (_, _, pre) = ViewMode::live_default_faces(
            ViewMode::Reading,
            ViewMode::LivePreview,
            ViewMode::Source,
        );
        assert_eq!(pre, ViewMode::LivePreview);
    }

    #[test]
    fn labels_name_all_four_faces() {
        assert_eq!(ViewMode::Blocks.label(), "Block editor");
        assert_eq!(ViewMode::LivePreview.label(), "Live preview");
        assert_eq!(ViewMode::Source.label(), "Source mode");
        assert_eq!(ViewMode::Reading.label(), "Reading view");
    }

    #[test]
    fn each_face_puts_the_editor_in_its_own_form() {
        assert_eq!(ViewMode::Blocks.editor_mode(), editor::Mode::Blocks);
        assert_eq!(
            ViewMode::LivePreview.editor_mode(),
            editor::Mode::LivePreview
        );
        assert_eq!(ViewMode::Source.editor_mode(), editor::Mode::Source);
        // Reading keeps the blocks form under the read-only render.
        assert_eq!(ViewMode::Reading.editor_mode(), editor::Mode::Blocks);
    }

    #[test]
    fn ctrl_e_returns_to_the_last_editing_face() {
        for edit in [ViewMode::Blocks, ViewMode::LivePreview, ViewMode::Source] {
            assert_eq!(edit.toggled_reading(edit), ViewMode::Reading, "{edit:?}");
            assert_eq!(ViewMode::Reading.toggled_reading(edit), edit, "{edit:?}");
        }
        // A corrupt edit_mode can never strand the tab in reading.
        assert_eq!(
            ViewMode::Reading.toggled_reading(ViewMode::Reading),
            ViewMode::Blocks
        );
    }

    #[test]
    fn source_toggle_returns_to_the_rendered_face_it_came_from() {
        for rendered in [ViewMode::Blocks, ViewMode::LivePreview] {
            assert_eq!(rendered.toggled_source(rendered), ViewMode::Source);
            assert_eq!(ViewMode::Source.toggled_source(rendered), rendered);
        }
        assert_eq!(
            ViewMode::Reading.toggled_source(ViewMode::LivePreview),
            ViewMode::Source
        );
        // A corrupt return face falls back to the block editor.
        assert_eq!(
            ViewMode::Source.toggled_source(ViewMode::Source),
            ViewMode::Blocks
        );
        assert_eq!(
            ViewMode::Source.toggled_source(ViewMode::Reading),
            ViewMode::Blocks
        );
    }

    #[test]
    fn cycle_covers_all_four_faces_and_comes_back() {
        assert_eq!(ViewMode::Blocks.cycled(), ViewMode::LivePreview);
        assert_eq!(ViewMode::LivePreview.cycled(), ViewMode::Source);
        assert_eq!(ViewMode::Source.cycled(), ViewMode::Reading);
        assert_eq!(ViewMode::Reading.cycled(), ViewMode::Blocks);
        let mut mode = ViewMode::Blocks;
        let mut seen = Vec::new();
        for _ in 0..ViewMode::ALL.len() {
            seen.push(mode);
            mode = mode.cycled();
        }
        assert_eq!(mode, ViewMode::Blocks);
        for face in ViewMode::ALL {
            assert!(seen.contains(&face), "{face:?} in cycle");
        }
    }
}
