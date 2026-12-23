//! Renderer regression over MD's showcase note
//! (`temp_vault/markdown_and_mermaid_showcase.md`, 1460 lines).
//! It exercises most of markdown + mermaid; it lives in the repo
//! (committed) so it can never be lost as an uncommitted edit again.

use markdown::*;

const SHOWCASE: &str = include_str!("../../../temp_vault/markdown_and_mermaid_showcase.md");

#[test]
fn showcase_parses_into_a_full_document() {
    assert!(
        SHOWCASE.lines().count() >= 1400,
        "showcase truncated: {} lines",
        SHOWCASE.lines().count()
    );
    let doc = parse(SHOWCASE);
    assert!(
        doc.blocks.len() > 300,
        "suspiciously few blocks: {}",
        doc.blocks.len()
    );
    let mut headings = 0;
    let mut mermaid = 0;
    let mut code = 0;
    for shared in &doc.blocks {
        match &Block::from(shared.clone()).kind {
            BlockKind::Heading { .. } => headings += 1,
            BlockKind::Code { language, .. } => {
                code += 1;
                if language.as_deref() == Some("mermaid") {
                    mermaid += 1;
                }
            }
            _ => {}
        }
    }
    assert!(headings >= 50, "headings: {headings}");
    assert!(mermaid >= 30, "mermaid fences: {mermaid}");
    assert!(code > mermaid, "non-mermaid fences missing");
    // Serialize fixed point: re-parsing the output keeps the shape.
    let out = serialize(&doc);
    let again = parse(&out);
    assert!(
        again.blocks.len() > 300,
        "round-trip collapsed: {}",
        again.blocks.len()
    );
}
