//! Colouring markdown *source*.
//!
//! The one language this crate can classify without help: it already parses
//! markdown, and a source view needs colour on the platforms
//! [`crate::fence::highlight`] cannot reach — tree-sitter is C, and a browser has no
//! libc to build it against.
//!
//! Spans are painted into a per-byte map rather than pushed as they arrive,
//! because markdown nests — a link inside a heading inside a quote — and the
//! renderer needs them disjoint and in order. Inner events land last and win.

pub mod style;

use std::ops::Range;

use pulldown_cmark::{Event, LinkType, Parser, Tag};
use theme::HighlightKind;

/// The fence tags that mean "this is markdown".
pub const LANGUAGES: [&str; 2] = ["md", "markdown"];

/// Whether a fence tag names markdown.
pub fn is_markdown(language: &str) -> bool {
    LANGUAGES.contains(&language)
}

/// Colour `source` as markdown, in bytes and in document order.
pub fn spans(source: &str) -> Vec<(Range<usize>, HighlightKind)> {
    let mut map: Vec<Option<HighlightKind>> = vec![None; source.len()];
    let mut paint = |range: Range<usize>, kind: HighlightKind| {
        for slot in &mut map[range.start.min(source.len())..range.end.min(source.len())] {
            *slot = Some(kind);
        }
    };

    for (event, range) in Parser::new_ext(source, crate::parse::OPTIONS).into_offset_iter() {
        match event {
            Event::Start(Tag::Heading { .. }) => paint(range, HighlightKind::Keyword),
            Event::Start(Tag::BlockQuote(_)) => paint(range, HighlightKind::Comment),
            Event::Start(Tag::CodeBlock(_)) | Event::Code(_) => paint(range, HighlightKind::String),
            // Math is source too: the TeX between the dollars, coloured
            // as the literal it is.
            Event::InlineMath(_) | Event::DisplayMath(_) => paint(range, HighlightKind::String),
            Event::Start(Tag::Strong | Tag::Emphasis | Tag::Strikethrough) => {
                paint(range, HighlightKind::Constant);
            }
            Event::FootnoteReference(_) => paint(range, HighlightKind::Attribute),
            // The marker only: a footnote's body is prose.
            Event::Start(Tag::FootnoteDefinition(label)) => {
                paint(
                    range.start..range.start + label.len() + 4,
                    HighlightKind::Attribute,
                );
            }
            // The destination only: a link's label is prose and reads as prose.
            // An autolink has no `](` and is a destination all through.
            Event::Start(Tag::Link { link_type, .. } | Tag::Image { link_type, .. }) => {
                if matches!(link_type, LinkType::Reference | LinkType::Collapsed) {
                    // The reference label, not the text it follows.
                    let at = source[range.clone()]
                        .rfind("][")
                        .map_or(range.start, |ix| range.start + ix);
                    paint(at..range.end, HighlightKind::Attribute);
                } else if matches!(link_type, LinkType::WikiLink { .. }) {
                    // The brackets and the destination; an alias after the
                    // pipe is prose and reads as prose.
                    let text = &source[range.clone()];
                    let open = if text.starts_with('!') { 3 } else { 2 };
                    let pipe = text.find('|').unwrap_or(text.len().saturating_sub(2));
                    paint(range.start..range.start + open, HighlightKind::Attribute);
                    paint(
                        range.start + open..range.start + pipe.max(open),
                        HighlightKind::Attribute,
                    );
                    paint(
                        range.end.saturating_sub(2)..range.end,
                        HighlightKind::Attribute,
                    );
                } else {
                    let at = source[range.clone()]
                        .rfind("](")
                        .map_or(range.start, |ix| range.start + ix);
                    paint(at..range.end, HighlightKind::Attribute);
                }
            }
            // The marker, not the item: the text of a list is prose too.
            Event::Start(Tag::Item) => paint(marker(source, range), HighlightKind::Punctuation),
            Event::Start(Tag::Table(_)) => {
                for (ix, _) in source[range.clone()].match_indices('|') {
                    paint(
                        range.start + ix..range.start + ix + 1,
                        HighlightKind::Punctuation,
                    );
                }
            }
            Event::TaskListMarker(_) => paint(range, HighlightKind::Boolean),
            Event::Rule => paint(range, HighlightKind::Punctuation),
            Event::Html(_) | Event::InlineHtml(_) => paint(range, HighlightKind::Tag),
            _ => {}
        }
    }

    // Obsidian spellings pulldown does not read: `%%comments%%` colour
    // as comments, `==highlight==` as a constant, a callout marker as
    // an attribute. Code and HTML ranges keep the colour they have.
    let paint_unless_code =
        |map: &mut Vec<Option<HighlightKind>>, range: Range<usize>, kind: HighlightKind| {
            for slot in &mut map[range.start.min(source.len())..range.end.min(source.len())] {
                if !matches!(slot, Some(HighlightKind::String | HighlightKind::Tag)) {
                    *slot = Some(kind);
                }
            }
        };
    let mut at = 0;
    while at < source.len() {
        let rest = &source[at..];
        if rest.starts_with("%%")
            && let Some(close) = rest[2..].find("%%")
        {
            paint_unless_code(&mut map, at..at + 2 + close + 2, HighlightKind::Comment);
            at += 2 + close + 2;
            continue;
        }
        if rest.starts_with("==")
            && let Some(close) = rest[2..].find("==")
            && close > 0
            && !rest[2..2 + close].contains('\n')
        {
            paint_unless_code(&mut map, at..at + 2 + close + 2, HighlightKind::Constant);
            at += 2 + close + 2;
            continue;
        }
        at += rest.chars().next().map_or(1, char::len_utf8);
    }
    // Inline `#tags` colour as labels, the source spelling of the
    // accent they wear in live preview. Code and HTML keep theirs.
    for tag in crate::tags::inline_tags(source, None) {
        paint_unless_code(&mut map, tag.range, HighlightKind::Label);
    }
    for (ix, line) in source.split('\n').scan(0usize, |at, line| {
        let start = *at;
        *at += line.len() + 1;
        Some((start, line))
    }) {
        let trimmed = line.trim_start_matches([' ', '>', '\t']);
        if crate::Callout::parse_marker(trimmed).is_some() {
            let start = ix + (line.len() - trimmed.len());
            paint_unless_code(&mut map, start..ix + line.len(), HighlightKind::Attribute);
        }
    }

    // Run-length encoded back out, which is what makes the result disjoint and
    // ordered however deeply the source nested.
    let mut spans: Vec<(Range<usize>, HighlightKind)> = Vec::new();
    for (at, kind) in map.into_iter().enumerate() {
        let Some(kind) = kind else { continue };
        match spans.last_mut() {
            Some((range, last)) if *last == kind && range.end == at => range.end = at + 1,
            _ => spans.push((at..at + 1, kind)),
        }
    }
    spans
}

/// A list item's marker: the indent, the bullet or number, and the space after
/// it. Everything the item's own range holds before its text starts.
fn marker(source: &str, range: Range<usize>) -> Range<usize> {
    let item = &source[range.clone()];
    let text = item.trim_start();
    let start = range.start + (item.len() - text.len());
    let width = text
        .find(char::is_whitespace)
        .map_or(text.len(), |ix| ix + 1);
    start..start + width
}
