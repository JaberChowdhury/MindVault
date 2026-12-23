//! Whole-block operations and undo.

use super::*;

impl Editor {
    /// Give a block over to the link it holds — a card, or the picture it
    /// points at.
    ///
    /// One step, not two: turning the block and giving the caret somewhere to
    /// go are one gesture, and undo has to agree.
    pub(super) fn turn_into(&mut self, ix: usize, kind: BlockKind, cx: &mut Context<Self>) {
        self.edit(EditKind::Structure, cx, |this| {
            // The URL is the block's whole text and the new block shows it
            // already, so [`Doc::set_kind`] is given nothing to carry across —
            // otherwise a picture prints its own URL as its caption.
            let held = this.doc.blocks[ix]
                .text_at(Part::Body)
                .map_or(0, |text| text.text.len());
            this.doc
                .edit()
                .edit_at(Cursor::new(ix, Part::Body, 0), |text| {
                    *text = Text::default()
                });
            this.doc.edit().set_kind(ix, kind);
            // A caret goes where the block admits one, and otherwise carries on
            // in the block after it — a fresh one when it ends the document.
            let part = this.doc.blocks[ix].parts().first().copied();
            let at = match part {
                Some(part) => Cursor::new(ix, part, 0),
                None => {
                    if this.doc.blocks.len() <= ix + 1 {
                        this.doc.edit().blocks.push(
                            markdown::Block::new(BlockKind::Paragraph(Text::default())).into(),
                        );
                    }
                    Cursor::new(ix + 1, Part::Body, 0)
                }
            };
            this.selection = Selection::at(at.clamp(&this.doc));
            vec![Delta::Spliced(Splice {
                removed: Selection::new(
                    Cursor::new(ix, Part::Body, 0),
                    Cursor::new(ix, Part::Body, held),
                ),
                caret: Cursor::new(ix, Part::Body, 0),
                blocks: 0,
            })]
        });
    }

    pub(super) fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_composition(cx);
        let (mode, selection) = (self.mode, self.selection);
        let step = self.document.update(cx, |document, _| {
            document
                .history
                .undo(mode, self.doc.shared(), selection, &self.anchors)
        });
        if let Some(step) = step {
            self.restore(step, cx);
        }
    }

    pub(super) fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_composition(cx);
        let (mode, selection) = (self.mode, self.selection);
        let step = self.document.update(cx, |document, _| {
            document
                .history
                .redo(mode, self.doc.shared(), selection, &self.anchors)
        });
        if let Some(step) = step {
            self.restore(step, cx);
        }
    }

    /// Put a whole moment back — document, caret and anchors together.
    ///
    /// The anchors come from the snapshot rather than from mapping, because a
    /// step back is not an edit: there is no delta between here and a document
    /// two hundred keystrokes ago.
    pub(super) fn restore(&mut self, step: crate::history::Step, cx: &mut Context<Self>) {
        self.clear_extra();
        self.doc.share(step.doc);
        self.selection = step.selection.clamp(&self.doc);
        self.run.interrupt();
        self.caret_moved();
        self.anchors = step.anchors;
        let switched = step.mode != self.mode;
        self.mode = step.mode;
        // Folds are not in the history, so a step back keeps them where
        // they are, pruned to what the restored document still folds,
        // and never hiding the restored caret.
        let folds_changed = self.prune_folds() | self.reveal_caret_block();
        self.publish(Change::Replaced, cx);
        if folds_changed {
            cx.emit(EditorEvent::FoldsChanged);
        }
        if switched {
            self.dismiss_menus();
            cx.emit(EditorEvent::ModeChanged(step.mode));
        }
        cx.emit(EditorEvent::Changed);
        cx.notify();
    }

    /// Move the caret's block, children and all, and follow it.
    ///
    /// Public because a gutter handle and a menu row reach the same operation
    /// as the key does — one vocabulary, not three paths into [`Doc`].
    pub fn move_block(&mut self, ix: usize, delta: isize, cx: &mut Context<Self>) {
        if !self.blocks() {
            return;
        }
        self.edit(EditKind::Structure, cx, |this| {
            let caret = this.cursor();
            let at = this.doc.subtree(ix);
            let Some(to) = this.doc.edit().move_block(ix, delta) else {
                return vec![];
            };
            // The caret rides along, keeping its depth within the subtree
            // that moved and its offset within its own text.
            let block = to + caret.block.saturating_sub(ix);
            this.selection = Selection::at(Cursor { block, ..caret }.clamp(&this.doc));
            vec![Delta::Moved { at, to: Some(to) }]
        });
    }

    pub fn duplicate_block(&mut self, ix: usize, cx: &mut Context<Self>) {
        if !self.blocks() {
            return;
        }
        self.edit(EditKind::Structure, cx, |this| {
            let span = this.doc.subtree(ix);
            let Some(copy) = this.doc.edit().duplicate(ix) else {
                return vec![];
            };
            this.selection = Selection::at(Cursor::new(copy, Part::Body, 0).clamp(&this.doc));
            vec![Delta::Opened {
                at: copy,
                count: span.len(),
            }]
        });
    }

    pub fn remove_block(&mut self, ix: usize, cx: &mut Context<Self>) {
        if !self.blocks() {
            return;
        }
        self.edit(EditKind::Structure, cx, |this| {
            let at = this.doc.subtree(ix);
            this.doc.edit().remove_block(ix);
            this.selection =
                Selection::at(Cursor::new(ix.saturating_sub(1), Part::Body, 0).clamp(&this.doc));
            vec![Delta::Moved { at, to: None }]
        });
    }

    /// Tag a fenced block with the language it holds, or `None` for plain.
    pub fn set_language(&mut self, ix: usize, language: Option<String>, cx: &mut Context<Self>) {
        if !self.blocks() {
            return;
        }
        self.edit(EditKind::Structure, cx, |this| {
            this.doc.edit().set_language(ix, language);
            vec![]
        });
    }

    /// Turn the caret's block into `kind` — what the slash menu and the block
    /// menu both do.
    pub fn set_block(&mut self, ix: usize, kind: BlockKind, cx: &mut Context<Self>) {
        if self.mode == Mode::LivePreview {
            return self.live_set_line_kind(Some(&kind), false, cx);
        }
        if !self.blocks() {
            return;
        }
        self.edit(EditKind::Structure, cx, |this| {
            this.doc.edit().set_kind(ix, kind);
            this.selection = this.selection.clamp(&this.doc);
            vec![]
        });
    }

    /// Fold or unfold the callout or `<details>` starting at block `ix`.
    /// View state only: the source fold stands until the author edits it.
    pub fn toggle_callout_fold(&mut self, ix: usize, cx: &mut Context<Self>) {
        let current = self.callout_folds.get(&ix).copied().unwrap_or_else(|| {
            let Some(block) = self.doc.blocks.get(ix) else {
                return false;
            };
            if let markdown::BlockKind::Html(raw) = &block.kind
                && let Some(details) = markdown::raw_html::details_of(raw)
            {
                return !details.open;
            }
            block
                .quote
                .as_ref()
                .and_then(|quote| quote.alert.as_ref())
                .is_some_and(|callout| callout.starts_collapsed())
        });
        self.callout_folds.insert(ix, !current);
        cx.notify();
    }

    /// Put the block at `ix` in a quote with `alert`, or take it out of the one
    /// it is in — see [`markdown::Doc::toggle_quote`].
    pub fn toggle_quote(
        &mut self,
        ix: usize,
        alert: Option<markdown::Callout>,
        cx: &mut Context<Self>,
    ) {
        if self.mode == Mode::LivePreview {
            return self.live_set_line_kind(None, true, cx);
        }
        if !self.blocks() {
            return;
        }
        self.edit(EditKind::Structure, cx, |this| {
            this.doc.edit().toggle_quote(ix, alert);
            this.selection = this.selection.clamp(&this.doc);
            vec![]
        });
    }

    /// Replace a fenced block's code, as one undo step — what a painted fence
    /// writes through [`markdown::Fence::rewrite`].
    pub fn set_code(&mut self, ix: usize, code: String, cx: &mut Context<Self>) {
        if !self.blocks() {
            return;
        }
        self.edit(EditKind::Structure, cx, |this| {
            this.doc.edit().set_code(ix, code);
            this.selection = this.selection.clamp(&this.doc);
            vec![]
        });
    }

    /// Turn the block at `ix` into `kind` and put the caret after it — what a
    /// [`crate::SlashAction::Run`] row does with a block the caret cannot sit
    /// in.
    /// The block is replaced as given, not converted: nothing of what it held
    /// carries over.
    pub fn place_block(&mut self, ix: usize, kind: BlockKind, cx: &mut Context<Self>) {
        if !self.blocks() || ix >= self.doc.blocks.len() {
            return;
        }
        self.edit(EditKind::Structure, cx, |this| {
            this.doc.edit().blocks[ix].kind = kind;
            this.selection = this.selection.clamp(&this.doc);
            vec![]
        });
        self.step_past(ix, cx);
    }

    /// Put the caret at the start of the block after `ix`, making an empty
    /// paragraph when `ix` ends the document.
    pub(super) fn step_past(&mut self, ix: usize, cx: &mut Context<Self>) {
        if self.doc.blocks.len() <= ix + 1 {
            self.edit(EditKind::Structure, cx, |this| {
                this.doc
                    .edit()
                    .blocks
                    .push(markdown::Block::new(BlockKind::Paragraph(Text::default())).into());
                vec![]
            });
        }
        let at = Cursor::new(ix + 1, Part::Body, 0).clamp(&self.doc);
        self.select(Selection::at(at), cx);
    }

    /// Focus back from inside the painted fence at `ix`, the caret after it.
    pub(super) fn leave_block(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_handle.focus(window, cx);
        self.step_past(ix, cx);
    }

    /// Point every picture at `from` to `to`: an image block's URL, or in
    /// source mode each `](from)` and `](<from>)` in the text. One undo step,
    /// and the caret keeps its place in the text around it. Nothing pointing
    /// at `from` is no edit.
    pub fn relink(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        if self.blocks() {
            let found: Vec<(usize, BlockKind)> = self
                .doc
                .blocks
                .iter()
                .enumerate()
                .filter_map(|(ix, block)| match &block.kind {
                    BlockKind::Image {
                        url,
                        alt,
                        width,
                        title,
                        reference,
                    } if url == from => Some((
                        ix,
                        BlockKind::Image {
                            url: to.to_owned(),
                            alt: alt.clone(),
                            width: *width,
                            title: title.clone(),
                            reference: reference.clone(),
                        },
                    )),
                    _ => None,
                })
                .collect();
            if found.is_empty() {
                return;
            }
            self.edit(EditKind::Structure, cx, |this| {
                for (ix, kind) in found {
                    this.doc.edit().set_kind(ix, kind);
                }
                this.selection = this.selection.clamp(&this.doc);
                vec![]
            });
            return;
        }
        let source = self.source_text();
        let mut hits: Vec<(Range<usize>, String)> = [
            (format!("]({from})"), format!("]({to})")),
            (format!("](<{from}>)"), format!("](<{to}>)")),
        ]
        .into_iter()
        .flat_map(|(old, new)| {
            source
                .match_indices(&old)
                .map(|(at, _)| (at..at + old.len(), new.clone()))
                .collect::<Vec<_>>()
        })
        .collect();
        if hits.is_empty() {
            return;
        }
        // Last first, so each splice leaves the offsets before it standing.
        hits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
        let moved = |cursor: Cursor| {
            let offset = hits
                .iter()
                .fold(cursor.offset as isize, |at, (range, new)| {
                    if cursor.offset >= range.end {
                        at + new.len() as isize - range.len() as isize
                    } else if cursor.offset > range.start {
                        at - (cursor.offset - range.start) as isize
                    } else {
                        at
                    }
                });
            Cursor {
                offset: offset.max(0) as usize,
                ..cursor
            }
        };
        let selection = Selection::new(moved(self.selection.anchor), moved(self.selection.head));
        self.edit(EditKind::Structure, cx, |this| {
            let at = |offset| Cursor::new(0, Part::Code, offset);
            let splices = hits
                .iter()
                .map(|(range, new)| {
                    Delta::Spliced(this.doc.edit().replace(
                        Selection::new(at(range.start), at(range.end)),
                        Text::plain(new.as_str()),
                    ))
                })
                .collect();
            this.selection = selection.clamp(&this.doc);
            splices
        });
    }

    /// Check or uncheck the task block at `ix`. Does nothing to a block that
    /// is not one.
    ///
    /// An edit like any other: one undo step, and the caret stays where it
    /// was, so toggling a box across the document does not move whatever is
    /// being typed.
    pub fn toggle_task(&mut self, ix: usize, cx: &mut Context<Self>) {
        if !self.blocks() {
            return;
        }
        let checked = match self.doc.blocks.get(ix).map(|block| &block.kind) {
            Some(BlockKind::Task { checked, .. }) => !checked,
            _ => return,
        };
        self.edit(EditKind::Structure, cx, |this| {
            if let Some(BlockKind::Task { checked: at, .. }) = this
                .doc
                .edit()
                .blocks
                .get_mut(ix)
                .map(|block| &mut block.kind)
            {
                *at = checked;
            }
            vec![]
        });
        // Every other edit is made at the caret and owes it a reveal. This one
        // is made where a press landed, and the caret can be pages away: the
        // reveal `edit` asked for would scroll the box being checked off the
        // screen.
        self.reveal = None;
    }

    /// Flip the live-preview checkbox whose mark byte (the space or
    /// `x` between the brackets) stands at source offset `mark`: one
    /// byte changes, nothing else — the caret, the selection and every
    /// other byte stand exactly where they were. One undo step, and no
    /// reveal owed, for the reason [`Self::toggle_task`] gives.
    pub fn toggle_live_checkbox(&mut self, mark: usize, cx: &mut Context<Self>) {
        if self.mode != Mode::LivePreview {
            return;
        }
        let source = self.source_text();
        let flipped = match source.as_bytes().get(mark) {
            Some(b' ') => "x",
            Some(b'x' | b'X') => " ",
            _ => return,
        };
        // The brackets must still be there: the offset came from last
        // frame's paint, and a stale one must not flip a byte of prose.
        if source.as_bytes().get(mark.wrapping_sub(1)) != Some(&b'[')
            || source.as_bytes().get(mark + 1) != Some(&b']')
        {
            return;
        }
        let range = Selection::new(
            Cursor::new(0, Part::Code, mark),
            Cursor::new(0, Part::Code, mark + 1),
        );
        self.edit(EditKind::Structure, cx, |this| {
            let splice = this.doc.edit().replace(range, Text::plain(flipped));
            vec![Delta::Spliced(splice)]
        });
        self.reveal = None;
    }

    /// Obsidian's toggle-checkbox (Ctrl/Cmd+L) at the caret: a task
    /// flips checked, a bullet/ordered/paragraph line becomes an
    /// unchecked task. Other blocks (headings, code, tables) are left
    /// alone. One undo step; the caret stays put.
    pub fn toggle_checkbox_at_caret(&mut self, cx: &mut Context<Self>) {
        if self.is_text_buffer() {
            return self.toggle_checkbox_on_line(cx);
        }
        if !self.blocks() {
            return;
        }
        let ix = self.cursor().block;
        match self.doc.blocks.get(ix).map(|block| &block.kind) {
            Some(BlockKind::Task { .. }) => self.toggle_task(ix, cx),
            Some(BlockKind::Paragraph(_) | BlockKind::Bullet(_) | BlockKind::Ordered { .. }) => {
                self.set_block(
                    ix,
                    BlockKind::Task {
                        checked: false,
                        text: Text::default(),
                    },
                    cx,
                );
            }
            _ => {}
        }
    }

    /// [`Self::toggle_checkbox_at_caret`] in a text-buffer mode: the
    /// caret's line flips its `[ ]`, or gains one — after a list
    /// marker where there is one, else a `- [ ] ` of its own. Heading,
    /// rule, table and code lines are left alone, as in blocks. The
    /// caret keeps its place in the line's words.
    fn toggle_checkbox_on_line(&mut self, cx: &mut Context<Self>) {
        let source = self.source_text().to_string();
        let caret = self.selection.head.offset.min(source.len());
        let line_start = source[..caret].rfind('\n').map_or(0, |at| at + 1);
        let line_end = source[caret..]
            .find('\n')
            .map_or(source.len(), |at| caret + at);
        let line = &source[line_start..line_end];
        let line_index = source[..line_start].matches('\n').count();
        if markdown::live_line_is_code(&source, line_index) {
            return;
        }
        // A task already: flip its mark byte, wherever the caret is.
        for hit in markdown::live_hits(&source) {
            if hit.source.start >= line_start
                && hit.source.start < line_end.max(line_start + 1)
                && let markdown::LiveHitKind::Checkbox { mark, .. } = hit.kind
            {
                let flipped = if source.as_bytes()[mark] == b' ' {
                    "x"
                } else {
                    " "
                };
                let range = Selection::new(
                    Cursor::new(0, Part::Code, mark),
                    Cursor::new(0, Part::Code, mark + 1),
                );
                self.edit(EditKind::Structure, cx, |this| {
                    let splice = this.doc.edit().replace(range, Text::plain(flipped));
                    vec![Delta::Spliced(splice)]
                });
                return;
            }
        }
        // Where the checkbox goes: past indent and quote markers, then
        // past a list marker if the line has one.
        let mut at = line_start + (line.len() - line.trim_start_matches(' ').len());
        while source[at..line_end].starts_with('>') {
            at += 1;
            if source[at..line_end].starts_with(' ') {
                at += 1;
            }
        }
        let rest = &source[at..line_end];
        if rest.trim().is_empty()
            || rest.starts_with('#')
            || rest.starts_with('|')
            || matches!(rest.trim(), "---" | "***" | "___")
        {
            return;
        }
        let digits = rest.bytes().take_while(|c| c.is_ascii_digit()).count();
        let marker = if rest.starts_with(['-', '*', '+']) && rest[1..].starts_with([' ', '\t']) {
            Some(2)
        } else if digits > 0
            && (rest[digits..].starts_with(". ") || rest[digits..].starts_with(") "))
        {
            Some(digits + 2)
        } else {
            None
        };
        let (insert_at, text) = match marker {
            Some(marker) => (at + marker, "[ ] "),
            None => (at, "- [ ] "),
        };
        let selection = self.selection;
        self.edit(EditKind::Structure, cx, |this| {
            let range = Selection::at(Cursor::new(0, Part::Code, insert_at));
            let splice = this.doc.edit().replace(range, Text::plain(text));
            // The caret rides past what was inserted before it.
            let shift = |at: Cursor| {
                if at.offset >= insert_at {
                    Cursor::new(0, Part::Code, at.offset + text.len())
                } else {
                    at
                }
            };
            this.selection = Selection {
                anchor: shift(selection.anchor),
                head: shift(selection.head),
                affinity: selection.affinity,
            };
            vec![Delta::Spliced(splice)]
        });
    }

    /// Obsidian's delete-line (Ctrl/Cmd+Shift+K) at the caret: the
    /// caret's block goes, its children stay (they are their own
    /// lines). The caret lands on the following line, or the previous
    /// one at the end of the document. One undo step.
    pub fn delete_line_at_caret(&mut self, cx: &mut Context<Self>) {
        if !self.blocks() || self.doc.blocks.is_empty() {
            return;
        }
        let ix = self.cursor().block.min(self.doc.blocks.len() - 1);
        self.edit(EditKind::Structure, cx, |this| {
            this.doc.edit().blocks.drain(ix..ix + 1);
            this.doc.edit().repair();
            let at = ix.min(this.doc.blocks.len().saturating_sub(1));
            this.selection = Selection::at(Cursor::new(at, Part::Body, 0).clamp(&this.doc));
            vec![Delta::Moved {
                at: ix..ix + 1,
                to: None,
            }]
        });
    }

    /// Put an empty row in table `ix` before `row` ([`Part::Cell`]
    /// numbering) and the caret in its first cell.
    pub fn add_row(&mut self, ix: usize, row: usize, cx: &mut Context<Self>) {
        if !self.blocks() || !matches!(self.kind_at(ix), Some(BlockKind::Table { .. })) {
            return;
        }
        self.edit(EditKind::Structure, cx, |this| {
            this.doc.edit().insert_row(ix, row);
            let row = row.max(1);
            this.selection = Selection::at(Cursor::new(ix, Part::Cell { row, column: 0 }, 0));
            vec![Delta::Cells {
                block: ix,
                row: Some(row),
                column: None,
            }]
        });
    }

    /// Put an empty column in table `ix` before `column` and the caret in it,
    /// on the caret's row when the caret is in this table.
    pub fn add_column(&mut self, ix: usize, column: usize, cx: &mut Context<Self>) {
        if !self.blocks() || !matches!(self.kind_at(ix), Some(BlockKind::Table { .. })) {
            return;
        }
        let row = match self.cursor() {
            Cursor {
                block,
                part: Part::Cell { row, .. },
                ..
            } if block == ix => row,
            _ => self.doc.blocks[ix]
                .parts()
                .first()
                .map_or(0, |part| match part {
                    Part::Cell { row, .. } => *row,
                    _ => 0,
                }),
        };
        self.edit(EditKind::Structure, cx, |this| {
            this.doc.edit().insert_column(ix, column);
            this.selection = Selection::at(Cursor::new(ix, Part::Cell { row, column }, 0));
            vec![Delta::Cells {
                block: ix,
                row: None,
                column: Some(column),
            }]
        });
    }

    /// Tab and Shift-Tab in a table: the next or previous cell, with Tab in
    /// the last one adding a row. `false` when the caret is not in a cell.
    /// The coordinate arithmetic is `markdown::tables::next_cell`; a ragged
    /// row's missing cell has no caret to hold, so a step that lands on one
    /// falls back to stepping over the parts that exist.
    pub(super) fn step_cell(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        let at = self.cursor();
        let Part::Cell { row, column } = at.part else {
            return false;
        };
        let stepped = match self.kind_at(at.block) {
            Some(BlockKind::Table {
                align,
                header,
                rows,
            }) => markdown::tables::next_cell(
                align,
                header,
                rows,
                markdown::CellPos::new(row, column),
                forward,
            ),
            _ => None,
        };
        if let Some(pos) = stepped
            && self.doc.blocks[at.block].text_at(pos.part()).is_some()
        {
            let end = Cursor::new(at.block, pos.part(), usize::MAX).clamp(&self.doc);
            self.head_to(end, false);
            cx.notify();
            return true;
        }
        if stepped.is_none() && forward {
            // Past the rectangle's last cell — unless the table is ragged
            // and a later part exists outside the rectangle's last row.
            let parts = self.doc.blocks[at.block].parts();
            if parts.last() == Some(&at.part) {
                self.add_row(at.block, row + 1, cx);
                return true;
            }
        }
        let parts = self.doc.blocks[at.block].parts();
        let Some(here) = parts.iter().position(|part| *part == at.part) else {
            return false;
        };
        let next = match forward {
            true => parts.get(here + 1),
            false => here.checked_sub(1).and_then(|ix| parts.get(ix)),
        };
        match next {
            Some(part) => {
                let end = Cursor::new(at.block, *part, usize::MAX).clamp(&self.doc);
                self.head_to(end, false);
                cx.notify();
            }
            None if forward => self.add_row(at.block, row + 1, cx),
            None => {}
        }
        true
    }

    /// Enter in a table: the same column one row down, adding a row below the
    /// last. `false` when the caret is not in a cell.
    pub(super) fn cell_down(&mut self, cx: &mut Context<Self>) -> bool {
        let at = self.cursor();
        let Part::Cell { row, column } = at.part else {
            return false;
        };
        let below = match self.kind_at(at.block) {
            Some(BlockKind::Table { rows, .. }) => {
                markdown::tables::cell_below(rows, markdown::CellPos::new(row, column))
                    .map(markdown::CellPos::part)
            }
            _ => None,
        }
        .unwrap_or(Part::Cell {
            row: row + 1,
            column,
        });
        if self.doc.blocks[at.block].text_at(below).is_none() {
            self.add_row(at.block, row + 1, cx);
            if column > 0 {
                self.head_to(Cursor::new(at.block, below, 0).clamp(&self.doc), false);
            }
            return true;
        }
        let end = Cursor::new(at.block, below, usize::MAX).clamp(&self.doc);
        self.head_to(end, false);
        cx.notify();
        true
    }

    /// Take body row `row` out of table `ix`. Does nothing to the header row.
    pub fn remove_row(&mut self, ix: usize, row: usize, cx: &mut Context<Self>) {
        self.remove_line(ix, Line::Row(row), cx);
    }

    /// Take `column` out of table `ix`. Does nothing to the last column.
    pub fn remove_column(&mut self, ix: usize, column: usize, cx: &mut Context<Self>) {
        self.remove_line(ix, Line::Column(column), cx);
    }

    fn remove_line(&mut self, ix: usize, line: Line, cx: &mut Context<Self>) {
        if !self.blocks() {
            return;
        }
        let Some(BlockKind::Table { header, rows, .. }) = self.kind_at(ix) else {
            return;
        };
        let width = rows
            .iter()
            .map(Vec::len)
            .chain([header.len()])
            .max()
            .unwrap_or(0);
        let removable = match line {
            Line::Row(row) => (1..=rows.len()).contains(&row),
            Line::Column(column) => width > 1 && column < width,
        };
        if !removable {
            return;
        }
        self.edit(EditKind::Structure, cx, |this| {
            match line {
                Line::Row(row) => this.doc.edit().remove_row(ix, row),
                Line::Column(column) => this.doc.edit().remove_column(ix, column),
            };
            this.selection = this.selection.clamp(&this.doc);
            let (row, column) = match line {
                Line::Row(row) => (Some(row), None),
                Line::Column(column) => (None, Some(column)),
            };
            vec![Delta::CellsRemoved {
                block: ix,
                row,
                column,
            }]
        });
    }

    fn kind_at(&self, ix: usize) -> Option<&BlockKind> {
        self.doc.blocks.get(ix).map(|block| &block.kind)
    }
}
