//! Moving, duplicating and deleting a block. Each carries the blocks nested
//! under it, which on a flat list is a scan rather than a tree walk — and is
//! the whole argument for the flat list.

use markdown::{parse::parse, serialize::serialize, *};

fn written(mut doc: Doc) -> String {
    doc.normalize();
    serialize(&doc)
}

#[test]
fn a_subtree_is_the_block_and_everything_deeper() {
    let doc = parse("- a\n    - b\n    - c\n- d");
    assert_eq!(doc.subtree(0), 0..3, "the bullet and both children");
    assert_eq!(doc.subtree(1), 1..2, "a leaf is only itself");
    assert_eq!(doc.subtree(3), 3..4);
}

#[test]
fn moving_down_clears_the_whole_neighbour() {
    let doc_source = "- first\n- second\n    - child\n- third";
    let mut doc = parse(doc_source);
    doc.move_block(0, 1);
    assert_eq!(
        written(doc),
        "- second\n    - child\n- first\n- third",
        "one press steps over the neighbour and its children, not one row"
    );
}

#[test]
fn moving_up_carries_the_children() {
    let mut doc = parse("- first\n- second\n    - child");
    doc.move_block(1, -1);
    assert_eq!(written(doc), "- second\n    - child\n- first");
}

#[test]
fn a_block_at_the_edge_does_not_move() {
    let mut doc = parse("- a\n- b");
    assert_eq!(doc.move_block(0, -1), None, "nothing above the first");
    assert_eq!(doc.move_block(1, 1), None, "nothing below the last");
    assert_eq!(written(doc), "- a\n- b", "and the document is untouched");
}

#[test]
fn duplicating_copies_the_children_too() {
    let mut doc = parse("- a\n    - child\n- b");
    let copy = doc.duplicate(0);
    assert_eq!(copy, Some(2));
    assert_eq!(written(doc), "- a\n    - child\n- a\n    - child\n- b");
}

#[test]
fn deleting_takes_the_children_with_it() {
    let mut doc = parse("- a\n    - child\n- b");
    doc.remove_block(0);
    assert_eq!(written(doc), "- b");
}

#[test]
fn a_move_leaves_the_indent_invariant_intact() {
    // Moving a shallow block above a deep one could strand it a level too
    // deep; `repair` is what stops that reaching the serializer.
    let mut doc = parse("- a\n    - b\n        - c\n- d");
    doc.move_block(3, -1);
    for ix in 0..doc.blocks.len() {
        assert!(
            doc.blocks[ix].indent <= doc.ceiling(ix),
            "block {ix} is deeper than anything above it can hold"
        );
    }
    let text = written(doc.clone());
    doc.normalize();
    assert_eq!(parse(&text), doc, "and it still survives its serializer");
}

#[test]
fn setting_a_kind_carries_the_text_across() {
    let mut doc = parse("- a **bold** item");
    doc.set_kind(
        0,
        BlockKind::Heading {
            level: 2,
            text: Text::default(),
        },
    );
    assert_eq!(written(doc), "## a **bold** item");
}

#[test]
fn setting_a_kind_to_code_drops_the_marks_it_cannot_hold() {
    let mut doc = parse("some **bold** text");
    doc.set_kind(
        0,
        BlockKind::Code {
            language: None,
            code: Text::default(),
            height: None,
        },
    );
    let BlockKind::Code { code, .. } = &doc.blocks[0].kind else {
        panic!("now a code block");
    };
    assert_eq!(code.text, "some bold text");
    assert!(code.marks.is_empty(), "code is literal");
}

#[test]
fn dragging_a_block_several_siblings_lands_it_there() {
    let mut doc = parse("one\n\ntwo\n\nthree\n\nfour");
    let (at, steps) = doc.move_block_to(0, 2);
    assert_eq!(at, 2);
    assert_eq!(steps.len(), 2, "one hop per sibling crossed");
    assert_eq!(written(doc), "two\n\nthree\n\none\n\nfour");

    let mut doc = parse("one\n\ntwo\n\nthree\n\nfour");
    let (at, _) = doc.move_block_to(3, 1);
    assert_eq!(at, 1);
    assert_eq!(written(doc), "one\n\nfour\n\ntwo\n\nthree");
}

#[test]
fn dragging_a_list_item_carries_its_children() {
    let mut doc = parse("- a\n    - a1\n- b\n- c");
    let (at, _) = doc.move_block_to(0, 3);
    assert_eq!(at, 2, "the subtree lands after c, not inside it");
    assert_eq!(written(doc), "- b\n- c\n- a\n    - a1");
}

#[test]
fn dragging_nowhere_moves_nothing() {
    let mut doc = parse("one\n\ntwo");
    let (at, steps) = doc.move_block_to(1, 1);
    assert_eq!((at, steps.len()), (1, 0));
    assert_eq!(written(doc), "one\n\ntwo");
}

#[test]
fn replacing_at_several_carets_applies_everywhere() {
    let mut doc = parse("cat\n\ndog\n\ncat");
    let carets = vec![
        Selection::at(Cursor::new(0, Part::Body, 0)),
        Selection::at(Cursor::new(2, Part::Body, 0)),
    ];
    let (landed, splices) = doc.replace_all(carets, &Text::plain("big "));
    assert_eq!(splices.len(), 2);
    assert_eq!(landed.len(), 2);
    assert_eq!(written(doc), "big cat\n\ndog\n\nbig cat");
}

#[test]
fn replacing_several_selections_in_one_block_lands_carets_right() {
    // Ctrl+D's shape: three selections in one paragraph, replaced by
    // shorter text. The landed carets must name the new document —
    // a caret left at its pre-edit offset puts the next keystroke
    // in the wrong word.
    let mut doc = parse("cat and cat and cat");
    let selections = vec![
        Selection::new(Cursor::new(0, Part::Body, 0), Cursor::new(0, Part::Body, 3)),
        Selection::new(
            Cursor::new(0, Part::Body, 8),
            Cursor::new(0, Part::Body, 11),
        ),
        Selection::new(
            Cursor::new(0, Part::Body, 16),
            Cursor::new(0, Part::Body, 19),
        ),
    ];
    let (landed, _) = doc.replace_all(selections, &Text::plain("d"));
    assert_eq!(written(doc.clone()), "d and d and d");
    let offsets: Vec<usize> = landed.iter().map(|caret| caret.head.offset).collect();
    assert_eq!(offsets, vec![1, 7, 13]);
    // And the next keystroke at those carets spells the new word.
    let (landed, _) = doc.replace_all(landed, &Text::plain("og"));
    assert_eq!(written(doc), "dog and dog and dog");
    assert_eq!(landed.len(), 3);
}

#[test]
fn overlapping_selections_merge_before_replacing() {
    let mut doc = parse("hello world");
    let selections = vec![
        Selection::new(Cursor::new(0, Part::Body, 0), Cursor::new(0, Part::Body, 5)),
        Selection::new(Cursor::new(0, Part::Body, 3), Cursor::new(0, Part::Body, 8)),
        // A duplicate caret inside the merged range adds nothing.
        Selection::at(Cursor::new(0, Part::Body, 2)),
    ];
    let (landed, splices) = doc.replace_all(selections, &Text::plain("X"));
    assert_eq!(splices.len(), 1, "one merged replacement");
    assert_eq!(landed.len(), 1);
    assert_eq!(written(doc), "Xrld");
}

#[test]
fn selections_merge_in_document_order() {
    let merged = Selection::merged(vec![
        Selection::at(Cursor::new(2, Part::Body, 1)),
        Selection::at(Cursor::new(0, Part::Body, 1)),
        Selection::at(Cursor::new(0, Part::Body, 1)),
    ]);
    assert_eq!(merged.len(), 2, "the duplicate caret folds away");
    assert_eq!(merged[0].head.block, 0);
    assert_eq!(merged[1].head.block, 2);
}
