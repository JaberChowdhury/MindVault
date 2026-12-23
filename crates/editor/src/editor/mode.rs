//! The text-buffer modes — source and live preview — and the switch
//! between them and blocks.

use super::*;

impl Editor {
    /// The document as markdown. In [`Mode::Blocks`] it is the text the
    /// document was read from, with every block edited since written again
    /// in normalized form. In a text-buffer mode ([`Mode::LivePreview`],
    /// [`Mode::Source`]) it is the text being edited, exactly as it stands.
    pub fn source(&self) -> String {
        source(&self.doc, self.mode, &self.synced)
    }

    /// Which form the document is being edited in.
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// What a toolbar needs to light itself. See [`Formatting`].
    pub fn formatting(&self) -> Formatting {
        let at = self.cursor();
        let marks = if self.blocks() {
            let mut marks = self.doc.marks(self.selection);
            // A stored mark is one cmd-B has already taken and nothing has
            // spent yet, so the button that took it stays lit.
            for mark in &self.stored {
                if !marks.contains(mark) {
                    marks.push(mark.clone());
                }
            }
            marks
        } else {
            Vec::new()
        };
        Formatting {
            mode: self.mode,
            marks,
            block: self
                .doc
                .blocks
                .get(at.block)
                .and_then(|block| crate::slash::label(&block.kind)),
            quote: self
                .doc
                .blocks
                .get(at.block)
                .and_then(|block| block.quote.clone()),
            fenceable: self.blocks() && fenceable(&self.doc, self.selection),
        }
    }

    /// Switch between the document and its markdown, carrying the selection
    /// across. A caret with no place in the other form lands at the end of
    /// the source, or at the start of the document. Between the two
    /// text-buffer modes nothing is converted at all: the same buffer,
    /// selection and anchors stand, byte for byte.
    ///
    /// One undo step, and one the history knows the mode of: stepping back
    /// over a switch puts the document back in the form it was edited in.
    ///
    /// Anchors cross with it, into the coordinates of the form switched to. One
    /// with an end that cannot be placed there comes out detached.
    pub fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if mode == self.mode {
            return;
        }
        let (was, selection) = (self.mode, self.selection);
        self.document.update(cx, |document, _| {
            document
                .history
                .record(false, was, self.doc.shared(), selection, &self.anchors)
        });
        self.dismiss_menus();
        self.switch(mode);
        // Back in blocks, the caret the source carried may sit inside a
        // folded section; open it rather than hiding the caret.
        if self.reveal_caret_block() {
            cx.emit(EditorEvent::FoldsChanged);
        }
        self.run.landed(EditKind::Structure, self.selection);
        self.reveal = Some(self.caret_reveal());
        self.caret_moved();
        self.publish(Change::Replaced, cx);
        cx.emit(EditorEvent::ModeChanged(mode));
        cx.emit(EditorEvent::Changed);
        cx.notify();
    }

    /// Turn the document into the other form, caret and all. The half of
    /// [`Self::set_mode`] that needs no window.
    pub(super) fn switch(&mut self, mode: Mode) {
        // Folds cross with the caret: block roots become line roots
        // going into a text buffer, and line roots become block roots
        // coming back, so a folded section stays folded in every form.
        let from = self.mode;
        if from == Mode::Blocks && mode.is_text_buffer() && !self.folded.is_empty() {
            let mut synced = self.synced.borrow_mut();
            synced.set_doc(self.doc.shared());
            let at: Vec<Cursor> = self
                .folded
                .iter()
                .map(|root| Cursor::new(*root, Part::Body, 0))
                .collect();
            let offsets = synced.offsets(&at);
            let text = synced.text().to_string();
            drop(synced);
            self.folded_lines = offsets
                .into_iter()
                .filter_map(|offset| offset.map(|offset| super::folding::line_of(&text, offset)))
                .filter(|line| markdown::live_fold_range(&text, *line).is_some())
                .collect();
        }
        let selection = switch(
            &mut self.doc,
            &mut self.synced.borrow_mut(),
            &mut self.anchors,
            self.mode,
            mode,
            self.selection,
        );
        self.selection = selection;
        self.mode = mode;
        if from.is_text_buffer() && mode == Mode::Blocks && !self.folded_lines.is_empty() {
            let source = {
                let synced = self.synced.borrow();
                synced.text().to_string()
            };
            let offsets: Vec<usize> = self
                .folded_lines
                .iter()
                .map(|line| super::folding::root_offset(&source, *line))
                .collect();
            let at = self.synced.borrow().cursors(&offsets);
            self.folded = at
                .into_iter()
                .filter_map(|at| at.map(|at| at.block))
                .filter(|root| markdown::fold::fold_range(&self.doc.blocks, *root).is_some())
                .collect();
        }
    }

    /// [`Mode::Source`] if the document is in blocks, and back again — what a
    /// toggle in the app's own chrome calls. Live preview is not part of
    /// the cycle: from there the toggle lands in blocks, as from source.
    pub fn toggle_source(&mut self, cx: &mut Context<Self>) {
        self.set_mode(
            match self.mode {
                Mode::Blocks => Mode::Source,
                Mode::LivePreview | Mode::Source => Mode::Blocks,
            },
            cx,
        );
    }

    /// Whether the document is the thing being edited, rather than its source.
    ///
    /// Every operation that acts on *blocks* asks this: in a text-buffer mode
    /// there is one block, it is a fence holding a string, and turning it into
    /// a heading or dragging it somewhere would edit the markup rather than
    /// the document the markup spells.
    pub(super) fn blocks(&self) -> bool {
        self.mode == Mode::Blocks
    }

    /// Whether the document is one text buffer of markdown — live preview
    /// or source. See [`Mode::is_text_buffer`].
    pub fn is_text_buffer(&self) -> bool {
        self.mode.is_text_buffer()
    }

    /// Bring the source view's text up to the document. A first build
    /// highlights in place; an edit after it is highlighted on the background
    /// executor, and the view shows the spans from before it until then.
    /// A highlighter installed since the last highlight is run the same way.
    pub(super) fn refresh_source_view(&mut self, cx: &mut Context<Self>) {
        let revision = self.doc.revision();
        let job = match &mut self.source_view {
            Some((built, view)) => {
                let edited = match *built == revision {
                    true => None,
                    false => {
                        *built = revision;
                        view.edit(source_of(&self.doc), cx)
                    }
                };
                edited.or_else(|| view.rehighlight(cx))
            }
            None => {
                let view = markdown::SourceText::new(source_of(&self.doc), cx);
                self.source_view = Some((revision, view));
                None
            }
        };
        let Some(job) = job else { return };
        self.source_spans = Some(cx.spawn(async move |editor, cx| {
            let spans = cx
                .background_executor()
                .spawn(async move { job.run() })
                .await;
            editor
                .update(cx, |editor, cx| {
                    if let Some((_, view)) = &mut editor.source_view
                        && view.set_spans(spans)
                    {
                        cx.notify();
                    }
                })
                .ok();
        }));
    }

    /// Drop the source view and any highlighting under way for it.
    pub(super) fn drop_source_view(&mut self) {
        self.source_view = None;
        self.source_spans = None;
    }

    /// The source view's text. Current only after [`Self::refresh_source_view`].
    pub(super) fn source_view(&self) -> &markdown::SourceText {
        &self
            .source_view
            .as_ref()
            .expect("render refreshes the source view before reading it")
            .1
    }

    /// Lines in the source, counting the empty one after a trailing newline.
    /// Only meaningful in a text-buffer mode, as [`Self::source_text`] is.
    pub fn source_lines(&self) -> usize {
        match &self.source_view {
            Some((built, view)) if *built == self.doc.revision() => view.lines(),
            _ => {
                self.source_text()
                    .bytes()
                    .filter(|byte| *byte == b'\n')
                    .count()
                    + 1
            }
        }
    }

    /// The text of the fence the source is held in — what is being edited in
    /// a text-buffer mode. Only meaningful there; in [`Mode::Blocks`] the
    /// document is the truth and this is whatever block zero happens to be.
    pub(super) fn source_text(&self) -> &str {
        source_of(&self.doc)
    }

    /// Put the source back in the one fence it is edited as.
    ///
    /// Backspace at the start of an empty fence is a merge, and a merge with
    /// nothing above it leaves a paragraph — a block the source view does not
    /// paint and the caret would be stranded in. The text survives either way,
    /// so this is a change of container and never of content.
    ///
    /// Whether it had to.
    pub(super) fn ensure_source(&mut self) -> bool {
        if self.doc.blocks.len() == 1 && matches!(self.doc.blocks[0].kind, BlockKind::Code { .. }) {
            return false;
        }
        let source = self
            .doc
            .blocks
            .iter()
            .filter_map(|block| block.text_at(*block.parts().first()?))
            .map(|text| text.text.clone())
            .collect::<Vec<_>>()
            .join("\n");
        let offset = self.selection.head.offset.min(source.len());
        self.doc.set(source_doc(&source));
        self.selection = Selection::at(Cursor::new(0, Part::Code, offset));
        for anchor in &mut self.anchors {
            anchor.range = anchor.range.clamp(&self.doc);
        }
        true
    }

    /// Shut everything floating. A switch of mode is a new document as far as
    /// a menu anchored to a block is concerned.
    pub(super) fn dismiss_menus(&mut self) {
        self.slash = None;
        self.wikilink = None;
        self.tag = None;
        self.pasted = None;
        self.url_prompt = None;
        self.hovered = None;
        self.lifted = None;
        self.table_drag = None;
        self.dropping = None;
        self.dropping_at = None;
        self.clear_extra();
    }
}

/// See [`Editor::source_text`].
pub(crate) fn source_of(doc: &Doc) -> &str {
    doc.blocks
        .first()
        .and_then(|block| block.text_at(Part::Code))
        .map_or("", |text| text.text.as_str())
}

/// `doc` as markdown — see [`Editor::source`].
pub(crate) fn source(doc: &Tracked, mode: Mode, synced: &RefCell<Synced>) -> String {
    match mode {
        Mode::Blocks => {
            let mut synced = synced.borrow_mut();
            synced.set_doc(doc.shared());
            synced.text().to_owned()
        }
        Mode::LivePreview | Mode::Source => source_of(doc).to_string(),
    }
}

/// Turn `doc` from `from` into `mode`, carrying `selection` and `anchors`
/// into the coordinates of the form switched to, and hand back where the
/// selection lands. An anchor with an end that cannot be placed there
/// comes out detached.
///
/// Between the two text-buffer modes the document is already the one
/// fence both edit, so nothing moves: the text, the selection and the
/// anchors stand exactly as they were.
///
/// Otherwise `synced` is brought up to `doc` first. The markdown it holds
/// is then the source, and its blocks the document, so neither is
/// converted whole.
pub(crate) fn switch(
    doc: &mut Tracked,
    synced: &mut Synced,
    anchors: &mut [Anchor],
    from: Mode,
    mode: Mode,
    selection: Selection,
) -> Selection {
    if from == mode || (from.is_text_buffer() && mode.is_text_buffer()) {
        return selection.clamp(doc);
    }
    let ends: Vec<(Cursor, Cursor)> = anchors
        .iter()
        .map(|anchor| anchor.range.ordered())
        .collect();
    match mode {
        Mode::LivePreview | Mode::Source => {
            synced.set_doc(doc.shared());
            let mut at = vec![selection.head, selection.anchor];
            at.extend(ends.iter().flat_map(|(start, end)| [*start, *end]));
            let offsets = synced.offsets(&at);
            let source = synced.text();
            doc.set(source_doc(source));
            let place = |ix: usize| offsets[ix].map(|offset| Cursor::new(0, Part::Code, offset));
            place_anchors(anchors, |ix| place(ix + 2));
            let head = place(0).unwrap_or(Cursor::new(0, Part::Code, source.len()));
            Selection {
                anchor: place(1).unwrap_or(head),
                head,
                affinity: selection.affinity,
            }
        }
        Mode::Blocks => {
            let mut offsets = vec![selection.head.offset, selection.anchor.offset];
            offsets.extend(
                ends.iter()
                    .flat_map(|(start, end)| [start.offset, end.offset]),
            );
            synced.set_text(source_of(doc));
            let at = synced.cursors(&offsets);
            doc.share(synced.doc().clone());
            doc.ensure_block();
            let place = |ix: usize| at[ix].map(|at: Cursor| at.clamp(doc));
            let head = place(0).unwrap_or_else(|| Cursor::default().clamp(doc));
            let ends: Vec<_> = (2..at.len()).map(place).collect();
            place_anchors(anchors, |ix| ends[ix]);
            Selection {
                anchor: place(1).unwrap_or(head),
                head,
                affinity: selection.affinity,
            }
        }
    }
}

/// Put each anchor at the ends `place` gives for it, indexed start, end,
/// start, end. An anchor with an end `place` cannot give collapses onto the
/// other, detached.
fn place_anchors(anchors: &mut [Anchor], place: impl Fn(usize) -> Option<Cursor>) {
    for (ix, anchor) in anchors.iter_mut().enumerate() {
        anchor.range = match (place(2 * ix), place(2 * ix + 1)) {
            (Some(start), Some(end)) => Selection::new(start, end),
            (surviving, other) => Selection::at(surviving.or(other).unwrap_or_default()),
        };
    }
}

impl Editor {
    /// Live Preview formatting: the buffer is markdown text, so a
    /// format command edits the syntax itself (wrap/unwrap a mark,
    /// rewrite the caret line's prefix) as one undo step.
    pub(super) fn live_toggle_mark(&mut self, mark: &Mark, cx: &mut Context<Self>) {
        let delim = match mark {
            Mark::Bold => "**",
            Mark::Italic => "*",
            Mark::Strike => "~~",
            Mark::Code => "`",
            Mark::Underline => "<u>",
            Mark::Custom(name) if name == HIGHLIGHT_MARK => "==",
            _ => return,
        };
        let close = if delim == "<u>" { "</u>" } else { delim };
        let sel = self.selection.ordered();
        let (start, end) = (sel.0.offset, sel.1.offset);
        self.edit(EditKind::Structure, cx, |this| {
            let Some(text) = this
                .doc
                .edit()
                .blocks
                .first_mut()
                .and_then(|b| b.text_at_mut(Part::Code))
            else {
                return vec![];
            };
            let src = text.text.clone();
            let (start, end) = (start.min(src.len()), end.min(src.len()));
            if start == end {
                // Collapsed: insert the pair, caret between them.
                text.insert(start, &format!("{delim}{close}"));
                this.selection = Selection::at(Cursor::new(0, Part::Code, start + delim.len()));
            } else if src[..start].ends_with(delim) && src[end..].starts_with(close) {
                text.remove(end..end + close.len());
                text.remove(start - delim.len()..start);
                this.selection = Selection::new(
                    Cursor::new(0, Part::Code, start - delim.len()),
                    Cursor::new(0, Part::Code, end - delim.len()),
                );
            } else if src[start..end].starts_with(delim)
                && src[start..end].ends_with(close)
                && end - start >= delim.len() + close.len()
            {
                text.remove(end - close.len()..end);
                text.remove(start..start + delim.len());
                this.selection = Selection::new(
                    Cursor::new(0, Part::Code, start),
                    Cursor::new(0, Part::Code, end - delim.len() - close.len()),
                );
            } else {
                text.insert(end, close);
                text.insert(start, delim);
                this.selection = Selection::new(
                    Cursor::new(0, Part::Code, start + delim.len()),
                    Cursor::new(0, Part::Code, end + delim.len()),
                );
            }
            vec![]
        });
    }

    /// Rewrite the caret line's block prefix in Live Preview
    /// (heading/list/task/quote/plain), preserving indent+content.
    pub(super) fn live_set_line_kind(
        &mut self,
        kind: Option<&BlockKind>,
        quote: bool,
        cx: &mut Context<Self>,
    ) {
        let caret = self.selection.head.offset;
        self.edit(EditKind::Structure, cx, |this| {
            let Some(text) = this
                .doc
                .edit()
                .blocks
                .first_mut()
                .and_then(|b| b.text_at_mut(Part::Code))
            else {
                return vec![];
            };
            let src = text.text.clone();
            let caret = caret.min(src.len());
            let line_start = src[..caret].rfind('\n').map_or(0, |at| at + 1);
            let line_end = src[caret..].find('\n').map_or(src.len(), |at| caret + at);
            let line = &src[line_start..line_end];
            let indent_len = line.len() - line.trim_start().len();
            let indent = &line[..indent_len];
            let mut rest = &line[indent_len..];
            // Strip an existing quote then block prefix.
            let quoted = rest.starts_with("> ");
            if quoted {
                rest = &rest[2..];
            }
            let content = if kind.is_some() {
                strip_line_prefix(rest)
            } else {
                rest
            };
            let prefix = match kind {
                Some(BlockKind::Heading { level, .. }) => {
                    format!("{} ", "#".repeat((*level).clamp(1, 6) as usize))
                }
                Some(BlockKind::Bullet(_)) => "- ".to_string(),
                Some(BlockKind::Ordered { number, .. }) => format!("{number}. "),
                Some(BlockKind::Task { checked, .. }) => {
                    format!("- [{}] ", if *checked { "x" } else { " " })
                }
                _ => String::new(),
            };
            let want_quote = if quote { !quoted } else { quoted };
            let new_line = format!(
                "{indent}{}{prefix}{content}",
                if want_quote { "> " } else { "" }
            );
            if new_line != line {
                text.remove(line_start..line_end);
                text.insert(line_start, &new_line);
            }
            let at = (line_start + new_line.len()).min(text.text.len());
            this.selection = Selection::at(Cursor::new(0, Part::Code, at));
            vec![]
        });
    }
}

/// A line's content with its block prefix (heading/list/task) removed.
fn strip_line_prefix(rest: &str) -> &str {
    let hashes = rest.bytes().take_while(|b| *b == b'#').count();
    if (1..=6).contains(&hashes) && rest[hashes..].starts_with(' ') {
        return &rest[hashes + 1..];
    }
    for marker in ["- [ ] ", "- [x] ", "- [X] ", "- ", "* ", "+ "] {
        if let Some(content) = rest.strip_prefix(marker) {
            return content;
        }
    }
    let digits = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0 && (rest[digits..].starts_with(". ") || rest[digits..].starts_with(") ")) {
        return &rest[digits + 2..];
    }
    rest
}
