//! Positions and ranges in a [`Doc`].
//!
//! A [`Cursor`] is `(block, part, offset)` — which block, which of its texts,
//! and how far into it. The part is a *coordinate*, not a path: a block has one
//! kind of part and never a mix, so the model stays flat while a caret can still
//! reach inside a code block or a table cell.
//!
//! Because the three fields order lexicographically, a [`Selection`] is just two
//! cursors and `min`/`max` decides which end is which. That is what lets every
//! delete, every paste and every keystroke be the same operation —
//! [`Doc::replace`] over a range — rather than a special case per key.
//!
//! This half is pure, so the motion is testable without a window.

#[cfg(feature = "gpui")]
use std::ops::Range;

#[cfg(feature = "gpui")]
use ui::input::Granularity;

use unicode_segmentation::UnicodeSegmentation as _;

use crate::{
    bidi::{next_grapheme, previous_grapheme},
    doc::{Doc, Part},
};

/// A caret: which block, which part of it, and how far into that part.
///
/// Byte offsets, like the marks — and like them, always on a character
/// boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Cursor {
    pub block: usize,
    pub part: Part,
    pub offset: usize,
}

impl Cursor {
    pub fn new(block: usize, part: Part, offset: usize) -> Self {
        Self {
            block,
            part,
            offset,
        }
    }

    /// How much text this position's part holds, or `None` when the block has
    /// no such part — an image and a rule have none at all.
    pub fn len_in(self, doc: &Doc) -> Option<usize> {
        doc.blocks
            .get(self.block)?
            .text_at(self.part)
            .map(|text| text.text.len())
    }

    /// Pull the caret back onto a real position: a block that exists, a part
    /// that block has, an offset inside it, and a character boundary.
    pub fn clamp(self, doc: &Doc) -> Self {
        if doc.blocks.is_empty() {
            return Self::default();
        }
        let block = self.block.min(doc.blocks.len() - 1);
        // The part can vanish under the caret — a table loses a row, a block
        // changes kind — so fall back to the block's first, and to nothing at
        // all for a block no caret can enter.
        let part = match doc.blocks[block].text_at(self.part) {
            Some(_) => self.part,
            None => match doc.blocks[block].parts().first() {
                Some(part) => *part,
                None => return Self::new(block, Part::default(), 0),
            },
        };
        let here = Self::new(block, part, self.offset);
        let Some(text) = doc.blocks[block].text_at(part) else {
            return here;
        };
        let mut offset = self.offset.min(text.text.len());
        while offset > 0 && !text.text.is_char_boundary(offset) {
            offset -= 1;
        }
        // A caret inside a grapheme is left there: snapping to an
        // edge here would stick any motion that steps by character
        // (vim's h/l) inside the cluster it is crossing, and the
        // grapheme steps out of it either way.
        if let Some(mention) = text.mention_around(offset) {
            offset = match offset - mention.start <= mention.end - offset {
                true => mention.start,
                false => mention.end,
            };
        }
        Self { offset, ..here }
    }

    /// The first position at or after block `from` a caret can sit in.
    fn next_editable(doc: &Doc, from: usize) -> Option<Self> {
        (from..doc.blocks.len()).find_map(|ix| {
            doc.blocks[ix]
                .parts()
                .first()
                .map(|part| Self::new(ix, *part, 0))
        })
    }

    /// The last position at or before block `from` a caret can sit in, at its
    /// end — where stepping backwards into it lands.
    fn previous_editable(doc: &Doc, from: usize) -> Option<Self> {
        (0..=from.min(doc.blocks.len().saturating_sub(1)))
            .rev()
            .find_map(|ix| {
                let part = *doc.blocks[ix].parts().last()?;
                let at = Self::new(ix, part, 0);
                Some(Self {
                    offset: at.len_in(doc).unwrap_or(0),
                    ..at
                })
            })
    }

    /// The neighbouring part within this block — the cells of a table are the
    /// only case, and they are why this is not just "the next block".
    fn step_part(self, doc: &Doc, by: isize) -> Option<Part> {
        let parts = doc.blocks.get(self.block)?.parts();
        let ix = parts.iter().position(|part| *part == self.part)?;
        parts.get(ix.checked_add_signed(by)?).copied()
    }

    /// One grapheme left — one cluster, however many characters
    /// spell it — stepping into the part or block before it.
    /// Logical, not visual: the editor's arrow keys ask
    /// [`crate::bidi::visual_step`] first and come here at a
    /// line's visual edge, or to delete.
    pub fn left(self, doc: &Doc) -> Self {
        let here = self.clamp(doc);
        if here.offset > 0
            && let Some(text) = doc.blocks[here.block].text_at(here.part)
        {
            let offset = previous_grapheme(&text.text, here.offset);
            let offset = text.mention_around(offset).map_or(offset, |m| m.start);
            return Self { offset, ..here };
        }
        if let Some(part) = here.step_part(doc, -1) {
            let at = Self { part, ..here };
            return Self {
                offset: at.len_in(doc).unwrap_or(0),
                ..at
            };
        }
        here.block
            .checked_sub(1)
            .and_then(|ix| Self::previous_editable(doc, ix))
            .unwrap_or(here)
    }

    /// One grapheme right, stepping into the part or block after it.
    pub fn right(self, doc: &Doc) -> Self {
        let here = self.clamp(doc);
        let len = here.len_in(doc).unwrap_or(0);
        if here.offset < len
            && let Some(text) = doc.blocks[here.block].text_at(here.part)
        {
            let offset = next_grapheme(&text.text, here.offset);
            let offset = text.mention_around(offset).map_or(offset, |m| m.end);
            return Self { offset, ..here };
        }
        if let Some(part) = here.step_part(doc, 1) {
            return Self {
                part,
                offset: 0,
                ..here
            };
        }
        Self::next_editable(doc, here.block + 1).unwrap_or(here)
    }

    /// The row above, keeping the offset where it fits.
    ///
    /// Within a table that is the cell above in the same column; everywhere
    /// else it is the block above. A wrapped paragraph's visual lines are not
    /// reachable from here — that needs the paint's layout, and the editor
    /// resolves it there.
    pub fn up(self, doc: &Doc) -> Self {
        let here = self.clamp(doc);
        if let Part::Cell { row, column } = here.part
            && row > 0
        {
            return Self {
                part: Part::Cell {
                    row: row - 1,
                    column,
                },
                ..here
            }
            .clamp(doc);
        }
        match here
            .block
            .checked_sub(1)
            .and_then(|ix| Self::previous_editable(doc, ix))
        {
            Some(above) => Self {
                offset: here.offset,
                ..above
            }
            .clamp(doc),
            None => Self { offset: 0, ..here },
        }
    }

    /// The row below, keeping the offset where it fits.
    pub fn down(self, doc: &Doc) -> Self {
        let here = self.clamp(doc);
        if let Part::Cell { row, column } = here.part {
            let below = Self {
                part: Part::Cell {
                    row: row + 1,
                    column,
                },
                ..here
            };
            if below.len_in(doc).is_some() {
                return below.clamp(doc);
            }
        }
        match Self::next_editable(doc, here.block + 1) {
            Some(below) => Self {
                offset: here.offset,
                ..below
            }
            .clamp(doc),
            None => Self {
                offset: here.len_in(doc).unwrap_or(0),
                ..here
            },
        }
    }

    pub fn home(self) -> Self {
        Self { offset: 0, ..self }
    }

    pub fn end(self, doc: &Doc) -> Self {
        let here = self.clamp(doc);
        Self {
            offset: here.len_in(doc).unwrap_or(0),
            ..here
        }
    }

    /// The start of the word at or before the caret — alt-left, in
    /// logical order (the editor swaps the keys in an RTL line;
    /// delete-word keeps this reading, as every platform's does).
    ///
    /// Word units are Unicode word bounds (UAX #29), the rule
    /// `ui::TextField` uses: `foo.bar` is one word, and so is a
    /// Bengali word whose viramas and vowel signs are not
    /// alphanumeric and used to cut it into pieces.
    pub fn word_left(self, doc: &Doc) -> Self {
        let here = self.clamp(doc);
        let Some(text) = doc.blocks[here.block].text_at(here.part) else {
            return here.left(doc);
        };
        if here.offset == 0 {
            return here.left(doc);
        }
        let offset = text
            .text
            .split_word_bound_indices()
            .filter(|(start, _)| *start < here.offset)
            .rfind(|(_, segment)| is_word(segment))
            .map_or(0, |(start, _)| start);
        let offset = text.mention_around(offset).map_or(offset, |m| m.start);
        Self { offset, ..here }
    }

    /// The end of the word at or after the caret — alt-right.
    pub fn word_right(self, doc: &Doc) -> Self {
        let here = self.clamp(doc);
        let Some(text) = doc.blocks[here.block].text_at(here.part) else {
            return here.right(doc);
        };
        if here.offset >= text.text.len() {
            return here.right(doc);
        }
        let offset = text
            .text
            .split_word_bound_indices()
            .filter(|(start, segment)| start + segment.len() > here.offset)
            .find(|(_, segment)| is_word(segment))
            .map_or(text.text.len(), |(start, segment)| start + segment.len());
        Self {
            offset: text.mention_around(offset).map_or(offset, |m| m.end),
            ..here
        }
    }

    /// The span of `unit` holding the caret, inside its own part. A word is
    /// the UAX #29 segment the caret touches, preferring a word to the
    /// punctuation beside it; a line runs between the part's newlines. A
    /// mention is never split.
    #[cfg(feature = "gpui")]
    pub fn span(self, unit: Granularity, doc: &Doc) -> Range<Self> {
        let here = self.clamp(doc);
        let Some(text) = doc
            .blocks
            .get(here.block)
            .and_then(|b| b.text_at(here.part))
        else {
            return here..here;
        };
        let (start, end) = match unit {
            Granularity::Char => return here..here,
            Granularity::Line => (
                ui::input::line_start(&text.text, here.offset),
                ui::input::line_end(&text.text, here.offset),
            ),
            Granularity::Word => {
                // The UAX #29 segment the caret touches, preferring
                // a word over the punctuation beside it — a double
                // click takes the whole Bengali word, viramas and
                // all, not the piece between two of them.
                let segments = || {
                    text.text
                        .split_word_bound_indices()
                        .map(|(start, segment)| (start..start + segment.len(), is_word(segment)))
                };
                let after = segments().find(|(range, _)| range.contains(&here.offset));
                let before = segments().find(|(range, _)| range.end == here.offset);
                let range = match (after, before) {
                    (Some((range, true)), _) | (_, Some((range, true))) => range,
                    (Some((range, _)), _) | (_, Some((range, _))) => range,
                    (None, None) => here.offset..here.offset,
                };
                (range.start, range.end)
            }
        };
        let start = text.mention_around(start).map_or(start, |m| m.start);
        let end = text.mention_around(end).map_or(end, |m| m.end);
        Self {
            offset: start,
            ..here
        }..Self {
            offset: end,
            ..here
        }
    }
}

/// Which painted row the head of a [`Selection`] sits on when its offset is a
/// soft wrap, where one offset both ends a row and starts the next. Anywhere
/// else it changes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Affinity {
    /// The start of the row after the wrap.
    #[default]
    Downstream,
    /// The end of the row before the wrap.
    Upstream,
}

/// A range in the document: where the selection started, and where it is being
/// dragged to.
///
/// The head is the end that moves — shift+arrow and a mouse drag both leave the
/// anchor where it was. Collapsed (`anchor == head`) is an ordinary caret, so
/// there is one position type in the editor rather than two.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Selection {
    pub anchor: Cursor,
    pub head: Cursor,
    /// The head's row at a soft wrap.
    pub affinity: Affinity,
}

impl From<Cursor> for Selection {
    fn from(cursor: Cursor) -> Self {
        Self::at(cursor)
    }
}

impl Selection {
    /// A collapsed selection — a plain caret.
    pub fn at(cursor: Cursor) -> Self {
        Self::new(cursor, cursor)
    }

    pub fn new(anchor: Cursor, head: Cursor) -> Self {
        Self {
            anchor,
            head,
            affinity: Affinity::Downstream,
        }
    }

    pub fn with_affinity(self, affinity: Affinity) -> Self {
        Self { affinity, ..self }
    }

    pub fn is_collapsed(&self) -> bool {
        self.anchor == self.head
    }

    /// The two ends in document order.
    pub fn ordered(&self) -> (Cursor, Cursor) {
        (self.anchor.min(self.head), self.anchor.max(self.head))
    }

    /// Move the head, leaving the anchor — every shift+motion and every drag.
    pub fn extend_to(self, head: Cursor) -> Self {
        Self::new(self.anchor, head)
    }

    pub fn clamp(self, doc: &Doc) -> Self {
        Self {
            anchor: self.anchor.clamp(doc),
            head: self.head.clamp(doc),
            ..self
        }
    }

    /// Several selections as the disjoint, document-ordered set a
    /// multi-cursor edit applies: sorted by their ordered start, with
    /// overlapping or touching ranges folded into one. Two carets at the
    /// same spot are one caret — typing there twice is never what adding
    /// the second one meant.
    pub fn merged(mut selections: Vec<Self>) -> Vec<Self> {
        selections.sort_by_key(|selection| selection.ordered());
        let mut merged: Vec<Self> = Vec::with_capacity(selections.len());
        for selection in selections {
            let (start, end) = selection.ordered();
            match merged.last_mut() {
                Some(last) if start <= last.ordered().1 => {
                    let (kept, _) = last.ordered();
                    *last = Self::new(kept, end.max(last.ordered().1));
                }
                _ => merged.push(Self::new(start, end)),
            }
        }
        merged
    }

    /// The whole document.
    pub fn all(doc: &Doc) -> Self {
        let start = Cursor::next_editable(doc, 0).unwrap_or_default();
        let end =
            Cursor::previous_editable(doc, doc.blocks.len().saturating_sub(1)).unwrap_or(start);
        Self::new(start, end)
    }
}

/// A word-bound segment counts as a word if it has any alphanumeric
/// content; whitespace and punctuation runs are what word motion
/// skips over.
fn is_word(segment: &str) -> bool {
    segment.chars().any(char::is_alphanumeric)
}
