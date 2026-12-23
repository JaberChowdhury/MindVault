//! Setext headings: `Title\n====` is an H1, `Title\n----` an H2 —
//! read from a file, typed under a paragraph, and exported.

use markdown::{Block, BlockKind, Doc, Text, html, parse, serialize};

fn kinds(source: &str) -> Vec<BlockKind> {
    parse(source)
        .blocks
        .into_iter()
        .map(|block| markdown::Block::from(block).kind)
        .collect()
}

fn heading(level: u8, text: &str) -> BlockKind {
    BlockKind::Heading {
        level,
        text: Text::plain(text),
    }
}

#[test]
fn equals_underlines_an_h1_and_dashes_an_h2() {
    assert_eq!(kinds("Title\n===="), vec![heading(1, "Title")]);
    assert_eq!(kinds("Title\n----"), vec![heading(2, "Title")]);
    // Any number of the one character, trailing spaces allowed.
    assert_eq!(kinds("Title\n=  "), vec![heading(1, "Title")]);
    assert_eq!(kinds("Title\n-"), vec![heading(2, "Title")]);
}

#[test]
fn a_multi_line_paragraph_is_one_heading() {
    assert_eq!(
        kinds("Lecture 1:\nIntroduction to VLSI\n===="),
        vec![heading(1, "Lecture 1: Introduction to VLSI")]
    );
}

#[test]
fn a_blank_line_before_the_underline_makes_it_literal() {
    // `====` after a blank line is paragraph text; `----` is a rule.
    assert_eq!(
        kinds("Title\n\n===="),
        vec![
            BlockKind::Paragraph(Text::plain("Title")),
            BlockKind::Paragraph(Text::plain("====")),
        ]
    );
    assert_eq!(
        kinds("Title\n\n----"),
        vec![BlockKind::Paragraph(Text::plain("Title")), BlockKind::Rule,]
    );
    // And with nothing above at all.
    assert_eq!(
        kinds("===="),
        vec![BlockKind::Paragraph(Text::plain("===="))]
    );
    assert_eq!(kinds("----"), vec![BlockKind::Rule]);
}

#[test]
fn setext_wins_over_the_thematic_break_and_the_list() {
    // `---` could be a break, `-` a bullet: directly under a paragraph
    // CommonMark reads both as the H2 underline.
    assert_eq!(kinds("Title\n---\n\nBody")[0], heading(2, "Title"));
    // A mixed underline is neither.
    assert_eq!(
        kinds("Title\n=-="),
        vec![BlockKind::Paragraph(Text::plain("Title\n=-="))]
    );
}

#[test]
fn setext_exports_as_a_heading() {
    assert_eq!(
        html(&parse("Title\n====\n\nSub\n----")),
        "<h1 id=\"title\">Title</h1><h2 id=\"sub\">Sub</h2>"
    );
    // Serialized in the ATX spelling, which reads back the same.
    assert_eq!(serialize(&parse("Title\n====")), "# Title");
    assert_eq!(serialize(&parse("Title\n----")), "## Title");
}

/// The typed half: the underline is its own block under the paragraph,
/// which is the state the editor is in before Enter.
fn typed(source: &str) -> Doc {
    // Two paragraphs, as Enter between them leaves them. Built by hand:
    // parsing `Title\n\n----` would read the dashes as a rule, which is
    // the state before typing, not the one Enter converts from.
    let (above, underline) = source.split_once("\n\n").expect("two blocks");
    let kind = if let Some(level) = above
        .strip_prefix("# ")
        .map(|_| 1)
        .or_else(|| above.strip_prefix("## ").map(|_| 2))
    {
        heading(level, above.trim_start_matches('#').trim())
    } else if let Some(item) = above.strip_prefix("- ") {
        BlockKind::Bullet(Text::plain(item))
    } else {
        BlockKind::Paragraph(Text::plain(above))
    };
    Doc {
        blocks: vec![
            Block::new(kind).into(),
            Block::new(BlockKind::Paragraph(Text::plain(underline))).into(),
        ],
    }
}

#[test]
fn typing_the_underline_then_enter_makes_the_heading() {
    let mut doc = typed("Lecture 1\n\n====");
    assert_eq!(doc.setext_heading(1), Some(1));
    assert_eq!(serialize(&doc), "# Lecture 1");

    let mut doc = typed("Lecture 1\n\n----");
    assert_eq!(doc.setext_heading(1), Some(2));
    assert_eq!(serialize(&doc), "## Lecture 1");
}

#[test]
fn a_typed_underline_needs_its_paragraph_directly_above() {
    // Blank block between: the blank line CommonMark requires.
    let mut doc = parse("Title\n\n\n====");
    let last = doc.blocks.len() - 1;
    if doc.blocks.len() > 2 {
        assert_eq!(doc.setext_heading(last), None);
    }
    // Nothing above, a heading above, a list above: all literal.
    let mut doc = parse("====");
    assert_eq!(doc.setext_heading(0), None);
    let mut doc = typed("# Title\n\n====");
    assert_eq!(doc.setext_heading(1), None);
    let mut doc = typed("- item\n\n====");
    assert_eq!(doc.setext_heading(1), None);
    // Not an underline at all.
    let mut doc = typed("Title\n\n==-");
    assert_eq!(doc.setext_heading(1), None);
}

#[test]
fn a_typed_multi_line_paragraph_flattens_into_the_heading() {
    let mut doc = parse("Lecture 1:\nIntroduction\n\n====");
    assert_eq!(doc.setext_heading(1), Some(1));
    assert_eq!(serialize(&doc), "# Lecture 1: Introduction");
}
