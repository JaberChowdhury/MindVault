//! Math in the app: the insert commands' text surgery.
//!
//! The engine itself is `markdown::math` (a native TeX-subset renderer —
//! see its module docs for the decision). What lives here is only what
//! the *commands* need: the exact source an "Insert math block" /
//! "Insert inline math" splice puts at the caret, and where the caret
//! (or selection) lands inside it. Pure functions, so the spelling is
//! tested without a window; `NotesApp::insert_math` does the splice
//! through the document, undoably, like a template insertion.

use std::ops::Range;

/// The source for a display-math block spliced over `range` of `source`,
/// and the caret offset within the inserted text.
///
/// The block stands on its own lines: blank lines are added only where
/// the neighbours do not already provide them, so inserting at the end
/// of a paragraph, between paragraphs, or into an empty note each
/// produce the spelling Obsidian would. The caret lands on the empty
/// line between the delimiters, ready for TeX.
pub(crate) fn block_insertion(source: &str, range: Range<usize>) -> (String, usize) {
    let before = &source[..range.start.min(source.len())];
    let after = &source[range.end.min(source.len())..];
    let prefix = if before.is_empty() || before.ends_with("\n\n") {
        ""
    } else if before.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    let suffix = if after.is_empty() || after.starts_with("\n\n") {
        ""
    } else if after.starts_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    let inserted = format!("{prefix}$$\n\n$${suffix}");
    let caret = prefix.len() + 3; // after "$$\n"
    (inserted, caret)
}

/// The source for inline math wrapping `selected`, and the range within
/// the inserted text to leave selected: the TeX itself, so typing
/// replaces the placeholder. With nothing selected the placeholder is
/// `x`.
pub(crate) fn inline_insertion(selected: &str) -> (String, Range<usize>) {
    let tex = if selected.is_empty() { "x" } else { selected };
    (format!("${tex}$"), 1..1 + tex.len())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn block_insertion_stands_alone() {
        let (text, caret) = block_insertion("", 0..0);
        assert_eq!(text, "$$\n\n$$");
        assert_eq!(caret, 3);

        let (text, caret) = block_insertion("words", 5..5);
        assert_eq!(text, "\n\n$$\n\n$$");
        assert_eq!(caret, 5);

        let (text, _) = block_insertion("words\n\nmore", 7..7);
        assert_eq!(text, "$$\n\n$$\n\n");

        let (text, _) = block_insertion("words\nmore", 6..6);
        assert_eq!(text, "\n$$\n\n$$\n\n");
    }

    #[test]
    fn inline_insertion_wraps_or_placeholds() {
        assert_eq!(inline_insertion(""), ("$x$".to_string(), 1..2));
        assert_eq!(inline_insertion("a^2"), ("$a^2$".to_string(), 1..4));
    }
}
