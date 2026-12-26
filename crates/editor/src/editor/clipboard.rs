//! Select all, copy, cut and paste.

use super::*;

impl Editor {
    pub(super) fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.selection = Selection::all(&self.doc);
        self.run.interrupt();
        self.caret_moved();
        cx.notify();
    }

    /// The selection as markdown — what a copy puts on the clipboard, and what
    /// a paste elsewhere reads back. Inside one fence, the code as it stands.
    /// Public for a host's status bar (selection word/character counts).
    pub fn selected_source(&self) -> Option<String> {
        self.selected_source_of(self.selection)
    }

    fn selected_source_of(&self, selection: Selection) -> Option<String> {
        if selection.is_collapsed() {
            return None;
        }
        let (start, end) = selection.clamp(&self.doc).ordered();
        if start.part == Part::Code && end.part == Part::Code && start.block == end.block {
            let code = self.doc.blocks[start.block].text_at(Part::Code)?;
            return Some(code.text[start.offset..end.offset].to_string());
        }
        Some({
            let mut slice = self.doc.slice(selection);
            slice.normalize_with_options(&self.marks, self.indent_settings.parse_options());
            markdown::serialize_with_options(
                &slice,
                &self.marks,
                self.indent_settings.parse_options(),
            )
        })
    }

    /// What a copy puts on the clipboard: every selection's markdown,
    /// document order, newline-joined — one selection is the ordinary
    /// case and reads exactly as before.
    fn copy_source(&self) -> Option<String> {
        let mut selections = self.all_selections();
        selections.sort_by_key(|selection| selection.ordered().0);
        let parts: Vec<String> = selections
            .into_iter()
            .filter_map(|selection| self.selected_source_of(selection))
            .collect();
        (!parts.is_empty()).then(|| parts.join("\n"))
    }

    pub(super) fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(source) = self.copy_source() {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(source));
        }
    }

    pub(super) fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        let Some(source) = self.copy_source() else {
            return;
        };
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(source));
        if !self.extra.is_empty() {
            // Every selection goes, one undo step, carets where the
            // selections were.
            let selections = self.all_selections();
            self.applying_multi = true;
            self.edit(EditKind::Structure, cx, |this| {
                let (carets, splices) = this.doc.edit().replace_all(selections, &Text::default());
                this.land_carets_pub(carets);
                splices.into_iter().map(Delta::Spliced).collect()
            });
            self.applying_multi = false;
            return;
        }
        self.edit(EditKind::Structure, cx, |this| {
            let splice = this.doc.edit().replace(this.selection, Text::default());
            this.selection = Selection::at(splice.caret.clamp(&this.doc));
            vec![Delta::Spliced(splice)]
        });
    }

    /// Markdown in, at the caret. A lone paragraph goes in as inline text with
    /// its marks; anything else arrives as blocks.
    pub(super) fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        if let Some(handler) = cx
            .try_global::<crate::paste::Installed>()
            .map(|held| held.0)
            && let Some(content) = handler(
                &item,
                &cx.entity(),
                crate::PasteContext {
                    mode: self.mode,
                    in_fence: self.in_fence(),
                    base: self.base(),
                },
                cx,
            )
        {
            match content {
                crate::PasteContent::Literal(text) => self.paste_literal(&text, cx),
                crate::PasteContent::Markdown(source) => self.paste_markdown(&source, cx),
            }
            return;
        }
        // Several carets: a single line of plain text lands at every
        // one (the multi-cursor paste people reach for). Anything
        // richer — pictures, files, multi-line markdown — keeps the
        // ordinary single-caret rules below, collapsing secondaries.
        if !self.extra.is_empty()
            && item
                .entries()
                .iter()
                .all(|entry| matches!(entry, gpui::ClipboardEntry::String(_)))
            && let Some(text) = item.text()
            && !text.contains('\n')
        {
            self.insert_multi(&text, cx);
            return;
        }
        // Source mode included: the whole document is one fence there.
        if self.in_fence() {
            if let Some(text) = item.text() {
                self.paste_literal(&text, cx);
            }
            return;
        }
        // A picture before its text, because a clipboard carrying both is
        // carrying a name for the picture — which is not the picture. A
        // screenshot has a file name beside its bytes, and a file copied in a
        // file manager has its path beside the path itself.
        for entry in item.entries() {
            let placed = match entry {
                gpui::ClipboardEntry::Image(image) => self.paste_image(image, cx),
                gpui::ClipboardEntry::ExternalPaths(paths) => self.paste_paths(paths, cx),
                gpui::ClipboardEntry::String(_) => false,
            };
            if placed {
                return;
            }
        }
        let Some(source) = item.text() else {
            return;
        };
        self.paste_markdown(&source, cx);
    }

    /// Paste without formatting — Obsidian's Ctrl+Shift+V. The
    /// clipboard's text lands exactly as written: markdown is not
    /// parsed, a URL does not link the selection, HTML is not
    /// converted, and the app's paste handler is not consulted. A
    /// clipboard carrying only a picture or files has no plain text
    /// to give, so it pastes nothing; plain means plain.
    pub fn paste_plain(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            if !text.contains('\n') && self.insert_multi(&text, cx) {
                return;
            }
            self.paste_literal(&text, cx);
        }
    }

    pub(super) fn paste_markdown(&mut self, source: &str, cx: &mut Context<Self>) {
        if self.in_fence() {
            return self.paste_literal(source, cx);
        }
        // Rich text: an HTML fragment converts to sanitized markdown
        // first (see `markdown::paste_html` — gpui's clipboard has no
        // HTML flavour yet, so this is the fragment that arrived as
        // text), then pastes by the same rules as markdown. A fragment
        // of pure machinery — a script, a stylesheet — converts to
        // nothing and pastes nothing, rather than spelling itself into
        // the note. Paste-as-plain is how the markup itself gets in.
        if markdown::paste_html::looks_like_html(source) {
            let converted = markdown::paste_html::html_to_markdown(source);
            if !converted.is_empty() {
                self.paste_markdown(&converted, cx);
            }
            return;
        }
        // A spreadsheet copy is tab-separated cells. Tabs are the signal —
        // commas alone are prose too often to hijack — and a grid pasted
        // into a cell fills the table from there, growing it as needed,
        // while a grid pasted anywhere else arrives as a table of its own.
        // CSV import is the table menu's explicit command instead.
        if source.contains('\t')
            && let Some(grid) = markdown::tables::parse_delimited(source)
        {
            let at = self.cursor();
            if self.selection.is_collapsed()
                && let Part::Cell { row, column } = at.part
            {
                self.edit(EditKind::Structure, cx, |this| {
                    this.doc
                        .edit()
                        .paste_table_cells(at.block, row, column, &grid);
                    this.selection = this.selection.clamp(&this.doc);
                    vec![]
                });
                return;
            }
            if let Some(kind) = markdown::tables::block_from_delimited(source) {
                self.edit(EditKind::Structure, cx, |this| {
                    let removed = this.selection;
                    let before = this.doc.blocks.len();
                    let table = Doc {
                        blocks: vec![Block::new(kind).into()],
                    };
                    let head = this.doc.edit().splice(removed, table);
                    this.selection = Selection::at(head.clamp(&this.doc));
                    vec![Delta::Spliced(Splice {
                        removed,
                        caret: head,
                        blocks: this.doc.blocks.len() as isize - before as isize,
                    })]
                });
                return;
            }
        }
        let url = source.trim();
        if markdown::is_link(url) {
            return self.paste_url(url.to_string(), cx);
        }
        self.edit(EditKind::Structure, cx, |this| {
            let removed = this.selection;
            let before = this.doc.blocks.len();
            let head = this.doc.edit().splice(
                removed,
                markdown::parse_with_options(
                    source,
                    &this.marks,
                    this.indent_settings.parse_options(),
                ),
            );
            this.selection = Selection::at(head.clamp(&this.doc));
            vec![Delta::Spliced(Splice {
                removed,
                caret: head,
                blocks: this.doc.blocks.len() as isize - before as isize,
            })]
        });
    }

    /// Whether the selection starts and ends in one fence's code.
    pub(super) fn in_fence(&self) -> bool {
        let (start, end) = self.selection.ordered();
        start.part == Part::Code && end.part == Part::Code && start.block == end.block
    }

    /// Put `text` in place of the selection as it stands, caret after it.
    pub(super) fn paste_literal(&mut self, text: &str, cx: &mut Context<Self>) {
        self.edit(EditKind::Structure, cx, |this| {
            let splice = this.doc.edit().replace(this.selection, Text::plain(text));
            this.selection = Selection::at(splice.caret.clamp(&this.doc));
            vec![Delta::Spliced(splice)]
        });
    }

    /// A URL is never spliced in as a block. It links whatever is selected, or
    /// lands as a link where the caret is — and only when the block it landed
    /// in held nothing else does it also offer to become a card, which is the
    /// one place a card would not eat a sentence.
    pub(super) fn paste_url(&mut self, url: String, cx: &mut Context<Self>) {
        if self.in_fence() {
            return self.paste_literal(&url, cx);
        }
        // The one paste people expect to *not* overwrite what they chose.
        // Set, not toggle: a URL pasted over already-linked words
        // retargets the link instead of removing it.
        if !self.selection.is_collapsed() {
            if !self.blocks() {
                return;
            }
            let selection = self.selection;
            return self.edit(EditKind::Structure, cx, |this| {
                this.doc.edit().set_link(selection, &url);
                vec![]
            });
        }
        // A card needs a block with nothing else in it; a chip needs a body or
        // a cell to sit in. A fence holds its URL literally and offers neither.
        let at = self.cursor();
        let alone = at.part == Part::Body && self.caret_text().is_some_and(Text::is_empty);
        self.edit(EditKind::Structure, cx, |this| {
            let splice = this.doc.edit().replace(this.selection, Text::link(&url));
            this.selection = Selection::at(splice.caret.clamp(&this.doc));
            vec![Delta::Spliced(splice)]
        });
        // A fence holds its URL literally and a caption cannot spell a mark, so
        // neither has a richer form to offer.
        if self.chrome.paste && !matches!(at.part, Part::Code | Part::Caption) {
            self.pasted = Some(link::Paste::open(at, url, alone));
            cx.notify();
        }
    }

    /// Answer the paste menu: leave the link, or turn its block into a card or
    /// the picture it points at.
    pub(super) fn confirm_paste(&mut self, choice: Choice, cx: &mut Context<Self>) {
        let Some(pasted) = self.pasted.take() else {
            return;
        };
        let ix = pasted.at.block;
        let card = |url, form| BlockKind::Bookmark { url, form };
        match choice {
            Choice::Dismiss => cx.notify(),
            // A mark over the text that is already there: only the spelling
            // changes.
            Choice::Chip => self.edit(EditKind::Structure, cx, |this| {
                let end = Cursor {
                    offset: pasted.at.offset + pasted.url.len(),
                    ..pasted.at
                };
                let text = Text {
                    text: pasted.url.clone(),
                    marks: vec![markdown::MarkSpan {
                        range: 0..pasted.url.len(),
                        mark: Mark::Mention {
                            url: pasted.url,
                            form: markdown::Form::Chip,
                        },
                    }],
                };
                let splice = this
                    .doc
                    .edit()
                    .replace(Selection::new(pasted.at, end), text);
                this.selection = Selection::at(splice.caret.clamp(&this.doc));
                vec![Delta::Spliced(splice)]
            }),
            Choice::Bookmark => self.turn_into(ix, card(pasted.url, Form::Auto), cx),
            Choice::Embed => self.turn_into(ix, card(pasted.url, Form::Embed(None)), cx),
            Choice::Image => self.turn_into(
                ix,
                BlockKind::Image {
                    url: pasted.url,
                    alt: Text::default(),
                    width: None,
                    title: None,
                    reference: None,
                },
                cx,
            ),
        }
    }
}
