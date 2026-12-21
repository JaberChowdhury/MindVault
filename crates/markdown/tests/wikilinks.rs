//! Wikilinks: `[[note]]`, `[[note|alias]]`, `[[note#heading]]`,
//! `[[note#^block]]` and `![[note]]` parse as links over their display
//! text and serialize back to the spelling they came in as.

use markdown::{BlockKind, Mark, Text, Wikilink, parse, serialize};

/// The first block's text, for a one-paragraph document.
fn paragraph(source: &str) -> Text {
    match &parse(source).blocks[0].kind {
        BlockKind::Paragraph(text) => text.clone(),
        other => panic!("expected a paragraph, got {other:?}"),
    }
}

fn wikilinks(text: &Text) -> Vec<(std::ops::Range<usize>, Wikilink)> {
    text.marks
        .iter()
        .filter_map(|span| match &span.mark {
            Mark::Wikilink(link) => Some((span.range.clone(), link.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn a_wikilink_is_a_link_over_its_destination() {
    let text = paragraph("see [[Roadmap]] now");
    assert_eq!(text.text, "see Roadmap now");
    let links = wikilinks(&text);
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].0, 4..11);
    assert_eq!(links[0].1, Wikilink::new("Roadmap"));
    assert_eq!(links[0].1.note(), "Roadmap");
    assert_eq!(links[0].1.heading(), None);
}

#[test]
fn an_alias_is_what_shows() {
    let text = paragraph("see [[Roadmap|the plan]] now");
    assert_eq!(text.text, "see the plan now");
    let links = wikilinks(&text);
    assert_eq!(links[0].1.destination, "Roadmap");
    assert!(links[0].1.piped);
    assert!(!links[0].1.embed);
}

#[test]
fn headings_and_blocks_split_off_the_note() {
    let heading = wikilinks(&paragraph("[[Roadmap#Next steps]]"))[0].1.clone();
    assert_eq!(heading.note(), "Roadmap");
    assert_eq!(heading.heading(), Some("Next steps"));
    assert_eq!(heading.block_id(), None);

    let block = wikilinks(&paragraph("[[Roadmap#^abc-1]]"))[0].1.clone();
    assert_eq!(block.note(), "Roadmap");
    assert_eq!(block.heading(), None);
    assert_eq!(block.block_id(), Some("abc-1"));

    let bare_block = wikilinks(&paragraph("[[Roadmap^abc]]"))[0].1.clone();
    assert_eq!(bare_block.note(), "Roadmap");
    assert_eq!(bare_block.block_id(), Some("abc"));

    let same_note = wikilinks(&paragraph("[[#Next steps]]"))[0].1.clone();
    assert_eq!(same_note.note(), "");
    assert_eq!(same_note.heading(), Some("Next steps"));

    let nested = wikilinks(&paragraph("[[Roadmap#Parent#Child]]"))[0]
        .1
        .clone();
    assert_eq!(nested.heading(), Some("Child"));
}

#[test]
fn an_embed_is_a_wikilink_not_a_picture() {
    let text = paragraph("![[Roadmap]] and ![[pic.png|480]]");
    let links = wikilinks(&text);
    assert_eq!(links.len(), 2);
    assert!(links.iter().all(|(_, link)| link.embed));
    assert_eq!(links[1].1.destination, "pic.png");
    assert_eq!(&text.text[links[1].0.clone()], "480");
}

#[test]
fn round_trip_preserves_the_spelling() {
    for source in [
        "see [[Roadmap]] now",
        "see [[folder/Roadmap]] now",
        "see [[Roadmap|the plan]] now",
        // An alias that repeats the destination keeps its pipe.
        "[[Roadmap|Roadmap]]",
        "[[Roadmap#Next steps]]",
        "[[Roadmap#Next steps|what is next]]",
        "[[Roadmap#^abc-1]]",
        "[[Roadmap^abc]]",
        "[[#Next steps]]",
        "![[Roadmap]]",
        "![[pic.png|480]]",
        "[[Roadmap|]]",
        "[[Roadmap]] and [[Roadmap]] again",
        "**[[Roadmap]]**",
        "[[Roadmap|a **bold** alias]]",
        "- [[Roadmap]]\n- [[Notes|n]]",
        "# [[Roadmap]]",
        "> [[Roadmap|quoted]]",
    ] {
        assert_eq!(serialize(&parse(source)), source, "{source:?}");
        // And the document itself is a fixed point, not just the string.
        let doc = parse(source);
        assert_eq!(parse(&serialize(&doc)), doc, "{source:?}");
    }
}

#[test]
fn a_table_cell_escapes_the_alias_pipe() {
    let source = "| a                 | b         |\n| ----------------- | --------- |\n| [[Roadmap\\|plan]] | [[Notes]] |";
    let doc = parse(source);
    assert_eq!(serialize(&doc), source);
    assert_eq!(parse(&serialize(&doc)), doc);
    let BlockKind::Table { rows, .. } = &doc.blocks[0].kind else {
        panic!("expected a table");
    };
    let links = wikilinks(&rows[0][0]);
    assert_eq!(links[0].1.destination, "Roadmap");
    assert_eq!(rows[0][0].text, "plan");
}

#[test]
fn what_is_not_a_wikilink_stays_text() {
    for source in [
        // Unclosed.
        "see [[Roadmap now",
        // Escaped brackets are literal.
        "see \\[[Roadmap]] now",
        // Empty, and an alias with no note.
        "[[]] and [[|alias]]",
        // A code span holds its brackets.
        "`[[Roadmap]]`",
    ] {
        let text = paragraph(source);
        assert!(wikilinks(&text).is_empty(), "{source:?} linked: {text:?}");
    }
    // The code span and the escape keep their text through a save.
    assert_eq!(serialize(&parse("`[[Roadmap]]`")), "`[[Roadmap]]`");
}

#[test]
fn an_unclosed_wikilink_stays_as_typed() {
    // A dismissed or unmatched `[[` query is plain text, and plain text is
    // what the file keeps — no `\[\[road` for the next reader to wonder at.
    for source in ["[[road", "see [[Roadmap now", "[[road and [[zzzz"] {
        assert_eq!(serialize(&parse(source)), source, "{source:?}");
        let doc = parse(source);
        assert_eq!(parse(&serialize(&doc)), doc, "{source:?}");
    }
    // Closed brackets in plain text would re-parse as a link nobody made,
    // so those keep their escapes.
    let source = "see \\[\\[Roadmap]] now";
    assert_eq!(serialize(&parse(source)), "see \\[\\[Roadmap\\]\\] now");
}

#[test]
fn a_fence_holds_its_wikilinks_literally() {
    let source = "```\n[[Roadmap]]\n```";
    let doc = parse(source);
    assert!(matches!(doc.blocks[0].kind, BlockKind::Code { .. }));
    assert_eq!(serialize(&doc), source);
}

#[test]
fn editing_the_display_text_makes_an_alias() {
    let mut text = paragraph("see [[Roadmap]] now");
    // Type inside the link: the target stands, the display becomes an alias.
    text.insert(11, "s");
    let doc = markdown::Doc {
        blocks: vec![markdown::Block::new(BlockKind::Paragraph(text))],
    };
    assert_eq!(serialize(&doc), "see [[Roadmap|Roadmaps]] now");
}

#[test]
fn typing_after_a_wikilink_is_prose_after_it() {
    let mut text = paragraph("see [[Roadmap]]");
    text.insert(text.text.len(), "!");
    let doc = markdown::Doc {
        blocks: vec![markdown::Block::new(BlockKind::Paragraph(text))],
    };
    assert_eq!(serialize(&doc), "see [[Roadmap]]!");
}

#[test]
fn the_click_url_round_trips_the_destination() {
    for destination in ["Roadmap", "folder/My Note#Next steps", "Note#^a/b", "Café"] {
        let link = Wikilink::new(destination);
        assert_eq!(Wikilink::from_url(&link.to_url()), Some(link));
    }
    let embed = Wikilink {
        embed: true,
        ..Wikilink::new("pic.png")
    };
    assert_eq!(Wikilink::from_url(&embed.to_url()), Some(embed));
    assert_eq!(Wikilink::from_url("https://example.com"), None);
}

#[test]
fn html_links_a_wikilink_by_its_destination() {
    let html = markdown::html(&parse("see [[My Note|the plan]]"));
    assert!(
        html.contains("<a class=\"md-wikilink\" href=\"My%20Note\">the plan</a>"),
        "{html}"
    );
}
