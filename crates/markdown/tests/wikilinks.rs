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
        blocks: vec![markdown::Block::new(BlockKind::Paragraph(text)).into()],
    };
    assert_eq!(serialize(&doc), "see [[Roadmap|Roadmaps]] now");
}

#[test]
fn typing_after_a_wikilink_is_prose_after_it() {
    let mut text = paragraph("see [[Roadmap]]");
    text.insert(text.text.len(), "!");
    let doc = markdown::Doc {
        blocks: vec![markdown::Block::new(BlockKind::Paragraph(text)).into()],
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

#[test]
fn embed_spellings_round_trip_exactly() {
    for source in [
        "![[Roadmap]]",
        "![[Roadmap#Next steps]]",
        "![[Roadmap#^abc-1]]",
        "![[Roadmap^abc]]",
        "![[#Next steps]]",
        "![[image.png]]",
        "![[image.png|480]]",
        "![[image.png|a caption]]",
        "![[report.pdf]]",
        "![[report.pdf#page=3]]",
        "before ![[Roadmap]] after",
        "- ![[Roadmap]]",
        "> ![[Roadmap#Next steps]]",
        "![[Roadmap|the plan]]",
    ] {
        assert_eq!(serialize(&parse(source)), source, "{source:?}");
        let doc = parse(source);
        assert_eq!(parse(&serialize(&doc)), doc, "{source:?}");
    }
    // An embed is distinct from a wikilink to the same target.
    let embed = wikilinks(&paragraph("![[Roadmap]]"))[0].1.clone();
    let link = wikilinks(&paragraph("[[Roadmap]]"))[0].1.clone();
    assert!(embed.embed);
    assert!(!link.embed);
    assert_eq!(embed.destination, link.destination);
}

#[test]
fn a_sole_embed_is_the_whole_block() {
    let text = paragraph("![[Roadmap#Next steps]]");
    let (link, display) = text.sole_embed().expect("a sole embed");
    assert_eq!(link.destination, "Roadmap#Next steps");
    assert_eq!(display, "Roadmap#Next steps");

    let text = paragraph("![[pic.png|480]]");
    let (link, display) = text.sole_embed().expect("a sole image embed");
    assert_eq!(link.note(), "pic.png");
    assert_eq!(display, "480");

    // Among words, formatted, or not an embed at all: a link, not a
    // transclusion.
    for source in [
        "see ![[Roadmap]] now",
        "![[Roadmap]] and ![[Notes]]",
        "**![[Roadmap]]**",
        "[[Roadmap]]",
        "plain text",
    ] {
        assert!(
            paragraph(source).sole_embed().is_none(),
            "{source:?} transcluded"
        );
    }
}

#[test]
fn heading_section_is_the_heading_and_what_follows_it() {
    let doc = parse(
        "# Title\n\nintro\n\n## Next steps\n\nfirst ^step-1\n\n### Detail\n\ndeep\n\n## Later\n\nlast",
    );
    let section = doc.heading_section("Next steps").expect("the section");
    assert_eq!(
        serialize(&section),
        "## Next steps\n\nfirst\n\n### Detail\n\ndeep"
    );
    // Matched as a wikilink matches: case-insensitively, or by slug.
    assert_eq!(doc.heading_section("next STEPS"), Some(section.clone()));
    assert_eq!(doc.heading_section("next-steps"), Some(section));
    assert_eq!(doc.heading_section("Missing"), None);
    // The last section runs to the end of the note.
    let later = doc.heading_section("Later").expect("the last section");
    assert_eq!(serialize(&later), "## Later\n\nlast");
}

#[test]
fn block_section_is_the_anchored_block() {
    let doc = parse("before\n\nthe anchored paragraph ^para-1\n\nafter");
    let section = doc.block_section("para-1").expect("the block");
    assert_eq!(serialize(&section), "the anchored paragraph");
    assert_eq!(doc.block_section("missing"), None);

    // A list item brings what is nested under it, rebased to the margin.
    let doc = parse("- parent ^item-1\n  - child\n  - other child\n- sibling");
    let section = doc.block_section("item-1").expect("the item");
    assert_eq!(
        serialize(&section),
        "- parent\n    - child\n    - other child"
    );

    // A lone ^id anchors the block before it — a table, here — and is not
    // itself shown.
    let doc = parse("| a   | b   |\n| --- | --- |\n| 1   | 2   |\n\n^table-1\n\nafter");
    let section = doc.block_section("table-1").expect("the table");
    assert_eq!(
        serialize(&section),
        "| a   | b   |\n| --- | --- |\n| 1   | 2   |"
    );
    assert_eq!(doc.block_index_for_id("table-1"), Some(0));

    // A heading's block id names its whole section.
    let doc = parse("## Plan ^plan\n\nbody\n\n## Other\n\nx");
    let section = doc.block_section("plan").expect("the heading section");
    assert_eq!(serialize(&section), "## Plan\n\nbody");
}

#[test]
fn block_ids_are_trailing_tokens() {
    for (source, id) in [
        ("words ^abc-1", Some("abc-1")),
        ("- item ^a_b", Some("a_b")),
        ("^standalone", Some("standalone")),
        ("2^10", None),
        ("words ^id and more", None),
        ("words ^", None),
        ("words ^- ", None),
        ("see [[Note#^linked]]", None),
        ("no anchor", None),
    ] {
        let doc = parse(source);
        assert_eq!(doc.blocks[0].block_id(), id, "{source:?}");
    }
    assert!(markdown::is_block_id("abc-1"));
    assert!(!markdown::is_block_id("-"));
    assert!(!markdown::is_block_id("a b"));
    assert!(!markdown::is_block_id(""));
}

#[test]
fn a_whole_note_transclusion_strips_its_anchors() {
    let doc = parse("# Title ^title\n\nbody ^para\n\n| a   |\n| --- |\n| 1   |\n\n^table\n\nend");
    assert_eq!(
        serialize(&doc.without_block_ids()),
        "# Title\n\nbody\n\n| a   |\n| --- |\n| 1   |\n\nend"
    );
    // The document itself keeps them; only the showing strips.
    assert!(serialize(&doc).contains("^para"));
}
