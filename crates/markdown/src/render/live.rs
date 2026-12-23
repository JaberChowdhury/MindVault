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
}

impl Ink {
    fn color(self, theme: &Theme) -> Hsla {
        match self {
            Ink::Text => theme.text,
            Ink::Muted => theme.text_muted,
            Ink::Faint => theme.text_faint,
            Ink::Accent => theme.accent,
            Ink::Code => theme.code_text,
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
    Callout,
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
    /// The clickable things on the line — checkboxes and links — in
    /// shown order. See [`LiveHit`].
    hits: Vec<LiveHit>,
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
}

impl Builder {
    fn new(revealed: bool) -> Self {
        Self {
            text: String::new(),
            runs: Vec::new(),
            pairs: Vec::new(),
            hits: Vec::new(),
            revealed,
        }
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
    FenceBody,
    FenceClose,
    MathOpen,
    MathBody,
    MathClose,
    /// A `---` opening or closing YAML frontmatter.
    FrontDelimiter,
    Frontmatter,
    /// A quote line under a callout's title: decorated as a quote, banded
    /// as the callout it belongs to.
    CalloutBody,
    /// A table's header row, with each column's width in characters.
    TableHeader(Rc<[usize]>),
    TableDelim,
    TableRow(Rc<[usize]>),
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
            Ctx::FenceBody => 2u8.hash(&mut hasher),
            Ctx::FenceClose => 3u8.hash(&mut hasher),
            Ctx::MathOpen => 4u8.hash(&mut hasher),
            Ctx::MathBody => 5u8.hash(&mut hasher),
            Ctx::MathClose => 6u8.hash(&mut hasher),
            Ctx::FrontDelimiter => 7u8.hash(&mut hasher),
            Ctx::Frontmatter => 8u8.hash(&mut hasher),
            Ctx::TableHeader(widths) => {
                9u8.hash(&mut hasher);
                widths.hash(&mut hasher);
            }
            Ctx::TableDelim => 10u8.hash(&mut hasher),
            Ctx::TableRow(widths) => {
                11u8.hash(&mut hasher);
                widths.hash(&mut hasher);
            }
            Ctx::CalloutBody => 12u8.hash(&mut hasher),
        }
        hasher.finish()
    }
}

/// The context of every line, in one pass. Fences, display math and
/// frontmatter are state; a table is recognised by its delimiter row and
/// measured before its rows are assigned, so cells can pad to a column.
fn contexts(lines: &[&str]) -> Vec<Ctx> {
    let mut out = Vec::with_capacity(lines.len());
    let mut fence: Option<(u8, usize)> = None;
    let mut math = false;
    // Frontmatter only when it closes: a document opening with a rule and
    // never closing it is a rule and prose, not properties.
    let mut frontmatter = lines.first().is_some_and(|line| line.trim_end() == "---")
        && lines[1..]
            .iter()
            .any(|line| matches!(line.trim_end(), "---" | "..."));
    let mut callout = false;
    let mut ix = 0;
    while ix < lines.len() {
        let line = lines[ix];
        if frontmatter {
            if ix > 0 && matches!(line.trim_end(), "---" | "...") {
                out.push(Ctx::FrontDelimiter);
                frontmatter = false;
            } else if ix == 0 {
                out.push(Ctx::FrontDelimiter);
            } else {
                out.push(Ctx::Frontmatter);
            }
            ix += 1;
            continue;
        }
        if let Some((marker, count)) = fence {
            if fence_close(line, marker, count) {
                out.push(Ctx::FenceClose);
                fence = None;
            } else {
                out.push(Ctx::FenceBody);
            }
            ix += 1;
            continue;
        }
        if math {
            if line.trim() == "$$" {
                out.push(Ctx::MathClose);
                math = false;
            } else {
                out.push(Ctx::MathBody);
            }
            ix += 1;
            continue;
        }
        if let Some((marker, count, lang)) = fence_open(line) {
            callout = false;
            out.push(Ctx::FenceOpen(lang));
            fence = Some((marker, count));
            ix += 1;
            continue;
        }
        if line.trim() == "$$" {
            callout = false;
            out.push(Ctx::MathOpen);
            math = true;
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
            callout = false;
            let widths: Rc<[usize]> = table_widths(lines, &rows).into();
            out.push(Ctx::TableHeader(widths.clone()));
            out.push(Ctx::TableDelim);
            for _ in &rows[1..] {
                out.push(Ctx::TableRow(widths.clone()));
            }
            ix = next;
            continue;
        }
        if callout && line.trim_start_matches(' ').starts_with('>') {
            out.push(Ctx::CalloutBody);
        } else {
            callout = is_callout_title(line);
            out.push(Ctx::Normal);
        }
        ix += 1;
    }
    out
}

/// A quote line opening a callout: `> [!note]`, at any quote depth the
/// title itself uses (one, in practice).
fn is_callout_title(line: &str) -> bool {
    let mut rest = line.trim_start_matches(' ');
    while let Some(after) = rest.strip_prefix('>') {
        rest = after.strip_prefix(' ').unwrap_or(after);
    }
    rest.starts_with("[!")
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

/// Each column's width over `rows`, in characters of trimmed source, capped
/// so one long cell cannot push the rest of the table off the page. The
/// shown text is usually a little shorter (its marks are hidden), so the
/// padding a row adds is an approximation — alignment is best effort.
fn table_widths(lines: &[&str], rows: &[usize]) -> Vec<usize> {
    let mut widths: Vec<usize> = Vec::new();
    for &row in rows {
        for (col, cell) in table_cells(lines[row]).iter().enumerate() {
            let width = lines[row][cell.clone()].trim().chars().count().min(40);
            match widths.get_mut(col) {
                Some(held) => *held = (*held).max(width),
                None => widths.push(width),
            }
        }
    }
    widths
}

/// Decorate one line. Pure: the same line, context and reveal always give
/// the same [`Deco`], and the pairs map every shown offset back to the
/// source offset it stands for.
fn decorate(line: &str, ctx: &Ctx, revealed: bool) -> Deco {
    let mut b = Builder::new(revealed);
    let whole = 0..line.len();
    let mono = Style {
        mono: true,
        ink: Ink::Code,
        ..Style::default()
    };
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
                b.hide(line, lang.end..line.len(), mono);
                (Kind::Code, Band::Code)
            }
        }
        Ctx::FenceBody => {
            b.verbatim(line, whole, mono);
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
        Ctx::MathBody => {
            b.verbatim(
                line,
                whole,
                Style {
                    italic: true,
                    ..mono
                },
            );
            (Kind::Code, Band::Code)
        }
        Ctx::FrontDelimiter => {
            b.verbatim(
                line,
                whole,
                Style {
                    ink: Ink::Faint,
                    ..mono
                },
            );
            (Kind::Code, Band::None)
        }
        Ctx::Frontmatter => {
            b.verbatim(
                line,
                whole,
                Style {
                    ink: Ink::Muted,
                    ..mono
                },
            );
            (Kind::Code, Band::None)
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
        Ctx::TableHeader(widths) => {
            table_line(&mut b, line, widths, true);
            (Kind::Body, Band::None)
        }
        Ctx::TableRow(widths) => {
            table_line(&mut b, line, widths, false);
            (Kind::Body, Band::None)
        }
        Ctx::Normal | Ctx::CalloutBody => {
            let mut kind = Kind::Body;
            let mut band = if matches!(ctx, Ctx::CalloutBody) {
                Band::Callout
            } else {
                Band::None
            };
            block_line(&mut b, line, whole, Style::default(), &mut kind, &mut band);
            (kind, band)
        }
    };
    b.finish(kind, band)
}

/// The size a line will paint at, without decorating it — what the column
/// guesses a height from. Mirrors [`decorate`]'s choice of kind.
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
        Ctx::FenceBody | Ctx::MathBody | Ctx::FrontDelimiter | Ctx::Frontmatter => Kind::Code,
        Ctx::TableHeader(_) | Ctx::TableDelim | Ctx::TableRow(_) => Kind::Body,
        Ctx::Normal | Ctx::CalloutBody => heading_level(line).map_or(Kind::Body, Kind::Heading),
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

/// One table row: cells inline-decorated, pipes shown as a spaced bar with
/// padding that lines the columns up as far as the widths allow. Revealed,
/// the pipes and spaces show faint and nothing pads.
fn table_line(b: &mut Builder, line: &str, widths: &[usize], header: bool) {
    let base = Style {
        bold: header,
        ..Style::default()
    };
    let cells = table_cells(line);
    let mut at = 0;
    // The shown width of the cell just painted, for the padding that lines
    // the next bar up under the other rows'.
    let mut cell_shown = 0usize;
    for (col, cell) in cells.iter().enumerate() {
        if cell.start > at {
            // The pipe before this cell (and a leading pipe's empty
            // segment, which `table_cells` dropped): between cells it
            // becomes the bar, at the row's edge it hides.
            let pipe = at..cell.start;
            if col == 0 {
                b.hide(line, pipe, base);
            } else {
                let pad = widths
                    .get(col - 1)
                    .map_or(0, |width| width.saturating_sub(cell_shown))
                    .min(32);
                b.replace(
                    line,
                    pipe,
                    &format!("{} │ ", " ".repeat(pad)),
                    Style {
                        ink: Ink::Faint,
                        ..Style::default()
                    },
                );
            }
        }
        let trimmed = trim_range(line, cell.clone());
        b.hide(line, cell.start..trimmed.start, base);
        let before = b.text.chars().count();
        inline(b, line, trimmed.clone(), base);
        cell_shown = b.text.chars().count() - before;
        b.hide(line, trimmed.end..cell.end, base);
        at = cell.end;
    }
    if at < line.len() {
        b.hide(line, at..line.len(), base);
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
                    ink: Ink::Accent,
                    ..base
                },
            );
            pos = after;
        }
        if let Some((label, after)) = callout_label(src, pos..range.end) {
            *band = Band::Callout;
            b.replace(
                src,
                pos..after,
                &label,
                Style {
                    bold: true,
                    ink: Ink::Accent,
                    ..base
                },
            );
            // The title after the label, bold like the label it completes.
            inline(b, src, after..range.end, Style { bold: true, ..base });
        } else {
            block_line(b, src, pos..range.end, base, kind, band);
        }
        return;
    }

    // A footnote definition: the label stands, the machinery hides.
    if let Some(label_end) = footnote_def(src, at..range.end) {
        b.verbatim(src, range.start..at, base);
        b.hide(src, at..at + 2, base);
        b.verbatim(
            src,
            at + 2..label_end,
            Style {
                ink: Ink::Accent,
                ..base
            },
        );
        b.hide(src, label_end..label_end + 2, base);
        inline(
            b,
            src,
            label_end + 2..range.end,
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
/// `range`: its display label — the type, capitalised — and where the
/// title after it begins.
fn callout_label(src: &str, range: Range<usize>) -> Option<(String, usize)> {
    let text = &src[range.clone()];
    let rest = text.strip_prefix("[!")?;
    let close = rest.find(']')?;
    let name = &rest[..close];
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == ' ')
    {
        return None;
    }
    let mut after = range.start + 2 + close + 1;
    if src[after..range.end].starts_with(['+', '-']) {
        after += 1;
    }
    let mut label = name.trim().to_lowercase();
    if let Some(first) = label.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    Some((label, after))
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
/// code spans, links, wikilinks, images, footnote references, tags and
/// escapes hide their syntax and style their content; everything else is
/// verbatim. Nesting recurses — a link's label, a strong's inside.
fn inline(b: &mut Builder, src: &str, range: Range<usize>, base: Style) {
    let mut at = range.start;
    let mut plain = at;
    while at < range.end {
        let c = src[at..range.end].chars().next().unwrap_or('\0');
        if matches!(
            c,
            '\\' | '`' | '!' | '[' | '<' | '*' | '_' | '~' | '=' | '#'
        ) {
            b.verbatim(src, plain..at, base);
            if let Some(after) = construct(b, src, at, range.end, base) {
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
    b.verbatim(src, plain..range.end, base);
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
            b.hide(src, at..at + 2, base);
            let shown_start = b.text.len();
            b.verbatim(
                src,
                at + 2..at + close,
                Style {
                    ink: Ink::Accent,
                    ..base
                },
            );
            let shown = shown_start..b.text.len();
            b.hide(src, at + close..at + close + 1, base);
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
        b'<' => autolink(b, src, at, end, base),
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

/// Every clickable thing in `source` as live preview paints it away
/// from the caret: checkboxes and links, in document order, with
/// `source` ranges over the whole text and `shown` ranges over the
/// decorated line each stands on, offset by that line's start in the
/// source (so the two ranges of a hit are directly comparable).
/// Reference links are resolved against the document's definitions;
/// one naming no definition is not a link and does not appear.
pub fn live_hits(source: &str) -> Vec<LiveHit> {
    let lines: Vec<&str> = source.split('\n').collect();
    let ctxs = contexts(&lines);
    let definitions = link_definitions(source);
    let mut hits = Vec::new();
    let mut start = 0;
    for (index, line) in lines.iter().enumerate() {
        let mut deco = decorate(line, &ctxs[index], false);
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
    let ctxs = contexts(&lines);
    ctxs.get(line).is_some_and(|ctx| {
        matches!(
            ctx,
            Ctx::FenceOpen(_)
                | Ctx::FenceBody
                | Ctx::FenceClose
                | Ctx::MathOpen
                | Ctx::MathBody
                | Ctx::MathClose
                | Ctx::FrontDelimiter
                | Ctx::Frontmatter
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
    let ctxs = contexts(&lines);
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
    let ctxs = contexts(&lines);
    foldable_lines(&lines, &ctxs, line, options)
}

/// Every line that can root a fold in `source` under `options`.
pub fn live_all_foldable(source: &str, options: crate::FoldOptions) -> Vec<usize> {
    let lines: Vec<&str> = source.split('\n').collect();
    let ctxs = contexts(&lines);
    (0..lines.len())
        .filter(|line| foldable_lines(&lines, &ctxs, *line, options).is_some())
        .collect()
}

/// The foldable lines whose range contains `line`, plus `line` itself
/// when it is foldable, shallowest first — the line form of
/// [`crate::fold::enclosing`].
pub fn live_enclosing(source: &str, line: usize, options: crate::FoldOptions) -> Vec<usize> {
    let lines: Vec<&str> = source.split('\n').collect();
    let ctxs = contexts(&lines);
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
    if !matches!(ctxs[line], Ctx::Normal | Ctx::CalloutBody) {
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
    if !matches!(ctxs[line], Ctx::Normal | Ctx::CalloutBody) {
        return None;
    }
    let end = if let Some(level) = heading_level(text) {
        let mut end = line + 1;
        while end < lines.len() {
            if matches!(ctxs[end], Ctx::Normal | Ctx::CalloutBody)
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
                    Ctx::Normal | Ctx::CalloutBody | Ctx::TableRow(_)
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
    let ctxs = contexts(&lines);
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
    washes: Vec<(Range<usize>, Hsla)>,
    /// IME composition ranges over the whole text, underlined straight
    /// as blocks paint them. The source view leaves preedit unmarked
    /// (it is code); live preview is prose, so it marks it.
    composing: Vec<(Range<usize>, Hsla)>,
    selection: Option<(Range<usize>, Hsla)>,
    caret_color: Hsla,
    /// What the text is painted on.
    page: Hsla,
}

impl LiveRowPaint {
    fn new(overlay: &Overlay, code: &str, theme: &Theme) -> Self {
        let caret = overlay.caret_painted();
        Self {
            caret,
            glyph: caret.and_then(|offset| overlay.covered(code, offset)),
            affinity: overlay.affinity(),
            shape: overlay.caret_shape,
            height: overlay.caret_height,
            hollow: overlay.caret_hollow(),
            font: theme.font_body.clone(),
            washes: overlay
                .annotated(code.len(), theme)
                .into_iter()
                .filter_map(|(range, paint)| match paint {
                    // Misspellings paint no wash here either: a decorated
                    // line's hidden syntax is not prose to spell-check, and
                    // the revealed line is the source view's shape.
                    AnnotationPaint::Wash(color) => Some((range, color)),
                    _ => None,
                })
                .collect(),
            composing: overlay
                .annotated(code.len(), theme)
                .into_iter()
                .filter_map(|(range, paint)| match paint {
                    AnnotationPaint::Composing(color) => Some((range, color)),
                    _ => None,
                })
                .collect(),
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
        for (range, color) in &self.washes {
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

    fn paint_under(
        &self,
        span: &Range<usize>,
        shown: &Shown,
        layout: &TextLayout,
        window: &mut Window,
    ) {
        for (range, color, ()) in self.layers(span, shown).painted() {
            for rect in range_rects(layout, range, 0.0, 0.0, TextAlign::Left) {
                window.paint_quad(quad(
                    rect,
                    px(2.0),
                    color,
                    px(0.0),
                    gpui::transparent_black(),
                    BorderStyle::default(),
                ));
            }
        }
    }

    /// `runs` are the line's shown runs, `span` its slice of the whole text,
    /// `size` the size it is set at (a heading's caret is a heading's).
    fn paint_over(
        &self,
        span: &Range<usize>,
        shown: &Shown,
        layout: &TextLayout,
        runs: &[TextRun],
        size: f32,
        window: &mut Window,
    ) {
        let layers = self.layers(span, shown);
        // The overdraw walks logical offsets as visual ones; over an RTL
        // string it would re-ink glyphs in the wrong places. The underlay's
        // rects still paint. (The same guard `RowPaint` keeps.)
        if !crate::bidi::contains_rtl(&layout.text()) {
            ui::input::overdraw::paint(
                layout.line_layouts().iter().map(|line| &**line),
                layout.bounds().origin,
                layout.line_height(),
                px(2.0),
                &ui::input::overdraw::overdraws(runs, self.page, &layers),
                window,
            );
        }
        // The composition's straight underline, in the last two pixels
        // of the line box where gpui puts its own (see `paint_underline`
        // in the block text paint).
        for (range, color) in &self.composing {
            let (from, to) = (range.start.max(span.start), range.end.min(span.end));
            if from >= to {
                continue;
            }
            let shown = shown.range(&(from - span.start..to - span.start));
            for rect in range_rects(layout, &shown, 0.0, 0.0, TextAlign::Left) {
                window.paint_quad(quad(
                    Bounds::new(
                        point(rect.left(), rect.bottom() - px(2.0)),
                        gpui::size(rect.size.width, px(1.0)),
                    ),
                    px(0.0),
                    *color,
                    px(0.0),
                    gpui::transparent_black(),
                    BorderStyle::default(),
                ));
            }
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
                TextAlign::Left,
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
        if !matches!(ctxs[index], Ctx::Normal | Ctx::CalloutBody) {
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

/// One decorated line as an element: its shown text with runs resolved
/// against the theme, the canvas under it recording its layout with its
/// [`Shown`] pairs and painting the washes, the canvas over it painting the
/// caret. `span` is the line's slice of the whole source. Links on the
/// line click and hover exactly as the block renderer's do — the same
/// [`InteractiveText`] ranges, the same `follow`, the same hover card —
/// and every hit's painted rect is recorded for the editor's checkbox
/// press and pointer shape.
#[allow(clippy::too_many_arguments)]
fn line_element(
    deco: Deco,
    span: Range<usize>,
    paint: &LiveRowPaint,
    theme: &Theme,
    typography: &Typography,
    highlight: crate::HighlightPaint,
    layouts: Option<&BlockLayouts>,
    opacity: f32,
    base: &Option<std::path::PathBuf>,
) -> AnyElement {
    let (size, line_height, base_weight) = metrics(deco.kind, typography);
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
            let color = style.ink.color(theme);
            TextRun {
                len: *len,
                font: face,
                color,
                background_color: match style.bg {
                    Bg::None => None,
                    Bg::Code => Some(theme.code_wash),
                    Bg::Highlight => Some(highlight(crate::HighlightColor::Yellow, theme)),
                },
                underline: style.underline.then_some(UnderlineStyle {
                    color: Some(theme.text_muted),
                    thickness: px(1.0),
                    wavy: false,
                }),
                strikethrough: style.strike.then_some(StrikethroughStyle {
                    thickness: px(1.0),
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
    let shown = deco.shown();
    let styled = StyledText::new(SharedString::from(deco.text.clone())).with_runs(runs.clone());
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
        let hover_base = base.clone();
        let delay_base = base.clone();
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
            move |_, _, window, _| paint.paint_over(&span, &shown, &layout, &runs, size, window),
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
                    TextAlign::Left,
                );
                for hit in &hits {
                    let (mark, url) = match &hit.kind {
                        LiveHitKind::Checkbox { mark, .. } => (Some(span.start + mark), None),
                        LiveHitKind::Link { url } => (None, Some(url.clone())),
                    };
                    for rect in range_rects(&layout, &hit.shown, 0.0, 0.0, TextAlign::Left) {
                        sink.record_live_hit(mark, url.clone(), rect);
                    }
                }
            }
            paint.paint_under(&span, &shown, &layout, window);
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
        .px(px(CODE_PADDING_X))
        .opacity(opacity)
        .text_size(px(size))
        .line_height(px(line_height));
    line = match deco.band {
        Band::None => line,
        Band::Code => line.bg(theme.ink(0.035)),
        Band::Callout => line.bg(theme.accent.opacity(0.08)),
    };
    line.child(text).into_any_element()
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
    let ctxs = contexts(&lines);
    let (anchors, footnotes) = jump_targets(&lines, &ranges, &ctxs);
    let jump = crate::app::link::Jump::from_parts(jump, anchors, footnotes);
    crate::app::link::follow(crate::Link::new(url, base), Some(&jump), window, cx);
}

/// Paint a document's markdown source as live preview: decorated in place,
/// syntax hidden except on the lines the caret or selection touches, which
/// reveal raw. The caret is a [`Cursor`] at block 0 in [`Part::Code`], as
/// [`render_source`] holds it, and every line records its layout with the
/// [`Shown`] pairs that map its shown text back to the source, so clicks,
/// caret geometry and selection rects resolve in source offsets.
///
/// Set at [`Typography::body`]'s size and leading in [`Theme::font_body`],
/// headings and code at their own metrics. Line numbers are the source
/// view's furniture and are not painted here, whatever
/// [`Editing::line_numbers`] says; typewriter dimming
/// ([`Editing::focus_line`]) is honoured as in the source view.
///
/// Links hover as in blocks, against [`Editing::base`]; the host
/// takes the click itself and answers it with [`follow_live_link`],
/// whose jump target is the *source byte offset* of the heading or
/// definition line (there are no blocks here to number).
/// [`Editing::folded`] holds folded
/// root *line* indices, gated by [`Editing::fold_options`]; the lines
/// under a root are not painted, except any the selection touches.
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
    // The source range the caret or selection covers, if it is this text's:
    // the lines it touches reveal raw.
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
    let revealed = {
        let reveal = reveal.clone();
        move |span: &Range<usize>| {
            reveal
                .as_ref()
                .is_some_and(|range| span.start <= range.end && range.start <= span.end)
        }
    };
    let lines: Vec<&str> = source
        .ranges
        .iter()
        .map(|range| &code[range.clone()])
        .collect();
    let ctxs: Rc<[Ctx]> = contexts(&lines).into();
    let definitions: Rc<[(String, String)]> = link_definitions(code).into();
    // Folded sections paint nothing.
    let hidden: Rc<[bool]> =
        source_hidden(code, &source.ranges, folded, fold_options, selection).into();
    let focus_range = focus_line.map(|line| {
        let blank: Vec<bool> = lines.iter().map(|line| line.trim().is_empty()).collect();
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

    let Some(layouts) = layouts else {
        let lines = lines
            .iter()
            .enumerate()
            .filter(|(index, _)| !hidden[*index])
            .map(|(index, line)| {
                let span = source.ranges[index].clone();
                let mut deco = decorate(line, &ctxs[index], revealed(&span));
                resolve_hits(&mut deco.hits, &definitions);
                line_element(
                    deco,
                    span,
                    &paint,
                    &theme,
                    &typography,
                    highlight,
                    None,
                    opacity(index),
                    &base,
                )
            })
            .collect::<Vec<_>>();
        return div()
            .flex()
            .flex_col()
            .py(px(CODE_PADDING_Y))
            .children(lines)
            .into_any_element();
    };

    // Built a line at a time by the same column the source view uses. A
    // line's height key carries its context and reveal as well as its text:
    // a heading decorated, a heading revealed and a `#` inside a fence are
    // three heights for one line of source.
    let ranges = source.ranges.clone();
    let keys: Rc<[u64]> = source
        .ranges
        .iter()
        .enumerate()
        .map(|(index, span)| {
            let mut hasher = DefaultHasher::new();
            "live".hash(&mut hasher);
            source.hashes[index].hash(&mut hasher);
            ctxs[index].tag().hash(&mut hasher);
            revealed(span).hash(&mut hasher);
            typography.body.size().to_bits().hash(&mut hasher);
            typography.code.size().to_bits().hash(&mut hasher);
            hasher.finish()
        })
        .collect();
    let guesses: Rc<[Guess]> = source
        .ranges
        .iter()
        .enumerate()
        .map(|(index, span)| {
            let kind = kind_of(&lines[index], &ctxs[index], revealed(span));
            Guess {
                chars: span.len(),
                line: px(metrics(kind, &typography).1),
                rows: 0,
                extra: px(0.0),
                indent: px(2.0 * CODE_PADDING_X),
            }
        })
        .collect();
    let gaps: Rc<[Pixels]> = vec![px(0.0); ranges.len()].into();
    let mut kept: Vec<usize> = keep.to_vec();
    if let Some(selection) = selection {
        kept.push(source.line_of(selection.head.offset));
        kept.push(source.line_of(selection.anchor.offset));
    }
    layouts.prune(&keys);
    let code = source.code.clone();
    let sink = layouts.clone();
    let column = Column {
        layouts: layouts.clone(),
        keys,
        hidden,
        gaps,
        guesses,
        keep: kept,
        scroll: scroll.cloned(),
        item_of: {
            let ranges = ranges.clone();
            Rc::new(move |at| ranges.partition_point(|line| line.end < at.offset))
        },
        build: Box::new(move |index, window, _| {
            let span = ranges[index].clone();
            let mut deco = decorate(&code[span.clone()], &ctxs[index], revealed(&span));
            resolve_hits(&mut deco.hits, &definitions);
            line_element(
                deco,
                span,
                &paint.hollow(!window.is_window_active()),
                &theme,
                &typography,
                highlight,
                Some(&sink),
                opacity(index),
                &base,
            )
        }),
    };
    div()
        .flex()
        .flex_col()
        .py(px(CODE_PADDING_Y))
        .child(column)
        .into_any_element()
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
        assert_eq!(callout.text, "▎ Warning Careful now");
        assert_eq!(callout.band, Band::Callout);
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
        assert_eq!(decorate(lines[0], &ctxs[0], false).text, "rust");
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
        assert_eq!(header.text, "Name      │ Age");
        assert!(
            header
                .runs
                .iter()
                .all(|(_, style)| style.bold || style.ink == Ink::Faint)
        );
        let delim = decorate(lines[1], &ctxs[1], false);
        assert!(delim.text.chars().all(|c| c == '─'));
        let row = decorate(lines[2], &ctxs[2], false);
        assert_eq!(row.text, "Bo        │ 7");
        assert_eq!(decorate(lines[3], &ctxs[3], false).text, "Alexander │ 42");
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
        assert_eq!(ctxs[0], Ctx::FrontDelimiter);
        assert_eq!(ctxs[1], Ctx::Frontmatter);
        assert_eq!(ctxs[2], Ctx::FrontDelimiter);
        assert_eq!(ctxs[3], Ctx::MathOpen);
        assert_eq!(decorate(lines[3], &ctxs[3], false).kind, Kind::Collapsed);
        assert_eq!(ctxs[6], Ctx::Normal);
        // A `---` that is not at the top is a rule.
        let lines = ["text", "---"];
        assert_eq!(contexts(&lines)[1], Ctx::Normal);
    }

    #[test]
    fn callout_bodies_are_banded() {
        let lines = ["> [!note] Title", "> body", "", "after"];
        let ctxs = contexts(&lines);
        assert_eq!(ctxs[1], Ctx::CalloutBody);
        assert_eq!(decorate(lines[1], &ctxs[1], false).band, Band::Callout);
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
        assert_eq!(paint("claim[^1] here").text, "claim1 here");
        assert_eq!(paint("[^1]: the note").text, "1 the note");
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
}
