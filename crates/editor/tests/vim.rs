//! Vim modal editing through gpui's harness: real key dispatch, so
//! the interceptor, the bindings it pre-empts and the text delivery
//! it stops are all the ones a user gets.

#![allow(clippy::expect_used, clippy::unwrap_used)] // test harness

use editor::{Editor, VimMode};
use gpui::{Entity, Focusable, TestAppContext, VisualTestContext, px, size};

fn open(source: &str, cx: &mut TestAppContext) -> (Entity<Editor>, VisualTestContext) {
    cx.update(|cx| {
        theme::Theme::install(theme::Appearance::Dark, cx);
        editor::init(cx);
    });
    let window = cx.add_window(|_, cx| Editor::new(source, cx));
    let editor = window.root(cx).unwrap();
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.simulate_resize(size(px(720.0), px(600.0)));
    visual.update(|window, cx| {
        let handle = editor.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    });
    visual.run_until_parked();
    (editor, visual)
}

fn open_vim(source: &str, cx: &mut TestAppContext) -> (Entity<Editor>, VisualTestContext) {
    let (editor, mut visual) = open(source, cx);
    visual.update(|_, cx| {
        editor.update(cx, |editor, cx| editor.set_vim_enabled(true, cx));
    });
    (editor, visual)
}

fn source(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> String {
    cx.update(|_, cx| editor.read(cx).source())
}

fn head(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> markdown::Cursor {
    cx.update(|_, cx| editor.read(cx).selection().head)
}

fn mode(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> VimMode {
    cx.update(|_, cx| editor.read(cx).vim_mode())
}

#[gpui::test]
fn normal_mode_keys_move_instead_of_typing(cx: &mut TestAppContext) {
    let (editor, mut cx) = open_vim("one two\n\nthree", cx);
    assert_eq!(mode(&editor, &mut cx), VimMode::Normal);
    cx.simulate_keystrokes("j");
    assert_eq!(head(&editor, &mut cx).block, 1);
    cx.simulate_keystrokes("k w");
    assert_eq!(head(&editor, &mut cx).offset, 4, "w lands on 'two'");
    cx.simulate_keystrokes("x");
    assert_eq!(source(&editor, &mut cx), "one wo\n\nthree");
    // Unknown keys are swallowed, never typed.
    cx.simulate_keystrokes("z");
    assert_eq!(source(&editor, &mut cx), "one wo\n\nthree");
}

#[gpui::test]
fn insert_mode_types_and_escape_returns(cx: &mut TestAppContext) {
    let (editor, mut cx) = open_vim("hello", cx);
    cx.simulate_keystrokes("A");
    assert_eq!(mode(&editor, &mut cx), VimMode::Insert);
    cx.simulate_input(" world");
    assert_eq!(source(&editor, &mut cx), "hello world");
    cx.simulate_keystrokes("escape");
    assert_eq!(mode(&editor, &mut cx), VimMode::Normal);
    cx.simulate_keystrokes("0 i");
    cx.simulate_input("say: ");
    cx.simulate_keystrokes("escape");
    assert_eq!(source(&editor, &mut cx), "say: hello world");
}

#[gpui::test]
fn counts_and_line_operators(cx: &mut TestAppContext) {
    let (editor, mut cx) = open_vim("one\n\ntwo\n\nthree\n\nfour", cx);
    cx.simulate_keystrokes("2 j");
    assert_eq!(head(&editor, &mut cx).block, 2);
    cx.simulate_keystrokes("y y p");
    assert_eq!(
        source(&editor, &mut cx),
        "one\n\ntwo\n\nthree\n\nthree\n\nfour"
    );
    cx.simulate_keystrokes("k 2 d d");
    assert_eq!(source(&editor, &mut cx), "one\n\ntwo\n\nfour");
    cx.simulate_keystrokes("u");
    assert_eq!(
        source(&editor, &mut cx),
        "one\n\ntwo\n\nthree\n\nthree\n\nfour"
    );
    cx.simulate_keystrokes("ctrl-r");
    assert_eq!(source(&editor, &mut cx), "one\n\ntwo\n\nfour");
}

#[gpui::test]
fn visual_yank_delete_and_paste(cx: &mut TestAppContext) {
    let (editor, mut cx) = open_vim("alpha beta", cx);
    cx.simulate_keystrokes("v e y");
    assert_eq!(mode(&editor, &mut cx), VimMode::Normal);
    cx.simulate_keystrokes("$ p");
    assert_eq!(source(&editor, &mut cx), "alpha betaalpha");
    cx.simulate_keystrokes("0 v e d");
    assert_eq!(source(&editor, &mut cx), "betaalpha");
    // Esc leaves visual without touching the text.
    cx.simulate_keystrokes("v l l escape");
    assert_eq!(mode(&editor, &mut cx), VimMode::Normal);
    assert_eq!(source(&editor, &mut cx), "betaalpha");
}

#[gpui::test]
fn open_line_and_goto(cx: &mut TestAppContext) {
    let (editor, mut cx) = open_vim("- first\n- second", cx);
    cx.simulate_keystrokes("o");
    assert_eq!(mode(&editor, &mut cx), VimMode::Insert);
    cx.simulate_input("middle");
    cx.simulate_keystrokes("escape");
    assert_eq!(source(&editor, &mut cx), "- first\n- middle\n- second");
    cx.simulate_keystrokes("shift-g");
    assert_eq!(head(&editor, &mut cx).block, 2);
    cx.simulate_keystrokes("g g");
    assert_eq!(head(&editor, &mut cx).block, 0);
}

#[gpui::test]
fn operator_motions(cx: &mut TestAppContext) {
    let (editor, mut cx) = open_vim("delete this word", cx);
    cx.simulate_keystrokes("d w");
    assert_eq!(source(&editor, &mut cx), "this word");
    cx.simulate_keystrokes("d $");
    assert_eq!(source(&editor, &mut cx), "");
}

#[gpui::test]
fn disabled_vim_types_normally(cx: &mut TestAppContext) {
    let (editor, mut cx) = open("hello", cx);
    cx.simulate_keystrokes("j");
    assert_eq!(source(&editor, &mut cx), "jhello");
}
