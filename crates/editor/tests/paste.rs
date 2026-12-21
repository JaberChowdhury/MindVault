use std::path::{Path, PathBuf};

use editor::{AppExt as _, Editor, ImageStore, Mode, PasteContent, Source};
use gpui::{
    App, AppContext as _, ClipboardEntry, ClipboardItem, ClipboardString, Entity, EntityId,
    ExternalPaths, Focusable, Global, TestAppContext, VisualTestContext,
};
use markdown::{BlockKind, Cursor, Part, Selection};

#[cfg(target_os = "macos")]
const PRIMARY: &str = "cmd";
#[cfg(not(target_os = "macos"))]
const PRIMARY: &str = "ctrl";

fn open(source: &str, mode: Mode, cx: &mut TestAppContext) -> (Entity<Editor>, VisualTestContext) {
    cx.update(|cx| {
        theme::Theme::install(theme::Appearance::Dark, cx);
        editor::init(cx);
    });
    let window = cx.add_window(|_, cx| {
        let document = cx.new(|cx| editor::Document::new(source, cx).with_mode(mode));
        Editor::for_document(document, cx).with_base("/notes")
    });
    let editor = window.root(cx).unwrap();
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.update(|window, cx| window.focus(&editor.read(cx).focus_handle(cx), cx));
    visual.run_until_parked();
    (editor, visual)
}

fn paste(item: ClipboardItem, cx: &mut VisualTestContext) {
    cx.update(|_, cx| cx.write_to_clipboard(item));
    cx.simulate_keystrokes(&format!("{PRIMARY}-v"));
}

fn source(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> String {
    cx.update(|_, cx| editor.read(cx).source())
}

struct Destination {
    editor: EntityId,
    mode: Mode,
    in_fence: bool,
    calls: usize,
}
impl Global for Destination {}

#[gpui::test]
fn handler_receives_the_destination_and_literal_paste_is_one_edit(cx: &mut TestAppContext) {
    for (original, mode, in_fence) in [
        ("old", Mode::Blocks, false),
        ("```\nold\n```", Mode::Blocks, true),
        ("old", Mode::Source, true),
    ] {
        let (editor, mut visual) = open(original, mode, cx);
        visual.update(|_, cx| {
            cx.set_global(Destination {
                editor: editor.entity_id(),
                mode,
                in_fence,
                calls: 0,
            });
            cx.set_paste_handler(|item, editor, destination, cx| {
                assert_eq!(item.text().as_deref(), Some("clipboard"));
                let expected = cx.global_mut::<Destination>();
                assert_eq!(editor.entity_id(), expected.editor);
                assert_eq!(destination.mode, expected.mode);
                assert_eq!(destination.in_fence, expected.in_fence);
                assert_eq!(destination.base, Some(Path::new("/notes")));
                expected.calls += 1;
                Some(PasteContent::Literal("**literal**".into()))
            });
            editor.update(cx, |editor, cx| {
                editor.select(Selection::all(editor.doc()), cx)
            });
        });
        paste(ClipboardItem::new_string("clipboard".into()), &mut visual);
        visual.update(|_, cx| {
            let editor = editor.read(cx);
            let part = if in_fence { Part::Code } else { Part::Body };
            let text = editor.doc().blocks[0].text_at(part).unwrap();
            assert_eq!(text.text, "**literal**");
            assert!(text.marks.is_empty());
            assert_eq!(cx.global::<Destination>().calls, 1);
        });
        visual.simulate_keystrokes(&format!("{PRIMARY}-z"));
        assert_eq!(source(&editor, &mut visual), original);
        visual.simulate_keystrokes(&format!("{PRIMARY}-shift-z"));
        assert!(source(&editor, &mut visual).contains("literal"));
    }
}

#[gpui::test]
fn markdown_response_uses_the_editors_dialect(cx: &mut TestAppContext) {
    let (editor, mut visual) = open("", Mode::Blocks, cx);
    visual.update(|_, cx| {
        // Set the dialect on a fresh editor before it reads the paste.
        editor.update(cx, |editor, cx| {
            let marks = markdown::Marks::new().with("highlight", "==");
            let document = cx.new(|cx| editor::Document::new("", cx).with_marks(marks));
            *editor = Editor::for_document(document, cx);
        });
        cx.set_paste_handler(|_, _, _, _| {
            Some(PasteContent::Markdown("# Title\n\n==marked==".into()))
        });
    });
    visual.update(|window, cx| window.focus(&editor.read(cx).focus_handle(cx), cx));
    paste(ClipboardItem::new_string("ignored".into()), &mut visual);
    visual.update(|_, cx| {
        let doc = editor.read(cx).doc();
        assert!(matches!(
            doc.blocks[0].kind,
            BlockKind::Heading { level: 1, .. }
        ));
        assert_eq!(doc.blocks[1].text_at(Part::Body).unwrap().marks.len(), 1);
    });
    assert_eq!(source(&editor, &mut visual), "# Title\n\n==marked==");
    visual.simulate_keystrokes(&format!("{PRIMARY}-z"));
    assert_eq!(source(&editor, &mut visual), "");
}

#[gpui::test]
fn markdown_response_stays_literal_in_source_and_fences(cx: &mut TestAppContext) {
    for (text, mode, expected) in [
        ("", Mode::Source, "# Heading"),
        ("```\n\n```", Mode::Blocks, "```\n# Heading\n```"),
    ] {
        let (editor, mut visual) = open(text, mode, cx);
        visual.update(|_, cx| {
            cx.set_paste_handler(|_, _, _, _| Some(PasteContent::Markdown("# Heading".into())))
        });
        paste(ClipboardItem::new_string("ignored".into()), &mut visual);
        assert_eq!(source(&editor, &mut visual), expected);
    }
}

struct Kept(usize);
impl Global for Kept {}

fn keep(source: Source, editor: &Entity<Editor>, base: Option<&Path>, cx: &App) -> Option<String> {
    assert_eq!(editor.entity_id(), cx.global::<Destination>().editor);
    assert_eq!(base, Some(Path::new("/notes")));
    assert!(matches!(source, Source::Bytes(_) | Source::File(_)));
    Some("assets/saved.png".into())
}

#[gpui::test]
fn handler_can_use_the_installed_store_during_the_editor_update(cx: &mut TestAppContext) {
    let (editor, mut visual) = open("", Mode::Source, cx);
    visual.update(|_, cx| {
        cx.set_global(Destination {
            editor: editor.entity_id(),
            mode: Mode::Source,
            in_fence: true,
            calls: 0,
        });
        cx.set_global(Kept(0));
        cx.set_image_store(ImageStore {
            keep,
            ..ImageStore::default()
        });
        cx.set_paste_handler(|item, editor, destination, cx| {
            let input = match &item.entries()[0] {
                ClipboardEntry::ExternalPaths(paths) => Source::File(&paths.paths()[0]),
                ClipboardEntry::Image(image) => Source::Bytes(image),
                _ => return None,
            };
            let store = cx.image_store();
            let url = (store.keep)(input, editor, destination.base, cx)?;
            cx.global_mut::<Kept>().0 += 1;
            Some(PasteContent::Literal(format!("![]({url})")))
        });
    });
    for entry in [
        ClipboardEntry::ExternalPaths(ExternalPaths(
            vec![PathBuf::from("/clipboard/a.png")].into(),
        )),
        ClipboardEntry::Image(gpui::Image::from_bytes(
            gpui::ImageFormat::Png,
            vec![1, 2, 3],
        )),
    ] {
        paste(
            ClipboardItem {
                entries: vec![entry],
            },
            &mut visual,
        );
    }
    assert_eq!(
        source(&editor, &mut visual),
        "![](assets/saved.png)![](assets/saved.png)"
    );
    assert_eq!(visual.update(|_, cx| cx.global::<Kept>().0), 2);
}

#[gpui::test]
fn declining_the_handler_preserves_media_priority_and_source_fallback(cx: &mut TestAppContext) {
    for (mode, expected) in [
        (Mode::Blocks, "![](/clipboard/a.png)"),
        (Mode::Source, "path text"),
    ] {
        let (editor, mut visual) = open("", mode, cx);
        visual.update(|_, cx| cx.set_paste_handler(|_, _, _, _| None));
        paste(
            ClipboardItem {
                entries: vec![
                    ClipboardEntry::ExternalPaths(ExternalPaths(
                        vec![PathBuf::from("/clipboard/a.png")].into(),
                    )),
                    ClipboardEntry::String(ClipboardString::new("path text".into())),
                ],
            },
            &mut visual,
        );
        assert_eq!(source(&editor, &mut visual), expected);
    }
}

fn select(editor: &Entity<Editor>, from: usize, to: usize, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor.select(
                Selection::new(
                    Cursor::new(0, Part::Body, from),
                    Cursor::new(0, Part::Body, to),
                ),
                cx,
            )
        })
    });
}

#[gpui::test]
fn a_url_pasted_over_a_selection_links_it(cx: &mut TestAppContext) {
    let (editor, mut visual) = open("click here now", Mode::Blocks, cx);
    select(&editor, 0, 10, &mut visual);
    paste(
        ClipboardItem::new_string("https://example.com".into()),
        &mut visual,
    );
    assert_eq!(
        source(&editor, &mut visual),
        "[click here](https://example.com) now"
    );
    // A second URL over the linked words replaces the target; it does
    // not unlink them, which is what a toggle would do.
    select(&editor, 0, 10, &mut visual);
    paste(
        ClipboardItem::new_string("https://example.org".into()),
        &mut visual,
    );
    assert_eq!(
        source(&editor, &mut visual),
        "[click here](https://example.org) now"
    );
}

#[gpui::test]
fn plain_markdown_pastes_as_blocks(cx: &mut TestAppContext) {
    let (editor, mut visual) = open("", Mode::Blocks, cx);
    paste(
        ClipboardItem::new_string("# Head\n\n- one\n- two".into()),
        &mut visual,
    );
    assert_eq!(source(&editor, &mut visual), "# Head\n\n- one\n- two");
}

#[gpui::test]
fn html_pastes_as_sanitized_markdown(cx: &mut TestAppContext) {
    let (editor, mut visual) = open("", Mode::Blocks, cx);
    paste(
        ClipboardItem::new_string(
            "<h2>Head</h2><p>A <strong>bold</strong> \
             <a href=\"https://example.com\" onclick=\"evil()\">link</a></p>\
             <script>alert(1)</script><ul><li>one</li></ul>"
                .into(),
        ),
        &mut visual,
    );
    assert_eq!(
        source(&editor, &mut visual),
        "## Head\n\nA **bold** [link](https://example.com)\n\n- one"
    );
    // In a fence the same fragment is code, and stays as written.
    let (editor, mut visual) = open("```\n\n```", Mode::Blocks, cx);
    paste(ClipboardItem::new_string("<p>hi</p>".into()), &mut visual);
    assert_eq!(source(&editor, &mut visual), "```\n<p>hi</p>\n```");
}

#[gpui::test]
fn paste_plain_takes_the_text_as_written(cx: &mut TestAppContext) {
    let (editor, mut visual) = open("click here now", Mode::Blocks, cx);
    // A URL over a selection does not link it.
    select(&editor, 0, 10, &mut visual);
    visual.update(|_, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string("https://example.com".into()))
    });
    visual.simulate_keystrokes(&format!("{PRIMARY}-shift-v"));
    assert_eq!(source(&editor, &mut visual), "https://example.com now");
    // Markdown and HTML are not interpreted either.
    let (editor, mut visual) = open("", Mode::Blocks, cx);
    visual.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("<p>**hi**</p>".into())));
    visual.simulate_keystrokes(&format!("{PRIMARY}-shift-v"));
    // The words land unmarked; the serializer escapes them so the file
    // reads back as the same literal text, not as markup.
    visual.update(|_, cx| {
        let text = editor.read(cx).doc().blocks[0].text_at(Part::Body).unwrap();
        assert_eq!(text.text, "<p>**hi**</p>");
        assert!(text.marks.is_empty());
    });
    assert_eq!(source(&editor, &mut visual), "\\<p>\\*\\*hi\\*\\*\\</p>");
}

#[gpui::test]
fn a_pasted_picture_is_stored_and_embedded(cx: &mut TestAppContext) {
    let (editor, mut visual) = open("", Mode::Blocks, cx);
    visual.update(|_, cx| {
        cx.set_image_store(ImageStore {
            keep: |source, _, _, _| match source {
                Source::Bytes(_) => Some("attachments/Pasted image 1.png".into()),
                Source::File(_) => None,
            },
            ..ImageStore::default()
        });
    });
    paste(
        ClipboardItem {
            entries: vec![
                ClipboardEntry::Image(gpui::Image::from_bytes(
                    gpui::ImageFormat::Png,
                    vec![1, 2, 3],
                )),
                ClipboardEntry::String(ClipboardString::new("screenshot.png".into())),
            ],
        },
        &mut visual,
    );
    assert_eq!(
        source(&editor, &mut visual),
        "![](<attachments/Pasted image 1.png>)"
    );
}
