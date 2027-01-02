//! Multi-cursor: secondary carets beside the primary selection.
//!
//! The primary [`Editor::selection`] stays the one selection every other
//! path already understands — menus, the toolbar, the input handler. Alt
//! adds *secondary* selections next to it ([`Editor::extra`]): Alt+click
//! drops a caret, Alt+drag sweeps a second range, Alt+Shift+drag lays a
//! column of carets down the blocks it crosses, and Ctrl+Alt+Up/Down
//! (Cmd+Alt on macOS) adds the caret a block above or below.
//!
//! Typing, Backspace and Delete apply at every caret as one edit — one
//! undo step — through [`markdown::Doc::replace_all`]. Motion (arrows,
//! Home/End, word jumps, plain and shift-extended) moves every caret,
//! and Ctrl/Cmd+D adds the next occurrence of the selection (or of the
//! word at the caret) as another selection. Anything else (a plain
//! click, Enter, formatting, a block operation, undo) collapses back
//! to the primary caret rather than guessing what it should mean at
//! five places at once; Escape does the same on purpose. That is the
//! honest scope: the multi-edit keys are the ones multi-cursor exists
//! for, and no other path can leave a secondary caret pointing at text
//! that moved under it.

use super::*;
use gpui::{AnyElement, px};

/// One motion key, as [`Editor::move_multi`] applies it to every caret.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MultiMotion {
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    WordLeft,
    WordRight,
}

/// How a secondary press is being dragged out.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ExtraDrag {
    /// Alt+drag from this press: that secondary selection's head follows.
    Range(Cursor),
    /// Alt+Shift+drag from this anchor: a caret per block crossed, all
    /// at the anchor's column.
    Column(Cursor),
}

impl Editor {
    /// The secondary selections, in document order — empty for the
    /// ordinary one-caret editor.
    pub fn extra_selections(&self) -> &[Selection] {
        &self.extra
    }

    /// Add a secondary caret at `cursor` — what Alt+click does, handed
    /// out so a host (or a screenshot seed) can place carets without
    /// synthesising a press. A caret already held, primary included, is
    /// not added twice.
    pub fn add_caret(&mut self, cursor: Cursor, cx: &mut Context<Self>) {
        let at = Selection::at(cursor.clamp(&self.doc));
        if at != Selection::at(self.selection.head) && !self.extra.contains(&at) {
            self.extra.push(at);
            self.extra = Selection::merged(std::mem::take(&mut self.extra));
        }
        self.caret_moved();
        cx.notify();
    }

    /// Every selection an edit applies to, primary first.
    pub(super) fn all_selections(&self) -> Vec<Selection> {
        std::iter::once(self.selection)
            .chain(self.extra.iter().copied())
            .collect()
    }

    /// Collapse to the primary caret. Every path that is not a
    /// multi-edit calls this — motion and plain presses directly, other
    /// edits through [`Self::edit`].
    pub(super) fn clear_extra(&mut self) {
        self.extra.clear();
        self.extra_drag = None;
    }

    /// Land the carets a multi-edit produced: the one nearest where the
    /// primary was stays primary, the rest stay secondary. `carets` is
    /// document-ordered, as [`markdown::Doc::replace_all`] answers.
    pub(super) fn land_carets_pub(&mut self, carets: Vec<Selection>) {
        self.land_carets(carets)
    }

    fn land_carets(&mut self, carets: Vec<Selection>) {
        let primary = self.selection.head;
        let nearest = carets
            .iter()
            .enumerate()
            .min_by_key(|(_, caret)| {
                let at = caret.head;
                (
                    at.block.abs_diff(primary.block),
                    at.offset.abs_diff(primary.offset),
                )
            })
            .map(|(ix, _)| ix);
        self.extra.clear();
        for (ix, caret) in carets.into_iter().enumerate() {
            if Some(ix) == nearest {
                self.selection = caret;
            } else {
                self.extra.push(caret);
            }
        }
        self.extra = Selection::merged(std::mem::take(&mut self.extra));
        // A merged-away duplicate of the primary is not a second caret.
        self.extra
            .retain(|caret| *caret != Selection::at(self.selection.head));
    }

    /// Type `text` at every caret, one undo step. `false` with no
    /// secondary caret, leaving the ordinary insert to run — shortcuts,
    /// slash and friends belong to a single caret.
    pub(super) fn insert_multi(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        if self.extra.is_empty() {
            return false;
        }
        let selections = self.all_selections();
        let text = Text::plain(text);
        self.multi_edit(EditKind::Insert, cx, |this| {
            let (carets, splices) = this.doc.edit().replace_all(selections, &text);
            this.land_carets(carets);
            splices.into_iter().map(Delta::Spliced).collect()
        });
        true
    }

    /// Backspace or Delete at every caret, one undo step. A collapsed
    /// caret takes the character beside it *within its own text*; one
    /// sitting at a block edge has nothing of its own to take and stays
    /// put — merging five blocks at once is a structural edit this does
    /// not pretend to be. `false` with no secondary caret.
    pub(super) fn delete_multi(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        if self.extra.is_empty() {
            return false;
        }
        let doc = &self.doc;
        let selections: Vec<Selection> = self
            .all_selections()
            .into_iter()
            .map(|selection| {
                if !selection.is_collapsed() {
                    return selection;
                }
                let at = selection.head;
                let beside = if forward { at.right(doc) } else { at.left(doc) };
                // Same text or nothing: `left`/`right` step into the
                // neighbouring block at an edge, and that step is the
                // merge this refuses.
                if beside.block == at.block && beside.part == at.part {
                    Selection::new(at, beside)
                } else {
                    selection
                }
            })
            .collect();
        self.multi_edit(EditKind::Delete, cx, |this| {
            let (carets, splices) = this.doc.edit().replace_all(selections, &Text::default());
            this.land_carets(carets);
            splices.into_iter().map(Delta::Spliced).collect()
        });
        true
    }

    /// [`Self::edit`] for an edit that owns the secondary carets, so the
    /// collapse-to-primary every other edit gets does not fire.
    fn multi_edit(
        &mut self,
        kind: EditKind,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Self) -> Vec<Delta>,
    ) {
        self.applying_multi = true;
        self.edit(kind, cx, edit);
        self.applying_multi = false;
        self.slash = None;
        self.mention = None;
        self.wikilink = None;
        self.tag = None;
    }

    /// Ctrl+Alt+Up/Down: another caret in the block above or below the
    /// primary, at its column — clamped into that block's text, on a
    /// character boundary. Blocks without a body (a rule, a picture)
    /// are stepped over to the next that has one.
    pub(super) fn add_caret_vertical(&mut self, down: bool, cx: &mut Context<Self>) {
        if !self.blocks() {
            // The line above or below, at the caret's column.
            let source = self.source_text();
            let at = self.selection.head.offset.min(source.len());
            let line = super::folding::line_of(source, at);
            let column = at - super::folding::line_start(source, line);
            let target = if down {
                line + 1
            } else {
                match line.checked_sub(1) {
                    Some(line) => line,
                    None => return,
                }
            };
            let start = super::folding::line_start(source, target);
            if down && start >= source.len() && !source.ends_with('\n') {
                return;
            }
            let end = source[start..]
                .find('\n')
                .map_or(source.len(), |next| start + next);
            let mut offset = (start + column).min(end);
            while offset > start && !source.is_char_boundary(offset) {
                offset -= 1;
            }
            self.add_caret(Cursor::new(0, Part::Code, offset), cx);
            return;
        }
        let at = self.cursor();
        let mut block = at.block;
        loop {
            block = if down {
                match block.checked_add(1).filter(|b| *b < self.doc.blocks.len()) {
                    Some(next) => next,
                    None => return,
                }
            } else {
                match block.checked_sub(1) {
                    Some(next) => next,
                    None => return,
                }
            };
            if self.doc.blocks[block].text_at(Part::Body).is_some() {
                break;
            }
        }
        self.add_caret(Cursor::new(block, Part::Body, at.offset), cx);
    }

    /// The column of carets an Alt+Shift+drag from `anchor` to
    /// `to_block` lays down: one per block between, at the anchor's
    /// offset clamped into each block's body. Blocks with no body get
    /// none — there is no column position inside a rule.
    pub(super) fn column_carets(&self, anchor: Cursor, to_block: usize) -> Vec<Selection> {
        if !self.blocks() {
            // `to_block` carries the line the drag reached (the press
            // hit's block is always 0 here; the caller passes the line).
            let source = self.source_text();
            let anchor_line = super::folding::line_of(source, anchor.offset);
            let column = anchor.offset - super::folding::line_start(source, anchor_line);
            let (first, last) = (anchor_line.min(to_block), anchor_line.max(to_block));
            return (first..=last)
                .map(|line| {
                    let start = super::folding::line_start(source, line);
                    let end = source[start..]
                        .find('\n')
                        .map_or(source.len(), |next| start + next);
                    let mut offset = (start + column).min(end);
                    while offset > start && !source.is_char_boundary(offset) {
                        offset -= 1;
                    }
                    Selection::at(Cursor::new(0, Part::Code, offset))
                })
                .collect();
        }
        if self.doc.blocks.is_empty() {
            return Vec::new();
        }
        let (first, last) = (
            anchor.block.min(to_block),
            anchor.block.max(to_block).min(self.doc.blocks.len() - 1),
        );
        (first..=last)
            .filter(|block| self.doc.blocks[*block].text_at(Part::Body).is_some())
            .map(|block| {
                Selection::at(Cursor::new(block, Part::Body, anchor.offset).clamp(&self.doc))
            })
            .collect()
    }

    /// An Alt press: add a caret (or, with Shift, start a column) where
    /// it landed, and remember how the drag that follows extends it.
    /// The primary selection is untouched — that is the whole gesture.
    pub(super) fn alt_pressed(
        &mut self,
        position: gpui::Point<gpui::Pixels>,
        column: bool,
        cx: &mut Context<Self>,
    ) {
        let Some((hit, _)) = self.layouts.hit(position) else {
            return cx.notify();
        };
        if column {
            let to = if self.blocks() {
                hit.block
            } else {
                super::folding::line_of(self.source_text(), hit.offset)
            };
            self.extra = self.column_carets(hit, to);
            self.extra_drag = Some(ExtraDrag::Column(hit));
        } else {
            self.add_caret(hit, cx);
            self.extra_drag = Some(ExtraDrag::Range(hit));
        }
        self.run.interrupt();
        self.caret_moved();
        cx.notify();
    }

    /// Follow an Alt drag: a range's head, or a column's span.
    pub(super) fn extra_drag_to(
        &mut self,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.extra_drag else {
            return;
        };
        let Some((hit, _)) = self.layouts.hit(position) else {
            return;
        };
        match drag {
            ExtraDrag::Range(press) => {
                // The secondary anchored nearest the press is the one
                // being swept — after the merge in `add_caret` it is
                // not reliably the last.
                if let Some(selection) = self.extra.iter_mut().min_by_key(|selection| {
                    (
                        selection.anchor.block.abs_diff(press.block),
                        selection.anchor.offset.abs_diff(press.offset),
                    )
                }) {
                    *selection = selection.extend_to(hit).clamp(&self.doc);
                }
            }
            ExtraDrag::Column(anchor) => {
                let to = if self.blocks() {
                    hit.block
                } else {
                    super::folding::line_of(self.source_text(), hit.offset)
                };
                self.extra = self.column_carets(anchor, to);
                self.extra
                    .retain(|caret| *caret != Selection::at(self.selection.head));
            }
        }
        cx.notify();
    }

    /// Move every caret by one motion — what the arrow/Home/End/word
    /// keys do while secondary carets exist. `false` with none, leaving
    /// the ordinary (painted-row, RTL-aware) motion to run; with
    /// several carets the step is the logical one each caret takes on
    /// its own, because there is no single painted row to share.
    /// Plain Left/Right over a range collapse it to its start/end
    /// instead of stepping, as every multi-cursor editor does; shift
    /// extends each selection's head. Carets that land on each other
    /// merge, and if only the primary survives the editor is ordinary
    /// again.
    pub(super) fn move_multi(
        &mut self,
        motion: MultiMotion,
        extend: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.extra.is_empty() {
            return false;
        }
        // An open menu owns Up/Down (and the paste menu its choices);
        // the ordinary motion paths walk those, so stand down.
        if self.slash.is_some()
            || self.mention.is_some()
            || self.wikilink.is_some()
            || self.tag.is_some()
            || self.pasted.is_some()
            || self.open_dropdown().is_some()
        {
            return false;
        }
        self.commit_composition(cx);
        let doc = &self.doc;
        let moved: Vec<Selection> = self
            .all_selections()
            .into_iter()
            .map(|selection| {
                let (start, end) = selection.ordered();
                if !extend && !selection.is_collapsed() {
                    match motion {
                        MultiMotion::Left => return Selection::at(start),
                        MultiMotion::Right => return Selection::at(end),
                        _ => {}
                    }
                }
                let head = self.step(selection.head, motion);
                if extend {
                    selection.extend_to(head.clamp(doc))
                } else {
                    Selection::at(head.clamp(doc))
                }
            })
            .collect();
        // The primary is the moved selection nearest where it was, the
        // same landing rule a multi-edit uses.
        self.land_carets(Selection::merged(moved));
        self.run.interrupt();
        self.stored.clear();
        self.pasted = None;
        self.reveal = Some(self.caret_reveal());
        self.caret_moved();
        cx.notify();
        true
    }

    /// One caret's logical step for [`Self::move_multi`].
    fn step(&self, at: Cursor, motion: MultiMotion) -> Cursor {
        let doc = &self.doc;
        match motion {
            MultiMotion::Left => at.left(doc),
            MultiMotion::Right => at.right(doc),
            MultiMotion::WordLeft => at.word_left(doc),
            MultiMotion::WordRight => at.word_right(doc),
            MultiMotion::Home => super::line_home(at, doc),
            MultiMotion::End => super::line_end(at, doc),
            MultiMotion::Up | MultiMotion::Down => {
                let down = motion == MultiMotion::Down;
                if self.blocks() {
                    if down { at.down(doc) } else { at.up(doc) }
                } else {
                    // Source: the line above/below at the same column.
                    let source = self.source_text();
                    let offset = at.offset.min(source.len());
                    let line = super::folding::line_of(source, offset);
                    let column = offset - super::folding::line_start(source, line);
                    let target = if down {
                        line + 1
                    } else {
                        match line.checked_sub(1) {
                            Some(line) => line,
                            None => return at,
                        }
                    };
                    let start = super::folding::line_start(source, target);
                    if down && start >= source.len() && !source.ends_with('\n') {
                        return at;
                    }
                    let end = source[start..]
                        .find('\n')
                        .map_or(source.len(), |next| start + next);
                    let mut offset = (start + column).min(end);
                    while offset > start && !source.is_char_boundary(offset) {
                        offset -= 1;
                    }
                    Cursor::new(0, Part::Code, offset)
                }
            }
        }
    }

    /// Ctrl/Cmd+D: add the next occurrence of the selected text as a
    /// secondary selection. With a collapsed caret the first press
    /// selects the word at the caret (the VS Code contract), so the
    /// second press is the one that adds. Occurrences are searched in
    /// document order after the last current selection, wrapping to
    /// the top; already-selected occurrences are skipped, and a
    /// word-like needle only matches whole words (`cat` does not add
    /// the head of `cats`). No occurrence left is a no-op.
    pub fn select_next_occurrence(&mut self, cx: &mut Context<Self>) {
        let (start, end) = self.selection.ordered();
        if start.block != end.block || start.part != end.part {
            return;
        }
        if self.selection.is_collapsed() {
            let span = start.span(ui::input::Granularity::Word, &self.doc);
            if span.start == span.end {
                return;
            }
            self.selection = Selection::new(span.start, span.end);
            self.caret_moved();
            cx.notify();
            return;
        }
        let Some(needle) = self
            .doc
            .blocks
            .get(start.block)
            .and_then(|block| block.text_at(start.part))
            .and_then(|text| text.text.get(start.offset..end.offset))
            .map(str::to_string)
        else {
            return;
        };
        if needle.is_empty() {
            return;
        }
        let word_like = needle.chars().all(|c| c.is_alphanumeric() || c == '_');
        let mut candidates: Vec<Selection> = Vec::new();
        for (block_ix, block) in self.doc.blocks.iter().enumerate() {
            for part in block.parts() {
                let Some(text) = block.text_at(part) else {
                    continue;
                };
                for (offset, _) in text.text.match_indices(&needle) {
                    if word_like {
                        let before = text.text[..offset].chars().next_back();
                        let after = text.text[offset + needle.len()..].chars().next();
                        let boundary =
                            |c: Option<char>| c.is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
                        if !boundary(before) || !boundary(after) {
                            continue;
                        }
                    }
                    candidates.push(Selection::new(
                        Cursor::new(block_ix, part, offset),
                        Cursor::new(block_ix, part, offset + needle.len()),
                    ));
                }
            }
        }
        let held = self.all_selections();
        let last_end = held.iter().map(|s| s.ordered().1).max();
        let next = candidates
            .iter()
            .find(|c| Some(c.ordered().0) > last_end && !held.contains(c))
            .or_else(|| candidates.iter().find(|c| !held.contains(c)));
        if let Some(next) = next {
            self.extra.push(*next);
            self.extra = Selection::merged(std::mem::take(&mut self.extra));
            self.caret_moved();
            cx.notify();
        }
    }

    /// The secondary carets and ranges, painted over the document: the
    /// renderer takes one selection, so the rest are washes and caret
    /// bars placed from the same recorded layouts a click resolves
    /// against. One frame behind after an edit, like the handle.
    pub(super) fn extra_carets(&self, focused: bool, theme: &Theme) -> Vec<AnyElement> {
        if !focused || self.extra.is_empty() || !self.blink.on {
            return Vec::new();
        }
        let mut painted = Vec::new();
        for selection in &self.extra {
            for bounds in self.layouts.rects(*selection) {
                painted.push(
                    div()
                        .absolute()
                        .left(bounds.origin.x - self.origin.x)
                        .top(bounds.origin.y - self.origin.y)
                        .w(bounds.size.width)
                        .h(bounds.size.height)
                        // Translucent: this wash paints *over* the
                        // glyphs (the primary selection paints under
                        // them), so full strength would hide the text
                        // it selects.
                        .bg(theme.selection.opacity(0.45))
                        .into_any_element(),
                );
            }
            if let Some((point, line)) = self.layouts.position(selection.head, selection.affinity) {
                painted.push(
                    div()
                        .absolute()
                        .left(point.x - self.origin.x)
                        .top(point.y - self.origin.y)
                        .w(px(theme::layout::WIDTH_2))
                        .h(line)
                        .bg(theme.caret)
                        .into_any_element(),
                );
            }
        }
        painted
    }
}
