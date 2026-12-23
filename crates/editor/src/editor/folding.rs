//! Folding: the editor's fold state and its chevrons.
//!
//! The shape of a fold — what a heading or a list item hides — is
//! [`markdown::fold`], pure over the block list. What lives here is the
//! state a view owns: which roots are shut, the settings that gate them,
//! keeping the caret out of hidden blocks, carrying roots through edits
//! the way anchors are carried, and the gutter chevrons.
//!
//! Folding is view state, not document state: it is not in the undo
//! history, it does not dirty the document, and serializing a folded
//! note writes every block. The host persists it per note if it wants
//! folds to survive a restart, via [`Editor::folded_blocks`] and
//! [`Editor::set_folded_blocks`], and hears about changes as
//! [`EditorEvent::FoldsChanged`].

use super::*;
use gpui::{AnyElement, CursorStyle, MouseButton, div, px};
use markdown::fold;
use std::collections::BTreeSet;
use theme::Theme;

/// Which folding affordances this editor paints: Obsidian's Editor
/// settings "Fold heading", "Fold indent" and "Show indentation
/// guides", all on by default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FoldSettings {
    pub options: markdown::FoldOptions,
    pub indent_guides: bool,
}

impl Default for FoldSettings {
    fn default() -> Self {
        Self {
            options: markdown::FoldOptions::default(),
            indent_guides: true,
        }
    }
}

/// The chevron's box, in the gutter left of the block it folds.
const CHEVRON_SIZE: f32 = 16.0;
const CHEVRON_GLYPH: f32 = 13.0;

impl Editor {
    /// Which folding affordances paint. See [`FoldSettings`].
    pub fn fold_settings(&self) -> FoldSettings {
        self.fold_settings
    }

    /// Set them. Turning a kind off reveals its sections without
    /// forgetting their folds; turning it back on folds them again.
    pub fn set_fold_settings(&mut self, settings: FoldSettings, cx: &mut Context<Self>) {
        if self.fold_settings != settings {
            self.fold_settings = settings;
            self.keep_caret_visible();
            cx.notify();
        }
    }

    /// The blocks currently folded shut, in document order — what a host
    /// persists per note.
    pub fn folded_blocks(&self) -> Vec<usize> {
        self.folded.iter().copied().collect()
    }

    /// Restore folds a host persisted. Roots that no longer fold
    /// anything (the section was edited away between sessions) are
    /// dropped rather than kept as traps for a later edit. Does not
    /// emit [`EditorEvent::FoldsChanged`]: the host already knows.
    pub fn set_folded_blocks(
        &mut self,
        roots: impl IntoIterator<Item = usize>,
        cx: &mut Context<Self>,
    ) {
        self.folded = roots
            .into_iter()
            .filter(|root| fold::fold_range(&self.doc.blocks, *root).is_some())
            .collect();
        self.keep_caret_visible();
        cx.notify();
    }

    /// Whether `ix` is folded shut right now (and its kind is on).
    pub fn is_folded(&self, ix: usize) -> bool {
        self.folded.contains(&ix)
            && fold::foldable(&self.doc.blocks, ix, self.fold_settings.options).is_some()
    }

    /// Fold or unfold the block at `ix`. `false` when it cannot fold
    /// under the current settings — a heading with nothing under it, or
    /// a kind switched off.
    pub fn toggle_fold_at(&mut self, ix: usize, cx: &mut Context<Self>) -> bool {
        if !self.blocks()
            || fold::foldable(&self.doc.blocks, ix, self.fold_settings.options).is_none()
        {
            return false;
        }
        if !self.folded.remove(&ix) {
            self.folded.insert(ix);
        }
        self.keep_caret_visible();
        cx.emit(EditorEvent::FoldsChanged);
        cx.notify();
        true
    }

    /// Obsidian's "Toggle fold on the current line": the caret's block
    /// when it can fold, else the section containing the caret.
    pub fn toggle_fold(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(root) = fold::toggle_target(
            &self.doc.blocks,
            self.cursor().block,
            self.fold_settings.options,
        ) else {
            return false;
        };
        self.toggle_fold_at(root, cx)
    }

    /// Obsidian's "Fold all headings and lists".
    pub fn fold_all(&mut self, cx: &mut Context<Self>) {
        if !self.blocks() {
            return;
        }
        let all: BTreeSet<usize> = fold::all_foldable(&self.doc.blocks, self.fold_settings.options)
            .into_iter()
            .collect();
        if all != self.folded {
            self.folded = all;
            self.keep_caret_visible();
            cx.emit(EditorEvent::FoldsChanged);
            cx.notify();
        }
    }

    /// Obsidian's "Unfold all headings and lists".
    pub fn unfold_all(&mut self, cx: &mut Context<Self>) {
        if !self.folded.is_empty() {
            self.folded.clear();
            cx.emit(EditorEvent::FoldsChanged);
            cx.notify();
        }
    }

    /// Obsidian's "Fold more": fold the deepest unfolded section at or
    /// containing the caret. Repeated presses walk outward.
    pub fn fold_more(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(root) = fold::fold_more_target(
            &self.doc.blocks,
            &self.folded,
            self.cursor().block,
            self.fold_settings.options,
        ) else {
            return false;
        };
        self.folded.insert(root);
        self.keep_caret_visible();
        cx.emit(EditorEvent::FoldsChanged);
        cx.notify();
        true
    }

    /// Obsidian's "Fold less": open the folded block under the caret, or
    /// the outermost visible fold in the caret's section.
    pub fn fold_less(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(root) = fold::fold_less_target(
            &self.doc.blocks,
            &self.folded,
            self.cursor().block,
            self.fold_settings.options,
        ) else {
            return false;
        };
        self.folded.remove(&root);
        cx.emit(EditorEvent::FoldsChanged);
        cx.notify();
        true
    }

    /// Which blocks the current folds hide, in block order.
    pub(super) fn hidden_blocks(&self) -> Vec<bool> {
        if !self.blocks() || self.folded.is_empty() {
            return vec![false; self.doc.blocks.len()];
        }
        fold::hidden(&self.doc.blocks, &self.folded, self.fold_settings.options)
    }

    /// Whether `ix` can root a fold under the current settings — what
    /// the chevron and the handle's placement ask.
    pub(super) fn foldable(&self, ix: usize) -> bool {
        self.blocks() && fold::foldable(&self.doc.blocks, ix, self.fold_settings.options).is_some()
    }

    /// Unfold whatever hides the caret, outermost first, so a jump, a
    /// find hit or an edit never leaves the caret in a block that is
    /// not painted. Returns whether anything opened; the caller decides
    /// whether that is worth an event (a user fold press already emits
    /// one, an edit emits it beside `Changed`).
    pub(super) fn reveal_caret_block(&mut self) -> bool {
        if !self.blocks() {
            return false;
        }
        let caret = self.cursor().block;
        let mut opened = false;
        // Each pass opens the outermost fold hiding the caret; nested
        // folds under it may still hide it, so loop until visible. The
        // bound is the fold count, which shrinks every pass.
        loop {
            let hidden = self.hidden_blocks();
            if !hidden.get(caret).copied().unwrap_or(false) {
                return opened;
            }
            let Some(root) = self
                .folded
                .iter()
                .copied()
                .filter(|root| {
                    fold::fold_range(&self.doc.blocks, *root)
                        .is_some_and(|range| range.contains(&caret))
                })
                .min()
            else {
                return opened;
            };
            self.folded.remove(&root);
            opened = true;
        }
    }

    /// After a fold change, a caret the fold just hid moves to the root
    /// that hid it — the end of the heading or item now standing for
    /// the section — rather than unfolding what the user just shut.
    /// A selection reaching into the fold collapses the same way.
    pub(super) fn keep_caret_visible(&mut self) {
        if !self.blocks() {
            return;
        }
        let hidden = self.hidden_blocks();
        let relocate = |at: Cursor| -> Cursor {
            if !hidden.get(at.block).copied().unwrap_or(false) {
                return at;
            }
            // The outermost folded root hiding this block.
            let root = self
                .folded
                .iter()
                .copied()
                .filter(|root| {
                    fold::fold_range(&self.doc.blocks, *root)
                        .is_some_and(|range| range.contains(&at.block))
                })
                .min();
            match root {
                Some(root) => Cursor::new(root, Part::Body, usize::MAX).clamp(&self.doc),
                None => at,
            }
        };
        let anchor = relocate(self.selection.anchor);
        let head = relocate(self.selection.head);
        if anchor != self.selection.anchor || head != self.selection.head {
            self.selection = Selection::new(anchor, head);
            self.caret_moved();
        }
    }

    /// Carry fold roots through an edit's deltas, the way anchors are
    /// carried, then drop roots that no longer fold anything. Returns
    /// whether the set changed, so the caller can tell the host its
    /// persisted copy is stale.
    pub(super) fn remap_folds(&mut self, deltas: &[Delta]) -> bool {
        if self.folded.is_empty() {
            return false;
        }
        let before = self.folded.clone();
        let mut roots = BTreeSet::new();
        for root in &self.folded {
            let mut at = Cursor::new(*root, Part::Body, 0);
            let mut alive = true;
            for delta in deltas {
                match delta.cursor(at) {
                    Some(next) => at = next,
                    None => {
                        alive = false;
                        break;
                    }
                }
            }
            if alive && fold::fold_range(&self.doc.blocks, at.block).is_some() {
                roots.insert(at.block);
            }
        }
        self.folded = roots;
        self.folded != before
    }

    /// Drop roots past the end of the document or folding nothing —
    /// after a wholesale document replacement, where deltas do not
    /// describe what moved.
    pub(super) fn prune_folds(&mut self) -> bool {
        let before = self.folded.len();
        self.folded
            .retain(|root| fold::fold_range(&self.doc.blocks, *root).is_some());
        self.folded.len() != before
    }

    /// A motion target that landed in a hidden block, moved to the
    /// nearest visible block in the direction of travel — right from
    /// the end of a folded heading lands on the next visible block,
    /// left from the block after a fold lands at the fold root's end.
    /// Falls back the other way at the document's ends (document-end
    /// with the last section folded), and stays put when everything
    /// past the caret is hidden.
    pub(super) fn skip_hidden(&self, from: Cursor, to: Cursor) -> Cursor {
        if self.folded.is_empty() || !self.blocks() {
            return to;
        }
        let hidden = self.hidden_blocks();
        if !hidden.get(to.block).copied().unwrap_or(false) {
            return to;
        }
        let forward = to >= from;
        let landed = if forward {
            fold::next_visible(&hidden, to.block)
                .map(|ix| Cursor::new(ix, Part::Body, 0))
                .or_else(|| {
                    fold::prev_visible(&hidden, to.block)
                        .map(|ix| Cursor::new(ix, Part::Body, usize::MAX))
                })
        } else {
            fold::prev_visible(&hidden, to.block)
                .map(|ix| Cursor::new(ix, Part::Body, usize::MAX))
                .or_else(|| {
                    fold::next_visible(&hidden, to.block).map(|ix| Cursor::new(ix, Part::Body, 0))
                })
        };
        landed.map_or(from, |at| at.clamp(&self.doc))
    }

    /// The gutter chevrons: on every folded root, and on the foldable
    /// block under the pointer or holding the caret — Obsidian shows
    /// the collapse icon on hover and keeps it on a shut section.
    /// Placed from the recorded block bounds, like the handle, so they
    /// cannot drift from the text they fold. The handle shifts one
    /// chevron further left on a foldable block (see `handle_origin`)
    /// so the two never overlap.
    pub(super) fn fold_chevrons(
        &self,
        focused: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if !self.blocks() {
            return Vec::new();
        }
        let caret = focused.then(|| self.cursor().block);
        let mut chevrons = Vec::new();
        for ix in 0..self.doc.blocks.len() {
            let folded = self.is_folded(ix);
            if !folded && self.hovered != Some(ix) && caret != Some(ix) {
                continue;
            }
            if !self.foldable(ix) {
                continue;
            }
            let Some(bounds) = self.layouts.block_bounds(ix) else {
                continue;
            };
            let top = match self.layouts.first_row(ix) {
                Some((row, line)) => row + (line - px(CHEVRON_SIZE)) / 2.0,
                None => bounds.origin.y,
            };
            let at = gpui::point(
                bounds.origin.x - self.origin.x - px(CHEVRON_SIZE + 2.0),
                top - self.origin.y,
            );
            let glyph = if folded {
                ui::icons::glyph::ChevronRight
            } else {
                ui::icons::glyph::ChevronDown
            };
            let selector = format!("fold-chevron-{ix}");
            chevrons.push(
                div()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .absolute()
                    .left(at.x)
                    .top(at.y)
                    .w(px(CHEVRON_SIZE))
                    .h(px(CHEVRON_SIZE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(::theme::corner::radius(4.0)))
                    .cursor(CursorStyle::PointingHand)
                    .hover(|el| el.bg(theme.surface_raised))
                    .child(
                        ui::icons::icon(glyph)
                            .size(px(::theme::icon_scale::size(CHEVRON_GLYPH)))
                            .text_color(if folded {
                                theme.text_muted
                            } else {
                                theme.text_faint
                            }),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
                            // Claim the press, like the handle: the
                            // editor's own press would put a caret in
                            // the gutter and undo the toggle's focus.
                            this.press_claimed = true;
                            this.toggle_fold_at(ix, cx);
                        }),
                    )
                    .into_any_element(),
            );
        }
        chevrons
    }
}
