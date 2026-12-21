//! Paint caps for pathological blocks (Wave 6.5 editor/render stress).
//!
//! The document column virtualises *blocks*, but one block still paints
//! whole: a 5k-line fence built 5k text elements every frame it was on
//! screen, a 100x20 table shaped 2,000 cells every frame just to size
//! its columns, and a note could expand an unbounded number of embeds.
//! These caps bound that per-frame work. Every cap is honest in the UI
//! (a notice says what was not painted) and lifts while the selection
//! touches the block, so editing a huge block still shows all of it —
//! the reader who clicks in has opted into the cost, and the caret is
//! never in text that is not painted.
//!
//! Virtualising *inside* a fence/table (painting only the rows near
//! the viewport) is the real fix and is deferred to the perf-budget
//! wave; these caps keep the worst case bounded until then.

/// Fences larger than this paint without syntax highlighting. Tree-
/// sitter over a 340 KiB fence is paid once (spans are cached), but
/// the cache key hashes the whole code on every frame, and the span
/// list itself is retained per fence. Plain text at this size is the
/// same trade VS Code makes for large files.
pub(super) const MAX_HIGHLIGHT_BYTES: usize = 64 * 1024;

/// Lines of one fence painted while the selection is elsewhere.
pub(super) const MAX_PAINTED_CODE_LINES: usize = 600;

/// Rows of one table painted while the selection is elsewhere
/// (header included).
pub(super) const MAX_PAINTED_TABLE_ROWS: usize = 200;

/// Cells of one table painted while the selection is elsewhere.
/// The row cap alone does not bound a 200-row x 100-column table.
pub(super) const MAX_PAINTED_TABLE_CELLS: usize = 4_000;

/// Above this many cells, column widths are estimated from character
/// counts instead of shaping every cell with the text system on
/// every frame. The estimate only has to be proportional — flex
/// resolution does the rest — so a wide table keeps its shape.
pub(super) const TABLE_SHAPE_CELL_LIMIT: usize = 600;

/// Columns past which a table almost certainly scrolls sideways at
/// editor widths, so it says so instead of silently cutting columns
/// off (the scenario audit found 16 of 20 visible, no affordance).
pub(super) const TABLE_SCROLL_HINT_COLUMNS: usize = 12;

/// Embeds expanded in one document. Past this, an embed paints a
/// notice instead of transcluding: each expansion re-resolves,
/// re-hashes and re-renders its target on every frame it is visible,
/// so a note that is mostly embeds is a per-frame tax with no bound.
pub(super) const MAX_EMBEDS_PER_DOC: usize = 100;

/// Whether highlighting `code` is within budget. Checked before any
/// hashing, so an over-budget fence costs O(1) per frame.
pub(super) fn highlight_within_budget(code: &str) -> bool {
    code.len() <= MAX_HIGHLIGHT_BYTES
}

/// Lines `code` paints as: `split('\n')` segments, which is what
/// `code_lines` builds one element per. Counted from bytes — the
/// height guess does this every frame, and `lines().count()` walks
/// the same text with per-line iterator overhead.
pub(super) fn code_line_count(code: &str) -> usize {
    // `matches` is memchr-backed; a per-byte filter measured 10x
    // slower than `lines().count()` in the editor_perf example.
    code.matches('\n').count() + 1
}

/// How many of `total` rows paint, given whether the selection
/// touches the block. `None` paints all of them.
pub(super) fn painted_rows(total: usize, cap: usize, selection_here: bool) -> usize {
    if selection_here {
        total
    } else {
        total.min(cap)
    }
}

/// Whether the embed with ordinal `ordinal` (0-based, in document
/// order) in its document expands or paints the cap notice.
pub(super) fn embed_expands(ordinal: usize) -> bool {
    ordinal < MAX_EMBEDS_PER_DOC
}

/// Estimated max-content width of a table cell that was not shaped:
/// roughly half the body size per character for a proportional face,
/// matching the advance the column height guess assumes.
pub(super) fn estimated_cell_width(chars: usize, body_size: f32) -> f32 {
    chars as f32 * body_size * 0.5
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlight_budget_is_a_byte_cap() {
        assert!(highlight_within_budget(&"x".repeat(MAX_HIGHLIGHT_BYTES)));
        assert!(!highlight_within_budget(
            &"x".repeat(MAX_HIGHLIGHT_BYTES + 1)
        ));
        assert!(highlight_within_budget(""));
    }

    #[test]
    fn code_line_count_matches_split() {
        for code in ["", "a", "a\n", "a\nb", "a\n\n", "\n", "a\r\nb"] {
            assert_eq!(code_line_count(code), code.split('\n').count(), "{code:?}");
        }
    }

    #[test]
    fn painted_rows_caps_unless_selection_here() {
        assert_eq!(painted_rows(5_000, MAX_PAINTED_CODE_LINES, false), 600);
        assert_eq!(painted_rows(5_000, MAX_PAINTED_CODE_LINES, true), 5_000);
        assert_eq!(painted_rows(10, MAX_PAINTED_CODE_LINES, false), 10);
        assert_eq!(painted_rows(0, MAX_PAINTED_TABLE_ROWS, false), 0);
    }

    #[test]
    fn embed_cap_is_an_ordinal_bound() {
        assert!(embed_expands(0));
        assert!(embed_expands(MAX_EMBEDS_PER_DOC - 1));
        assert!(!embed_expands(MAX_EMBEDS_PER_DOC));
    }

    #[test]
    fn estimated_width_is_proportional() {
        assert_eq!(estimated_cell_width(0, 16.0), 0.0);
        assert!(estimated_cell_width(20, 16.0) > estimated_cell_width(10, 16.0));
    }
}
