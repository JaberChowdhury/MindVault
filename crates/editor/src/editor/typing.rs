//! Typing, deletion, block splits, indent and text size.

use super::*;
use crate::{AppExt as _, MentionInsertion};

impl Editor {
    /// Insert `text` at the caret as if typed — markdown shortcuts
    /// complete and the `/`, `:`, `[[`, and `#` menus open on their
    /// triggers. For a host command that starts one of those menus
    /// (insert emoji, insert wikilink) rather than splicing source.
    pub fn insert_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.insert(text, cx);
    }

    /// Replace whatever is selected with `text`, applying a markdown prefix if
    /// one completes.
    ///
    /// Typing, backspace, delete and IME all land here, so none of them has to
    /// ask whether a selection was empty.
    pub(super) fn insert(&mut self, text: &str, cx: &mut Context<Self>) {
        // Typing past a ghost refuses it (typing its own next
        // character does not; see ghost.rs).
        self.refuse_ghost(Some(text));
        if self.insert_multi(text, cx) {
            return;
        }
        // Auto-pairing answers a single typed character before it
        // lands: step over a closing half already there, wrap a
        // selection, or carry the closing half in with the opening.
        // A paste is many characters and none of this applies; a
        // stored mark is waiting for the character itself.
        let pair = self.pair_for(text);
        if let Some(markdown::edit::PairAction::TypeOver) = pair {
            return self.type_over(cx);
        }
        let items = crate::slash::installed(cx);
        let trigger = crate::mention::Installed::source(cx, text);
        let wikilinks = crate::wikilink::Installed::source(cx);
        let tags = crate::tag::Installed::source(cx);
        self.edit(EditKind::Insert, cx, |this| {
            let mut typed = Text::plain(text);
            // A stored mark applies to what is typed next and to nothing else,
            // so it is spent here.
            for mark in this.stored.drain(..) {
                typed.marks.push(markdown::MarkSpan {
                    range: 0..typed.text.len(),
                    mark,
                });
            }
            let (splice, paired) = match pair {
                Some(markdown::edit::PairAction::Pair(close)) => {
                    let at = this.cursor();
                    typed.text.push_str(close);
                    let splice = this.doc.edit().replace(this.selection, typed);
                    this.selection = Selection::at(
                        Cursor::new(at.block, at.part, at.offset + text.len()).clamp(&this.doc),
                    );
                    (splice, Vec::new())
                }
                Some(markdown::edit::PairAction::Wrap(close)) => {
                    let (start, end) = this.selection.ordered();
                    let inner = start.offset + text.len()..end.offset + text.len();
                    let mut wrapped = Text::plain(text);
                    if let Some(body) = this
                        .doc
                        .blocks
                        .get(start.block)
                        .and_then(|block| block.text_at(start.part))
                    {
                        wrapped.text.push_str(&body.text[start.offset..end.offset]);
                        // The selection's own marks ride along:
                        // wrapping bold in `*` is bold-italic, not
                        // plain again.
                        for span in &body.marks {
                            if span.range.start >= start.offset && span.range.end <= end.offset {
                                wrapped.marks.push(markdown::MarkSpan {
                                    range: span.range.start - start.offset + text.len()
                                        ..span.range.end - start.offset + text.len(),
                                    mark: span.mark.clone(),
                                });
                            }
                        }
                    }
                    wrapped.text.push_str(close);
                    let splice = this.doc.edit().replace(this.selection, wrapped);
                    this.selection = Selection::new(
                        Cursor::new(start.block, start.part, inner.start),
                        Cursor::new(start.block, start.part, inner.end),
                    );
                    // A doubled delimiter collapses into its mark at
                    // once, selection kept on the text inside:
                    // `*` over a selection twice is bold, not `**`
                    // spelled out around it.
                    let collapsed = this.collapse_wrapped(close.len());
                    (splice, collapsed)
                }
                _ => {
                    let splice = this.doc.edit().replace(this.selection, typed);
                    this.selection = Selection::at(splice.caret.clamp(&this.doc));
                    (splice, Vec::new())
                }
            };
            let shortcut = this.apply_shortcut();
            let promoted = this.promote_quote_marker();
            let inline = this.apply_inline_rule();
            this.track_slash(text, items);
            this.track_mention(trigger);
            this.track_wikilink(text, wikilinks);
            this.track_tag(text, tags);
            std::iter::once(Delta::Spliced(splice))
                .chain(paired)
                .chain(shortcut)
                .chain(promoted)
                .chain(inline)
                .collect()
        });
    }

    /// What auto-pairing makes of typing `text` here, where it
    /// applies at all: the setting on, one character, no stored mark
    /// waiting for it, and a selection inside one text.
    fn pair_for(&self, text: &str) -> Option<markdown::edit::PairAction> {
        if !self.indent_settings.auto_pair || !self.stored.is_empty() {
            return None;
        }
        let mut chars = text.chars();
        let typed = chars.next()?;
        if chars.next().is_some() {
            return None;
        }
        let (start, end) = self.selection.ordered();
        if start.block != end.block || start.part != end.part {
            return None;
        }
        let body = self
            .doc
            .blocks
            .get(start.block)
            .and_then(|block| block.text_at(start.part))?;
        // `=` under a paragraph is a setext underline being typed, not a
        // highlight opening: pairing each one doubles the underline and
        // strands the caret inside it, so Enter never converts. A
        // highlight typed out literally still collapses on its closing
        // `==` through the inline rule.
        if typed == '='
            && start == end
            && body.text.bytes().all(|byte| byte == b'=')
            && self.doc.underlines_paragraph(start.block)
        {
            return Some(markdown::edit::PairAction::Literal);
        }
        Some(markdown::edit::pair_action(
            &body.text,
            start.offset..end.offset,
            typed,
            self.pairs_markdown(),
        ))
    }

    /// Step over the closing half under the caret. Where that
    /// completes a markdown delimiter (`**bold|**` and the last
    /// `*`), the pair collapses into its mark as if the delimiter
    /// had been typed out.
    fn type_over(&mut self, cx: &mut Context<Self>) {
        let at = self.cursor();
        let step = self
            .caret_text()
            .and_then(|body| body.text[at.offset..].chars().next())
            .map_or(0, char::len_utf8);
        let landed = Cursor::new(at.block, at.part, at.offset + step);
        let collapses = self.blocks()
            && self.caret_text().is_some_and(|body| {
                edit::inline_rule_with(&body.text, landed.offset, &self.marks).is_some()
            });
        if collapses {
            self.edit(EditKind::Insert, cx, |this| {
                this.selection = Selection::at(landed.clamp(&this.doc));
                this.apply_inline_rule()
            });
        } else {
            self.selection = Selection::at(landed.clamp(&self.doc));
            self.reveal = Some(Reveal::Nearest);
            self.caret_moved();
            cx.notify();
        }
    }

    /// After a wrap, collapse a doubled delimiter into its mark,
    /// keeping the selection on the text inside. Only where the
    /// rule that would fire is exactly this wrap — a selection
    /// whose own text ends in a delimiter is left spelled out.
    fn collapse_wrapped(&mut self, close_len: usize) -> Vec<Delta> {
        if !self.blocks() {
            return Vec::new();
        }
        let (start, end) = self.selection.ordered();
        let Some(body) = self
            .doc
            .blocks
            .get(start.block)
            .and_then(|block| block.text_at(start.part))
        else {
            return Vec::new();
        };
        let caret = end.offset + close_len;
        let Some((open, inner, mark)) = edit::inline_rule_with(&body.text, caret, &self.marks)
        else {
            return Vec::new();
        };
        if inner != (start.offset..end.offset) {
            return Vec::new();
        }
        let width = open.len();
        // Wrapping what already carries the mark is reaching for
        // the next one, not toggling it off: `*` over italic is
        // bold, `*` over bold is bold-italic. Anything else already
        // marked stays spelled out rather than unmarking itself.
        let carried: Vec<Mark> = body
            .marks
            .iter()
            .filter(|span| span.range == inner)
            .map(|span| span.mark.clone())
            .collect();
        if carried.contains(&mark) {
            let upgrade = match mark {
                Mark::Italic if !carried.contains(&Mark::Bold) => {
                    Some((Some(Mark::Italic), Mark::Bold))
                }
                _ => None,
            };
            let Some((remove, add)) = upgrade else {
                return Vec::new();
            };
            let at = Cursor::new(start.block, start.part, caret);
            self.doc.edit().edit_at(at, |text| {
                text.remove(inner.end..caret);
                text.remove(open.clone());
                let shifted = inner.start - width..inner.end - width;
                if let Some(remove) = remove {
                    text.toggle(shifted.clone(), remove);
                }
                text.toggle(shifted, add);
            });
            self.selection = Selection::new(
                Cursor::new(start.block, start.part, inner.start - width),
                Cursor::new(start.block, start.part, inner.end - width),
            );
            return vec![Self::taken(at, inner.end..caret), Self::taken(at, open)];
        }
        if mark == Mark::Italic && carried.contains(&Mark::Bold) {
            // `*` over bold: bold-italic, delimiters taken off and
            // the italic mark put on.
            let at = Cursor::new(start.block, start.part, caret);
            self.doc.edit().edit_at(at, |text| {
                text.remove(inner.end..caret);
                text.remove(open.clone());
                text.toggle(inner.start - width..inner.end - width, Mark::Italic);
            });
            self.selection = Selection::new(
                Cursor::new(start.block, start.part, inner.start - width),
                Cursor::new(start.block, start.part, inner.end - width),
            );
            return vec![Self::taken(at, inner.end..caret), Self::taken(at, open)];
        }
        self.selection = Selection::at(Cursor::new(start.block, start.part, caret));
        let deltas = self.apply_inline_rule();
        self.selection = Selection::new(
            Cursor::new(start.block, start.part, inner.start - width),
            Cursor::new(start.block, start.part, inner.end - width),
        );
        deltas
    }

    /// Open the menu on a typed `/`, and keep its query in step afterwards.
    ///
    /// The query is the text between the `/` and the caret, so there is no
    /// second field and no focus to hand over — typing filters because typing
    /// is what it already was.
    pub(super) fn track_slash(&mut self, typed: &str, items: Vec<crate::SlashItem>) {
        if !self.chrome.slash {
            return;
        }
        let at = self.cursor();
        let text = self
            .doc
            .blocks
            .get(at.block)
            .and_then(|block| block.text_at(at.part))
            .map(|text| text.text.clone())
            .unwrap_or_default();

        if self.slash.is_none() {
            // Only a `/` that starts a word — a URL's slashes are not commands.
            let opened = at.offset.checked_sub(1).filter(|_| typed == "/");
            let starts_word = opened.is_none_or(|slash| {
                text[..slash]
                    .chars()
                    .next_back()
                    .is_none_or(char::is_whitespace)
            });
            // Only in a body: a fence holds its slash literally, and a caption
            // belongs to a block that is already what it is.
            if let Some(slash) = opened.filter(|_| starts_word && at.part == Part::Body) {
                self.slash = Some(Slash::open(
                    Cursor {
                        offset: slash,
                        ..at
                    },
                    items,
                ));
            }
            return;
        }

        // Anything that leaves the run — a space, a click away, backspacing
        // onto the slash — closes it.
        let Some(query) = self.slash.as_ref().and_then(|slash| slash.query(at, &text)) else {
            self.slash = None;
            return;
        };
        if let Some(slash) = &mut self.slash {
            slash.refilter(&query);
        }
    }

    /// Open the mention menu on `typed`, a trigger just typed, when it starts
    /// a word, and keep its query in step afterwards — [`Self::track_slash`]'s
    /// rules.
    pub(super) fn track_mention(&mut self, typed: Option<(char, crate::MentionSource)>) {
        if !self.chrome.mention {
            return;
        }
        let at = self.cursor();
        let text = self
            .doc
            .blocks
            .get(at.block)
            .and_then(|block| block.text_at(at.part))
            .map(|text| text.text.clone())
            .unwrap_or_default();
        let Some(menu) = &mut self.mention else {
            let opened = typed.and_then(|typed| {
                let sign = at.offset.checked_sub(typed.0.len_utf8())?;
                // Not inside a word: whitespace, punctuation, or the
                // block's start. (`ready —:roc` opens the emoji menu;
                // `12:30` and `a@b` stay prose.)
                let starts_word = text[..sign]
                    .chars()
                    .next_back()
                    .is_none_or(|c| !c.is_alphanumeric() && c != '_');
                (starts_word && at.part == Part::Body).then_some((sign, typed))
            });
            if let Some((sign, source)) = opened {
                self.mention = Some(crate::mention::MentionMenu::open(
                    Cursor { offset: sign, ..at },
                    source,
                ));
            }
            return;
        };
        let start = menu.at.offset + menu.trigger.len_utf8();
        let query = (at.block == menu.at.block && at.part == menu.at.part && at.offset >= start)
            .then(|| text.get(start..at.offset))
            .flatten()
            .filter(|query| !query.contains(char::is_whitespace));
        match query {
            Some(query) => menu.set_query(query.to_owned()),
            None => self.mention = None,
        }
    }

    /// Confirm the row at `ix`, or the highlighted row if no index was given.
    pub(super) fn confirm_mention(&mut self, ix: Option<usize>, cx: &mut Context<Self>) -> bool {
        let Some(menu) = &self.mention else {
            return false;
        };
        // No row for the query: Enter and Tab keep their ordinary
        // meanings, as they do over the wikilink and tag menus.
        let Some(row) = menu.row(ix).cloned() else {
            return false;
        };
        let Some(menu) = self.mention.take() else {
            return false;
        };
        let (at, caret) = (menu.at, self.cursor());
        let inserted = match row.insertion {
            MentionInsertion::Chip(url) => Text {
                text: format!("{url} "),
                marks: vec![markdown::MarkSpan {
                    range: 0..url.len(),
                    mark: markdown::Mark::Mention {
                        url,
                        form: markdown::Form::Chip,
                    },
                }],
            },
            MentionInsertion::Text(text) => Text::plain(text),
        };
        self.edit(EditKind::Insert, cx, |this| {
            let splice = this.doc.edit().replace(Selection::new(at, caret), inserted);
            this.selection = Selection::at(splice.caret.clamp(&this.doc));
            vec![Delta::Spliced(splice)]
        });
        true
    }

    /// Open the wikilink menu when `typed` completes a `[[`, and keep its
    /// query in step afterwards — [`Self::track_mention`]'s shape, except
    /// that a note's name may hold spaces, so the query may too. It closes
    /// on anything that ends the destination being typed: a bracket, the
    /// alias pipe, a heading's `#`, a newline, or the caret leaving.
    pub(super) fn track_wikilink(&mut self, typed: &str, source: Option<crate::WikilinkSource>) {
        if !self.chrome.wikilink {
            return;
        }
        let at = self.cursor();
        let text = self
            .doc
            .blocks
            .get(at.block)
            .and_then(|block| block.text_at(at.part))
            .map(|text| text.text.clone())
            .unwrap_or_default();
        let Some(menu) = &mut self.wikilink else {
            // The second `[` of a pair, typed or pasted as `[[`: the caret
            // stands just past two brackets that are not themselves escaped
            // or already the inside of a link being written out.
            let opened = source.and_then(|source| {
                let start = at.offset.checked_sub(2)?;
                let completes = typed == "[" || typed.ends_with("[[");
                let brackets = text.get(start..at.offset) == Some("[[");
                // `start` can sit inside a multi-byte character typed
                // just before (`—x`): no brackets there, and slicing
                // would panic.
                let escaped = text
                    .get(..start)
                    .is_some_and(|before| before.ends_with('\\'));
                // Only where a link can be spelled: a fence holds its
                // brackets literally, and a caption belongs to its picture.
                let spelled = matches!(at.part, Part::Body | Part::Cell { .. });
                (completes && brackets && !escaped && spelled).then_some((start, source))
            });
            if let Some((start, source)) = opened {
                self.wikilink = Some(crate::wikilink::WikilinkMenu::open(
                    Cursor {
                        offset: start,
                        ..at
                    },
                    source,
                ));
            }
            return;
        };
        let start = menu.at.offset + 2;
        let query = (at.block == menu.at.block && at.part == menu.at.part && at.offset >= start)
            .then(|| text.get(start..at.offset))
            .flatten()
            .filter(|query| !query.contains(['[', ']', '|', '#', '\n']));
        match query {
            Some(query) => menu.set_query(query.to_owned()),
            None => self.wikilink = None,
        }
    }

    /// Replace the `[[query` with a wikilink to the row at `ix`, or the live
    /// one. `false` when no menu is open or it has no row to take, so Enter
    /// and Tab keep their ordinary meanings over a query nothing matches.
    pub(super) fn confirm_wikilink(&mut self, ix: Option<usize>, cx: &mut Context<Self>) -> bool {
        let Some(menu) = &self.wikilink else {
            return false;
        };
        let Some(row) = menu.row(ix).cloned() else {
            return false;
        };
        let (at, caret) = (menu.at, self.cursor());
        // The caret walked away from the brackets (a click the menu did not
        // dismiss): there is no query left to replace.
        if caret.block != at.block || caret.part != at.part || caret.offset < at.offset + 2 {
            self.wikilink = None;
            return false;
        }
        self.wikilink = None;
        // Auto-pairing put the `]]` there already; confirming takes
        // it with the query, or it would stand after the link.
        let caret = if self
            .doc
            .blocks
            .get(caret.block)
            .and_then(|block| block.text_at(caret.part))
            .is_some_and(|body| body.text[caret.offset..].starts_with("]]"))
        {
            Cursor::new(caret.block, caret.part, caret.offset + 2)
        } else {
            caret
        };
        let mark = if row.markdown {
            markdown::Mark::Link(markdown::LinkTarget::inline(row.target))
        } else {
            markdown::Mark::Wikilink(markdown::Wikilink::new(row.target))
        };
        let link = Text {
            marks: vec![markdown::MarkSpan {
                range: 0..row.display.len(),
                mark,
            }],
            text: row.display,
        };
        self.edit(EditKind::Insert, cx, |this| {
            let splice = this.doc.edit().replace(Selection::new(at, caret), link);
            this.selection = Selection::at(splice.caret.clamp(&this.doc));
            vec![Delta::Spliced(splice)]
        });
        true
    }

    /// Open the tag menu when `typed` is a `#` starting a word, and
    /// keep its query in step afterwards — [`Self::track_wikilink`]'s
    /// shape, except that a tag is one word: the query is tag
    /// characters only (`project/alpha` keeps its `/`), so a space —
    /// a heading's `# Title` — or any other punctuation closes it.
    /// A `#` inside a word (`[[Note#heading]]`, a URL fragment) or
    /// inside an open wikilink/mention menu opens nothing.
    pub(super) fn track_tag(&mut self, typed: &str, source: Option<crate::TagSource>) {
        if !self.chrome.tag {
            return;
        }
        let at = self.cursor();
        let text = self
            .doc
            .blocks
            .get(at.block)
            .and_then(|block| block.text_at(at.part))
            .map(|text| text.text.clone())
            .unwrap_or_default();
        let Some(menu) = &mut self.tag else {
            let opened = source.and_then(|source| {
                let start = at.offset.checked_sub(1)?;
                let completes = typed == "#" || typed.ends_with('#');
                let hash = text.get(start..at.offset) == Some("#");
                let starts_word = text[..start]
                    .chars()
                    .next_back()
                    .is_none_or(|c| c.is_whitespace() || matches!(c, '(' | '[' | '"' | '\''));
                // Only where a tag can be spelled: a fence holds its
                // hash literally, and a caption belongs to its picture.
                let spelled = matches!(at.part, Part::Body | Part::Cell { .. });
                let alone = self.wikilink.is_none() && self.mention.is_none();
                (completes && hash && starts_word && spelled && alone).then_some((start, source))
            });
            if let Some((start, source)) = opened {
                self.tag = Some(crate::tag::TagMenu::open(
                    Cursor {
                        offset: start,
                        ..at
                    },
                    source,
                ));
            }
            return;
        };
        let start = menu.at.offset + 1;
        let query = (at.block == menu.at.block && at.part == menu.at.part && at.offset >= start)
            .then(|| text.get(start..at.offset))
            .flatten()
            .filter(|query| {
                query
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '/'))
            });
        match query {
            Some(query) => menu.set_query(query.to_owned()),
            None => self.tag = None,
        }
    }

    /// Replace the `#query` with the row at `ix`'s tag, or the live
    /// one's, as plain text. `false` when no menu is open or it has
    /// no row to take, so Enter and Tab keep their ordinary meanings
    /// over a query nothing matches.
    pub(super) fn confirm_tag(&mut self, ix: Option<usize>, cx: &mut Context<Self>) -> bool {
        let Some(menu) = &self.tag else {
            return false;
        };
        let Some(row) = menu.row(ix).cloned() else {
            return false;
        };
        let (at, caret) = (menu.at, self.cursor());
        // The caret walked away from the hash (a click the menu did
        // not dismiss): there is no query left to replace.
        if caret.block != at.block || caret.part != at.part || caret.offset < at.offset + 1 {
            self.tag = None;
            return false;
        }
        self.tag = None;
        let tag = Text::plain(format!("#{}", row.tag));
        self.edit(EditKind::Insert, cx, |this| {
            let splice = this.doc.edit().replace(Selection::new(at, caret), tag);
            this.selection = Selection::at(splice.caret.clamp(&this.doc));
            vec![Delta::Spliced(splice)]
        });
        true
    }

    /// Take the highlighted block, replacing the `/query` that summoned it.
    /// Take `kind`, or the highlighted row when the caller names none — Enter
    /// and a click are the same operation with a different source.
    pub(super) fn confirm_slash(
        &mut self,
        path: Option<Vec<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(slash) = &mut self.slash else {
            return false;
        };
        if path.is_none() && slash.on_group() {
            slash.descend();
            cx.notify();
            return true;
        }
        let Some(path) = path.or_else(|| slash.cursor.path()) else {
            return false;
        };
        let (at, action) = (slash.at, slash.action_at(&path));
        self.slash = None;
        let Some(action) = action else {
            return false;
        };
        let caret = self.cursor();
        self.edit(EditKind::Structure, cx, |this| {
            this.doc
                .edit()
                .edit_at(at, |text| text.remove(at.offset..caret.offset));
            match &action {
                SlashAction::Block(kind) => this.doc.edit().set_kind(at.block, kind.clone()),
                SlashAction::Quote(alert) => this.doc.edit().toggle_quote(at.block, alert.clone()),
                SlashAction::Run(_) => {}
            }
            this.selection =
                Selection::at(Cursor::new(at.block, Part::Body, at.offset).clamp(&this.doc));
            vec![Delta::Spliced(Splice {
                removed: Selection::new(at, caret),
                caret: at,
                blocks: 0,
            })]
        });
        if let SlashAction::Run(run) = action {
            // After this update ends: the app edits this editor.
            let editor = cx.entity().downgrade();
            window.defer(cx, move |window, cx| {
                run(
                    SlashAt {
                        editor,
                        block: at.block,
                    },
                    window,
                    cx,
                )
            });
        }
        true
    }

    /// Collapse `**bold**` into a mark when its closing delimiter is typed.
    ///
    /// Runs after the insertion, on the text as it now stands, so a paste and a
    /// keystroke reach it the same way.
    pub(super) fn apply_inline_rule(&mut self) -> Vec<Delta> {
        let at = self.cursor();
        // Code is literal to its closing fence, and a caption holds no mark a
        // `![...]` could spell.
        if matches!(at.part, Part::Code | Part::Caption) {
            return Vec::new();
        }
        let Some(text) = self
            .doc
            .blocks
            .get(at.block)
            .and_then(|block| block.text_at(at.part))
        else {
            return Vec::new();
        };
        // A footnote reference keeps its spelling as its text, so the
        // closing bracket marks it where it stands instead of collapsing
        // delimiters away. Already marked is already done.
        if let Some((range, label)) = edit::footnote_rule(&text.text, at.offset) {
            let mark = Mark::FootnoteRef(label);
            if !text
                .marks
                .iter()
                .any(|span| span.range == range && span.mark == mark)
            {
                self.doc.edit().edit_at(at, |text| text.toggle(range, mark));
            }
            return Vec::new();
        }
        let Some((open, inner, mark)) = edit::inline_rule_with(&text.text, at.offset, &self.marks)
        else {
            return Vec::new();
        };
        let width = open.len();
        let (opening, closing) = (open.clone(), inner.end..at.offset);
        self.doc.edit().edit_at(at, |text| {
            // The closing delimiter first — taking the opening one would move
            // every offset after it.
            text.remove(inner.end..at.offset);
            text.remove(open);
            text.toggle(inner.start - width..inner.end - width, mark);
        });
        self.selection =
            Selection::at(Cursor::new(at.block, at.part, at.offset - 2 * width).clamp(&self.doc));
        // In the order the two removals went. The opening delimiter is ahead of
        // the closing one, so taking that one first left its offsets standing.
        vec![Self::taken(at, closing), Self::taken(at, opening)]
    }

    /// Add `mark` over the selection, or take it away if the whole selection
    /// already carries it. Public because a toolbar reaches the same operation
    /// the key does.
    ///
    /// At a collapsed caret the mark is stored for the next character typed.
    /// [`Mark::Code`] over a [`Formatting::fenceable`] selection makes a fence,
    /// and with the caret in a fence takes the code back out. Does nothing in
    /// [`Mode::Source`].
    pub fn toggle_mark(&mut self, mark: Mark, cx: &mut Context<Self>) {
        // Nothing in the source is a mark: the markup is already spelled out,
        // and cmd-B over `**bold**` would fence what it reads.
        if self.mode == Mode::LivePreview {
            return self.live_toggle_mark(&mark, cx);
        }
        if !self.blocks() {
            return;
        }
        // A caret inside a fence is enough to leave one, so this is the mark
        // that does not wait for a range: nothing typed into code is markup,
        // which leaves a stored mark there nothing to mean.
        let leaving_code = matches!(mark, Mark::Code) && self.cursor().part == Part::Code;
        // With nothing selected there is no range to mark, so the mark waits
        // for the next character — ProseMirror's stored marks, and the only way
        // cmd-B before typing can mean anything.
        if self.selection.is_collapsed() && !leaving_code {
            match self.stored.iter().position(|stored| *stored == mark) {
                Some(ix) => drop(self.stored.remove(ix)),
                None => self.stored.push(mark),
            }
            return cx.notify();
        }
        let selection = self.selection;
        self.edit(EditKind::Structure, cx, |this| {
            // Code over more than one line is a fence, which is the only shape
            // markdown has for it, and the same key is the way back out.
            let before = this.doc.blocks.len();
            // Fencing and unfencing rebuild the blocks the selection covered,
            // so what sat inside it has no position left to keep.
            let refenced = |doc: &Doc, head: Cursor| {
                vec![Delta::Spliced(Splice {
                    removed: selection,
                    caret: head,
                    blocks: doc.blocks.len() as isize - before as isize,
                })]
            };
            if matches!(mark, Mark::Code) {
                if let Some(head) = this.doc.edit().unfence(selection) {
                    this.selection = Selection::at(head.clamp(&this.doc));
                    return refenced(&this.doc, head);
                }
                if fenceable(&this.doc, selection) {
                    let head = this.doc.edit().fence(selection);
                    this.selection = Selection::at(head.clamp(&this.doc));
                    return refenced(&this.doc, head);
                }
            }
            // A mark is paint over text that does not move.
            this.doc.edit().toggle_mark(selection, mark);
            vec![]
        });
    }

    /// Turn a typed prefix into the block it spells — `## ` into a heading.
    ///
    /// Runs after every insertion rather than only on space, because the
    /// vocabulary includes prefixes that end in one (`- [ ] `) and prefixes
    /// that do not (```` ``` ````).
    pub(super) fn apply_shortcut(&mut self) -> Option<Delta> {
        let at = self.cursor();
        // A prefix is block syntax; inside a code fence or a table cell it is
        // the literal text the author typed.
        if at.part != Part::Body {
            return None;
        }
        // Only a paragraph turns: in a heading or list item the prefix is
        // text. `> ` quotes any block not already in a quote.
        let block = self.doc.blocks.get(at.block)?;
        let text = block.text_at(Part::Body)?;
        // Only from the very start of a block, and only up to the caret: a
        // `- ` typed in the middle of a sentence is a hyphen.
        let (hit, len) = shortcut(&text.text)?;
        // `*|*` and a space is not a bullet: the second star is the
        // closing half auto-pairing put there, not item text.
        if hit == markdown::Shortcut::Bullet
            && at.offset == len
            && text.text[at.offset..].starts_with('*')
        {
            return None;
        }
        // `---` directly under a paragraph is a setext H2 underline, not
        // a thematic break — CommonMark reads it that way, and Enter
        // makes the heading. Spending it on a rule here would leave no
        // way to type the heading at all.
        if hit == markdown::Shortcut::Rule && self.doc.underlines_paragraph(at.block) {
            return None;
        }
        let turns = match hit {
            markdown::Shortcut::Quote => block.quote.is_none(),
            _ => matches!(block.kind, BlockKind::Paragraph(_)),
        };
        if !turns || at.offset < len {
            return None;
        }
        // Strip the prefix, then turn the block — the same two steps the slash
        // menu takes, so a `## ` and a menu pick land in one place.
        self.doc.edit().edit_at(at, |text| text.remove(0..len));
        self.doc.edit().apply(at.block, hit);
        self.selection =
            Selection::at(Cursor::new(at.block, Part::Body, at.offset - len).clamp(&self.doc));
        // The transformation is its own step: undo after typing `## Title`
        // should give back the heading, not the paragraph before the hashes.
        self.run.interrupt();
        Some(Self::taken(at, 0..len))
    }

    /// Promote a quote whose block opens with a callout marker into the
    /// callout the parser would have produced from the same markdown.
    ///
    /// The marker line goes the way a block shortcut's prefix does, so what was
    /// written under it stays as the alert's body.
    pub(super) fn promote_quote_marker(&mut self) -> Option<Delta> {
        let at = self.cursor();
        if at.part != Part::Body {
            return None;
        }
        let block = self.doc.blocks.get(at.block)?;
        if block
            .quote
            .as_ref()
            .is_none_or(|quote| quote.alert.is_some())
        {
            return None;
        }
        let text = &block.text_at(Part::Body)?.text;
        let first = text.split('\n').next().unwrap_or_default();
        // Only once the caret has left the marker line: with
        // auto-pairing the closing bracket stands there from the
        // first keystroke, and `[!N]` is a callout only to a reader
        // who cannot see the `OTE` still coming.
        if at.offset <= first.len() {
            return None;
        }
        let kind = Self::quote_marker(first)?;
        // The marker line, and the break after it where a body follows.
        let len = first.len() + usize::from(text.len() > first.len());
        self.doc.edit().edit_at(at, |text| text.remove(0..len));
        self.doc.edit().set_alert(at.block, Some(kind));
        self.selection = Selection::at(
            Cursor::new(at.block, Part::Body, at.offset.saturating_sub(len)).clamp(&self.doc),
        );
        self.run.interrupt();
        Some(Self::taken(at, 0..len))
    }

    /// The delta for `range` taken out of the text `at` is in — what an anchor
    /// sitting in that text has to move through.
    pub(super) fn taken(at: Cursor, range: Range<usize>) -> Delta {
        let start = Cursor::new(at.block, at.part, range.start);
        Delta::Spliced(Splice {
            removed: Selection::new(start, Cursor::new(at.block, at.part, range.end)),
            caret: start,
            blocks: 0,
        })
    }

    pub(super) fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        self.refuse_ghost(None);
        self.delete_back(cx);
    }

    pub(super) fn quote_marker(text: &str) -> Option<markdown::Callout> {
        markdown::Callout::parse_marker(text)
    }

    /// Delete backwards: the selection if there is one, otherwise the character
    /// before the caret, otherwise whatever the start of a block means.
    ///
    /// The kill chords land here too when they have nothing left to take within
    /// the block, so reaching out of one is decided in a single place.
    pub(super) fn delete_back(&mut self, cx: &mut Context<Self>) {
        if self.delete_multi(false, cx) {
            return;
        }
        let at = self.cursor();
        // Reaching out of a block is structural; taking a character is not.
        let kind = if self.selection.is_collapsed() && at.offset == 0 {
            EditKind::Structure
        } else {
            EditKind::Delete
        };
        self.edit(kind, cx, |this| {
            let before = this.doc.blocks.len();
            // Backspace inside an empty pair takes both halves, so
            // no orphan closing delimiter is left behind.
            let pair = (this.indent_settings.auto_pair && this.selection.is_collapsed())
                .then(|| {
                    let body = this
                        .doc
                        .blocks
                        .get(at.block)
                        .and_then(|block| block.text_at(at.part))?;
                    markdown::edit::pair_backspace(&body.text, at.offset, this.pairs_markdown())
                })
                .flatten();
            let splice = if !this.selection.is_collapsed() {
                this.doc.edit().replace(this.selection, Text::default())
            } else if let Some(pair) = pair {
                this.doc.edit().replace(
                    Selection::new(
                        Cursor::new(at.block, at.part, pair.start),
                        Cursor::new(at.block, at.part, pair.end),
                    ),
                    Text::default(),
                )
            } else if at.offset > 0 {
                let from = at.left(&this.doc);
                this.doc
                    .edit()
                    .replace(Selection::new(from, at), Text::default())
            } else {
                // `merge_back` outdents, unmarkers, unfences or merges —
                // whichever the block's state calls for — and says where the
                // caret landed.
                match this.doc.edit().merge_back(at) {
                    // The seam between where the caret was and where it landed
                    // is exactly what the merge closed up.
                    Some(head) => Splice {
                        removed: Selection::new(head, at),
                        caret: head,
                        blocks: this.doc.blocks.len() as isize - before as isize,
                    },
                    None => return vec![],
                }
            };
            let head = splice.caret;
            this.selection = Selection::at(head.clamp(&this.doc));
            // Deleting narrows the query too, and backspacing onto the slash
            // itself is what closes the menu.
            this.track_slash("", Vec::new());
            this.track_mention(None);
            this.track_wikilink("", None);
            this.track_tag("", None);
            vec![Delta::Spliced(splice)]
        });
    }

    pub(super) fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        self.delete_forward(cx);
    }

    /// Delete forwards, joining the next block when the caret is at the end of
    /// this one — which is what a kill to the end of a line does there too.
    pub(super) fn delete_forward(&mut self, cx: &mut Context<Self>) {
        if self.delete_multi(true, cx) {
            return;
        }
        self.edit(EditKind::Delete, cx, |this| {
            let at = this.cursor();
            let range = if this.selection.is_collapsed() {
                Selection::new(at, at.right(&this.doc))
            } else {
                this.selection
            };
            let splice = this.doc.edit().replace(range, Text::default());
            this.selection = Selection::at(splice.caret.clamp(&this.doc));
            vec![Delta::Spliced(splice)]
        });
    }

    /// Whether an open menu answered Enter itself.
    ///
    /// Every Enter chord asks first, or picking a block would also edit the one
    /// it is turning — and a chord the menu never sees leaves it open over a
    /// query the caret has walked away from.
    pub(super) fn menu_took_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(pasted) = &self.pasted {
            if let Some(choice) = pasted.choice(None) {
                self.confirm_paste(choice, cx);
            }
            return true;
        }
        if self.dropdown_enter(window, cx) {
            return true;
        }
        if self.wikilink.as_ref().is_some_and(|menu| menu.has_rows()) {
            return self.confirm_wikilink(None, cx);
        }
        if self.tag.as_ref().is_some_and(|menu| menu.has_rows()) {
            return self.confirm_tag(None, cx);
        }
        if self.mention.is_some() {
            return self.confirm_mention(None, cx);
        }
        self.confirm_slash(None, window, cx)
    }

    /// Enter. In a body it splits the block; in a code fence it is a newline,
    /// which is the whole reason a fence is worth typing into.
    pub(super) fn split_block(
        &mut self,
        _: &SplitBlock,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.menu_took_enter(window, cx) {
            return;
        }
        // Enter never accepts a ghost; it refuses it and splits.
        self.refuse_ghost(None);
        let at = self.cursor();
        // In the source, Enter is a smart list's Enter: continue
        // the item, renumber what follows, step out of an empty
        // one. A fence's body in the blocks view is code, and
        // Enter there is a newline.
        if !self.blocks() && self.selection.is_collapsed() {
            if let Some(body) = self.caret_text()
                && let Some(smart) =
                    markdown::edit::smart_enter(&body.text, at.offset, &self.indent_settings.unit())
            {
                return self.apply_smart(smart, cx);
            }
            return self.insert("\n", cx);
        }
        match at.part {
            Part::Code => return self.insert("\n", cx),
            // A cell is one line by definition: Enter goes down a row.
            Part::Cell { .. } => {
                self.cell_down(cx);
                return;
            }
            // An image with nothing to show yet is missing one thing, so Enter
            // asks for it rather than carrying on past a blank.
            Part::Caption
                if matches!(
                    self.doc.blocks.get(at.block).map(|block| &block.kind),
                    Some(BlockKind::Image { url, .. }) if url.is_empty()
                ) =>
            {
                return self.prompt_for_url(at.block, window, cx);
            }
            // A caption is one line too, but the block it belongs to is the
            // end of something — so Enter carries on underneath the picture,
            // which is [`Doc::split`]'s answer for a block with no body.
            Part::Caption | Part::Body => {}
        }
        // Enter in an empty block steps out of whatever holds it.
        let empty = self.selection.is_collapsed()
            && at.part == Part::Body
            && self
                .doc
                .blocks
                .get(at.block)
                .and_then(|block| block.text_at(Part::Body))
                .is_some_and(Text::is_empty);
        self.edit(EditKind::Structure, cx, |this| {
            // Enter at the end of a setext underline (`====` / `----`
            // under a paragraph) makes that paragraph the heading; the
            // underline block is the empty paragraph under it, which is
            // where the caret already is. Mid-underline Enter keeps the
            // ordinary split, so the spelling can still be edited.
            if this.selection.is_collapsed() && at.part == Part::Body {
                let underline = this
                    .doc
                    .blocks
                    .get(at.block)
                    .and_then(|block| block.text_at(Part::Body))
                    .map(|text| text.text.clone());
                if let Some(underline) = underline
                    && at.offset >= underline.trim_end().len()
                    && markdown::edit::setext_level(&underline).is_some()
                    && this.doc.edit().setext_heading(at.block).is_some()
                {
                    this.selection =
                        Selection::at(Cursor::new(at.block, Part::Body, 0).clamp(&this.doc));
                    this.run.interrupt();
                    return vec![Self::taken(
                        Cursor::new(at.block, Part::Body, 0),
                        0..underline.len(),
                    )];
                }
            }
            // An empty nested item steps out one level first,
            // marker kept — the way a smart list leaves itself.
            if empty
                && this
                    .doc
                    .blocks
                    .get(at.block)
                    .is_some_and(|block| block.indent > 0)
                && matches!(
                    this.doc.blocks.get(at.block).map(|block| &block.kind),
                    Some(BlockKind::Bullet(_) | BlockKind::Ordered { .. } | BlockKind::Task { .. })
                )
                && this.doc.edit().outdent(at.block)
            {
                this.selection = Selection::at(at.clamp(&this.doc));
                return vec![];
            }
            if empty && this.doc.edit().peel(at.block) {
                this.selection = Selection::at(at.clamp(&this.doc));
                return vec![];
            }
            let mut deltas = Vec::new();
            if !this.selection.is_collapsed() {
                let splice = this.doc.edit().replace(this.selection, Text::default());
                this.selection = Selection::at(splice.caret.clamp(&this.doc));
                deltas.push(Delta::Spliced(splice));
            }
            let at = this.cursor();
            let new = this.doc.edit().split(at.block, at.offset);
            this.selection = Selection::at(Cursor::new(new, Part::Body, 0).clamp(&this.doc));
            // What followed the caret moved into a block of its own, which
            // everything below it now sits under.
            deltas.push(Delta::Spliced(Splice {
                removed: Selection::at(at),
                caret: Cursor::new(new, Part::Body, 0),
                blocks: 1,
            }));
            deltas
        });
    }

    /// Shift+Enter. In prose it keeps the caret in the block and inserts a
    /// literal newline; the places markdown itself keeps to one line still do.
    pub(super) fn soft_break(
        &mut self,
        _: &SoftBreak,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.menu_took_enter(window, cx) {
            return;
        }
        match self.cursor().part {
            Part::Body | Part::Code => self.insert("\n", cx),
            Part::Caption | Part::Cell { .. } => {}
        }
    }

    /// Ctrl+Enter. Open a plain paragraph after the current block's whole
    /// subtree and leave the current block's text untouched.
    pub(super) fn insert_paragraph(
        &mut self,
        _: &InsertParagraph,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.menu_took_enter(window, cx) {
            return;
        }
        if !self.blocks() {
            return;
        }
        self.edit(EditKind::Structure, cx, |this| {
            let at = this.cursor().block;
            let insert_at = this.doc.subtree(at).end;
            let indent = this.doc.blocks.get(at).map_or(0, |block| block.indent);
            this.doc.edit().blocks.insert(
                insert_at,
                Block::at(BlockKind::Paragraph(Text::default()), indent).into(),
            );
            this.doc.edit().repair();
            this.selection = Selection::at(Cursor::new(insert_at, Part::Body, 0).clamp(&this.doc));
            vec![Delta::Opened {
                at: insert_at,
                count: 1,
            }]
        });
    }

    /// Apply a smart-list edit in the source text as one undo step.
    fn apply_smart(&mut self, smart: markdown::edit::SmartEdit, cx: &mut Context<Self>) {
        let at = self.cursor();
        self.edit(EditKind::Structure, cx, |this| {
            let splice = this.doc.edit().replace(
                Selection::new(
                    Cursor::new(at.block, at.part, smart.range.start),
                    Cursor::new(at.block, at.part, smart.range.end),
                ),
                Text::plain(smart.text),
            );
            this.selection = Selection::new(
                Cursor::new(at.block, at.part, smart.selection.start).clamp(&this.doc),
                Cursor::new(at.block, at.part, smart.selection.end).clamp(&this.doc),
            );
            vec![Delta::Spliced(splice)]
        });
    }

    pub(super) fn indent(&mut self, _: &Indent, _: &mut Window, cx: &mut Context<Self>) {
        // Tab takes the highlighted note, the way Obsidian's popup does.
        if self.wikilink.as_ref().is_some_and(|menu| menu.has_rows())
            && self.confirm_wikilink(None, cx)
        {
            return;
        }
        if self.tag.as_ref().is_some_and(|menu| menu.has_rows()) && self.confirm_tag(None, cx) {
            return;
        }
        // Tab accepts a ghost suggestion before it indents; with
        // no ghost up, Tab is exactly what it always was.
        if self.accept_ghost(cx) {
            return;
        }
        if !self.blocks() {
            if self.step_live_cell(true, cx) {
                return;
            }
            return self.source_indent(false, cx);
        }
        if self.step_cell(true, cx) {
            return;
        }
        self.shift_blocks(1, cx);
    }

    pub(super) fn outdent(&mut self, _: &Outdent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.blocks() {
            if self.step_live_cell(false, cx) {
                return;
            }
            return self.source_indent(true, cx);
        }
        if self.step_cell(false, cx) {
            return;
        }
        self.shift_blocks(-1, cx);
    }

    /// Tab / Shift-Tab in the blocks view, over every block the
    /// selection touches. Children travel with their parent, so a
    /// block inside an already-shifted subtree is not shifted
    /// twice.
    fn shift_blocks(&mut self, by: i8, cx: &mut Context<Self>) {
        self.edit(EditKind::Structure, cx, |this| {
            let (start, end) = this.selection.ordered();
            let mut shifted_until = 0usize;
            for ix in start.block..=end.block.min(this.doc.blocks.len().saturating_sub(1)) {
                if ix < shifted_until {
                    continue;
                }
                let subtree_end = this.doc.subtree(ix).end;
                let moved = if by > 0 {
                    this.doc.edit().indent(ix)
                } else {
                    this.doc.edit().outdent(ix)
                };
                if moved {
                    shifted_until = subtree_end;
                }
            }
            vec![]
        });
    }

    /// Tab / Shift-Tab in a live-preview table: the next or previous
    /// cell, its content selected as Obsidian lands on it, with Tab
    /// in the last cell adding a row below. `false` outside a table
    /// (and in source mode, where Tab is indentation) — the caller
    /// falls back to indenting. The coordinate arithmetic is
    /// `markdown::live_table_step`, over the source the caret edits.
    fn step_live_cell(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        if self.mode != Mode::LivePreview {
            return false;
        }
        let at = self.cursor();
        let Some(body) = self.caret_text() else {
            return false;
        };
        // A selection within one cell (what the last Tab left) steps
        // like a caret; a selection spanning lines indents instead.
        let (start, end) = self.selection.ordered();
        if body
            .text
            .get(start.offset..end.offset)
            .is_none_or(|selected| selected.contains('\n'))
        {
            return false;
        }
        let Some(step) = markdown::live_table_step(&body.text, at.offset, forward) else {
            return false;
        };
        match step {
            markdown::LiveTableStep::Cell(range) => {
                self.selection = markdown::Selection::new(
                    markdown::Cursor::new(at.block, at.part, range.start),
                    markdown::Cursor::new(at.block, at.part, range.end),
                )
                .clamp(&self.doc);
                cx.notify();
            }
            markdown::LiveTableStep::AddRow {
                at: insert,
                text,
                caret,
            } => {
                self.apply_smart(
                    markdown::edit::SmartEdit {
                        range: insert..insert,
                        selection: insert + caret..insert + caret,
                        text,
                    },
                    cx,
                );
            }
        }
        true
    }

    /// Tab / Shift-Tab in the source. Tab in a list item indents
    /// the item (and every line a selection touches); elsewhere it
    /// inserts one indent unit. Shift-Tab outdents the lines.
    fn source_indent(&mut self, outdent: bool, cx: &mut Context<Self>) {
        let unit = self.indent_settings.unit();
        let (start, end) = self.selection.ordered();
        let Some(body) = self.caret_text() else {
            return;
        };
        let lines = !self.selection.is_collapsed()
            || outdent
            || markdown::edit::in_list(&body.text, start.offset);
        if lines
            && let Some(smart) =
                markdown::edit::indent_lines(&body.text, start.offset..end.offset, &unit, outdent)
        {
            return self.apply_smart(smart, cx);
        }
        if outdent {
            self.unindent(cx);
        } else {
            self.insert(&unit, cx);
        }
    }

    pub(super) fn increase_text_size(
        &mut self,
        _: &IncreaseTextSize,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_text_size(cx.editor_text_size().step, cx);
    }

    pub(super) fn decrease_text_size(
        &mut self,
        _: &DecreaseTextSize,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_text_size(-cx.editor_text_size().step, cx);
    }

    pub(super) fn reset_text_size(
        &mut self,
        _: &ResetTextSize,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.reset_editor_text_size();
    }

    /// Sizing is not an edit: it changes nothing about the document, so it
    /// leaves no undo step and no anchor moves.
    ///
    /// The step is taken against *this* document's size and stored back as the
    /// shared adjustment, so a press at the end of the range banks up nothing
    /// to work back through on the way down.
    pub(super) fn step_text_size(&mut self, by: f32, cx: &mut Context<Self>) {
        let base = self.text_size.unwrap_or_else(theme::base_text_size);
        let next = cx
            .editor_text_size()
            .clamp(text_size::resolve(self.text_size, cx) + by);
        text_size::set_adjustment(next - base, cx);
    }

    /// Escape closes an open menu, and otherwise collapses a selection — the
    /// things there are to back out of, innermost first.
    pub(super) fn dismiss(&mut self, _: &Dismiss, _: &mut Window, cx: &mut Context<Self>) {
        self.refuse_ghost(None);
        if self.table_drag.take().is_some() {
            self.table_dragged = true;
            cx.notify();
            return;
        }
        if !self.extra.is_empty() {
            self.clear_extra();
        } else if self.pasted.take().is_none()
            && self.slash.take().is_none()
            && self.mention.take().is_none()
            && self.wikilink.take().is_none()
            && self.tag.take().is_none()
            && !self.dropdown_dismiss(cx)
        {
            self.selection = Selection::at(self.selection.head);
        }
        cx.notify();
    }
}
