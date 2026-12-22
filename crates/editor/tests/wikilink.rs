//! The `[[` menu over an app's wikilink source.

use editor::{AppExt as _, Chrome, Editor, WikilinkSuggestion};
use gpui::{App, Entity, Focusable, TestAppContext, VisualTestContext, px, size};

fn source(query: &str, _: &App) -> Vec<WikilinkSuggestion> {
    [
        ("Roadmap", "Roadmap", "Roadmap"),
        ("Release Notes", "Release Notes", "Release Notes"),
        ("Plan", "Roadmap", "Plan"),
    ]
    .into_iter()
    .filter(|(label, _, _)| label.to_lowercase().contains(&query.trim().to_lowercase()))
    .map(|(label, target, display)| WikilinkSuggestion {
        label: label.into(),
        description: None,
        target: target.to_owned(),
        display: display.to_owned(),
        markdown: false,
    })
    .collect()
}

fn open(wikilink: bool, cx: &mut TestAppContext) -> (Entity<Editor>, VisualTestContext) {
    cx.update(|cx| {
        theme::Theme::install(theme::Appearance::Dark, cx);
        editor::init(cx);
        cx.set_wikilink_source(source);
    });
    let window = cx.add_window(|_, cx| {
        Editor::new("", cx).with_chrome(Chrome {
            wikilink,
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
fn enter_links_the_note_the_query_found(cx: &mut TestAppContext) {
    let (editor, mut cx) = open(true, cx);
    cx.simulate_input("see [[road");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    assert_eq!(source_of(&editor, &mut cx), "see [[Roadmap]]");
}

#[gpui::test]
fn the_query_may_hold_spaces(cx: &mut TestAppContext) {
    let (editor, mut cx) = open(true, cx);
    cx.simulate_input("[[release no");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    assert_eq!(source_of(&editor, &mut cx), "[[Release Notes]]");
}

#[gpui::test]
fn the_arrows_walk_the_rows_and_tab_takes_one(cx: &mut TestAppContext) {
    let (editor, mut cx) = open(true, cx);
    cx.simulate_input("[[");
    cx.run_until_parked();
    cx.simulate_keystrokes("down tab");
    assert_eq!(source_of(&editor, &mut cx), "[[Release Notes]]");
}

#[gpui::test]
fn an_alias_row_writes_the_pipe_form(cx: &mut TestAppContext) {
    let (editor, mut cx) = open(true, cx);
    cx.simulate_input("[[plan");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    assert_eq!(source_of(&editor, &mut cx), "[[Roadmap|Plan]]");
}

#[gpui::test]
fn escape_closes_the_menu_and_keeps_the_brackets(cx: &mut TestAppContext) {
    let (editor, mut cx) = open(true, cx);
    cx.simulate_input("[[road");
    cx.run_until_parked();
    cx.simulate_keystrokes("escape enter");
    assert!(source_of(&editor, &mut cx).starts_with("[[road"));
}

#[gpui::test]
fn enter_over_no_match_is_still_enter(cx: &mut TestAppContext) {
    let (editor, mut cx) = open(true, cx);
    cx.simulate_input("[[zzzz");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    // The block split rather than a row being taken.
    assert!(source_of(&editor, &mut cx).starts_with("[[zzzz"));
}

#[gpui::test]
fn an_editor_without_wikilinks_keeps_the_brackets(cx: &mut TestAppContext) {
    let (editor, mut cx) = open(false, cx);
    cx.simulate_input("[[road");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    assert!(source_of(&editor, &mut cx).starts_with("[[road"));
}
