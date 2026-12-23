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
use ui::input::overdraw::Layers;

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
            revealed,
        }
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
        }
    }
}

/// Where a line sits in the document, for the decorations a line cannot
/// decide alone: a `#` inside a fence is code, a pipe row is a table only
/// under its delimiter row.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Ctx {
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
struct TableShape {
    widths: Vec<usize>,
    aligns: Vec<Align>,
}

impl TableShape {
    fn align(&self, column: usize) -> Align {
        self.aligns.get(column).copied().unwrap_or_default()
    }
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
            let shape = Rc::new(TableShape {
                widths: table_widths(lines, &rows),
                aligns: table_aligns(lines[ix + 1]),
            });
            out.push(Ctx::TableHeader(shape.clone()));
            out.push(Ctx::TableDelim);
            for row in 0..rows.len() - 1 {
                out.push(Ctx::TableRow(shape.clone(), row));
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
        Ctx::TableHeader(shape) => {
            table_line(&mut b, line, shape, true);
            (Kind::Body, Band::None)
        }
        Ctx::TableRow(shape, _) => {
            table_line(&mut b, line, shape, false);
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
        Ctx::TableHeader(_) | Ctx::TableDelim | Ctx::TableRow(..) => Kind::Body,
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

/// Decorations kept between frames, by line text, context and reveal.
/// A frame rebuilds only the lines the column shows, but it rebuilds
/// them every frame — scrolling, the caret blink, a keystroke elsewhere
/// — and decoration is the expensive half of a line element. Keyed by
/// content, so typing in one line redecorates that line (and any table
/// row whose column widths moved) and nothing else. Bounded: cleared
/// wholesale when full, like the spellcheck word cache.
const DECO_CACHE_MAX: usize = 16_384;

thread_local! {
    static DECO_CACHE: RefCell<HashMap<(u64, u64, bool), Deco>> =
        RefCell::new(HashMap::new());
    /// Cache hits/misses, for the perf harness and its test.
    static DECO_STATS: RefCell<(usize, usize)> = const { RefCell::new((0, 0)) };
}

/// [`decorate`], through the cache.
fn decorate_cached(line: &str, ctx: &Ctx, revealed: bool) -> Deco {
    let mut hasher = DefaultHasher::new();
    line.hash(&mut hasher);
    let key = (hasher.finish(), ctx.tag(), revealed);
    if let Some(deco) = DECO_CACHE.with(|cache| cache.borrow().get(&key).cloned()) {
        DECO_STATS.with(|stats| stats.borrow_mut().0 += 1);
        return deco;
    }
    DECO_STATS.with(|stats| stats.borrow_mut().1 += 1);
    let deco = decorate(line, ctx, revealed);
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
    let ctxs = contexts(&lines);
    for (line, ctx) in lines.iter().zip(&ctxs) {
        let span = at..at + line.len();
        at = span.end + 1;
        if !matches!(
            ctx,
            Ctx::Normal | Ctx::CalloutBody | Ctx::TableHeader(_) | Ctx::TableRow(..)
        ) {
            continue;
        }
        let deco = decorate_cached(line, ctx, false);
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
    let ctxs = contexts(&lines);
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
            Some(done) => {
                b.replace(
                    src,
                    at..item.content,
                    if done { "☑ " } else { "☐ " },
                    Style {
                        ink: Ink::Accent,
                        ..base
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
/// number, and for a task whether it is done.
struct Item {
    content: usize,
    ordered: bool,
    task: Option<bool>,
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
            task = Some(done);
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
            b.verbatim(
                src,
                at + 2..at + close,
                Style {
                    ink: Ink::Accent,
                    ..base
                },
            );
            b.hide(src, at + close..at + close + 1, base);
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

/// `[label](url)`: the label, underlined, its marks still read.
fn link(b: &mut Builder, src: &str, at: usize, end: usize, base: Style) -> Option<usize> {
    let (label, after_label) = bracket(src, at, end)?;
    let after = destination(src, after_label, end)?;
    let style = Style {
        underline: true,
        ..base
    };
    b.hide(src, at..label.start, style);
    inline(b, src, label.clone(), style);
    b.hide(src, label.end..after, style);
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
    if b.revealed {
        b.hide(src, at..alt.start, style);
        b.verbatim(src, alt.clone(), base);
        b.hide(src, alt.end..after, style);
    } else {
        let label = &src[alt];
        let display = if label.is_empty() {
            "🖼".to_string()
        } else {
            format!("🖼 {label}")
        };
        b.replace(src, at..after, &display, style);
    }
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
    match src[content.clone()].find('|') {
        Some(pipe) => {
            let label = content.start + pipe + 1..content.end;
            b.hide(src, content.start..label.start, style);
            inline(b, src, label, style);
        }
        None => inline(b, src, content.clone(), style),
    }
    b.hide(src, close..close + 2, style);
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
    } else {
        let style = Style {
            ink: Ink::Accent,
            ..base
        };
        b.hide(src, at..content.start, style);
        b.verbatim(src, content.start..name_end, style);
        b.hide(src, name_end..close + 2, style);
    }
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
    b.verbatim(src, at + 1..close, style);
    b.hide(src, close..close + 1, style);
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
    if name.is_empty() || name.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let after = at + 1 + name.len();
    b.verbatim(
        src,
        at..after,
        Style {
            ink: Ink::Accent,
            ..base
        },
    );
    Some(after)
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
                px(2.0),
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
        Kind::Heading(level) => typography.heading(level),
        Kind::Code => typography.code,
        // A collapsed delimiter: a sliver of band, no text.
        Kind::Collapsed => return (6.0, 6.0, FontWeight::NORMAL),
    };
    (metrics.size(), metrics.line_height(), metrics.weight)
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
    with_underlines(runs, underlines)
}

/// One decorated line as an element: its shown text with runs resolved
/// against the theme, the canvas under it recording its layout with its
/// [`Shown`] pairs and painting the washes, the canvas over it painting the
/// caret. `span` is the line's slice of the whole source.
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
) -> AnyElement {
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
) -> AnyElement {
    let (size, line_height, base_weight) = metrics(deco.kind, typography);
    let shown = deco.shown();
    let underlines = paint.underlines_for(&span, &shown);
    let runs = runs_for(&deco, theme, base_weight, highlight, &underlines);
    let styled = StyledText::new(SharedString::from(deco.text)).with_runs(runs.clone());
    let layout = styled.layout().clone();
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
            }
            paint.paint_under(&span, &shown, &layout, align, window);
        },
    )
    .absolute()
    .size_full();
    let text = div().relative().child(underlay).child(styled).child(over);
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
        Band::Callout => line.bg(theme.accent.opacity(0.08)),
    };
    line.child(text).into_any_element()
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
/// it: line contexts and table groups depend only on the text, height
/// keys and guesses also on the reveal and the type size. A frame
/// that changes none of those — scrolling, the caret blink, typing
/// within the revealed line — reuses the lot instead of rescanning
/// the document; a keystroke rebuilds the context pass (one linear
/// scan) but redecorates only the lines whose text or context moved,
/// through [`decorate_cached`].
#[derive(Clone)]
pub(super) struct LiveFrame {
    generation: u64,
    typo_key: u64,
    gutter_bits: u32,
    ctxs: Rc<[Ctx]>,
    groups: Rc<[TableGroup]>,
    /// The table group each line belongs to, if any.
    group_of: Rc<[Option<usize>]>,
    reveal_lines: Option<Range<usize>>,
    keys: Rc<[u64]>,
    guesses: Rc<[Guess]>,
    gaps: Rc<[Pixels]>,
    hidden: Rc<[bool]>,
}

fn typo_key(typography: &Typography) -> u64 {
    let mut hasher = DefaultHasher::new();
    typography.body.size().to_bits().hash(&mut hasher);
    typography.body.line_height().to_bits().hash(&mut hasher);
    typography.code.size().to_bits().hash(&mut hasher);
    typography.code.line_height().to_bits().hash(&mut hasher);
    for level in 1..=6 {
        typography
            .heading(level)
            .line_height()
            .to_bits()
            .hash(&mut hasher);
    }
    hasher.finish()
}

/// The frame tables for `source` as it stands, from its cache where
/// the text, type size, gutter and revealed lines are unchanged.
fn live_frame(
    source: &SourceText,
    reveal: &Option<Range<usize>>,
    typography: &Typography,
    gutter_width: f32,
) -> LiveFrame {
    let code: &str = &source.code;
    let reveal_lines = reveal
        .as_ref()
        .map(|range| source.line_of(range.start)..source.line_of(range.end) + 1);
    let typo = typo_key(typography);
    {
        let held = source.live.borrow();
        if let Some(frame) = held.as_ref()
            && frame.generation == source.generation()
            && frame.typo_key == typo
            && frame.gutter_bits == gutter_width.to_bits()
            && frame.reveal_lines == reveal_lines
        {
            return frame.clone();
        }
    }
    let lines: Vec<&str> = source
        .ranges
        .iter()
        .map(|range| &code[range.clone()])
        .collect();
    // Contexts and groups survive a reveal-only change.
    let (ctxs, groups, group_of) = {
        let held = source.live.borrow();
        match held.as_ref() {
            Some(frame) if frame.generation == source.generation() => (
                frame.ctxs.clone(),
                frame.groups.clone(),
                frame.group_of.clone(),
            ),
            _ => {
                let ctxs: Rc<[Ctx]> = contexts(&lines).into();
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
                (ctxs, groups.into(), group_of.into())
            }
        }
    };
    let revealed = |index: usize| {
        reveal_lines
            .as_ref()
            .is_some_and(|range| range.contains(&index))
    };
    let hidden: Rc<[bool]> = (0..lines.len())
        .map(|index| group_of[index].is_some_and(|group| groups[group].lines.start != index))
        .collect();
    let keys: Rc<[u64]> = source
        .ranges
        .iter()
        .enumerate()
        .map(|(index, _span)| {
            let mut hasher = DefaultHasher::new();
            "live".hash(&mut hasher);
            // A table paints at its header's item: its height key
            // carries every row, so editing any cell remeasures.
            match group_of[index] {
                Some(group) if groups[group].lines.start == index => {
                    for line in groups[group].lines.clone() {
                        source.hashes[line].hash(&mut hasher);
                        revealed(line).hash(&mut hasher);
                    }
                }
                _ => {
                    source.hashes[index].hash(&mut hasher);
                    revealed(index).hash(&mut hasher);
                }
            }
            ctxs[index].tag().hash(&mut hasher);
            typo.hash(&mut hasher);
            hasher.finish()
        })
        .collect();
    let body_line = typography.body.line_height();
    let guesses: Rc<[Guess]> = source
        .ranges
        .iter()
        .enumerate()
        .map(|(index, span)| match group_of[index] {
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
                    // Cell padding above and below each row, plus the
                    // header divider.
                    extra: px(rows as f32 * 2.0 * TABLE_CELL_PAD_Y + 2.0),
                    indent: px(gutter_width + 2.0 * CODE_PADDING_X),
                }
            }
            _ => {
                let kind = kind_of(&lines[index], &ctxs[index], revealed(index));
                Guess {
                    chars: span.len(),
                    line: px(metrics(kind, typography).1),
                    rows: 0,
                    extra: px(0.0),
                    indent: px(gutter_width + 2.0 * CODE_PADDING_X),
                }
            }
        })
        .collect();
    let frame = LiveFrame {
        generation: source.generation(),
        typo_key: typo,
        gutter_bits: gutter_width.to_bits(),
        ctxs,
        groups,
        group_of,
        reveal_lines,
        keys,
        guesses,
        gaps: vec![px(0.0); lines.len()].into(),
        hidden,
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
    revealed: &dyn Fn(&Range<usize>) -> bool,
    paint: &LiveRowPaint,
    theme: &Theme,
    typography: &Typography,
    highlight: crate::HighlightPaint,
    layouts: Option<&BlockLayouts>,
    opacity: f32,
    gutter: Option<&Gutter>,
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
                        .h(px(2.0))
                        .w_full()
                        .bg(theme.text_faint)
                        .into_any_element(),
                );
            }
            _ if revealed(&span) => {
                numbers.push((index, body.line_height()));
                let deco = decorate_cached(line, &ctxs[index], true);
                rows.push(
                    div()
                        .bg(theme.accent.opacity(0.04))
                        .child(line_element(
                            deco, span, paint, theme, typography, highlight, layouts, 1.0,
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
                    row = row.border_b(px(1.0)).border_color(theme.border_faint);
                }
                for col in 0..columns {
                    let mut cell_el = div()
                        .flex_grow(weights[col])
                        .flex_shrink(weights[col])
                        .flex_basis(px(0.0))
                        .min_w(px(minimums[col]))
                        .px(px(CODE_PADDING_X))
                        .py(px(TABLE_CELL_PAD_Y))
                        .text_size(px(body.size()))
                        .line_height(px(body.line_height()));
                    if col > 0 {
                        cell_el = cell_el.border_l(px(1.0)).border_color(theme.border_faint);
                    }
                    if let Some(cell) = cells.get(col) {
                        let trimmed = trim_range(line, cell.clone());
                        let deco = cell_deco(line, trimmed.clone(), header);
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
        .rounded(px(6.0))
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
    deco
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
        line_numbers,
        ..
    } = editing;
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
        base: None,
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
    let mut style = cx.source_style();
    if let Some(line_numbers) = line_numbers {
        style.line_numbers = line_numbers;
    }
    let gutter = Gutter::new(&style, source.ranges.len(), &typography, &theme);
    let frame = live_frame(source, &reveal, &typography, gutter.width());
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
    let ctxs = frame.ctxs.clone();
    let groups = frame.groups.clone();
    let group_of = frame.group_of.clone();

    // One column item: a table grid at its header line, else the line.
    let build_item = {
        let ranges = ranges.clone();
        let ctxs = ctxs.clone();
        let groups = groups.clone();
        let group_of = group_of.clone();
        let revealed = revealed.clone();
        let opacity = opacity.clone();
        move |index: usize,
              code: &str,
              paint: &LiveRowPaint,
              theme: &Theme,
              layouts: Option<&BlockLayouts>,
              gutter: &Gutter|
              -> AnyElement {
            if let Some(group) = group_of[index]
                && groups[group].lines.start == index
            {
                return table_element(
                    &groups[group],
                    code,
                    &ranges,
                    &ctxs,
                    &revealed,
                    paint,
                    theme,
                    &typography,
                    highlight,
                    layouts,
                    opacity(index),
                    Some(gutter),
                );
            }
            let span = ranges[index].clone();
            let deco = decorate_cached(&code[span.clone()], &ctxs[index], revealed(&span));
            let line = line_element(
                deco,
                span,
                paint,
                theme,
                &typography,
                highlight,
                layouts,
                opacity(index),
            );
            gutter.row(index, line)
        }
    };

    let Some(layouts) = layouts else {
        let items = (0..ranges.len())
            .filter(|index| !frame.hidden[*index])
            .map(|index| build_item(index, code, &paint, &theme, None, &gutter))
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
    // lines are hidden items: the grid at the header carries them.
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
        build: Box::new(move |index, window, _| {
            build_item(
                index,
                &code,
                &paint.hollow(!window.is_window_active()),
                &theme,
                Some(&sink),
                &gutter,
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

/// The column item painting `line`: its table's header, or itself.
fn item_of_line(frame: &LiveFrame, line: usize) -> usize {
    match frame.group_of.get(line).copied().flatten() {
        Some(group) => frame.groups[group].lines.start,
        None => line,
    }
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
        let first = decorate_cached(line, &Ctx::Normal, false);
        let second = decorate_cached(line, &Ctx::Normal, false);
        assert_eq!(first.text, second.text);
        let after = DECO_STATS.with(|stats| *stats.borrow());
        assert_eq!(after.1, before.1 + 1, "one miss");
        assert_eq!(after.0, before.0 + 1, "one hit");
        // A different reveal is a different decoration.
        assert_eq!(decorate_cached(line, &Ctx::Normal, true).text, line);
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
            decorate_cached(line, ctx, false);
        }
        best("decorate 60 visible (cached)", 200, &mut || {
            lines[..60]
                .iter()
                .zip(&ctxs)
                .map(|(line, ctx)| decorate_cached(line, ctx, false).text.len())
                .sum()
        });
        let prose = live_prose_ranges(&text);
        best("prose ranges (spellcheck, cached)", 50, &mut || {
            live_prose_ranges(&text).len()
        });
        println!("prose segments: {}", prose.len());
    }
}
