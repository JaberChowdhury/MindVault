//! Math: `$inline$` and `$$block$$` parse with the TeX as the marked
//! text itself, serialize back to the same spelling, and survive
//! untouched in `Synced` byte for byte. Currency is not math.

use markdown::{BlockKind, Mark, Marks, Synced, Text, html, parse, serialize};

fn math_marks(text: &Text) -> Vec<(std::ops::Range<usize>, bool)> {
    text.marks
        .iter()
        .filter_map(|span| match span.mark {
            Mark::Math { display } => Some((span.range.clone(), display)),
            _ => None,
        })
        .collect()
}

/// The serializer's fixed point, for one source.
fn fixed_point(source: &str) {
    let once = serialize(&parse(source));
    let twice = serialize(&parse(&once));
    assert_eq!(once, twice, "not a fixed point for {source:?} -> {once:?}");
}

#[test]
fn inline_math_is_a_mark_over_its_tex() {
    let doc = parse("Euler: $e^{i\\pi} + 1 = 0$ done");
    let BlockKind::Paragraph(text) = &doc.blocks[0].kind else {
        panic!("expected a paragraph, got {:?}", doc.blocks[0].kind);
    };
    assert_eq!(text.text, "Euler: e^{i\\pi} + 1 = 0 done");
    assert_eq!(math_marks(text), vec![(7..23, false)]);
    assert_eq!(serialize(&doc), "Euler: $e^{i\\pi} + 1 = 0$ done");
}

#[test]
fn sole_display_math_is_a_block() {
    let doc = parse("before\n\n$$\\frac{1}{2}$$\n\nafter");
    assert_eq!(doc.blocks.len(), 3);
    let BlockKind::Math { tex } = &doc.blocks[1].kind else {
        panic!("expected a math block, got {:?}", doc.blocks[1].kind);
    };
    assert_eq!(tex.text, "\\frac{1}{2}");
    assert_eq!(serialize(&doc), "before\n\n$$\\frac{1}{2}$$\n\nafter");
}

#[test]
fn multiline_display_math_round_trips() {
    let source = "$$\n\\begin{aligned}\na &= b \\\\\nc &= d\n\\end{aligned}\n$$";
    let doc = parse(source);
    let BlockKind::Math { tex } = &doc.blocks[0].kind else {
        panic!("expected a math block, got {:?}", doc.blocks[0].kind);
    };
    assert!(tex.text.contains("\\begin{aligned}"), "tex: {:?}", tex.text);
    fixed_point(source);
}

#[test]
fn display_math_among_words_stays_a_mark() {
    let doc = parse("see $$x^2$$ here");
    let BlockKind::Paragraph(text) = &doc.blocks[0].kind else {
        panic!("expected a paragraph, got {:?}", doc.blocks[0].kind);
    };
    assert_eq!(math_marks(text), vec![(4..7, true)]);
    assert_eq!(serialize(&doc), "see $$x^2$$ here");
}

#[test]
fn currency_is_not_math() {
    let doc = parse("it costs $5 and $10 total");
    let BlockKind::Paragraph(text) = &doc.blocks[0].kind else {
        panic!("expected a paragraph, got {:?}", doc.blocks[0].kind);
    };
    assert!(math_marks(text).is_empty());
    // Rewriting the block escapes the dollars so prose cannot silently
    // become math on the next parse; the fixed point then holds.
    fixed_point("it costs $5 and $10 total");
    let rewritten = serialize(&doc);
    assert_eq!(rewritten, "it costs \\$5 and \\$10 total");
    let reparsed = parse(&rewritten);
    let BlockKind::Paragraph(text) = &reparsed.blocks[0].kind else {
        panic!("expected a paragraph");
    };
    assert_eq!(text.text, "it costs $5 and $10 total");
    assert!(math_marks(text).is_empty());
}

#[test]
fn empty_display_math_round_trips() {
    fixed_point("$$$$");
    let doc = parse("$$$$");
    assert_eq!(serialize(&doc), "$$$$");
}

#[test]
fn escaped_dollars_and_code_spans_win() {
    fixed_point("a \\$x$ b");
    let doc = parse("`$x$` and $y$");
    let BlockKind::Paragraph(text) = &doc.blocks[0].kind else {
        panic!("expected a paragraph, got {:?}", doc.blocks[0].kind);
    };
    // Only the second formula is math; the first is a code span.
    assert_eq!(math_marks(text).len(), 1);
    fixed_point("`$x$` and $y$");
}

#[test]
fn math_in_lists_quotes_and_tables() {
    fixed_point("- item $x^2$\n- $$y^2$$");
    fixed_point("> quoted $x$ math");
    fixed_point("> $$x^2$$");
    fixed_point("| a | b |\n| --- | --- |\n| $x$ | $$y$$ |");
}

#[test]
fn synced_preserves_unedited_math_bytes() {
    // Odd spacing inside the delimiters is the author's; an unedited
    // block keeps its exact bytes through Synced.
    let source = "intro\n\n$$  \\frac{1}{2}  $$\n\noutro $ x $ end";
    let synced = Synced::new(source, &Marks::default());
    assert_eq!(synced.text(), source);
}

#[test]
fn html_export_uses_katex_spellings() {
    let out = html(&parse("inline $x^2$ here\n\n$$y^2$$"));
    assert!(
        out.contains("<span class=\"math inline\">\\(x^2\\)</span>"),
        "html: {out}"
    );
    assert!(
        out.contains("<div class=\"math display\">\\[y^2\\]</div>"),
        "html: {out}"
    );
}

#[test]
fn fixed_points() {
    for source in [
        "$x$",
        "$$x$$",
        "a $x$ b $$y$$ c",
        "$a\\$b$",
        "$$\\sum_{i=1}^{n} i$$",
        "# heading $x$",
        "text\n\n$$\nx\n$$\n\nmore",
    ] {
        fixed_point(source);
    }
}
