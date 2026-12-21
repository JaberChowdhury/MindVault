//! The document model.
//!
//! A [`Doc`] is a **flat** list of [`Block`]s with an indent level, not a
//! nested tree. That is Notion's model rather than CommonMark's, and it is the
//! decision the rest of this crate hangs off: editing a flat list means Enter
//! splits, Backspace merges, and Tab indents — all list operations. On a
//! nested tree "the previous block" is a traversal and every edit is a
//! restructure.
//!
//! The trade is that arbitrarily nested CommonMark does not survive a round
//! trip: a quote inside a quote flattens to one. Notion has the same
//! limitation. What is guaranteed is [`crate::serialize`]'s fixed point —
//! parse, serialize, parse again, and the document is unchanged — so an
//! edit/save cycle never drifts.

use std::{
    collections::{HashMap, HashSet},
    fmt,
    ops::{Deref, DerefMut, Range},
    sync::Arc,
};

/// A markdown document: blocks in document order.
///
/// Cloning a document copies no block: each is shared until one of the copies
/// changes it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Doc {
    pub blocks: Vec<SharedBlock>,
}

/// A [`Block`] shared between the documents holding it. Reaching it mutably
/// copies it first when another document holds it too, so a write through
/// `DerefMut` copies the block even where it changes nothing.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct SharedBlock(Arc<Block>);

impl SharedBlock {
    /// Whether `self` and `other` are one block, not two equal ones.
    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl From<Block> for SharedBlock {
    fn from(block: Block) -> Self {
        Self(Arc::new(block))
    }
}

impl From<SharedBlock> for Block {
    /// The block, copied only when another document still holds it.
    fn from(shared: SharedBlock) -> Self {
        Arc::unwrap_or_clone(shared.0)
    }
}

impl PartialEq<Block> for SharedBlock {
    fn eq(&self, other: &Block) -> bool {
        *self.0 == *other
    }
}

impl Deref for SharedBlock {
    type Target = Block;

    fn deref(&self) -> &Block {
        &self.0
    }
}

impl DerefMut for SharedBlock {
    fn deref_mut(&mut self) -> &mut Block {
        Arc::make_mut(&mut self.0)
    }
}

impl fmt::Debug for SharedBlock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl Doc {
    /// The run of `self`'s blocks that `new` replaces, and the run of `new`'s
    /// that replaces it: what lies between the longest runs of blocks the two
    /// share at either end. Both are empty when the documents are equal.
    pub fn replaced_run(&self, new: &Doc) -> (Range<usize>, Range<usize>) {
        let (was, now) = (&self.blocks, &new.blocks);
        let p = was.iter().zip(now).take_while(|(a, b)| a == b).count();
        let room = was.len().min(now.len()) - p;
        let q = was
            .iter()
            .rev()
            .zip(now.iter().rev())
            .take(room)
            .take_while(|(a, b)| a == b)
            .count();
        (p..was.len() - q, p..now.len() - q)
    }

    /// Make each run of ordered items consecutive.
    ///
    /// Markdown honours only the *first* number in a list — `1.` followed by `9.`
    /// renders as 1, 2. Two source lists that used different delimiters (`1.` then
    /// `9)`) are separate lists, but a flat document has no list identity to
    /// preserve, so they serialize as one and the second item's number would move
    /// on the next read. Deciding it here means the document already holds what the
    /// next parse would produce.
    pub(crate) fn renumber(&mut self) {
        // The number owed to the next ordered item at each indent level. A run
        // survives blocks nested under it and ends at anything else.
        let mut expected: Vec<Option<u64>> = Vec::new();
        let mut runs = Runs::default();
        let mut above: Option<Run> = None;
        for block in &mut self.blocks {
            let indent = block.indent as usize;
            let run = runs.next(block.quote.clone(), block.indent);
            // A list on the other side of a quote's `>` is another list.
            if run.is_none_or(|run| run.first) {
                let edge = [above, run]
                    .into_iter()
                    .flatten()
                    .map(|run| run.level as usize)
                    .min();
                if let Some(edge) = edge {
                    expected.truncate(edge);
                }
            }
            above = run;
            expected.truncate(indent + 1);
            expected.resize(indent + 1, None);

            let BlockKind::Ordered { number, .. } = block.kind else {
                expected[indent] = None;
                continue;
            };
            let owed = expected[indent].unwrap_or(number);
            if owed != number
                && let BlockKind::Ordered { number, .. } = &mut block.kind
            {
                *number = owed;
            }
            expected[indent] = Some(owed.saturating_add(1));
        }
    }

    /// Each heading's anchor and its block, in document order. A slug already
    /// taken by an earlier heading gets `-1`, `-2`, … as on GitHub.
    pub fn anchors(&self) -> Vec<(String, usize)> {
        let mut taken = HashSet::new();
        // The first suffix not yet tried for each slug, so a title repeated n
        // times costs n probes rather than n².
        let mut next: HashMap<String, usize> = HashMap::new();
        self.blocks
            .iter()
            .enumerate()
            .filter_map(|(ix, block)| match &block.kind {
                BlockKind::Heading { text, .. } => Some((slug(&text.text), ix)),
                _ => None,
            })
            .map(|(base, ix)| {
                let from = next.get(&base).copied().unwrap_or(0);
                let (n, anchor) = (from..)
                    .map(|n| match n {
                        0 => (n, base.clone()),
                        n => (n, format!("{base}-{n}")),
                    })
                    .find(|(_, anchor)| !taken.contains(anchor))
                    .expect("an unbounded run of suffixes");
                next.insert(base, n + 1);
                taken.insert(anchor.clone());
                (anchor, ix)
            })
            .collect()
    }
}

/// The anchor GitHub gives a heading: lowercased, punctuation dropped but for
/// `-` and `_`, each space a `-`.
pub fn slug(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .filter_map(|c| match c {
            ' ' => Some('-'),
            '-' | '_' => Some(c),
            c if c.is_alphanumeric() => Some(c),
            _ => None,
        })
        .collect()
}

/// One block, and how deeply it is nested.
///
/// `indent` obeys one invariant, established by the parser and relied on by
/// the serializer: the first block is at 0, and no block is more than one
/// level deeper than the block before it. A document that satisfies it always
/// serializes to markdown that parses back to the same indents.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Block {
    pub kind: BlockKind,
    pub indent: u8,
    /// The blockquote the block sits in, or `None` outside one. Adjacent
    /// quoted blocks form one blockquote — see [`quote_runs`].
    pub quote: Option<Quoted>,
}

/// A block's place in a blockquote.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct Quoted {
    /// The callout the blockquote opens with — see [`Callout`]. A GFM alert
    /// is the five-kind subset of the same spelling.
    pub alert: Option<Callout>,
}

/// Where a quoted block falls in its blockquote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Run {
    /// The indent the `>` is written at: the indent of the run's first block.
    pub level: u8,
    pub first: bool,
}

/// Each block's place in a blockquote, or `None` for an unquoted block.
///
/// A quoted block continues the run before it when it carries the same
/// [`Quoted`] and sits no shallower than the run's level. Anything else starts
/// a new run at its own indent.
pub(crate) fn quote_runs(
    blocks: impl IntoIterator<Item = (Option<Quoted>, u8)>,
) -> Vec<Option<Run>> {
    let mut runs = Runs::default();
    blocks
        .into_iter()
        .map(|(quote, indent)| runs.next(quote, indent))
        .collect()
}

/// [`quote_runs`] one block at a time.
#[derive(Default)]
pub(crate) struct Runs {
    open: Option<(Quoted, u8)>,
}

impl Runs {
    pub fn next(&mut self, quote: Option<Quoted>, indent: u8) -> Option<Run> {
        let Some(quote) = quote else {
            self.open = None;
            return None;
        };
        match &self.open {
            Some((current, level)) if *current == quote && indent >= *level => Some(Run {
                level: *level,
                first: false,
            }),
            _ => {
                self.open = Some((quote, indent));
                Some(Run {
                    level: indent,
                    first: true,
                })
            }
        }
    }
}

impl From<BlockKind> for Block {
    fn from(kind: BlockKind) -> Self {
        Self::new(kind)
    }
}

impl Block {
    pub fn new(kind: BlockKind) -> Self {
        Self::at(kind, 0)
    }

    pub fn at(kind: BlockKind, indent: u8) -> Self {
        Self {
            kind,
            indent,
            quote: None,
        }
    }

    pub fn quoted(self, quote: Quoted) -> Self {
        Self {
            quote: Some(quote),
            ..self
        }
    }

    /// One of the block's editable texts. `None` when the block has no such
    /// part — every block is atomic to some [`Part`], and bookmarks and rules
    /// are atomic to all of them.
    pub fn text_at(&self, part: Part) -> Option<&Text> {
        match (&self.kind, part) {
            (
                BlockKind::Paragraph(text)
                | BlockKind::Heading { text, .. }
                | BlockKind::Bullet(text)
                | BlockKind::Ordered { text, .. }
                | BlockKind::Task { text, .. }
                | BlockKind::FootnoteDefinition { text, .. },
                Part::Body,
            ) => Some(text),
            (BlockKind::Code { code, .. }, Part::Code) => Some(code),
            (BlockKind::Math { tex }, Part::Code) => Some(tex),
            (BlockKind::Image { alt, .. }, Part::Caption) => Some(alt),
            (BlockKind::Table { header, .. }, Part::Cell { row: 0, column }) => header.get(column),
            (BlockKind::Table { rows, .. }, Part::Cell { row, column }) => {
                rows.get(row - 1)?.get(column)
            }
            _ => None,
        }
    }

    pub fn text_at_mut(&mut self, part: Part) -> Option<&mut Text> {
        match (&mut self.kind, part) {
            (
                BlockKind::Paragraph(text)
                | BlockKind::Heading { text, .. }
                | BlockKind::Bullet(text)
                | BlockKind::Ordered { text, .. }
                | BlockKind::Task { text, .. }
                | BlockKind::FootnoteDefinition { text, .. },
                Part::Body,
            ) => Some(text),
            (BlockKind::Code { code, .. }, Part::Code) => Some(code),
            (BlockKind::Math { tex }, Part::Code) => Some(tex),
            (BlockKind::Image { alt, .. }, Part::Caption) => Some(alt),
            (BlockKind::Table { header, .. }, Part::Cell { row: 0, column }) => {
                header.get_mut(column)
            }
            (BlockKind::Table { rows, .. }, Part::Cell { row, column }) => {
                rows.get_mut(row - 1)?.get_mut(column)
            }
            _ => None,
        }
    }

    /// Every part a caret can sit in, in document order.
    pub fn parts(&self) -> Vec<Part> {
        match &self.kind {
            BlockKind::Paragraph(_)
            | BlockKind::Heading { .. }
            | BlockKind::Bullet(_)
            | BlockKind::Ordered { .. }
            | BlockKind::Task { .. }
            | BlockKind::FootnoteDefinition { .. } => vec![Part::Body],
            BlockKind::Code { .. } | BlockKind::Math { .. } => vec![Part::Code],
            BlockKind::Image { .. } => vec![Part::Caption],
            BlockKind::Table { header, rows, .. } => {
                let mut parts = Vec::new();
                if !header.is_empty() {
                    parts.extend((0..header.len()).map(|column| Part::Cell { row: 0, column }));
                }
                for (ix, row) in rows.iter().enumerate() {
                    parts.extend((0..row.len()).map(|column| Part::Cell {
                        row: ix + 1,
                        column,
                    }));
                }
                parts
            }
            BlockKind::Bookmark { .. }
            | BlockKind::LinkDefinition { .. }
            | BlockKind::Rule
            | BlockKind::Html(_) => Vec::new(),
        }
    }

    /// Whether the block is a blank paragraph: the empty line an editor leaves
    /// behind, which markdown has no way to write down. The empty body of an
    /// alert is not one: `> [!TIP]` writes down and reads back.
    pub(crate) fn blank(&self) -> bool {
        matches!(&self.kind, BlockKind::Paragraph(text) if text.is_empty() && text.marks.is_empty())
            && !self
                .quote
                .as_ref()
                .is_some_and(|quote| quote.alert.is_some())
    }

    /// Whether what the block paints past its parts holds no caret — a picture,
    /// a card, a line. What a selection has to wash for itself, since there is
    /// no text under it to carry the highlight.
    pub fn opaque(&self) -> bool {
        matches!(
            self.kind,
            BlockKind::Image { .. }
                | BlockKind::Bookmark { .. }
                | BlockKind::LinkDefinition { .. }
                | BlockKind::Rule
                | BlockKind::Html(_)
                | BlockKind::Math { .. }
        )
    }
}

/// Which of a block's texts a caret sits in.
///
/// A block has one kind of part and never a mix — prose blocks have a body, a
/// code block has its code, a table has cells — so this is a coordinate rather
/// than a path, and the model stays flat. The ordering is document order, which
/// is what makes a [`crate::Cursor`] comparable and therefore what makes a
/// selection a range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Part {
    #[default]
    Body,
    Code,
    /// An image's caption, which is also its alt text.
    Caption,
    /// Row 0 is the header row; row `n` is `rows[n - 1]`.
    Cell {
        row: usize,
        column: usize,
    },
}

/// The block vocabulary. Closed by design — a consumer that needs a block of
/// its own is a reason to widen this enum rather than to grow an extension
/// system.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum BlockKind {
    Paragraph(Text),
    Heading {
        /// 1–6.
        level: u8,
        text: Text,
    },
    Bullet(Text),
    Ordered {
        /// The rendered number. Stored rather than derived so a list starting
        /// at 3 survives the round trip.
        number: u64,
        text: Text,
    },
    Task {
        checked: bool,
        text: Text,
    },
    /// The code carries a [`Text`] like every other editable region, so one
    /// accessor and one edit path cover the whole document. Its marks are
    /// unreachable rather than forbidden: nothing that writes here creates one.
    Code {
        language: Option<String>,
        code: Text,
        /// The height a painted fence stands at, in whole pixels, from a drag
        /// off its handle in `bezel-editor`. `None` is the block's own height.
        /// Spelled as the info string's second word: ` ```mermaid 360 `.
        height: Option<u32>,
    },
    /// Display math: `$$…$$` alone in its paragraph. The TeX is a [`Text`]
    /// in [`Part::Code`] — the same editable region a fence's code is, so
    /// the caret, selection and undo machinery need no new coordinate, and
    /// the paint can hand the source back while the caret is inside, the
    /// way it does for a painted fence. Surrounding whitespace is not part
    /// of the TeX: `$$ x $$` and `$$\nx\n$$` are the same block, and the
    /// serializer spells it `$$x$$` (or with newlines when the TeX has
    /// them). The bytes on disk are preserved exactly until the block is
    /// edited — that is [`crate::Synced`]'s job, as for every block.
    Math {
        tex: Text,
    },
    /// The caption is the alt text — markdown has one slot, and a reader that
    /// cannot see the picture reads the same words. Like [`BlockKind::Code`]'s,
    /// its marks are unreachable rather than forbidden.
    Image {
        url: String,
        alt: Text,
        /// A drag off the handle in `bezel-editor`, in whole pixels — `None` is
        /// the natural width. `u32` rather than a float: this derives `Eq`, and
        /// a `f32` cannot because of NaN. Spelled `![alt|480](url)`, which
        /// leaves the title slot to say what a title says.
        width: Option<u32>,
        /// The title written with it, inline or in its definition.
        title: Option<String>,
        /// Written by reference — `![alt][img]` — and which spelling.
        /// `url` and `title` still hold what the definition said, so the
        /// picture paints and opens without resolving the label; the
        /// definition itself is a [`BlockKind::LinkDefinition`] of its own.
        reference: Option<Reference>,
    },
    /// A link with a block to itself, painted richly. Atomic on purpose:
    /// everything it shows past the URL comes from [`crate::app::preview`], so there
    /// is nothing here for a caret to edit.
    ///
    /// [`Form`] picks a card or a card with its picture across the width;
    /// [`Form::Chip`] paints as the card. A chip is a [`Mark::Mention`], on a
    /// line of its own or not.
    Bookmark {
        url: String,
        form: Form,
    },
    Table {
        align: Vec<Align>,
        header: Vec<Text>,
        rows: Vec<Vec<Text>>,
    },
    /// A footnote definition: `[^label]: text`. The first paragraph is the
    /// block's own text; anything after it — a second paragraph, a list, a
    /// fence — is a child block one indent deeper, the way a list item's
    /// continuation is, and is written indented under the definition.
    FootnoteDefinition {
        label: String,
        text: Text,
    },
    /// A link reference definition: `[label]: url "title"`. Atomic, like a
    /// bookmark: everything it says is in its spelling, and the spelling is
    /// edited in source. It stands where it was written, used or not —
    /// dropping an unused one is how a save loses a definition another note
    /// (or a later edit) was about to use.
    LinkDefinition {
        label: String,
        url: String,
        title: Option<String>,
    },
    Rule,
    /// A raw HTML block, kept exactly as written (modulo the blank lines
    /// around it) and painted only through the safe subset in
    /// [`crate::raw_html`]: a `<details>`, a `<div>` of markdown, a table.
    /// Anything else — a `<script>`, an unknown element — is preserved for
    /// the round trip and painted inert; nothing here ever executes.
    /// Atomic: its source is edited in source mode, not block by block.
    Html(String),
}

/// A GFM alert's kind — the five `[!NOTE]`-style markers GitHub spells.
/// Obsidian callouts are the wider set; see [`Callout`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QuoteKind {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

impl QuoteKind {
    /// The marker line, bracket to bracket.
    pub fn marker(self) -> &'static str {
        match self {
            Self::Note => "[!NOTE]",
            Self::Tip => "[!TIP]",
            Self::Important => "[!IMPORTANT]",
            Self::Warning => "[!WARNING]",
            Self::Caution => "[!CAUTION]",
        }
    }

    /// What the alert calls itself where it is painted.
    pub fn label(self) -> &'static str {
        match self {
            Self::Note => "Note",
            Self::Tip => "Tip",
            Self::Important => "Important",
            Self::Warning => "Warning",
            Self::Caution => "Caution",
        }
    }

    /// The callout type name, lowercased: `note`, `tip`, …
    pub fn name(self) -> &'static str {
        match self {
            Self::Note => "note",
            Self::Tip => "tip",
            Self::Important => "important",
            Self::Warning => "warning",
            Self::Caution => "caution",
        }
    }
}

impl From<QuoteKind> for Callout {
    fn from(kind: QuoteKind) -> Self {
        Self::new(kind.name())
    }
}

/// An Obsidian callout: the `[!type]` a blockquote opens with, an optional
/// fold marker (`-` starts collapsed, `+` starts expanded, both foldable),
/// and an optional title on the same line.
///
/// The type is kept as a lowercased string rather than a closed enum,
/// because Obsidian's set is open: a vault's CSS may define `[!recipe]`
/// and the file must survive a save here even where this build has no
/// colour or icon of its own for it. [`Callout::icon_name`] and the
/// renderer's colour fall back for unknown types instead of dropping them.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Callout {
    /// The type as written, lowercased: `note`, `faq`, `my-type`.
    pub kind: String,
    /// The title after the marker, when one was written. `None` paints the
    /// type's own label; `Some("")` is an explicitly empty title, which
    /// Obsidian paints as no title at all.
    pub title: Option<String>,
    /// `Some(true)` for `[!note]-` (foldable, starts collapsed),
    /// `Some(false)` for `[!note]+` (foldable, starts expanded), `None`
    /// for a callout that does not fold.
    pub fold: Option<bool>,
}

impl Callout {
    /// A plain callout of `kind`, no title, not foldable.
    pub fn new(kind: impl Into<String>) -> Self {
        Self {
            kind: kind.into().to_ascii_lowercase(),
            title: None,
            fold: None,
        }
    }

    /// Whether this callout folds at all.
    pub fn foldable(&self) -> bool {
        self.fold.is_some()
    }

    /// Whether it starts collapsed (`[!note]-`).
    pub fn starts_collapsed(&self) -> bool {
        self.fold == Some(true)
    }

    /// The GFM kind this is, when it is one of the five GitHub spells.
    pub fn gfm(&self) -> Option<QuoteKind> {
        match self.kind.as_str() {
            "note" => Some(QuoteKind::Note),
            "tip" => Some(QuoteKind::Tip),
            "important" => Some(QuoteKind::Important),
            "warning" => Some(QuoteKind::Warning),
            "caution" => Some(QuoteKind::Caution),
            _ => None,
        }
    }

    /// What the callout calls itself where it is painted: its title, or
    /// the type's label (`faq` → `Faq`, `my-type` → `My type`).
    pub fn label(&self) -> String {
        if let Some(title) = &self.title {
            return title.clone();
        }
        let mut label = String::with_capacity(self.kind.len());
        for (ix, word) in self.kind.split(['-', '_']).enumerate() {
            if ix > 0 {
                label.push(' ');
            }
            let mut chars = word.chars();
            if let Some(first) = chars.next() {
                label.extend(first.to_uppercase());
                label.push_str(chars.as_str());
            }
        }
        label
    }

    /// The Lucide icon name this type paints with, aliases included —
    /// Obsidian's own icon choices, by name so the renderer can resolve
    /// them through Bezel's icon set and fall back where a name is not
    /// compiled in.
    pub fn icon_name(&self) -> &'static str {
        match self.kind.as_str() {
            "abstract" | "summary" | "tldr" => "clipboard-list",
            "info" => "info",
            "todo" => "circle-check-big",
            "tip" | "hint" => "flame",
            "success" | "check" | "done" => "check",
            "question" | "help" | "faq" => "circle-help",
            "warning" | "caution" | "attention" => "triangle-alert",
            "failure" | "fail" | "missing" => "x",
            "danger" | "error" => "zap",
            "bug" => "bug",
            "example" => "list",
            "quote" | "cite" => "text-quote",
            "important" => "message-square-warning",
            _ => "pencil",
        }
    }

    /// The marker line as the serializer writes it: `[!note]- Title`.
    /// The five GFM kinds keep GitHub's uppercase spelling while they
    /// carry no title and no fold, so a GitHub alert round-trips as one.
    pub fn marker_line(&self) -> String {
        let mut line = String::from("[!");
        if self.title.is_none()
            && self.fold.is_none()
            && let Some(gfm) = self.gfm()
        {
            line.push_str(&gfm.marker()[2..gfm.marker().len() - 1]);
        } else {
            line.push_str(&self.kind);
        }
        line.push(']');
        match self.fold {
            Some(true) => line.push('-'),
            Some(false) => line.push('+'),
            None => {}
        }
        if let Some(title) = &self.title
            && !title.is_empty()
        {
            line.push(' ');
            line.push_str(title);
        }
        line
    }

    /// Read a callout marker line: `[!type]`, `[!type]-`, `[!type]+ Title`.
    /// The type is letters, digits, `-` and `_`, starting with a letter —
    /// anything else is the text it was written as. A title is the rest of
    /// the line, trimmed; `[!note] ` with nothing after it is an empty
    /// title only where a fold marker or the trailing space said so, which
    /// the caller cannot see once lines are trimmed, so it reads as none.
    pub fn parse_marker(line: &str) -> Option<Self> {
        let line = line.trim();
        let rest = line.strip_prefix("[!")?;
        let close = rest.find(']')?;
        let kind = &rest[..close];
        let mut chars = kind.chars();
        if !chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            || !chars.all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return None;
        }
        let after = &rest[close + 1..];
        let (fold, after) = match after.strip_prefix('-') {
            Some(rest) => (Some(true), rest),
            None => match after.strip_prefix('+') {
                Some(rest) => (Some(false), rest),
                None => (None, after),
            },
        };
        // What follows the marker is a title, and a title starts after
        // whitespace: `[!note]body` is not a callout Obsidian reads.
        if !after.is_empty() && !after.starts_with(char::is_whitespace) {
            return None;
        }
        let title = after.trim();
        Some(Self {
            kind: kind.to_ascii_lowercase(),
            title: (!title.is_empty()).then(|| title.to_string()),
            fold,
        })
    }
}

/// GFM column alignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

/// Inline content: a string, plus marks over byte ranges of it.
///
/// Marks are a separate list rather than flags on a run because an editor has
/// to *map* them through insertions and deletions, and because run flags lose
/// nesting order — under flags `**_x_**` and `_**x**_` are the same value.
/// Here they differ by the order of the two spans, and both survive a round
/// trip.
///
/// A newline in `text` is a line break within the block (markdown's soft or
/// hard break, which this model does not distinguish — neither does Notion).
/// Whether it paints as a break or a space is a rendering decision.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Text {
    pub text: String,
    /// Outermost first. Ranges may overlap and may be identical.
    pub marks: Vec<MarkSpan>,
}

impl From<&str> for Text {
    fn from(text: &str) -> Self {
        Self::plain(text)
    }
}

impl From<String> for Text {
    fn from(text: String) -> Self {
        Self::plain(text)
    }
}

impl Text {
    /// Unmarked text.
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            marks: Vec::new(),
        }
    }

    /// A URL that links to itself — what a pasted link is, and what a bookmark
    /// hands back when it turns into prose.
    pub fn link(url: &str) -> Self {
        Self {
            text: url.to_string(),
            marks: vec![MarkSpan {
                range: 0..url.len(),
                mark: Mark::Link(LinkTarget::inline(url)),
            }],
        }
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// The atomic mark `offset` falls strictly inside — a mention, a footnote
    /// reference. A caret has no place there: the mention shows its preview,
    /// not its text, and a footnote reference's text is its label's spelling,
    /// which an edit inside would only desync.
    pub(crate) fn mention_around(&self, offset: usize) -> Option<Range<usize>> {
        self.marks
            .iter()
            .find(|span| {
                matches!(span.mark, Mark::Mention { .. } | Mark::FootnoteRef(_))
                    && span.range.start < offset
                    && offset < span.range.end
            })
            .map(|span| span.range.clone())
    }

    /// Whether no other mark overlaps the one at `ix`.
    ///
    /// A mark written whole — a code span, a mention — leaves no room inside
    /// itself for another mark's boundary, so this is what decides whether it
    /// can be spelled its own way at all.
    pub(crate) fn alone(&self, ix: usize) -> bool {
        let span = &self.marks[ix].range;
        self.marks.iter().enumerate().all(|(other, mark)| {
            other == ix || mark.range.end <= span.start || mark.range.start >= span.end
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MarkSpan {
    pub range: Range<usize>,
    pub mark: Mark,
}

/// How a [`Mark::Mention`] was written down, which is also how it paints.
///
/// `Auto` is the shorthand `<https://x>`: a chip in a sentence, a card on a
/// line of its own. It is a variant rather than a resolved form because the
/// spelling is what has to survive the round trip — resolve it at parse and
/// every `<url>` grows brackets the first time the file is saved.
///
/// The other two are CommonMark's title slot, `[url](url "chip")`, which is
/// core, ignored by every other renderer, and the only place left to say what
/// the shorthand cannot: a chip alone on a line, and the bigger card.
/// [`Form::Chip`] stays inline wherever it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Form {
    Auto,
    Chip,
    /// The bigger card, at a height in whole pixels from a drag off its
    /// handle in `bezel-editor`, or its own height for `None`. Spelled
    /// `"embed 360"`.
    Embed(Option<u32>),
}

impl Form {
    /// The title that spells this form, and `None` for the shorthand.
    pub(crate) fn title(self) -> Option<String> {
        match self {
            Self::Auto => None,
            Self::Chip => Some("chip".to_owned()),
            Self::Embed(None) => Some("embed".to_owned()),
            Self::Embed(Some(height)) => Some(format!("embed {height}")),
        }
    }

    pub(crate) fn from_title(title: &str) -> Option<Self> {
        let (name, height) = crate::parse::split_size(title);
        match (name, height) {
            ("chip", None) => Some(Self::Chip),
            ("embed", height) => Some(Self::Embed(height)),
            _ => None,
        }
    }
}

/// An Obsidian wikilink: `[[note]]`, `[[note|alias]]`, `[[note#heading]]`,
/// `[[note#^block]]`, and the embed spelling `![[note]]`.
///
/// The destination is kept exactly as written — note, `#heading`/`^block`
/// fragment and all — because that spelling is what has to survive the round
/// trip. Splitting it into fields at parse would normalize `[[ note ]]` or
/// `[[note^block]]` (no `#`) on the first save. The mark's text is what the
/// reader sees: the alias when one was written, the destination otherwise.
/// Whether an alias was written is recorded rather than derived, so
/// `[[note|note]]` keeps its pipe and an edited display text becomes the
/// alias it now is.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Wikilink {
    /// Everything before the `|`, as written: `note`, `folder/note`,
    /// `note#heading`, `#heading` (this note), `note#^block`.
    pub destination: String,
    /// A `|alias` was written, even one that repeats the destination.
    pub piped: bool,
    /// Written `![[…]]` rather than `[[…]]`. Alone in its block it
    /// transcludes (see [`Text::sole_embed`]); among words it is a link.
    pub embed: bool,
}

impl Wikilink {
    /// A plain `[[destination]]`.
    pub fn new(destination: impl Into<String>) -> Self {
        Self {
            destination: destination.into(),
            piped: false,
            embed: false,
        }
    }

    /// The note the link names, trimmed: the destination before any
    /// `#heading` or `^block` fragment. Empty for a same-note `[[#heading]]`.
    pub fn note(&self) -> &str {
        let destination = self.destination.trim();
        let end = destination.find(['#', '^']).unwrap_or(destination.len());
        destination[..end].trim()
    }

    /// The fragment after `#` — a heading's text, or `^block-id` — trimmed.
    /// `None` when there is no `#`, or nothing after it.
    pub fn fragment(&self) -> Option<&str> {
        let (_, fragment) = self.destination.trim().split_once('#')?;
        let fragment = fragment.trim();
        (!fragment.is_empty()).then_some(fragment)
    }

    /// The heading the link names: [`Self::fragment`] when it is not a block
    /// reference. A nested `[[note#parent#child]]` names the last heading.
    pub fn heading(&self) -> Option<&str> {
        let fragment = self.fragment()?;
        if fragment.starts_with('^') {
            return None;
        }
        fragment
            .rsplit('#')
            .next()
            .map(str::trim)
            .filter(|h| !h.is_empty())
    }

    /// The block id of a `[[note#^id]]` (or `[[note^id]]`) link, without the
    /// `^`.
    pub fn block_id(&self) -> Option<&str> {
        if let Some(fragment) = self.fragment() {
            return fragment
                .strip_prefix('^')
                .map(str::trim)
                .filter(|id| !id.is_empty());
        }
        let (_, id) = self.destination.trim().split_once('^')?;
        let id = id.trim();
        (!id.is_empty()).then_some(id)
    }

    /// What the link shows when no alias was written: the destination as
    /// written. The serializer compares the mark's text against this (and its
    /// trim, which block normalization may have taken) to decide whether a
    /// pipe has to be written.
    pub fn display(&self) -> &str {
        &self.destination
    }

    /// The link as a URL, for the click channel every other link travels:
    /// `wikilink:` (or `wikilink-embed:`) and the destination percent-encoded
    /// where a URL cannot hold it as written. An app that installs
    /// [`crate::Links`] decodes it back with [`Self::from_url`] and resolves
    /// the note itself; without one, the click goes nowhere useful, which is
    /// the honest outcome for a link only the app can resolve.
    pub fn to_url(&self) -> String {
        let mut url = String::from(if self.embed {
            "wikilink-embed:"
        } else {
            "wikilink:"
        });
        for c in self.destination.chars() {
            if c.is_ascii_alphanumeric() || "-_.~/".contains(c) {
                url.push(c);
            } else {
                for byte in c.encode_utf8(&mut [0; 4]).bytes() {
                    url.push_str(&format!("%{byte:02X}"));
                }
            }
        }
        url
    }

    /// The wikilink a [`Self::to_url`] URL names, or `None` for any other
    /// link. The alias is not in the URL — a click needs the destination,
    /// not what it was called — so `piped` comes back false.
    pub fn from_url(url: &str) -> Option<Self> {
        let (embed, rest) = match url.strip_prefix("wikilink-embed:") {
            Some(rest) => (true, rest),
            None => (false, url.strip_prefix("wikilink:")?),
        };
        Some(Self {
            destination: percent_decode(rest),
            piped: false,
            embed,
        })
    }
}

/// Whether `id` can be a block id: letters, digits, `-` and `_`, with at
/// least one letter or digit — the spelling Obsidian writes after `^`.
pub fn is_block_id(id: &str) -> bool {
    !id.is_empty()
        && id.chars().any(char::is_alphanumeric)
        && id
            .chars()
            .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
}

impl Text {
    /// The block id this text ends with — `some words ^abc-1`, or a lone
    /// `^abc-1` — without the `^`. The `^` must start its own token, so
    /// `2^10` and `a ^id trailing words` name no block.
    pub fn trailing_block_id(&self) -> Option<&str> {
        let text = self.text.trim_end();
        let (before, id) = text.rsplit_once('^')?;
        if !before.is_empty() && !before.ends_with(char::is_whitespace) {
            return None;
        }
        is_block_id(id).then_some(id)
    }

    /// Drop a trailing ` ^id` from the text and clip the marks to what
    /// remains. A transclusion shows the block, not its anchor.
    pub(crate) fn strip_trailing_block_id(&mut self) {
        if self.trailing_block_id().is_none() {
            return;
        }
        let text = self.text.trim_end();
        let Some((before, _)) = text.rsplit_once('^') else {
            return;
        };
        let keep = before.trim_end().len();
        self.text.truncate(keep);
        for span in &mut self.marks {
            span.range.start = span.range.start.min(keep);
            span.range.end = span.range.end.min(keep);
        }
        // A mark over nothing (an embed with an empty alias) before the
        // anchor is still a mark; one the anchor swallowed is not.
        self.marks
            .retain(|span| span.range.start < span.range.end || span.range.end < keep);
    }

    /// The embed this text is, when it is nothing but one: `![[note]]`
    /// alone in its block, which is the shape that transcludes. An embed
    /// among words stays a link among words. Answers the link and the
    /// display text written for it (an image's width, an alias).
    pub fn sole_embed(&self) -> Option<(Wikilink, &str)> {
        // Fast reject first: this is asked of every paragraph-like
        // block on every frame (height guesses, embed painting), and
        // almost none of them are a lone embed. Trimming first made
        // that a scan of the whole note's text per frame.
        let [span] = self.marks.as_slice() else {
            return None;
        };
        let Mark::Wikilink(link) = &span.mark else {
            return None;
        };
        if !link.embed {
            return None;
        }
        let trimmed = self.text.trim();
        let start = self.text.len() - self.text.trim_start().len();
        let range = start..start + trimmed.len();
        if span.range != range {
            return None;
        }
        Some((link.clone(), &self.text[range]))
    }
}

impl Block {
    /// The block id this block carries: a trailing `^id` on a paragraph,
    /// heading or list item. A paragraph that is only `^id` answers too —
    /// it anchors the block before it (see [`Doc::block_index_for_id`]).
    pub fn block_id(&self) -> Option<&str> {
        match &self.kind {
            BlockKind::Paragraph(text)
            | BlockKind::Heading { text, .. }
            | BlockKind::Bullet(text)
            | BlockKind::Ordered { text, .. }
            | BlockKind::Task { text, .. } => text.trailing_block_id(),
            BlockKind::Code { .. }
            | BlockKind::Math { .. }
            | BlockKind::Image { .. }
            | BlockKind::Bookmark { .. }
            | BlockKind::Table { .. }
            | BlockKind::FootnoteDefinition { .. }
            | BlockKind::LinkDefinition { .. }
            | BlockKind::Rule
            | BlockKind::Html(_) => None,
        }
    }

    /// Whether this block is a lone `^id` paragraph, anchoring the block
    /// before it — how Obsidian anchors a table, a fence or a quote.
    fn standalone_block_marker(&self) -> bool {
        match &self.kind {
            BlockKind::Paragraph(text) => {
                let trimmed = text.text.trim();
                trimmed
                    .strip_prefix('^')
                    .is_some_and(|id| is_block_id(id) && text.marks.is_empty())
            }
            _ => false,
        }
    }
}

impl Doc {
    /// The block `^id` anchors: the paragraph or list item carrying it, or
    /// the block before a lone `^id` paragraph.
    pub fn block_index_for_id(&self, id: &str) -> Option<usize> {
        self.blocks.iter().enumerate().find_map(|(ix, block)| {
            if block.block_id() != Some(id) {
                return None;
            }
            if block.standalone_block_marker() {
                ix.checked_sub(1)
            } else {
                Some(ix)
            }
        })
    }

    /// The block defining footnote `label`, if the document defines it.
    /// Matching folds case and collapses whitespace, as the parser's does.
    pub fn footnote_definition(&self, label: &str) -> Option<usize> {
        let wanted = normalize_label(label);
        self.blocks.iter().position(|block| {
            matches!(&block.kind, BlockKind::FootnoteDefinition { label, .. }
                if normalize_label(label) == wanted)
        })
    }

    /// The block defining link reference `label`, if the document defines it.
    pub fn link_definition(&self, label: &str) -> Option<usize> {
        let wanted = normalize_label(label);
        self.blocks.iter().position(|block| {
            matches!(&block.kind, BlockKind::LinkDefinition { label, .. }
                if normalize_label(label) == wanted)
        })
    }

    /// Every footnote reference in the document, as `(label, block)` in
    /// document order — what a footnotes pane lists, and what a definition's
    /// back-jump goes to first.
    pub fn footnote_references(&self) -> Vec<(String, usize)> {
        let mut out = Vec::new();
        for (ix, block) in self.blocks.iter().enumerate() {
            for part in block.parts() {
                if let Some(text) = block.text_at(part) {
                    out.extend(text.marks.iter().filter_map(|span| match &span.mark {
                        Mark::FootnoteRef(label) => Some((label.clone(), ix)),
                        _ => None,
                    }));
                }
            }
        }
        out
    }

    /// The section under the heading `heading` names — the heading itself
    /// and everything up to the next heading of its level or above — as a
    /// document of its own, block ids stripped. The heading is matched as
    /// a wikilink matches it: case-insensitively, or by slug.
    pub fn heading_section(&self, heading: &str) -> Option<Doc> {
        let wanted = heading.trim();
        let start = self.blocks.iter().position(|block| {
            heading_text(block).is_some_and(|text| {
                text.eq_ignore_ascii_case(wanted) || slug(&text) == slug(wanted)
            })
        })?;
        let level = match &self.blocks[start].kind {
            BlockKind::Heading { level, .. } => *level,
            _ => return None,
        };
        let end = self.blocks[start + 1..]
            .iter()
            .position(|block| {
                matches!(&block.kind, BlockKind::Heading { level: next, .. } if *next <= level)
            })
            .map_or(self.blocks.len(), |offset| start + 1 + offset);
        Some(cleaned_doc(
            &self.blocks[start..end],
            self.blocks[start].indent,
        ))
    }

    /// The block `^id` anchors, as a document of its own: a list item
    /// brings the blocks nested under it, a heading its whole section.
    /// Block ids are stripped — the reader is shown the block, not the
    /// anchor that named it.
    pub fn block_section(&self, id: &str) -> Option<Doc> {
        let start = self.block_index_for_id(id)?;
        let root = &self.blocks[start];
        let end = match &root.kind {
            BlockKind::Heading { level, .. } => self.blocks[start + 1..]
                .iter()
                .position(|block| {
                    matches!(&block.kind, BlockKind::Heading { level: next, .. } if *next <= *level)
                })
                .map_or(self.blocks.len(), |offset| start + 1 + offset),
            _ => {
                let mut end = start + 1;
                while end < self.blocks.len()
                    && self.blocks[end].indent > root.indent
                    && !self.blocks[end].standalone_block_marker()
                {
                    end += 1;
                }
                end
            }
        };
        Some(cleaned_doc(&self.blocks[start..end], root.indent))
    }

    /// This document as a transclusion shows it: trailing block ids
    /// stripped and lone `^id` marker paragraphs dropped.
    pub fn without_block_ids(&self) -> Doc {
        cleaned_doc(&self.blocks, 0)
    }
}

/// A heading block's text with any trailing block id taken off, for
/// matching a wikilink's heading against it.
fn heading_text(block: &Block) -> Option<String> {
    match &block.kind {
        BlockKind::Heading { text, .. } => {
            let mut text = text.clone();
            text.strip_trailing_block_id();
            Some(text.text.trim().to_string())
        }
        _ => None,
    }
}

/// Blocks cloned for showing elsewhere: indents rebased on `base`, block
/// ids stripped, and lone `^id` markers dropped where a block before them
/// is what they anchored.
fn cleaned_doc(blocks: &[SharedBlock], base: u8) -> Doc {
    let mut out = Vec::new();
    for (ix, block) in blocks.iter().enumerate() {
        if block.standalone_block_marker() && ix > 0 {
            continue;
        }
        let mut block = (**block).clone();
        block.indent = block.indent.saturating_sub(base);
        if let Some(text) = block.text_at_mut(Part::Body) {
            text.strip_trailing_block_id();
        }
        out.push(SharedBlock::from(block));
    }
    Doc { blocks: out }
}

/// `%XX` decoding, lossy where the bytes are not UTF-8.
fn percent_decode(value: &str) -> String {
    if !value.contains('%') {
        return value.to_string();
    }
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |byte: u8| match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        };
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push(hi * 16 + lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Mark {
    Bold,
    Italic,
    Strike,
    Code,
    Link(LinkTarget),
    /// An Obsidian wikilink — see [`Wikilink`]. Painted as a link over its
    /// display text; clicking it hands the app [`Wikilink::to_url`].
    Wikilink(Wikilink),
    /// A link painted richly rather than as underlined text — a chip inline, a
    /// [`BlockKind::Bookmark`] with a block to itself.
    ///
    /// The chip shows a favicon and the [`crate::app::preview`] title in place of
    /// its text, and opens the card on hover. Its text is atomic: a caret sits
    /// at either end, never inside, and typing at its end falls outside it.
    Mention {
        url: String,
        form: Form,
    },
    /// Underline, spelled `<u>…</u>` — the one formatting Obsidian itself
    /// writes as HTML. `<ins>` reads as this too and writes back as `<u>`.
    Underline,
    /// `H<sub>2</sub>O`.
    Subscript,
    /// `x<sup>2</sup>`.
    Superscript,
    /// `<kbd>Ctrl</kbd>`: a key, painted as one.
    Kbd,
    /// An Obsidian comment, `%%…%%`: the range is the comment's own text,
    /// hidden where the document is read and shown dimmed where the caret
    /// is, and written back between its percents. It may hold newlines.
    Comment,
    /// A raw HTML tag this model has no mark for — an unknown element's
    /// open or close, an HTML comment, a `<script>` whole. The range is
    /// empty and the raw spelling rides in the mark, so the preview shows
    /// the text around it and a save writes the tag back where it stood.
    /// Nothing it names is ever executed or fetched.
    Html(String),
    /// A mark the app spells itself — underline, a highlight, a colour. The
    /// name is [`crate::Marks`]'s, and the delimiter that writes it comes from
    /// the same registry.
    Custom(String),
    /// Inline math: `$x^2$`, or `$$x^2$$` among words (`display`). The
    /// marked text *is* the TeX — there is no display text to keep beside
    /// it, because the typeset form is derived ([`crate::math::linear`])
    /// and the source is what must survive the round trip. Painted as the
    /// typeset form; the caret entering the span reveals `$…$` to edit.
    /// Unlike a mention the caret may sit inside: the TeX is the text.
    Math {
        display: bool,
    },
    /// An image among text. [`BlockKind::Image`] is the shape an editor offers;
    /// this is what keeps `see ![x](u) here` from silently becoming a link when
    /// the document is saved. No width: one among text has no box of its own to
    /// resize, and the `|480` that would say so stays the ordinary text it is.
    Image(LinkTarget),
    /// A footnote reference, `[^label]`. The mark's text is that spelling,
    /// whole and atomic — a caret sits at either end, never inside — and
    /// clicking it jumps to the [`BlockKind::FootnoteDefinition`] it names.
    FootnoteRef(String),
}

/// Where a link or an image points, and how it was written down.
///
/// The spelling is part of the value for the same reason [`Wikilink`]'s is:
/// `[text][ref]`, `[text][]` and `[text]` are three documents, and resolving
/// any of them to `[text](url)` on the first save rewrites a file the reader
/// only opened. The URL and title the definition gave are held here too, so
/// painting and clicking never resolve a label; the definition itself stands
/// in the document as a [`BlockKind::LinkDefinition`], and the two can
/// disagree only where an edit made them — the serializer writes the
/// reference, and the next read takes the definition's word again.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LinkTarget {
    pub url: String,
    pub title: Option<String>,
    /// `Some` when written by reference rather than inline.
    pub reference: Option<Reference>,
}

impl LinkTarget {
    /// An inline target: `[text](url)`.
    pub fn inline(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            title: None,
            reference: None,
        }
    }
}

impl From<&str> for LinkTarget {
    fn from(url: &str) -> Self {
        Self::inline(url)
    }
}

impl From<String> for LinkTarget {
    fn from(url: String) -> Self {
        Self::inline(url)
    }
}

/// A reference-style link's label, and which of CommonMark's three spellings
/// used it. The label is as written at the use, which may differ in case
/// from its definition's — matching folds case and collapses whitespace, so
/// both spellings are the reader's to keep.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Reference {
    pub label: String,
    pub style: RefStyle,
}

/// How a [`Reference`] was spelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RefStyle {
    /// `[text][label]`
    Full,
    /// `[label][]` — the text is the label.
    Collapsed,
    /// `[label]` — the text is the label, and nothing follows it.
    Shortcut,
}

/// A label as matching sees it: case folded, whitespace collapsed.
/// CommonMark's rule, near enough — full Unicode case folding is the
/// parser's, and this is for finding a definition from a use.
pub fn normalize_label(label: &str) -> String {
    label
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// The click channel a footnote reference travels: `footnote:` and the
/// label percent-encoded where a URL cannot hold it as written, the same
/// spelling [`Wikilink::to_url`] uses. [`footnote_label`] reads it back.
pub fn footnote_url(label: &str) -> String {
    let mut url = String::from("footnote:");
    for c in label.chars() {
        if c.is_ascii_alphanumeric() || "-_.~/".contains(c) {
            url.push(c);
        } else {
            for byte in c.encode_utf8(&mut [0; 4]).bytes() {
                url.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    url
}

/// The label a [`footnote_url`] names, or `None` for any other link.
pub fn footnote_label(url: &str) -> Option<String> {
    url.strip_prefix("footnote:").map(percent_decode)
}
