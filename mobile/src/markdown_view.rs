//! Rendered-markdown view model, built on the desktop's pure document model
//! (`crates/markdown` with `default-features = false`: no Bezel gpui, only
//! its shared-string leaf). The gpui layer paints these blocks; keeping the
//! conversion pure makes it host-testable.
//!
//! Supported on mobile: headings, paragraphs, bullets, ordered lists,
//! tasks, code fences, quotes/callouts, rules, images/bookmarks as labelled
//! link rows, and inline bold/italic/strike/code/links. Tables, math,
//! mermaid and raw HTML show their source with a label — an honest stub.

use markdown::{BlockKind, Mark, Text};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    pub link: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RenderBlock {
    Heading {
        level: u8,
        spans: Vec<Span>,
    },
    Paragraph {
        spans: Vec<Span>,
        quote: bool,
    },
    Bullet {
        indent: u8,
        spans: Vec<Span>,
    },
    Ordered {
        indent: u8,
        number: u64,
        spans: Vec<Span>,
    },
    Task {
        indent: u8,
        checked: bool,
        spans: Vec<Span>,
    },
    Code {
        language: Option<String>,
        code: String,
    },
    /// A block mobile cannot paint yet; `label` says what it is and
    /// `source` is shown verbatim so nothing is silently dropped.
    Stub {
        label: String,
        source: String,
    },
    LinkRow {
        label: String,
        url: String,
    },
    Rule,
}

pub fn render_blocks(source: &str) -> Vec<RenderBlock> {
    let doc = markdown::parse(source);
    let mut out = Vec::new();
    for block in &doc.blocks {
        let quote = block.quote.is_some();
        match &block.kind {
            BlockKind::Heading { level, text } => out.push(RenderBlock::Heading {
                level: *level,
                spans: spans(text),
            }),
            BlockKind::Paragraph(text) => out.push(RenderBlock::Paragraph {
                spans: spans(text),
                quote,
            }),
            BlockKind::Bullet(text) => out.push(RenderBlock::Bullet {
                indent: block.indent,
                spans: spans(text),
            }),
            BlockKind::Ordered { number, text } => out.push(RenderBlock::Ordered {
                indent: block.indent,
                number: *number,
                spans: spans(text),
            }),
            BlockKind::Task { checked, text } => out.push(RenderBlock::Task {
                indent: block.indent,
                checked: *checked,
                spans: spans(text),
            }),
            BlockKind::Code { language, code, .. } => {
                if language.as_deref() == Some("mermaid") {
                    out.push(RenderBlock::Stub {
                        label: "Mermaid diagram (source — rendering not on mobile yet)".into(),
                        source: code.text.clone(),
                    });
                } else {
                    out.push(RenderBlock::Code {
                        language: language.clone(),
                        code: code.text.clone(),
                    });
                }
            }
            BlockKind::Math { tex } => out.push(RenderBlock::Stub {
                label: "Math (source — typesetting not on mobile yet)".into(),
                source: tex.text.clone(),
            }),
            BlockKind::Image { url, alt, .. } => out.push(RenderBlock::LinkRow {
                label: if alt.text.is_empty() {
                    "Image".into()
                } else {
                    format!("Image: {}", alt.text)
                },
                url: url.clone(),
            }),
            BlockKind::Bookmark { url, .. } => out.push(RenderBlock::LinkRow {
                label: "Bookmark".into(),
                url: url.clone(),
            }),
            BlockKind::Table { header, rows, .. } => {
                let mut source = header
                    .iter()
                    .map(|c| c.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" | ");
                for row in rows {
                    source.push('\n');
                    source.push_str(
                        &row.iter()
                            .map(|c| c.text.as_str())
                            .collect::<Vec<_>>()
                            .join(" | "),
                    );
                }
                out.push(RenderBlock::Stub {
                    label: "Table (plain rows — grid not on mobile yet)".into(),
                    source,
                });
            }
            BlockKind::FootnoteDefinition { label, text } => out.push(RenderBlock::Paragraph {
                spans: {
                    let mut s = vec![Span {
                        text: format!("[^{label}] "),
                        ..Default::default()
                    }];
                    s.extend(spans(text));
                    s
                },
                quote: true,
            }),
            BlockKind::LinkDefinition { .. } => {}
            BlockKind::Rule => out.push(RenderBlock::Rule),
            BlockKind::Html(html) => out.push(RenderBlock::Stub {
                label: "HTML (source — not rendered on mobile)".into(),
                source: html.clone(),
            }),
        }
    }
    out
}

/// Flatten a block's inline marks into styled spans. Overlapping marks
/// (bold+italic) merge; comment/HTML marks hide their text like desktop
/// reading mode does.
pub fn spans(text: &Text) -> Vec<Span> {
    let mut cuts: Vec<usize> = vec![0, text.text.len()];
    for mark in &text.marks {
        cuts.push(mark.range.start.min(text.text.len()));
        cuts.push(mark.range.end.min(text.text.len()));
    }
    cuts.sort_unstable();
    cuts.dedup();
    let mut out: Vec<Span> = Vec::new();
    for window in cuts.windows(2) {
        let (start, end) = (window[0], window[1]);
        if start >= end || !text.text.is_char_boundary(start) || !text.text.is_char_boundary(end) {
            continue;
        }
        let mut span = Span {
            text: text.text[start..end].to_string(),
            ..Default::default()
        };
        let mut hidden = false;
        for mark in &text.marks {
            if mark.range.start <= start && end <= mark.range.end {
                match &mark.mark {
                    Mark::Bold => span.bold = true,
                    Mark::Italic => span.italic = true,
                    Mark::Strike => span.strike = true,
                    Mark::Code => span.code = true,
                    Mark::Link(target) | Mark::Image(target) => {
                        span.link = Some(target.url.clone())
                    }
                    Mark::Wikilink(link) => span.link = Some(link.to_url()),
                    Mark::Mention { url, .. } => span.link = Some(url.clone()),
                    Mark::Comment | Mark::Html(_) => hidden = true,
                    _ => {}
                }
            }
        }
        if hidden {
            continue;
        }
        match out.last_mut() {
            Some(last)
                if last.bold == span.bold
                    && last.italic == span.italic
                    && last.strike == span.strike
                    && last.code == span.code
                    && last.link == span.link =>
            {
                last.text.push_str(&span.text);
            }
            _ => out.push(span),
        }
    }
    out
}

/// Plain text of a span list (search excerpts, accessibility labels).
pub fn plain(spans: &[Span]) -> String {
    spans.iter().map(|s| s.text.as_str()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headings_lists_tasks_code_links() {
        let blocks = render_blocks(
            "# Title\n\nHello **bold** and [a link](https://example.com).\n\n\
             - one\n- [x] done\n- [ ] todo\n\n1. first\n\n```rust\nfn x() {}\n```\n",
        );
        assert!(matches!(&blocks[0], RenderBlock::Heading { level: 1, .. }));
        let RenderBlock::Paragraph { spans, .. } = &blocks[1] else {
            panic!("paragraph expected, got {:?}", blocks[1]);
        };
        assert!(spans.iter().any(|s| s.bold && s.text == "bold"));
        assert!(
            spans
                .iter()
                .any(|s| s.link.as_deref() == Some("https://example.com"))
        );
        assert!(
            blocks
                .iter()
                .any(|b| matches!(b, RenderBlock::Task { checked: true, .. }))
        );
        assert!(
            blocks
                .iter()
                .any(|b| matches!(b, RenderBlock::Task { checked: false, .. }))
        );
        assert!(
            blocks
                .iter()
                .any(|b| matches!(b, RenderBlock::Ordered { number: 1, .. }))
        );
        assert!(blocks.iter().any(|b| matches!(
            b,
            RenderBlock::Code { language: Some(l), .. } if l == "rust"
        )));
    }

    #[test]
    fn mermaid_and_table_are_labelled_stubs() {
        let blocks =
            render_blocks("```mermaid\ngraph TD\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n");
        assert!(blocks.iter().any(|b| matches!(
            b,
            RenderBlock::Stub { label, .. } if label.contains("Mermaid")
        )));
        assert!(blocks.iter().any(|b| matches!(
            b,
            RenderBlock::Stub { label, source } if label.contains("Table") && source.contains("1 | 2")
        )));
    }
}
