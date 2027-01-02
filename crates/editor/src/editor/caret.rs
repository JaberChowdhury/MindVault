//! The caret: where it is, how it moves, its blink, and the edits that move it.

use super::*;

impl Editor {
    /// Bring the caret back into view.
    ///
    /// Read *after* paint, because a block that has only just appeared — the
    /// one Enter made — has no position recorded until it has painted once,
    /// which is exactly the case worth scrolling for.
    /// Ask for another frame when the block the handle sits on has moved.
    ///
    /// The handle is built from the records of the frame *before* this one —
    /// the document fills them as it paints, which is after the editor has
    /// finished building its tree — so a block that has just been indented, or
    /// grown a line, leaves the handle behind. Reading the records back here,
    /// once the document has painted, is what turns that into one late frame
    /// instead of a handle stranded until the caret blink happens to draw
    /// again.
    pub(super) fn settle_handle(&mut self, window: &Window, cx: &mut Context<Self>) {
        let focused = self.focus_handle.is_focused(window);
        let now = self
            .handle_block(focused)
            .and_then(|ix| self.handle_origin(ix, cx));
        if now != self.handle_at {
            // Not `notify`: this runs *during* the draw, and the dirty flag it
            // sets is cleared when that draw finishes. Asking for the next
            // frame is what survives it.
            window.request_animation_frame();
        }
    }

    pub(super) fn reveal_caret(&mut self, window: &mut Window) {
        let Some(reveal) = self.reveal else {
            return;
        };
        let Some(scroll) = self.scroll.clone() else {
            self.reveal = None;
            return;
        };
        // Left set when the caret has not painted: a block with no text at all
        // never answers, and the next move is what gets it back.
        let Some((at, line)) = self
            .layouts
            .position(self.selection.head, self.selection.affinity)
        else {
            return;
        };

        let view = scroll.bounds();
        let offset = scroll.offset();
        let y = reveal_offset_y(
            reveal,
            at.y,
            line,
            view.top(),
            view.bottom(),
            offset.y,
            scroll.max_offset().y,
        );
        // An outline jump glides: ease from where the reader is
        // to the (recomputed each frame, as off-screen heights
        // settle) target. Every other reveal lands in one step:
        // typing at the bottom edge owes the caret now, and
        // easing would leave it off screen for many frames.
        // Left set after a scroll either way: a far caret was
        // placed at a guess, and the frame that builds what
        // lies between can move it again, so the next frame
        // re-checks and only then clears the reveal.
        if self.animate_reveal && reveal == Reveal::Top {
            if self.scroll_anim.is_none()
                && (y - offset.y).abs() > gpui::px(theme::layout::LENGTH_8)
            {
                self.scroll_anim = Some(ScrollAnim {
                    from: offset.y,
                    last: offset.y,
                    start: Instant::now(),
                    duration: glide_duration(f32::from(y - offset.y)),
                });
            }
            if let Some(anim) = self.scroll_anim {
                if (offset.y - anim.last).abs() > gpui::px(theme::layout::LENGTH_1) {
                    // The reader scrolled by hand mid-glide: yield.
                    self.scroll_anim = None;
                    self.animate_reveal = false;
                    self.reveal = None;
                    return;
                }
                let t = anim.start.elapsed().as_secs_f32() / anim.duration.as_secs_f32();
                if t >= 1.0 {
                    self.scroll_anim = None;
                    self.animate_reveal = false;
                    if y != offset.y {
                        scroll.set_offset(gpui::point(offset.x, y));
                        window.request_animation_frame();
                    } else {
                        self.reveal = None;
                    }
                } else {
                    let eased = ease_out_cubic(t);
                    let at = anim.from + (y - anim.from) * eased;
                    scroll.set_offset(gpui::point(offset.x, at));
                    if let Some(anim) = &mut self.scroll_anim {
                        anim.last = at;
                    }
                    window.request_animation_frame();
                }
                return;
            }
            self.animate_reveal = false;
        }
        if y != offset.y {
            scroll.set_offset(gpui::point(offset.x, y));
            window.request_animation_frame();
        } else {
            self.reveal = None;
        }
    }

    /// A new caret position restarts its blink and ends any vertical run.
    /// Vertical motion records its next goal after moving the caret.
    pub(super) fn caret_moved(&mut self) {
        self.blink.restart();
        self.goal = None;
        // A press puts the caret somewhere without asking for a
        // reveal; under typewriter/focus mode that somewhere is
        // centred, like every other caret move. An explicit reveal
        // already owed (a heading jump's Top) stands.
        if self.focus_mode && self.reveal.is_none() {
            self.reveal = Some(Reveal::Center);
        }
    }

    /// Where typing would land — the moving end of the selection.
    pub(super) fn cursor(&self) -> Cursor {
        self.selection.head
    }

    /// Put the caret somewhere, collapsed.
    pub(super) fn place(&mut self, cursor: Cursor) {
        // A motion ends the composition's claim on the text it
        // marked; the text stays, and the commit is recorded by
        // the next edit or the platform's unmark.
        self.marked = None;
        self.selection = Selection::at(cursor.clamp(&self.doc));
    }

    /// Move the head, extending the selection or collapsing it — the one path
    /// every motion key takes, so shift is a flag rather than a second handler.
    pub(super) fn moved(
        &mut self,
        extend: bool,
        to: impl FnOnce(Cursor, &Doc) -> Cursor,
        cx: &mut Context<Self>,
    ) {
        let from = self.selection.head;
        let head = to(from, &self.doc).clamp(&self.doc);
        // A collapsed caret never lands in a folded section; extending
        // a selection over one is deliberate and stays allowed.
        let head = if extend {
            head
        } else {
            self.skip_hidden(from, head)
        };
        self.head_to(head, extend);
        cx.notify();
    }

    /// Left and right, visually: in an RTL run Left steps to the
    /// next grapheme in logical order, because that is the one
    /// painted to the left. At a soft wrap a collapsed caret
    /// first crosses to the other row, keeping its offset.
    pub(super) fn horizontal(&mut self, right: bool, extend: bool, cx: &mut Context<Self>) {
        self.commit_composition(cx);
        let selection = self.selection;
        let head = selection.head;
        let rtl = self
            .caret_text()
            .is_some_and(|text| markdown::bidi::line_direction(&text.text, head.offset).is_rtl());
        let crossed = match (right, selection.affinity) {
            (false, Affinity::Downstream) => Affinity::Upstream,
            (true, Affinity::Upstream) => Affinity::Downstream,
            _ => selection.affinity,
        };
        if !rtl
            && !extend
            && selection.is_collapsed()
            && crossed != selection.affinity
            && self.layouts.wraps_at(selection.head)
        {
            self.head_to(selection.head, false);
            self.selection.affinity = crossed;
            return cx.notify();
        }
        // The visual step inside the line; at its visual edge the
        // step crosses to the neighbouring part or block, which
        // in an RTL line is the logical step the other way.
        let stepped = self
            .caret_text()
            .and_then(|text| markdown::bidi::visual_step(&text.text, head.offset, right));
        match stepped {
            Some(offset) => {
                let to = Cursor { offset, ..head }.clamp(&self.doc);
                let to = if extend {
                    to
                } else {
                    self.skip_hidden(head, to)
                };
                self.head_to(to, extend);
                cx.notify();
            }
            None => match right != rtl {
                true => self.moved(extend, Cursor::right, cx),
                false => self.moved(extend, Cursor::left, cx),
            },
        }
    }

    /// Alt-left and alt-right, visually: in an RTL line the word
    /// to the left is the next one in logical order. Delete-word
    /// keeps the logical reading, as every platform's does.
    pub(super) fn word_horizontal(&mut self, right: bool, extend: bool, cx: &mut Context<Self>) {
        self.commit_composition(cx);
        let head = self.selection.head;
        let rtl = self
            .caret_text()
            .is_some_and(|text| markdown::bidi::line_direction(&text.text, head.offset).is_rtl());
        match right != rtl {
            true => self.moved(extend, Cursor::word_right, cx),
            false => self.moved(extend, Cursor::word_left, cx),
        }
    }

    /// Home and End: the edge of the painted row holding the caret, or of its
    /// line before anything has painted.
    pub(super) fn row_edge(&mut self, end: bool, extend: bool, cx: &mut Context<Self>) {
        self.commit_composition(cx);
        let (head, affinity) = (self.selection.head, self.selection.affinity);
        // Home and End are the row's visual edges: in an RTL row
        // Home is its logical end. The layouts answer that where
        // anything has painted; the fallback swaps by the line's
        // direction the same way.
        let painted = match end {
            true => self.layouts.row_end(head, affinity),
            false => self.layouts.row_start(head, affinity),
        };
        let (to, affinity) = painted.unwrap_or_else(|| {
            let rtl = self.caret_text().is_some_and(|text| {
                markdown::bidi::line_direction(&text.text, head.offset).is_rtl()
            });
            let line = match end != rtl {
                true => line_end(head, &self.doc),
                false => line_home(head, &self.doc),
            };
            (line, Affinity::Downstream)
        });
        self.head_to(to.clamp(&self.doc), extend);
        self.selection.affinity = affinity;
        cx.notify();
    }

    /// Delete from the caret to wherever `to` lands — every kill chord, sharing
    /// the cursor functions the motion chords use so the two cannot disagree.
    ///
    /// Nothing left to take within the block — the target crossed out of it, or
    /// landed on the caret — is the block edge, and `forward` is which edge:
    /// [`Self::delete_forward`] joins the next block, [`Self::delete_back`]
    /// outdents or strips block syntax before it merges anything. The direction
    /// has to be the chord's own, because a target that lands on the caret is
    /// the same cursor whichever way it was reaching.
    pub(super) fn delete_to(
        &mut self,
        forward: bool,
        to: impl FnOnce(Cursor, &Doc) -> Cursor,
        cx: &mut Context<Self>,
    ) {
        if !self.selection.is_collapsed() {
            return self.delete_back(cx);
        }
        let at = self.cursor();
        let target = to(at, &self.doc).clamp(&self.doc);
        if target.block != at.block || target.part != at.part || target.offset == at.offset {
            return if forward {
                self.delete_forward(cx)
            } else {
                self.delete_back(cx)
            };
        }
        self.edit(EditKind::Delete, cx, |this| {
            let splice = this
                .doc
                .edit()
                .replace(Selection::new(target, at), Text::default());
            this.selection = Selection::at(splice.caret.clamp(&this.doc));
            this.track_slash("", Vec::new());
            this.track_mention(None);
            this.track_wikilink("", None);
            this.track_tag("", None);
            vec![Delta::Spliced(splice)]
        });
    }

    pub(super) fn head_to(&mut self, head: Cursor, extend: bool) {
        // Motion is the primary caret's alone; secondary carets do not
        // follow it (see `multi`).
        self.clear_extra();
        self.marked = None;
        self.selection = if extend {
            self.selection.extend_to(head)
        } else {
            Selection::at(head)
        };
        // A motion ends the undo group: typing a word, moving away and typing
        // again must not undo as one step across two places. It also spends any
        // stored mark and any open paste menu, both of which belonged to the
        // spot the caret just left.
        self.run.interrupt();
        self.stored.clear();
        self.pasted = None;
        self.reveal = Some(self.caret_reveal());
        self.caret_moved();
    }

    /// Every mutation goes through here, so none of them can forget to record
    /// a step and none of them has to know how steps coalesce.
    pub(super) fn edit(
        &mut self,
        kind: EditKind,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Self) -> Vec<Delta>,
    ) {
        // Any edit answers the paste menu by ignoring it — whatever it offered
        // was about a block that no longer holds only the link.
        self.pasted = None;
        // An edit that is not a multi-caret edit collapses the secondary
        // carets first: their positions name the document as it was.
        if !self.applying_multi {
            self.clear_extra();
        }
        // An edit that lands while a composition is under way —
        // its commit, its cancellation, a backspace the platform
        // let through — records the state from before the
        // composition began, as its own step: the document as it
        // stands already holds the half-composed text.
        let composing = self.composing.take();
        let joins = composing.is_none()
            && self.run.joins(kind, self.selection)
            && self.document.read(cx).history.can_undo();
        if !joins {
            self.run.interrupt();
        }
        let (mode, selection) = (self.mode, self.selection);
        let (doc, selection, anchors) = match composing {
            Some((doc, selection, anchors)) => (doc, selection, anchors),
            None => (self.doc.shared(), selection, self.anchors.clone()),
        };
        self.document.update(cx, |document, _| {
            document
                .history
                .record(joins, mode, doc, selection, &anchors)
        });
        // A list rather than one: Enter clears a selection *and* splits, and an
        // anchor mapped through only half of that lands in the wrong place.
        let old_source = (!self.blocks() && !self.folded_lines.is_empty())
            .then(|| self.source_text().to_string());
        let deltas = edit(self);
        for delta in &deltas {
            for anchor in &mut self.anchors {
                anchor.map(delta);
            }
        }
        // Fold roots ride the same deltas anchors do, and an edit that
        // lands the caret inside a fold — Enter at the end of a folded
        // heading — opens it rather than typing into the dark.
        let folds_changed = self.remap_folds(&deltas)
            | old_source
                .as_deref()
                .is_some_and(|old| self.remap_line_folds(&deltas, old))
            | self.reveal_caret_block();
        // Deleting the last block is the other way to an empty document, and
        // the caret belongs at the start of whatever replaces it.
        let mut replaced = false;
        if self.doc.ensure_block() {
            self.selection = Selection::at(Cursor::default());
            replaced = true;
        }
        if !self.blocks() {
            replaced |= self.ensure_source();
        }
        self.run.landed(kind, self.selection);
        self.publish(
            match replaced {
                true => Change::Replaced,
                false => Change::Edited(deltas.into()),
            },
            cx,
        );
        // Typing moves the caret as surely as an arrow key does, and a split
        // moves it onto a block that does not exist until this frame paints.
        self.reveal = Some(self.caret_reveal());
        self.caret_moved();
        cx.emit(EditorEvent::Changed);
        if folds_changed {
            cx.emit(EditorEvent::FoldsChanged);
        }
        cx.notify();
    }

    /// Left and right into and out of an open menu's submenu, when it has one
    /// to open or close. `false` leaves the key to the caret.
    pub(super) fn menu_side(&mut self, right: bool, cx: &mut Context<Self>) -> bool {
        let Some(slash) = &mut self.slash else {
            return self.dropdown_side(right, cx);
        };
        let moved = match right {
            true => slash.descend(),
            false => slash.cursor.ascend(),
        };
        if moved {
            cx.notify();
        }
        moved
    }

    /// Up and down, by one painted row.
    ///
    /// Geometry rather than arithmetic on line numbers, so a wrapped paragraph,
    /// a code block's lines and a table's rows are all the same case and none
    /// needs counting — but geometry walked in document order rather than
    /// hit-tested, which is [`markdown::BlockLayouts::step_row`]'s whole point.
    /// Falls back to the block-wise motion off either end of the document, and
    /// on the first frame, when nothing has painted to walk.
    pub(super) fn vertical(&mut self, down: bool, extend: bool, cx: &mut Context<Self>) {
        // Up and down walk a menu while it is open, not the document.
        let delta = if down { 1 } else { -1 };
        if let Some(pasted) = &mut self.pasted {
            pasted.step(delta);
            return cx.notify();
        }
        if let Some(slash) = &mut self.slash {
            slash.step(delta);
            return cx.notify();
        }
        if let Some(mention) = &mut self.mention
            && mention.has_rows()
        {
            mention.step(delta);
            return cx.notify();
        }
        if let Some(wikilink) = &mut self.wikilink {
            wikilink.step(delta);
            return cx.notify();
        }
        if let Some(tag) = &mut self.tag {
            tag.step(delta);
            return cx.notify();
        }
        if self.dropdown_step(delta, cx) {
            return;
        }
        let (head, affinity) = (self.selection.head, self.selection.affinity);
        let Some((at, _)) = self.layouts.position(head, affinity) else {
            return self.moved(
                extend,
                |at, doc| if down { at.down(doc) } else { at.up(doc) },
                cx,
            );
        };
        let x = self.goal.unwrap_or(at.x);
        match self.layouts.step_row(head, affinity, x, down) {
            Some((to, affinity)) => {
                self.head_to(to.clamp(&self.doc), extend);
                self.selection.affinity = affinity;
                self.goal = Some(x);
            }
            // Off the top is the start of the document and off the bottom is
            // its end, which is what every native field does.
            None => {
                // Except where the end is a block a caret cannot carry on from,
                // and going down means the paragraph after it — the one a click
                // below the document asks for by the same rule.
                if down
                    && !extend
                    && self.cursor().block + 1 == self.doc.blocks.len()
                    && self.append_tail(cx)
                {
                    return;
                }
                let to = if down {
                    head.down(&self.doc)
                } else {
                    head.up(&self.doc)
                };
                let to = to.clamp(&self.doc);
                let to = if extend {
                    to
                } else {
                    self.skip_hidden(head, to)
                };
                self.head_to(to, extend);
                // The column outlives the trip to either end, so coming back
                // retraces the path.
                self.goal = Some(x);
            }
        }
        cx.notify();
    }

    /// Shift-tab in the source, where line outdenting had nothing
    /// to take: take back up to one indent unit of the whitespace
    /// before the caret, and nothing else.
    pub(super) fn unindent(&mut self, cx: &mut Context<Self>) {
        let at = self.cursor();
        let Some(text) = self.caret_text() else {
            return;
        };
        let before = &text.text[..at.offset];
        let width = if before.ends_with('\t') {
            1
        } else {
            let spaces = before.len() - before.trim_end_matches(' ').len();
            spaces.min(self.indent_settings.unit().len())
        };
        if width == 0 {
            return;
        }
        self.edit(EditKind::Delete, cx, |this| {
            let from = Cursor::new(at.block, at.part, at.offset - width);
            let splice = this
                .doc
                .edit()
                .replace(Selection::new(from, at), Text::default());
            this.selection = Selection::at(splice.caret.clamp(&this.doc));
            vec![Delta::Spliced(splice)]
        });
    }

    /// The caret's text, for the input handler's offset arithmetic.
    pub(super) fn caret_text(&self) -> Option<&Text> {
        let at = self.cursor();
        self.doc.blocks.get(at.block)?.text_at(at.part)
    }
}

/// The scroll offset's y after a reveal: where the caret row at
/// `at_y` (height `line`, window coordinates) asks the box spanning
/// `view_top..view_bottom` to sit, given the current `offset_y` and
/// the furthest it may scroll (`max_offset_y`, a positive extent).
/// Pure so the centring arithmetic is testable without a window.
pub(super) fn reveal_offset_y(
    reveal: Reveal,
    at_y: gpui::Pixels,
    line: gpui::Pixels,
    view_top: gpui::Pixels,
    view_bottom: gpui::Pixels,
    offset_y: gpui::Pixels,
    max_offset_y: gpui::Pixels,
) -> gpui::Pixels {
    let mut y = offset_y;
    match reveal {
        // Within half a pixel is there: painted rows snap to device
        // pixels, and an exact target can be missed every frame.
        // 16px of air above the row: a heading glued to the
        // box top reads as clipped, and estimate-settling can
        // push it just past the edge.
        Reveal::Top
            if (at_y - view_top - gpui::px(theme::layout::LENGTH_16)).abs()
                >= gpui::px(theme::layout::LENGTH_0_5) =>
        {
            y += view_top + gpui::px(theme::layout::LENGTH_16) - at_y;
        }
        Reveal::Top => {}
        Reveal::Center => {
            let target = (view_top + view_bottom) / 2.0;
            if (at_y + line / 2.0 - target).abs() >= gpui::px(theme::layout::LENGTH_0_5) {
                y += target - (at_y + line / 2.0);
            }
        }
        Reveal::Nearest if at_y < view_top => y += view_top - at_y,
        Reveal::Nearest if at_y + line > view_bottom => {
            y -= at_y + line - view_bottom;
        }
        Reveal::Nearest => {}
    }
    // `set_offset` clamps nothing, and past the ends the document would
    // scroll away from the caret it was asked to show. Near the ends
    // a centred caret is therefore only as centred as the scroll
    // range allows.
    y.clamp(-max_offset_y, gpui::px(theme::layout::LENGTH_0))
}

#[cfg(test)]
mod tests {
    use super::{Reveal, ease_out_cubic, glide_duration, reveal_offset_y};
    use gpui::px;

    // A 600px box at y=100..700, a 20px caret row, room to scroll.
    fn reveal(kind: Reveal, at_y: f32, offset_y: f32) -> f32 {
        reveal_offset_y(
            kind,
            px(at_y),
            px(20.0),
            px(100.0),
            px(700.0),
            px(offset_y),
            px(2000.0),
        )
        .as_f32()
    }

    #[test]
    fn center_puts_the_caret_row_mid_box() {
        // Row centre 410, box centre 400: scroll 10 further.
        assert_eq!(reveal(Reveal::Center, 400.0, -500.0), -510.0);
        // Row above centre scrolls back up.
        assert_eq!(reveal(Reveal::Center, 200.0, -500.0), -310.0);
        // Already centred: no move.
        assert_eq!(reveal(Reveal::Center, 390.0, -500.0), -500.0);
    }

    #[test]
    fn center_clamps_at_the_document_ends() {
        // First row cannot centre: the offset stops at zero.
        assert_eq!(reveal(Reveal::Center, 110.0, 0.0), 0.0);
        // Last row cannot centre either: stops at the max offset.
        assert_eq!(reveal(Reveal::Center, 680.0, -2000.0), -2000.0);
    }

    #[test]
    fn nearest_only_scrolls_when_off_screen() {
        assert_eq!(reveal(Reveal::Nearest, 300.0, -500.0), -500.0);
        assert_eq!(reveal(Reveal::Nearest, 90.0, -500.0), -490.0);
        assert_eq!(reveal(Reveal::Nearest, 690.0, -500.0), -510.0);
    }

    #[test]
    fn glide_eases_out_and_scales_with_distance() {
        assert_eq!(ease_out_cubic(0.0), 0.0);
        assert_eq!(ease_out_cubic(1.0), 1.0);
        assert!(ease_out_cubic(0.5) > 0.8, "fast start, gentle landing");
        assert!(glide_duration(100.0) < glide_duration(3000.0));
        assert!(glide_duration(100_000.0).as_millis() <= 600);
    }

    #[test]
    fn top_puts_the_row_at_the_box_top() {
        assert_eq!(reveal(Reveal::Top, 300.0, -500.0), -684.0);
        assert_eq!(reveal(Reveal::Top, 116.0, -500.0), -500.0);
    }
}
