//! Footnotes and reference-style links: carried as written, never dropped.
//!
//! The canonical cases must survive byte for byte — opening a note and
//! saving it untouched must not rewrite it. The rest must reach a fixed
//! point: parse, serialize, parse again, and nothing moves.

use markdown::*;

/// Markdown already in the form this serializer emits.
const CANONICAL: &[&str] = &[
    "Text with a note.[^1]\n\n[^1]: The footnote text.",
    "A.[^1] B.[^2]\n\n[^1]: one\n[^2]: two",
    "Text.[^a]\n\n[^a]: First para.\n\n    Second para indented.",
    "T.[^a]\n\n[^a]: Intro\n\n    - one\n    - two",
    "T.[^a]\n\n[^a]: Intro\n\n    ```rust\n    fn x() {}\n    ```",
    "T.[^a]\n\n[^a]:",
    "Text.\n\n[^orphan]: Defined but never referenced.",
    "- item[^1]\n\n[^1]: note",
    "A.[^1]\n\n[^1]: see also[^2]\n[^2]: other",
    "See [the docs][docs] now.\n\n[docs]: https://example.com \"Title\"",
    "See [docs][] now.\n\n[docs]: https://example.com",
    "See [docs] now.\n\n[docs]: https://example.com",
    "![alt][img]\n\n[img]: /pic.png",
    "See ![alt][img] inline.\n\n[img]: /pic.png \"Cap\"",
    "Hello.\n\n[unused]: https://example.com",
    "[a]: https://a.com\n[b]: https://b.com\n\n[a] and [b].",
    "[x](https://e.com \"T\")",
    "![alt](/pic.png \"Cap\")",
    "See [x][My Label].\n\n[My Label]: /url",
    "| a     |\n| ----- |\n| x[^1] |\n\n[^1]: note",
    "| a      |\n| ------ |\n| [x][a] |\n\n[a]: /url",
];

#[test]
fn canonical_footnotes_and_references_survive_byte_for_byte() {
    for source in CANONICAL {
        assert_eq!(
            serialize(&parse(source)),
            *source,
            "round trip rewrote {source:?}"
        );
    }
}

/// Inputs the serializer normalizes once, then holds.
const FIXED_POINT: &[&str] = &[
    // A definition in a quote or a list stands where it was written.
    "> quoted [a]\n>\n> [a]: /url\n\nAfter.",
    "- item\n\n    [^1]: note\n\nText.[^1]",
    "> quoted\n>\n> [^1]: note\n\nText.[^1]",
    // A definition before the paragraph it shares a block with.
    "[a]: /url\nText [a] here.",
    // Angle destination and single-quoted title spell one way out.
    "[a]\n\n[a]: </my url> 'T'",
    // The title on the next line joins its definition.
    "[a]\n\n[a]: /url\n  \"Title on next line\"",
    // Case differs between use and definition; both spellings stay.
    "[x][MY LABEL]\n\n[My Label]: /url",
    // An undefined reference is literal text, escaped so it stays literal.
    "See [missing][nope] and [gone].",
    "Text.[^9] end.",
    // Formatted link text in a full reference.
    "See [*foo*][f].\n\n[f]: /f",
    // Empty link text.
    "[][a] and ![ ][a]\n\n[a]: /url",
    // A footnote whose first content is a list, a quote, a heading, a table.
    "A.[^1]\n\n[^1]:\n    - one\n    - two\n\nAfter.",
    "A.[^1]\n\n[^1]: intro\n\n    > quoted\n\nAfter.",
    "A.[^1]\n\n[^1]: intro\n\n    ## Head\n\nAfter.",
    "A.[^1]\n\n[^1]: intro\n\n    | a |\n    | - |\n    | 1 |\n\nAfter.",
    // Lazy continuation lines join the first paragraph.
    "A.[^1]\n\n[^1]: First line\n    continuation\n\n    Second.\n\nAfter.",
    // A reference link inside a footnote, defined after it.
    "A.[^1] [x][a]\n\n[^1]: note [y][a]\n\n[a]: /url",
    // Bold around a footnote reference.
    "Text **bold[^1]** end.\n\n[^1]: note",
    // Two references to one footnote, and one definition used twice.
    "A.[^1] B.[^1]\n\n[^1]: note",
    "[a] and [a] again.\n\n[a]: /url",
    // A shortcut image and a collapsed image.
    "![img]\n\n[img]: /p.png",
    "![img][]\n\n[img]: /p.png",
    // A definition between list items.
    "- one [a]\n\n[a]: /url\n\n- two",
    // An empty title on a definition.
    "[a]\n\n[a]: /url \"\"",
];

#[test]
fn footnotes_and_references_reach_a_fixed_point() {
    for source in FIXED_POINT {
        let once = parse(source);
        let written = serialize(&once);
        let twice = parse(&written);
        assert_eq!(
            once, twice,
            "fixed point moved for {source:?} -> {written:?}"
        );
        assert_eq!(
            serialize(&twice),
            written,
            "second write moved for {source:?}"
        );
    }
}

#[test]
fn a_footnote_reference_is_a_mark_and_its_definition_a_block() {
    let doc = parse("Text.[^1]\n\n[^1]: The note.");
    assert_eq!(doc.blocks.len(), 2);
    let BlockKind::Paragraph(text) = &doc.blocks[0].kind else {
        panic!("expected a paragraph, got {:?}", doc.blocks[0].kind);
    };
    assert_eq!(text.text, "Text.[^1]");
    assert_eq!(
        text.marks,
        vec![MarkSpan {
            range: 5..9,
            mark: Mark::FootnoteRef("1".into()),
        }]
    );
    assert_eq!(
        doc.blocks[1].kind,
        BlockKind::FootnoteDefinition {
            label: "1".into(),
            text: Text::plain("The note."),
        }
    );
    assert_eq!(doc.footnote_definition("1"), Some(1));
    assert_eq!(doc.footnote_references(), vec![("1".to_string(), 0)]);
}

#[test]
fn a_multi_paragraph_footnote_nests_its_continuation() {
    let doc = parse("Text.[^a]\n\n[^a]: First.\n\n    Second.\n\nAfter.");
    let kinds: Vec<(u8, &BlockKind)> = doc
        .blocks
        .iter()
        .map(|block| (block.indent, &block.kind))
        .collect();
    assert_eq!(kinds.len(), 4);
    assert!(matches!(kinds[1].1, BlockKind::FootnoteDefinition { .. }));
    assert_eq!(kinds[1].0, 0);
    assert_eq!(kinds[2], (1, &BlockKind::Paragraph(Text::plain("Second."))));
    assert_eq!(kinds[3].0, 0);
    // The continuation travels with its definition.
    assert_eq!(doc.subtree(1), 1..3);
}

#[test]
fn a_reference_link_keeps_its_label_style_and_definition() {
    let doc = parse("See [the docs][docs] and [docs][] and [docs].\n\n[docs]: /url \"T\"");
    let BlockKind::Paragraph(text) = &doc.blocks[0].kind else {
        panic!("expected a paragraph");
    };
    let styles: Vec<RefStyle> = text
        .marks
        .iter()
        .filter_map(|span| match &span.mark {
            Mark::Link(target) => target.reference.as_ref().map(|r| r.style),
            _ => None,
        })
        .collect();
    assert_eq!(
        styles,
        vec![RefStyle::Full, RefStyle::Collapsed, RefStyle::Shortcut]
    );
    assert_eq!(
        doc.blocks[1].kind,
        BlockKind::LinkDefinition {
            label: "docs".into(),
            url: "/url".into(),
            title: Some("T".into()),
        }
    );
    assert_eq!(doc.link_definition("DOCS"), Some(1));
}

#[test]
fn renaming_a_collapsed_link_writes_it_in_full() {
    // The text was the label; an edit that renames it must keep the target.
    let mut doc = parse("[docs][]\n\n[docs]: /url");
    let BlockKind::Paragraph(text) = &mut doc.blocks[0].kind else {
        panic!("expected a paragraph");
    };
    text.text = "guides".into();
    text.marks[0].range = 0..6;
    assert_eq!(serialize(&doc), "[guides][docs]\n\n[docs]: /url");
}

#[test]
fn enter_in_a_footnote_continues_it_and_peel_leaves_it() {
    let mut doc = parse("Text.[^1]\n\n[^1]: The note.");
    let tail = doc.split(1, "The note.".len());
    assert_eq!(tail, 2);
    assert_eq!(doc.blocks[2].indent, 1);
    doc.blocks[2].kind = BlockKind::Paragraph(Text::plain("More."));
    assert_eq!(serialize(&doc), "Text.[^1]\n\n[^1]: The note.\n\n    More.");
    // Backspace at the start of the definition unwraps it to prose.
    assert!(doc.peel(1));
    assert!(matches!(doc.blocks[1].kind, BlockKind::Paragraph(_)));
}

#[test]
fn editing_around_a_footnote_reference_keeps_it_whole() {
    let mut doc = parse("Text.[^1] end.\n\n[^1]: note");
    // Typing after the reference is prose, not part of its spelling.
    doc.replace(
        Selection::at(Cursor::new(0, Part::Body, 9)),
        Text::plain("!"),
    );
    assert_eq!(serialize(&doc), "Text.[^1]! end.\n\n[^1]: note");
}

#[test]
fn a_footnote_reference_clicks_to_its_definition() {
    assert_eq!(footnote_url("1"), "footnote:1");
    assert_eq!(footnote_label("footnote:1").as_deref(), Some("1"));
    assert_eq!(footnote_label("https://example.com"), None);
    let label = "a b/c";
    assert_eq!(footnote_label(&footnote_url(label)).as_deref(), Some(label));
}

#[test]
fn synced_edits_keep_definitions_they_did_not_touch() {
    use std::rc::Rc;
    let source =
        "See [docs][d] and a note.[^1]\n\n[d]: /url \"T\"\n\n[^1]: The note.\n\n    More note.";
    let mut synced = Synced::new(source, &Marks::default());
    assert_eq!(synced.text(), source);
    // Edit the first paragraph only; the definitions' bytes stand.
    let mut doc = (**synced.doc()).clone();
    doc.replace(
        Selection::at(Cursor::new(0, Part::Body, 0)),
        Text::plain("Look: "),
    );
    synced.set_doc(Rc::new(doc));
    assert_eq!(
        synced.text(),
        "Look: See [docs][d] and a note.[^1]\n\n[d]: /url \"T\"\n\n[^1]: The note.\n\n    More note."
    );
    // And the footnote body is editable in place.
    let mut doc = (**synced.doc()).clone();
    let definition = doc.footnote_definition("1").expect("definition");
    doc.replace(
        Selection::at(Cursor::new(definition, Part::Body, 0)),
        Text::plain("Edited: "),
    );
    synced.set_doc(Rc::new(doc));
    assert!(
        synced.text().contains("[^1]: Edited: The note."),
        "text was {:?}",
        synced.text()
    );
    assert!(synced.text().contains("[d]: /url \"T\""));
}

#[test]
fn typing_a_footnote_definition_prefix_turns_the_block() {
    assert_eq!(
        markdown::edit::shortcut("[^1]: note"),
        Some((markdown::Shortcut::FootnoteDefinition("1".into()), 6))
    );
    assert_eq!(markdown::edit::shortcut("[^a b]: note"), None);
    assert_eq!(markdown::edit::shortcut("[^1] note"), None);
    let mut doc = parse("placeholder");
    doc.blocks[0].kind = BlockKind::Paragraph(Text::plain("note"));
    doc.apply(0, markdown::Shortcut::FootnoteDefinition("1".into()));
    assert_eq!(serialize(&doc), "[^1]: note");
}

#[test]
fn typing_a_footnote_reference_marks_it_where_it_stands() {
    assert_eq!(
        markdown::edit::footnote_rule("Text.[^1]", 9),
        Some((5..9, "1".to_string()))
    );
    assert_eq!(markdown::edit::footnote_rule("Text.[^1", 8), None);
    assert_eq!(markdown::edit::footnote_rule("[^a b]", 6), None);
}
