//! Wave 8: indent settings, auto-pairing and smart lists, driven
//! through gpui's harness the way `interaction.rs` drives the rest.

use editor::{Editor, IndentSettings, Mode};
use gpui::{Entity, Focusable, TestAppContext, VisualTestContext, WindowHandle, px, size};

fn open_with(
    source: &str,
    cx: &mut TestAppContext,
) -> (Entity<Editor>, WindowHandle<Editor>, VisualTestContext) {
    cx.update(|cx| {
        theme::Theme::install(theme::Appearance::Dark, cx);
        editor::init(cx);
    });
    let window = cx.add_window(|_, cx| Editor::new(source, cx));
    let editor = window.root(cx).unwrap();
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.simulate_resize(size(px(640.0), px(600.0)));
    visual.update(|window, cx| {
        let handle = editor.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    });
    visual.run_until_parked();
    (editor, window, visual)
}

fn source(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> String {
    cx.update(|_, cx| editor.read(cx).source())
}

/// Type one character at a time, as a keyboard delivers them —
/// auto-pairing answers keystrokes, not pastes.
fn type_chars(cx: &mut VisualTestContext, text: &str) {
    for c in text.chars() {
        cx.simulate_input(&c.to_string());
    }
}

fn set_settings(editor: &Entity<Editor>, cx: &mut VisualTestContext, settings: IndentSettings) {
    cx.update(|_, cx| {
        editor.update(cx, |editor, cx| editor.set_indent_settings(settings, cx));
    });
}

#[gpui::test]
fn typing_bold_pairs_and_collapses(cx: &mut TestAppContext) {
    let (editor, _window, mut cx) = open_with("", cx);
    type_chars(&mut cx, "**bold**");
    assert_eq!(source(&editor, &mut cx), "**bold**");
    type_chars(&mut cx, " and *it*");
    assert_eq!(source(&editor, &mut cx), "**bold** and _it_");
}

#[gpui::test]
fn typing_highlight_pairs_and_collapses(cx: &mut TestAppContext) {
    cx.update(|cx| {
        <gpui::App as markdown::AppExt>::set_marks(
            cx,
            markdown::Marks::new().with(editor::HIGHLIGHT_MARK, "=="),
        );
    });
    let (editor, _window, mut cx) = open_with("", cx);
    type_chars(&mut cx, "==lit==");
    assert_eq!(source(&editor, &mut cx), "==lit==");
}

#[gpui::test]
fn brackets_pair_type_over_and_backspace_takes_both(cx: &mut TestAppContext) {
    let (editor, _window, mut cx) = open_with("", cx);
    type_chars(&mut cx, "(x)");
    assert_eq!(source(&editor, &mut cx), "(x)");
    type_chars(&mut cx, " [");
    // Literal brackets are escaped on the way out; the pair is there.
    assert_eq!(source(&editor, &mut cx), "(x) \\[\\]");
    cx.simulate_keystrokes("backspace");
    // Both halves gone; the trailing space is not written out.
    assert_eq!(source(&editor, &mut cx), "(x)");
}

#[gpui::test]
fn selection_wraps_and_double_wrap_is_bold(cx: &mut TestAppContext) {
    let (editor, _window, mut cx) = open_with("word", cx);
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    });
    type_chars(&mut cx, "*");
    assert_eq!(source(&editor, &mut cx), "_word_");
    type_chars(&mut cx, "*");
    assert_eq!(source(&editor, &mut cx), "**word**");
}

#[gpui::test]
fn auto_pair_off_types_literally(cx: &mut TestAppContext) {
    let (editor, _window, mut cx) = open_with("", cx);
    set_settings(
        &editor,
        &mut cx,
        IndentSettings {
            auto_pair: false,
            ..IndentSettings::default()
        },
    );
    type_chars(&mut cx, "(x");
    assert_eq!(source(&editor, &mut cx), "(x");
}

#[gpui::test]
fn wikilink_brackets_pair_without_leaving_closers(cx: &mut TestAppContext) {
    let (editor, _window, mut cx) = open_with("", cx);
    type_chars(&mut cx, "[[Note]]");
    // No wikilink source installed here, so the brackets are
    // literal text, escaped — and exactly the two closers typed,
    // none left over from pairing.
    assert_eq!(source(&editor, &mut cx), "\\[\\[Note\\]\\]");
}

#[gpui::test]
fn enter_continues_and_renumbers_blocks(cx: &mut TestAppContext) {
    let (editor, _window, mut cx) = open_with("1. one\n2. two", cx);
    cx.simulate_keystrokes("end enter");
    type_chars(&mut cx, "mid");
    assert_eq!(source(&editor, &mut cx), "1. one\n2. mid\n3. two");
}

#[gpui::test]
fn enter_continues_a_task_unchecked(cx: &mut TestAppContext) {
    let (editor, _window, mut cx) = open_with("- [x] done", cx);
    cx.simulate_keystrokes("end enter");
    type_chars(&mut cx, "next");
    assert_eq!(source(&editor, &mut cx), "- [x] done\n- [ ] next");
}

#[gpui::test]
fn source_enter_is_a_smart_list_enter(cx: &mut TestAppContext) {
    let (editor, _window, mut cx) = open_with("1. one\n2. two", cx);
    cx.update(|_, cx| {
        editor.update(cx, |editor, cx| editor.set_mode(Mode::Source, cx));
    });
    cx.simulate_keystrokes("home end enter");
    type_chars(&mut cx, "mid");
    assert_eq!(source(&editor, &mut cx), "1. one\n2. mid\n3. two");
}

#[gpui::test]
fn source_tab_uses_the_indent_settings(cx: &mut TestAppContext) {
    let (editor, _window, mut cx) = open_with("words", cx);
    cx.update(|_, cx| {
        editor.update(cx, |editor, cx| editor.set_mode(Mode::Source, cx));
    });
    set_settings(
        &editor,
        &mut cx,
        IndentSettings {
            use_tabs: false,
            tab_width: 2,
            ..IndentSettings::default()
        },
    );
    cx.simulate_keystrokes("end tab");
    assert_eq!(source(&editor, &mut cx), "words  ");
    set_settings(
        &editor,
        &mut cx,
        IndentSettings {
            use_tabs: true,
            ..IndentSettings::default()
        },
    );
    cx.simulate_keystrokes("tab");
    assert_eq!(source(&editor, &mut cx), "words  \t");
}

#[gpui::test]
fn source_tab_indents_a_list_item_and_shift_tab_returns(cx: &mut TestAppContext) {
    let (editor, _window, mut cx) = open_with("- one\n- two", cx);
    cx.update(|_, cx| {
        editor.update(cx, |editor, cx| editor.set_mode(Mode::Source, cx));
    });
    set_settings(
        &editor,
        &mut cx,
        IndentSettings {
            use_tabs: false,
            tab_width: 2,
            ..IndentSettings::default()
        },
    );
    cx.simulate_keystrokes("down end tab");
    assert_eq!(source(&editor, &mut cx), "- one\n  - two");
    cx.simulate_keystrokes("shift-tab");
    assert_eq!(source(&editor, &mut cx), "- one\n- two");
}

#[gpui::test]
fn strict_line_breaks_reread_the_open_note(cx: &mut TestAppContext) {
    let (editor, _window, mut cx) = open_with("one\ntwo", cx);
    set_settings(
        &editor,
        &mut cx,
        IndentSettings {
            strict_line_breaks: true,
            ..IndentSettings::default()
        },
    );
    // The blocks flow together; the markdown on disk is untouched
    // until an edit rewrites the block.
    let text = cx.update(|_, cx| {
        editor.read(cx).doc().blocks[0]
            .text_at(markdown::Part::Body)
            .unwrap()
            .text
            .clone()
    });
    assert_eq!(text, "one two");
}

#[gpui::test]
fn callout_marker_typed_under_pairing_promotes_whole(cx: &mut TestAppContext) {
    let (editor, _window, mut cx) = open_with("", cx);
    cx.simulate_input("> ");
    type_chars(&mut cx, "[!NOTE]");
    cx.simulate_keystrokes("shift-enter");
    cx.simulate_input("body");
    assert_eq!(source(&editor, &mut cx), "> [!NOTE]\n> body");
}
