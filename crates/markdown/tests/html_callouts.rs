//! Wave 7: raw HTML (safe subset), Obsidian `%%comments%%`,
//! `==highlight==` wiring at the model level, and Obsidian callouts.

use markdown::{
    BlockKind, Callout, Mark, Marks, html, parse, parse_with, serialize, serialize_with,
};

fn round_trip(source: &str) -> String {
    let doc = parse(source);
    let written = serialize(&doc);
    assert_eq!(
        parse(&written),
        doc,
        "fixed point for {source:?} via {written:?}"
    );
    written
}

fn marks_of(source: &str) -> Vec<Mark> {
    parse(source)
        .blocks
        .iter()
        .filter_map(|block| block.text_at(markdown::Part::Body))
        .flat_map(|text| text.marks.iter().map(|span| span.mark.clone()))
        .collect()
}

// ---- callouts -------------------------------------------------------

#[test]
fn gfm_alerts_still_round_trip() {
    assert_eq!(round_trip("> [!NOTE]\n> body"), "> [!NOTE]\n> body");
    assert_eq!(round_trip("> [!tip]\n> body"), "> [!TIP]\n> body");
}

#[test]
fn obsidian_callout_title_and_fold() {
    let doc = parse("> [!faq]- Why is the sky blue?\n> Rayleigh scattering.");
    let callout = doc.blocks[0]
        .quote
        .as_ref()
        .and_then(|quote| quote.alert.clone())
        .expect("a callout");
    assert_eq!(callout.kind, "faq");
    assert_eq!(callout.title.as_deref(), Some("Why is the sky blue?"));
    assert_eq!(callout.fold, Some(true));
    assert!(callout.starts_collapsed());
    assert_eq!(
        serialize(&doc),
        "> [!faq]- Why is the sky blue?\n> Rayleigh scattering."
    );
    round_trip("> [!faq]- Why?\n> Because.");
    round_trip("> [!warning]+ Open warning\n> body");
    round_trip("> [!note] Custom title\n> body **bold** and ==lit==");
}

#[test]
fn custom_callout_types_survive() {
    let written = round_trip("> [!recipe] Grandma's soup\n> Simmer gently.");
    assert_eq!(written, "> [!recipe] Grandma's soup\n> Simmer gently.");
    let doc = parse(&written);
    let callout = doc.blocks[0]
        .quote
        .as_ref()
        .and_then(|quote| quote.alert.clone())
        .expect("a callout");
    assert_eq!(callout.label(), "Grandma's soup");
    assert_eq!(Callout::new("my-type").label(), "My Type");
}

#[test]
fn callout_marker_alone_with_body_blocks() {
    // Marker in its own paragraph, body in the next: no stray empty block.
    let doc = parse("> [!example]\n>\n> - one\n> - two");
    assert_eq!(doc.blocks.len(), 2);
    round_trip("> [!example]\n>\n> - one\n> - two");
    // Marker with nothing under it at all.
    round_trip("> [!todo]-");
}

#[test]
fn not_a_callout() {
    // No whitespace after the marker: ordinary quoted text.
    let doc = parse("> [!note]body");
    assert!(
        doc.blocks[0]
            .quote
            .as_ref()
            .is_some_and(|quote| quote.alert.is_none())
    );
    round_trip("> [!note]body");
    // Outside a quote it is just text.
    round_trip("[!note] Title");
}

#[test]
fn callout_exports_as_details_when_foldable() {
    let out = html(&parse("> [!faq]- Why?\n> Because."));
    assert!(out.contains("<details"), "{out}");
    assert!(out.contains("data-callout=\"faq\""), "{out}");
    assert!(out.contains("<summary"), "{out}");
    assert!(out.contains("Why?"), "{out}");
    let out = html(&parse("> [!note] Title\n> body"));
    assert!(out.contains("md-callout"), "{out}");
    assert!(out.contains("Title"), "{out}");
}

// ---- comments -------------------------------------------------------

#[test]
fn inline_comment_is_a_mark_and_round_trips() {
    let doc = parse("before %% hidden words %% after");
    assert!(marks_of("before %% hidden words %% after").contains(&Mark::Comment));
    assert_eq!(serialize(&doc), "before %% hidden words %% after");
    round_trip("before %% hidden words %% after");
}

#[test]
fn block_comment_spans_paragraphs() {
    let source = "one\n\n%%\nsecret **not bold**\nmore\n%%\n\ntwo";
    let doc = parse(source);
    assert_eq!(doc.blocks.len(), 3);
    assert_eq!(serialize(&doc), source);
    round_trip(source);
}

#[test]
fn comment_content_is_literal() {
    // Markdown inside a comment is words, not markup.
    let doc = parse("a %% **not bold** [[not a link]] %% b");
    let marks = marks_of("a %% **not bold** [[not a link]] %% b");
    assert_eq!(marks, vec![Mark::Comment]);
    assert_eq!(serialize(&doc), "a %% **not bold** [[not a link]] %% b");
}

#[test]
fn comment_in_code_is_code() {
    let doc = parse("`%% not a comment %%`\n\n```\n%% nor this %%\n```");
    assert!(!marks_of("`%% not a comment %%`").contains(&Mark::Comment));
    round_trip("`%% not a comment %%`\n\n```\n%% nor this %%\n```");
    let _ = doc;
}

#[test]
fn unclosed_comment_is_text() {
    round_trip("a %% b");
    assert!(!marks_of("a %% b").contains(&Mark::Comment));
}

#[test]
fn comment_hidden_in_html_export() {
    let out = html(&parse("shown %% secret %% also shown"));
    assert_eq!(out, "<p>shown  also shown</p>");
}

// ---- highlight ------------------------------------------------------

#[test]
fn highlight_mark_round_trips_with_registry() {
    let marks = Marks::new().with("highlight", "==");
    let doc = parse_with("a ==lit== word", &marks);
    assert_eq!(serialize_with(&doc, &marks), "a ==lit== word");
    assert_eq!(html(&doc), "<p>a <mark>lit</mark> word</p>");
}

// ---- raw HTML -------------------------------------------------------

#[test]
fn inline_html_safe_subset() {
    let source = "a <b>bold</b> <i>italic</i> <u>under</u> <s>gone</s> \
                  H<sub>2</sub>O x<sup>2</sup> <kbd>Ctrl</kbd>";
    let marks = marks_of(source);
    for want in [
        Mark::Bold,
        Mark::Italic,
        Mark::Underline,
        Mark::Strike,
        Mark::Subscript,
        Mark::Superscript,
        Mark::Kbd,
    ] {
        assert!(marks.contains(&want), "{want:?} in {marks:?}");
    }
    round_trip(source);
}

#[test]
fn inline_html_link_and_image() {
    let doc = parse(
        "see <a href=\"https://example.com\">the site</a> and <img src=\"a.png\" alt=\"pic\">",
    );
    let marks = marks_of("see <a href=\"https://example.com\">the site</a>");
    assert!(marks.contains(&Mark::Link("https://example.com".to_string().into())));
    // The link writes back as markdown; the image too. Fixed point either way.
    let written = serialize(&doc);
    assert_eq!(parse(&written), doc);
}

#[test]
fn unsafe_html_never_becomes_a_link() {
    let source = "<a href=\"javascript:alert(1)\">click</a>";
    let marks = marks_of(source);
    assert!(
        !marks.iter().any(|mark| matches!(mark, Mark::Link(_))),
        "{marks:?}"
    );
    round_trip(source);
}

#[test]
fn script_is_preserved_and_inert() {
    let source = "before <script>alert(1)</script> after";
    let doc = parse(source);
    // The script's text is not prose in the document.
    let text = &doc.blocks[0]
        .text_at(markdown::Part::Body)
        .expect("body")
        .text;
    assert!(!text.contains("alert"), "{text:?}");
    assert_eq!(serialize(&doc), source);
    round_trip(source);
    // And it does not reach HTML export.
    let out = html(&doc);
    assert!(!out.contains("alert"), "{out}");
    assert!(!out.contains("script"), "{out}");
}

#[test]
fn unknown_inline_tags_preserved() {
    let source = "a <span class=\"x\" data-y=\"1\">styled</span> b <custom-el>words</custom-el>";
    assert_eq!(round_trip(source), source);
}

#[test]
fn html_comment_preserved_and_hidden() {
    let source = "text <!-- a note --> more";
    assert_eq!(round_trip(source), source);
    let out = html(&parse(source));
    assert!(!out.contains("a note"), "{out}");
}

#[test]
fn details_block_round_trips_and_exports() {
    let source = "<details><summary>More</summary>\n\nbody **bold**\n\n</details>";
    let doc = parse(source);
    assert_eq!(doc.blocks.len(), 1, "{doc:?}");
    assert!(matches!(doc.blocks[0].kind, BlockKind::Html(_)));
    assert_eq!(serialize(&doc), source);
    round_trip(source);
    let out = html(&doc);
    assert!(out.contains("<details><summary>More</summary>"), "{out}");
    assert!(out.contains("<strong>bold</strong>"), "{out}");
}

#[test]
fn div_container_round_trips() {
    let source = "<div class=\"note\">\n\nhello **md**\n\n</div>";
    let doc = parse(source);
    assert_eq!(doc.blocks.len(), 1, "{doc:?}");
    round_trip(source);
    let out = html(&doc);
    assert!(
        out.contains("<div><p>hello <strong>md</strong></p></div>"),
        "{out}"
    );
}

#[test]
fn script_block_preserved_and_not_exported() {
    let source = "one\n\n<script>\nalert(1)\n</script>\n\ntwo";
    let doc = parse(source);
    assert!(
        doc.blocks
            .iter()
            .any(|block| matches!(&block.kind, BlockKind::Html(raw) if raw.contains("alert"))),
        "{doc:?}"
    );
    round_trip(source);
    let out = html(&doc);
    assert!(!out.contains("alert"), "{out}");
}

#[test]
fn unknown_block_preserved() {
    let source = "<custom-widget data-id=\"7\">\nhello\n</custom-widget>";
    round_trip(source);
    let out = html(&parse(source));
    assert!(out.contains("hello"), "{out}");
    assert!(!out.contains("custom-widget"), "{out}");
}

#[test]
fn br_is_a_line_break() {
    let doc = parse("one<br>two");
    let text = &doc.blocks[0]
        .text_at(markdown::Part::Body)
        .expect("body")
        .text;
    assert_eq!(text, "one\ntwo");
    round_trip("one<br>two");
}

#[test]
fn details_open_and_quoted_html() {
    round_trip("<details open><summary>Shown</summary>\n\nbody\n\n</details>");
    round_trip("> <div>\n> quoted html\n> </div>");
}

#[test]
fn comment_inside_highlight_and_callout_title() {
    let marks = Marks::new().with("highlight", "==");
    let doc = parse_with("a ==shown %% hidden %% still== b", &marks);
    assert_eq!(
        serialize_with(&doc, &marks),
        "a ==shown %% hidden %% still== b"
    );
    round_trip("> [!note] Title %% draft %%\n> body");
}

#[test]
fn unsafe_image_src_preserved_not_rendered() {
    let source = "x <img src=\"javascript:alert(1)\" alt=\"y\"> z";
    assert_eq!(round_trip(source), source);
}

#[test]
fn adjacent_callouts_split_one_blockquote() {
    // CommonMark reads these as one blockquote; Obsidian as two
    // callouts, the second folded.
    let source = "> [!note] First\n> one\n\n> [!faq]- Second\n> two";
    assert_eq!(round_trip(source), source);
    let doc = parse(source);
    let kinds: Vec<&str> = doc
        .blocks
        .iter()
        .filter_map(|block| {
            block
                .quote
                .as_ref()
                .and_then(|quote| quote.alert.as_ref())
                .map(|callout| callout.kind.as_str())
        })
        .collect();
    assert_eq!(kinds, ["note", "faq"]);
    assert!(
        doc.blocks[1]
            .quote
            .as_ref()
            .and_then(|quote| quote.alert.as_ref())
            .is_some_and(|callout| callout.starts_collapsed())
    );
}

#[test]
fn repeated_empty_marker_merges_with_the_callout_above() {
    let doc = parse("> [!bogus]\n> body\n>\n> [!bogus]");
    assert_eq!(doc.blocks.len(), 1);
    assert_eq!(
        round_trip("> [!bogus]\n> body\n>\n> [!bogus]"),
        "> [!bogus]\n> body"
    );
}
