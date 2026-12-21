//! Typewriter/focus mode dimming: which blocks and source lines stay
//! lit. The paint itself is opacity on the block/line box; these pin
//! the decision the paint reads.

use markdown::{Cursor, Part, Selection, focus_opacity, focus_paragraph};

fn at(block: usize) -> Cursor {
    Cursor::new(block, Part::Body, 0)
}

#[test]
fn no_focus_block_paints_everything_full_strength() {
    assert_eq!(focus_opacity(None, 0, None), 1.0);
    assert_eq!(focus_opacity(None, 7, Some(Selection::at(at(2)))), 1.0);
}

#[test]
fn only_the_caret_block_stays_lit() {
    let caret = Some(Selection::at(at(2)));
    assert_eq!(focus_opacity(Some(2), 2, caret), 1.0);
    assert!(focus_opacity(Some(2), 1, caret) < 1.0);
    assert!(focus_opacity(Some(2), 3, caret) < 1.0);
}

#[test]
fn a_swept_selection_never_dims() {
    let selection = Some(Selection::new(at(1), at(4)));
    for block in 1..=4 {
        assert_eq!(
            focus_opacity(Some(4), block, selection),
            1.0,
            "block {block}"
        );
    }
    assert!(focus_opacity(Some(4), 5, selection) < 1.0);
}

#[test]
fn source_focus_keeps_the_caret_paragraph_lit() {
    // para, para, blank, para
    let blank = [false, false, true, false];
    assert_eq!(focus_paragraph(&blank, 1), 0..2);
    assert_eq!(focus_paragraph(&blank, 3), 3..4);
}
