//! Spellcheck rows in the text menu, driven through a real window:
//! the app washes a misspelling, a right press on it offers the
//! installed source's suggestions, and choosing one replaces the
//! word — the whole path a unit test of the menu arithmetic cannot
//! see.

use std::sync::Mutex;

use editor::{AppExt as _, Editor};
use gpui::{Entity, Focusable, TestAppContext, VisualTestContext, px, size};
use markdown::{Annotation, Cursor, Part, Selection};

const SOURCE: &str = "teh cat sat";

static IGNORED: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn suggestions(word: &str, _: &gpui::App) -> Vec<String> {
    match word {
        "teh" => vec!["the".to_string(), "ten".to_string()],
        _ => Vec::new(),
    }
}

fn ignore(word: &str, _: &mut gpui::App) {
    IGNORED.lock().expect("ignored lock").push(word.to_string());
}

fn open(cx: &mut TestAppContext, install: bool) -> (Entity<Editor>, VisualTestContext) {
    cx.update(|cx| {
        theme::Theme::install(theme::Appearance::Dark, cx);
        editor::init(cx);
        if install {
            cx.set_spellcheck_source(Some(suggestions), Some(ignore));
        }
    });
    let window = cx.add_window(|_, cx| Editor::new(SOURCE, cx));
    let editor = window.root(cx).unwrap();
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.simulate_resize(size(px(360.0), px(600.0)));
    visual.update(|window, cx| {
        let handle = editor.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        editor.update(cx, |editor, cx| {
            editor.set_washes(
                vec![(
                    Selection::new(Cursor::new(0, Part::Body, 0), Cursor::new(0, Part::Body, 3)),
                    Annotation::Misspelled,
                )],
                cx,
            );
        });
    });
    visual.run_until_parked();
    (editor, visual)
}

/// Right-press in the middle of "teh".
fn right_press_word(editor: &Entity<Editor>, cx: &mut VisualTestContext) {
    let (point, line_height) = cx.update(|_, cx| {
        editor
            .read(cx)
            .layouts()
            .position(
                Cursor::new(0, Part::Body, 1),
                markdown::Affinity::Downstream,
            )
            .expect("the word painted")
    });
    let at = point + gpui::point(px(1.0), line_height / 2.0);
    cx.simulate_mouse_down(at, gpui::MouseButton::Right, gpui::Modifiers::default());
    cx.simulate_mouse_up(at, gpui::MouseButton::Right, gpui::Modifiers::default());
    cx.run_until_parked();
}

fn click_row(cx: &mut VisualTestContext, label: &str) {
    // `debug_bounds` wants a `'static` selector.
    let selector: &'static str =
        Box::leak(format!("{}/{label}", editor::TEXT_MENU).into_boxed_str());
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("menu row {label:?} painted"));
    cx.simulate_click(bounds.center(), gpui::Modifiers::default());
    cx.run_until_parked();
}

fn source(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> String {
    cx.update(|_, cx| editor.read(cx).document().read(cx).source())
}

#[gpui::test]
fn right_press_on_a_misspelling_offers_suggestions_and_replaces(cx: &mut TestAppContext) {
    let (editor, mut cx) = open(cx, true);
    right_press_word(&editor, &mut cx);
    assert!(cx.debug_bounds(editor::TEXT_MENU).is_some(), "menu opened");
    assert!(cx.debug_bounds("text-menu/the").is_some(), "suggestion row");
    assert!(
        cx.debug_bounds("text-menu/Ignore \u{201c}teh\u{201d}")
            .is_some(),
        "ignore row"
    );
    assert!(
        cx.debug_bounds("text-menu/Copy").is_some(),
        "edit rows remain"
    );

    click_row(&mut cx, "the");
    assert_eq!(source(&editor, &mut cx), "the cat sat");
    // The popup plays an exit animation; let it finish.
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    assert!(cx.debug_bounds(editor::TEXT_MENU).is_none(), "menu closed");
}

#[gpui::test]
fn ignore_hands_the_word_to_the_app(cx: &mut TestAppContext) {
    IGNORED.lock().expect("ignored lock").clear();
    let (editor, mut cx) = open(cx, true);
    right_press_word(&editor, &mut cx);
    click_row(&mut cx, "Ignore \u{201c}teh\u{201d}");
    assert_eq!(
        IGNORED.lock().expect("ignored lock").as_slice(),
        ["teh".to_string()]
    );
    assert_eq!(source(&editor, &mut cx), SOURCE, "the text is untouched");
}

#[gpui::test]
fn without_a_source_the_text_menu_is_the_plain_edit_menu(cx: &mut TestAppContext) {
    let (editor, mut cx) = open(cx, false);
    right_press_word(&editor, &mut cx);
    assert!(cx.debug_bounds(editor::TEXT_MENU).is_some(), "menu opened");
    assert!(cx.debug_bounds("text-menu/the").is_none(), "no suggestions");
    assert!(cx.debug_bounds("text-menu/Copy").is_some(), "edit rows");
}

/// The same path in live preview: washes are source offsets in the
/// text buffer, the squiggle paints under the shown word, and the
/// suggestions menu replaces the word in the source.
#[gpui::test]
fn live_preview_misspelling_offers_suggestions_and_replaces(cx: &mut TestAppContext) {
    let (editor, mut cx) = open(cx, true);
    cx.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_mode(editor::Mode::LivePreview, cx);
            editor.set_washes(
                vec![(
                    Selection::new(Cursor::new(0, Part::Code, 0), Cursor::new(0, Part::Code, 3)),
                    Annotation::Misspelled,
                )],
                cx,
            );
        })
    });
    cx.run_until_parked();
    let (point, line_height) = cx.update(|_, cx| {
        editor
            .read(cx)
            .layouts()
            .position(
                Cursor::new(0, Part::Code, 1),
                markdown::Affinity::Downstream,
            )
            .expect("the word painted in live preview")
    });
    let at = point + gpui::point(px(1.0), line_height / 2.0);
    cx.simulate_mouse_down(at, gpui::MouseButton::Right, gpui::Modifiers::default());
    cx.simulate_mouse_up(at, gpui::MouseButton::Right, gpui::Modifiers::default());
    cx.run_until_parked();
    assert!(cx.debug_bounds("text-menu/the").is_some(), "suggestion row");
    click_row(&mut cx, "the");
    assert_eq!(source(&editor, &mut cx), "the cat sat");
}
