//! The platform's text input handler.

use std::ops::Range;

use gpui::{Context, EntityInputHandler, UTF16Selection, Window};
use markdown::{Affinity, Cursor, Selection, Splice, Text};
use ui::input::{composition_selection, offset_to_utf16, range_from_utf16, range_to_utf16};

use crate::{
    anchor::Delta,
    document::Change,
    editor::{Editor, EditorEvent},
};

impl Editor {
    /// Commit a composition the platform has not: its text stays,
    /// the undo step is the state from before it began, and the
    /// document is told — a composition committed by `unmark_text`
    /// alone used to reach neither history nor autosave, because
    /// only the composing change had ever been published.
    pub(super) fn commit_composition(&mut self, cx: &mut Context<Self>) {
        if self.marked.is_none() && self.composing.is_none() {
            return;
        }
        self.marked = None;
        let Some((doc, selection, anchors)) = self.composing.take() else {
            return;
        };
        let mode = self.mode;
        self.document.update(cx, |document, _| {
            document
                .history
                .record(false, mode, doc, selection, &anchors);
        });
        self.run.interrupt();
        // The other editors already hold the composed text from
        // the composing change; this delta only has to carry
        // their carets, which is to say leave them where they are.
        let at = self.cursor();
        self.publish(
            Change::Edited(
                vec![Delta::Spliced(Splice {
                    removed: Selection::at(at),
                    caret: at,
                    blocks: 0,
                })]
                .into(),
            ),
            cx,
        );
        cx.emit(EditorEvent::Changed);
        cx.notify();
    }

    /// Remember the state a composition is about to edit over, the
    /// first time it does.
    fn begin_composition(&mut self) {
        // A composition rewrites the primary selection under the
        // preedit; secondary carets would be left pointing at text
        // that moved, and a later multi-edit would apply at stale
        // offsets. Collapse them, as every non-multi edit does.
        self.clear_extra();
        if self.marked.is_none() && self.composing.is_none() {
            self.composing = Some((self.doc.shared(), self.selection, self.anchors.clone()));
        }
    }
}

/// Typed text and IME arrive here. Offsets are within the caret's block, which
/// is the unit the platform is told about — a block is a paragraph's worth of
/// text, so a candidate window never has to be anchored across one.
impl EntityInputHandler for Editor {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let text = self.caret_text()?;
        let range = range_from_utf16(&text.text, range);
        let range = range.start.min(range.end)..range.start.max(range.end);
        *adjusted = Some(range_to_utf16(&text.text, range.clone()));
        Some(text.text.get(range)?.to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        // The platform is told about one text at a time, so a selection that
        // leaves the caret's own is reported collapsed — there are no
        // coordinates here in which to express it.
        let (start, end) = self.selection.ordered();
        let spans_one = start.block == end.block && start.part == end.part;
        let head = self.selection.head;
        let range = if spans_one {
            start.offset..end.offset
        } else {
            head.offset..head.offset
        };
        Some(UTF16Selection {
            reversed: spans_one && start != end && self.selection.head == start,
            range: range_to_utf16(&self.caret_text()?.text, range),
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        Some(range_to_utf16(
            &self.caret_text()?.text,
            self.marked.clone()?,
        ))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_composition(cx);
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Vim normal/visual mode takes no typed text. Keystrokes are
        // already stopped by the interceptor; this covers the paths
        // that bypass it (IME commits, dictation, web paste).
        if self.vim.enabled && self.vim.mode != crate::editor::vim::VimMode::Insert {
            return;
        }
        // A whole URL arriving in one insert is a paste whatever delivered it,
        // and on the web it is the only shape one arrives in: the browser's
        // clipboard cannot be read synchronously, so gpui hands the DOM paste
        // event to this handler rather than to the `Paste` action. Typing
        // cannot reach here — a URL typed by hand arrives a character at a
        // time, and none of those characters is a URL.
        if range.is_none() && self.marked.is_none() && markdown::is_link(text.trim()) {
            return self.paste_url(text.trim().to_string(), cx);
        }
        // The platform's range is within the caret's own text, so it becomes a
        // selection there and the insert path does the rest.
        if let Some(range) = range
            .and_then(|range| {
                self.caret_text()
                    .map(|text| range_from_utf16(&text.text, range))
            })
            .or_else(|| self.marked.clone())
        {
            let at = self.cursor();
            self.selection = Selection::new(
                Cursor {
                    offset: range.start,
                    ..at
                },
                Cursor {
                    offset: range.end,
                    ..at
                },
            );
        }
        self.marked = None;
        self.insert(text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        marked: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.vim.enabled && self.vim.mode != crate::editor::vim::VimMode::Insert {
            return;
        }
        self.begin_composition();
        let explicit = range.and_then(|range| {
            self.caret_text()
                .map(|text| range_from_utf16(&text.text, range))
        });
        if let Some(range) = explicit.or_else(|| self.marked.clone()) {
            let range = range.start.min(range.end)..range.start.max(range.end);
            let at = self.cursor();
            self.doc
                .edit()
                .edit_at(at, |body| body.remove(range.clone()));
            self.place(Cursor {
                offset: range.start,
                ..at
            });
        } else if !self.selection.is_collapsed() {
            // No range and nothing marked yet: the composition
            // replaces the selection, as typed text would. The
            // Linux platforms always arrive this way, and the
            // selected text used to survive beside the preedit.
            let splice = self.doc.edit().replace(self.selection, Text::default());
            self.place(splice.caret.clamp(&self.doc));
        }
        // Composition runs outside the shortcut path: a half-typed candidate is
        // not a markdown prefix, and turning it into one mid-composition would
        // pull the text out from under the IME.
        let at = self.cursor();
        let start = at.offset;
        self.doc.edit().edit_at(at, |body| body.insert(start, text));
        self.marked = (!text.is_empty()).then_some(start..start + text.len());
        let selected = composition_selection(text, start, marked);
        self.selection = Selection::new(
            Cursor {
                offset: selected.start,
                ..at
            },
            Cursor {
                offset: selected.end,
                ..at
            },
        );
        self.reveal = Some(self.caret_reveal());
        self.caret_moved();
        self.publish(Change::Composing, cx);
        cx.notify();
    }

    /// Where a range paints, so a candidate window opens under the text it is
    /// composing rather than at the window's origin.
    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: gpui::Bounds<gpui::Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<gpui::Bounds<gpui::Pixels>> {
        let range = range_from_utf16(&self.caret_text()?.text, range);
        let at = self.cursor();
        let start = Cursor {
            offset: range.start,
            ..at
        };
        let (origin, line_height) = self.layouts.position(start, Affinity::Downstream)?;
        let end = self
            .layouts
            .position(
                Cursor {
                    offset: range.end,
                    ..at
                },
                Affinity::Upstream,
            )
            .map(|(point, _)| point)
            .filter(|point| point.y == origin.y);
        // In an RTL run the range's logical end paints left of
        // its start; the candidate window wants the box either
        // way round, not a negative width at the wrong edge.
        let (left, width) = match end {
            Some(point) => (origin.x.min(point.x), (point.x - origin.x).abs()),
            None => (origin.x, gpui::px(theme::layout::LENGTH_0)),
        };
        Some(gpui::Bounds::new(
            gpui::point(left, origin.y),
            gpui::size(width, line_height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: gpui::Point<gpui::Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let (hit, _) = self.layouts.hit(point)?;
        let at = self.cursor();
        (hit.block == at.block && hit.part == at.part)
            .then_some(offset_to_utf16(&self.caret_text()?.text, hit.offset))
    }
}
