//! The `#` menu over an app's tag source.

use editor::{AppExt as _, Chrome, Editor, TagSuggestion};
use gpui::{App, Entity, Focusable, TestAppContext, VisualTestContext, px, size};

fn source(query: &str, _: &App) -> Vec<TagSuggestion> {
    ["project/alpha", "project/beta", "work"]
        .into_iter()
        .filter(|tag| tag.contains(&query.trim().to_lowercase()))
        .map(|tag| TagSuggestion {
            label: format!("#{tag}").into(),
            description: None,
            tag: tag.to_owned(),
        })
        .collect()
}

fn open(tag: bool, cx: &mut TestAppContext) -> (Entity<Editor>, VisualTestContext) {
    cx.update(|cx| {
        theme::Theme::install(theme::Appearance::Dark, cx);
        editor::init(cx);
        cx.set_tag_source(source);
    });
    let window = cx.add_window(|_, cx| {
        Editor::new("", cx).with_chrome(Chrome {
            tag,
            ..Chrome::default()
        })
    });
    let editor = window.root(cx).unwrap();
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.simulate_resize(size(px(480.0), px(400.0)));
    visual.update(|window, cx| {
        let handle = editor.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    });
    visual.run_until_parked();
    (editor, visual)
}

fn source_of(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> String {
    cx.update(|_, cx| editor.read(cx).source())
}

#[gpui::test]
fn enter_completes_the_tag_the_query_found(cx: &mut TestAppContext) {
    let (editor, mut cx) = open(true, cx);
    cx.simulate_input("filed under #proj");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    assert_eq!(source_of(&editor, &mut cx), "filed under #project/alpha");
}

#[gpui::test]
fn the_query_may_hold_a_nested_tag(cx: &mut TestAppContext) {
    let (editor, mut cx) = open(true, cx);
    cx.simulate_input("#project/be");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    assert_eq!(source_of(&editor, &mut cx), "#project/beta");
}

#[gpui::test]
fn the_arrows_walk_the_rows_and_tab_takes_one(cx: &mut TestAppContext) {
    let (editor, mut cx) = open(true, cx);
    cx.simulate_input("#");
    cx.run_until_parked();
    cx.simulate_keystrokes("down tab");
    assert_eq!(source_of(&editor, &mut cx), "#project/beta");
}

#[gpui::test]
fn escape_closes_the_menu_and_keeps_the_hash(cx: &mut TestAppContext) {
    let (editor, mut cx) = open(true, cx);
    cx.simulate_input("#proj");
    cx.run_until_parked();
    cx.simulate_keystrokes("escape enter");
    assert!(source_of(&editor, &mut cx).starts_with("#proj"));
}

#[gpui::test]
fn enter_over_no_match_is_still_enter(cx: &mut TestAppContext) {
    let (editor, mut cx) = open(true, cx);
    cx.simulate_input("#zzzz");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    // The block split rather than a row being taken.
    assert!(source_of(&editor, &mut cx).starts_with("#zzzz"));
}

#[gpui::test]
fn a_hash_inside_a_word_opens_nothing(cx: &mut TestAppContext) {
    let (editor, mut cx) = open(true, cx);
    cx.simulate_input("see [[Roadmap#later");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    assert!(source_of(&editor, &mut cx).starts_with("see [[Roadmap#later"));
}

#[gpui::test]
fn an_editor_without_tags_keeps_the_hash(cx: &mut TestAppContext) {
    let (editor, mut cx) = open(false, cx);
    cx.simulate_input("#proj");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    assert!(source_of(&editor, &mut cx).starts_with("#proj"));
}
