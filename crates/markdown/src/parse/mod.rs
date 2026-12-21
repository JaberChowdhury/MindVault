//! Markdown → [`Doc`].
//!
//! CommonMark nests; a [`Doc`] does not. Indent counts **list nesting only**:
//!
//! - a list item's first paragraph becomes its marker block (bullet, ordered,
//!   task) at one level shallower than the open list count, and anything else
//!   in that item becomes a child at the list count itself;
//! - everything else keeps its kind at the open list count.
//!
//! A block inside a blockquote carries a [`Block::quote`] with the GFM alert
//! the blockquote opened with. A blockquote never adds to the indent.
//! Blockquotes nested in one another flatten to one, and the fixed-point test
//! in [`crate::serialize`] keeps whatever the first parse decides.
//!
//! The parse also normalizes what markdown itself would not preserve: leading
//! and trailing whitespace per line, blank lines at a block's edges, headings
//! and table cells flattened to one line, and ordered runs renumbered
//! consecutively. Each of those is a place where writing the document back out
//! and reading it again would otherwise land somewhere new.
//!
//! Raw HTML is read through the safe subset in [`crate::raw_html`]:
//! presentational tags become marks, containers and `<details>` become
//! raw blocks, and anything else is preserved verbatim and painted
//! inert — a `<script>` never runs. Obsidian `%%comments%%` and
//! callouts are read too (see `obsidian`). A setext heading is read as a
//! heading and serialized with `#`.
//!
//! Footnotes and reference-style links are carried as written: a footnote
//! reference is a mark, its definition a block whose continuation blocks sit
//! one indent deeper, and a link reference definition is a block standing
//! where it was written, used or not. Dropping any of those on save is data
//! loss, not normalization.

use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, Event, LinkType, Options, Parser, Tag, TagEnd,
};
use std::ops::Range;

use crate::{
    doc::{
        Align, Block, BlockKind, Callout, Doc, Form, LinkTarget, Mark, MarkSpan, Part, QuoteKind,
        Quoted, RefStyle, Reference, Text, Wikilink,
    },
    marks::Marks,
    select::Cursor,
};

mod inline;
mod lift;
mod obsidian;
mod state;

pub use inline::*;
pub use lift::*;
use state::*;

/// A word and a size after it, as a fence's info string and a link's title
/// spell them: `mermaid 360`, `embed 360`. A last word that is not a positive
/// whole number is part of the first.
pub(crate) fn split_size(spelled: &str) -> (&str, Option<u32>) {
    let Some((name, tail)) = spelled.rsplit_once(char::is_whitespace) else {
        return (spelled, None);
    };
    match tail.parse().ok().filter(|size| *size > 0) {
        Some(size) => (name.trim_end(), Some(size)),
        None => (spelled, None),
    }
}

/// The extensions this crate reads. [`crate::source`] colours with the same set.
pub(crate) const OPTIONS: Options = Options::ENABLE_TABLES
    .union(Options::ENABLE_STRIKETHROUGH)
    .union(Options::ENABLE_TASKLISTS)
    .union(Options::ENABLE_GFM)
    .union(Options::ENABLE_FOOTNOTES)
    // `[[note]]`, `[[note|alias]]`, `![[note]]` — pulldown hands them over
    // as links/images whose type says wikilink, which is what lets a code
    // span or an escaped `\[[` stay literal without a second scanner.
    .union(Options::ENABLE_WIKILINKS)
    // `$inline$` and `$$display$$` — Obsidian's math delimiters, with
    // pulldown's flanking rules, which keep `$5 and $10` currency.
    .union(Options::ENABLE_MATH);

impl From<BlockQuoteKind> for Callout {
    fn from(kind: BlockQuoteKind) -> Self {
        QuoteKind::from(kind).into()
    }
}

impl From<BlockQuoteKind> for QuoteKind {
    fn from(kind: BlockQuoteKind) -> Self {
        match kind {
            BlockQuoteKind::Note => Self::Note,
            BlockQuoteKind::Tip => Self::Tip,
            BlockQuoteKind::Important => Self::Important,
            BlockQuoteKind::Warning => Self::Warning,
            BlockQuoteKind::Caution => Self::Caution,
        }
    }
}

/// How a document is read — and, for the serializer, written back.
/// The two must agree: a document read one way and written the other
/// would rewrite itself on save.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ParseOptions {
    /// Obsidian's "Strict line breaks". Off (the default, and
    /// Obsidian's), a single newline in a paragraph is a line break.
    /// On, it is a space, as CommonMark reads it, and a break needs
    /// a blank line, two trailing spaces, or a trailing backslash —
    /// which is then how the serializer spells a break it writes.
    pub strict_line_breaks: bool,
}

/// Parse a markdown document.
pub fn parse(source: &str) -> Doc {
    parse_plain(source, ParseOptions::default())
}

/// A parse, and where in the source each block came from.
pub struct ParsedDoc {
    pub doc: Doc,
    /// One range per `doc.blocks` entry, in document order.
    ///
    /// The ranges partition the source: the first starts at 0, each one ends
    /// where the next begins, and the last ends at `source.len()`. Splicing
    /// them back in order reproduces the source byte for byte.
    ///
    /// A block the source spells inside another's bytes — the empty bullet of
    /// `- ![](cover.png)` — takes an empty range. The one per entry holds
    /// either way.
    pub block_ranges: Vec<Range<usize>>,
}

/// [`parse`], keeping the source range each block was parsed from.
pub fn parse_ranges(source: &str) -> ParsedDoc {
    parse_ranges_with(source, &Marks::default())
}

/// [`parse_ranges`] with the app's own marks — see [`parse_with`].
pub fn parse_ranges_with(source: &str, marks: &Marks) -> ParsedDoc {
    parse_ranges_with_options(source, marks, ParseOptions::default())
}

/// [`parse_ranges_with`] under `options` — see [`ParseOptions`].
pub fn parse_ranges_with_options(source: &str, marks: &Marks, options: ParseOptions) -> ParsedDoc {
    if marks.is_empty() {
        let (doc, starts) = parse_spanned(source, options);
        return ParsedDoc {
            block_ranges: ranges(&starts, source.len()),
            doc,
        };
    }
    // Comments first, so a registered delimiter inside one stays the
    // literal text it is; then the marks, over what is left.
    let (commented, comments, comment_aligned) = obsidian::lift_comments(source);
    let (lifted, aligned) = lift(&commented, marks);
    let (mut doc, starts) = parse_spanned_inner(&lifted, options);
    settle_all(&mut doc, marks);
    obsidian::settle_comments(&mut doc, &comments);
    let starts: Vec<usize> = starts
        .iter()
        .map(|&at| unlift(&comment_aligned, unlift(&aligned, at)))
        .collect();
    ParsedDoc {
        block_ranges: ranges(&starts, source.len()),
        doc,
    }
}

impl From<&str> for Doc {
    fn from(source: &str) -> Self {
        parse(source)
    }
}

impl From<&str> for ParsedDoc {
    fn from(source: &str) -> Self {
        parse_ranges(source)
    }
}

impl From<(&str, &Marks)> for Doc {
    fn from((source, marks): (&str, &Marks)) -> Self {
        parse_with(source, marks)
    }
}

/// Block starts, in document order, to one range each.
///
/// Each block runs to where the next one starts, so the partition is the
/// shape of the loop rather than something the parser has to get right: the
/// first range opens at 0, the last closes at `len`, and a start that arrives
/// behind the one before it takes an empty range instead of a backwards one.
fn ranges(starts: &[usize], len: usize) -> Vec<Range<usize>> {
    let mut out = Vec::with_capacity(starts.len());
    let mut at = 0;
    for &start in starts.iter().skip(1) {
        let start = start.clamp(at, len);
        out.push(at..start);
        at = start;
    }
    if !starts.is_empty() {
        out.push(at..len);
    }
    out
}

/// [`parse`] with the app's own marks — see [`crate::Marks`].
///
/// Registered delimiters are lifted out of the source *before* CommonMark sees
/// it, which is the only place the difference between `==` and `\=\=` still
/// exists: a backslash escape is gone by the time there is a [`Text`] to scan,
/// and a pass over one would read an escaped delimiter back as a mark and move
/// the document on every save.
pub fn parse_with(source: &str, marks: &Marks) -> Doc {
    parse_with_options(source, marks, ParseOptions::default())
}

/// [`parse_with`] under `options` — see [`ParseOptions`].
pub fn parse_with_options(source: &str, marks: &Marks, options: ParseOptions) -> Doc {
    if marks.is_empty() {
        return parse_plain(source, options);
    }
    let (commented, comments, _) = obsidian::lift_comments(source);
    let mut doc = parse_spanned_inner(&lift(&commented, marks).0, options).0;
    settle_all(&mut doc, marks);
    obsidian::settle_comments(&mut doc, &comments);
    doc
}

/// Turn every lifted mark in `doc` back into the mark it stands for.
fn settle_all(doc: &mut Doc, marks: &Marks) {
    for block in &mut doc.blocks {
        // A link definition has no event for `lift` to leave literal, so a
        // delimiter in its title was lifted like prose; and a reference
        // link's title is its definition's, lifted the same way.
        match &mut block.kind {
            BlockKind::LinkDefinition { label, url, title } => {
                *label = unsettle(label, marks);
                *url = unsettle(url, marks);
                if let Some(title) = title {
                    *title = unsettle(title, marks);
                }
            }
            BlockKind::FootnoteDefinition { label, .. } => {
                *label = unsettle(label, marks);
            }
            BlockKind::Image { title, .. } => {
                if let Some(title) = title {
                    *title = unsettle(title, marks);
                }
            }
            _ => {}
        }
        // A container merged around marked text holds the sentinels in
        // its raw spelling; they go back to their delimiters there.
        if let BlockKind::Html(raw) = &mut block.kind {
            *raw = unsettle_raw(raw, marks);
        }
        if let Some(title) = block
            .quote
            .as_mut()
            .and_then(|quote| quote.alert.as_mut())
            .and_then(|callout| callout.title.as_mut())
        {
            *title = unsettle_raw(title, marks);
        }
        for part in block.parts() {
            if let Some(text) = block.text_at_mut(part) {
                settle(text, marks);
                for span in &mut text.marks {
                    match &mut span.mark {
                        Mark::Link(target) | Mark::Image(target) => {
                            // By reference, the URL and title are the
                            // definition's and were lifted with it; inline,
                            // they sat in a destination `lift` left literal.
                            if target.reference.is_some() {
                                target.url = unsettle(&target.url, marks);
                            }
                            if let Some(title) = &mut target.title {
                                *title = unsettle(title, marks);
                            }
                        }
                        Mark::FootnoteRef(label) => *label = unsettle(label, marks),
                        _ => {}
                    }
                }
            }
        }
    }
}

/// Lifted-mark sentinels in a raw string, back to their delimiters.
fn unsettle_raw(raw: &str, marks: &Marks) -> String {
    if !raw.contains(lift::OPEN) && !raw.contains(lift::CLOSE) {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let mut open: Vec<usize> = Vec::new();
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            lift::OPEN => {
                if let Some(ix) = chars.next().and_then(lift::tag_index)
                    && let Some(entry) = marks.index(ix)
                {
                    out.push_str(&entry.delimiter);
                    open.push(ix);
                }
            }
            lift::CLOSE => {
                if let Some(ix) = open.pop()
                    && let Some(entry) = marks.index(ix)
                {
                    out.push_str(&entry.delimiter);
                }
            }
            _ => out.push(c),
        }
    }
    out
}

fn parse_plain(source: &str, options: ParseOptions) -> Doc {
    parse_spanned(source, options).0
}

/// The parse every entry point runs, with the offset each block started at.
///
/// `renumber` rewrites numbers and adds no block, so the starts stay one per
/// block — the invariant [`ParsedDoc::block_ranges`] rests on.
fn parse_spanned(source: &str, options: ParseOptions) -> (Doc, Vec<usize>) {
    let (commented, comments, aligned) = obsidian::lift_comments(source);
    let (mut doc, starts) = parse_spanned_inner(&commented, options);
    obsidian::settle_comments(&mut doc, &comments);
    let starts = starts.iter().map(|&at| unlift(&aligned, at)).collect();
    (doc, starts)
}

/// The pulldown parse itself, with the post-passes that need no lift:
/// callout promotion and HTML container merging. `renumber` rewrites
/// numbers and adds no block, so the starts stay one per block — the
/// invariant [`ParsedDoc::block_ranges`] rests on.
fn parse_spanned_inner(source: &str, options: ParseOptions) -> (Doc, Vec<usize>) {
    let parser = Parser::new_ext(source, OPTIONS);
    // Reference definitions produce no events — the parser resolves them
    // into the links that use them and keeps the rest to itself. They are
    // read back out here, spans and all, so each can stand in the document
    // where it was written. A duplicate definition is the one loss left:
    // CommonMark takes the first, the map holds only that one, and the
    // second's bytes belong to whatever block's range covers them.
    let mut definitions: Vec<(String, String, Option<String>, Range<usize>)> = parser
        .reference_definitions()
        .iter()
        .map(|(label, def)| {
            (
                label.to_string(),
                def.dest.to_string(),
                def.title.as_ref().map(ToString::to_string),
                def.span.clone(),
            )
        })
        .collect();
    let mut state = ParseState::default();
    state.strict_line_breaks = options.strict_line_breaks;
    for (event, range) in parser.into_offset_iter() {
        state.event(event, range);
    }
    obsidian::settle_callouts(&mut state.doc, &mut state.starts, source);
    obsidian::merge_containers(&mut state.doc, &mut state.starts);
    definitions.sort_by_key(|definition| definition.3.start);
    for (label, url, title, span) in definitions {
        let ix = state.starts.partition_point(|&start| start <= span.start);
        let (indent, quote) = definition_place(source, &state, ix, span.start);
        state.doc.blocks.insert(
            ix,
            Block {
                kind: BlockKind::LinkDefinition { label, url, title },
                indent,
                quote,
            }
            .into(),
        );
        state.starts.insert(ix, span.start);
    }
    state.doc.renumber();
    (state.doc, state.starts)
}

/// Where a link definition written at `at` stands among the blocks: the
/// indent its line was written at, and the quote of the block before it
/// when its line opens with `>`. A definition has no container events of
/// its own, so its line is the only witness — and it is a good one, since
/// a definition indented past its container is a code block, not one.
fn definition_place(
    source: &str,
    state: &ParseState,
    ix: usize,
    at: usize,
) -> (u8, Option<Quoted>) {
    let line = source[..at].rfind('\n').map_or(0, |newline| newline + 1);
    let prefix = &source[line..at];
    let quoted = prefix.contains('>');
    let spaces = prefix.bytes().take_while(|byte| *byte == b' ').count();
    let previous = ix.checked_sub(1).and_then(|ix| state.doc.blocks.get(ix));
    let ceiling = previous.map_or(0, |block| block.indent + 1);
    let indent = u8::try_from(spaces / 4).unwrap_or(u8::MAX).min(ceiling);
    let quote = quoted
        .then(|| previous.and_then(|block| block.quote.clone()))
        .flatten();
    (indent, quote)
}

/// Accumulates one run of inline content and the marks over it.
#[derive(Default)]
struct TextBuilder {
    text: String,
    marks: Vec<MarkSpan>,
    /// Indices into `marks` for the marks still open, innermost last.
    open: Vec<usize>,
    /// HTML elements still open, innermost last: the name, and the mark
    /// it opened where the safe subset has one. An element with no mark
    /// (unknown, or a link whose URL is refused) is still tracked so its
    /// closing tag is preserved beside its opening one.
    html_open: Vec<(String, Option<usize>)>,
    /// Inside an opaque element (`<script>` and kin): its name, the raw
    /// spelling accumulating, and where its placeholder mark will sit.
    /// Its content is never text.
    opaque: Option<(String, String, usize)>,
}

impl TextBuilder {
    /// Open a mark at the cursor. Marks land in the list in the order they
    /// open, which is outermost first — the ordering [`crate::serialize`] reads
    /// back to reproduce the nesting.
    fn open(&mut self, mark: Mark) {
        let ix = self.marks.len();
        let at = self.text.len();
        self.marks.push(MarkSpan {
            range: at..at,
            mark,
        });
        self.open.push(ix);
    }

    /// Whether anything at all has accumulated — an image with no alt text is
    /// a mark and no text, and still has to close as a block.
    fn is_empty(&self) -> bool {
        self.text.is_empty() && self.marks.is_empty()
    }

    fn close(&mut self) {
        if let Some(ix) = self.open.pop() {
            self.marks[ix].range.end = self.text.len();
        }
    }

    /// A mark that opens and closes around `s` in one event (inline code).
    fn wrap(&mut self, mark: Mark, s: &str) {
        let start = self.text.len();
        self.text.push_str(s);
        self.marks.push(MarkSpan {
            range: start..self.text.len(),
            mark,
        });
    }

    /// Ordinary text, unless an opaque element is swallowing it.
    fn push_text(&mut self, text: &str) {
        match &mut self.opaque {
            Some((_, raw, _)) => raw.push_str(text),
            None => self.text.push_str(text),
        }
    }

    /// A raw HTML tag where inline content goes, read through the safe
    /// subset in [`crate::raw_html`].
    fn html(&mut self, raw: &str) {
        if let Some((name, accumulated, _)) = &mut self.opaque {
            accumulated.push_str(raw);
            let closes =
                crate::raw_html::parse_tag(raw).is_some_and(|tag| tag.closing && &tag.name == name);
            if closes {
                let (_, raw, at) = self.opaque.take().unwrap_or_default();
                self.marks.push(MarkSpan {
                    range: at..at,
                    mark: Mark::Html(raw),
                });
            }
            return;
        }
        let Some(tag) = crate::raw_html::parse_tag(raw) else {
            // An HTML comment, a doctype: preserved, painted nowhere.
            self.raw_mark(raw);
            return;
        };
        if tag.closing {
            self.close_html(&tag.name, raw);
            return;
        }
        match tag.name.as_str() {
            "br" | "wbr" => self.text.push('\n'),
            "hr" => self.text.push_str("\n---\n"),
            "img" => match tag.attr("src").filter(|src| crate::raw_html::safe_url(src)) {
                Some(src) => {
                    let alt = tag.attr("alt").unwrap_or_default().to_string();
                    let src = src.to_string();
                    self.wrap(Mark::Image(src.into()), &alt);
                }
                None => self.raw_mark(raw),
            },
            name if crate::raw_html::is_opaque(name) && !tag.self_closing => {
                self.opaque = Some((name.to_string(), raw.to_string(), self.text.len()));
            }
            name => {
                let mark = match name {
                    "b" | "strong" => Some(Mark::Bold),
                    "i" | "em" => Some(Mark::Italic),
                    "s" | "del" | "strike" => Some(Mark::Strike),
                    "u" | "ins" => Some(Mark::Underline),
                    "sub" => Some(Mark::Subscript),
                    "sup" => Some(Mark::Superscript),
                    "kbd" => Some(Mark::Kbd),
                    "code" => Some(Mark::Code),
                    // `<mark>` is `==highlight==` by another spelling; it
                    // writes back as the Obsidian one where the app
                    // registered it.
                    "mark" => Some(Mark::Custom("highlight".to_string())),
                    "a" => tag
                        .attr("href")
                        .filter(|href| crate::raw_html::safe_url(href))
                        .map(|href| Mark::Link(href.to_string().into())),
                    _ => None,
                };
                let ix = mark.map(|mark| {
                    self.open(mark);
                    self.marks.len() - 1
                });
                if ix.is_none() {
                    self.raw_mark(raw);
                }
                if !tag.self_closing {
                    self.html_open.push((name.to_string(), ix));
                } else if let Some(ix) = ix {
                    self.marks[ix].range.end = self.text.len();
                    self.open.retain(|open| *open != ix);
                }
            }
        }
    }

    /// Preserve a tag exactly as written, painting nothing.
    fn raw_mark(&mut self, raw: &str) {
        let at = self.text.len();
        self.marks.push(MarkSpan {
            range: at..at,
            mark: Mark::Html(raw.to_string()),
        });
    }

    fn close_html(&mut self, name: &str, raw: &str) {
        let Some(at) = self.html_open.iter().rposition(|(open, _)| open == name) else {
            // A closing tag nothing opened: preserved like any unknown.
            self.raw_mark(raw);
            return;
        };
        let drained: Vec<(String, Option<usize>)> = self.html_open.drain(at..).collect();
        for (_, ix) in drained.iter().rev() {
            if let Some(ix) = ix {
                // Close this mark and anything markdown opened inside
                // it: `</b>` ends the bold whatever is still open.
                while let Some(open) = self.open.pop() {
                    self.marks[open].range.end = self.text.len();
                    if open == *ix {
                        break;
                    }
                }
            } else {
                self.raw_mark(raw);
            }
        }
    }

    fn take(&mut self) -> Text {
        // An element left open at the block's end (`<b>bold` with no
        // close) still marks what it held.
        if let Some((_, raw, at)) = self.opaque.take() {
            self.marks.push(MarkSpan {
                range: at..at,
                mark: Mark::Html(raw),
            });
        }
        while let Some(ix) = self.open.pop() {
            self.marks[ix].range.end = self.text.len();
        }
        self.html_open.clear();
        let mut text = normalize(
            &std::mem::take(&mut self.text),
            &std::mem::take(&mut self.marks),
        );
        settle_mentions(&mut text);
        linkify(&mut text);
        text
    }
}
