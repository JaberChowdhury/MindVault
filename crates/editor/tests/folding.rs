//! Folding under a real editor: hidden blocks are not painted, the
//! caret never lands in one, and roots ride edits.

use editor::{Editor, FoldSettings};
use gpui::{Entity, Focusable, TestAppContext, VisualTestContext, px, size};
use markdown::{Cursor, Part, Selection};

// 0:# Alpha 1:body 2:## Beta 3:body 4:- one 5:- child 6:- two 7:# Delta 8:body
const SOURCE: &str = "\
# Alpha

Alpha body.

## Beta

Beta body.

- one
  - child
- two

# Delta

Delta body.
";

fn open(cx: &mut TestAppContext) -> (Entity<Editor>, VisualTestContext) {
    cx.update(|cx| {
        theme::Theme::install(theme::Appearance::Dark, cx);
        editor::init(cx);
    });
    let window = cx.add_window(|_, cx| Editor::new(SOURCE, cx));
    let editor = window.root(cx).expect("editor root");
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.simulate_resize(size(px(480.0), px(800.0)));
    visual.update(|window, cx| {
        let handle = editor.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    });
    visual.run_until_parked();
    (editor, visual)
}

fn painted(editor: &Entity<Editor>, cx: &mut VisualTestContext, block: usize) -> bool {
    cx.update(|_, cx| editor.read(cx).layouts().block_bounds(block).is_some())
}

fn caret(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Cursor {
    cx.update(|_, cx| editor.read(cx).selection().head)
}

fn select(editor: &Entity<Editor>, cx: &mut VisualTestContext, block: usize, offset: usize) {
    cx.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor.select(Selection::at(Cursor::new(block, Part::Body, offset)), cx)
        })
    });
    cx.run_until_parked();
}

#[gpui::test]
fn folding_a_heading_hides_its_section(cx: &mut TestAppContext) {
    let (editor, mut cx) = open(cx);
    assert!(painted(&editor, &mut cx, 3));
    cx.update(|_, cx| editor.update(cx, |editor, cx| assert!(editor.toggle_fold_at(2, cx))));
    cx.run_until_parked();
    assert!(painted(&editor, &mut cx, 2), "the root stays");
    assert!(!painted(&editor, &mut cx, 3), "the body is hidden");
    assert!(!painted(&editor, &mut cx, 6), "the list under it is hidden");
    assert!(painted(&editor, &mut cx, 7), "the next peer heading stays");
    // The document itself is untouched: folding is view state.
    let source = cx.update(|_, cx| editor.read(cx).source());
    assert!(source.contains("Beta body."), "{source}");
    // Unfolding brings it back.
    cx.update(|_, cx| editor.update(cx, |editor, cx| assert!(editor.toggle_fold_at(2, cx))));
    cx.run_until_parked();
    assert!(painted(&editor, &mut cx, 3));
}

#[gpui::test]
fn folding_a_list_item_hides_only_its_children(cx: &mut TestAppContext) {
    let (editor, mut cx) = open(cx);
    cx.update(|_, cx| editor.update(cx, |editor, cx| assert!(editor.toggle_fold_at(4, cx))));
    cx.run_until_parked();
    assert!(painted(&editor, &mut cx, 4));
    assert!(!painted(&editor, &mut cx, 5));
    assert!(painted(&editor, &mut cx, 6), "the sibling stays");
}

#[gpui::test]
fn folding_relocates_a_caret_it_hides(cx: &mut TestAppContext) {
    let (editor, mut cx) = open(cx);
    select(&editor, &mut cx, 3, 2);
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.fold_all(cx)));
    cx.run_until_parked();
    // The caret was in Beta's body; it lands on the outermost root
    // hiding it, at that heading's end.
    assert_eq!(caret(&editor, &mut cx).block, 0);
    let folded = cx.update(|_, cx| editor.read(cx).folded_blocks());
    assert_eq!(folded, vec![0, 2, 4, 7]);
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.unfold_all(cx)));
    cx.run_until_parked();
    assert!(painted(&editor, &mut cx, 3));
    assert!(cx.update(|_, cx| editor.read(cx).folded_blocks().is_empty()));
}

#[gpui::test]
fn arrow_right_skips_a_folded_section(cx: &mut TestAppContext) {
    let (editor, mut cx) = open(cx);
    cx.update(|_, cx| editor.update(cx, |editor, cx| assert!(editor.toggle_fold_at(2, cx))));
    // End of the folded heading, then right: the next visible block is
    // the Delta heading, not Beta's hidden body.
    select(&editor, &mut cx, 2, usize::MAX);
    cx.simulate_keystrokes("right");
    cx.run_until_parked();
    assert_eq!(caret(&editor, &mut cx).block, 7);
    // And left from there lands back at the fold root's end.
    cx.simulate_keystrokes("left");
    cx.run_until_parked();
    assert_eq!(caret(&editor, &mut cx).block, 2);
}

#[gpui::test]
fn turning_a_fold_kind_off_reveals_without_forgetting(cx: &mut TestAppContext) {
    let (editor, mut cx) = open(cx);
    cx.update(|_, cx| editor.update(cx, |editor, cx| assert!(editor.toggle_fold_at(2, cx))));
    cx.run_until_parked();
    assert!(!painted(&editor, &mut cx, 3));
    cx.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_fold_settings(
                FoldSettings {
                    options: markdown::FoldOptions {
                        heading: false,
                        indent: true,
                    },
                    indent_guides: true,
                },
                cx,
            )
        })
    });
    cx.run_until_parked();
    assert!(
        painted(&editor, &mut cx, 3),
        "revealed while the kind is off"
    );
    assert_eq!(
        cx.update(|_, cx| editor.read(cx).folded_blocks()),
        vec![2],
        "but not forgotten"
    );
}

#[gpui::test]
fn a_jump_into_a_folded_section_opens_it(cx: &mut TestAppContext) {
    let (editor, mut cx) = open(cx);
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.fold_all(cx)));
    cx.run_until_parked();
    assert!(!painted(&editor, &mut cx, 3));
    select(&editor, &mut cx, 3, 0);
    assert!(painted(&editor, &mut cx, 3), "the jump unfolded its target");
    assert_eq!(caret(&editor, &mut cx).block, 3);
}

#[gpui::test]
fn enter_at_a_folded_heading_unfolds_it(cx: &mut TestAppContext) {
    let (editor, mut cx) = open(cx);
    cx.update(|_, cx| editor.update(cx, |editor, cx| assert!(editor.toggle_fold_at(2, cx))));
    select(&editor, &mut cx, 2, usize::MAX);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(
        cx.update(|_, cx| editor.read(cx).folded_blocks().is_empty()),
        "typing into a fold opens it"
    );
    assert!(painted(&editor, &mut cx, 3));
}

#[gpui::test]
fn fold_roots_ride_edits_above_them(cx: &mut TestAppContext) {
    let (editor, mut cx) = open(cx);
    cx.update(|_, cx| editor.update(cx, |editor, cx| assert!(editor.toggle_fold_at(7, cx))));
    // Split the first heading: everything below shifts by one block.
    select(&editor, &mut cx, 0, usize::MAX);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(
        cx.update(|_, cx| editor.read(cx).folded_blocks()),
        vec![8],
        "the Delta fold followed its heading"
    );
}

#[gpui::test]
fn restored_folds_drop_roots_that_no_longer_fold(cx: &mut TestAppContext) {
    let (editor, mut cx) = open(cx);
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.set_folded_blocks([2, 3, 999], cx)));
    cx.run_until_parked();
    assert_eq!(
        cx.update(|_, cx| editor.read(cx).folded_blocks()),
        vec![2],
        "a body paragraph and an out-of-range root are dropped"
    );
    assert!(!painted(&editor, &mut cx, 3));
}
