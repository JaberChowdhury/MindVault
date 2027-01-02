//! The editing surface.
//!
//! The document is the single source of truth. There is no `TextField` per
//! block: a selection is a pair of `Cursor`s into one `Doc`, which is what
//! makes Enter split, Backspace merge and Tab indent into list operations
//! rather than negotiations between separate widgets each owning a string.
//!
//! Everything about *what* an edit does lives in `markdown` — `edit` and
//! `select` — and is tested there without a window. This crate owns only what
//! needs one: a focus handle, key bindings, the platform input handler, and
//! turning a click into a position.

use crate::{
    anchor::{Anchor, AnchorId, Delta},
    document::{Change, Document, DocumentEvent, Tracked},
    history::{EditKind, Run},
    link::{self, Choice},
    slash::{Slash, SlashAction, SlashAt},
    text_size,
};
use gpui::{
    App, Context, CursorStyle, ElementInputHandler, Entity, EventEmitter, FocusHandle, Focusable,
    Hsla, KeyContext, MouseButton, Render, SharedString, Styled as _, Task, Window, canvas, div,
    prelude::*,
};
use markdown::{
    Affinity, Annotation, AppExt as _, Block, BlockKind, BlockLayouts, Cursor, Doc, Form, Mark,
    Part, Selection, Splice, Synced, Text, Typography, edit, edit::shortcut,
};
use std::{
    cell::RefCell,
    ops::Range,
    rc::Rc,
    time::{Duration, Instant},
};
use theme::Theme;

mod anchors;
mod blocks;
mod caret;
mod clipboard;
mod folding;
mod ghost;
pub(crate) mod image;
mod indent;
mod input;
pub mod keys;
pub(crate) mod menu;
pub(crate) mod mode;
mod multi;
mod pointer;
mod render;
mod sizing;
mod sync;
mod table;
mod typing;
mod vim;

pub use folding::FoldSettings;
pub use ghost::{GhostBlockKind, GhostContext, GhostProvider, GhostText};
pub use indent::IndentSettings;
pub use keys::init;
use keys::{
    AddCaretAbove, AddCaretBelow, Backspace, Copy, Cut, DecreaseTextSize, Delete, DeleteToHome,
    DeleteWordLeft, DeleteWordRight, Dismiss, DocumentEnd, DocumentStart, Down, DuplicateBlock,
    End, FoldAll, FoldLess, FoldMore, Home, IncreaseTextSize, Indent, InsertParagraph, KillLine,
    Left, MoveBlockDown, MoveBlockUp, Outdent, Paste, PastePlain, Redo, RemoveBlock, ResetTextSize,
    Right, SelectAll, SelectDocumentEnd, SelectDocumentStart, SelectDown, SelectEnd, SelectHome,
    SelectLeft, SelectNextOccurrence, SelectRight, SelectUp, SelectWordLeft, SelectWordRight,
    SoftBreak, SplitBlock, ToggleBold, ToggleCode, ToggleFold, ToggleHighlight, ToggleItalic,
    ToggleStrike, Undo, UnfoldAll, Up, WordLeft, WordRight,
};
pub use vim::{VimMode, set_vim_suspended};

pub const CONTEXT: &str = "BezelEditor";

/// The custom mark [`ToggleHighlight`] toggles. It does nothing until the app
/// registers a mark under this name with [`markdown::AppExt::set_marks`].
pub const HIGHLIGHT_MARK: &str = "highlight";

/// [`CONTEXT`], which every binding in [`keys`] is scoped to, plus the mark
/// that keeps `tab` for [`Editor::indent`].
fn key_context() -> KeyContext {
    let mut context = KeyContext::default();
    context.add(CONTEXT);
    context.add(ui::focus::CLAIMS_TAB);
    context
}

/// What the editor tells its host about.
///
/// An app holding comment threads has to hear that the document moved, or its
/// side of the pairing goes stale against anchors that did not. Split the way
/// [`ui::input::FieldEvent`] is, so a listener takes only the half it needs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EditorEvent {
    /// The document is different, and the anchors have been mapped through it.
    Changed,
    /// A click landed on an anchor's range.
    AnchorActivated(AnchorId),
    /// The pointer came over an anchor's painted text, or left it: `None`
    /// over none, and when the pointer leaves the editor.
    AnchorHovered(Option<AnchorId>),
    /// The folded sections changed — a chevron, a fold command, or an
    /// edit carrying a root to a new block. A host persisting folds per
    /// note re-reads [`Editor::folded_blocks`] on this.
    FoldsChanged,
    /// The editor switched between the document and its source, which a host
    /// lighting its own toggle has no other way to hear about — the switch can
    /// come from an undo as well as from the button.
    ModeChanged(Mode),
    /// The vim mode or half-typed command changed — what a host's
    /// status bar reads [`Editor::vim_mode`] and
    /// [`Editor::vim_pending`] for. Only fires while vim is enabled.
    VimStateChanged,
}

/// Which form the document is being edited in.
///
/// The trigger is the app's: a button, a menu row, a chord of its own. What is
/// here is the switch it calls, because the caret, the undo history and the
/// focus have to survive it, and only the editor owns all three.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// The document as it reads.
    #[default]
    Blocks,
    /// The markdown a save would write, in one editable text, with the
    /// markup away from the caret rendered as it reads — Obsidian's
    /// live preview. The same single text buffer as [`Mode::Source`];
    /// only the painting differs.
    LivePreview,
    /// The markdown a save would write, in one editable text.
    Source,
}

impl Mode {
    /// Whether the document is held as one text buffer of markdown —
    /// [`Mode::LivePreview`] and [`Mode::Source`] — rather than as
    /// blocks. Typing, keys, IME, find and vim all treat the two
    /// alike; only rendering tells them apart.
    pub fn is_text_buffer(self) -> bool {
        matches!(self, Mode::LivePreview | Mode::Source)
    }
}

/// A file dragged in from the host's own explorer, as the markdown that
/// naming it takes — `[[Note]]` for a note, `![[pic.png]]` for an
/// attachment. The host puts this on its row with `on_drag` (and
/// `ui::drag::ghost_label` for the floating copy); the editor lights the
/// same drop indicator an outside file gets and inserts the markdown
/// where it lands, as one undo step. What a file is called in markdown
/// is the host's knowledge — vault paths, duplicate titles — so the
/// payload carries the finished spelling, not a path.
///
/// The same drag can also land on a folder in the host's explorer,
/// which means "move these files there" — so the payload additionally
/// carries the dragged entries' paths ([`FileDrop::with_sources`]).
/// The editor never reads them; a folder drag has empty markdown and
/// dropping it on a document inserts nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileDrop {
    pub markdown: String,
    /// Vault paths being dragged (files and/or folders), for a drop
    /// target that moves files rather than inserting markdown.
    pub sources: Vec<std::path::PathBuf>,
}

impl FileDrop {
    pub fn new(markdown: impl Into<String>) -> Self {
        Self {
            markdown: markdown.into(),
            sources: Vec::new(),
        }
    }

    pub fn with_sources(mut self, sources: Vec<std::path::PathBuf>) -> Self {
        self.sources = sources;
        self
    }
}

/// Which of the editor's own affordances are on.
///
/// All of them unless an app says otherwise: a document with nothing
/// discoverable on it is the wrong default for a library. Turning one off is
/// for an app that puts its own in the same place — a bar with its own block
/// menu does not want the gutter handle's as well — rather than for trimming.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chrome {
    /// The gutter handle, the menu it opens, and dragging a block by it.
    pub handle: bool,
    /// The `/` menu at an empty block.
    pub slash: bool,
    /// A fence's language label, and the picker it opens.
    pub language: bool,
    /// The menu a pasted URL drops — leave it, or make a card, a chip or the
    /// picture it points at.
    pub paste: bool,
    /// The mention menus over the app's [`crate::MentionSource`]s. Off by
    /// default.
    pub mention: bool,
    /// The `[[` menu over the app's [`crate::WikilinkSource`]. On by
    /// default, and inert until a source is installed.
    pub wikilink: bool,
    /// The `#` menu over the app's [`crate::TagSource`]. On by
    /// default, and inert until a source is installed.
    pub tag: bool,
}

impl Default for Chrome {
    fn default() -> Self {
        Self {
            handle: true,
            slash: true,
            language: true,
            paste: true,
            mention: false,
            wikilink: true,
            tag: true,
        }
    }
}

/// What a toolbar reads to light itself, in one call.
///
/// Every field is a question a bar asks on every frame, and each was a separate
/// reach into the document before: which marks are lit, what the block is
/// called, whether cmd-E would fence, and whether any of it applies at all.
/// Taken together so a bar cannot answer half of them from one frame and half
/// from the next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Formatting {
    /// Which form the document is in. In a text-buffer mode
    /// ([`Mode::is_text_buffer`]) the markup is already spelled out, so
    /// [`Self::marks`] is empty and a bar has nothing to light.
    pub mode: Mode,
    /// The marks the selection carries throughout — and at a collapsed caret,
    /// the ones the next character typed would carry, cmd-B before typing
    /// included.
    pub marks: Vec<Mark>,
    /// What the caret's block is called in [`turns`], or `None` for a block the
    /// menu does not offer. Matched on the kind and a heading's level alone: a
    /// list numbered from 7 and a fence tagged `rs` report their row.
    pub block: Option<SharedString>,
    /// The quote the caret's block sits in — see [`quotes`].
    pub quote: Option<markdown::Quoted>,
    /// Whether [`Mark::Code`] here makes a fence out of the selection rather
    /// than an inline span — the one chord whose meaning changes with what is
    /// selected, and the one a bar cannot work out for itself.
    pub fenceable: bool,
}

/// Every block a block can be turned into, and what each is called — the
/// vocabulary the slash menu and the block menu both offer, for an app building
/// a menu of its own. Pair with [`Editor::set_block`], which is what both of
/// bezel's own menus call.
pub fn turns() -> Vec<(gpui::SharedString, BlockKind)> {
    crate::slash::items()
}

/// Every quote a block can be put in, and what each is called. Pair with
/// [`Editor::toggle_quote`].
pub fn quotes() -> Vec<(gpui::SharedString, Option<markdown::Callout>)> {
    crate::slash::quotes()
}

/// Shown on the focused block while it is empty — the only discoverable place
/// to say that `/` does anything.
const PLACEHOLDER: &str = "Type / for commands";

/// The handle's box. Wide enough to be hit without crowding the margin; how
/// far left of the text it sits is [`Layout::text_inset`](crate::Layout).
const HANDLE_SIZE: f32 = 18.0;

/// How far a drag on an image's edge handle can shrink it — matches
/// `markdown::render`'s `TABLE_MIN_COLUMN_WIDTH`, the same floor for the
/// other block content a drag can resize.
const MIN_IMAGE_WIDTH: f32 = 96.0;

/// Whether a selection is prose covering more than one line — two blocks, or
/// one line break inside a single block.
///
/// What a chord means about a selection is the editor's to decide; a [`Doc`]
/// has no opinion about it. A selection reaching into a table or a fence is not
/// prose and keeps the inline behaviour, because half a table has no lines to
/// make a fence out of.
fn fenceable(doc: &Doc, selection: Selection) -> bool {
    let spans = doc.spans(selection);
    let covered = |at: &Cursor, range: &Range<usize>| {
        doc.blocks[at.block]
            .text_at(at.part)
            .and_then(|text| text.text.get(range.clone()))
    };
    spans.iter().all(|(at, _)| at.part == Part::Body)
        && (spans.len() > 1
            || spans
                .iter()
                .any(|(at, range)| covered(at, range).is_some_and(|text| text.contains('\n'))))
}

fn line_home(at: Cursor, doc: &Doc) -> Cursor {
    let Some(text) = doc
        .blocks
        .get(at.block)
        .and_then(|block| block.text_at(at.part))
    else {
        return at.home();
    };
    Cursor {
        offset: ui::input::line_start(&text.text, at.offset.min(text.text.len())),
        ..at
    }
}

fn line_end(at: Cursor, doc: &Doc) -> Cursor {
    let Some(text) = doc
        .blocks
        .get(at.block)
        .and_then(|block| block.text_at(at.part))
    else {
        return at.end(doc);
    };
    Cursor {
        offset: ui::input::line_end(&text.text, at.offset.min(text.text.len())),
        ..at
    }
}

/// The document a source view is edited as: one fence holding the markdown.
///
/// A fence rather than a paragraph because a fence is the block whose caret
/// already behaves like a plain text editor's — Enter is a newline, nothing
/// typed into it is markup, and its lines are laid out one per source line.
fn source_doc(source: &str) -> Doc {
    Doc {
        blocks: vec![
            Block::new(BlockKind::Code {
                language: Some(markdown::source::LANGUAGES[0].to_string()),
                code: Text::plain(source),
                height: None,
            })
            .into(),
        ],
    }
}

/// A floating menu a block drops. A `Popup` rather than an `Option` for the
/// exit phase, and for the press note: the card's `on_mouse_down_out` fires on
/// the *press*, so without one a trigger's click on the *release* reopens what
/// it just shut.
pub(crate) type MenuPopup<T> = ui::popover::Popup<Dropped<T>>;

/// What a dropped menu belongs to, where it hangs, and its live row.
pub(crate) struct Dropped<T> {
    pub of: T,
    pub at: gpui::Point<gpui::Pixels>,
    pub cursor: ui::menu::Cursor,
}

impl<T> Dropped<T> {
    pub fn new(of: T, at: gpui::Point<gpui::Pixels>) -> Self {
        Self {
            of,
            at,
            cursor: ui::menu::Cursor::default(),
        }
    }
}

/// The text menu as it opened: every row, plus the spellcheck half
/// where the press landed on a misspelled word, so a chosen row can
/// be read back against the layout that painted it.
pub(crate) struct TextMenu {
    pub(crate) items: Vec<ui::menu::Item>,
    pub(crate) spell: Option<crate::spellcheck::SpellMenu>,
}

/// The row, column, or cell whose table menu is open.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TableTarget {
    Row(usize),
    Column(usize),
    Cell { row: usize, column: usize },
}

/// A table's row or column, as [`markdown::Part::Cell`] numbers them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Line {
    Row(usize),
    Column(usize),
}

/// Where a reveal leaves the caret's row in the scroll box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reveal {
    /// The least scroll that brings the row inside the box.
    Nearest,
    /// The row at the box's top edge, or as near it as the document's end
    /// allows.
    Top,
    /// The row centred in the box, or as near the centre as the
    /// document's ends allow — typewriter/focus mode's reveal.
    Center,
}

/// A smooth-scroll glide toward a reveal target.
#[derive(Clone, Copy)]
pub(crate) struct ScrollAnim {
    from: gpui::Pixels,
    last: gpui::Pixels,
    start: Instant,
    duration: Duration,
}

/// Ease-out cubic: fast start, gentle landing.
pub(crate) fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// How long a glide over `distance` px takes: short hops are
/// snappy, a jump across a long note still finishes quickly.
pub(crate) fn glide_duration(distance: f32) -> Duration {
    Duration::from_millis((220.0 + distance.abs() * 0.12).clamp(220.0, 600.0) as u64)
}

/// One view of a [`Document`].
///
/// Every edit notifies the entity and emits [`EditorEvent::Changed`].
///
/// The slash menu, the gutter handle and its block drag, a fence's language
/// picker, the pasted-URL menu, undo and the clipboard need no wiring;
/// [`Chrome`] turns the menus off. Hovering a table cell shows handles for its
/// row and column: a click opens insert, delete and move, a drag reorders, and
/// `escape` or a drop outside the table cancels. A right press on a cell opens
/// both sets. The strips along a table's bottom and right edges append a row
/// and a column.
pub struct Editor {
    document: Entity<Document>,
    /// This editor's snapshot of the document, its form, its marks and its
    /// anchors: what it edits, handed back to [`Self::document`] after each
    /// change, and replaced whenever another editor changes the document.
    doc: Tracked,
    /// The source view's text and the [`Tracked::revision`] it was built at.
    /// Read only in the text-buffer modes, which share it.
    source_view: Option<(u64, markdown::SourceText)>,
    /// Highlighting the source view's text after an edit. Dropping it cancels.
    source_spans: Option<Task<()>>,
    marks: markdown::Marks,
    /// The document's markdown and blocks, shared with it — see
    /// [`Document`]'s field of the name.
    synced: Rc<RefCell<Synced>>,
    /// Which of the editor's own affordances paint. The app's, so one document
    /// can carry the lot and another none of it.
    chrome: Chrome,
    /// Blocks folded shut, by root index. View state: not in the
    /// history, not in the document. See `folding.rs`.
    folded: std::collections::BTreeSet<usize>,
    /// Folded root lines in a text-buffer mode (live preview and
    /// source share the buffer, so they share the folds). Converted
    /// to and from `folded` at a mode switch. See `folding.rs`.
    folded_lines: std::collections::BTreeSet<usize>,
    fold_settings: FoldSettings,
    /// Typewriter/focus mode: the caret line stays centred in the
    /// scroll box and unfocused blocks (source: paragraphs) dim.
    /// View state like the folds — the host persists the preference.
    focus_mode: bool,
    /// Line numbers in the source view. On by default, matching
    /// `markdown::SourceStyle`'s default; the host's setting drives it.
    line_numbers: bool,
    indent_settings: IndentSettings,
    /// Host ghost-text provider and its current answer, cached
    /// on (document revision, selection, mode). See `ghost.rs`;
    /// `None` provider means no ghost and no cost.
    ghost_provider: Option<ghost::GhostProvider>,
    ghost: Option<ghost::GhostText>,
    ghost_key: Option<(u64, Selection, Mode)>,
    placeholder: Option<SharedString>,
    /// In a text-buffer mode `doc` is one fenced block holding the markdown,
    /// so every operation below that is about *blocks* asks
    /// [`Editor::blocks`] first.
    mode: Mode,
    /// Collapsed for an ordinary caret, so there is one position here rather
    /// than a caret and a range that can disagree.
    selection: Selection,
    /// Secondary carets beside the primary — Alt+click and friends.
    /// See [`multi`]; empty in ordinary editing.
    extra: Vec<Selection>,
    /// How an Alt press is being dragged out, while it is.
    extra_drag: Option<multi::ExtraDrag>,
    /// Set while a multi-caret edit runs, so [`Self::edit`] does not
    /// collapse the carets it is applying.
    applying_multi: bool,
    focus_handle: FocusHandle,
    /// The IME composition range within the caret's text, underlined while it
    /// is being composed.
    marked: Option<Range<usize>>,
    /// The document, selection and anchors as they stood before the
    /// composition under way began. Composition edits the document
    /// in place, so without this the undo step a commit records
    /// would restore the half-composed text, and a commit that
    /// arrives as `unmark_text` alone would record nothing at all.
    composing: Option<(Rc<Doc>, Selection, Vec<Anchor>)>,
    /// Where each text landed last frame, so a click can be turned into a
    /// caret. Only paint knows this, so the renderer fills it.
    layouts: BlockLayouts,
    run: Run,
    blink: ui::input::Blink,
    anchors: Vec<Anchor>,
    /// Ranges washed for one frame's worth of the app's say — find hits. Not
    /// mapped through edits and not in the history: the app sets them again.
    washes: Vec<(Selection, Annotation)>,
    /// Fold overrides for callouts and `<details>`, by first block:
    /// view state, never written to the document. Keyed by block index,
    /// so an edit above a fold can move the override to a neighbour —
    /// the source fold (`[!note]-`) is the durable one.
    callout_folds: std::collections::HashMap<usize, bool>,
    /// Marks the next typed character will carry — cmd-B at a collapsed caret,
    /// which otherwise has no range to apply to and so would do nothing.
    /// Cleared by any motion, because they belong to a spot and not to a mood.
    stored: Vec<Mark>,
    /// The open slash menu, if `/` started one.
    slash: Option<Slash>,
    mention: Option<crate::mention::MentionMenu>,
    wikilink: Option<crate::wikilink::WikilinkMenu>,
    tag: Option<crate::tag::TagMenu>,
    /// The open paste menu, if a URL landed in a block of its own.
    pasted: Option<link::Paste>,
    /// The open prompt, if an image is waiting to be told where to look.
    url_prompt: Option<image::Prompt>,
    /// The block a file being dragged over the document would land after.
    dropping: Option<usize>,
    /// Where a [`FileDrop`] last hovered, so its markdown lands at the
    /// caret under the pointer rather than after a whole block.
    dropping_at: Option<gpui::Point<gpui::Pixels>>,
    /// The block the pointer is over, which is the only one showing a handle.
    hovered: Option<usize>,
    /// The source line the pointer is over in a text-buffer mode, for
    /// its fold chevron.
    hovered_line: Option<usize>,
    /// The table cell the pointer is over, whose row and column show handles.
    hovered_cell: Option<(usize, Part)>,
    /// A table row's or column's menu: the table, the line and where it hangs.
    table_drag: Option<table::TableDrag>,
    table_dragged: bool,
    table_menu: MenuPopup<(usize, TableTarget)>,
    /// The right-click menu on text, with its rows as they stood when it
    /// opened — spellcheck rows first where the press landed on a
    /// misspelled word.
    text_menu: MenuPopup<TextMenu>,
    /// The right-click menu on a picture.
    image_menu: MenuPopup<markdown::PictureMenu>,
    /// A block being dragged by its handle, and where it would land.
    lifted: Option<(usize, usize)>,
    /// An image being dragged wider or narrower by its edge handle, and the
    /// width it holds now — `None` being the natural one, exactly as the
    /// document spells it. The document only learns the final width on
    /// release, the same reason `lifted` waits for the drop; carrying the
    /// document's own value here is what makes a press that never moved
    /// read back as no change at all.
    resizing: Option<(usize, Option<u32>)>,
    /// A painted block being dragged taller or shorter by its bottom handle.
    sizing: Option<sizing::Sizing>,
    /// The block menu the handle opened, over the block and its rows.
    block_menu: MenuPopup<(usize, crate::slash::Rows)>,
    /// The language menu a fence's header opened, over its block.
    language_menu: MenuPopup<usize>,
    /// Set by a floating layer's press — the gutter handle, the URL prompt —
    /// so the editor's own press does not undo what that press just did.
    press_claimed: bool,
    /// Where the editor's own box starts, so a position recorded in window
    /// coordinates can be placed inside it, and how far it reaches — which is
    /// how wide a resized image is allowed to be. Its own box rather than the
    /// picture's: a picture already narrowed would otherwise be its own
    /// ceiling, and no drag could ever widen it again.
    origin: gpui::Point<gpui::Pixels>,
    width: gpui::Pixels,
    /// The press being dragged out: what it selects by, and what it selected.
    dragging: Option<(ui::input::Granularity, Range<Cursor>)>,
    /// Whether the pointer is over painted text, which is the only place the
    /// editor claims an I-beam.
    over_text: bool,
    /// The anchor whose text the pointer is over — see
    /// [`EditorEvent::AnchorHovered`].
    over_anchor: Option<AnchorId>,
    /// The pointer is over a live-preview checkbox or link, where it
    /// is a hand rather than an I-beam.
    over_live: bool,
    /// A live-preview link press being held: its URL, where it landed,
    /// and whether Shift was held. The release follows it if it lands
    /// where the press did — the press itself places the caret and
    /// reveals the line, as a block link press does, so the link's own
    /// element cannot take the click (see `follow_live_link`).
    live_link_press: Option<(String, gpui::Point<gpui::Pixels>, bool)>,
    /// The host's scroll box, when it gave one, and the reveal the caret still
    /// owes it.
    scroll: Option<gpui::ScrollHandle>,
    reveal: Option<Reveal>,
    /// The next Top reveal should glide (outline jump) rather
    /// than land in one step; consumed by `reveal_caret`.
    animate_reveal: bool,
    /// A glide in flight: where it started, when, how long, and
    /// the offset it last set (a different current offset means
    /// the reader scrolled by hand and the glide yields).
    scroll_anim: Option<ScrollAnim>,
    /// The block a jump landed on, washed briefly so the eye
    /// finds it; cleared by `flash_task`.
    flash: Option<Selection>,
    flash_task: Option<Task<()>>,
    /// Where a held drag last was, in window coordinates.
    drag_at: Option<gpui::Point<gpui::Pixels>>,
    /// Scrolls [`Self::scroll`] while a drag is held past its top or bottom.
    edge_scroll: Option<Task<()>>,
    /// Where the gutter handle was placed this frame, so the frame after can
    /// tell whether the block moved out from under it.
    handle_at: Option<gpui::Point<gpui::Pixels>>,
    /// The column held across consecutive vertical moves.
    goal: Option<gpui::Pixels>,
    /// The size the app set this document in, in points, or `None` to follow
    /// the app's own text size. Absolute rather than a factor over the ladder,
    /// so moving the interface size leaves a document set to 16pt at 16pt.
    ///
    /// What the chords move is the shared adjustment on top of this; the base
    /// itself is the app's alone.
    text_size: Option<f32>,
    /// The family this document's prose is set in, overriding the
    /// theme's body face for this editor alone — a host whose
    /// source and reading views take different faces sets it per
    /// mode. `None` follows the theme.
    font_family: Option<SharedString>,
    /// The size code (inline and fenced) is set at, in points, at
    /// this document's base size; zoom scales it in proportion to
    /// the prose. `None` takes the typography ladder's code rung.
    code_text_size: Option<f32>,
    /// Central document typography (line height + spacing),
    /// set by the host's settings. `None` takes defaults.
    document_typography: Option<markdown::DocumentTypography>,
    /// Overrides document text-size settings for an embedded editing surface.
    pub typography: Option<Typography>,
    pub text_color: Option<Hsla>,
    /// The directory relative image paths resolve against.
    base: Option<std::path::PathBuf>,
    image_overlay: Option<markdown::ImageOverlay>,
    image_overlay_corner: markdown::ImageOverlayCorner,
    /// Vim modal state (see `vim.rs`): disabled until the host turns
    /// it on, and inert in the keystroke interceptor until then.
    vim: vim::Vim,
    _vim_keys: gpui::Subscription,
    _document: gpui::Subscription,
}

impl Editor {
    /// An editor on a document of its own.
    pub fn new(source: &str, cx: &mut Context<Self>) -> Self {
        let document = cx.new(|cx| Document::new(source, cx));
        Self::for_document(document, cx)
    }

    /// An editor on `document`, beside any others already on it.
    pub fn for_document(document: Entity<Document>, cx: &mut Context<Self>) -> Self {
        let (doc, mode, marks, synced, anchors) = {
            let document = document.read(cx);
            (
                document.doc.clone(),
                document.mode,
                document.marks.clone(),
                document.synced.clone(),
                document.anchors.clone(),
            )
        };
        let subscription = cx.subscribe(&document, |this, document, event: &DocumentEvent, cx| {
            if event.by != Some(cx.entity_id()) {
                this.take_document(&document, &event.change, cx);
            }
        });
        // Vim keys are intercepted before bindings and text delivery
        // (see `vim.rs`); the closure is inert unless this editor is
        // vim-enabled and focused, so a host that never enables vim
        // pays a focus check per keystroke and nothing else.
        let vim_keys = {
            let weak = cx.entity().downgrade();
            cx.intercept_keystrokes(move |event, window, cx| {
                let Some(editor) = weak.upgrade() else {
                    return;
                };
                let focused = {
                    let editor = editor.read(cx);
                    editor.vim.enabled && editor.focus_handle.is_focused(window)
                };
                if focused
                    && editor.update(cx, |this, cx| {
                        this.vim_keystroke(&event.keystroke, window, cx)
                    })
                {
                    cx.stop_propagation();
                }
            })
        };
        Self {
            document,
            marks,
            // Clamped, not defaulted: a document opening on a fence or a table
            // has no body at block zero, and a caret claiming one resolves
            // against nothing until something moves it.
            selection: Selection::at(Cursor::default().clamp(&doc)),
            extra: Vec::new(),
            extra_drag: None,
            applying_multi: false,
            doc,
            mode,
            synced,
            anchors,
            source_view: None,
            source_spans: None,
            chrome: Chrome::default(),
            folded: std::collections::BTreeSet::new(),
            folded_lines: std::collections::BTreeSet::new(),
            fold_settings: FoldSettings::default(),
            focus_mode: false,
            line_numbers: false,
            indent_settings: IndentSettings::default(),
            ghost_provider: None,
            ghost: None,
            ghost_key: None,
            placeholder: None,
            focus_handle: cx.focus_handle(),
            marked: None,
            composing: None,
            layouts: BlockLayouts::default(),
            run: Run::default(),
            blink: Default::default(),
            washes: Vec::new(),
            callout_folds: std::collections::HashMap::new(),
            stored: Vec::new(),
            slash: None,
            mention: None,
            wikilink: None,
            tag: None,
            pasted: None,
            url_prompt: None,
            dropping: None,
            dropping_at: None,
            hovered: None,
            hovered_line: None,
            hovered_cell: None,
            table_menu: Default::default(),
            text_menu: Default::default(),
            image_menu: Default::default(),
            table_drag: None,
            table_dragged: false,
            lifted: None,
            resizing: None,
            sizing: None,
            block_menu: MenuPopup::default(),
            language_menu: MenuPopup::default(),
            press_claimed: false,
            origin: gpui::Point::default(),
            width: gpui::Pixels::ZERO,
            dragging: None,
            over_text: false,
            over_anchor: None,
            over_live: false,
            live_link_press: None,
            scroll: None,
            reveal: None,
            animate_reveal: false,
            scroll_anim: None,
            flash: None,
            flash_task: None,
            drag_at: None,
            edge_scroll: None,
            goal: None,
            handle_at: None,
            text_size: None,
            font_family: None,
            code_text_size: None,
            document_typography: None,
            typography: None,
            text_color: None,
            base: None,
            image_overlay: None,
            image_overlay_corner: markdown::ImageOverlayCorner::default(),
            vim: vim::Vim::default(),
            _vim_keys: vim_keys,
            _document: subscription,
        }
    }

    /// The document this editor is a view of.
    pub fn document(&self) -> &Entity<Document> {
        &self.document
    }

    /// Which of the editor's own affordances to paint. See [`Chrome`].
    pub fn with_chrome(mut self, chrome: Chrome) -> Self {
        self.chrome = chrome;
        self
    }

    pub fn with_placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.placeholder = Some(placeholder.into());
        self
    }

    /// Adds an app-provided hover control to pictures in rich mode.
    pub fn with_image_overlay(mut self, overlay: markdown::ImageOverlay) -> Self {
        self.image_overlay = Some(overlay);
        self
    }

    /// Replaces or removes the picture hover control.
    pub fn set_image_overlay(
        &mut self,
        overlay: Option<markdown::ImageOverlay>,
        cx: &mut Context<Self>,
    ) {
        self.image_overlay = overlay;
        cx.notify();
    }

    /// Positions picture hover controls; bottom-right by default.
    pub fn with_image_overlay_corner(mut self, corner: markdown::ImageOverlayCorner) -> Self {
        self.image_overlay_corner = corner;
        self
    }

    /// Repositions the picture hover control.
    pub fn set_image_overlay_corner(
        &mut self,
        corner: markdown::ImageOverlayCorner,
        cx: &mut Context<Self>,
    ) {
        self.image_overlay_corner = corner;
        cx.notify();
    }

    /// What is painting now, for an app whose own bar mirrors it.
    pub fn chrome(&self) -> Chrome {
        self.chrome
    }

    /// Open the document at a size of its own, in points — the app's settings
    /// field for prose. Unset, it is set at the app's own text size.
    ///
    /// The base, not the current size: `cmd-+` moves a shared adjustment over
    /// this, and `cmd-0` clears that adjustment to come back here.
    pub fn with_text_size(mut self, points: f32) -> Self {
        self.text_size = Some(points);
        self
    }

    /// Update the configured base size without changing the temporary zoom.
    pub fn set_text_size(&mut self, points: f32, cx: &mut Context<Self>) {
        if self.text_size != Some(points) {
            self.text_size = Some(points);
            cx.notify();
        }
    }

    /// The base the app set, if any. Add
    /// [`crate::AppExt::editor_text_size_adjustment`](crate::AppExt::editor_text_size_adjustment) for what is on
    /// screen.
    pub fn text_size(&self) -> Option<f32> {
        self.text_size
    }

    /// Set (or clear, back to the theme's body face) the family
    /// this document's prose is set in.
    pub fn set_font_family(&mut self, family: Option<SharedString>, cx: &mut Context<Self>) {
        if self.font_family != family {
            self.font_family = family;
            cx.notify();
        }
    }

    /// The prose family override, if the host set one.
    pub fn font_family(&self) -> Option<&SharedString> {
        self.font_family.as_ref()
    }

    /// Set (or clear, back to the ladder's code rung) the size
    /// code is set at, in points at this document's base size.
    pub fn set_code_text_size(&mut self, points: Option<f32>, cx: &mut Context<Self>) {
        if self.code_text_size != points {
            self.code_text_size = points;
            cx.notify();
        }
    }

    /// The code size override, if the host set one.
    pub fn code_text_size(&self) -> Option<f32> {
        self.code_text_size
    }

    /// Set (or clear, back to defaults) the central document
    /// typography. Applies on the next paint of every face
    /// (Reading/Live Preview/Block/Source all resolve through
    /// [`Self::resolved_typography`]), so open notes move live.
    pub fn set_document_typography(
        &mut self,
        doc: Option<markdown::DocumentTypography>,
        cx: &mut Context<Self>,
    ) {
        if self.document_typography != doc {
            self.document_typography = doc;
            cx.notify();
        }
    }

    pub fn document_typography(&self) -> Option<markdown::DocumentTypography> {
        self.document_typography
    }

    pub fn resolved_typography(&self, cx: &App) -> Typography {
        if let Some(typography) = self.typography {
            return typography;
        }
        let base = self.text_size.unwrap_or_else(theme::base_text_size);
        let resolved = text_size::resolve(self.text_size, cx);
        let mut typography = cx.typography().scaled(resolved / theme::base_text_size());
        // Code at the host's size, scaled by the same zoom ratio
        // the prose took, so `cmd-+` moves both together and
        // `cmd-0` returns code to exactly the configured size.
        if let Some(code) = self.code_text_size
            && base > 0.0
            && typography.code.size() > 0.0
        {
            let target = code * resolved / base;
            typography.code = typography
                .code
                .scaled(typography.code.scale * target / typography.code.size());
        }
        if let Some(doc) = self.document_typography {
            typography = typography.with_document(doc);
        }
        typography
    }

    /// Resolve relative image paths against `dir` — the document's own folder,
    /// for a document that keeps its pictures beside it. The stored URL stays
    /// as written.
    pub fn with_base(mut self, dir: impl Into<std::path::PathBuf>) -> Self {
        self.base = Some(dir.into());
        self
    }

    /// Change or clear the directory relative image paths resolve against.
    pub fn set_base(&mut self, dir: Option<std::path::PathBuf>, cx: &mut Context<Self>) {
        if self.base != dir {
            self.base = dir;
            cx.notify();
        }
    }

    /// The directory relative image paths resolve against, if one is set.
    pub fn base(&self) -> Option<&std::path::Path> {
        self.base.as_deref()
    }

    /// The box the document scrolls in, so typing off the bottom follows the
    /// caret down and a drag held past its top or bottom scrolls it.
    ///
    /// The host's rather than the editor's: a document goes in whatever pane
    /// the app gives it, and the gutter handle, the drop indicator and the
    /// menus are all placed absolutely against this editor's own origin — put
    /// the scroll box here and every one of them would be offset twice.
    pub fn with_scroll(mut self, handle: gpui::ScrollHandle) -> Self {
        self.scroll = Some(handle);
        self
    }

    /// Whether typewriter/focus mode is on: centred caret line, dim
    /// unfocused paragraphs.
    pub fn focus_mode(&self) -> bool {
        self.focus_mode
    }

    /// Turn typewriter/focus mode on or off. Turning it on centres
    /// the caret line at once; turning it off leaves the scroll
    /// where it stands and undims the document.
    pub fn set_focus_mode(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.focus_mode == enabled {
            return;
        }
        self.focus_mode = enabled;
        if enabled {
            self.reveal = Some(Reveal::Center);
        }
        cx.notify();
    }

    /// Whether the source view shows line numbers.
    pub fn line_numbers(&self) -> bool {
        self.line_numbers
    }

    /// Show or hide source-view line numbers. Blocks mode never
    /// paints them, whatever this says.
    pub fn set_line_numbers(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.line_numbers != enabled {
            self.line_numbers = enabled;
            cx.notify();
        }
    }

    /// The reveal an ordinary caret move owes the scroll box:
    /// centred under typewriter/focus mode, the least scroll
    /// otherwise.
    pub(super) fn caret_reveal(&self) -> Reveal {
        if self.focus_mode {
            Reveal::Center
        } else {
            Reveal::Nearest
        }
    }

    pub fn doc(&self) -> &Doc {
        &self.doc
    }

    pub fn selection(&self) -> Selection {
        self.selection
    }

    /// Put the selection somewhere — what a thread in a sidebar does when it is
    /// clicked, and what a caret restored with a document needs.
    ///
    /// Clamped, because the caller's range came from somewhere the document may
    /// have moved on from.
    pub fn select(&mut self, selection: Selection, cx: &mut Context<Self>) {
        self.select_revealing(selection, self.caret_reveal(), cx);
    }

    /// [`Self::select`], scrolling the caret's row to the top of the scroll
    /// box — what a jump to a heading wants, from either side of it.
    pub fn select_to_top(&mut self, selection: Selection, cx: &mut Context<Self>) {
        self.animate_reveal = false;
        self.scroll_anim = None;
        self.select_revealing(selection, Reveal::Top, cx);
    }

    /// [`Self::select_to_top`] as a smooth glide (an outline
    /// click), landing with a brief highlight wash on the
    /// target block. `animate: false` (reduced motion) lands
    /// at once, wash included only when animating.
    pub fn select_to_top_animated(
        &mut self,
        selection: Selection,
        animate: bool,
        cx: &mut Context<Self>,
    ) {
        self.animate_reveal = animate;
        self.scroll_anim = None;
        if animate {
            let block = selection.head.block;
            let len = self
                .doc
                .blocks
                .get(block)
                .and_then(|b| b.text_at(Part::Body))
                .map_or(0, |text| text.text.len());
            self.flash = Some(Selection::new(
                Cursor::new(block, Part::Body, 0),
                Cursor::new(block, Part::Body, len),
            ));
            self.flash_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(1100))
                    .await;
                this.update(cx, |this, cx| {
                    this.flash = None;
                    cx.notify();
                })
                .ok();
            }));
        } else {
            self.flash = None;
            self.flash_task = None;
        }
        self.select_revealing(selection, Reveal::Top, cx);
    }

    /// The jump highlight wash, for a reading surface painting
    /// the same document.
    pub fn flash(&self) -> Option<Selection> {
        self.flash
    }

    /// Where block `block` of the document as blocks read it — an
    /// outline row, a heading fragment — starts in whichever form it
    /// is being edited. In a text-buffer mode the block index is
    /// resolved against the source as parsed, landing at that
    /// block's first character in the buffer.
    fn block_top_selection(&self, block: usize) -> Option<Selection> {
        if self.blocks() {
            return Some(Selection::at(Cursor::new(block, Part::Body, 0)));
        }
        let source = self.source_text().to_string();
        let doc = markdown::parse(&source);
        let (_, offsets) =
            markdown::serialize_at_many(&doc, &[Cursor::new(block, Part::Body, 0)], &self.marks);
        offsets
            .first()
            .copied()
            .flatten()
            .map(|offset| Selection::at(Cursor::new(0, Part::Code, offset)))
    }

    /// Jump to the start of block `block`, scrolled to the top; a
    /// fold hiding it opens first.
    pub fn select_block_to_top(&mut self, block: usize, cx: &mut Context<Self>) {
        if let Some(selection) = self.block_top_selection(block) {
            self.select_to_top(selection, cx);
        }
    }

    /// [`Self::select_block_to_top`] as the outline's smooth glide
    /// (see [`Self::select_to_top_animated`]). The highlight wash is
    /// in block coordinates, so in a text-buffer mode it resolves
    /// empty and only the glide shows.
    pub fn select_block_to_top_animated(
        &mut self,
        block: usize,
        animate: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(selection) = self.block_top_selection(block) {
            self.select_to_top_animated(selection, animate, cx);
        }
    }

    fn select_revealing(&mut self, selection: Selection, reveal: Reveal, cx: &mut Context<Self>) {
        self.clear_extra();
        self.selection = selection.clamp(&self.doc);
        // A jump into a folded section — an outline click, a find hit —
        // opens the folds hiding its target rather than landing a caret
        // in a block that is not painted.
        if self.reveal_caret_block() {
            cx.emit(EditorEvent::FoldsChanged);
        }
        self.run.interrupt();
        self.reveal = Some(reveal);
        self.caret_moved();
        cx.notify();
    }

    /// Where everything landed last frame — blocks, pictures, a fence's
    /// language label, and the row rects of any range.
    ///
    /// Handed out whole rather than a method per question: an app placing
    /// chrome of its own asks the geometry, and which question it needs is not
    /// this crate's to guess. See [`markdown::BlockLayouts`].
    pub fn layouts(&self) -> &BlockLayouts {
        &self.layouts
    }

    /// Where the selection sits on screen, in window coordinates, so a host can
    /// float a toolbar at it.
    ///
    /// The head's row only — a selection spanning ten blocks wants its bubble
    /// where the pointer left off, not centred over the whole span. `None` when
    /// nothing is selected or the caret has not painted yet.
    pub fn selection_bounds(&self) -> Option<gpui::Bounds<gpui::Pixels>> {
        // The head alone. A bar centred over the whole selection wants
        // `layouts().rects(selection)`, which is every painted row of it.
        if self.selection.is_collapsed() {
            return None;
        }
        let (point, line_height) = self
            .layouts
            .position(self.selection.head, self.selection.affinity)?;
        Some(gpui::Bounds::new(
            point,
            gpui::size(gpui::px(theme::layout::LENGTH_0), line_height),
        ))
    }
}

impl EventEmitter<EditorEvent> for Editor {}

impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}
