//! Live preview: the document's own markdown source, decorated in place.
//!
//! The same text [`render_source`] paints, at the same coordinates — block 0,
//! [`Part::Code`], byte offsets into the whole source — with the syntax
//! hidden wherever the selection is not: a heading shows its words at heading
//! size, `**bold**` shows bold, a link shows its label, a task shows its
//! checkbox. The lines the caret or selection touches reveal their raw
//! markdown (syntax faint, content still styled), so what is edited is always
//! what is seen.
//!
//! The bridge between the two texts of a decorated line — the source line and
//! the shorter (or glyph-swapped) line painted for it — is a
//! [`ui::input::Shown`]: every hidden or replaced run of source is one atom
//! in its pairs, recorded with the layout exactly as a mention or a typeset
//! formula records its own. Clicks, caret geometry, row ranges and selection
//! rects therefore resolve through the same mapping the block renderer uses,
//! and a click inside a bullet, a checkbox or a link label lands on the
//! source offset it stands for — which reveals that line raw around the
//! caret.
//!
//! Decoration is a pure function of one line plus its [`Ctx`] (inside a
//! fence, a table row, frontmatter…), so it is unit-tested without a window:
//! shown text, hidden ranges, and offset round-trips through the pairs.
//!
//! Some constructs paint as a thing rather than as decorated text — a
//! diagram fence, a picture or an embed alone on its line. Those are
//! [`super::live_widgets`]' widgets: the fence's opening line carries the
//! widget and its body lines hide, a sole image or embed's line is the
//! widget, and the caret or selection touching the span reveals the
//! source in place of the widget, as it reveals any line's syntax. A
//! press on a widget lands at its span's start through the recorded
//! widget row, so clicking the diagram is how its source is reached.

use super::live_widgets::{Sole, Widget, fence_paints, sole};
use super::*;
use ui::{hover_card::HoverCard, input::overdraw::Layers};

/// What ink a run is set in, resolved against the theme at paint.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Ink {
    #[default]
    Text,
    Muted,
    Faint,
    Accent,
    Code,
    Danger,
    /// A callout's colour class (see [`callout_class`]): the same hues the
    /// block renderer paints callouts in, by type.
    Callout(u8),
    /// A syntax-highlight kind from the installed highlighter, coloured by
    /// the theme's syntax palette at paint.
    Syntax(theme::HighlightKind),
}

impl Ink {
    fn color(self, theme: &Theme) -> Hsla {
        match self {
            Ink::Text => theme.text,
            Ink::Muted => theme.text_muted,
            Ink::Faint => theme.text_faint,
            Ink::Accent => theme.accent,
            Ink::Code => theme.code_text,
            Ink::Danger => theme.danger,
            Ink::Callout(class) => callout_color(class, theme),
            Ink::Syntax(kind) => theme.syntax.color(kind),
        }
    }
}

/// What wash a run sits on, if any.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Bg {
    #[default]
    None,
    Code,
    Highlight,
    /// A tag's chip wash.
    Tag,
}

/// How one run of shown text is set. Pure: no theme, no gpui.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Style {
    bold: bool,
    italic: bool,
    strike: bool,
    mono: bool,
    underline: bool,
    ink: Ink,
    bg: Bg,
}

impl Style {
    /// The same style as syntax: faint, unwashed. What a revealed line's
    /// markers wear, so the content keeps the emphasis the marks describe.
    fn syntax(self) -> Self {
        Self {
            ink: Ink::Faint,
            bg: Bg::None,
            underline: false,
            ..self
        }
    }
}

/// What size a decorated line is set at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Body,
    Heading(u8),
    /// Display math typeset on its first body line: a little larger than
    /// body, as the block renderer's display math stands.
    Math,
    Code,
    /// A fence or math delimiter with nothing to say off-cursor: painted as
    /// a sliver, so the block it opens reads as one block. Revealing the
    /// line (caret or selection on it) restores it at code size.
    Collapsed,
}

/// What band a line paints behind its text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Band {
    #[default]
    None,
    Code,
    /// A callout's tint, in its colour class.
    Callout(u8),
    /// The properties card's wash.
    Properties,
}

/// A callout type's colour class, mirroring the block renderer's
/// `alert_color`: 0 accent, 1 success, 2 busy, 3 warning, 4 danger,
/// 5 muted.
fn callout_class(kind: &str) -> u8 {
    match kind {
        "tip" | "hint" | "success" | "check" | "done" => 1,
        "important" | "question" | "help" | "faq" | "example" | "abstract" | "summary" | "tldr" => {
            2
        }
        "warning" | "caution" | "attention" | "todo" => 3,
        "danger" | "error" | "failure" | "fail" | "missing" | "bug" => 4,
        "quote" | "cite" => 5,
        _ => 0,
    }
}

fn callout_color(class: u8, theme: &Theme) -> Hsla {
    match class {
        1 => theme.success,
        2 => theme.busy,
        3 => theme.warning,
        4 => theme.danger,
        5 => theme.text_muted,
        _ => theme.accent,
    }
}

/// The glyph a callout type paints before its label — the text-face
/// stand-in for the block renderer's Lucide icon, since a decorated line
/// is one text layout.
fn callout_glyph(kind: &str) -> &'static str {
    match kind {
        "abstract" | "summary" | "tldr" => "▤",
        "info" => "ℹ",
        "todo" => "☑",
        "tip" | "hint" => "💡",
        "success" | "check" | "done" => "✓",
        "question" | "help" | "faq" => "?",
        "warning" | "caution" | "attention" => "⚠",
        "failure" | "fail" | "missing" => "✗",
        "danger" | "error" => "⚡",
        "bug" => "🐛",
        "example" => "☰",
        "quote" | "cite" => "❝",
        "important" => "◆",
        _ => "✎",
    }
}

/// One line decorated: the text to paint, its runs, and the atoms mapping it
/// back to the source line. All ranges are line-local byte offsets.
#[derive(Clone, Debug)]
struct Deco {
    text: String,
    runs: Vec<(usize, Style)>,
    pairs: Vec<(Range<usize>, Range<usize>)>,
    kind: Kind,
    band: Band,
    syntax: Option<Rc<FenceInfo>>,
    /// The clickable things on the line — checkboxes and links — in
    /// shown order. See [`LiveHit`].
    hits: Vec<LiveHit>,
}

/// What a fence body line needs to be syntax-highlighted at paint: the
/// fence's language, its whole code (the highlighter parses blocks, not
/// lines), where this line starts in that code, and the opening line's
/// index, which keys the span cache.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct FenceInfo {
    lang: Option<Rc<str>>,
    code: Rc<str>,
    start: usize,
    open_line: usize,
}

/// One piece of a multi-line inline mark on this line: the content range
/// it styles. Its delimiters ride in [`LineInfo::hides`].
#[derive(Clone, Debug, PartialEq, Eq)]
struct MarkPiece {
    range: Range<usize>,
    style: Style,
}

/// What the document pass learned about one line that the line alone
/// cannot say: the multi-line marks crossing it and the source ranges
/// they (or a multi-line comment) hide on it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct LineInfo {
    marks: Vec<MarkPiece>,
    hides: Vec<Range<usize>>,
}

impl LineInfo {
    fn tag(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        for piece in &self.marks {
            piece.range.hash(&mut hasher);
            piece.style.bold.hash(&mut hasher);
            piece.style.italic.hash(&mut hasher);
            piece.style.strike.hash(&mut hasher);
            piece.style.mono.hash(&mut hasher);
            piece.style.underline.hash(&mut hasher);
            // Ink/Bg have no Hash; their discriminants (and a callout
            // class) are what decoration distinguishes.
            match piece.style.ink {
                Ink::Text => 0u8.hash(&mut hasher),
                Ink::Muted => 1u8.hash(&mut hasher),
                Ink::Faint => 2u8.hash(&mut hasher),
                Ink::Accent => 3u8.hash(&mut hasher),
                Ink::Code => 4u8.hash(&mut hasher),
                Ink::Danger => 5u8.hash(&mut hasher),
                Ink::Callout(class) => {
                    6u8.hash(&mut hasher);
                    class.hash(&mut hasher);
                }
                Ink::Syntax(_) => 7u8.hash(&mut hasher),
            }
            match piece.style.bg {
                Bg::None => 0u8.hash(&mut hasher),
                Bg::Code => 1u8.hash(&mut hasher),
                Bg::Highlight => 2u8.hash(&mut hasher),
                Bg::Tag => 3u8.hash(&mut hasher),
            }
        }
        self.hides.hash(&mut hasher);
        hasher.finish()
    }
}

/// A clickable thing live preview paints: a task's checkbox or a link.
///
/// `source` is the whole construct in the markdown (`- [ ]`, the label's
/// brackets and destination, a `#tag`); `shown` is the part of the
/// painted line that takes the click (the checkbox glyph, the label).
/// In [`live_hits`] both are byte ranges over the whole source; the
/// ranges a single decorated line carries are line-local, `shown`
/// indexing that line's painted text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveHit {
    pub source: Range<usize>,
    pub shown: Range<usize>,
    pub kind: LiveHitKind,
}

/// What a [`LiveHit`] does when clicked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LiveHitKind {
    /// A task checkbox: flip the byte at `mark` (the space or `x`
    /// between the brackets, a source offset in the same coordinates
    /// as [`LiveHit::source`]) and nothing else moves.
    Checkbox { checked: bool, mark: usize },
    /// A link, as the URL the block renderer would hand the app: a web
    /// or file destination as written, `wikilink:`/`wikilink-embed:`
    /// for a wikilink, `tag:` for a `#tag`, `footnote:` for a footnote
    /// reference, `#fragment` for a same-note heading link.
    Link { url: String },
}

impl Deco {
    fn shown(&self) -> Shown {
        Shown::new(self.pairs.clone())
    }
}

/// Builds a [`Deco`] left to right. The one rule everything else rests on:
/// source is consumed in order, exactly once — verbatim, hidden, or replaced
/// by a glyph — so the pairs come out in document order and non-overlapping,
/// which is what [`Shown`] requires.
struct Builder {
    text: String,
    runs: Vec<(usize, Style)>,
    pairs: Vec<(Range<usize>, Range<usize>)>,
    hits: Vec<LiveHit>,
    /// The caret or selection is on this line: nothing hides, syntax is
    /// shown faint, and the pairs stay empty (shown text *is* the source).
    revealed: bool,
    /// The multi-line marks crossing this line and the ranges hidden on
    /// it (their delimiters, a comment's span), from the document pass.
    info: LineInfo,
    /// The callout colour class whose body this line is, for its bar.
    callout: Option<u8>,
}

impl Builder {
    fn new(revealed: bool) -> Self {
        Self {
            text: String::new(),
            runs: Vec::new(),
            pairs: Vec::new(),
            hits: Vec::new(),
            revealed,
            info: LineInfo::default(),
            callout: None,
        }
    }

    /// `base` with every multi-line mark covering `at` merged in.
    fn effective(&self, base: Style, at: usize) -> Style {
        let mut style = base;
        for piece in &self.info.marks {
            if piece.range.start <= at && at < piece.range.end {
                style.bold |= piece.style.bold;
                style.italic |= piece.style.italic;
                style.strike |= piece.style.strike;
                style.mono |= piece.style.mono;
                style.underline |= piece.style.underline;
                if piece.style.bg != Bg::None {
                    style.bg = piece.style.bg;
                }
                if piece.style.ink != Ink::Text {
                    style.ink = piece.style.ink;
                }
            }
        }
        style
    }

    /// The hidden range starting exactly at `at`, if the document pass
    /// put one there (a multi-line mark's delimiter, a comment's span).
    fn hide_at(&self, at: usize) -> Option<Range<usize>> {
        self.info
            .hides
            .iter()
            .find(|range| range.start == at && !range.is_empty())
            .cloned()
    }

    /// Whether a mark piece starts or ends at `at` — where a plain run
    /// must split so each side wears its own style.
    fn boundary(&self, at: usize) -> bool {
        self.info
            .marks
            .iter()
            .any(|piece| piece.range.start == at || piece.range.end == at)
    }

    /// Record a clickable thing. An outer construct recorded after its
    /// label was painted (a link around a `#tag` in its label) takes
    /// the click from anything it covers, the way the block renderer
    /// gives the whole label to the link.
    fn hit(&mut self, source: Range<usize>, shown: Range<usize>, kind: LiveHitKind) {
        if shown.is_empty() {
            return;
        }
        self.hits
            .retain(|held| held.shown.end <= shown.start || held.shown.start >= shown.end);
        self.hits.push(LiveHit {
            source,
            shown,
            kind,
        });
        self.hits.sort_by_key(|hit| hit.shown.start);
    }

    /// Paint `piece` as shown text. Not source: the caller records the atom.
    fn push(&mut self, piece: &str, style: Style) {
        if piece.is_empty() {
            return;
        }
        self.text.push_str(piece);
        match self.runs.last_mut() {
            Some((len, held)) if *held == style => *len += piece.len(),
            _ => self.runs.push((piece.len(), style)),
        }
    }

    /// Source shown as itself. No atom: the shift the surrounding atoms
    /// leave behind already places it.
    fn verbatim(&mut self, src: &str, range: Range<usize>, style: Style) {
        self.push(&src[range], style);
    }

    /// Source not shown — a marker, a destination, a delimiter. Revealed, it
    /// shows faint instead.
    fn hide(&mut self, src: &str, range: Range<usize>, style: Style) {
        if range.is_empty() {
            return;
        }
        if self.revealed {
            self.verbatim(src, range, style.syntax());
        } else {
            let at = self.text.len();
            self.pairs.push((range, at..at));
        }
    }

    /// Source shown as something else — a bullet for `-`, a checkbox for
    /// `- [ ]`, a rule for `---`. Revealed, the source shows faint.
    fn replace(&mut self, src: &str, range: Range<usize>, display: &str, style: Style) {
        if self.revealed {
            self.verbatim(src, range, style.syntax());
            return;
        }
        let from = self.text.len();
        self.push(display, style);
        self.pairs.push((range, from..self.text.len()));
    }

    fn finish(self, kind: Kind, band: Band) -> Deco {
        Deco {
            text: self.text,
            runs: self.runs,
            pairs: self.pairs,
            kind,
            band,
            syntax: None,
            hits: self.hits,
        }
    }
}

/// Where a line sits in the document, for the decorations a line cannot
/// decide alone: a `#` inside a fence is code, a pipe row is a table only
/// under its delimiter row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Ctx {
    Normal,
    /// A fence's opening line; the range is its info string's first word
    /// within the line (empty when it has none).
    FenceOpen(Range<usize>),
    FenceBody(Rc<FenceInfo>),
    FenceClose,
    MathOpen,
    /// A display-math body line. The first paints the whole formula
    /// typeset; the rest collapse (revealing any line of the block
    /// reveals them all raw).
    MathBody(Rc<MathInfo>),
    MathClose,
    /// The `---` opening YAML frontmatter: the properties card's head.
    FrontOpen,
    Frontmatter,
    /// The `---`/`...` closing frontmatter.
    FrontClose,
    /// A quote line under a callout's title, in the callout's colour
    /// class: decorated as a quote, banded as the callout it belongs to.
    CalloutBody(u8),
    /// A lazy blockquote continuation: paragraph text with no `>` of its
    /// own, still inside the quote (or callout, by class) above it.
    QuoteLazy(Option<u8>),
    /// A setext heading's text line, at its level (1 for `===`, 2 `---`).
    SetextHeading(u8),
    /// A setext heading's underline: hidden unless the caret is on it.
    SetextUnderline,
    /// An indented code block line (four spaces or a tab, where a
    /// paragraph is not being continued).
    IndentedCode,
    /// A line wholly inside a `%%comment%%`: collapsed unless revealed.
    CommentBody,
    /// A `<script>`/`<style>` line: inert, collapsed unless revealed.
    HtmlHidden,
    /// A footnote definition's indented continuation.
    FootnoteBody,
    /// A table's header row, with the table's shape.
    TableHeader(Rc<TableShape>),
    TableDelim,
    /// A table body row: the shape, and the row's index among body rows
    /// (what zebra striping reads).
    TableRow(Rc<TableShape>, usize),
}

/// A table's columns as live preview paints them: each column's widest
/// shown cell in characters (marks hidden, so `**bold**` measures four)
/// and the alignment its delimiter cell declared.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TableShape {
    widths: Vec<usize>,
    aligns: Vec<Align>,
}

impl TableShape {
    fn align(&self, column: usize) -> Align {
        self.aligns.get(column).copied().unwrap_or_default()
    }
}

/// A display-math block's TeX, joined over its body lines, and whether
/// this line is the first of them.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct MathInfo {
    tex: Rc<str>,
    first: bool,
}

/// A callout's span of lines, for folding: its title line, its body
/// lines, and its fold marker (`Some(true)` starts collapsed).
#[derive(Clone)]
struct CalloutSpan {
    body: Range<usize>,
    fold: Option<bool>,
}

/// Everything the document pass decides: each line's context and
/// [`LineInfo`], the callouts (for folding), and the display-math blocks'
/// line ranges (revealing one line of a formula reveals it whole).
struct Analysis {
    ctxs: Vec<Ctx>,
    infos: Vec<LineInfo>,
    callouts: Vec<CalloutSpan>,
    math: Vec<Range<usize>>,
}

impl Ctx {
    /// What distinguishes this context in a column height key, beyond the
    /// line's own text: the same line paints at another height inside a
    /// fence than out of one.
    fn tag(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        match self {
            Ctx::Normal => 0u8.hash(&mut hasher),
            Ctx::FenceOpen(lang) => {
                1u8.hash(&mut hasher);
                lang.hash(&mut hasher);
            }
            Ctx::FenceBody(info) => {
                2u8.hash(&mut hasher);
                info.lang.hash(&mut hasher);
                info.start.hash(&mut hasher);
                info.open_line.hash(&mut hasher);
                info.code.hash(&mut hasher);
            }
            Ctx::FenceClose => 3u8.hash(&mut hasher),
            Ctx::MathOpen => 4u8.hash(&mut hasher),
            Ctx::MathBody(info) => {
                5u8.hash(&mut hasher);
                info.tex.hash(&mut hasher);
                info.first.hash(&mut hasher);
            }
            Ctx::MathClose => 6u8.hash(&mut hasher),
            Ctx::FrontOpen => 7u8.hash(&mut hasher),
            Ctx::Frontmatter => 8u8.hash(&mut hasher),
            Ctx::TableHeader(shape) => {
                9u8.hash(&mut hasher);
                shape.widths.hash(&mut hasher);
                shape.aligns.hash(&mut hasher);
            }
            Ctx::TableDelim => 10u8.hash(&mut hasher),
            Ctx::TableRow(shape, row) => {
                11u8.hash(&mut hasher);
                shape.widths.hash(&mut hasher);
                shape.aligns.hash(&mut hasher);
                // Zebra parity is paint, not height, but it is part of
                // what distinguishes one row's element from another's.
                (row % 2).hash(&mut hasher);
            }
            Ctx::CalloutBody(class) => {
                12u8.hash(&mut hasher);
                class.hash(&mut hasher);
            }
            Ctx::QuoteLazy(class) => {
                13u8.hash(&mut hasher);
                class.hash(&mut hasher);
            }
            Ctx::SetextHeading(level) => {
                14u8.hash(&mut hasher);
                level.hash(&mut hasher);
            }
            Ctx::SetextUnderline => 15u8.hash(&mut hasher),
            Ctx::IndentedCode => 16u8.hash(&mut hasher),
            Ctx::CommentBody => 17u8.hash(&mut hasher),
            Ctx::HtmlHidden => 18u8.hash(&mut hasher),
            Ctx::FootnoteBody => 19u8.hash(&mut hasher),
            Ctx::FrontClose => 20u8.hash(&mut hasher),
        }
        hasher.finish()
    }
}

/// The context of every line, in one pass. Fences, display math and
/// frontmatter are state; a table is recognised by its delimiter row and
/// measured before its rows are assigned, so cells can pad to a column.
#[cfg(test)]
fn contexts(lines: &[&str]) -> Vec<Ctx> {
    analyze(lines).ctxs
}

/// The whole document pass: contexts, multi-line marks and comments,
/// callout spans and math blocks. See [`contexts`].
fn analyze(lines: &[&str]) -> Analysis {
    let mut out: Vec<Ctx> = Vec::with_capacity(lines.len());
    let mut infos: Vec<LineInfo> = vec![LineInfo::default(); lines.len()];
    let mut callouts: Vec<CalloutSpan> = Vec::new();
    let mut math_blocks: Vec<Range<usize>> = Vec::new();
    let mut fence: Option<(u8, usize, usize, Option<Rc<str>>)> = None;
    let mut math: Option<usize> = None;
    // Frontmatter only when it closes: a document opening with a rule and
    // never closing it is a rule and prose, not properties.
    let mut frontmatter = lines.first().is_some_and(|line| line.trim_end() == "---")
        && lines[1..]
            .iter()
            .any(|line| matches!(line.trim_end(), "---" | "..."));
    // The callout being read: colour class, fold, title line.
    let mut callout: Option<(u8, Option<bool>, usize)> = None;
    let mut comment = false;
    let mut html_hidden: Option<&'static str> = None;
    // The previous line was a quote (or its lazy continuation), and the
    // callout class it belonged to, if any.
    let mut prev_quote: Option<Option<u8>> = None;
    let mut prev_footnote = false;
    // An indented line here would be code, not a paragraph continuing:
    // after a blank, a heading, a rule, a fence, or more indented code.
    let mut indent_is_code = true;
    // The contiguous paragraph lines a setext underline could head.
    let mut para: Vec<usize> = Vec::new();
    let mut ix = 0;
    while ix < lines.len() {
        let line = lines[ix];
        if frontmatter {
            if ix > 0 && matches!(line.trim_end(), "---" | "...") {
                out.push(Ctx::FrontClose);
                frontmatter = false;
            } else if ix == 0 {
                out.push(Ctx::FrontOpen);
            } else {
                out.push(Ctx::Frontmatter);
            }
            ix += 1;
            continue;
        }
        if let Some((marker, count, open, lang)) = &fence {
            if fence_close(line, *marker, *count) {
                patch_fence(&mut out, lines, *open, ix, lang.clone());
                out.push(Ctx::FenceClose);
                fence = None;
                indent_is_code = true;
            } else {
                out.push(Ctx::FenceBody(Rc::new(FenceInfo {
                    lang: None,
                    code: Rc::from(""),
                    start: 0,
                    open_line: *open,
                })));
            }
            para.clear();
            prev_quote = None;
            prev_footnote = false;
            ix += 1;
            continue;
        }
        if let Some(open) = math {
            if line.trim() == "$$" {
                patch_math(&mut out, lines, open, ix);
                out.push(Ctx::MathClose);
                math_blocks.push(open..ix + 1);
                math = None;
                indent_is_code = true;
            } else {
                out.push(Ctx::MathBody(Rc::new(MathInfo {
                    tex: Rc::from(""),
                    first: false,
                })));
            }
            para.clear();
            prev_quote = None;
            prev_footnote = false;
            ix += 1;
            continue;
        }
        if comment {
            match comment_positions(line).first() {
                Some(&close) => {
                    infos[ix].hides.push(0..close + 2);
                    // The rest of the line is prose again — and may open
                    // another comment of its own.
                    out.push(Ctx::Normal);
                    comment = note_comment_open(line, close + 2, &mut infos[ix]);
                    para.clear();
                    prev_quote = None;
                    prev_footnote = false;
                    indent_is_code = line.trim().is_empty();
                }
                None => out.push(Ctx::CommentBody),
            }
            ix += 1;
            continue;
        }
        if let Some(tag) = html_hidden {
            let close = format!("</{tag}>");
            match line.to_ascii_lowercase().find(&close) {
                Some(at) if line[at + close.len()..].trim().is_empty() => {
                    out.push(Ctx::HtmlHidden);
                    html_hidden = None;
                }
                Some(at) => {
                    infos[ix].hides.push(0..at + close.len());
                    out.push(Ctx::Normal);
                    html_hidden = None;
                }
                None => out.push(Ctx::HtmlHidden),
            }
            para.clear();
            prev_quote = None;
            prev_footnote = false;
            ix += 1;
            continue;
        }
        if let Some((marker, count, lang)) = fence_open(line) {
            end_callout(&mut callout, &mut callouts, ix);
            let language: Option<Rc<str>> =
                (!line[lang.clone()].is_empty()).then(|| Rc::from(&line[lang.clone()]));
            out.push(Ctx::FenceOpen(lang));
            fence = Some((marker, count, ix, language));
            para.clear();
            prev_quote = None;
            prev_footnote = false;
            indent_is_code = false;
            ix += 1;
            continue;
        }
        if line.trim() == "$$" {
            end_callout(&mut callout, &mut callouts, ix);
            out.push(Ctx::MathOpen);
            math = Some(ix);
            para.clear();
            prev_quote = None;
            prev_footnote = false;
            indent_is_code = false;
            ix += 1;
            continue;
        }
        if line.contains('|') && lines.get(ix + 1).is_some_and(|next| is_table_delim(next)) {
            let mut rows = vec![ix];
            let mut next = ix + 2;
            while next < lines.len() && lines[next].contains('|') && !lines[next].trim().is_empty()
            {
                rows.push(next);
                next += 1;
            }
            end_callout(&mut callout, &mut callouts, ix);
            let shape = Rc::new(TableShape {
                widths: table_widths(lines, &rows),
                aligns: table_aligns(lines[ix + 1]),
            });
            out.push(Ctx::TableHeader(shape.clone()));
            out.push(Ctx::TableDelim);
            for row in 0..rows.len() - 1 {
                out.push(Ctx::TableRow(shape.clone(), row));
            }
            para.clear();
            prev_quote = None;
            prev_footnote = false;
            indent_is_code = true;
            ix = next;
            continue;
        }
        // A script or style block opening here hides until its close.
        if let Some(tag) = html_block_tag(line) {
            end_callout(&mut callout, &mut callouts, ix);
            out.push(Ctx::HtmlHidden);
            html_hidden = Some(tag);
            para.clear();
            prev_quote = None;
            prev_footnote = false;
            ix += 1;
            continue;
        }
        // A setext underline under a paragraph heads it. (The typing-side
        // conversion lives on its own branch; this is decoration only.)
        if let Some(level) = setext_level(line)
            && !para.is_empty()
        {
            for &head in &para {
                out[head] = Ctx::SetextHeading(level);
            }
            out.push(Ctx::SetextUnderline);
            para.clear();
            prev_quote = None;
            prev_footnote = false;
            indent_is_code = true;
            ix += 1;
            continue;
        }
        // Indented code, or a footnote's continuation. A list item's own
        // indentation is the list's, which the paragraph state already
        // excludes: `indent_is_code` is false after a list line.
        if indented(line) && (prev_footnote || indent_is_code) {
            out.push(if prev_footnote {
                Ctx::FootnoteBody
            } else {
                Ctx::IndentedCode
            });
            para.clear();
            prev_quote = None;
            indent_is_code = true;
            ix += 1;
            continue;
        }
        let quote = quote_content(line);
        if let Some(content) = quote {
            if let Some((class, _, _)) = callout {
                out.push(Ctx::CalloutBody(class));
                prev_quote = Some(Some(class));
            } else if let Some((kind, fold)) = callout_kind(line) {
                let class = callout_class(&kind);
                callout = Some((class, fold, ix));
                out.push(Ctx::Normal);
                prev_quote = Some(Some(class));
            } else {
                out.push(Ctx::Normal);
                prev_quote = Some(None);
            }
            let _ = content;
            para.clear();
            prev_footnote = false;
            indent_is_code = false;
        } else if line.trim().is_empty() {
            end_callout(&mut callout, &mut callouts, ix);
            out.push(Ctx::Normal);
            para.clear();
            prev_quote = None;
            prev_footnote = false;
            indent_is_code = true;
        } else if let Some(class) = prev_quote.filter(|_| is_para_line(line)) {
            // Lazy continuation: still inside the quote above.
            out.push(Ctx::QuoteLazy(class));
            para.clear();
            prev_footnote = false;
            indent_is_code = false;
        } else {
            end_callout(&mut callout, &mut callouts, ix);
            out.push(Ctx::Normal);
            prev_quote = None;
            prev_footnote = footnote_def(line, 0..line.len()).is_some();
            indent_is_code = heading_level(line).is_some() || is_rule(line.trim_start_matches(' '));
            if is_para_line(line) {
                para.push(ix);
            } else {
                para.clear();
            }
        }
        // An unpaired %% on a prose line opens a comment over the lines
        // below; its span on this line hides through the line info.
        if matches!(
            out[ix],
            Ctx::Normal | Ctx::CalloutBody(_) | Ctx::QuoteLazy(_)
        ) {
            comment = note_comment_open(line, 0, &mut infos[ix]);
        }
        ix += 1;
    }
    if let Some((_, _, open, lang)) = fence {
        patch_fence(&mut out, lines, open, lines.len(), lang);
    }
    if let Some(open) = math {
        patch_math(&mut out, lines, open, lines.len());
        math_blocks.push(open..lines.len());
    }
    end_callout(&mut callout, &mut callouts, lines.len());
    multiline_marks(lines, &out, &mut infos);
    Analysis {
        ctxs: out,
        infos,
        callouts,
        math: math_blocks,
    }
}

/// Close the callout being read, if any, at line `end`.
fn end_callout(
    callout: &mut Option<(u8, Option<bool>, usize)>,
    callouts: &mut Vec<CalloutSpan>,
    end: usize,
) {
    if let Some((_, fold, title)) = callout.take() {
        callouts.push(CalloutSpan {
            body: title + 1..end,
            fold,
        });
    }
}

/// Fill a fence's body contexts with the highlight source they share:
/// the joined code and each line's offset in it.
fn patch_fence(out: &mut [Ctx], lines: &[&str], open: usize, close: usize, lang: Option<Rc<str>>) {
    let code: Rc<str> = Rc::from(lines[open + 1..close].join("\n").as_str());
    let mut start = 0;
    for body in open + 1..close {
        out[body] = Ctx::FenceBody(Rc::new(FenceInfo {
            lang: lang.clone(),
            code: code.clone(),
            start,
            open_line: open,
        }));
        start += lines[body].len() + 1;
    }
}

/// Fill a math block's body contexts with its joined TeX.
fn patch_math(out: &mut [Ctx], lines: &[&str], open: usize, close: usize) {
    let tex: Rc<str> = Rc::from(lines[open + 1..close].join("\n").trim());
    for (nth, body) in (open + 1..close).enumerate() {
        out[body] = Ctx::MathBody(Rc::new(MathInfo {
            tex: tex.clone(),
            first: nth == 0,
        }));
    }
}

/// Whether a line is indented code's shape: a tab or four spaces.
fn indented(line: &str) -> bool {
    line.starts_with('\t') || line.starts_with("    ")
}

/// A setext underline's level: `===` heads at 1, `---` at 2, up to three
/// spaces in and nothing after.
fn setext_level(line: &str) -> Option<u8> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let rest = line[indent..].trim_end_matches([' ', '\t']);
    if !rest.is_empty() && rest.bytes().all(|b| b == b'=') {
        Some(1)
    } else if !rest.is_empty() && rest.bytes().all(|b| b == b'-') {
        Some(2)
    } else {
        None
    }
}

/// Whether a line is paragraph text a setext underline could head, or a
/// lazy quote continuation: not blank, heading, rule, quote, list item,
/// footnote definition or indented code.
fn is_para_line(line: &str) -> bool {
    let indent = line.len() - line.trim_start_matches(' ').len();
    !line.trim().is_empty()
        && indent < 4
        && heading_level(line).is_none()
        && !is_rule(line.trim_start_matches(' '))
        && quote_content(line).is_none()
        && list_item(line, indent..line.len()).is_none()
        && footnote_def(line, indent..line.len()).is_none()
        && setext_level(line).is_none()
}

/// Where a quote line's content begins, after its `>` markers, if it is
/// one (up to three spaces in).
fn quote_content(line: &str) -> Option<usize> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 || !line[indent..].starts_with('>') {
        return None;
    }
    let mut pos = indent;
    while line[pos..].starts_with('>') {
        pos += 1;
        if line[pos..].starts_with(' ') {
            pos += 1;
        }
    }
    Some(pos)
}

/// A callout title line's type and fold marker, if it opens one.
fn callout_kind(line: &str) -> Option<(String, Option<bool>)> {
    let content = quote_content(line)?;
    let (_, _, kind, fold) = callout_label(line, content..line.len())?;
    Some((kind, fold))
}

/// A `<script>`/`<style>` block opening on this line with no close on it:
/// the tag whose close ends the hidden run.
fn html_block_tag(line: &str) -> Option<&'static str> {
    let lower = line.trim_start().to_ascii_lowercase();
    for tag in ["script", "style"] {
        if lower.starts_with(&format!("<{tag}"))
            && lower[tag.len() + 1..].starts_with(['>', ' ', '\t'])
            && !lower.contains(&format!("</{tag}>"))
        {
            return Some(tag);
        }
    }
    None
}

/// The `%%` positions in a line, skipping escapes and code spans — a
/// comment marker in backticks comments nothing.
fn comment_positions(line: &str) -> Vec<usize> {
    let bytes = line.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 2,
            b'`' => {
                let ticks = bytes[at..].iter().take_while(|&&c| c == b'`').count();
                match find_ticks(line, at + ticks, line.len(), ticks) {
                    Some(close) => at = close + ticks,
                    None => at += ticks,
                }
            }
            b'%' if bytes.get(at + 1) == Some(&b'%') => {
                out.push(at);
                at += 2;
            }
            _ => at += 1,
        }
    }
    out
}

/// Note an unpaired `%%` at or after `from` on this line: its span to
/// the line's end hides, and the comment continues below. Answers
/// whether a comment is now open.
fn note_comment_open(line: &str, from: usize, info: &mut LineInfo) -> bool {
    let positions: Vec<usize> = comment_positions(line)
        .into_iter()
        .filter(|at| *at >= from)
        .collect();
    if positions.len() % 2 == 1 {
        let open = positions[positions.len() - 1];
        info.hides.push(open..line.len());
        true
    } else {
        false
    }
}

/// Multi-line inline marks: `**bold` opened on one line and closed on a
/// later line of the same paragraph (likewise `*`, `__`, `~~`, `==` and
/// code spans) styles every line it crosses, its delimiters hiding on
/// the lines they sit on. The scan runs over each paragraph's lines
/// joined, with a delimiter stack; single-line marks are left to the
/// line's own inline pass, so only spans that cross a line boundary
/// land in the [`LineInfo`]s. Revealing any one spanned line shows that
/// line's syntax faint while the rest stay decorated.
fn multiline_marks(lines: &[&str], ctxs: &[Ctx], infos: &mut [LineInfo]) {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Delim {
        Star(u8),
        Under(u8),
        Strike,
        Highlight,
    }
    impl Delim {
        fn style(self) -> Style {
            match self {
                Delim::Star(len) | Delim::Under(len) => Style {
                    bold: len >= 2,
                    italic: len % 2 == 1,
                    ..Style::default()
                },
                Delim::Strike => Style {
                    strike: true,
                    ink: Ink::Muted,
                    ..Style::default()
                },
                Delim::Highlight => Style {
                    bg: Bg::Highlight,
                    ..Style::default()
                },
            }
        }
    }
    let eligible = |ix: usize| -> bool {
        let line = lines[ix];
        match &ctxs[ix] {
            Ctx::CalloutBody(_) | Ctx::QuoteLazy(_) => !line.trim().is_empty(),
            Ctx::Normal => {
                if line.trim().is_empty() || heading_level(line).is_some() {
                    return false;
                }
                if let Some(content) = quote_content(line) {
                    return !line[content..].trim().is_empty();
                }
                let indent = line.len() - line.trim_start_matches(' ').len();
                is_para_line(line) || list_item(line, indent..line.len()).is_some()
            }
            _ => false,
        }
    };
    let mut ix = 0;
    while ix < lines.len() {
        if !eligible(ix) {
            ix += 1;
            continue;
        }
        // One paragraph run: eligible lines until a blank or block line,
        // breaking before each new list item (a mark does not cross
        // from one item into the next).
        let start = ix;
        ix += 1;
        while ix < lines.len() && eligible(ix) {
            let line = lines[ix];
            let indent = line.len() - line.trim_start_matches(' ').len();
            if matches!(ctxs[ix], Ctx::Normal)
                && quote_content(line).is_none()
                && list_item(line, indent..line.len()).is_some()
            {
                break;
            }
            ix += 1;
        }
        let run = start..ix;
        if run.len() < 2 {
            continue;
        }
        let text = lines[run.clone()].join("\n");
        let mut starts = Vec::with_capacity(run.len());
        let mut at = 0;
        for line in &lines[run.clone()] {
            starts.push(at);
            at += line.len() + 1;
        }
        let bytes = text.as_bytes();
        // (kind, opener start, content start)
        let mut stack: Vec<(Delim, usize, usize)> = Vec::new();
        let mut spans: Vec<(Range<usize>, Range<usize>, Range<usize>, Style)> = Vec::new();
        let mut pos = 0;
        while pos < bytes.len() {
            let byte = bytes[pos];
            if byte == b'\\' {
                // Skip the escaped character whole: stepping one byte
                // into a multi-byte character would leave `pos` off a
                // char boundary for the slices below.
                pos += 1 + text[pos + 1..].chars().next().map_or(0, char::len_utf8);
                continue;
            }
            if byte == b'`' {
                let ticks = bytes[pos..].iter().take_while(|&&c| c == b'`').count();
                match find_ticks(&text, pos + ticks, text.len(), ticks) {
                    Some(close) => {
                        if text[pos..close].contains('\n') {
                            spans.push((
                                pos..pos + ticks,
                                pos + ticks..close,
                                close..close + ticks,
                                Style {
                                    mono: true,
                                    ink: Ink::Code,
                                    bg: Bg::Code,
                                    ..Style::default()
                                },
                            ));
                        }
                        pos = close + ticks;
                    }
                    None => pos += ticks,
                }
                continue;
            }
            if text[pos..].starts_with("%%") {
                // Comment content styles nothing; the comment itself is
                // the contexts pass's business.
                match text[pos + 2..].find("%%") {
                    Some(close) => pos += 2 + close + 2,
                    None => break,
                }
                continue;
            }
            if byte == b'$' {
                // Math content is literal TeX — but currency is not
                // math, so only skip a span that could be a formula.
                let dollars = if text[pos..].starts_with("$$") { 2 } else { 1 };
                let content = pos + dollars;
                match text[content..].find('$') {
                    Some(close)
                        if close > 0
                            && !text[content..content + close].starts_with(char::is_whitespace)
                            && !text[content..content + close].ends_with(char::is_whitespace)
                            && !text[content + close + 1..]
                                .chars()
                                .next()
                                .is_some_and(|c| c.is_ascii_digit()) =>
                    {
                        pos = content + close + dollars;
                    }
                    _ => pos += dollars,
                }
                continue;
            }
            let (delim, len) = match byte {
                b'*' | b'_' => {
                    let run_len = bytes[pos..]
                        .iter()
                        .take_while(|&&c| c == byte)
                        .count()
                        .min(3);
                    (
                        if byte == b'*' {
                            Delim::Star(run_len as u8)
                        } else {
                            Delim::Under(run_len as u8)
                        },
                        run_len,
                    )
                }
                b'~' if text[pos..].starts_with("~~") => (Delim::Strike, 2),
                b'=' if text[pos..].starts_with("==") => (Delim::Highlight, 2),
                _ => {
                    pos += text[pos..].chars().next().map_or(1, char::len_utf8);
                    continue;
                }
            };
            let before = text[..pos].chars().next_back();
            let after = text[pos + len..].chars().next();
            let mut can_open = after.is_some_and(|c| !c.is_whitespace());
            let mut can_close = before.is_some_and(|c| !c.is_whitespace());
            if matches!(delim, Delim::Under(_)) {
                // Underscores do not open or close inside a word.
                can_open &= !before.is_some_and(|c| c.is_alphanumeric());
                can_close &= !after.is_some_and(|c| c.is_alphanumeric());
            }
            let matched = can_close
                && stack.last().is_some_and(|(kind, open, content)| {
                    *kind == delim
                        && valid_content(&text, *content..pos)
                        && !text[*open..pos].contains("\n\n")
                });
            if matched {
                let (_, open, content) = stack.pop().unwrap_or((delim, pos, pos));
                if text[open..pos].contains('\n') {
                    spans.push((open..content, content..pos, pos..pos + len, delim.style()));
                }
            } else if can_open {
                stack.push((delim, pos, pos + len));
            }
            pos += len;
        }
        // Land each span on the lines it crosses.
        let locate = |offset: usize| -> (usize, usize) {
            let line = starts.partition_point(|&start| start <= offset) - 1;
            (run.start + line, offset - starts[line])
        };
        for (open, content, close, style) in spans {
            let (open_line, open_at) = locate(open.start);
            infos[open_line].hides.push(open_at..open_at + open.len());
            let (close_line, close_at) = locate(close.start);
            infos[close_line]
                .hides
                .push(close_at..close_at + close.len());
            for (nth, &line_start) in starts.iter().enumerate() {
                let line_end = line_start + lines[run.start + nth].len();
                let from = content.start.max(line_start);
                let to = content.end.min(line_end);
                if from < to {
                    infos[run.start + nth].marks.push(MarkPiece {
                        range: from - line_start..to - line_start,
                        style,
                    });
                }
            }
        }
    }
    for info in infos.iter_mut() {
        info.marks
            .sort_by_key(|piece| (piece.range.start, piece.range.end));
        info.hides.sort_by_key(|range| (range.start, range.end));
        info.hides.dedup();
    }
}

/// A fence opening: up to three spaces, three or more backticks or tildes,
/// then an info string whose first word is the language. A backtick fence's
/// info string may not itself hold a backtick (CommonMark).
fn fence_open(line: &str) -> Option<(u8, usize, Range<usize>)> {
    let bytes = line.as_bytes();
    let indent = bytes.iter().take_while(|&&b| b == b' ').count();
    if indent > 3 {
        return None;
    }
    let marker = *bytes.get(indent)?;
    if marker != b'`' && marker != b'~' {
        return None;
    }
    let count = bytes[indent..].iter().take_while(|&&b| b == marker).count();
    if count < 3 {
        return None;
    }
    let info = indent + count;
    if marker == b'`' && line[info..].contains('`') {
        return None;
    }
    let rest = &line[info..];
    let lead = rest.len() - rest.trim_start().len();
    let lang = rest[lead..]
        .split_whitespace()
        .next()
        .map_or(info + lead..info + lead, |word| {
            info + lead..info + lead + word.len()
        });
    Some((marker, count, lang))
}

/// A fence closing: the same marker, at least as many, nothing after.
fn fence_close(line: &str, marker: u8, count: usize) -> bool {
    let bytes = line.as_bytes();
    let indent = bytes.iter().take_while(|&&b| b == b' ').count();
    if indent > 3 || bytes.get(indent) != Some(&marker) {
        return false;
    }
    let held = bytes[indent..].iter().take_while(|&&b| b == marker).count();
    held >= count && line[indent + held..].trim().is_empty()
}

/// A table delimiter row: pipes, dashes, colons and spaces, at least one
/// dash run, and no other character.
fn is_table_delim(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.contains('-')
        && trimmed.contains('|')
        && trimmed
            .chars()
            .all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
        && trimmed
            .split('|')
            .filter(|cell| !cell.trim().is_empty())
            .all(|cell| {
                let cell = cell.trim().trim_start_matches(':').trim_end_matches(':');
                !cell.is_empty() && cell.chars().all(|c| c == '-')
            })
}

/// The cell ranges of a table row: split on unescaped pipes outside code
/// spans, dropping the empty segment a leading or trailing pipe leaves.
fn table_cells(line: &str) -> Vec<Range<usize>> {
    let bytes = line.as_bytes();
    let mut cells = Vec::new();
    let mut start = 0;
    let mut ticks = 0usize;
    let mut ix = 0;
    while ix < bytes.len() {
        match bytes[ix] {
            b'\\' => ix += 1,
            b'`' => ticks = if ticks == 0 { 1 } else { 0 },
            b'|' if ticks == 0 => {
                cells.push(start..ix);
                start = ix + 1;
            }
            _ => {}
        }
        ix += 1;
    }
    cells.push(start..line.len());
    if cells.len() > 1 && line[cells[0].clone()].trim().is_empty() {
        cells.remove(0);
    }
    if cells.len() > 1 && line[cells[cells.len() - 1].clone()].trim().is_empty() {
        cells.pop();
    }
    cells
}

/// The alignments a delimiter row declares, one per cell: `:---` left,
/// `---:` right, `:---:` centre, `---` the default (left).
fn table_aligns(delim: &str) -> Vec<Align> {
    table_cells(delim)
        .iter()
        .map(|cell| {
            let cell = delim[cell.clone()].trim();
            match (cell.starts_with(':'), cell.ends_with(':')) {
                (true, true) => Align::Center,
                (false, true) => Align::Right,
                _ => Align::Left,
            }
        })
        .collect()
}

/// How wide a cell paints, in characters of its shown text — its marks
/// hidden, so `**bold**` and `[label](url)` measure what is read, not
/// what is written.
fn shown_cell_width(line: &str, cell: Range<usize>) -> usize {
    let mut scratch = Builder::new(false);
    inline(&mut scratch, line, cell, Style::default());
    scratch.text.chars().count()
}

/// Each column's width over `rows`, in characters of shown cell text,
/// capped so one long cell cannot push the rest of the table off the
/// page; a wider cell wraps inside its column instead.
fn table_widths(lines: &[&str], rows: &[usize]) -> Vec<usize> {
    let mut widths: Vec<usize> = Vec::new();
    for &row in rows {
        for (col, cell) in table_cells(lines[row]).iter().enumerate() {
            let trimmed = trim_range(lines[row], cell.clone());
            let width = shown_cell_width(lines[row], trimmed).min(48);
            match widths.get_mut(col) {
                Some(held) => *held = (*held).max(width),
                None => widths.push(width),
            }
        }
    }
    widths
}

/// Decorate one line with no document context beyond its [`Ctx`].
#[cfg(test)]
fn decorate(line: &str, ctx: &Ctx, revealed: bool) -> Deco {
    decorate_with(line, ctx, &LineInfo::default(), revealed)
}

/// Decorate one line. Pure: the same line, context, info and reveal
/// always give the same [`Deco`], and the pairs map every shown offset
/// back to the source offset it stands for.
fn decorate_with(line: &str, ctx: &Ctx, info: &LineInfo, revealed: bool) -> Deco {
    let mut b = Builder::new(revealed);
    b.info = info.clone();
    let whole = 0..line.len();
    let mono = Style {
        mono: true,
        ink: Ink::Code,
        ..Style::default()
    };
    let mut syntax = None;
    let (kind, band) = match ctx {
        Ctx::FenceOpen(lang) => {
            let language = &line[lang.clone()];
            if revealed {
                b.verbatim(
                    line,
                    whole,
                    Style {
                        ink: Ink::Muted,
                        ..mono
                    },
                );
                (Kind::Code, Band::Code)
            } else if language.eq_ignore_ascii_case("mermaid") {
                // The diagram itself is a painted fence's job; live preview
                // labels the block and keeps its source editable below.
                b.replace(
                    line,
                    whole,
                    "◇ Mermaid diagram",
                    Style {
                        bold: true,
                        ink: Ink::Accent,
                        ..Style::default()
                    },
                );
                (Kind::Body, Band::Code)
            } else if language.is_empty() {
                b.hide(line, whole, mono);
                (Kind::Collapsed, Band::Code)
            } else {
                b.hide(line, 0..lang.start, mono);
                b.verbatim(
                    line,
                    lang.clone(),
                    Style {
                        ink: Ink::Muted,
                        ..mono
                    },
                );
                // The copy affordance the block fence paints as a button;
                // its press is the interaction layer's to wire.
                b.replace(
                    line,
                    lang.end..line.len(),
                    "  ⧉",
                    Style {
                        ink: Ink::Faint,
                        ..mono
                    },
                );
                (Kind::Code, Band::Code)
            }
        }
        Ctx::FenceBody(info) => {
            b.verbatim(line, whole, mono);
            syntax = Some(info.clone());
            (Kind::Code, Band::Code)
        }
        Ctx::IndentedCode => {
            let prefix = if line.starts_with('\t') { 1 } else { 4 };
            b.hide(line, 0..prefix.min(line.len()), mono);
            b.verbatim(line, prefix.min(line.len())..line.len(), mono);
            (Kind::Code, Band::Code)
        }
        Ctx::FenceClose | Ctx::MathOpen | Ctx::MathClose => {
            if revealed {
                b.verbatim(
                    line,
                    whole,
                    Style {
                        ink: Ink::Muted,
                        ..mono
                    },
                );
                (Kind::Code, Band::Code)
            } else {
                b.hide(line, whole, mono);
                (Kind::Collapsed, Band::Code)
            }
        }
        Ctx::MathBody(info) => {
            if revealed {
                b.verbatim(
                    line,
                    whole,
                    Style {
                        ink: Ink::Muted,
                        ..mono
                    },
                );
                (Kind::Code, Band::Code)
            } else if !info.first {
                // The formula typesets whole on its first line.
                b.hide(line, whole, mono);
                (Kind::Collapsed, Band::Code)
            } else {
                match crate::math::linear(&info.tex) {
                    Ok(typeset) if !typeset.is_empty() => {
                        b.replace(
                            line,
                            whole,
                            &typeset,
                            Style {
                                italic: true,
                                ..Style::default()
                            },
                        );
                        (Kind::Math, Band::Code)
                    }
                    Ok(_) => {
                        b.hide(line, whole, mono);
                        (Kind::Collapsed, Band::Code)
                    }
                    // Broken TeX shows its source, danger-coloured, the
                    // way the block renderer shows a failed formula.
                    Err(_) => {
                        b.verbatim(
                            line,
                            whole,
                            Style {
                                ink: Ink::Danger,
                                ..mono
                            },
                        );
                        (Kind::Code, Band::Code)
                    }
                }
            }
        }
        Ctx::FrontOpen => {
            if revealed {
                b.verbatim(
                    line,
                    whole,
                    Style {
                        ink: Ink::Faint,
                        ..mono
                    },
                );
                (Kind::Code, Band::Properties)
            } else {
                b.replace(
                    line,
                    whole,
                    "⚙ Properties",
                    Style {
                        bold: true,
                        ink: Ink::Muted,
                        ..Style::default()
                    },
                );
                (Kind::Body, Band::Properties)
            }
        }
        Ctx::Frontmatter => {
            if revealed {
                b.verbatim(
                    line,
                    whole,
                    Style {
                        ink: Ink::Muted,
                        ..mono
                    },
                );
                (Kind::Code, Band::Properties)
            } else {
                properties_line(&mut b, line);
                (Kind::Body, Band::Properties)
            }
        }
        Ctx::FrontClose => {
            if revealed {
                b.verbatim(
                    line,
                    whole,
                    Style {
                        ink: Ink::Faint,
                        ..mono
                    },
                );
                (Kind::Code, Band::Properties)
            } else {
                b.hide(line, whole, mono);
                (Kind::Collapsed, Band::Properties)
            }
        }
        Ctx::SetextHeading(level) => {
            let indent = line.len() - line.trim_start_matches(' ').len();
            b.verbatim(line, 0..indent, Style::default());
            inline(
                &mut b,
                line,
                indent..line.len(),
                Style {
                    bold: true,
                    ..Style::default()
                },
            );
            (Kind::Heading(*level), Band::None)
        }
        Ctx::SetextUnderline => {
            if revealed {
                b.verbatim(
                    line,
                    whole,
                    Style {
                        ink: Ink::Faint,
                        ..Style::default()
                    },
                );
                (Kind::Body, Band::None)
            } else {
                b.hide(line, whole, Style::default());
                (Kind::Collapsed, Band::None)
            }
        }
        Ctx::CommentBody | Ctx::HtmlHidden => {
            if revealed {
                b.verbatim(
                    line,
                    whole,
                    Style {
                        ink: Ink::Muted,
                        ..mono
                    },
                );
                (Kind::Code, Band::None)
            } else {
                b.hide(line, whole, mono);
                (Kind::Collapsed, Band::None)
            }
        }
        Ctx::FootnoteBody => {
            let prefix = if line.starts_with('\t') {
                1
            } else {
                line.len() - line.trim_start_matches(' ').len()
            };
            b.hide(line, 0..prefix, Style::default());
            inline(
                &mut b,
                line,
                prefix..line.len(),
                Style {
                    ink: Ink::Muted,
                    ..Style::default()
                },
            );
            (Kind::Body, Band::None)
        }
        Ctx::TableDelim => {
            if revealed {
                b.verbatim(
                    line,
                    whole,
                    Style {
                        ink: Ink::Muted,
                        ..mono
                    },
                );
            } else {
                b.replace(
                    line,
                    whole,
                    &"─".repeat(line.chars().count().clamp(3, 48)),
                    Style {
                        ink: Ink::Faint,
                        ..Style::default()
                    },
                );
            }
            (Kind::Body, Band::None)
        }
        Ctx::TableHeader(shape) => {
            table_line(&mut b, line, shape, true);
            (Kind::Body, Band::None)
        }
        Ctx::TableRow(shape, _) => {
            table_line(&mut b, line, shape, false);
            (Kind::Body, Band::None)
        }
        Ctx::QuoteLazy(class) => {
            b.callout = *class;
            let mut kind = Kind::Body;
            let mut band = class.map_or(Band::None, Band::Callout);
            // The bar the line's missing `>` stands for: an atom over no
            // source, so clicks on it land at the line's start.
            b.replace(
                line,
                0..0,
                "▎ ",
                Style {
                    ink: class.map_or(Ink::Accent, Ink::Callout),
                    ..Style::default()
                },
            );
            block_line(&mut b, line, whole, Style::default(), &mut kind, &mut band);
            (kind, band)
        }
        Ctx::Normal | Ctx::CalloutBody(_) => {
            let class = match ctx {
                Ctx::CalloutBody(class) => Some(*class),
                _ => None,
            };
            b.callout = class;
            let mut kind = Kind::Body;
            let mut band = class.map_or(Band::None, Band::Callout);
            block_line(&mut b, line, whole, Style::default(), &mut kind, &mut band);
            (kind, band)
        }
    };
    let mut deco = b.finish(kind, band);
    deco.syntax = syntax;
    // A line a comment (or a mark's delimiters) leaves empty collapses,
    // rather than holding a blank row open.
    if !revealed && deco.kind == Kind::Body && deco.text.trim().is_empty() && !info.hides.is_empty()
    {
        deco.kind = Kind::Collapsed;
    }
    deco
}

/// One frontmatter line as a properties-card row: the key set apart, the
/// value read as prose (its links and tags decorated), list items as
/// bullets. Revealed lines never come here — they show raw YAML.
fn properties_line(b: &mut Builder, line: &str) {
    let base = Style::default();
    let indent = line.len() - line.trim_start_matches(' ').len();
    let rest = &line[indent..];
    if rest.trim().is_empty() {
        b.verbatim(line, 0..line.len(), base);
        return;
    }
    if let Some(item) = rest.strip_prefix("- ") {
        b.verbatim(line, 0..indent, base);
        b.replace(
            line,
            indent..indent + 2,
            "• ",
            Style {
                ink: Ink::Muted,
                ..base
            },
        );
        inline(b, line, line.len() - item.len()..line.len(), base);
        return;
    }
    // `key: value` — the key is a bare word (spaces, dashes, underscores
    // allowed), the colon its separator.
    if let Some(colon) = rest.find(':') {
        let key = &rest[..colon];
        if !key.is_empty()
            && key
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
            && (colon + 1 == rest.len() || rest[colon + 1..].starts_with([' ', '\t']))
        {
            b.verbatim(line, 0..indent, base);
            b.verbatim(
                line,
                indent..indent + colon,
                Style {
                    bold: true,
                    ink: Ink::Muted,
                    ..base
                },
            );
            let mut value = indent + colon + 1;
            value += line[value..].len() - line[value..].trim_start_matches([' ', '\t']).len();
            b.verbatim(
                line,
                indent + colon..value,
                Style {
                    ink: Ink::Faint,
                    ..base
                },
            );
            inline(b, line, value..line.len(), base);
            return;
        }
    }
    b.verbatim(
        line,
        0..line.len(),
        Style {
            ink: Ink::Muted,
            ..base
        },
    );
}

/// The size a line will paint at, without decorating it — what the column
/// guesses a height from. Mirrors [`decorate_with`]'s choice of kind.
fn kind_of(line: &str, ctx: &Ctx, revealed: bool) -> Kind {
    match ctx {
        Ctx::FenceOpen(lang) => {
            if revealed || !line[lang.clone()].is_empty() {
                if !revealed && line[lang.clone()].eq_ignore_ascii_case("mermaid") {
                    Kind::Body
                } else {
                    Kind::Code
                }
            } else {
                Kind::Collapsed
            }
        }
        Ctx::FenceClose | Ctx::MathOpen | Ctx::MathClose => {
            if revealed {
                Kind::Code
            } else {
                Kind::Collapsed
            }
        }
        Ctx::MathBody(info) => {
            if revealed {
                Kind::Code
            } else if info.first {
                Kind::Math
            } else {
                Kind::Collapsed
            }
        }
        Ctx::FenceBody(_) | Ctx::IndentedCode => Kind::Code,
        Ctx::FrontOpen | Ctx::Frontmatter => {
            if revealed {
                Kind::Code
            } else {
                Kind::Body
            }
        }
        Ctx::FrontClose | Ctx::CommentBody | Ctx::HtmlHidden => {
            if revealed {
                Kind::Code
            } else {
                Kind::Collapsed
            }
        }
        Ctx::SetextHeading(level) => Kind::Heading(*level),
        Ctx::SetextUnderline => {
            if revealed {
                Kind::Body
            } else {
                Kind::Collapsed
            }
        }
        Ctx::TableHeader(_)
        | Ctx::TableDelim
        | Ctx::TableRow(..)
        | Ctx::FootnoteBody
        | Ctx::QuoteLazy(_) => Kind::Body,
        Ctx::Normal | Ctx::CalloutBody(_) => heading_level(line).map_or(Kind::Body, Kind::Heading),
    }
}

/// The level of an ATX heading line (after any quote markers), if it is one.
fn heading_level(line: &str) -> Option<u8> {
    let mut rest = line.trim_start_matches(' ');
    while let Some(after) = rest.strip_prefix('>') {
        rest = after.strip_prefix(' ').unwrap_or(after);
    }
    let hashes = rest.bytes().take_while(|&b| b == b'#').count();
    (1..=6)
        .contains(&hashes)
        .then(|| rest[hashes..].chars().next())
        .filter(|next| next.is_none_or(|c| c == ' ' || c == '\t'))
        .map(|_| hashes as u8)
}

/// One table row as a single decorated line: cells inline-decorated,
/// pipes shown as spaced bars, each cell padded to its column width on
/// the side its alignment asks for. The grid element paints rows this
/// way only where a single line must stand for the row (the prose scan,
/// tests); the frame paints real cells. Revealed, the pipes and spaces
/// show faint and nothing pads — the raw row, editable as written.
fn table_line(b: &mut Builder, line: &str, shape: &TableShape, header: bool) {
    let base = Style {
        bold: header,
        ..Style::default()
    };
    let bar = Style {
        ink: Ink::Faint,
        ..Style::default()
    };
    let cells = table_cells(line);
    // Each cell's shown width, measured before painting so the padding
    // before a right- or centre-aligned cell is known when its bar is.
    let shown: Vec<usize> = cells
        .iter()
        .map(|cell| shown_cell_width(line, trim_range(line, cell.clone())))
        .collect();
    let pads = |col: usize| -> (usize, usize) {
        let room = shape
            .widths
            .get(col)
            .map_or(0, |width| width.saturating_sub(shown[col]))
            .min(48);
        match shape.align(col) {
            Align::Left => (0, room),
            Align::Right => (room, 0),
            Align::Center => (room / 2, room - room / 2),
        }
    };
    let mut at = 0;
    for (col, cell) in cells.iter().enumerate() {
        if cell.start > at {
            // The pipe before this cell (and a leading pipe's empty
            // segment, which `table_cells` dropped): it becomes the bar,
            // carrying the previous cell's trailing pad and this one's
            // leading pad, so the bars line up down the table.
            let pipe = at..cell.start;
            let display = if col == 0 {
                format!("│ {}", " ".repeat(pads(0).0))
            } else {
                format!(
                    "{} │ {}{}",
                    " ".repeat(pads(col - 1).1),
                    " ".repeat(pads(col).0),
                    ""
                )
            };
            b.replace(line, pipe, &display, bar);
        }
        let trimmed = trim_range(line, cell.clone());
        b.hide(line, cell.start..trimmed.start, base);
        inline(b, line, trimmed.clone(), base);
        b.hide(line, trimmed.end..cell.end, base);
        at = cell.end;
    }
    if at < line.len() {
        // A trailing pipe closes the row: last cell's pad, then the bar.
        let last = cells.len().saturating_sub(1);
        let display = format!("{} │", " ".repeat(pads(last).1));
        b.replace(line, at..line.len(), &display, bar);
    }
}

/// Decorations kept between frames, by line text, context, the
/// document pass's [`LineInfo`] for the line, and reveal.
/// A frame rebuilds only the lines the column shows, but it rebuilds
/// them every frame — scrolling, the caret blink, a keystroke elsewhere
/// — and decoration is the expensive half of a line element. Keyed by
/// content, so typing in one line redecorates that line (and any table
/// row whose column widths moved) and nothing else. Bounded: cleared
/// wholesale when full, like the spellcheck word cache.
const DECO_CACHE_MAX: usize = 16_384;

thread_local! {
    static DECO_CACHE: RefCell<HashMap<(u64, u64, u64, bool), Deco>> =
        RefCell::new(HashMap::new());
    /// Cache hits/misses, for the perf harness and its test.
    static DECO_STATS: RefCell<(usize, usize)> = const { RefCell::new((0, 0)) };
}

/// [`decorate`], through the cache.
fn decorate_cached(line: &str, ctx: &Ctx, info: &LineInfo, revealed: bool) -> Deco {
    let mut hasher = DefaultHasher::new();
    line.hash(&mut hasher);
    let key = (hasher.finish(), ctx.tag(), info.tag(), revealed);
    if let Some(deco) = DECO_CACHE.with(|cache| cache.borrow().get(&key).cloned()) {
        DECO_STATS.with(|stats| stats.borrow_mut().0 += 1);
        return deco;
    }
    DECO_STATS.with(|stats| stats.borrow_mut().1 += 1);
    let deco = decorate_with(line, ctx, info, revealed);
    DECO_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() >= DECO_CACHE_MAX {
            cache.clear();
        }
        cache.insert(key, deco.clone());
    });
    deco
}

/// The source ranges of `source` that are prose a spellchecker may
/// read, in document order: paragraphs, headings, lists, quotes and
/// table cells, with their inline marks' syntax cut out. Never prose:
/// fences and their info strings, frontmatter, display math, table
/// delimiter rows, code spans, link/image destinations and alt text,
/// wikilink and embed targets, tags, footnote labels and callout
/// labels. Derived from the same decoration the frame paints — a word
/// is checked exactly where it is shown as prose — so the two cannot
/// drift. Ranges are byte offsets into `source`, the live-preview
/// caret's own coordinates.
pub fn live_prose_ranges(source: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut at = 0usize;
    let lines: Vec<&str> = source.split('\n').collect();
    let analysis = analyze(&lines);
    for (ix, (line, ctx)) in lines.iter().zip(&analysis.ctxs).enumerate() {
        let span = at..at + line.len();
        at = span.end + 1;
        if !matches!(
            ctx,
            Ctx::Normal
                | Ctx::CalloutBody(_)
                | Ctx::QuoteLazy(_)
                | Ctx::SetextHeading(_)
                | Ctx::FootnoteBody
                | Ctx::TableHeader(_)
                | Ctx::TableRow(..)
        ) {
            continue;
        }
        let deco = decorate_cached(line, ctx, &analysis.infos[ix], false);
        out.extend(
            prose_segments(&deco)
                .into_iter()
                .map(|range| span.start + range.start..span.start + range.end),
        );
    }
    out
}

/// The prose segments of one decorated line, in source offsets: shown
/// text that is verbatim source (not a replaced glyph), set in neither
/// mono (a code span) nor the accent (a wikilink, tag or label).
fn prose_segments(deco: &Deco) -> Vec<Range<usize>> {
    // Shown ranges that are not prose: every atom — replaced glyphs
    // are not prose, and hidden syntax splits the prose around it so
    // a segment never spans the stars of `**teh**` — plus excluded
    // runs.
    let mut excluded: Vec<Range<usize>> =
        deco.pairs.iter().map(|(_, shown)| shown.clone()).collect();
    let mut offset = 0usize;
    for (len, style) in &deco.runs {
        if style.mono || style.ink == Ink::Accent {
            excluded.push(offset..offset + len);
        }
        offset += len;
    }
    excluded.sort_by_key(|range| range.start);
    // Complement of the excluded ranges over the shown text, mapped
    // back to source. A segment's start counts an atom ending exactly
    // there (the word after `**` starts after the stars); its end does
    // not count a hidden atom starting there (the word before `**`
    // ends before them).
    let map = |shown: usize, start: bool| {
        let mut shift = 0isize;
        for (source, painted) in &deco.pairs {
            let counted = if start {
                painted.end <= shown
            } else {
                painted.end < shown || (painted.end == shown && !painted.is_empty())
            };
            if !counted {
                break;
            }
            shift = source.end as isize - painted.end as isize;
        }
        shown.saturating_add_signed(shift)
    };
    let mut out = Vec::new();
    let mut from = 0usize;
    for range in excluded
        .iter()
        .chain(std::iter::once(&(deco.text.len()..deco.text.len())))
    {
        if from < range.start {
            let segment = map(from, true)..map(range.start, false);
            if segment.start < segment.end {
                out.push(segment);
            }
        }
        from = from.max(range.end);
    }
    out
}

/// Where Tab (or Shift-Tab) in a live-preview table takes the caret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LiveTableStep {
    /// Into the cell whose trimmed content starts at this source
    /// offset (its end, for a filled cell, is where Obsidian lands —
    /// the caller selects the content; see `range`).
    Cell(Range<usize>),
    /// Past the last cell: append `text` at `at` (the last row's end)
    /// and put the caret in the new row's first cell, `caret` bytes
    /// into the appended text.
    AddRow {
        at: usize,
        text: String,
        caret: usize,
    },
}

/// Tab / Shift-Tab navigation over the table `offset` stands in, in
/// source coordinates: header cells, then body cells row by row, the
/// delimiter row skipped (Tab there enters the first body cell,
/// Shift-Tab the last header cell). `None` when the caret is not in a
/// table — Tab keeps its ordinary meaning. Ragged rows step over the
/// cells they have.
pub fn live_table_step(source: &str, offset: usize, forward: bool) -> Option<LiveTableStep> {
    let lines: Vec<&str> = source.split('\n').collect();
    let ctxs = analyze(&lines).ctxs;
    // Line spans and the table group (header..=last row) holding offset.
    let mut spans = Vec::with_capacity(lines.len());
    let mut at = 0usize;
    for line in &lines {
        spans.push(at..at + line.len());
        at += line.len() + 1;
    }
    let here = spans
        .iter()
        .position(|span| span.start <= offset && offset <= span.end)?;
    if !matches!(
        ctxs[here],
        Ctx::TableHeader(_) | Ctx::TableDelim | Ctx::TableRow(..)
    ) {
        return None;
    }
    let mut first = here;
    while first > 0 && matches!(ctxs[first - 1], Ctx::TableHeader(_) | Ctx::TableRow(..)) {
        first -= 1;
    }
    if matches!(ctxs[first], Ctx::TableRow(..)) {
        first -= 1; // the delimiter above the first body row
    }
    if matches!(ctxs[first], Ctx::TableDelim) {
        first -= 1; // the header
    }
    let mut last = here;
    while last + 1 < lines.len() && matches!(ctxs[last + 1], Ctx::TableDelim | Ctx::TableRow(..)) {
        last += 1;
    }
    // Every navigable cell in order, as trimmed source ranges, with
    // the line each sits on.
    let mut cells: Vec<(usize, Range<usize>)> = Vec::new();
    for ix in first..=last {
        if matches!(ctxs[ix], Ctx::TableDelim) {
            continue;
        }
        for cell in table_cells(lines[ix]) {
            let trimmed = trim_range(lines[ix], cell);
            cells.push((
                ix,
                spans[ix].start + trimmed.start..spans[ix].start + trimmed.end,
            ));
        }
    }
    if cells.is_empty() {
        return None;
    }
    // The cell the caret is in: the last cell starting at or before it
    // on its line, else the line's first cell.
    let current = cells
        .iter()
        .rposition(|(ix, range)| *ix == here && range.start <= offset)
        .or_else(|| cells.iter().position(|(ix, _)| *ix == here));
    match (forward, current) {
        (true, Some(ix)) if ix + 1 < cells.len() => {
            Some(LiveTableStep::Cell(cells[ix + 1].1.clone()))
        }
        (true, Some(_)) => {
            // Past the last cell: a new row under the table, as many
            // cells as the header has, caret in the first.
            let columns = table_cells(lines[first]).len().max(1);
            let text = format!("\n|{}", "  |".repeat(columns));
            Some(LiveTableStep::AddRow {
                at: spans[last].end,
                caret: 3,
                text,
            })
        }
        (true, None) => cells
            .iter()
            .find(|(ix, _)| *ix > here)
            .map(|(_, range)| LiveTableStep::Cell(range.clone())),
        (false, Some(ix)) if ix > 0 => Some(LiveTableStep::Cell(cells[ix - 1].1.clone())),
        (false, Some(_)) => None,
        (false, None) => cells
            .iter()
            .rev()
            .find(|(ix, _)| *ix < here)
            .map(|(_, range)| LiveTableStep::Cell(range.clone())),
    }
}

/// `range` of `src` with surrounding spaces and tabs cut.
fn trim_range(src: &str, range: Range<usize>) -> Range<usize> {
    let text = &src[range.clone()];
    let lead = text.len() - text.trim_start_matches([' ', '\t']).len();
    let trail = text.len() - text.trim_end_matches([' ', '\t']).len();
    range.start + lead..range.end.saturating_sub(trail).max(range.start + lead)
}

/// A line in normal context: heading, rule, quote or callout, list item, or
/// a paragraph of inline marks. `range` is the part not yet consumed — a
/// quote's markers are painted by the caller that recurses into here.
fn block_line(
    b: &mut Builder,
    src: &str,
    range: Range<usize>,
    base: Style,
    kind: &mut Kind,
    band: &mut Band,
) {
    let text = &src[range.clone()];
    let indent = text.len() - text.trim_start_matches(' ').len();
    let at = range.start + indent;
    let rest = &src[at..range.end];
    if rest.trim().is_empty() {
        b.verbatim(src, range, base);
        return;
    }

    // ATX heading: the hashes hide, the words take the heading size.
    let hashes = rest.bytes().take_while(|&c| c == b'#').count();
    if indent <= 3
        && (1..=6).contains(&hashes)
        && rest[hashes..]
            .chars()
            .next()
            .is_none_or(|c| c == ' ' || c == '\t')
    {
        *kind = Kind::Heading(hashes as u8);
        b.verbatim(src, range.start..at, base);
        let mut content = at + hashes;
        content += src[content..range.end].len()
            - src[content..range.end]
                .trim_start_matches([' ', '\t'])
                .len();
        b.hide(src, at..content, base);
        // A closing run of hashes hides too.
        let mut end = range.end;
        let trimmed = src[content..end].trim_end_matches([' ', '\t']);
        let closing = trimmed.len() - trimmed.trim_end_matches('#').len();
        if closing > 0
            && trimmed.len() > closing
            && trimmed[..trimmed.len() - closing].ends_with([' ', '\t'])
        {
            end = content + trimmed.len() - closing;
            while end > content && src[..end].ends_with([' ', '\t']) {
                end -= 1;
            }
            inline(b, src, content..end, Style { bold: true, ..base });
            b.hide(src, end..range.end, base);
        } else {
            inline(b, src, content..range.end, Style { bold: true, ..base });
        }
        return;
    }

    // A thematic break: one rule glyph run for the whole line.
    if indent <= 3 && is_rule(rest) {
        b.verbatim(src, range.start..at, base);
        b.replace(
            src,
            at..range.end,
            &"─".repeat(32),
            Style {
                ink: Ink::Faint,
                ..base
            },
        );
        return;
    }

    // Quote and callout: each `>` becomes a bar, then the rest is a block
    // line of its own (a heading, a list, a paragraph).
    if indent <= 3 && rest.starts_with('>') {
        b.verbatim(src, range.start..at, base);
        // Peek past the bars first: a callout's bars wear its colour.
        let mut content = at;
        while src[content..range.end].starts_with('>') {
            content += 1;
            if src[content..range.end].starts_with(' ') {
                content += 1;
            }
        }
        let callout = callout_label(src, content..range.end);
        let class = callout
            .as_ref()
            .map(|(_, _, kind, _)| callout_class(kind))
            .or(b.callout);
        let bar_ink = class.map_or(Ink::Accent, Ink::Callout);
        let mut pos = at;
        while src[pos..range.end].starts_with('>') {
            let mut after = pos + 1;
            if src[after..range.end].starts_with(' ') {
                after += 1;
            }
            b.replace(
                src,
                pos..after,
                "▎ ",
                Style {
                    ink: bar_ink,
                    ..base
                },
            );
            pos = after;
        }
        if let Some((label, after, kind, fold)) = callout {
            let class = callout_class(&kind);
            *band = Band::Callout(class);
            let style = Style {
                bold: true,
                ink: Ink::Callout(class),
                ..base
            };
            let titled = !src[after..range.end].trim().is_empty();
            // Icon glyph and label, as the block renderer paints them:
            // a written title stands in for the type's label, and a
            // foldable callout carries its chevron (its press is the
            // interaction layer's to wire; the fold itself is honoured
            // from the source marker).
            let display = if titled {
                format!("{} ", callout_glyph(&kind))
            } else {
                match fold {
                    Some(true) => format!("{} {} ▸", callout_glyph(&kind), label),
                    Some(false) => format!("{} {} ▾", callout_glyph(&kind), label),
                    None => format!("{} {}", callout_glyph(&kind), label),
                }
            };
            b.replace(src, pos..after, &display, style);
            let title_at = after
                + (src[after..range.end].len()
                    - src[after..range.end].trim_start_matches([' ', '\t']).len());
            if titled {
                b.hide(src, after..title_at, style);
                inline(b, src, title_at..range.end, style);
            } else {
                inline(b, src, after..range.end, style);
            }
            if titled && let Some(collapsed) = fold {
                b.replace(
                    src,
                    range.end..range.end,
                    if collapsed { " ▸" } else { " ▾" },
                    style,
                );
            }
        } else {
            block_line(b, src, pos..range.end, base, kind, band);
        }
        return;
    }

    // A footnote definition: its label as a superscript, the machinery
    // hidden, the note itself muted.
    if let Some(label_end) = footnote_def(src, at..range.end) {
        b.verbatim(src, range.start..at, base);
        let label = &src[at + 2..label_end];
        let display =
            superscript(label).map_or_else(|| format!("{label} "), |sup| format!("{sup} "));
        let mut content = label_end + 2;
        content += src[content..range.end].len()
            - src[content..range.end]
                .trim_start_matches([' ', '\t'])
                .len();
        b.replace(
            src,
            at..content,
            &display,
            Style {
                ink: Ink::Accent,
                ..base
            },
        );
        inline(
            b,
            src,
            content..range.end,
            Style {
                ink: Ink::Muted,
                ..base
            },
        );
        return;
    }

    // A list item: bullet, number, or checkbox for the marker.
    if let Some(item) = list_item(src, at..range.end) {
        b.verbatim(src, range.start..at, base);
        let mut content_style = base;
        match item.task {
            Some((done, bracket)) => {
                let glyph = if done { "☑" } else { "☐" };
                let shown_start = b.text.len();
                b.replace(
                    src,
                    at..item.content,
                    &format!("{glyph} "),
                    Style {
                        ink: Ink::Accent,
                        ..base
                    },
                );
                // The click is the box itself: the glyph when decorated,
                // the `[ ]` when the line is revealed raw. The space
                // after it places a caret, as in blocks.
                let shown = if b.revealed {
                    bracket.clone()
                } else {
                    shown_start..shown_start + glyph.len()
                };
                b.hit(
                    at..item.content,
                    shown,
                    LiveHitKind::Checkbox {
                        checked: done,
                        mark: bracket.start + 1,
                    },
                );
                if done {
                    content_style = Style {
                        strike: true,
                        ink: Ink::Muted,
                        ..base
                    };
                }
            }
            None if item.ordered => {
                b.verbatim(
                    src,
                    at..item.content,
                    Style {
                        ink: Ink::Muted,
                        ..base
                    },
                );
            }
            None => {
                b.replace(
                    src,
                    at..item.content,
                    "• ",
                    Style {
                        ink: Ink::Muted,
                        ..base
                    },
                );
            }
        }
        inline(b, src, item.content..range.end, content_style);
        return;
    }

    inline(b, src, range, base);
}

/// A thematic break's text: three or more of one of `-`, `*`, `_`, spaces
/// between allowed, nothing else.
fn is_rule(text: &str) -> bool {
    let mut marker = None;
    let mut count = 0;
    for c in text.chars() {
        match c {
            ' ' | '\t' => {}
            '-' | '*' | '_' => {
                if marker.is_some_and(|held| held != c) {
                    return false;
                }
                marker = Some(c);
                count += 1;
            }
            _ => return false,
        }
    }
    count >= 3
}

/// A callout's `[!type]` (with an optional fold `+`/`-`) at the start of
/// `range`: its display label (the type's own, as the block renderer
/// spells it), where the title after it begins, the lowercased type, and
/// the fold marker (`Some(true)` starts collapsed).
fn callout_label(src: &str, range: Range<usize>) -> Option<(String, usize, String, Option<bool>)> {
    let text = &src[range.clone()];
    let rest = text.strip_prefix("[!")?;
    let close = rest.find(']')?;
    let name = &rest[..close];
    let mut chars = name.chars();
    if !chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        || !chars.all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    let kind = name.to_ascii_lowercase();
    let mut after = range.start + 2 + close + 1;
    let fold = match src[after..range.end].chars().next() {
        Some('-') => {
            after += 1;
            Some(true)
        }
        Some('+') => {
            after += 1;
            Some(false)
        }
        _ => None,
    };
    let label = Callout::new(&kind).label();
    Some((label, after, kind, fold))
}

/// A footnote label in superscript glyphs, where every character has
/// one (`1` → `¹`, `a` → `ᵃ`).
fn superscript(label: &str) -> Option<String> {
    let mut out = String::new();
    for c in label.chars() {
        out.push(match c {
            '0' => '⁰',
            '1' => '¹',
            '2' => '²',
            '3' => '³',
            '4' => '⁴',
            '5' => '⁵',
            '6' => '⁶',
            '7' => '⁷',
            '8' => '⁸',
            '9' => '⁹',
            '+' => '⁺',
            '-' => '⁻',
            '=' => '⁼',
            '(' => '⁽',
            ')' => '⁾',
            'a' => 'ᵃ',
            'b' => 'ᵇ',
            'c' => 'ᶜ',
            'd' => 'ᵈ',
            'e' => 'ᵉ',
            'f' => 'ᶠ',
            'g' => 'ᵍ',
            'h' => 'ʰ',
            'i' => 'ⁱ',
            'j' => 'ʲ',
            'k' => 'ᵏ',
            'l' => 'ˡ',
            'm' => 'ᵐ',
            'n' => 'ⁿ',
            'o' => 'ᵒ',
            'p' => 'ᵖ',
            'r' => 'ʳ',
            's' => 'ˢ',
            't' => 'ᵗ',
            'u' => 'ᵘ',
            'v' => 'ᵛ',
            'w' => 'ʷ',
            'x' => 'ˣ',
            'y' => 'ʸ',
            'z' => 'ᶻ',
            _ => return None,
        });
    }
    (!out.is_empty()).then_some(out)
}

/// A footnote definition's label end: `[^label]:` at the start of `range`,
/// answering where the label ends (the `]:` follows it).
fn footnote_def(src: &str, range: Range<usize>) -> Option<usize> {
    let text = &src[range.clone()];
    let rest = text.strip_prefix("[^")?;
    let close = rest.find("]:")?;
    let label = &rest[..close];
    (!label.is_empty() && !label.contains(char::is_whitespace)).then_some(range.start + 2 + close)
}

/// A list item's marker: where its content begins, whether the marker is a
/// number, and for a task whether it is done and where its `[ ]` stands.
struct Item {
    content: usize,
    ordered: bool,
    task: Option<(bool, Range<usize>)>,
}

fn list_item(src: &str, range: Range<usize>) -> Option<Item> {
    let text = &src[range.clone()];
    let bytes = text.as_bytes();
    let (marker_end, ordered) = match bytes.first()? {
        b'-' | b'+' | b'*' => (1, false),
        b'0'..=b'9' => {
            let digits = bytes.iter().take_while(|c| c.is_ascii_digit()).count();
            if digits > 9 || !matches!(bytes.get(digits), Some(b'.' | b')')) {
                return None;
            }
            (digits + 1, true)
        }
        _ => return None,
    };
    // The marker must be followed by space (or end the line: an empty item).
    let after = &text[marker_end..];
    if !after.is_empty() && !after.starts_with([' ', '\t']) {
        return None;
    }
    let spaces = after.len() - after.trim_start_matches([' ', '\t']).len();
    let mut content = range.start + marker_end + spaces;
    let mut task = None;
    let rest = &src[content..range.end];
    for (mark, done) in [("[ ]", false), ("[x]", true), ("[X]", true)] {
        if let Some(tail) = rest.strip_prefix(mark)
            && (tail.is_empty() || tail.starts_with([' ', '\t']))
        {
            task = Some((done, content..content + mark.len()));
            content += mark.len() + (tail.len() - tail.trim_start_matches([' ', '\t']).len());
            break;
        }
    }
    Some(Item {
        content,
        ordered,
        task,
    })
}

/// Inline marks over `range`: strong, emphasis, strikethrough, highlight,
/// code spans, math, links, wikilinks, images, footnote references, tags,
/// comments, inline HTML and escapes hide their syntax and style their
/// content; everything else is verbatim. Nesting recurses — a link's
/// label, a strong's inside. Multi-line marks from the document pass
/// merge into every run they cover, and their delimiters (like a
/// comment's span) hide where they sit.
fn inline(b: &mut Builder, src: &str, range: Range<usize>, base: Style) {
    let mut at = range.start;
    let mut plain = at;
    while at < range.end {
        if let Some(hide) = b.hide_at(at).filter(|hide| hide.end <= range.end) {
            if plain < at {
                let style = b.effective(base, plain);
                b.verbatim(src, plain..at, style);
            }
            let style = b.effective(base, at);
            b.hide(src, hide.clone(), style);
            at = hide.end;
            plain = at;
            continue;
        }
        if at > plain && b.boundary(at) {
            let style = b.effective(base, plain);
            b.verbatim(src, plain..at, style);
            plain = at;
        }
        let c = src[at..range.end].chars().next().unwrap_or('\0');
        if matches!(
            c,
            '\\' | '`' | '!' | '[' | '<' | '*' | '_' | '~' | '=' | '#' | '$' | '%' | '&'
        ) {
            if plain < at {
                let style = b.effective(base, plain);
                b.verbatim(src, plain..at, style);
            }
            if let Some(after) = construct(b, src, at, range.end, b.effective(base, at)) {
                at = after;
                plain = at;
                continue;
            }
            // Not a construct after all: the character is plain text, and
            // the builder merges it into the run around it.
            plain = at;
        }
        at += c.len_utf8();
    }
    if plain < range.end {
        let style = b.effective(base, plain);
        b.verbatim(src, plain..range.end, style);
    }
}

/// One inline construct at `at`, if there is one: paints it and answers
/// where it ends. `None` paints nothing.
fn construct(b: &mut Builder, src: &str, at: usize, end: usize, base: Style) -> Option<usize> {
    let text = &src[at..end];
    match text.as_bytes()[0] {
        b'\\' => {
            let next = text[1..].chars().next()?;
            if !next.is_ascii_punctuation() {
                return None;
            }
            b.hide(src, at..at + 1, base);
            b.verbatim(src, at + 1..at + 1 + next.len_utf8(), base);
            Some(at + 1 + next.len_utf8())
        }
        b'`' => {
            let ticks = text.bytes().take_while(|&c| c == b'`').count();
            let close = find_ticks(src, at + ticks, end, ticks)?;
            b.hide(src, at..at + ticks, base);
            b.verbatim(
                src,
                at + ticks..close,
                Style {
                    mono: true,
                    ink: Ink::Code,
                    bg: Bg::Code,
                    ..base
                },
            );
            b.hide(src, close..close + ticks, base);
            Some(close + ticks)
        }
        b'!' if text.starts_with("![[") => embed(b, src, at, end, base),
        b'!' if text.starts_with("![") => image(b, src, at, end, base),
        b'[' if text.starts_with("[[") => wikilink(b, src, at, end, base),
        b'[' if text.starts_with("[^") => {
            let close = text.find(']')?;
            let label = &text[2..close];
            if label.is_empty() || label.contains(char::is_whitespace) {
                return None;
            }
            let style = Style {
                ink: Ink::Accent,
                ..base
            };
            let shown_start = b.text.len();
            if b.revealed {
                b.hide(src, at..at + 2, style);
                b.verbatim(src, at + 2..at + close, style);
                b.hide(src, at + close..at + close + 1, style);
            } else {
                let display = superscript(label).unwrap_or_else(|| label.to_string());
                b.replace(src, at..at + close + 1, &display, style);
            }
            // The superscript (or, revealed, the label between its faint
            // machinery) takes the click to the definition.
            let shown = if b.revealed {
                shown_start + 2..b.text.len() - 1
            } else {
                shown_start..b.text.len()
            };
            b.hit(
                at..at + close + 1,
                shown,
                LiveHitKind::Link {
                    url: crate::footnote_url(label),
                },
            );
            Some(at + close + 1)
        }
        b'[' => link(b, src, at, end, base),
        b'<' => autolink(b, src, at, end, base).or_else(|| html(b, src, at, end, base)),
        b'*' | b'_' => emphasis(b, src, at, end, base),
        b'~' if text.starts_with("~~") => delimited(
            b,
            src,
            at,
            end,
            "~~",
            Style {
                strike: true,
                ink: Ink::Muted,
                ..base
            },
        ),
        b'=' if text.starts_with("==") => delimited(
            b,
            src,
            at,
            end,
            "==",
            Style {
                bg: Bg::Highlight,
                ..base
            },
        ),
        b'#' => tag(b, src, at, end, base),
        b'$' => math_inline(b, src, at, end, base),
        b'%' if text.starts_with("%%") => {
            // An Obsidian comment: hidden whole, revealed faint. The
            // multi-line form is the document pass's; this is the span
            // that opens and closes on one line.
            let after = text[2..].find("%%").map_or(end, |close| at + 2 + close + 2);
            b.hide(src, at..after, base);
            Some(after)
        }
        b'&' => entity(b, src, at, end, base),
        _ => None,
    }
}

/// A run of exactly `ticks` backticks at or after `from`: a code span's
/// closing run, which CommonMark matches by length.
fn find_ticks(src: &str, from: usize, end: usize, ticks: usize) -> Option<usize> {
    let bytes = src.as_bytes();
    let mut at = from;
    while at < end {
        if bytes[at] == b'`' {
            let run = bytes[at..end].iter().take_while(|&&c| c == b'`').count();
            if run == ticks {
                return Some(at);
            }
            at += run;
        } else {
            at += 1;
        }
    }
    None
}

/// `delim` … `delim` with `style` inside: strikethrough and highlight.
fn delimited(
    b: &mut Builder,
    src: &str,
    at: usize,
    end: usize,
    delim: &str,
    style: Style,
) -> Option<usize> {
    let content = at + delim.len();
    let mut search = content;
    loop {
        let close = find_delim(src, search, end, delim)?;
        if valid_content(src, content..close) {
            b.hide(src, at..content, style);
            inline(b, src, content..close, style);
            b.hide(src, close..close + delim.len(), style);
            return Some(close + delim.len());
        }
        search = close + delim.len();
    }
}

/// Strong and emphasis: `***`, `**`, `*` and their underscore forms, longest
/// first so `**bold**` is not read as an empty emphasis around `*bold*`.
/// Underscores do not open or close inside a word (`snake_case` stays
/// plain), as CommonMark has it.
fn emphasis(b: &mut Builder, src: &str, at: usize, end: usize, base: Style) -> Option<usize> {
    let marker = src.as_bytes()[at];
    if marker == b'_'
        && src[..at]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric())
    {
        return None;
    }
    let run = src[at..end]
        .bytes()
        .take_while(|&c| c == marker)
        .count()
        .min(3);
    for len in (1..=run).rev() {
        let delim = &src[at..at + len];
        let content = at + len;
        let mut search = content;
        while let Some(close) = find_delim(src, search, end, delim) {
            let closes_word = marker == b'_'
                && src[close + len..end]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_alphanumeric());
            if !closes_word && valid_content(src, content..close) {
                let style = Style {
                    bold: base.bold || len >= 2,
                    italic: base.italic || len % 2 == 1,
                    ..base
                };
                b.hide(src, at..content, style);
                inline(b, src, content..close, style);
                b.hide(src, close..close + len, style);
                return Some(close + len);
            }
            search = close + len;
        }
    }
    None
}

/// The next `delim` at or after `from`, skipping escapes and code spans —
/// a `**` inside backticks closes nothing. A single-character delimiter
/// skips runs of itself, so the `**` inside `*a **b** c*` is not read as
/// the emphasis closing early.
fn find_delim(src: &str, from: usize, end: usize, delim: &str) -> Option<usize> {
    let bytes = src.as_bytes();
    let marker = delim.as_bytes()[0];
    let mut at = from;
    while at < end {
        match bytes[at] {
            b'\\' => at += 2,
            b'`' => {
                let ticks = bytes[at..end].iter().take_while(|&&c| c == b'`').count();
                match find_ticks(src, at + ticks, end, ticks) {
                    Some(close) => at = close + ticks,
                    None => at += ticks,
                }
            }
            c if c == marker => {
                let run = bytes[at..end].iter().take_while(|&&c| c == marker).count();
                if delim.len() == 1 && run > 1 {
                    at += run;
                } else if src[at..end].starts_with(delim) {
                    return Some(at);
                } else {
                    at += run;
                }
            }
            _ => at += 1,
        }
    }
    None
}

/// Whether a delimited span's content can be marked: non-empty, and not
/// starting or ending in space (`2 * 3 * 4` marks nothing).
fn valid_content(src: &str, range: Range<usize>) -> bool {
    let text = &src[range];
    !text.is_empty()
        && !text.starts_with(char::is_whitespace)
        && !text.ends_with(char::is_whitespace)
}

/// The bracketed label at `at` (which holds `[`): its content range and
/// where the closing bracket ends. Nested brackets count; escapes and code
/// spans do not.
fn bracket(src: &str, at: usize, end: usize) -> Option<(Range<usize>, usize)> {
    let bytes = src.as_bytes();
    let mut depth = 0usize;
    let mut pos = at;
    while pos < end {
        match bytes[pos] {
            b'\\' => pos += 1,
            b'`' => {
                let ticks = bytes[pos..end].iter().take_while(|&&c| c == b'`').count();
                if let Some(close) = find_ticks(src, pos + ticks, end, ticks) {
                    pos = close + ticks;
                    continue;
                }
                pos += ticks;
                continue;
            }
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some((at + 1..pos, pos + 1));
                }
            }
            _ => {}
        }
        pos += 1;
    }
    None
}

/// A link destination after its label: `(url "title")` or a `[reference]`,
/// answering where it ends. `None` when neither follows — a bare `[label]`
/// is prose here, since whether it names a reference is the document's
/// business, not one line's.
fn destination(src: &str, at: usize, end: usize) -> Option<usize> {
    let text = &src[at..end];
    if text.starts_with('(') {
        let bytes = text.as_bytes();
        let mut depth = 0usize;
        for (ix, &c) in bytes.iter().enumerate() {
            match c {
                b'\\' => {}
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(at + ix + 1);
                    }
                }
                _ => {}
            }
        }
        None
    } else if text.starts_with('[') {
        bracket(src, at, end).map(|(_, after)| after)
    } else {
        None
    }
}

/// The URL a destination names, for the click: `(url "title")` and
/// `(<url> "title")` answer the URL as written; a `[reference]` answers
/// `reference:<label>` — a placeholder the whole-document pass resolves
/// against the definitions (see [`resolve_hits`]), since one line cannot.
/// `label` is the link text, which a collapsed `[]` reference names.
fn destination_url(src: &str, at: usize, after: usize, label: &str) -> String {
    let text = src[at..after].trim();
    if let Some(inside) = text.strip_prefix('(').and_then(|t| t.strip_suffix(')')) {
        let inside = inside.trim();
        if let Some(angle) = inside.strip_prefix('<') {
            if let Some(close) = angle.find('>') {
                return angle[..close].to_string();
            }
        }
        // The URL is the first token; a title follows it. Escaped
        // spaces and parens in a bare URL stay as written — the block
        // parser unescapes them, and a click on such a spelling is
        // rare enough to leave to it.
        return inside
            .split(char::is_whitespace)
            .next()
            .unwrap_or_default()
            .to_string();
    }
    let reference = text
        .strip_prefix('[')
        .and_then(|t| t.strip_suffix(']'))
        .filter(|reference| !reference.is_empty())
        .unwrap_or(label);
    format!("reference:{reference}")
}

/// `[label](url)`: the label, underlined, its marks still read.
fn link(b: &mut Builder, src: &str, at: usize, end: usize, base: Style) -> Option<usize> {
    let (label, after_label) = bracket(src, at, end)?;
    let after = destination(src, after_label, end)?;
    let style = Style {
        underline: true,
        ..base
    };
    b.hide(src, at..label.start, style);
    let shown_start = b.text.len();
    inline(b, src, label.clone(), style);
    let shown = shown_start..b.text.len();
    b.hide(src, label.end..after, style);
    let url = destination_url(src, after_label, after, &src[label.clone()]);
    b.hit(at..after, shown, LiveHitKind::Link { url });
    Some(after)
}

/// `![alt](url)`: a picture glyph and its alt text, one atom — a click on
/// either end of it lands at the image's start or end in the source, and
/// revealing the line shows the markdown. Revealed, the alt stands between
/// faint machinery instead.
fn image(b: &mut Builder, src: &str, at: usize, end: usize, base: Style) -> Option<usize> {
    let (alt, after_alt) = bracket(src, at + 1, end)?;
    let after = destination(src, after_alt, end)?;
    let style = Style {
        ink: Ink::Muted,
        ..base
    };
    let mut shown_start = b.text.len();
    let shown_end;
    if b.revealed {
        b.hide(src, at..alt.start, style);
        shown_start = b.text.len();
        b.verbatim(src, alt.clone(), base);
        shown_end = b.text.len();
        b.hide(src, alt.end..after, style);
    } else {
        let label = &src[alt.clone()];
        let display = if label.is_empty() {
            "🖼".to_string()
        } else {
            format!("🖼 {label}")
        };
        b.replace(src, at..after, &display, style);
        shown_end = b.text.len();
    }
    // As in blocks, the picture is a link to where it points. Revealed,
    // the alt text takes the click; decorated, the whole atom does.
    let shown = shown_start..shown_end;
    let url = destination_url(src, after_alt, after, &src[alt]);
    b.hit(at..after, shown, LiveHitKind::Link { url });
    Some(after)
}

/// `[[target]]` and `[[target|alias]]`: the alias (or target) in the accent,
/// the brackets and destination hidden.
fn wikilink(b: &mut Builder, src: &str, at: usize, end: usize, base: Style) -> Option<usize> {
    let close = src[at + 2..end].find("]]")? + at + 2;
    let content = at + 2..close;
    if content.is_empty() || src[content.clone()].contains('[') {
        return None;
    }
    let style = Style {
        ink: Ink::Accent,
        ..base
    };
    b.hide(src, at..content.start, style);
    let (destination, shown_start) = match src[content.clone()].find('|') {
        Some(pipe) => {
            let label = content.start + pipe + 1..content.end;
            b.hide(src, content.start..label.start, style);
            let shown_start = b.text.len();
            inline(b, src, label, style);
            (&src[content.start..content.start + pipe], shown_start)
        }
        None => {
            let shown_start = b.text.len();
            inline(b, src, content.clone(), style);
            (&src[content.clone()], shown_start)
        }
    };
    let shown = shown_start..b.text.len();
    b.hide(src, close..close + 2, style);
    b.hit(
        at..close + 2,
        shown,
        LiveHitKind::Link {
            url: crate::Wikilink::new(destination).to_url(),
        },
    );
    Some(close + 2)
}

/// `![[file]]`: an embedded picture shows as an image does; an embedded
/// note shows its name in the accent, like a wikilink's.
fn embed(b: &mut Builder, src: &str, at: usize, end: usize, base: Style) -> Option<usize> {
    let close = src[at + 3..end].find("]]")? + at + 3;
    let content = at + 3..close;
    if content.is_empty() {
        return None;
    }
    let name_end = src[content.clone()]
        .find('|')
        .map_or(content.end, |pipe| content.start + pipe);
    let name = &src[content.start..name_end];
    let picture = name.rsplit('.').next().is_some_and(|ext| {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "avif" | "bmp"
        )
    }) && name.contains('.');
    let shown_start = b.text.len();
    let shown_end;
    if picture && !b.revealed {
        b.replace(
            src,
            at..close + 2,
            &format!("🖼 {name}"),
            Style {
                ink: Ink::Muted,
                ..base
            },
        );
        shown_end = b.text.len();
    } else {
        let style = Style {
            ink: Ink::Accent,
            ..base
        };
        b.hide(src, at..content.start, style);
        let shown_start = b.text.len();
        b.verbatim(src, content.start..name_end, style);
        shown_end = b.text.len();
        b.hide(src, name_end..close + 2, style);
        // The name alone takes the click, as a wikilink's label does.
        let mut target = crate::Wikilink::new(name);
        target.embed = true;
        b.hit(
            at..close + 2,
            shown_start..shown_end,
            LiveHitKind::Link {
                url: target.to_url(),
            },
        );
        return Some(close + 2);
    }
    let mut target = crate::Wikilink::new(name);
    target.embed = true;
    b.hit(
        at..close + 2,
        shown_start..shown_end,
        LiveHitKind::Link {
            url: target.to_url(),
        },
    );
    Some(close + 2)
}

/// `<https://…>` and `<name@example.com>`: the address, underlined, the
/// angle brackets hidden.
fn autolink(b: &mut Builder, src: &str, at: usize, end: usize, base: Style) -> Option<usize> {
    let close = src[at..end].find('>')? + at;
    let inside = &src[at + 1..close];
    let scheme = inside.split_once(':').is_some_and(|(scheme, _)| {
        scheme.len() >= 2
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    });
    let email = inside.contains('@')
        && inside
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '@' | '.' | '-' | '_' | '+'));
    if inside.is_empty() || inside.contains(char::is_whitespace) || !(scheme || email) {
        return None;
    }
    let style = Style {
        underline: true,
        ..base
    };
    b.hide(src, at..at + 1, style);
    let shown_start = b.text.len();
    b.verbatim(src, at + 1..close, style);
    let shown = shown_start..b.text.len();
    b.hide(src, close..close + 1, style);
    b.hit(
        at..close + 1,
        shown,
        LiveHitKind::Link {
            url: if email && !scheme {
                format!("mailto:{inside}")
            } else {
                inside.to_string()
            },
        },
    );
    Some(close + 1)
}

/// An Obsidian `#tag`: accent, verbatim — nothing hides, so no atom. Only
/// after space or at a line's start, and never purely numeric (`#123` is a
/// number, a heading's hashes are the block layer's).
fn tag(b: &mut Builder, src: &str, at: usize, end: usize, base: Style) -> Option<usize> {
    let before = src[..at].chars().next_back();
    if before.is_some_and(|c| !c.is_whitespace() && c != '(') {
        return None;
    }
    let text = &src[at + 1..end];
    let len = text
        .char_indices()
        .take_while(|(_, c)| c.is_alphanumeric() || matches!(c, '-' | '_' | '/'))
        .last()
        .map(|(ix, c)| ix + c.len_utf8())?;
    let name = &text[..len];
    let name = name.trim_end_matches(['-', '/']);
    // The block renderer's rule (`crate::tags::inline_tags`): a letter
    // or underscore somewhere, and not starting with `-` or `/` — what
    // paints as a tag is what the vault index counts.
    if name.is_empty()
        || name.starts_with(['-', '/'])
        || !name.chars().any(|c| c.is_alphabetic() || c == '_')
    {
        return None;
    }
    let after = at + 1 + name.len();
    let shown_start = b.text.len();
    b.verbatim(
        src,
        at..after,
        Style {
            ink: Ink::Accent,
            bg: Bg::Tag,
            ..base
        },
    );
    b.hit(
        at..after,
        shown_start..b.text.len(),
        LiveHitKind::Link {
            url: format!("tag:{name}"),
        },
    );
    Some(after)
}

/// Inline math: `$tex$` typeset to its linear form as one atom (a click
/// lands on an end and reveals the line), `$$tex$$` the same on a code
/// wash. Currency is not math: the content may not start or end in
/// space, and a closing dollar followed by a digit (`$5 and $10`)
/// closes nothing. Broken TeX shows its source danger-coloured, as the
/// block renderer does; revealed, the dollars faint around the TeX.
fn math_inline(b: &mut Builder, src: &str, at: usize, end: usize, base: Style) -> Option<usize> {
    let text = &src[at..end];
    let dollars = if text.starts_with("$$") { 2 } else { 1 };
    let content = at + dollars;
    if src[content..end].starts_with(char::is_whitespace) {
        return None;
    }
    let mut search = content;
    let close = loop {
        let found = src[search..end].find('$')? + search;
        let valid = found > content
            && !src[content..found].ends_with(char::is_whitespace)
            && (dollars == 1 || src[found..end].starts_with("$$"))
            && !src[found + dollars..end]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_digit());
        if valid {
            break found;
        }
        search = found + 1;
        if search >= end {
            return None;
        }
    };
    let tex = &src[content..close];
    let after = close + dollars;
    if b.revealed {
        let style = Style {
            mono: true,
            ink: Ink::Code,
            ..base
        };
        b.hide(src, at..content, style);
        b.verbatim(src, content..close, style);
        b.hide(src, close..after, style);
        return Some(after);
    }
    match crate::math::linear(tex) {
        Ok(typeset) if !typeset.is_empty() => {
            b.replace(
                src,
                at..after,
                &typeset,
                Style {
                    italic: true,
                    bg: if dollars == 2 { Bg::Code } else { base.bg },
                    ..base
                },
            );
        }
        _ => {
            b.verbatim(
                src,
                at..after,
                Style {
                    mono: true,
                    ink: Ink::Danger,
                    ..base
                },
            );
        }
    }
    Some(after)
}

/// An HTML entity — `&amp;`, `&#169;`, `&#x2014;` — as the character it
/// names, one atom.
fn entity(b: &mut Builder, src: &str, at: usize, end: usize, base: Style) -> Option<usize> {
    let text = &src[at..end];
    let semi = text.find(';')?;
    if semi > 12 {
        return None;
    }
    let name = &text[1..semi];
    let decoded: String = if let Some(hex) = name.strip_prefix("#x").or(name.strip_prefix("#X")) {
        char::from_u32(u32::from_str_radix(hex, 16).ok()?)?.to_string()
    } else if let Some(decimal) = name.strip_prefix('#') {
        char::from_u32(decimal.parse().ok()?)?.to_string()
    } else {
        match name {
            "amp" => "&",
            "lt" => "<",
            "gt" => ">",
            "quot" => "\"",
            "apos" => "'",
            "nbsp" => "\u{a0}",
            "copy" => "©",
            "reg" => "®",
            "trade" => "™",
            "hellip" => "…",
            "mdash" => "—",
            "ndash" => "–",
            "lsquo" => "‘",
            "rsquo" => "’",
            "ldquo" => "“",
            "rdquo" => "”",
            "laquo" => "«",
            "raquo" => "»",
            "times" => "×",
            "divide" => "÷",
            "plusmn" => "±",
            "deg" => "°",
            "micro" => "µ",
            "para" => "¶",
            "sect" => "§",
            "dagger" => "†",
            "Dagger" => "‡",
            "permil" => "‰",
            "prime" => "′",
            "Prime" => "″",
            "euro" => "€",
            "pound" => "£",
            "yen" => "¥",
            "cent" => "¢",
            "middot" => "·",
            "bull" => "•",
            "larr" => "←",
            "rarr" => "→",
            "uarr" => "↑",
            "darr" => "↓",
            "harr" => "↔",
            "alpha" => "α",
            "beta" => "β",
            "gamma" => "γ",
            "delta" => "δ",
            "epsilon" => "ε",
            "lambda" => "λ",
            "mu" => "μ",
            "pi" => "π",
            "sigma" => "σ",
            "tau" => "τ",
            "phi" => "φ",
            "omega" => "ω",
            "infin" => "∞",
            "ne" => "≠",
            "le" => "≤",
            "ge" => "≥",
            "approx" => "≈",
            "minus" => "−",
            "radic" => "√",
            "sum" => "∑",
            "prod" => "∏",
            "int" => "∫",
            "part" => "∂",
            "nabla" => "∇",
            "isin" => "∈",
            "notin" => "∉",
            "sub" => "⊂",
            "sup" => "⊃",
            "cap" => "∩",
            "cup" => "∪",
            "and" => "∧",
            "or" => "∨",
            "not" => "¬",
            "rArr" => "⇒",
            "hArr" => "⇔",
            "forall" => "∀",
            "exist" => "∃",
            "empty" => "∅",
            "check" => "✓",
            "cross" => "✗",
            "star" => "★",
            "heart" => "♥",
            _ => return None,
        }
        .to_string()
    };
    b.replace(src, at..at + semi + 1, &decoded, base);
    Some(at + semi + 1)
}

/// One parsed HTML tag at `at`: its lowercased name, whether it closes,
/// and where it ends.
struct Tag {
    name: String,
    closing: bool,
    after: usize,
}

fn parse_tag(src: &str, at: usize, end: usize) -> Option<Tag> {
    let text = &src[at..end];
    let rest = text.strip_prefix('<')?;
    let (closing, rest) = match rest.strip_prefix('/') {
        Some(rest) => (true, rest),
        None => (false, rest),
    };
    let name_len = rest
        .char_indices()
        .take_while(|(ix, c)| {
            if *ix == 0 {
                c.is_ascii_alphabetic()
            } else {
                c.is_ascii_alphanumeric() || *c == '-'
            }
        })
        .last()
        .map(|(ix, c)| ix + c.len_utf8())?;
    // Scan to the closing `>`, respecting quoted attribute values.
    let bytes = text.as_bytes();
    let mut quote = 0u8;
    let mut pos = 1;
    while pos < bytes.len() {
        match bytes[pos] {
            b'"' | b'\'' if quote == 0 => quote = bytes[pos],
            c if c == quote => quote = 0,
            b'>' if quote == 0 => {
                return Some(Tag {
                    name: rest[..name_len].to_ascii_lowercase(),
                    closing,
                    after: at + pos + 1,
                });
            }
            _ => {}
        }
        pos += 1;
    }
    None
}

/// An attribute's value in a tag's source, quoted or bare.
fn attr(src: &str, tag: Range<usize>, name: &str) -> Option<String> {
    // Search a lowercased copy for the name; slice the value from the
    // original, so an alt text keeps its case.
    let text = &src[tag];
    let at = text.to_ascii_lowercase().find(&format!("{name}="))? + name.len() + 1;
    let rest = &text[at..];
    if let Some(quoted) = rest.strip_prefix(['"', '\'']) {
        let quote = rest.chars().next()?;
        let close = quoted.find(quote)?;
        Some(quoted[..close].to_string())
    } else {
        let value: String = rest
            .chars()
            .take_while(|c| !c.is_whitespace() && *c != '>' && *c != '/')
            .collect();
        (!value.is_empty()).then_some(value)
    }
}

/// Inline HTML, through the same safe subset the block renderer paints:
/// formatting tags hide and style their content, containers hide and
/// leave their words, `<br>` breaks, an image shows its alt, a script
/// or style element hides whole and inert. Nothing executes; an unknown
/// tag hides and its text stands. A tag whose close is on a later line
/// hides alone — its content styles from the next line only where the
/// block layer would nest it, which live preview leaves plain.
fn html(b: &mut Builder, src: &str, at: usize, end: usize, base: Style) -> Option<usize> {
    let text = &src[at..end];
    if let Some(comment) = text.strip_prefix("<!--") {
        let after = comment.find("-->").map_or(end, |close| at + 4 + close + 3);
        b.hide(src, at..after, base);
        return Some(after);
    }
    if text.starts_with("<!") || text.starts_with("<?") {
        let after = text.find('>').map_or(end, |close| at + close + 1);
        b.hide(src, at..after, base);
        return Some(after);
    }
    let tag = parse_tag(src, at, end)?;
    if tag.closing {
        b.hide(src, at..tag.after, base);
        return Some(tag.after);
    }
    match tag.name.as_str() {
        "br" => {
            b.replace(src, at..tag.after, "\n", base);
            return Some(tag.after);
        }
        "hr" => {
            b.replace(
                src,
                at..tag.after,
                &"─".repeat(32),
                Style {
                    ink: Ink::Faint,
                    ..base
                },
            );
            return Some(tag.after);
        }
        "img" => {
            let alt = attr(src, at..tag.after, "alt").unwrap_or_default();
            let display = if alt.is_empty() {
                "🖼".to_string()
            } else {
                format!("🖼 {alt}")
            };
            b.replace(
                src,
                at..tag.after,
                &display,
                Style {
                    ink: Ink::Muted,
                    ..base
                },
            );
            return Some(tag.after);
        }
        "input" => {
            let checkbox = attr(src, at..tag.after, "type")
                .is_some_and(|kind| kind.eq_ignore_ascii_case("checkbox"));
            if checkbox {
                let checked = src[at..tag.after].to_ascii_lowercase().contains("checked");
                b.replace(
                    src,
                    at..tag.after,
                    if checked { "☑" } else { "☐" },
                    Style {
                        ink: Ink::Accent,
                        ..base
                    },
                );
            } else {
                b.hide(src, at..tag.after, base);
            }
            return Some(tag.after);
        }
        "script" | "style" => {
            let after =
                find_close_tag(src, tag.after, end, &tag.name).map_or(end, |(_, after)| after);
            b.hide(src, at..after, base);
            return Some(after);
        }
        _ => {}
    }
    let style = match tag.name.as_str() {
        "b" | "strong" => Style { bold: true, ..base },
        "i" | "em" | "cite" | "dfn" | "var" => Style {
            italic: true,
            ..base
        },
        "code" | "kbd" | "samp" | "tt" => Style {
            mono: true,
            ink: Ink::Code,
            bg: Bg::Code,
            ..base
        },
        "s" | "del" | "strike" => Style {
            strike: true,
            ink: Ink::Muted,
            ..base
        },
        "u" | "ins" => Style {
            underline: true,
            ..base
        },
        "mark" => Style {
            bg: Bg::Highlight,
            ..base
        },
        "small" | "sub" | "sup" => Style {
            ink: Ink::Muted,
            ..base
        },
        "a" => Style {
            underline: true,
            ink: Ink::Accent,
            ..base
        },
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "summary" | "th" | "dt" => {
            Style { bold: true, ..base }
        }
        _ => base,
    };
    match find_close_tag(src, tag.after, end, &tag.name) {
        Some((close, after)) => {
            if tag.name == "summary" {
                b.replace(src, at..tag.after, "▾ ", style);
            } else {
                b.hide(src, at..tag.after, style);
            }
            inline(b, src, tag.after..close, style);
            b.hide(src, close..after, style);
            Some(after)
        }
        None => {
            b.hide(src, at..tag.after, style);
            Some(tag.after)
        }
    }
}

/// The matching `</name>` for an element opened before `from`, counting
/// nested elements of the same name: where the close tag starts and ends.
fn find_close_tag(src: &str, from: usize, end: usize, name: &str) -> Option<(usize, usize)> {
    let mut depth = 1usize;
    let mut pos = from;
    while pos < end {
        let lt = src[pos..end].find('<')? + pos;
        match parse_tag(src, lt, end) {
            Some(tag) if tag.name == name => {
                if tag.closing {
                    depth -= 1;
                    if depth == 0 {
                        return Some((lt, tag.after));
                    }
                } else if !src[lt..tag.after].trim_end_matches('>').ends_with('/') {
                    depth += 1;
                }
                pos = tag.after;
            }
            Some(tag) => pos = tag.after,
            None => pos = lt + 1,
        }
    }
    None
}

/// The slice of `items` (sorted by range start) whose ranges can
/// overlap `span`: binary-searched at both ends, backing up over any
/// range that starts before the span but reaches into it.
fn overlapping<'a, T>(
    items: &'a [T],
    span: &Range<usize>,
    range_of: impl Fn(&T) -> &Range<usize>,
) -> &'a [T] {
    let end = items.partition_point(|item| range_of(item).start < span.end);
    let mut start = items.partition_point(|item| range_of(item).start < span.start);
    while start > 0 && range_of(&items[start - 1]).end > span.start {
        start -= 1;
    }
    &items[start.min(end)..end]
}

/// Every clickable thing in `source` as live preview paints it away
/// from the caret: checkboxes and links, in document order, with
/// `source` ranges over the whole text and `shown` ranges over the
/// decorated line each stands on, offset by that line's start in the
/// source (so the two ranges of a hit are directly comparable).
/// Reference links are resolved against the document's definitions;
/// one naming no definition is not a link and does not appear.
pub fn live_hits(source: &str) -> Vec<LiveHit> {
    let lines: Vec<&str> = source.split('\n').collect();
    let analysis = analyze(&lines);
    let definitions = link_definitions(source);
    let mut hits = Vec::new();
    let mut start = 0;
    for (index, line) in lines.iter().enumerate() {
        let mut deco = decorate_with(line, &analysis.ctxs[index], &analysis.infos[index], false);
        resolve_hits(&mut deco.hits, &definitions);
        hits.extend(deco.hits.into_iter().map(|hit| LiveHit {
            source: start + hit.source.start..start + hit.source.end,
            shown: start + hit.shown.start..start + hit.shown.end,
            kind: match hit.kind {
                LiveHitKind::Checkbox { checked, mark } => LiveHitKind::Checkbox {
                    checked,
                    mark: start + mark,
                },
                link => link,
            },
        }));
        start += line.len() + 1;
    }
    hits
}

/// The document's link reference definitions, normalized label to URL:
/// `[label]: url "title"` at a line's start (quoted or indented a
/// little). The first definition of a label wins, as CommonMark has it.
fn link_definitions(source: &str) -> Vec<(String, String)> {
    if !source.contains("]:") {
        return Vec::new();
    }
    let mut definitions: Vec<(String, String)> = Vec::new();
    for line in source.lines() {
        let mut rest = line.trim_start_matches([' ', '\t']);
        while let Some(after) = rest.strip_prefix('>') {
            rest = after
                .strip_prefix(' ')
                .unwrap_or(after)
                .trim_start_matches([' ', '\t']);
        }
        let Some(rest) = rest.strip_prefix('[') else {
            continue;
        };
        let Some((label, after)) = rest.split_once("]:") else {
            continue;
        };
        if label.is_empty() || label.starts_with('^') {
            continue;
        }
        let after = after.trim();
        let url = if let Some(angle) = after.strip_prefix('<') {
            match angle.find('>') {
                Some(close) => &angle[..close],
                None => continue,
            }
        } else {
            after.split(char::is_whitespace).next().unwrap_or_default()
        };
        if url.is_empty() {
            continue;
        }
        let label = crate::normalize_label(label);
        if !definitions.iter().any(|(held, _)| *held == label) {
            definitions.push((label, url.to_string()));
        }
    }
    definitions
}

/// Resolve `reference:<label>` link placeholders (see
/// [`destination_url`]) against the document's definitions, dropping
/// a hit whose reference names nothing — in blocks that spelling is
/// prose, not a link.
fn resolve_hits(hits: &mut Vec<LiveHit>, definitions: &[(String, String)]) {
    hits.retain_mut(|hit| {
        let LiveHitKind::Link { url } = &mut hit.kind else {
            return true;
        };
        let Some(label) = url.strip_prefix("reference:") else {
            return true;
        };
        let label = crate::normalize_label(label);
        match definitions.iter().find(|(held, _)| *held == label) {
            Some((_, resolved)) => {
                *url = resolved.clone();
                true
            }
            None => false,
        }
    });
}

/// Whether `line` of `source` paints as code — a fence's body or
/// delimiters, math, frontmatter — where markdown constructs are
/// literal text, not live ones.
pub fn live_line_is_code(source: &str, line: usize) -> bool {
    let lines: Vec<&str> = source.split('\n').collect();
    let ctxs = analyze(&lines).ctxs;
    ctxs.get(line).is_some_and(|ctx| {
        matches!(
            ctx,
            Ctx::FenceOpen(_)
                | Ctx::FenceBody(_)
                | Ctx::FenceClose
                | Ctx::MathOpen
                | Ctx::MathBody(_)
                | Ctx::MathClose
                | Ctx::FrontOpen
                | Ctx::Frontmatter
                | Ctx::FrontClose
        )
    })
}

/// The lines a fold rooted at `line` hides in `source` — `line + 1..end`,
/// never the root itself — or `None` when there is nothing under it.
/// The line form of [`crate::fold::fold_range`]: a heading hides its
/// section, any other line hides the more-indented lines under it
/// (blank lines ridden over, not trailing). A line inside a fence,
/// frontmatter or math roots nothing.
pub fn live_fold_range(source: &str, line: usize) -> Option<Range<usize>> {
    let lines: Vec<&str> = source.split('\n').collect();
    let ctxs = analyze(&lines).ctxs;
    fold_range_lines(&lines, &ctxs, line)
}

/// Whether `line` can root a fold in `source` under `options`, and of
/// which kind — the line form of [`crate::fold::foldable`].
pub fn live_foldable(
    source: &str,
    line: usize,
    options: crate::FoldOptions,
) -> Option<crate::FoldKind> {
    let lines: Vec<&str> = source.split('\n').collect();
    let ctxs = analyze(&lines).ctxs;
    foldable_lines(&lines, &ctxs, line, options)
}

/// Every line that can root a fold in `source` under `options`.
pub fn live_all_foldable(source: &str, options: crate::FoldOptions) -> Vec<usize> {
    let lines: Vec<&str> = source.split('\n').collect();
    let ctxs = analyze(&lines).ctxs;
    (0..lines.len())
        .filter(|line| foldable_lines(&lines, &ctxs, *line, options).is_some())
        .collect()
}

/// The foldable lines whose range contains `line`, plus `line` itself
/// when it is foldable, shallowest first — the line form of
/// [`crate::fold::enclosing`].
pub fn live_enclosing(source: &str, line: usize, options: crate::FoldOptions) -> Vec<usize> {
    let lines: Vec<&str> = source.split('\n').collect();
    let ctxs = analyze(&lines).ctxs;
    (0..=line.min(lines.len().saturating_sub(1)))
        .filter(|root| {
            foldable_lines(&lines, &ctxs, *root, options).is_some()
                && (*root == line
                    || fold_range_lines(&lines, &ctxs, *root)
                        .is_some_and(|range| range.contains(&line)))
        })
        .collect()
}

fn foldable_lines(
    lines: &[&str],
    ctxs: &[Ctx],
    line: usize,
    options: crate::FoldOptions,
) -> Option<crate::FoldKind> {
    let text = lines.get(line)?;
    if !matches!(ctxs[line], Ctx::Normal | Ctx::CalloutBody(_)) {
        return None;
    }
    let kind = if heading_level(text).is_some() {
        crate::FoldKind::Heading
    } else {
        crate::FoldKind::Indent
    };
    let allowed = match kind {
        crate::FoldKind::Heading => options.heading,
        crate::FoldKind::Indent => options.indent,
    };
    (allowed && fold_range_lines(lines, ctxs, line).is_some()).then_some(kind)
}

fn fold_range_lines(lines: &[&str], ctxs: &[Ctx], line: usize) -> Option<Range<usize>> {
    let text = lines.get(line)?;
    if !matches!(ctxs[line], Ctx::Normal | Ctx::CalloutBody(_)) {
        return None;
    }
    let end = if let Some(level) = heading_level(text) {
        let mut end = line + 1;
        while end < lines.len() {
            if matches!(ctxs[end], Ctx::Normal | Ctx::CalloutBody(_))
                && heading_level(lines[end]).is_some_and(|next| next <= level)
            {
                break;
            }
            end += 1;
        }
        end
    } else {
        let indent = indent_of(text);
        let mut end = line + 1;
        let mut scan = line + 1;
        while scan < lines.len() {
            if lines[scan].trim().is_empty() {
                scan += 1;
            } else if indent_of(lines[scan]) > indent
                && matches!(
                    ctxs[scan],
                    Ctx::Normal | Ctx::CalloutBody(_) | Ctx::TableRow(..)
                )
            {
                scan += 1;
                end = scan;
            } else {
                break;
            }
        }
        end
    };
    (end > line + 1).then_some(line + 1..end)
}

/// A line's indent in columns, a tab counting four.
fn indent_of(line: &str) -> usize {
    line.chars()
        .take_while(|c| matches!(c, ' ' | '\t'))
        .map(|c| if c == '\t' { 4 } else { 1 })
        .sum()
}

/// Which lines the folded roots hide — the line form of
/// [`crate::fold::hidden`]. A root that no longer folds hides nothing.
pub(super) fn hidden_lines(
    lines: &[&str],
    ctxs: &[Ctx],
    folded: &std::collections::BTreeSet<usize>,
    options: crate::FoldOptions,
) -> Vec<bool> {
    let mut hidden = vec![false; lines.len()];
    for root in folded {
        if foldable_lines(lines, ctxs, *root, options).is_none() {
            continue;
        }
        if let Some(range) = fold_range_lines(lines, ctxs, *root) {
            for at in range {
                if at < hidden.len() {
                    hidden[at] = true;
                }
            }
        }
    }
    hidden
}

/// The lines `folded` roots hide in a text-buffer render, with any
/// line the selection touches kept visible — the caret must not sit
/// in the dark because a host restored a fold over it.
pub(super) fn source_hidden(
    code: &str,
    ranges: &[Range<usize>],
    folded: &std::collections::BTreeSet<usize>,
    options: crate::FoldOptions,
    selection: Option<Selection>,
) -> Vec<bool> {
    if folded.is_empty() {
        return vec![false; ranges.len()];
    }
    let lines: Vec<&str> = ranges.iter().map(|range| &code[range.clone()]).collect();
    let ctxs = analyze(&lines).ctxs;
    let mut hidden = hidden_lines(&lines, &ctxs, folded, options);
    if let Some(selection) = selection {
        let (start, end) = selection.ordered();
        if start.block == 0 && start.part == Part::Code {
            let end = if end.block == 0 {
                end.offset
            } else {
                code.len()
            };
            for (index, span) in ranges.iter().enumerate() {
                if span.start <= end && start.offset <= span.end {
                    hidden[index] = false;
                }
            }
        }
    }
    hidden
}

/// What paints with a decorated line: the selection and annotations under
/// it, the caret and the text they leave unreadable over it. The ranges it
/// holds are source offsets over the whole text, as [`RowPaint`]'s are; each
/// line maps its slice through its own [`Shown`] before painting, so a wash
/// over `**bold**` covers the bold word it shows as, and a caret inside
/// hidden syntax lands where that syntax collapsed to.
#[derive(Clone)]
struct LiveRowPaint {
    caret: Option<usize>,
    /// The grapheme after the caret, over the whole text.
    glyph: Option<Range<usize>>,
    affinity: Affinity,
    shape: ui::input::CaretShape,
    height: ui::input::CaretHeight,
    hollow: bool,
    font: SharedString,
    /// Washes over the whole text, in the order given.
    washes: Rc<[(Range<usize>, Hsla)]>,
    /// Wavy (misspelling) and straight (composition) underlines over
    /// the whole text, in source offsets like the washes.
    underlines: Rc<[(Range<usize>, Hsla, bool)]>,
    selection: Option<(Range<usize>, Hsla)>,
    caret_color: Hsla,
    /// What the text is painted on.
    page: Hsla,
}

impl LiveRowPaint {
    fn new(overlay: &Overlay, code: &str, theme: &Theme) -> Self {
        let caret = overlay.caret_painted();
        // One pass over the annotations, split by paint kind and
        // sorted by start so each line binary-searches its slice
        // instead of scanning every wash in the document (a note can
        // carry thousands of misspellings). Misspellings underline
        // here as they do in blocks: the ranges arrive in source
        // offsets over prose the caller checked (see
        // `live_prose_ranges`), and each line maps its slice through
        // its Shown pairs, so the squiggle sits under the word as
        // shown, marks hidden or revealed.
        let mut washes: Vec<(Range<usize>, Hsla)> = Vec::new();
        let mut underlines: Vec<(Range<usize>, Hsla, bool)> = Vec::new();
        for (range, paint) in overlay.annotated(code.len(), theme) {
            match paint {
                AnnotationPaint::Wash(color) => washes.push((range, color)),
                AnnotationPaint::Misspelled(color) => underlines.push((range, color, true)),
                AnnotationPaint::Composing(color) => underlines.push((range, color, false)),
            }
        }
        washes.sort_by_key(|(range, _)| range.start);
        underlines.sort_by_key(|(range, _, _)| range.start);
        Self {
            caret,
            glyph: caret.and_then(|offset| overlay.covered(code, offset)),
            affinity: overlay.affinity(),
            shape: overlay.caret_shape,
            height: overlay.caret_height,
            hollow: overlay.caret_hollow(),
            font: theme.font_body.clone(),
            washes: washes.into(),
            underlines: underlines.into(),
            selection: overlay
                .selected(code.len())
                .map(|range| (range, theme.selection)),
            caret_color: theme.caret,
            page: theme.bg,
        }
    }

    /// The same paint, its caret hollow or not.
    fn hollow(&self, hollow: bool) -> Self {
        Self {
            hollow,
            ..self.clone()
        }
    }

    /// The layers over one line, in its shown offsets: clipped to the line
    /// in source offsets first, then each range mapped through `shown` — an
    /// end inside hidden syntax takes the whole atom it collapsed into.
    fn layers(&self, span: &Range<usize>, shown: &Shown) -> Layers<()> {
        let clip = |range: &Range<usize>| {
            let (from, to) = (range.start.max(span.start), range.end.min(span.end));
            (from < to).then(|| shown.range(&(from - span.start..to - span.start)))
        };
        let mut layers = Layers::new();
        for (range, color) in overlapping(&self.washes, span, |(range, _)| range) {
            if let Some(range) = clip(range) {
                layers = layers.wash(range, *color, ());
            }
        }
        if let Some((range, color)) = &self.selection
            && let Some(range) = clip(range)
        {
            layers = layers.select(range, *color, ());
        }
        layers
    }

    /// The underlines over one line, in its shown offsets.
    fn underlines_for(
        &self,
        span: &Range<usize>,
        shown: &Shown,
    ) -> Vec<(Range<usize>, Hsla, bool)> {
        overlapping(&self.underlines, span, |(range, _, _)| range)
            .iter()
            .filter_map(|(range, color, wavy)| {
                let (from, to) = (range.start.max(span.start), range.end.min(span.end));
                (from < to).then(|| {
                    (
                        shown.range(&(from - span.start..to - span.start)),
                        *color,
                        *wavy,
                    )
                })
            })
            .collect()
    }

    fn paint_under(
        &self,
        span: &Range<usize>,
        shown: &Shown,
        layout: &TextLayout,
        align: TextAlign,
        window: &mut Window,
    ) {
        for (range, color, ()) in self.layers(span, shown).painted() {
            for rect in range_rects(layout, range, 0.0, 0.0, align) {
                window.paint_quad(quad(
                    rect,
                    px(theme::layout::LENGTH_2),
                    color,
                    px(theme::layout::LENGTH_0),
                    gpui::transparent_black(),
                    BorderStyle::default(),
                ));
            }
        }
    }

    /// `runs` are the line's shown runs, `span` its slice of the whole text,
    /// `size` the size it is set at (a heading's caret is a heading's).
    #[allow(clippy::too_many_arguments)]
    fn paint_over(
        &self,
        span: &Range<usize>,
        shown: &Shown,
        layout: &TextLayout,
        runs: &[TextRun],
        size: f32,
        align: TextAlign,
        window: &mut Window,
    ) {
        let layers = self.layers(span, shown);
        // The overdraw walks logical offsets as visual ones; over an RTL
        // string it would re-ink glyphs in the wrong places. The underlay's
        // rects still paint. (The same guard `RowPaint` keeps.)
        if align == TextAlign::Left && !crate::bidi::contains_rtl(&layout.text()) {
            ui::input::overdraw::paint(
                layout.line_layouts().iter().map(|line| &**line),
                layout.bounds().origin,
                layout.line_height(),
                px(theme::layout::LENGTH_2),
                &ui::input::overdraw::overdraws(runs, self.page, &layers),
                window,
            );
        }
        if let Some(offset) = self.caret.filter(|at| span.contains(at) || *at == span.end) {
            let at = shown.at(offset - span.start);
            let glyph = self
                .glyph
                .as_ref()
                .filter(|_| self.shape.cuts_out(self.hollow))
                .map(|glyph| shown.range(&(glyph.start - span.start..glyph.end - span.start)));
            paint_caret(
                layout,
                at,
                self.affinity,
                align,
                glyph.as_ref(),
                CaretPaint {
                    shape: self.shape,
                    height: self.height,
                    hollow: self.hollow,
                    color: self.caret_color,
                    cover: ui::input::caret::cover(runs, at, self.page, &layers, self.caret_color),
                    size,
                    face: font(self.font.clone()),
                },
                window,
            );
        }
    }
}

/// The metrics a kind of line is set at: size, line height, base weight.
fn metrics(kind: Kind, typography: &Typography) -> (f32, f32, FontWeight) {
    let metrics = match kind {
        Kind::Body => typography.body,
        Kind::Math => {
            let body = typography.body;
            return (body.size() * 1.18, body.line_height() * 1.25, body.weight);
        }
        Kind::Heading(level) => typography.heading(level),
        Kind::Code => typography.code,
        // A collapsed delimiter: a sliver of band, no text.
        Kind::Collapsed => return (6.0, 6.0, FontWeight::NORMAL),
    };
    (metrics.size(), metrics.line_height(), metrics.weight)
}

/// Where a `#fragment` or footnote click lands in the source: heading
/// anchors (GitHub slugs, duplicates suffixed) and footnote definitions,
/// each at its line's start offset. Lines inside a fence, frontmatter
/// or math name nothing, as the parser would have it.
fn jump_targets(
    lines: &[&str],
    ranges: &[Range<usize>],
    ctxs: &[Ctx],
) -> (Vec<(String, usize)>, Vec<(String, usize)>) {
    let mut anchors: Vec<(String, usize)> = Vec::new();
    let mut footnotes = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if !matches!(ctxs[index], Ctx::Normal | Ctx::CalloutBody(_)) {
            continue;
        }
        let at = ranges[index].start;
        if let Some(level) = heading_level(line) {
            let text = plain_heading(line, level);
            let slug = crate::doc::slug(&text);
            let taken = anchors
                .iter()
                .filter(|(held, _)| *held == slug || held.starts_with(&format!("{slug}-")))
                .count();
            let anchor = if taken == 0 {
                slug
            } else {
                format!("{slug}-{taken}")
            };
            anchors.push((anchor, at));
        }
        let rest = line.trim_start_matches(' ');
        if let Some(label_end) = footnote_def(rest, 0..rest.len()) {
            footnotes.push((
                crate::normalize_label(&rest[2..label_end]),
                at + (line.len() - rest.len()),
            ));
        }
    }
    (anchors, footnotes)
}

/// A heading line's words as the parser reads them, near enough for a
/// slug: hashes and quote markers off, closing hashes off, inline
/// markup stripped to its text.
fn plain_heading(line: &str, level: u8) -> String {
    let mut rest = line.trim_start_matches(' ');
    while let Some(after) = rest.strip_prefix('>') {
        rest = after.strip_prefix(' ').unwrap_or(after);
    }
    let rest = rest[level as usize..].trim();
    let rest = rest.trim_end_matches('#').trim_end();
    let mut out = String::with_capacity(rest.len());
    let mut chars = rest.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '*' | '_' | '~' | '`' => {}
            '[' => {
                // `[[target|alias]]` reads as the alias, `[label](url)`
                // as the label; a bare bracket is a bracket.
                let tail: String = chars.clone().collect();
                if let Some(close) = tail.find(']') {
                    let label = &tail[..close];
                    let label = label.rsplit('|').next().unwrap_or(label);
                    out.push_str(label.trim_start_matches('['));
                    for _ in 0..close {
                        chars.next();
                    }
                    // The closing bracket itself, and a destination
                    // or second bracket after it, are machinery.
                    chars.next();
                    if chars.peek() == Some(&'(') || chars.peek() == Some(&'[') {
                        let closer = if chars.peek() == Some(&'(') { ')' } else { ']' };
                        for c in chars.by_ref() {
                            if c == closer {
                                break;
                            }
                        }
                    }
                } else {
                    out.push(c);
                }
            }
            _ => out.push(c),
        }
    }
    out.trim().to_string()
}

/// A fence body line's runs recoloured by the highlighter's spans over
/// the whole fence: each span clipped to this line (which starts at
/// `start` in the code) and rebased, splitting the plain mono run the
/// decoration made. Layout does not move — only ink changes.
fn apply_syntax(
    runs: &[(usize, Style)],
    text_len: usize,
    spans: &[Span],
    start: usize,
) -> Vec<(usize, Style)> {
    let base = runs
        .first()
        .map_or_else(Style::default, |(_, style)| *style);
    let mut out: Vec<(usize, Style)> = Vec::new();
    let push = |out: &mut Vec<(usize, Style)>, len: usize, style: Style| {
        if len == 0 {
            return;
        }
        match out.last_mut() {
            Some((held_len, held)) if *held == style => *held_len += len,
            _ => out.push((len, style)),
        }
    };
    let mut pos = 0;
    for (range, kind) in spans {
        let from = range.start.clamp(start, start + text_len) - start;
        let to = range.end.clamp(start, start + text_len) - start;
        if to <= pos || from >= text_len {
            continue;
        }
        let from = from.max(pos);
        if from > pos {
            push(&mut out, from - pos, base);
        }
        push(
            &mut out,
            to - from,
            Style {
                ink: Ink::Syntax(*kind),
                ..base
            },
        );
        pos = to;
    }
    if pos < text_len {
        push(&mut out, text_len - pos, base);
    }
    if out.is_empty() {
        out.push((0, base));
    }
    out
}

/// A decoration's runs resolved against the theme, cut at the
/// spellcheck/composition underlines so gpui paints their squiggles
/// with the glyphs (the block renderer's `with_underlines`).
fn runs_for(
    deco: &Deco,
    theme: &Theme,
    base_weight: FontWeight,
    highlight: crate::HighlightPaint,
    underlines: &[(Range<usize>, Hsla, bool)],
) -> Vec<TextRun> {
    let mut runs: Vec<TextRun> = deco
        .runs
        .iter()
        .map(|(len, style)| {
            let mut face = font(if style.mono {
                theme.font_mono.clone()
            } else {
                theme.font_body.clone()
            });
            face.weight = if style.bold {
                FontWeight::BOLD
            } else {
                base_weight
            };
            if style.italic {
                face.style = FontStyle::Italic;
            }
            TextRun {
                len: *len,
                font: face,
                color: style.ink.color(theme),
                background_color: match style.bg {
                    Bg::None => None,
                    Bg::Code => Some(theme.code_wash),
                    Bg::Highlight => Some(highlight(crate::HighlightColor::Yellow, theme)),
                    Bg::Tag => Some(theme.accent.opacity(0.14)),
                },
                underline: style.underline.then_some(UnderlineStyle {
                    color: Some(theme.text_muted),
                    thickness: px(theme::layout::LENGTH_1),
                    wavy: false,
                }),
                strikethrough: style.strike.then_some(StrikethroughStyle {
                    thickness: px(theme::layout::LENGTH_1),
                    color: Some(theme.text_muted),
                }),
            }
        })
        .collect();
    if runs.is_empty() {
        // An empty line still needs a run to shape (a collapsed delimiter,
        // a blank line): the source view's lines carry a zero-length one.
        runs.push(TextRun {
            len: 0,
            font: font(theme.font_body.clone()),
            color: theme.text,
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }
    with_underlines(runs, underlines)
}

/// One decorated line as an element: its shown text with runs resolved
/// against the theme, the canvas under it recording its layout with its
/// [`Shown`] pairs and painting the washes, the canvas over it painting the
/// caret. `span` is the line's slice of the whole source.
#[allow(clippy::too_many_arguments)]
fn line_element(
    mut deco: Deco,
    span: Range<usize>,
    paint: &LiveRowPaint,
    theme: &Theme,
    typography: &Typography,
    highlight: crate::HighlightPaint,
    layouts: Option<&BlockLayouts>,
    opacity: f32,
    syntax: Option<Highlights>,
    base: Option<&Path>,
) -> AnyElement {
    if let (Some(info), Some(spans)) = (&deco.syntax, &syntax) {
        deco.runs = apply_syntax(&deco.runs, deco.text.len(), &spans.spans, info.start);
    }
    aligned_element(
        deco,
        span,
        paint,
        theme,
        typography,
        highlight,
        layouts,
        opacity,
        TextAlign::Left,
        true,
        base,
    )
}

/// [`line_element`] at an alignment and without the line's own side
/// padding — a table cell, whose container pads and aligns it.
#[allow(clippy::too_many_arguments)]
fn aligned_element(
    deco: Deco,
    span: Range<usize>,
    paint: &LiveRowPaint,
    theme: &Theme,
    typography: &Typography,
    highlight: crate::HighlightPaint,
    layouts: Option<&BlockLayouts>,
    opacity: f32,
    align: TextAlign,
    pad: bool,
    base: Option<&Path>,
) -> AnyElement {
    let (size, line_height, base_weight) = metrics(deco.kind, typography);
    let shown = deco.shown();
    let underlines = paint.underlines_for(&span, &shown);
    let runs = runs_for(&deco, theme, base_weight, highlight, &underlines);
    let styled = StyledText::new(SharedString::from(deco.text)).with_runs(runs.clone());
    let layout = styled.layout().clone();
    // The line's links hover as the block text paint wires them. The
    // click itself is the host's ([`follow_live_link`]): the press
    // places the caret and reveals the line, so by the release the
    // label no longer stands where it was pressed, and a range test
    // against the revealed text would miss short labels entirely.
    let links: Vec<(Range<usize>, String)> = deco
        .hits
        .iter()
        .filter_map(|hit| match &hit.kind {
            LiveHitKind::Link { url } => Some((hit.shown.clone(), url.clone())),
            LiveHitKind::Checkbox { .. } => None,
        })
        .collect();
    let painted: AnyElement = if links.is_empty() {
        styled.into_any_element()
    } else {
        let hovered = links.clone();
        let hover_base = base.map(Path::to_path_buf);
        let delay_base = hover_base.clone();
        let trigger =
            InteractiveText::new(ElementId::named_usize("md-live-text", span.start), styled);
        let delayed = hovered.clone();
        HoverCard::attach_text_delayed(
            trigger,
            move |at, cx| {
                let Some((_, url)) = delayed.iter().find(|(range, _)| range.contains(&at)) else {
                    return std::time::Duration::ZERO;
                };
                let link = crate::Link::new(url, delay_base.as_deref());
                crate::app::link::hover_delay(link, cx)
            },
            move |at, _, _| {
                let (_, url) = hovered.iter().find(|(range, _)| range.contains(&at))?;
                let url = url.clone();
                let base = hover_base.clone();
                Some(move |window: &mut Window, cx: &mut App| {
                    let link = crate::Link::new(&url, base.as_deref());
                    crate::app::link::hover(link, window, cx)
                })
            },
        )
        .into_any_element()
    };
    let over = {
        let (span, shown, layout, paint) =
            (span.clone(), shown.clone(), layout.clone(), paint.clone());
        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                paint.paint_over(&span, &shown, &layout, &runs, size, align, window)
            },
        )
        .absolute()
        .size_full()
    };
    let sink = layouts.cloned();
    let paint = paint.clone();
    let hits = deco.hits.clone();
    let underlay = canvas(
        |_, _, _| (),
        move |_, _, window, _| {
            if let Some(sink) = &sink {
                sink.record(
                    0,
                    Part::Code,
                    span.clone(),
                    layout.clone(),
                    shown.clone(),
                    align,
                );
                for hit in &hits {
                    let (mark, url) = match &hit.kind {
                        LiveHitKind::Checkbox { mark, .. } => (Some(span.start + mark), None),
                        LiveHitKind::Link { url } => (None, Some(url.clone())),
                    };
                    for rect in range_rects(&layout, &hit.shown, 0.0, 0.0, align) {
                        sink.record_live_hit(mark, url.clone(), rect);
                    }
                }
            }
            paint.paint_under(&span, &shown, &layout, align, window);
        },
    )
    .absolute()
    .size_full();
    let text = div()
        .relative()
        .child(underlay)
        .child(painted)
        .child(over)
        // The press's modifiers are recorded for `follow` either way
        // (Ctrl/Cmd+click routing), as in blocks.
        .on_mouse_down(MouseButton::Left, move |event, _, _| {
            crate::app::link::note_press(event.modifiers);
        });
    let mut line = div()
        .when(pad, |el| el.px(px(CODE_PADDING_X)))
        .opacity(opacity)
        .text_size(px(size))
        .line_height(px(line_height));
    line = match align {
        TextAlign::Left => line,
        TextAlign::Center => line.text_center(),
        TextAlign::Right => line.text_right(),
    };
    line = match deco.band {
        Band::None => line,
        Band::Code => line.bg(theme.ink(0.035)),
        Band::Callout(class) => line.bg(callout_color(class, theme).opacity(0.08)),
        Band::Properties => line.bg(theme.ink(0.05)),
    };
    line.child(text).into_any_element()
}

/// Which lines paint as widgets, which lines a widget hides, and which
/// lines reveal because the caret is inside their fence. Pure: lines,
/// their contexts and the reveal range in, the plan out.
struct Plan {
    /// The widget a line carries, at the fence's opening line or the
    /// sole construct's line.
    widgets: Vec<Option<Widget>>,
    /// Lines a fence widget replaces: its body and closing lines.
    hidden: Vec<bool>,
    /// Lines of a widget fence the caret or selection touches: the whole
    /// fence reveals, not only the touched line, so the opening line
    /// shows its ``` spelling rather than a label while its body is
    /// being edited.
    force_reveal: Vec<bool>,
}

/// A line opening an inline SVG diagram.
fn svg_open(line: &str) -> bool {
    let lower = line.trim_start().to_ascii_lowercase();
    lower.starts_with("<svg") && lower[4..].starts_with(['>', ' ', '\t'])
}

fn plan(
    lines: &[&str],
    ranges: &[Range<usize>],
    ctxs: &[Ctx],
    reveal: Option<&Range<usize>>,
) -> Plan {
    let touched = |span: &Range<usize>| {
        reveal.is_some_and(|range| span.start <= range.end && range.start <= span.end)
    };
    let mut widgets: Vec<Option<Widget>> = vec![None; lines.len()];
    let mut hidden = vec![false; lines.len()];
    let mut force_reveal = vec![false; lines.len()];
    let mut embeds = 0usize;
    let mut index = 0;
    while index < lines.len() {
        if let Ctx::FenceOpen(lang) = &ctxs[index] {
            // The fence's last line: its closing line, or the document's
            // end for a fence never closed.
            let mut last = index;
            while last + 1 < lines.len() && matches!(ctxs[last + 1], Ctx::FenceBody(_)) {
                last += 1;
            }
            if last + 1 < lines.len() && matches!(ctxs[last + 1], Ctx::FenceClose) {
                last += 1;
            }
            // The language as the block parser reads the info string: a
            // trailing size is the fence's stated height, and anything
            // else after the name is part of the name — `mermaid foo`
            // paints as code in blocks, and here too.
            let info = lines[index][lang.start..].trim();
            let (language, height) = crate::parse::split_size(info);
            if fence_paints(language) {
                let span = ranges[index].start..ranges[last].end;
                if touched(&span) {
                    for line in index..=last {
                        force_reveal[line] = true;
                    }
                } else {
                    let body_start = (ranges[index].end + 1).min(ranges[last].end);
                    let body_end = if matches!(ctxs[last], Ctx::FenceClose) {
                        ranges[last].start.saturating_sub(1).max(body_start)
                    } else {
                        ranges[last].end
                    };
                    widgets[index] = Some(Widget::Fence {
                        language: language.to_string(),
                        code: body_start..body_end,
                        height,
                        span,
                    });
                    for line in index + 1..=last {
                        hidden[line] = true;
                    }
                }
            }
            index = last + 1;
            continue;
        }
        // Inline `<svg>…</svg>` opening at the line's start, closing
        // on this line or a later one: a diagram widget, like a
        // fence. Without this the tags hide as HTML and the
        // diagram's text labels paint as stray prose.
        if matches!(ctxs[index], Ctx::Normal) && svg_open(lines[index]) {
            let mut last = index;
            while last < lines.len() && !lines[last].to_ascii_lowercase().contains("</svg>") {
                last += 1;
            }
            if last < lines.len() {
                let span = ranges[index].start..ranges[last].end;
                if touched(&span) {
                    for line in index..=last {
                        force_reveal[line] = true;
                    }
                } else {
                    widgets[index] = Some(Widget::Svg { span });
                    for line in index + 1..=last {
                        hidden[line] = true;
                    }
                }
                index = last + 1;
                continue;
            }
        }
        if matches!(ctxs[index], Ctx::Normal) {
            // Alone on its line, or alone after a list marker: a picture
            // pasted into a list item is still the item's picture.
            let line = lines[index];
            let indent = line.len() - line.trim_start_matches(' ').len();
            let construct = sole(line).or_else(|| {
                let item = list_item(line, indent..line.len())?;
                match sole(&line[item.content..]) {
                    Some(Sole::Image {
                        url,
                        alt,
                        width,
                        range,
                    }) => Some(Sole::Image {
                        url,
                        alt,
                        width,
                        range: item.content + range.start..item.content + range.end,
                    }),
                    Some(Sole::Embed {
                        destination,
                        display,
                        range,
                    }) => Some(Sole::Embed {
                        destination,
                        display,
                        range: item.content + range.start..item.content + range.end,
                    }),
                    None => None,
                }
            });
            match construct {
                Some(Sole::Image {
                    url,
                    alt,
                    width,
                    range,
                }) if !touched(&ranges[index]) => {
                    widgets[index] = Some(Widget::Image {
                        url,
                        alt,
                        width,
                        span: ranges[index].start + range.start..ranges[index].start + range.end,
                    });
                }
                Some(Sole::Embed {
                    destination,
                    display,
                    range,
                }) => {
                    // Counted whether or not this one paints, so an
                    // embed's place past the cap does not move when the
                    // caret enters another.
                    let capped = embeds >= MAX_EMBEDS_PER_DOC;
                    embeds += 1;
                    if !touched(&ranges[index]) {
                        widgets[index] = Some(Widget::Embed {
                            destination,
                            display,
                            capped,
                            span: ranges[index].start + range.start
                                ..ranges[index].start + range.end,
                        });
                    }
                }
                _ => {}
            }
        }
        index += 1;
    }
    Plan {
        widgets,
        hidden,
        force_reveal,
    }
}

/// One table in the document: its lines (header, delimiter, body rows)
/// and its shape. Painted as one grid element at the header's column
/// item, the other lines hidden from the column — the grid records
/// each cell's layout against its own source range, so clicks and the
/// caret resolve cell by cell exactly as they do line by line.
#[derive(Clone)]
struct TableGroup {
    lines: Range<usize>,
    shape: Rc<TableShape>,
}

/// Live preview's per-frame tables over one [`SourceText`], cached on
/// it: the document analysis (contexts, line infos, callouts, math
/// blocks), table groups and the widget plan depend only on the text
/// and the revealed lines; height keys and guesses also on the type
/// size and the gutter. A frame that changes none of those —
/// scrolling, the caret blink, typing within the revealed line —
/// reuses the lot instead of rescanning the document; a keystroke
/// rebuilds the analysis (one linear scan) but redecorates only the
/// lines whose text, context or info moved, through
/// [`decorate_cached`]. The analysis and the plan are cached together,
/// keyed by the same generation, so a frame can never pair fresh
/// contexts with a stale plan or stale line infos.
#[derive(Clone)]
pub(super) struct LiveFrame {
    generation: u64,
    typo_key: u64,
    gutter_bits: u32,
    /// The folded roots + options this frame's hidden lines answer to.
    fold_key: u64,
    /// Link reference definitions, for resolving reference-link hits.
    definitions: Rc<[(String, String)]>,
    ctxs: Rc<[Ctx]>,
    infos: Rc<[LineInfo]>,
    callouts: Rc<[CalloutSpan]>,
    math: Rc<[Range<usize>]>,
    groups: Rc<[TableGroup]>,
    /// The table group each line belongs to, if any.
    group_of: Rc<[Option<usize>]>,
    widgets: Rc<[Option<Widget>]>,
    /// Lines a widget fence reveals whole (see [`Plan::force_reveal`]).
    force_reveal: Rc<[bool]>,
    /// The reveal range, widened to whole display-math blocks: the
    /// formula typesets on one line and collapses the rest, so
    /// editing any of it shows all of its source.
    reveal: Option<Range<usize>>,
    reveal_lines: Option<Range<usize>>,
    keys: Rc<[u64]>,
    guesses: Rc<[Guess]>,
    gaps: Rc<[Pixels]>,
    /// Column-hidden lines: a widget fence's body and closing lines, a
    /// table's non-header lines, a folded callout's body, and the lines
    /// under a folded root. (Comment,
    /// script and collapsed-math lines are not hidden here: they
    /// paint as the collapsed sliver their decoration gives them.)
    hidden: Rc<[bool]>,
    /// The widget-hidden subset of `hidden`, so the no-layouts path —
    /// which cannot paint widgets and shows their source decorated
    /// instead — can keep those lines.
    widget_hidden: Rc<[bool]>,
    /// The line-fold subset of `hidden`, so the no-layouts path keeps
    /// widget lines only when no fold hides them too.
    fold_hidden: Rc<[bool]>,
    /// The column item painting each line: itself, or the visible
    /// line above that carries it (a table's header, a widget fence's
    /// opening line, a folded callout's title).
    item_of: Rc<[usize]>,
}

fn typo_key(typography: &Typography) -> u64 {
    let mut hasher = DefaultHasher::new();
    typography.body.size().to_bits().hash(&mut hasher);
    typography.body.line_height().to_bits().hash(&mut hasher);
    typography.code.size().to_bits().hash(&mut hasher);
    typography.code.line_height().to_bits().hash(&mut hasher);
    for level in 1..=6 {
        typography.heading(level).size().to_bits().hash(&mut hasher);
        typography
            .heading(level)
            .line_height()
            .to_bits()
            .hash(&mut hasher);
    }
    hasher.finish()
}

/// What a visible line is, for spacing: the block it belongs to, at the
/// grain the gap above it is decided. Internal lines of a multi-line
/// block (a fence's body, math, frontmatter) and transparent slivers
/// (a comment, a setext underline) carry no gap and do not move the
/// previous-block marker, so the block after them spaces from the
/// block they belong to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Blank,
    Heading(u8),
    List,
    Para,
    /// An indented continuation of the paragraph or item above.
    Continuation,
    Quote,
    /// A block that stands alone: a widget, a table grid, a fence, a
    /// rule, display math, an indented code block.
    Block,
    Frontmatter,
    Internal,
    Transparent,
}

fn role_of(line: &str, ctx: &Ctx, widget: bool, table: bool) -> Role {
    if widget || table {
        return Role::Block;
    }
    match ctx {
        Ctx::FenceOpen(_) | Ctx::MathOpen | Ctx::IndentedCode => return Role::Block,
        Ctx::FenceBody(_)
        | Ctx::FenceClose
        | Ctx::MathBody(_)
        | Ctx::MathClose
        | Ctx::Frontmatter
        | Ctx::FrontClose
        | Ctx::TableDelim
        | Ctx::TableRow(..) => return Role::Internal,
        Ctx::FrontOpen => return Role::Frontmatter,
        Ctx::SetextHeading(level) => return Role::Heading(*level),
        Ctx::SetextUnderline | Ctx::CommentBody | Ctx::HtmlHidden | Ctx::FootnoteBody => {
            return Role::Transparent;
        }
        Ctx::TableHeader(_) => return Role::Block,
        Ctx::QuoteLazy(_) => return Role::Quote,
        Ctx::Normal | Ctx::CalloutBody(_) => {}
    }
    // Past any quote bars: a quoted heading or list spaces as itself,
    // a quoted paragraph as a quote.
    let mut rest = line.trim_start_matches(' ');
    let mut quoted = matches!(ctx, Ctx::CalloutBody(_));
    while let Some(after) = rest.strip_prefix('>') {
        quoted = true;
        rest = after.strip_prefix(' ').unwrap_or(after);
    }
    if rest.trim().is_empty() {
        return Role::Blank;
    }
    if let Some(level) = heading_level(line) {
        return Role::Heading(level);
    }
    let indent = rest.len() - rest.trim_start_matches(' ').len();
    let content = &rest[indent..];
    if indent <= 3 && is_rule(content) {
        return Role::Block;
    }
    if list_item(rest, indent..rest.len()).is_some() {
        return Role::List;
    }
    if quoted {
        return Role::Quote;
    }
    if indent >= 2 {
        return Role::Continuation;
    }
    Role::Para
}

/// The gap above each line, in the typography's em tokens — Obsidian's
/// rhythm in live preview. Blank lines keep their own row height (the
/// caret still lands on them, row mapping is untouched: these are
/// column gaps, not fake rows) and the token gap for the boundary
/// they separate is added above the next block, as Obsidian keeps
/// both. Consecutive lines of one paragraph or quote, and a block's
/// internal lines, get nothing; list items get `list_gap`; a heading
/// gets `heading_top` above and `heading_bottom` below; everything
/// else that starts a block — a paragraph after a blank, a widget, a
/// table, a fence — gets `block_gap`. Hidden lines get nothing and do
/// not break the boundary they sit inside. The tokens are em of the
/// body size, so zoom scales the gaps with the type at any scale.
fn column_gaps(
    lines: &[&str],
    ctxs: &[Ctx],
    hidden: &[bool],
    widgets: &[bool],
    tables: &[bool],
    typography: &Typography,
) -> Vec<f32> {
    let mut gaps = vec![0.0; lines.len()];
    let mut previous: Option<Role> = None;
    let mut blank_between = false;
    for index in 0..lines.len() {
        if hidden.get(index).copied().unwrap_or(false) {
            continue;
        }
        let role = role_of(
            lines[index],
            &ctxs[index],
            widgets.get(index).copied().unwrap_or(false),
            tables.get(index).copied().unwrap_or(false),
        );
        match role {
            Role::Blank => {
                blank_between = true;
                continue;
            }
            Role::Internal | Role::Transparent => continue,
            _ => {}
        }
        if let Some(prev) = previous {
            gaps[index] = match (prev, role) {
                (_, Role::Heading(level)) if prev != Role::Frontmatter => {
                    typography.heading_top(level)
                }
                (Role::Heading(_), _) => typography.heading_bottom(),
                (Role::List, Role::List) => typography.list_gap(),
                (Role::List, Role::Continuation) | (Role::Para, Role::Continuation) => {
                    if blank_between {
                        typography.list_gap()
                    } else {
                        0.0
                    }
                }
                (Role::Para, Role::List) | (Role::List, Role::Para) if !blank_between => {
                    typography.list_gap()
                }
                (Role::Para, Role::Para) | (Role::Quote, Role::Quote) if !blank_between => 0.0,
                _ => typography.block_gap(),
            };
        }
        previous = Some(role);
        blank_between = false;
    }
    gaps
}

/// The frame tables for `source` as it stands, from its cache where
/// the text, type size, gutter and revealed lines are unchanged.
/// `reveal` is the caret/selection's source range before math
/// widening; the frame carries the widened range.
fn live_frame(
    source: &SourceText,
    reveal: &Option<Range<usize>>,
    typography: &Typography,
    gutter_width: f32,
    folded_roots: &std::collections::BTreeSet<usize>,
    fold_options: crate::FoldOptions,
    cx: &mut App,
) -> LiveFrame {
    let code: &str = &source.code;
    let typo = typo_key(typography);
    let fold_key = {
        let mut hasher = DefaultHasher::new();
        folded_roots.hash(&mut hasher);
        fold_options.heading.hash(&mut hasher);
        fold_options.indent.hash(&mut hasher);
        hasher.finish()
    };
    let lines: Vec<&str> = source
        .ranges
        .iter()
        .map(|range| &code[range.clone()])
        .collect();
    // The analysis and table groups survive a reveal-only change.
    let (ctxs, infos, callouts, math, groups, group_of, definitions) = {
        let held = source.live.borrow();
        match held.as_ref() {
            Some(frame) if frame.generation == source.generation() => (
                frame.ctxs.clone(),
                frame.infos.clone(),
                frame.callouts.clone(),
                frame.math.clone(),
                frame.groups.clone(),
                frame.group_of.clone(),
                frame.definitions.clone(),
            ),
            _ => {
                let analysis = analyze(&lines);
                let ctxs: Rc<[Ctx]> = analysis.ctxs.into();
                let mut groups: Vec<TableGroup> = Vec::new();
                let mut group_of: Vec<Option<usize>> = vec![None; lines.len()];
                let mut ix = 0;
                while ix < lines.len() {
                    if let Ctx::TableHeader(shape) = &ctxs[ix] {
                        let start = ix;
                        ix += 1;
                        while ix < lines.len()
                            && matches!(ctxs[ix], Ctx::TableDelim | Ctx::TableRow(..))
                        {
                            ix += 1;
                        }
                        let group = groups.len();
                        for slot in &mut group_of[start..ix] {
                            *slot = Some(group);
                        }
                        groups.push(TableGroup {
                            lines: start..ix,
                            shape: shape.clone(),
                        });
                    } else {
                        ix += 1;
                    }
                }
                (
                    ctxs,
                    analysis.infos.into(),
                    analysis.callouts.into(),
                    analysis.math.into(),
                    groups.into(),
                    group_of.into(),
                    link_definitions(code).into(),
                )
            }
        }
    };
    // A display-math block reveals whole (see `LiveFrame::reveal`).
    let mut reveal = reveal.clone();
    if let Some(range) = &mut reveal {
        for block in math.iter() {
            if block.is_empty() {
                continue;
            }
            let span = source.ranges[block.start].start..source.ranges[block.end - 1].end;
            if range.start <= span.end && span.start <= range.end {
                range.start = range.start.min(span.start);
                range.end = range.end.max(span.end);
            }
        }
    }
    let reveal_lines = reveal
        .as_ref()
        .map(|range| source.line_of(range.start)..source.line_of(range.end) + 1);
    {
        let held = source.live.borrow();
        if let Some(frame) = held.as_ref()
            && frame.generation == source.generation()
            && frame.typo_key == typo
            && frame.gutter_bits == gutter_width.to_bits()
            && frame.reveal_lines == reveal_lines
            && frame.fold_key == fold_key
        {
            return frame.clone();
        }
    }
    let revealed = |index: usize| {
        reveal_lines
            .as_ref()
            .is_some_and(|range| range.contains(&index))
    };
    let plan = plan(&lines, &source.ranges, &ctxs, reveal.as_ref());
    // A callout written folded (`[!note]-`) hides its body lines, as
    // the block renderer folds it — unless the caret or selection is
    // inside the body, which must never hide what is being edited.
    // Toggling the fold from its chevron is the interaction layer's
    // hook to wire; the source marker is honoured here.
    let mut folded = vec![false; lines.len()];
    for callout in callouts.iter() {
        if callout.fold != Some(true) || callout.body.is_empty() {
            continue;
        }
        let editing_body = callout.body.clone().any(|index| revealed(index));
        if !editing_body {
            for ix in callout.body.clone() {
                folded[ix] = true;
            }
        }
    }
    // Lines under a folded root hide too, except any the caret or
    // selection touches — it must not sit in the dark because a host
    // restored a fold over it (the reveal lines are that selection).
    let fold_hidden: Rc<[bool]> = {
        let mut hidden = hidden_lines(&lines, &ctxs, folded_roots, fold_options);
        for (index, slot) in hidden.iter_mut().enumerate() {
            if revealed(index) {
                *slot = false;
            }
        }
        hidden.into()
    };
    let hidden: Rc<[bool]> = (0..lines.len())
        .map(|index| {
            plan.hidden[index]
                || folded[index]
                || fold_hidden[index]
                || group_of[index].is_some_and(|group| groups[group].lines.start != index)
        })
        .collect();
    let item_of: Rc<[usize]> = {
        let mut item_of = Vec::with_capacity(lines.len());
        let mut visible = 0usize;
        for index in 0..lines.len() {
            if !hidden[index] {
                visible = index;
            }
            item_of.push(visible);
        }
        item_of.into()
    };
    // A line's height key carries its context, its line info and its
    // reveal as well as its text: a heading decorated, a heading
    // revealed and a `#` inside a fence are three heights for one
    // line of source. A widget line's key carries the widget instead
    // — a fence is as tall as its body draws, not as its opening line
    // reads — and a table paints at its header's item, so the
    // header's key carries every row: editing any cell, or the caret
    // entering a row, remeasures the grid.
    let keys: Rc<[u64]> = source
        .ranges
        .iter()
        .enumerate()
        .map(|(index, _span)| {
            let mut hasher = DefaultHasher::new();
            "live".hash(&mut hasher);
            match group_of[index] {
                Some(group) if groups[group].lines.start == index => {
                    for line in groups[group].lines.clone() {
                        source.hashes[line].hash(&mut hasher);
                        ctxs[line].tag().hash(&mut hasher);
                        infos[line].tag().hash(&mut hasher);
                        (revealed(line) || plan.force_reveal[line]).hash(&mut hasher);
                        hidden[line].hash(&mut hasher);
                        fold_hidden[line].hash(&mut hasher);
                        folded_roots.contains(&line).hash(&mut hasher);
                    }
                }
                _ => {
                    source.hashes[index].hash(&mut hasher);
                    ctxs[index].tag().hash(&mut hasher);
                    infos[index].tag().hash(&mut hasher);
                    (revealed(index) || plan.force_reveal[index]).hash(&mut hasher);
                    hidden[index].hash(&mut hasher);
                    fold_hidden[index].hash(&mut hasher);
                    folded_roots.contains(&index).hash(&mut hasher);
                }
            }
            if let Some(widget) = &plan.widgets[index] {
                widget.key(code).hash(&mut hasher);
            }
            typo.hash(&mut hasher);
            gutter_width.to_bits().hash(&mut hasher);
            hasher.finish()
        })
        .collect();
    let body_line = typography.body.line_height();
    let guesses: Rc<[Guess]> = source
        .ranges
        .iter()
        .enumerate()
        .map(|(index, span)| {
            if let Some(widget) = &plan.widgets[index] {
                return Guess {
                    chars: 0,
                    line: px(theme::layout::LENGTH_0),
                    rows: 0,
                    extra: px(widget.guess_height(code, cx)),
                    indent: px(gutter_width + 2.0 * CODE_PADDING_X),
                };
            }
            match group_of[index] {
                Some(group) if groups[group].lines.start == index => {
                    let rows = groups[group]
                        .lines
                        .clone()
                        .filter(|line| !matches!(ctxs[*line], Ctx::TableDelim) || revealed(*line))
                        .count();
                    Guess {
                        chars: 0,
                        line: px(body_line),
                        rows,
                        // Cell padding above and below each row, plus
                        // the header divider.
                        extra: px(rows as f32 * 2.0 * TABLE_CELL_PAD_Y + 2.0),
                        indent: px(gutter_width + 2.0 * CODE_PADDING_X),
                    }
                }
                _ => {
                    let kind = kind_of(
                        &lines[index],
                        &ctxs[index],
                        revealed(index) || plan.force_reveal[index],
                    );
                    Guess {
                        chars: span.len(),
                        line: px(metrics(kind, typography).1),
                        rows: 0,
                        extra: px(theme::layout::LENGTH_0),
                        indent: px(gutter_width + 2.0 * CODE_PADDING_X),
                    }
                }
            }
        })
        .collect();
    let gaps: Rc<[Pixels]> = column_gaps(
        &lines,
        &ctxs,
        &hidden,
        &plan.widgets.iter().map(Option::is_some).collect::<Vec<_>>(),
        &(0..lines.len())
            .map(|index| group_of[index].is_some_and(|group| groups[group].lines.start == index))
            .collect::<Vec<_>>(),
        typography,
    )
    .into_iter()
    .map(px)
    .collect::<Vec<_>>()
    .into();
    let frame = LiveFrame {
        generation: source.generation(),
        typo_key: typo,
        gutter_bits: gutter_width.to_bits(),
        fold_key,
        definitions,
        ctxs,
        infos,
        callouts,
        math,
        groups,
        group_of,
        widgets: plan.widgets.into(),
        force_reveal: plan.force_reveal.into(),
        reveal,
        reveal_lines,
        keys,
        guesses,
        gaps,
        hidden,
        widget_hidden: plan.hidden.into(),
        fold_hidden,
        item_of,
    };
    *source.live.borrow_mut() = Some(frame.clone());
    frame
}

/// Vertical cell padding in the live-preview grid; the horizontal is
/// [`CODE_PADDING_X`], so the first column's text starts where prose
/// starts.
const TABLE_CELL_PAD_Y: f32 = 6.0;

/// One table as a grid: header band, zebra body rows, hairline
/// dividers, columns sized by their widest shown cell and aligned as
/// the delimiter declared, scrolling sideways when the columns'
/// floors no longer fit (the block table's behaviour). The row the
/// caret or selection touches paints as its raw source line inside
/// the grid — Obsidian reveals the caret's row — so what is edited
/// is the markdown as written, pipes and all, while the rows around
/// it stay a table. Every cell records its layout against its own
/// trimmed source range with its [`Shown`] pairs, so a click in a
/// cell lands on the source offset it stands for and reveals that
/// row; Tab then steps cell to cell (`live_table_step`).
#[allow(clippy::too_many_arguments)]
fn table_element(
    group: &TableGroup,
    code: &str,
    ranges: &[Range<usize>],
    ctxs: &[Ctx],
    infos: &[LineInfo],
    revealed: &dyn Fn(&Range<usize>) -> bool,
    paint: &LiveRowPaint,
    theme: &Theme,
    typography: &Typography,
    highlight: crate::HighlightPaint,
    layouts: Option<&BlockLayouts>,
    opacity: f32,
    gutter: Option<&Gutter>,
    definitions: &[(String, String)],
    base: Option<&Path>,
) -> AnyElement {
    let columns = group.shape.widths.len().max(1);
    let body = typography.body;
    // Column weights from shown widths, at roughly a proportional
    // face's average advance; floors keep a short column readable and
    // decide when the grid scrolls instead of crushing.
    let weights: Vec<f32> = (0..columns)
        .map(|col| {
            let chars = group.shape.widths.get(col).copied().unwrap_or(0) as f32;
            (chars * body.size() * 0.52 + 2.0 * CODE_PADDING_X).max(64.0)
        })
        .collect();
    let minimums: Vec<f32> = weights.iter().map(|weight| weight.min(96.0)).collect();

    let mut rows: Vec<AnyElement> = Vec::new();
    let mut numbers: Vec<(usize, f32)> = Vec::new();
    for index in group.lines.clone() {
        let span = ranges[index].clone();
        let line = &code[span.clone()];
        match &ctxs[index] {
            Ctx::TableDelim if !revealed(&span) => {
                numbers.push((index, 2.0));
                rows.push(
                    div()
                        .flex_none()
                        .h(px(theme::layout::HEIGHT_2))
                        .w_full()
                        .bg(theme.text_faint)
                        .into_any_element(),
                );
            }
            _ if revealed(&span) => {
                numbers.push((index, body.line_height()));
                let mut deco = decorate_cached(line, &ctxs[index], &infos[index], true);
                resolve_hits(&mut deco.hits, definitions);
                rows.push(
                    div()
                        .bg(theme.accent.opacity(0.04))
                        .child(line_element(
                            deco, span, paint, theme, typography, highlight, layouts, 1.0, None,
                            base,
                        ))
                        .into_any_element(),
                );
            }
            Ctx::TableHeader(_) | Ctx::TableRow(..) => {
                let header = matches!(ctxs[index], Ctx::TableHeader(_));
                let zebra = matches!(ctxs[index], Ctx::TableRow(_, row) if row % 2 == 1);
                numbers.push((index, body.line_height() + 2.0 * TABLE_CELL_PAD_Y));
                let cells = table_cells(line);
                let mut row = div().flex().flex_row().w_full();
                if header {
                    row = row.bg(theme.surface_raised);
                } else if zebra {
                    row = row.bg(theme.ink(0.025));
                }
                if index + 1 < group.lines.end && !matches!(ctxs[index + 1], Ctx::TableDelim) {
                    row = row
                        .border_b(px(theme::layout::BORDER_1))
                        .border_color(theme.border_faint);
                }
                for col in 0..columns {
                    let mut cell_el = div()
                        .flex_grow(weights[col])
                        .flex_shrink(weights[col])
                        .flex_basis(px(theme::layout::WIDTH_0))
                        .min_w(px(minimums[col]))
                        .px(px(CODE_PADDING_X))
                        .py(px(TABLE_CELL_PAD_Y))
                        .text_size(px(body.size()))
                        .line_height(px(body.line_height()));
                    if col > 0 {
                        cell_el = cell_el
                            .border_l(px(theme::layout::BORDER_1))
                            .border_color(theme.border_faint);
                    }
                    if let Some(cell) = cells.get(col) {
                        let trimmed = trim_range(line, cell.clone());
                        let mut deco = cell_deco(line, trimmed.clone(), header);
                        resolve_hits(&mut deco.hits, definitions);
                        let align = match group.shape.align(col) {
                            Align::Center => TextAlign::Center,
                            Align::Right => TextAlign::Right,
                            Align::Left => TextAlign::Left,
                        };
                        cell_el = cell_el.child(aligned_element(
                            deco,
                            span.start + trimmed.start..span.start + trimmed.end,
                            paint,
                            theme,
                            typography,
                            highlight,
                            layouts,
                            1.0,
                            align,
                            false,
                            base,
                        ));
                    }
                    row = row.child(cell_el);
                }
                rows.push(row.into_any_element());
            }
            _ => {}
        }
    }

    let grid = div()
        .flex()
        .flex_col()
        .w_full()
        .min_w(px(minimums.iter().sum::<f32>()))
        .border_1()
        .border_color(theme.border_faint)
        .rounded(px(theme::layout::RADIUS_6))
        .children(rows);
    let scrolled = ui::scroll::Viewport::new(
        format!("lp-table-scroll-{}", ranges[group.lines.start].start),
        div()
            .id(ElementId::named_usize(
                "lp-table",
                ranges[group.lines.start].start,
            ))
            .w_full()
            .child(grid),
        gpui::Axis::Horizontal,
    )
    .into_any_element();
    let inner = match gutter {
        Some(gutter) if gutter.shown() => div()
            .flex()
            .w_full()
            .min_w_0()
            .items_start()
            .child(gutter.numbers(&numbers))
            .child(div().flex_1().min_w_0().child(scrolled))
            .into_any_element(),
        _ => scrolled,
    };
    div().opacity(opacity).child(inner).into_any_element()
}

/// One cell decorated on its own: its inline marks hidden and styled,
/// pairs rebased to the cell's trimmed range so the cell's layout
/// maps shown offsets to source offsets within the cell.
fn cell_deco(line: &str, trimmed: Range<usize>, header: bool) -> Deco {
    let mut b = Builder::new(false);
    inline(
        &mut b,
        line,
        trimmed.clone(),
        Style {
            bold: header,
            ..Style::default()
        },
    );
    let mut deco = b.finish(Kind::Body, Band::None);
    for (source, _) in &mut deco.pairs {
        source.start -= trimmed.start;
        source.end -= trimmed.start;
    }
    for hit in &mut deco.hits {
        hit.source.start -= trimmed.start;
        hit.source.end -= trimmed.start;
        if let LiveHitKind::Checkbox { mark, .. } = &mut hit.kind {
            *mark -= trimmed.start;
        }
    }
    deco
}

/// One column item: a widget if the line carries one and there is a
/// window to paint it in, else a table grid at its header line, else
/// the decorated line — each beside its line number when the gutter
/// shows. `syntax` holds the no-window path's pre-highlighted fences;
/// with a window, fence spans come from the block fence's own cache.
#[allow(clippy::too_many_arguments)]
fn build_item(
    frame: &LiveFrame,
    index: usize,
    code: &str,
    ranges: &[Range<usize>],
    revealed: &dyn Fn(&Range<usize>) -> bool,
    paint: &LiveRowPaint,
    theme: &Theme,
    typography: &Typography,
    highlight: crate::HighlightPaint,
    layouts: Option<&BlockLayouts>,
    opacity: f32,
    gutter: &Gutter,
    base: Option<&Path>,
    syntax: Option<&HashMap<usize, Highlights>>,
    window: Option<(&mut Window, &mut App)>,
) -> AnyElement {
    let mut window = window;
    if let Some(widget) = &frame.widgets[index]
        && let (Some(layouts), Some((window, cx))) = (layouts, window.as_mut())
    {
        let element = widget.paint(
            code, index, base, opacity, layouts, theme, typography, window, cx,
        );
        return gutter.row(index, element);
    }
    if let Some(group) = frame.group_of[index]
        && frame.groups[group].lines.start == index
    {
        return table_element(
            &frame.groups[group],
            code,
            ranges,
            &frame.ctxs,
            &frame.infos,
            revealed,
            paint,
            theme,
            typography,
            highlight,
            layouts,
            opacity,
            Some(gutter),
            &frame.definitions,
            base,
        );
    }
    let span = ranges[index].clone();
    let mut deco = decorate_cached(
        &code[span.clone()],
        &frame.ctxs[index],
        &frame.infos[index],
        revealed(&span) || frame.force_reveal[index],
    );
    // The block fence's own span cache, keyed by the fence's opening
    // line: re-found only when code, language or the installed
    // highlighter changes.
    let spans = deco.syntax.as_ref().and_then(|info| match window.as_mut() {
        Some((window, cx)) => {
            Highlights::fence(info.open_line, info.lang.as_deref(), &info.code, window, cx)
        }
        None => syntax.and_then(|syntax| syntax.get(&info.open_line).cloned()),
    });
    resolve_hits(&mut deco.hits, &frame.definitions);
    let line = line_element(
        deco, span, paint, theme, typography, highlight, layouts, opacity, spans, base,
    );
    gutter.row(index, line)
}

/// Follow a live-preview link the host took a click on, exactly as a
/// block link click is followed: a `#fragment` or footnote reference
/// answers through `jump` with the target line's source byte offset,
/// anything else goes to the app's installed handler against `base`
/// (external URLs, wikilinks — broken ones included — tags, images).
pub fn follow_live_link(
    url: &str,
    source: &str,
    base: Option<&std::path::Path>,
    jump: super::OnJump,
    window: &mut Window,
    cx: &mut App,
) {
    let lines: Vec<&str> = source.lines().collect();
    let mut ranges = Vec::with_capacity(lines.len());
    let mut at = 0;
    for line in &lines {
        ranges.push(at..at + line.len());
        at += line.len() + 1;
    }
    let ctxs = analyze(&lines).ctxs;
    let (anchors, footnotes) = jump_targets(&lines, &ranges, &ctxs);
    let jump = crate::app::link::Jump::from_parts(jump, anchors, footnotes);
    crate::app::link::follow(crate::Link::new(url, base), Some(&jump), window, cx);
}

/// Paint a document's markdown source as live preview: decorated in place,
/// syntax hidden except on the lines the caret or selection touches, which
/// reveal raw. The caret is a [`Cursor`] at block 0 in [`Part::Code`], as
/// [`render_source`] holds it, and every line records its layout with the
/// [`Shown`] pairs that map its shown text back to the source, so clicks,
/// caret geometry and selection rects resolve in source offsets. A table
/// paints as one grid at its header line (see `table_element`), its other
/// lines hidden from the column; the caret's row reveals raw inside it.
///
/// Set at [`Typography::body`]'s size and leading in [`Theme::font_body`],
/// headings and code at their own metrics — the same typography the block
/// and source views take, so zoom and font settings move live preview
/// with them. Line numbers follow [`Editing::line_numbers`] (falling back
/// to the installed [`crate::SourceStyle`]), in the source view's gutter;
/// typewriter dimming ([`Editing::focus_line`]) is honoured as there.
/// Readable line length is the host's column cap around this element,
/// exactly as it wraps the block view, so the centred column is the same.
///
/// A painted fence, a picture or an embed alone on its line paints as a
/// widget (see the module docs) while the caret is elsewhere, resolving
/// relative pictures against [`Editing::base`]. Widgets are built by the
/// column, which is where a window is; without [`Editing::layouts`]
/// there is no column and no window, so those lines keep their decorated
/// text.
///
/// Links hover as in blocks, against [`Editing::base`]; the host
/// takes the click itself and answers it with [`follow_live_link`],
/// whose jump target is the *source byte offset* of the heading or
/// definition line (there are no blocks here to number).
/// [`Editing::folded`] holds folded root *line* indices, gated by
/// [`Editing::fold_options`]; the lines under a root are not painted,
/// except any the selection touches.
pub fn render_live_preview(source: &SourceText, editing: Editing, cx: &mut App) -> AnyElement {
    let code: &str = &source.code;
    let theme = editing.theme(cx);
    let Editing {
        selection,
        caret_shape,
        caret_on,
        layouts,
        annotations,
        typography,
        keep,
        scroll,
        focus_line,
        base,
        line_numbers,
        folded,
        fold_options,
        ..
    } = editing;
    let base = base.map(Path::to_path_buf);
    let typography = typography.unwrap_or_else(|| cx.typography());
    let overlay = Overlay {
        block: 0,
        part: Part::Code,
        selection,
        caret_on,
        caret_shape: caret_shape.unwrap_or_else(|| cx.caret_shape()),
        caret_height: cx.caret_height(),
        caret_inactive: cx.inactive_caret(),
        window_active: cx.active_window().is_some(),
        layouts,
        annotations,
        placeholder: None,
        caption: Caption::default(),
        toggle: None,
        image: None,
        image_menu: None,
        image_overlay: None,
        image_overlay_corner: ImageOverlayCorner::BottomRight,
        fence: None,
        sizing: None,
        table_controls: false,
        copy: CopyButton::Hidden,
        base: base.as_deref(),
        highlight: crate::paint::marks::highlight_paint_of(cx),
        find: crate::paint::find::find_paint_of(cx),
        comment: crate::paint::comment::comment_paint_of(cx),
        jump: None,
        activate: None,
        embed_capped: false,
        callout_toggle: None,
        folded: false,
        indent_guides: false,
        folded_root: false,
    };
    let highlight = overlay.highlight;
    // The source range the caret or selection covers, if it is this
    // text's: the lines it touches reveal raw. The frame widens it to
    // whole display-math blocks.
    let reveal: Option<Range<usize>> = selection.and_then(|selection| {
        let (start, end) = selection.ordered();
        (start.block == 0 && start.part == Part::Code).then_some(
            start.offset..if end.block == 0 {
                end.offset
            } else {
                code.len()
            },
        )
    });
    let mut style = cx.source_style();
    if let Some(line_numbers) = line_numbers {
        style.line_numbers = line_numbers;
    }
    let gutter = Gutter::new(&style, source.ranges.len(), &typography, &theme);
    let frame = live_frame(
        source,
        &reveal,
        &typography,
        gutter.width(),
        folded,
        fold_options,
        cx,
    );
    let revealed = {
        let reveal = frame.reveal.clone();
        move |span: &Range<usize>| {
            reveal
                .as_ref()
                .is_some_and(|range| span.start <= range.end && range.start <= span.end)
        }
    };
    let focus_range = focus_line.map(|line| {
        let blank: Vec<bool> = source
            .ranges
            .iter()
            .map(|range| code[range.clone()].trim().is_empty())
            .collect();
        focus_paragraph(&blank, line)
    });
    let opacity = {
        let focus_range = focus_range.clone();
        move |index: usize| match &focus_range {
            None => 1.0,
            Some(range) if range.contains(&index) => 1.0,
            Some(_) => FOCUS_DIM_OPACITY,
        }
    };
    let paint = LiveRowPaint::new(&overlay, code, &theme);
    let ranges = source.ranges.clone();

    let Some(layouts) = layouts else {
        // No window to cache spans in: highlight each fence once here.
        // Widgets cannot paint without a window either, so their
        // lines keep their decorated text (only table and folded
        // lines stay hidden).
        let mut syntax: HashMap<usize, Highlights> = HashMap::new();
        for ctx in frame.ctxs.iter() {
            if let Ctx::FenceBody(info) = ctx
                && !syntax.contains_key(&info.open_line)
                && highlight_within_budget(&info.code)
                && let Some(spans) =
                    crate::fence::highlight::spans(cx, info.lang.as_deref(), &info.code).or_else(
                        || {
                            info.lang
                                .as_deref()
                                .filter(|language| crate::source::is_markdown(language))
                                .map(|_| crate::source::spans(&info.code))
                        },
                    )
            {
                syntax.insert(info.open_line, Highlights::from(spans));
            }
        }
        let items = (0..ranges.len())
            .filter(|index| {
                !frame.hidden[*index] || (frame.widget_hidden[*index] && !frame.fold_hidden[*index])
            })
            .map(|index| {
                let gap = frame.gaps[index];
                let item = build_item(
                    &frame,
                    index,
                    code,
                    &ranges,
                    &revealed,
                    &paint,
                    &theme,
                    &typography,
                    highlight,
                    None,
                    opacity(index),
                    &gutter,
                    base.as_deref(),
                    Some(&syntax),
                    None,
                );
                div().w_full().mt(gap).child(item).into_any_element()
            })
            .collect::<Vec<_>>();
        return div()
            .flex()
            .flex_col()
            .py(px(CODE_PADDING_Y))
            .text_size(px(typography.body.size()))
            .line_height(px(typography.body.line_height()))
            .children(items)
            .into_any_element();
    };

    // Built a line at a time by the same column the source view uses —
    // only the lines showing (plus half a screen either way) are ever
    // decorated or shaped, however long the note. A table's other
    // lines, a widget fence's body and a folded callout's body are
    // hidden items: the grid, widget or title at the visible line
    // carries them, and indices never move.
    let mut kept: Vec<usize> = keep
        .iter()
        .map(|index| item_of_line(&frame, *index))
        .collect();
    if let Some(selection) = selection {
        kept.push(item_of_line(&frame, source.line_of(selection.head.offset)));
        kept.push(item_of_line(
            &frame,
            source.line_of(selection.anchor.offset),
        ));
    }
    layouts.prune(&frame.keys);
    let code = source.code.clone();
    let sink = layouts.clone();
    let column = Column {
        layouts: layouts.clone(),
        keys: frame.keys.clone(),
        hidden: frame.hidden.clone(),
        gaps: frame.gaps.clone(),
        guesses: frame.guesses.clone(),
        keep: kept,
        scroll: scroll.cloned(),
        item_of: {
            let ranges = ranges.clone();
            let frame = frame.clone();
            Rc::new(move |at| {
                let line = ranges
                    .partition_point(|line| line.end < at.offset)
                    .min(ranges.len() - 1);
                item_of_line(&frame, line)
            })
        },
        build: Box::new(move |index, window, cx| {
            build_item(
                &frame,
                index,
                &code,
                &ranges,
                &revealed,
                &paint.hollow(!window.is_window_active()),
                &theme,
                &typography,
                highlight,
                Some(&sink),
                opacity(index),
                &gutter,
                base.as_deref(),
                None,
                Some((window, cx)),
            )
        }),
    };
    div()
        .flex()
        .flex_col()
        .py(px(CODE_PADDING_Y))
        .text_size(px(typography.body.size()))
        .line_height(px(typography.body.line_height()))
        .child(column)
        .into_any_element()
}

/// The column item painting `line`: the visible line that carries it
/// (itself, its table's header, its widget fence's opening line, its
/// folded callout's title).
fn item_of_line(frame: &LiveFrame, line: usize) -> usize {
    frame.item_of.get(line).copied().unwrap_or(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paint(line: &str) -> Deco {
        decorate(line, &Ctx::Normal, false)
    }

    fn revealed(line: &str) -> Deco {
        decorate(line, &Ctx::Normal, true)
    }

    /// Every line of a document decorated through the document pass.
    fn doc(lines: &[&str]) -> Vec<Deco> {
        let analysis = analyze(lines);
        lines
            .iter()
            .enumerate()
            .map(|(ix, line)| decorate_with(line, &analysis.ctxs[ix], &analysis.infos[ix], false))
            .collect()
    }

    fn doc_revealed(lines: &[&str], at: usize) -> Vec<Deco> {
        let analysis = analyze(lines);
        lines
            .iter()
            .enumerate()
            .map(|(ix, line)| {
                decorate_with(line, &analysis.ctxs[ix], &analysis.infos[ix], ix == at)
            })
            .collect()
    }

    /// The invariants every decoration must keep, whatever the line: runs
    /// cover the shown text, atoms are in order and disjoint, and a source
    /// offset outside hidden syntax round-trips through the shown text.
    fn assert_sound(line: &str, deco: &Deco) {
        assert_eq!(
            deco.runs.iter().map(|(len, _)| len).sum::<usize>(),
            deco.text.len(),
            "runs cover the shown text of {line:?}"
        );
        let mut last = 0..0;
        for (source, shown) in &deco.pairs {
            assert!(source.start >= last.end, "atoms in order for {line:?}");
            assert!(shown.start <= deco.text.len() && shown.end <= deco.text.len());
            last = source.clone();
        }
        let shown = deco.shown();
        let mut previous = 0;
        for offset in (0..=line.len()).filter(|at| line.is_char_boundary(*at)) {
            let at = shown.at(offset);
            assert!(
                at >= previous,
                "shown offsets never go backwards in {line:?}"
            );
            previous = at;
            let inside = deco
                .pairs
                .iter()
                .any(|(source, _)| source.start < offset && offset < source.end);
            let hidden_end = deco
                .pairs
                .iter()
                .any(|(source, shown)| shown.is_empty() && offset == source.end);
            if !inside && !hidden_end {
                assert_eq!(
                    shown.offset(at),
                    offset,
                    "offset {offset} of {line:?} round-trips"
                );
            }
        }
    }

    #[test]
    fn heading_hides_its_hashes_and_takes_heading_size() {
        let line = "## Title ##";
        let deco = paint(line);
        assert_eq!(deco.text, "Title");
        assert_eq!(deco.kind, Kind::Heading(2));
        assert_eq!(deco.pairs, vec![(0..3, 0..0), (8..11, 5..5)]);
        assert!(deco.runs.iter().all(|(_, style)| style.bold));
        assert_sound(line, &deco);
    }

    #[test]
    fn marks_hide_and_style() {
        let line = "a **bold** and *it* ~~gone~~ `code` ==lit==";
        let deco = paint(line);
        assert_eq!(deco.text, "a bold and it gone code lit");
        let styles: Vec<Style> = deco.runs.iter().map(|(_, style)| *style).collect();
        assert!(styles.iter().any(|style| style.bold));
        assert!(styles.iter().any(|style| style.italic));
        assert!(styles.iter().any(|style| style.strike));
        assert!(
            styles
                .iter()
                .any(|style| style.mono && style.bg == Bg::Code)
        );
        assert!(styles.iter().any(|style| style.bg == Bg::Highlight));
        assert_sound(line, &deco);
        // The caret mapping: display offset of "bold" is 2, its source is 4.
        assert_eq!(deco.shown().at(4), 2);
        assert_eq!(deco.shown().offset(2), 2);
        assert_eq!(deco.shown().offset(3), 5);
    }

    #[test]
    fn nested_marks_and_underscores() {
        let line = "**bold *it* end** and snake_case_name and _em_";
        let deco = paint(line);
        assert_eq!(deco.text, "bold it end and snake_case_name and em");
        assert_sound(line, &deco);
    }

    #[test]
    fn links_show_their_label() {
        let line = "see [the docs](https://example.com/x) and [[Note|alias]] and [[Plain]]";
        let deco = paint(line);
        assert_eq!(deco.text, "see the docs and alias and Plain");
        assert_sound(line, &deco);
        let autolink = paint("go <https://example.com> now");
        assert_eq!(autolink.text, "go https://example.com now");
    }

    #[test]
    fn images_show_alt_text_as_one_atom() {
        let line = "![a cat](cat.png) after";
        let deco = paint(line);
        assert_eq!(deco.text, "🖼 a cat after");
        assert_eq!(deco.pairs.len(), 1);
        assert_eq!(deco.pairs[0].0, 0..17);
        assert_sound(line, &deco);
        assert_eq!(paint("![](x.png)").text, "🖼");
        assert_eq!(paint("![[pic.jpg|200]]").text, "🖼 pic.jpg");
        assert_eq!(paint("![[Other Note]]").text, "Other Note");
    }

    #[test]
    fn lists_and_tasks_show_glyphs() {
        assert_eq!(paint("- item").text, "• item");
        assert_eq!(paint("  * item").text, "  • item");
        assert_eq!(paint("3. item").text, "3. item");
        assert_eq!(paint("- [ ] todo").text, "☐ todo");
        let done = paint("- [x] done");
        assert_eq!(done.text, "☑ done");
        assert!(done.runs.iter().any(|(_, style)| style.strike));
        for line in ["- item", "3. item", "- [ ] todo", "- [x] done"] {
            assert_sound(line, &paint(line));
        }
        // A click on the checkbox lands at an end of the marker it replaced.
        let shown = paint("- [ ] todo").shown();
        assert_eq!(shown.offset(0), 0);
        assert_eq!(shown.offset(shown.at(6)), 6);
    }

    #[test]
    fn quotes_and_callouts_show_a_bar_and_label() {
        assert_eq!(paint("> quoted").text, "▎ quoted");
        assert_eq!(paint(">> deep").text, "▎ ▎ deep");
        let callout = paint("> [!warning]- Careful now");
        assert_eq!(callout.text, "▎ ⚠ Careful now ▸");
        assert_eq!(callout.band, Band::Callout(3));
        assert_sound("> [!warning]- Careful now", &callout);
    }

    #[test]
    fn a_rule_is_one_glyph_run() {
        let deco = paint("---");
        assert!(deco.text.chars().all(|c| c == '─'));
        assert_eq!(deco.pairs, vec![(0..3, 0..deco.text.len())]);
        assert_eq!(paint("- - -").text, deco.text);
    }

    #[test]
    fn revealed_lines_are_raw_and_unmapped() {
        for line in [
            "## Title",
            "a **bold** [x](y) - [ ]",
            "- [ ] todo",
            "> [!note] Title",
            "---",
            "| a | b |",
        ] {
            let deco = revealed(line);
            assert_eq!(deco.text, line, "revealed {line:?} shows raw");
            assert!(deco.pairs.is_empty(), "revealed {line:?} needs no atoms");
            assert_sound(line, &deco);
        }
        // But the heading keeps its size and weight while revealed.
        assert_eq!(revealed("## Title").kind, Kind::Heading(2));
    }

    #[test]
    fn fences_hide_markers_and_label_the_language() {
        let lines = ["```rust", "fn main() {}", "```", "after"];
        let ctxs = contexts(&lines);
        assert_eq!(decorate(lines[0], &ctxs[0], false).text, "rust  ⧉");
        let body = decorate(lines[1], &ctxs[1], false);
        assert_eq!(body.text, "fn main() {}");
        assert_eq!(body.kind, Kind::Code);
        assert_eq!(body.band, Band::Code);
        let close = decorate(lines[2], &ctxs[2], false);
        assert_eq!(close.text, "");
        assert_eq!(close.kind, Kind::Collapsed);
        assert_eq!(decorate(lines[2], &ctxs[2], true).text, "```");
        assert_eq!(ctxs[3], Ctx::Normal);
        // A `#` inside a fence is code, not a heading.
        let lines = ["```", "# not a heading", "```"];
        let ctxs = contexts(&lines);
        assert_eq!(decorate(lines[0], &ctxs[0], false).kind, Kind::Collapsed);
        assert_eq!(decorate(lines[1], &ctxs[1], false).kind, Kind::Code);
    }

    #[test]
    fn mermaid_fences_get_a_label_line() {
        let lines = ["```mermaid", "graph TD", "```"];
        let ctxs = contexts(&lines);
        let open = decorate(lines[0], &ctxs[0], false);
        assert_eq!(open.text, "◇ Mermaid diagram");
        assert_eq!(open.pairs, vec![(0..10, 0..open.text.len())]);
        assert_eq!(decorate(lines[1], &ctxs[1], false).kind, Kind::Code);
    }

    #[test]
    fn tables_hide_pipes_and_pad_columns() {
        let lines = [
            "| Name | Age |",
            "| --- | ---: |",
            "| Bo | 7 |",
            "| Alexander | 42 |",
        ];
        let ctxs = contexts(&lines);
        let header = decorate(lines[0], &ctxs[0], false);
        assert_eq!(header.text, "│ Name      │ Age │");
        assert!(
            header
                .runs
                .iter()
                .all(|(_, style)| style.bold || style.ink == Ink::Faint)
        );
        let delim = decorate(lines[1], &ctxs[1], false);
        assert!(delim.text.chars().all(|c| c == '─'));
        let row = decorate(lines[2], &ctxs[2], false);
        assert_eq!(row.text, "│ Bo        │   7 │");
        assert_eq!(
            decorate(lines[3], &ctxs[3], false).text,
            "│ Alexander │  42 │"
        );
        for (line, ctx) in lines.iter().zip(&ctxs) {
            assert_sound(line, &decorate(line, ctx, false));
            let raw = decorate(line, ctx, true);
            assert_eq!(raw.text, *line);
            assert!(raw.pairs.is_empty());
        }
    }

    #[test]
    fn frontmatter_and_math_are_code() {
        let lines = ["---", "title: Hi", "---", "$$", "x^2", "$$", "text"];
        let ctxs = contexts(&lines);
        assert_eq!(ctxs[0], Ctx::FrontOpen);
        assert_eq!(ctxs[1], Ctx::Frontmatter);
        assert_eq!(ctxs[2], Ctx::FrontClose);
        assert_eq!(ctxs[3], Ctx::MathOpen);
        assert_eq!(decorate(lines[3], &ctxs[3], false).kind, Kind::Collapsed);
        assert_eq!(ctxs[6], Ctx::Normal);
        // A `---` under a paragraph is a setext underline; after a
        // blank it is a rule.
        let lines = ["text", "---"];
        assert_eq!(contexts(&lines)[1], Ctx::SetextUnderline);
        let lines = ["text", "", "---"];
        assert_eq!(contexts(&lines)[2], Ctx::Normal);
    }

    #[test]
    fn callout_bodies_are_banded() {
        let lines = ["> [!note] Title", "> body", "", "after"];
        let ctxs = contexts(&lines);
        assert_eq!(ctxs[1], Ctx::CalloutBody(0));
        assert_eq!(decorate(lines[1], &ctxs[1], false).band, Band::Callout(0));
        assert_eq!(ctxs[3], Ctx::Normal);
    }

    #[test]
    fn escapes_tags_and_footnotes() {
        assert_eq!(paint(r"\*not em\*").text, "*not em*");
        let tagged = paint("a #project/work item");
        assert_eq!(tagged.text, "a #project/work item");
        assert!(tagged.pairs.is_empty());
        assert!(
            tagged
                .runs
                .iter()
                .any(|(_, style)| style.ink == Ink::Accent)
        );
        assert_eq!(paint("claim[^1] here").text, "claim¹ here");
        assert_eq!(paint("[^1]: the note").text, "¹ the note");
        assert!(
            tagged.runs.iter().any(|(_, style)| style.bg == Bg::Tag),
            "a tag wears its chip wash"
        );
    }

    #[test]
    fn multiline_marks_style_every_line_they_cross() {
        let lines = [
            "a **bold start",
            "middle *nested",
            "end* still bold** done",
            "plain",
        ];
        let decos = doc(&lines);
        assert_eq!(decos[0].text, "a bold start");
        assert_eq!(decos[1].text, "middle nested");
        assert_eq!(decos[2].text, "end still bold done");
        assert!(decos[0].runs.iter().any(|(_, style)| style.bold));
        assert!(
            decos[1]
                .runs
                .iter()
                .any(|(_, style)| style.bold && style.italic),
            "the nested italic crosses lines inside the bold"
        );
        assert!(decos[2].runs.iter().any(|(_, style)| style.bold));
        assert!(!decos[3].runs.iter().any(|(_, style)| style.bold));
        for (line, deco) in lines.iter().zip(&decos) {
            assert_sound(line, deco);
        }
        // The caret on a spanned line reveals that line's syntax; the
        // other spanned lines stay decorated.
        let revealed = doc_revealed(&lines, 1);
        assert_eq!(revealed[1].text, lines[1]);
        assert!(revealed[1].pairs.is_empty());
        assert_eq!(revealed[0].text, "a bold start");
        assert_eq!(revealed[2].text, "end still bold done");
    }

    #[test]
    fn multiline_strike_highlight_code_and_unmatched() {
        let lines = ["~~gone", "still~~ ==lit", "more== `code", "span` end"];
        let decos = doc(&lines);
        assert_eq!(decos[0].text, "gone");
        assert_eq!(decos[1].text, "still lit");
        assert_eq!(decos[2].text, "more code");
        assert_eq!(decos[3].text, "span end");
        assert!(decos[0].runs.iter().all(|(_, style)| style.strike));
        assert!(
            decos[2]
                .runs
                .iter()
                .any(|(_, style)| style.bg == Bg::Highlight)
        );
        assert!(
            decos[3]
                .runs
                .iter()
                .any(|(_, style)| style.mono && style.bg == Bg::Code)
        );
        for (line, deco) in lines.iter().zip(&decos) {
            assert_sound(line, deco);
        }
        // Unmatched across a blank line: no mark, syntax stands.
        let decos = doc(&["**open", "", "close**"]);
        assert_eq!(decos[0].text, "**open");
        assert_eq!(decos[2].text, "close**");
        // Underscores inside words do not open across lines either.
        let decos = doc(&["snake_case", "more_case here"]);
        assert_eq!(decos[0].text, "snake_case");
        assert_eq!(decos[1].text, "more_case here");
    }

    #[test]
    fn setext_headings_hide_their_underline() {
        let lines = ["Big Title", "===", "", "Sub Title", "---", "", "after"];
        let decos = doc(&lines);
        assert_eq!(decos[0].text, "Big Title");
        assert_eq!(decos[0].kind, Kind::Heading(1));
        assert_eq!(decos[1].text, "");
        assert_eq!(decos[1].kind, Kind::Collapsed);
        assert_eq!(decos[3].kind, Kind::Heading(2));
        assert_eq!(decos[4].kind, Kind::Collapsed);
        assert_eq!(decos[6].kind, Kind::Body);
        for (line, deco) in lines.iter().zip(&decos) {
            assert_sound(line, deco);
        }
        // The caret on the underline reveals it raw at body size.
        let revealed = doc_revealed(&lines, 4);
        assert_eq!(revealed[4].text, "---");
        assert_eq!(revealed[4].kind, Kind::Body);
        // A rule after a blank or a list is still a rule, and a
        // multi-line title heads at one level.
        let decos = doc(&["text", "", "---"]);
        assert!(decos[2].text.chars().all(|c| c == '─'));
        let decos = doc(&["- item", "---"]);
        assert!(decos[1].text.chars().all(|c| c == '─'));
        let decos = doc(&["Long", "Title", "==="]);
        assert_eq!(decos[0].kind, Kind::Heading(1));
        assert_eq!(decos[1].kind, Kind::Heading(1));
    }

    #[test]
    fn inline_and_block_math_typeset() {
        let deco = paint("energy $E = mc^2$ here");
        assert_eq!(deco.text, "energy E = mc² here");
        assert_sound("energy $E = mc^2$ here", &deco);
        // Currency is not math.
        assert_eq!(
            paint("price $5 and $10 total").text,
            "price $5 and $10 total"
        );
        // Revealed, the TeX stands between faint dollars.
        assert_eq!(revealed("a $x^2$ b").text, "a $x^2$ b");
        // Display math among words typesets on a wash.
        let deco = paint("see $$x^2$$ now");
        assert_eq!(deco.text, "see x² now");
        assert!(deco.runs.iter().any(|(_, style)| style.bg == Bg::Code));
        // A block: the first body line typesets the whole formula, the
        // rest collapse, the delimiters collapse.
        let lines = ["$$", "\\frac{a}{b}", "+ c", "$$", "after"];
        let decos = doc(&lines);
        assert_eq!(decos[0].kind, Kind::Collapsed);
        assert_eq!(decos[1].kind, Kind::Math);
        assert!(decos[1].text.contains('a') && decos[1].text.contains('c'));
        assert_eq!(decos[2].kind, Kind::Collapsed);
        assert_eq!(decos[3].kind, Kind::Collapsed);
        for (line, deco) in lines.iter().zip(&decos) {
            assert_sound(line, deco);
        }
    }

    #[test]
    fn inline_html_styles_and_hides_safely() {
        assert_eq!(paint("a <b>bold</b> c").text, "a bold c");
        assert!(
            paint("a <b>bold</b> c")
                .runs
                .iter()
                .any(|(_, style)| style.bold)
        );
        assert_eq!(paint("<em>it</em> <code>x</code>").text, "it x");
        assert_eq!(
            paint(r#"<a href="https://example.com">label</a>"#).text,
            "label"
        );
        assert_eq!(paint("one<br>two").text, "one\ntwo");
        assert_eq!(paint(r#"<img alt="a cat" src="cat.png">"#).text, "🖼 a cat");
        assert_eq!(paint("a <script>alert(1)</script> b").text, "a  b");
        assert_eq!(
            paint("<div>words</div> <unknown>kept</unknown>").text,
            "words kept"
        );
        assert_eq!(
            paint("fish &amp; chips &#8212; ok").text,
            "fish & chips — ok"
        );
        assert_eq!(
            paint("<details><summary>More</summary>body</details>").text,
            "▾ Morebody"
        );
        for line in [
            "a <b>bold</b> c",
            "one<br>two",
            "a <script>alert(1)</script> b",
        ] {
            assert_sound(line, &paint(line));
            assert_eq!(revealed(line).text, line);
        }
        // A script block hides whole until its close.
        let lines = ["<script>", "alert(1)", "</script>", "after"];
        let decos = doc(&lines);
        assert_eq!(decos[0].kind, Kind::Collapsed);
        assert_eq!(decos[1].kind, Kind::Collapsed);
        assert_eq!(decos[2].kind, Kind::Collapsed);
        assert_eq!(decos[3].text, "after");
    }

    #[test]
    fn indented_code_is_a_mono_band() {
        let lines = ["para", "", "    let x = 1;", "    let y = 2;", "", "after"];
        let decos = doc(&lines);
        assert_eq!(decos[2].text, "let x = 1;");
        assert_eq!(decos[2].kind, Kind::Code);
        assert_eq!(decos[2].band, Band::Code);
        assert_eq!(decos[3].text, "let y = 2;");
        for (line, deco) in lines.iter().zip(&decos) {
            assert_sound(line, deco);
        }
        // Indented under a paragraph it is the paragraph continuing; a
        // nested list item is a list item.
        let decos = doc(&["para", "    continuation"]);
        assert_eq!(decos[1].kind, Kind::Body);
        let decos = doc(&["- outer", "    - inner"]);
        assert_eq!(decos[1].text, "    • inner");
    }

    #[test]
    fn footnotes_superscript_and_continue() {
        let lines = [
            "claim[^note] here",
            "",
            "[^note]: the note",
            "    continued",
        ];
        let decos = doc(&lines);
        assert_eq!(decos[0].text, "claimⁿᵒᵗᵉ here");
        assert_eq!(decos[2].text, "ⁿᵒᵗᵉ the note");
        assert_eq!(decos[3].text, "continued");
        assert!(
            decos[3]
                .runs
                .iter()
                .all(|(_, style)| style.ink == Ink::Muted)
        );
        for (line, deco) in lines.iter().zip(&decos) {
            assert_sound(line, deco);
        }
    }

    #[test]
    fn callouts_carry_icon_colour_and_fold() {
        let lines = [
            "> [!tip] Try this",
            "> body",
            "",
            "> [!danger]-",
            "> hidden body",
            "",
            "> plain quote",
            "lazy line",
        ];
        let analysis = analyze(&lines);
        let decos = doc(&lines);
        assert_eq!(decos[0].text, "▎ 💡 Try this");
        assert_eq!(decos[0].band, Band::Callout(1));
        assert_eq!(decos[1].band, Band::Callout(1));
        assert_eq!(decos[3].text, "▎ ⚡ Danger ▸");
        assert_eq!(decos[3].band, Band::Callout(4));
        assert_eq!(decos[4].band, Band::Callout(4));
        // The folded callout's span is what the renderer hides.
        assert_eq!(analysis.callouts.len(), 2);
        assert_eq!(analysis.callouts[1].fold, Some(true));
        assert_eq!(analysis.callouts[1].body, 4..5);
        // A lazy continuation keeps its bar and band.
        assert_eq!(decos[7].text, "▎ lazy line");
        for (line, deco) in lines.iter().zip(&decos) {
            assert_sound(line, deco);
        }
        // Nested quotes keep both bars.
        assert_eq!(paint(">> deep").text, "▎ ▎ deep");
    }

    #[test]
    fn comments_hide_inline_and_across_lines() {
        assert_eq!(paint("a %%secret%% b").text, "a  b");
        assert_eq!(revealed("a %%secret%% b").text, "a %%secret%% b");
        let lines = ["before %%hidden", "still hidden", "end %% after", "plain"];
        let decos = doc(&lines);
        assert_eq!(decos[0].text, "before ");
        assert_eq!(decos[1].text, "");
        assert_eq!(decos[1].kind, Kind::Collapsed);
        assert_eq!(decos[2].text, " after");
        assert_eq!(decos[3].text, "plain");
        for (line, deco) in lines.iter().zip(&decos) {
            assert_sound(line, deco);
        }
        // A comment marker in a code span comments nothing.
        assert_eq!(paint("`%%` literal").text, "%% literal");
    }

    #[test]
    fn frontmatter_is_a_properties_card() {
        let lines = [
            "---",
            "title: My Note",
            "tags:",
            "  - alpha",
            "  - beta",
            "---",
            "body",
        ];
        let decos = doc(&lines);
        assert_eq!(decos[0].text, "⚙ Properties");
        assert_eq!(decos[0].band, Band::Properties);
        assert_eq!(decos[1].text, "title: My Note");
        assert!(
            decos[1]
                .runs
                .iter()
                .any(|(_, style)| style.bold && style.ink == Ink::Muted)
        );
        assert_eq!(decos[3].text, "  • alpha");
        assert_eq!(decos[5].kind, Kind::Collapsed);
        assert_eq!(decos[6].text, "body");
        for (line, deco) in lines.iter().zip(&decos) {
            assert_sound(line, deco);
        }
        // Revealed, a properties row is its raw YAML.
        let revealed = doc_revealed(&lines, 1);
        assert_eq!(revealed[1].text, "title: My Note");
        assert_eq!(revealed[1].kind, Kind::Code);
    }

    #[test]
    fn fence_body_carries_its_highlight_source() {
        let lines = ["```rust", "fn main() {}", "let x = 1;", "```"];
        let decos = doc(&lines);
        let info = decos[1].syntax.as_ref().expect("fence body syntax");
        assert_eq!(info.lang.as_deref(), Some("rust"));
        assert_eq!(&*info.code, "fn main() {}\nlet x = 1;");
        assert_eq!(info.start, 0);
        assert_eq!(decos[2].syntax.as_ref().expect("syntax").start, 13);
        // Spans over the fence recolour the line's runs in place.
        let runs = apply_syntax(
            &decos[1].runs,
            decos[1].text.len(),
            &[
                (0..2, theme::HighlightKind::Keyword),
                (3..7, theme::HighlightKind::Function),
            ],
            0,
        );
        assert_eq!(runs.iter().map(|(len, _)| len).sum::<usize>(), 12);
        assert!(
            runs.iter()
                .any(|(_, style)| style.ink == Ink::Syntax(theme::HighlightKind::Keyword))
        );
        assert!(runs.iter().all(|(_, style)| style.mono));
    }

    #[test]
    fn a_showcase_document_decorates_soundly() {
        let lines = [
            "---",
            "title: Showcase",
            "---",
            "Setext Title",
            "============",
            "",
            "A **bold start",
            "still bold** and $x^2$ and #tag",
            "",
            "> [!warning]- Careful",
            "> folded body",
            "",
            "```rust",
            "fn main() {}",
            "```",
            "",
            "    indented code",
            "",
            "claim[^1] %%hidden%% <b>html</b>",
            "",
            "[^1]: note",
            "",
            "$$",
            "E = mc^2",
            "$$",
        ];
        for (ix, deco) in doc(&lines).iter().enumerate() {
            assert_sound(lines[ix], deco);
        }
        for at in 0..lines.len() {
            let deco = &doc_revealed(&lines, at)[at];
            assert_eq!(deco.text, lines[at], "revealed line {at} is raw");
            assert_sound(lines[at], deco);
        }
    }

    fn planned(source: &str, reveal: Option<Range<usize>>) -> Plan {
        let lines: Vec<&str> = source.split('\n').collect();
        let mut ranges = Vec::new();
        let mut at = 0;
        for line in &lines {
            ranges.push(at..at + line.len());
            at += line.len() + 1;
        }
        let ctxs = contexts(&lines);
        plan(&lines, &ranges, &ctxs, reveal.as_ref())
    }

    #[test]
    fn a_mermaid_fence_is_a_widget_hiding_its_body() {
        let source = "before\n```mermaid\ngraph TD\n  A --> B\n```\nafter";
        let plan = planned(source, None);
        let Some(Widget::Fence {
            language,
            code,
            height,
            span,
        }) = &plan.widgets[1]
        else {
            panic!("the fence line carries a widget: {:?}", plan.widgets[1]);
        };
        assert_eq!(language, "mermaid");
        assert_eq!(&source[code.clone()], "graph TD\n  A --> B");
        assert_eq!(*height, None);
        assert_eq!(
            &source[span.clone()],
            "```mermaid\ngraph TD\n  A --> B\n```"
        );
        assert_eq!(
            plan.hidden,
            vec![false, false, true, true, true, false],
            "body and closing lines hide behind the widget"
        );
        assert!(plan.widgets[0].is_none() && plan.widgets[5].is_none());
    }

    #[test]
    fn the_caret_inside_a_widget_fence_reveals_the_whole_fence() {
        let source = "```chart 300\ntype: bar\n```\nafter";
        // Caret in the body.
        let plan = planned(source, Some(14..14));
        assert!(plan.widgets[0].is_none(), "no widget while editing");
        assert_eq!(plan.hidden, vec![false, false, false, false]);
        assert_eq!(
            plan.force_reveal,
            vec![true, true, true, false],
            "the opening line reveals its spelling too"
        );
        // Away from the fence it paints, at its stated height.
        let plan = planned(source, Some(source.len()..source.len()));
        let Some(Widget::Fence { height, .. }) = &plan.widgets[0] else {
            panic!("the chart fence paints");
        };
        assert_eq!(*height, Some(300));
    }

    #[test]
    fn an_unclosed_widget_fence_runs_to_the_end() {
        let source = "```tasks\nnot done";
        let plan = planned(source, None);
        let Some(Widget::Fence { code, span, .. }) = &plan.widgets[0] else {
            panic!("the unclosed fence still paints");
        };
        assert_eq!(&source[code.clone()], "not done");
        assert_eq!(span.end, source.len());
        assert_eq!(plan.hidden, vec![false, true]);
    }

    #[test]
    fn a_code_fence_keeps_its_source_lines() {
        let plan = planned("```rust\nfn main() {}\n```", None);
        assert!(plan.widgets.iter().all(Option::is_none));
        assert!(plan.hidden.iter().all(|hidden| !hidden));
        // A language with words after it is not the painted language,
        // matching the block parser's reading of the info string.
        let plan = planned("```mermaid foo\ngraph TD\n```", None);
        assert!(plan.widgets.iter().all(Option::is_none));
    }

    #[test]
    fn multiline_inline_svg_is_a_widget_until_the_caret_arrives() {
        let source =
            "before\n\n<svg width=\"10\">\n<rect/>\n<text>Renderer</text>\n</svg>\n\nafter";
        let plan = planned(source, None);
        let Some(Widget::Svg { span }) = &plan.widgets[2] else {
            panic!("the inline svg paints as a diagram");
        };
        assert!(source[span.clone()].starts_with("<svg"));
        assert!(source[span.clone()].ends_with("</svg>"));
        assert_eq!(
            plan.hidden,
            vec![false, false, false, true, true, true, false, false]
        );
        // The caret inside reveals every line for editing.
        let at = source.find("Renderer").expect("label");
        let plan = planned(source, Some(at..at));
        assert!(plan.widgets[2].is_none());
        assert!(plan.force_reveal[2..=5].iter().all(|reveal| *reveal));
        // Unclosed svg keeps its source.
        let plan = planned("<svg>\n<rect/>", None);
        assert!(plan.widgets.iter().all(Option::is_none));
    }

    #[test]
    fn sole_images_and_embeds_are_widgets_until_the_caret_arrives() {
        let source = "![a cat|320](cat.png)\n\n![[Other Note#Section]]\n\n- ![listed](listed.png)\ntext ![inline](x.png) here";
        let plan = planned(source, None);
        let Some(Widget::Image {
            url,
            alt,
            width,
            span,
        }) = &plan.widgets[0]
        else {
            panic!("the sole image paints");
        };
        assert_eq!(
            (url.as_str(), alt.as_str(), *width),
            ("cat.png", "a cat", Some(320))
        );
        assert_eq!(&source[span.clone()], "![a cat|320](cat.png)");
        let Some(Widget::Embed {
            destination,
            capped,
            ..
        }) = &plan.widgets[2]
        else {
            panic!("the sole embed paints");
        };
        assert_eq!(destination, "Other Note#Section");
        assert!(!capped);
        assert!(
            matches!(&plan.widgets[4], Some(Widget::Image { url, .. }) if url == "listed.png"),
            "an image alone in a list item paints"
        );
        assert!(plan.widgets[5].is_none(), "an inline image stays text");
        // The caret on the image's line reveals it.
        let plan = planned(source, Some(3..3));
        assert!(plan.widgets[0].is_none());
        assert!(plan.widgets[2].is_some(), "the embed still paints");
    }

    #[test]
    fn hits_name_checkboxes_and_links() {
        let source = "- [ ] open\n- [X] done\nsee [docs](https://example.com/x \"t\") and [[Note|alias]] #tag/x [^1]\n\n[^1]: def\n[ref]: https://ref.example\nuse [the ref][ref] and [missing][nope] and <a@b.example>";
        let hits = live_hits(source);
        let kinds: Vec<&LiveHitKind> = hits.iter().map(|hit| &hit.kind).collect();
        assert_eq!(
            kinds,
            [
                &LiveHitKind::Checkbox {
                    checked: false,
                    mark: 3
                },
                &LiveHitKind::Checkbox {
                    checked: true,
                    mark: 14
                },
                &LiveHitKind::Link {
                    url: "https://example.com/x".into()
                },
                &LiveHitKind::Link {
                    url: "wikilink:Note".into()
                },
                &LiveHitKind::Link {
                    url: "tag:tag/x".into()
                },
                &LiveHitKind::Link {
                    url: "footnote:1".into()
                },
                &LiveHitKind::Link {
                    url: "https://ref.example".into()
                },
                &LiveHitKind::Link {
                    url: "mailto:a@b.example".into()
                },
            ],
            "in document order, references resolved, unresolved dropped"
        );
        // The shown range is the label/glyph, not the machinery.
        let deco = paint("- [ ] open");
        assert_eq!(deco.hits[0].shown, 0.."☐".len());
        let deco = paint("see [[Note|alias]]");
        assert_eq!(&deco.text[deco.hits[0].shown.clone()], "alias");
        // A revealed line's checkbox hit is its brackets.
        let deco = revealed("- [ ] open");
        assert_eq!(deco.hits[0].shown, 2..5);
        // Nothing clickable inside a fence or a code span.
        assert!(live_hits("```\n- [ ] x [[Note]]\n```\n`[[Note]]`").is_empty());
    }

    #[test]
    fn line_folds_hide_sections_and_children() {
        let source = "# A\nbody\n## B\ndeep\n# C\n- one\n  - child\n  - child2\n- two\ntail";
        assert_eq!(live_fold_range(source, 0), Some(1..4));
        assert_eq!(live_fold_range(source, 2), Some(3..4));
        assert_eq!(live_fold_range(source, 4), Some(5..10));
        assert_eq!(live_fold_range(source, 5), Some(6..8));
        assert_eq!(live_fold_range(source, 1), None);
        assert_eq!(
            live_all_foldable(source, crate::FoldOptions::default()),
            [0, 2, 4, 5]
        );
        assert_eq!(
            live_enclosing(source, 3, crate::FoldOptions::default()),
            [0, 2]
        );
        // A heading in a fence folds nothing.
        assert_eq!(live_fold_range("```\n# x\nbody\n```", 1), None);
    }

    #[test]
    fn plain_prose_is_untouched() {
        for line in [
            "just words, 2 * 3 * 4 of them",
            "a [bracket] alone",
            "price $5 and $10",
            "snake_case and a_b_c",
            "",
            "   ",
        ] {
            let deco = paint(line);
            assert_eq!(deco.text, line);
            assert!(deco.pairs.is_empty(), "{line:?} hides nothing");
            assert_sound(line, &deco);
        }
    }

    #[test]
    fn tables_align_centre_and_measure_shown_cells() {
        let lines = [
            "| Left | Center | Right |",
            "| :--- | :----: | ----: |",
            "| **bold** | x | 7 |",
            "| a | longer | 42 |",
        ];
        let ctxs = contexts(&lines);
        // `**bold**` measures four shown characters, so the first
        // column is four wide, not eight.
        let row = decorate(lines[2], &ctxs[2], false);
        assert_eq!(row.text, "│ bold │   x    │     7 │", "{:?}", row.text);
        assert!(
            row.runs.iter().any(|(_, style)| style.bold),
            "inline marks style inside cells"
        );
        let header = decorate(lines[0], &ctxs[0], false);
        assert_eq!(header.text, "│ Left │ Center │ Right │");
        for (line, ctx) in lines.iter().zip(&ctxs) {
            assert_sound(line, &decorate(line, ctx, false));
        }
        // A cell decorated on its own maps shown offsets to the cell's
        // own source: the bold word's shown start is past its stars.
        let line = lines[2];
        let cells = table_cells(line);
        let trimmed = trim_range(line, cells[0].clone());
        let deco = cell_deco(line, trimmed.clone(), false);
        assert_eq!(deco.text, "bold");
        assert_eq!(deco.shown().at(2), 0, "source `**` collapses");
        assert_eq!(deco.shown().range(&(2..6)), 0..4);
    }

    #[test]
    fn prose_ranges_skip_code_links_and_frontmatter() {
        let source = "---\nteh: frontmatter\n---\n# Teh title\n\n\
            A **teh** word, `teh` code, [teh label](https://x/teh), \
            [[Teh Note]], #teh-tag and teh plain.\n\n\
            ```rust\nlet teh = 1;\n```\n\n\
            | teh cell | ok |\n| --- | --- |\n| fine | teh |\n";
        let prose: Vec<&str> = live_prose_ranges(source)
            .iter()
            .map(|range| &source[range.clone()])
            .collect();
        let joined = prose.join("|");
        assert!(joined.contains("Teh title"), "{joined}");
        assert!(joined.contains("teh"), "{joined}");
        assert!(joined.contains("teh label"), "{joined}");
        assert!(joined.contains("teh plain"), "{joined}");
        assert!(joined.contains("teh cell"), "{joined}");
        assert!(!joined.contains("frontmatter"), "{joined}");
        assert!(!joined.contains("let teh"), "{joined}");
        assert!(!joined.contains("https"), "{joined}");
        assert!(!joined.contains("Teh Note"), "{joined}");
        assert!(!joined.contains("teh-tag"), "{joined}");
        // Every range is exact source, in order, non-overlapping.
        let ranges = live_prose_ranges(source);
        for pair in ranges.windows(2) {
            assert!(pair[0].end <= pair[1].start, "{ranges:?}");
        }
        // The bold word's segment is the word itself, stars excluded,
        // so a replacement lands on the word and keeps the marks.
        let bold = source.find("**teh**").unwrap();
        assert!(
            ranges.contains(&(bold + 2..bold + 5)),
            "bold segment in {ranges:?}"
        );
    }

    #[test]
    fn table_tab_steps_cells_and_adds_a_row() {
        let source = "before\n\n| A | B |\n| --- | ---: |\n| 1 | 2 |\n| 3 | 4 |\n\nafter";
        let at = |needle: &str| source.find(needle).unwrap();
        // Header A -> header B -> first body cell.
        assert_eq!(
            live_table_step(source, at("A"), true),
            Some(LiveTableStep::Cell(at("B")..at("B") + 1))
        );
        assert_eq!(
            live_table_step(source, at("B"), true),
            Some(LiveTableStep::Cell(at("1")..at("1") + 1))
        );
        // Delimiter row: Tab enters the body, Shift-Tab the header.
        let delim = at("---");
        assert_eq!(
            live_table_step(source, delim, true),
            Some(LiveTableStep::Cell(at("1")..at("1") + 1))
        );
        assert_eq!(
            live_table_step(source, delim, false),
            Some(LiveTableStep::Cell(at("B")..at("B") + 1))
        );
        // Last cell: Tab adds a row under the table.
        match live_table_step(source, at("4"), true) {
            Some(LiveTableStep::AddRow {
                at: insert,
                text,
                caret,
            }) => {
                assert_eq!(&source[insert - 5..insert], "| 4 |");
                assert_eq!(text, "\n|  |  |");
                assert_eq!(caret, 3);
            }
            other => panic!("expected AddRow, got {other:?}"),
        }
        // Shift-Tab from the first cell and Tab outside a table: none.
        assert_eq!(live_table_step(source, at("A"), false), None);
        assert_eq!(live_table_step(source, at("before"), true), None);
        assert_eq!(live_table_step(source, at("after"), true), None);
    }

    #[test]
    fn decoration_cache_hits_unchanged_lines() {
        let line = "a **bold** line only this test uses";
        let before = DECO_STATS.with(|stats| *stats.borrow());
        let first = decorate_cached(line, &Ctx::Normal, &LineInfo::default(), false);
        let second = decorate_cached(line, &Ctx::Normal, &LineInfo::default(), false);
        assert_eq!(first.text, second.text);
        let after = DECO_STATS.with(|stats| *stats.borrow());
        assert_eq!(after.1, before.1 + 1, "one miss");
        assert_eq!(after.0, before.0 + 1, "one hit");
        // A different reveal is a different decoration.
        assert_eq!(
            decorate_cached(line, &Ctx::Normal, &LineInfo::default(), true).text,
            line
        );
    }

    #[test]
    fn decoration_cache_keys_on_line_info() {
        // The same line under two different multi-line marks is two
        // decorations; the cache must not serve one for the other.
        let line = "plain words here";
        let marked = LineInfo {
            marks: vec![MarkPiece {
                range: 0..5,
                style: Style {
                    bold: true,
                    ..Style::default()
                },
            }],
            hides: Vec::new(),
        };
        let plain = decorate_cached(line, &Ctx::Normal, &LineInfo::default(), false);
        let bold = decorate_cached(line, &Ctx::Normal, &marked, false);
        assert!(plain.runs.iter().all(|(_, style)| !style.bold));
        assert!(bold.runs.iter().any(|(_, style)| style.bold));
    }

    #[test]
    fn multiline_marks_scan_past_multibyte_text() {
        // The multi-line scan steps over characters, not bytes: an
        // accented paragraph with a mark crossing lines decorates
        // without slicing inside a character.
        let lines = ["café **bold", "still bold** thé", "\\é plain"];
        let decos = doc(&lines);
        assert_eq!(decos[0].text, "café bold");
        assert_eq!(decos[1].text, "still bold thé");
        for (line, deco) in lines.iter().zip(&decos) {
            assert_sound(line, deco);
        }
    }

    #[test]
    fn prose_ranges_follow_decor_contexts() {
        // Setext headings and lazy quote continuations are prose;
        // display math, comments and script lines are not, and inline
        // math is cut out of the prose around it.
        let source = "Title words\n===\n\n> quoted\nlazy continuation\n\n$$\nx + y\n$$\n\n%% hidden words %%\n\n<script>\nvar teh = 1;\n</script>\n\nbefore $teh$ after\n";
        let prose: Vec<&str> = live_prose_ranges(source)
            .iter()
            .map(|range| &source[range.clone()])
            .collect();
        let joined = prose.join("|");
        assert!(joined.contains("Title words"), "{joined}");
        assert!(joined.contains("lazy continuation"), "{joined}");
        assert!(joined.contains("before"), "{joined}");
        assert!(joined.contains("after"), "{joined}");
        assert!(!joined.contains("hidden"), "{joined}");
        assert!(!joined.contains("var"), "{joined}");
        assert!(!joined.contains("teh"), "{joined}");
        assert!(!joined.contains("x + y"), "{joined}");
    }

    /// Perf harness (not a gate): `LP_BENCH_FILE=<showcase.md> cargo test
    /// -p markdown --lib live_bench -- --ignored --nocapture`. Measures
    /// what a live-preview frame/keystroke pays on a large note: the
    /// whole-document context pass, decorating every line, and
    /// decorating one screenful (what the column actually builds).
    #[test]
    #[ignore = "perf harness; set LP_BENCH_FILE"]
    #[allow(clippy::print_stdout)]
    fn live_bench() {
        let path = std::env::var("LP_BENCH_FILE").expect("LP_BENCH_FILE");
        let text = std::fs::read_to_string(&path).expect("read bench file");
        let lines: Vec<&str> = text.split('\n').collect();
        let best = |label: &str, runs: usize, f: &mut dyn FnMut() -> usize| {
            let mut best = f64::INFINITY;
            let mut out = 0usize;
            for _ in 0..runs {
                let start = std::time::Instant::now();
                out = f();
                best = best.min(start.elapsed().as_secs_f64() * 1000.0);
            }
            println!("{label:<40} {best:>9.3} ms  (result {out})");
        };
        println!(
            "bench file: {path} ({} lines, {} bytes)",
            lines.len(),
            text.len()
        );
        best("contexts (whole doc)", 50, &mut || contexts(&lines).len());
        let ctxs = contexts(&lines);
        best("decorate all lines", 20, &mut || {
            lines
                .iter()
                .zip(&ctxs)
                .map(|(line, ctx)| decorate(line, ctx, false).text.len())
                .sum()
        });
        best("decorate 60 visible lines", 200, &mut || {
            lines[..60]
                .iter()
                .zip(&ctxs)
                .map(|(line, ctx)| decorate(line, ctx, false).text.len())
                .sum()
        });
        // A keystroke in one line: contexts again plus that line.
        best("keystroke: contexts + 1 line", 50, &mut || {
            let ctxs = contexts(&lines);
            decorate(lines[700], &ctxs[700], true).text.len()
        });
        // Cached: a frame that only scrolls/blinks redecorates the
        // visible lines through the cache, and a keystroke elsewhere
        // leaves them hits.
        for (line, ctx) in lines[..60].iter().zip(&ctxs) {
            decorate_cached(line, ctx, &LineInfo::default(), false);
        }
        best("decorate 60 visible (cached)", 200, &mut || {
            lines[..60]
                .iter()
                .zip(&ctxs)
                .map(|(line, ctx)| {
                    decorate_cached(line, ctx, &LineInfo::default(), false)
                        .text
                        .len()
                })
                .sum()
        });
        let prose = live_prose_ranges(&text);
        best("prose ranges (spellcheck, cached)", 50, &mut || {
            live_prose_ranges(&text).len()
        });
        println!("prose segments: {}", prose.len());
    }
    fn gaps(lines: &[&str]) -> Vec<f32> {
        gaps_with(lines, &[], &[], &Typography::default())
    }

    fn gaps_with(
        lines: &[&str],
        widget_lines: &[usize],
        hidden_lines: &[usize],
        typography: &Typography,
    ) -> Vec<f32> {
        let analysis = analyze(lines);
        let widgets: Vec<bool> = (0..lines.len())
            .map(|ix| widget_lines.contains(&ix))
            .collect();
        let tables: Vec<bool> = analysis
            .ctxs
            .iter()
            .map(|ctx| matches!(ctx, Ctx::TableHeader(_)))
            .collect();
        let hidden: Vec<bool> = (0..lines.len())
            .map(|ix| hidden_lines.contains(&ix))
            .collect();
        column_gaps(
            lines,
            &analysis.ctxs,
            &hidden,
            &widgets,
            &tables,
            typography,
        )
    }

    #[test]
    fn column_gaps_follow_the_obsidian_rhythm() {
        let t = Typography::default();
        // Heading, blank, paragraph, blank, paragraph: the blank rows
        // keep their height and the token gap rides above the block
        // after them; the first line never gaps.
        let g = gaps(&["# Title", "", "First para.", "", "Second para."]);
        assert_eq!(g[0], 0.0);
        assert_eq!(g[1], 0.0, "blank row itself");
        assert_eq!(g[2], t.heading_bottom());
        assert_eq!(g[4], t.block_gap());
        // A heading after prose takes heading_top, blank or not; its
        // own following line heading_bottom.
        let g = gaps(&["Prose.", "", "## Section", "Body."]);
        assert_eq!(g[2], t.heading_top(2));
        assert_eq!(g[3], t.heading_bottom());
        assert!(g[2] > t.block_gap());
        // One paragraph over two lines is one block: no gap. List
        // items sit at list_gap, nested included.
        let g = gaps(&[
            "wrapped",
            "paragraph",
            "- one",
            "- two",
            "  - nested",
            "- [ ] task",
        ]);
        assert_eq!(g[1], 0.0);
        assert_eq!(g[3], t.list_gap());
        assert_eq!(g[4], t.list_gap());
        assert_eq!(g[5], t.list_gap());
        // A fence is one block: gap above its opening and above what
        // follows its close, nothing inside.
        let g = gaps(&[
            "Before.",
            "",
            "```rust",
            "let x = 1;",
            "",
            "```",
            "",
            "After.",
        ]);
        assert_eq!(g[2], t.block_gap());
        assert_eq!(g[3], 0.0);
        assert_eq!(g[5], 0.0);
        assert_eq!(g[7], t.block_gap());
        // A table grid and a widget likewise stand at block_gap.
        let g = gaps(&["Before.", "", "| A |", "| --- |", "| 1 |", "", "After."]);
        assert_eq!(g[2], t.block_gap(), "table header");
        assert_eq!(g[6], t.block_gap(), "after table");
        let g = gaps_with(
            &["Before.", "", "```mermaid", "graph LR", "```", "", "After."],
            &[2],
            &[3, 4],
            &t,
        );
        assert_eq!(g[2], t.block_gap(), "widget");
        assert_eq!(g[3], 0.0, "hidden widget body");
        assert_eq!(g[6], t.block_gap(), "after widget");
        // Quote lines are one block; leaving the quote gaps.
        let g = gaps(&["> one", "> two", "", "After."]);
        assert_eq!(g[1], 0.0);
        assert_eq!(g[3], t.block_gap());
    }

    #[test]
    fn column_gaps_scale_with_zoom() {
        // Gaps are em tokens: at 500% zoom every gap is five times
        // its 100% self, finite and proportional to the type.
        let lines = ["# Title", "", "Para.", "", "- one", "- two", "", "## Next"];
        let base = gaps(&lines);
        let zoomed = gaps_with(&lines, &[], &[], &Typography::default().scaled(5.0));
        for (base, zoomed) in base.iter().zip(&zoomed) {
            assert!(zoomed.is_finite());
            assert!(
                (zoomed - base * 5.0).abs() < 0.01,
                "gap {base} at 100% is {zoomed} at 500%"
            );
        }
    }
}
