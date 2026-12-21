//! Bidirectional text: which way a paragraph reads, and where the
//! caret goes when an arrow key asks for a *visual* step.
//!
//! Shaping and reordering are the text system's (cosmic-text under
//! gpui, rustybuzz/harfrust under it): an Arabic word's glyphs come
//! back in visual order with logical indices, and a Bengali conjunct
//! shapes as one cluster. What the text system does not decide is
//! the paragraph's base direction — gpui paints every line from the
//! left — nor what Left and Right mean inside a right-to-left run.
//! That is this module: pure, so it is testable without a window.
//!
//! The level assignment is a deliberately small subset of UAX #9:
//! strong L/R/AL, European and Arabic-Indic numbers, and neutrals
//! resolved against their neighbours, with no explicit embeddings,
//! isolates or overrides. Text carrying `RLE`/`LRI` and friends is
//! still shaped correctly by the text system; only the caret's
//! visual step and the paragraph direction may read it as the
//! first strong character says. See `context/rtl-ime-notes.md`.

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation as _;

/// Which way a paragraph (or a line of one) reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Direction {
    #[default]
    Ltr,
    Rtl,
}

impl Direction {
    pub fn is_rtl(self) -> bool {
        self == Direction::Rtl
    }
}

/// The strong direction of `c`, or `None` when it carries none —
/// digits, punctuation, spaces and combining marks say nothing on
/// their own, which is UAX #9 rules P2/P3 in one line.
///
/// The ranges are the scripts whose letters are class R or AL:
/// Hebrew, Arabic and its supplements and presentation forms,
/// Syriac, Thaana, NKo, Samaritan and Mandaic. The alphabetic gate
/// keeps the digits and punctuation inside those blocks (Arabic
/// commas, Hebrew points) from voting.
fn strong(c: char) -> Option<Direction> {
    match c {
        // The marks exist to say exactly this.
        '\u{200e}' => return Some(Direction::Ltr),
        '\u{200f}' | '\u{061c}' => return Some(Direction::Rtl),
        _ => {}
    }
    if !c.is_alphabetic() {
        return None;
    }
    let rtl = matches!(c,
        '\u{0590}'..='\u{05ff}'   // Hebrew
        | '\u{0600}'..='\u{06ff}' // Arabic
        | '\u{0700}'..='\u{074f}' // Syriac
        | '\u{0750}'..='\u{077f}' // Arabic Supplement
        | '\u{0780}'..='\u{07bf}' // Thaana
        | '\u{07c0}'..='\u{07ff}' // NKo
        | '\u{0800}'..='\u{083f}' // Samaritan
        | '\u{0840}'..='\u{085f}' // Mandaic
        | '\u{08a0}'..='\u{08ff}' // Arabic Extended-A
        | '\u{fb1d}'..='\u{fdff}' // Hebrew/Arabic presentation forms
        | '\u{fe70}'..='\u{feff}' // Arabic presentation forms-B
        | '\u{10d00}'..='\u{10fff}' // Hanifi Rohingya, Old Hungarian, …
        | '\u{1e800}'..='\u{1efff}' // Mende, Adlam, Arabic Extended-C…
    );
    Some(if rtl { Direction::Rtl } else { Direction::Ltr })
}

/// A paragraph's base direction: its first strong character, left
/// to right when it has none. `123 مرحبا` is an RTL paragraph whose
/// number sits at its right end; `123 hello` is not.
pub fn paragraph_direction(text: &str) -> Direction {
    text.chars().find_map(strong).unwrap_or(Direction::Ltr)
}

/// The direction of the line holding `offset` — a code block or a
/// source text holds many lines in one part, and each reads its
/// own way.
pub fn line_direction(text: &str, offset: usize) -> Direction {
    let (start, end) = line_range(text, offset);
    paragraph_direction(&text[start..end])
}

/// The line holding `offset`, as a byte range without its newline.
/// An offset just past a newline belongs to the line it opens; an
/// offset on the newline itself belongs to the line it closes.
fn line_range(text: &str, offset: usize) -> (usize, usize) {
    let offset = offset.min(text.len());
    let start = text[..offset].rfind('\n').map_or(0, |at| at + 1);
    let end = text[offset..]
        .find('\n')
        .map_or(text.len(), |at| offset + at);
    (start, end)
}

/// The grapheme boundary before `offset`: a Bengali conjunct, a
/// Devanagari cluster, a flag and a ZWJ emoji are one step, not
/// the several characters they are spelled with.
pub(crate) fn previous_grapheme(text: &str, offset: usize) -> usize {
    text.grapheme_indices(true)
        .rev()
        .find_map(|(at, _)| (at < offset).then_some(at))
        .unwrap_or(0)
}

/// The grapheme boundary after `offset`.
pub(crate) fn next_grapheme(text: &str, offset: usize) -> usize {
    text.grapheme_indices(true)
        .find_map(|(at, _)| (at > offset).then_some(at))
        .unwrap_or(text.len())
}

/// What a grapheme contributes to the level assignment.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    L,
    R,
    /// European number: `0`–`9` and the extended Arabic-Indic digits.
    En,
    /// Arabic-Indic number.
    An,
    /// Space, punctuation, a bare combining mark.
    Neutral,
}

fn class(grapheme: &str) -> Class {
    // The first character that says anything decides: a cluster is
    // a base with its marks, and the base is what carries direction.
    for c in grapheme.chars() {
        match c {
            '0'..='9' | '\u{06f0}'..='\u{06f9}' => return Class::En,
            '\u{0660}'..='\u{0669}' => return Class::An,
            _ => {}
        }
        if let Some(direction) = strong(c) {
            return match direction {
                Direction::Ltr => Class::L,
                Direction::Rtl => Class::R,
            };
        }
    }
    Class::Neutral
}

/// One line's graphemes in logical order, with the embedding level
/// each resolved to. Odd levels read right to left.
fn levels(line: &str) -> (Vec<Range<usize>>, Vec<u8>) {
    let graphemes: Vec<Range<usize>> = line
        .grapheme_indices(true)
        .map(|(at, grapheme)| at..at + grapheme.len())
        .collect();
    let classes: Vec<Class> = graphemes
        .iter()
        .map(|range| class(&line[range.clone()]))
        .collect();
    let base = match paragraph_direction(line) {
        Direction::Ltr => 0,
        Direction::Rtl => 1,
    };
    // Neutrals take the direction around them when both sides agree
    // (numbers count as right-to-left for this, UAX #9 N1), and the
    // paragraph's when they do not (N2). The ends of the line count
    // as the paragraph direction.
    let mut resolved = classes.clone();
    let mut at = 0;
    while at < classes.len() {
        if classes[at] != Class::Neutral {
            at += 1;
            continue;
        }
        let start = at;
        while at < classes.len() && classes[at] == Class::Neutral {
            at += 1;
        }
        let side = |class: Option<Class>| match class {
            Some(Class::L) => Class::L,
            Some(Class::R | Class::En | Class::An) => Class::R,
            _ if base == 1 => Class::R,
            _ => Class::L,
        };
        let before = side(start.checked_sub(1).map(|ix| classes[ix]));
        let after = side(classes.get(at).copied());
        let fill = if before == after {
            before
        } else if base == 1 {
            Class::R
        } else {
            Class::L
        };
        resolved[start..at].fill(fill);
    }
    // UAX #9 I1/I2, for the classes kept here.
    let levels = resolved
        .iter()
        .map(|class| match (base, class) {
            (0, Class::L) => 0,
            (0, Class::R) => 1,
            (0, Class::En | Class::An) => 2,
            (_, Class::R) => 1,
            _ => 2,
            // Neutrals were all resolved above.
        })
        .collect();
    (graphemes, levels)
}

/// The graphemes of one line in visual order — what the reader
/// sees left to right. A number inside Arabic text keeps its own
/// left-to-right order inside the run that carries it.
pub fn visual_order(line: &str) -> Vec<Range<usize>> {
    let (graphemes, levels) = levels(line);
    visual_indices(&levels)
        .into_iter()
        .map(|ix| graphemes[ix].clone())
        .collect()
}

fn visual_indices(levels: &[u8]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..levels.len()).collect();
    // UAX #9 L2: reverse every run at or above each level, from
    // the highest down to the lowest odd one.
    let highest = levels.iter().copied().max().unwrap_or(0);
    for level in (1..=highest).rev() {
        let mut at = 0;
        while at < order.len() {
            if levels[order[at]] < level {
                at += 1;
                continue;
            }
            let start = at;
            while at < order.len() && levels[order[at]] >= level {
                at += 1;
            }
            order[start..at].reverse();
        }
    }
    order
}

/// One visual caret step from `offset` in the line holding it:
/// `right` asks for the boundary one grapheme-width to the right
/// on screen, whichever way the text under it reads. `None` at
/// the line's visual edge, where the step leaves the line and the
/// caller decides what that crosses.
///
/// A boundary between opposite-direction runs has two visual
/// homes (the dual caret every bidi editor knows); with one
/// offset to spend, the boundary is read with the affinity of
/// the grapheme after it, and a step that lands on a shared
/// visual slot takes the boundary the step was heading for —
/// the later one going left, the earlier going right. The caret
/// therefore always moves the way the key asked, by one slot,
/// but a slot no boundary owns is stepped over rather than
/// landed on.
pub fn visual_step(text: &str, offset: usize, right: bool) -> Option<usize> {
    let (start, end) = line_range(text, offset);
    let line = &text[start..end];
    let offset = offset.min(end) - start;
    let (graphemes, levels) = levels(line);
    if graphemes.is_empty() {
        return None;
    }
    // Where each grapheme sits on screen.
    let mut position = vec![0usize; graphemes.len()];
    for (slot, ix) in visual_indices(&levels).into_iter().enumerate() {
        position[ix] = slot;
    }
    // The visual slot of every logical boundary, read with the
    // following grapheme's affinity; the last boundary takes the
    // last grapheme's.
    let slots: Vec<usize> = (0..=graphemes.len())
        .map(|boundary| {
            if boundary < graphemes.len() {
                if levels[boundary] % 2 == 1 {
                    position[boundary] + 1
                } else {
                    position[boundary]
                }
            } else if levels[graphemes.len() - 1] % 2 == 1 {
                position[graphemes.len() - 1]
            } else {
                position[graphemes.len() - 1] + 1
            }
        })
        .collect();
    let here = graphemes
        .iter()
        .position(|range| range.start >= offset)
        .unwrap_or(graphemes.len());
    let slot = slots[here];
    let target = if right {
        slots.iter().copied().filter(|held| *held > slot).min()
    } else {
        slots.iter().copied().filter(|held| *held < slot).max()
    }?;
    let boundary = if right {
        slots.iter().position(|held| *held == target)
    } else {
        slots.iter().rposition(|held| *held == target)
    }?;
    Some(
        start
            + if boundary < graphemes.len() {
                graphemes[boundary].start
            } else {
                line.len()
            },
    )
}

/// Whether any character reads right to left — what paint that
/// assumes logical order is visual order must ask before trusting
/// itself over this text.
pub(crate) fn contains_rtl(text: &str) -> bool {
    text.chars().any(|c| strong(c) == Some(Direction::Rtl))
}
