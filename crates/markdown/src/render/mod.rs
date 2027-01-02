//! [`Doc`] → gpui elements.
//!
//! Numbers drive layout (sizes, line heights, paddings — the constants here);
//! colors are paint, read from [`Theme`]. Blocks are a flat list, so nesting is
//! left padding rather than nested containers, and the gap between two blocks
//! is decided by the pair: list items sit tight, everything else breathes.
//!
//! Ported from zeronsh/comet (MIT) and rebuilt against the flat block model.

use crate::AppExt as _;
use std::{
    cell::RefCell,
    collections::{BTreeSet, HashMap},
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
    path::Path,
    rc::Rc,
    sync::Arc,
};
use ui::{AppExt as _, widgets::Layout as _};

use gpui::{
    AnyElement, App, BorderStyle, Bounds, CursorStyle, ElementId, FontStyle, FontWeight, Hsla,
    ImageSource, InteractiveText, MouseButton, ObjectFit, Pixels, Point, SharedString,
    StrikethroughStyle, StyledImage as _, StyledText, TextAlign, TextLayout, TextRun,
    UnderlineStyle, Window, canvas, div, font, img, point, prelude::*, px, quad, size,
};
use theme::{TextStyle, Theme, Typeset};

use crate::{
    app::{preview, typography::Typography},
    doc::{
        Align, Block, BlockKind, Callout, Doc, Form, Mark, Part, Run, SharedBlock, Text, quote_runs,
    },
    fence::{
        self, CODE_PADDING_X, CODE_PADDING_Y, copy_button, fence_band, fence_note, fence_panel,
    },
    fold::FoldOptions,
    select::{Affinity, Cursor, Selection},
};

mod caps;
mod code;
mod column;
mod layouts;
mod live;
mod live_widgets;
pub(crate) mod math;
mod media;
#[cfg(feature = "mermaid")]
pub mod svg;
pub use media::{Bookmark, hover_bookmark};
pub mod selectable;
mod source;
mod table;
mod text;

use caps::*;
use code::*;
use column::*;
pub use layouts::*;
pub use live::{
    LiveHit, LiveHitKind, LiveTableStep, follow_live_link, live_all_foldable, live_enclosing,
    live_fold_range, live_foldable, live_hits, live_line_is_code, live_prose_ranges,
    live_table_step, render_live_preview,
};
use media::*;
pub use source::*;
use table::*;
pub use text::*;

// Block/list/heading spacing and list geometry live on
// `Typography` as em tokens (Obsidian defaults), so zoom scales
// the rhythm with the type instead of leaving fixed-pixel gaps.

/// How wide an ordered marker's column must be for `number` set at
/// `body_size`: at least the typography marker width, and enough for
/// every digit plus the period (fixed column wrapped the period).
fn ordered_marker_width(number: u64, body_size: f32, base: f32) -> f32 {
    let digits = number.to_string().len() as f32;
    base.max(body_size * (0.72 * digits + 0.38))
}

/// What a fence with no info string calls itself, in its header and in a
/// picker — one spelling, so the label and the menu row cannot disagree.
pub const PLAIN_LANGUAGE: &str = "Plain";
/// Width of the caret. Wider than a hairline, because it has to read at a
/// glance against the text it sits in.
const CARET_WIDTH: f32 = 1.5;
/// Inline code's wash is a rounded quad painted under the glyphs: a run's
/// `background_color` can only ever be a square box.
const INLINE_CODE_RADIUS: f32 = 4.5;
const INLINE_CODE_PAD_X: f32 = 2.0;
const INLINE_CODE_INSET_Y: f32 = 2.0;
/// A mention's hover card.
const MENTION_CARD_WIDTH: f32 = 320.0;
/// Bookmark metrics. Notion's card: 180px of image beside the text, and a
/// height that fits a title, two lines of blurb and a footer. A cover moves
/// that image above the text and gives it the card's full width at its own
/// ratio, as Apple's link previews (`LPLinkView`) do.
const CARD_HEIGHT: f32 = 116.0;
const CARD_IMAGE_WIDTH: f32 = 180.0;
/// A cover's height where the page has no image.
const CARD_COVER_HEIGHT: f32 = 200.0;
/// The tallest a cover grows; a taller image is cropped to it about its centre.
const CARD_COVER_MAX: f32 = 400.0;
/// Width over height of an Open Graph image, the 1200×630 Facebook, X,
/// LinkedIn and Slack ask a page for: a cover's shape until its image is in.
const CARD_COVER_RATIO: f32 = 1200.0 / 630.0;
const CARD_PADDING: f32 = 14.0;
const CARD_BORDER: f32 = 1.0;
const CARD_ICON: f32 = 16.0;
const CARD_COVER: f32 = 44.0;
/// Image metrics.
const IMAGE_EMPTY_HEIGHT: f32 = 52.0;
const CAPTION_GAP: f32 = 4.0;
/// What an image with no URL yet says, and what its caption says while empty.
const IMAGE_EMPTY: &str = "Add an image";
const CAPTION_HINT: &str = "Write a caption";
/// Table metrics. The design is frameless: hairlines between rows are the only
/// chrome — no outer box, no header fill, no rounding.
const TABLE_CELL_PADDING: f32 = 12.0;
/// Reserved lane for editor table controls, inside the block bounds.
pub const TABLE_CONTROL_SIZE: f32 = 16.0;
const TABLE_DIVIDER: f32 = 1.0;
/// Floor for a column's max-content share, so a short column ("1k") beside a
/// prose column keeps a readable width.
const TABLE_MIN_COLUMN_CONTENT: f32 = 48.0;
/// Narrowest a column wraps down to before the table scrolls instead.
const TABLE_MIN_COLUMN_WIDTH: f32 = 96.0;

/// What an image's one authored string is doing on the page.
///
/// SwiftUI keeps three things apart — `accessibilityLabel` for a reader that
/// cannot see, `.help` for the pointer, and a caption you compose out of a
/// `Text` under the picture. Markdown has one slot for all three, so this says
/// which of them it is playing here rather than in the document, where it is
/// the same string either way.
///
/// A named choice rather than a `bool`, so a surface that wants a third answer
/// gets a variant instead of a second flag.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Caption {
    /// Under the picture, where a caret can sit in it. The editor's shape.
    #[default]
    Shown,
    /// Kept by the document and painted nowhere — a picture on its own.
    Hidden,
}

/// Whether a fence paints the button that copies its text.
///
/// A named choice rather than a `bool`, the way [`Caption`] is.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum CopyButton {
    /// Floating at the top right of the band, on the pointer and off it.
    #[default]
    Shown,
    /// Painted nowhere. A document with this and no [`Editing::toggle`] holds
    /// no listener at all.
    Hidden,
}

/// A range the caller wants marked, and how: a wash under it, or
/// (for [`Annotation::Misspelled`]) a wavy underline.
///
/// None of what a comment or a highlight *says* is here: the caller keeps it
/// and hands over the range, the way it hands over a [`crate::Preview`]. A
/// closed set rather than a color, so the environment keeps deciding the paint.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[non_exhaustive]
pub enum Annotation {
    /// A thread still waiting on someone. The comment washes are
    /// [`crate::AppExt::set_comment_paint`]'s.
    #[default]
    Open,
    /// Answered, and kept for the record.
    Resolved,
    /// The one whose thread the reader has in front of them.
    Active,
    /// A reader's highlight, in the wash [`crate::AppExt::set_highlight_paint`]
    /// gives its colour.
    Highlight(crate::HighlightColor),
    /// A find hit.
    Match,
    /// The find hit the reader is on.
    Current,
    /// A misspelled word. Painted as a wavy underline in the theme's
    /// danger colour rather than a wash — the one annotation that is
    /// not a wash. Prose text paints it; code and source lines do
    /// not (spellcheckers exclude code, and a wash there would read
    /// as a find hit).
    Misspelled,
    /// An IME composition under way, underlined straight in the
    /// text colour the way every platform marks preedit text.
    /// Prose text paints it; code and source lines do not yet.
    Composing,
}

/// An [`Annotation`] resolved to what actually paints: a wash under
/// the text, or a misspelling's wavy underline over it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum AnnotationPaint {
    Wash(Hsla),
    Misspelled(Hsla),
    Composing(Hsla),
}

impl Annotation {
    fn paint(
        self,
        theme: &Theme,
        highlight: crate::HighlightPaint,
        find: crate::FindPaint,
        comment: crate::CommentPaint,
    ) -> AnnotationPaint {
        match self {
            Self::Open => AnnotationPaint::Wash(comment(theme).open),
            Self::Resolved => AnnotationPaint::Wash(comment(theme).resolved),
            Self::Active => AnnotationPaint::Wash(comment(theme).active),
            Self::Highlight(color) => AnnotationPaint::Wash(highlight(color, theme)),
            Self::Match => AnnotationPaint::Wash(find(theme).0),
            Self::Current => AnnotationPaint::Wash(find(theme).1),
            Self::Misspelled => AnnotationPaint::Misspelled(theme.danger),
            Self::Composing => AnnotationPaint::Composing(theme.text),
        }
    }
}

/// Handed the block whose checkbox was clicked — see [`Toggle::Handled`].
///
/// Shared rather than borrowed: the press listener it is cloned into outlives
/// the frame that built it.
pub type OnToggle = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// Handed the image block whose picture was clicked — see [`Editing::image`].
pub type OnImage = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// Handed the image block whose picture was right-pressed and the press's
/// window position — see [`Editing::image_menu`].
pub type OnImageMenu = Rc<dyn Fn(usize, Point<Pixels>, &mut Window, &mut App)>;

/// Handed the heading block a clicked `#fragment` link names — see
/// [`Editing::jump`].
pub type OnJump = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// Builds a picture's hover control from its block index and original URL.
/// `None` leaves that picture without one. An empty picture placeholder gets
/// none.
pub type ImageOverlay = Rc<dyn Fn(usize, &str, &mut Window, &mut App) -> Option<AnyElement>>;

/// Handed a fence's block index and its new code — see [`FenceHost::rewrite`].
pub type OnRewrite = Rc<dyn Fn(usize, String, &mut Window, &mut App)>;

/// Handed the block a painted fence is leaving — see [`FenceHost::leave`].
pub type OnLeave = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// Handed a resizable painted block's index and where its grip was pressed —
/// see [`FenceHost::resize`].
pub type OnResize = Rc<dyn Fn(usize, Pixels, &mut Window, &mut App)>;

/// What an editor lends the blocks an installed [`crate::BlockRenderer`]
/// paints — see [`Editing::fence`].
#[derive(Clone)]
pub struct FenceHost {
    /// Replaces the code of the fence at a block index, as an edit of the
    /// document.
    pub rewrite: OnRewrite,
    /// Hands the keyboard back to the document from inside the painted block
    /// at a block index. Dispatched by [`LeaveBlock`].
    pub leave: OnLeave,
    /// Starts a height drag off the grip along a resizable painted block's
    /// foot, from the press's window `y`. `None` paints no grip.
    pub resize: Option<OnResize>,
}

/// The key context around every painted fence. An editor's bindings stop at
/// it, so keys typed into a control the block paints stay that control's.
pub const PAINTED_CONTEXT: &str = "MarkdownPaintedBlock";

gpui::actions!(
    markdown,
    [
        /// Return focus from inside a painted fence to the document around it.
        LeaveBlock
    ]
);

/// The picture corner holding an app's hover control.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ImageOverlayCorner {
    TopLeft,
    TopRight,
    BottomLeft,
    #[default]
    BottomRight,
}

/// Who answers a press on a task block's checkbox.
///
/// Either variant paints the box as a control — the pointer over it is a hand.
/// [`Editing::toggle`] left unset paints it as a mark, and the press goes
/// wherever it would on any other glyph.
#[derive(Clone)]
pub enum Toggle {
    /// The box takes the press, stops it, and calls this with the block it
    /// belongs to. For a caller holding the [`Doc`] it renders itself.
    Handled(OnToggle),
    /// The box takes no press. The caller hit-tests
    /// [`BlockLayouts::checkbox_bounds`] in its own handler, which is what an
    /// editor does: the press it swallows is the one that also takes focus and
    /// closes an open menu, and the toggle belongs in the undo history beside
    /// the rest of its edits.
    HitTested,
}

/// What an editor paints over a document.
///
/// One value rather than six parameters, and the reason it is public: the
/// caret, the selection, the comment washes and the layout sink all arrive
/// together or not at all, and a read-only [`render`] sets none of them.
/// The fold set a render with no folding borrows.
static NO_FOLDS: BTreeSet<usize> = BTreeSet::new();

#[derive(Clone)]
pub struct Editing<'a> {
    /// The caret and what it has selected. `None` paints neither — a document
    /// nobody is editing.
    pub selection: Option<Selection>,
    /// Caret shape for this document alone, overriding the app-wide
    /// one: a modal editor paints a block caret in its normal mode
    /// without turning every text field's caret into one. `None`
    /// follows the app.
    pub caret_shape: Option<ui::input::CaretShape>,
    /// The blink's lit half. A caret painted on every frame reads as frozen,
    /// and the phase belongs to whoever owns the focus.
    pub caret_on: bool,
    /// Filled as the document paints, for a caller resolving clicks against it.
    ///
    /// Given, only the blocks near the part of the window the document shows
    /// are built, and it answers for those alone. The rest are placed at their
    /// last measured height, or a guess at one, and held in it across frames.
    pub layouts: Option<&'a BlockLayouts>,
    /// Ranges washed under the text, in the order given.
    pub annotations: &'a [(Selection, Annotation)],
    /// Shown on the caret's block while it holds nothing.
    pub placeholder: Option<SharedString>,
    pub caption: Caption,
    /// What to set the document in. `None` takes the installed
    /// [`Typography`] — a caller sizing one document apart from the rest
    /// passes [`Typography::scaled`].
    pub typography: Option<Typography>,
    pub text_color: Option<Hsla>,
    /// The family this document's prose is set in, overriding
    /// [`Theme::font_body`] for this render alone — a host whose
    /// source and reading views take different faces, or one
    /// document set apart from the rest. `None` follows the theme.
    pub font_body: Option<SharedString>,
    /// Makes a task block's checkbox a control, and says who answers the
    /// press. `None` paints a mark.
    pub toggle: Option<Toggle>,
    /// Handles a picture click with its block index, keeping the arrow cursor. A
    /// press and release more than a couple of pixels apart is a drag and
    /// calls nothing. The press still reaches whatever is under the picture.
    pub image: Option<OnImage>,
    /// Handles a right press on a picture with its block index and the press's
    /// window position, and stops the press. `None` lets it through to
    /// whatever is under the picture. [`crate::PictureMenu`] is what the menu
    /// offers.
    pub image_menu: Option<OnImageMenu>,
    /// An app control inset at `image_overlay_corner`, visible on hover.
    /// Its presses do not reach the picture. `None` adds no listeners.
    pub image_overlay: Option<ImageOverlay>,
    /// Corner for the picture control; defaults to bottom-right.
    pub image_overlay_corner: ImageOverlayCorner,
    /// Lets a painted fence rewrite its own code and give the keyboard back.
    /// `None` paints a fence that can do neither.
    pub fence: Option<FenceHost>,
    /// A painted block held at a height while its resize handle is dragged:
    /// the block index and the height, in place of the one the document says.
    pub sizing: Option<(usize, u32)>,
    /// Reserves lanes around tables for editor controls.
    pub table_controls: bool,
    /// Whether a fence offers to copy itself.
    pub copy: CopyButton,
    /// The directory a relative image path is joined onto. `None` leaves it
    /// relative, which gpui reads against the process's working directory.
    pub base: Option<&'a Path>,
    /// Blocks built wherever they are, alongside the ones near the part of the
    /// window the document shows — source lines, for [`render_source`]. The
    /// caret's and the selection anchor's are built without being named. Only
    /// read with `layouts` given.
    pub keep: &'a [usize],
    /// The scroll container the document sits in. When blocks above the text
    /// showing come out taller or shorter than they were placed at, its offset
    /// moves by the difference. Only read with `layouts` given.
    pub scroll: Option<&'a gpui::ScrollHandle>,
    /// Scrolls to the heading a clicked `#fragment` link names, matched by
    /// [`crate::app::link::heading`]. `None`, or a fragment naming no heading,
    /// makes the click do nothing.
    pub jump: Option<OnJump>,
    /// Fold overrides for callouts and `<details>`, by the block index
    /// they start at: `true` collapsed, `false` expanded. A block with
    /// no entry follows its source (`[!note]-`, `<details open>`). The
    /// editor owns this state; the source is never rewritten by a fold.
    pub callout_folds: &'a std::collections::HashMap<usize, bool>,
    /// Answers a press on a foldable callout's or `<details>`' chevron,
    /// with the block it starts at. `None` paints the chevron as a mark
    /// and the source's fold stands.
    pub callout_toggle: Option<OnToggle>,
    /// Blocks folded shut by the host (see [`crate::fold`]): each root's
    /// section is hidden, the root itself stays. Empty paints everything,
    /// which is what a read-only render wants.
    pub folded: &'a BTreeSet<usize>,
    /// Which fold kinds [`Self::folded`] may hide by — a root whose kind
    /// is off hides nothing, so switching a kind off in settings reveals
    /// its sections without forgetting the folds.
    pub fold_options: FoldOptions,
    /// Vertical relationship lines between nested list items
    /// (Obsidian's "Show indentation guides").
    pub indent_guides: bool,
    /// Puts the caret in the block a painted embed stands for, on a double
    /// press over it — an embed holds no text layout for a press to land
    /// in, and once the caret is in its block the embed paints as its
    /// link text again, ready to edit. `None` leaves a double press to
    /// whatever a press ordinarily does.
    pub activate: Option<OnJump>,
    /// Typewriter/focus mode: the caret's block, painted at full
    /// strength while every other block dims. `None` paints the whole
    /// document evenly. Blocks the selection touches never dim, so a
    /// swept-out selection stays readable end to end.
    pub focus_block: Option<usize>,
    /// Typewriter/focus mode in the source view: the caret's line.
    /// Lines outside its paragraph (the run of non-blank lines around
    /// it) dim. Only read by [`render_source`].
    pub focus_line: Option<usize>,
    /// Source-view line numbers, overriding the installed
    /// [`crate::SourceStyle`]. `None` follows the style (which shows
    /// them by default). Only read by [`render_source`].
    pub line_numbers: Option<bool>,
}

impl Editing<'_> {
    fn theme(&self, cx: &App) -> Theme {
        let mut theme = Theme::of(cx).clone();
        if let Some(color) = self.text_color {
            theme.text = color;
        }
        if let Some(family) = &self.font_body {
            theme.font_body = family.clone();
        }
        theme
    }
}

/// Opacity a block paints at under typewriter/focus mode: full for
/// the caret's block and anything the selection touches, dimmed for
/// the rest. Without a focus block everything is full strength.
pub fn focus_opacity(
    focus_block: Option<usize>,
    block: usize,
    selection: Option<Selection>,
) -> f32 {
    match focus_block {
        None => 1.0,
        Some(focus) if focus == block || selection_touches(selection, block) => 1.0,
        Some(_) => FOCUS_DIM_OPACITY,
    }
}

/// How far unfocused blocks/lines fade in typewriter/focus mode.
pub const FOCUS_DIM_OPACITY: f32 = 0.32;

impl Default for Editing<'_> {
    fn default() -> Self {
        Self {
            selection: None,
            caret_shape: None,
            // Lit, so that a caller setting a selection and nothing else gets a
            // caret rather than a mystery.
            caret_on: true,
            layouts: None,
            annotations: &[],
            placeholder: None,
            caption: Caption::default(),
            typography: None,
            text_color: None,
            font_body: None,
            toggle: None,
            image: None,
            image_menu: None,
            image_overlay: None,
            image_overlay_corner: ImageOverlayCorner::BottomRight,
            fence: None,
            sizing: None,
            table_controls: false,
            copy: CopyButton::default(),
            base: None,
            keep: &[],
            scroll: None,
            jump: None,
            activate: None,
            callout_folds: &EMPTY_FOLDS,
            callout_toggle: None,
            folded: &NO_FOLDS,
            fold_options: FoldOptions::default(),
            indent_guides: false,
            focus_block: None,
            focus_line: None,
            line_numbers: None,
        }
    }
}

/// The folds a read-only render follows: the source's own.
static EMPTY_FOLDS: std::sync::LazyLock<std::collections::HashMap<usize, bool>> =
    std::sync::LazyLock::new(std::collections::HashMap::new);

/// What the editor needs painted into one text: which text it is, where the
/// caret sits, and where to record the layout a click resolves against.
///
/// One bundle rather than four parameters threaded through every block arm —
/// a read-only render builds it with no caret and no sink, and pays nothing.
#[derive(Clone, Copy)]
struct Overlay<'a> {
    block: usize,
    part: Part,
    selection: Option<Selection>,
    caret_on: bool,
    caret_shape: ui::input::CaretShape,
    caret_height: ui::input::CaretHeight,
    caret_inactive: ui::input::InactiveCaret,
    /// A block caret is hollow, and cuts no glyph out, while this is false.
    window_active: bool,
    layouts: Option<&'a BlockLayouts>,
    /// Ranges washed under the text, in the order the caller gave them.
    annotations: &'a [(Selection, Annotation)],
    /// Shown on the caret's block while it holds nothing. The renderer is the
    /// only thing that knows where that text sits, so the string comes to it.
    placeholder: Option<&'a SharedString>,
    caption: Caption,
    /// Borrowed so [`Overlay`] stays `Copy` — the clone is made at the one
    /// press listener that needs an owned handle.
    toggle: Option<&'a Toggle>,
    image: Option<&'a OnImage>,
    image_menu: Option<&'a OnImageMenu>,
    image_overlay: Option<&'a ImageOverlay>,
    image_overlay_corner: ImageOverlayCorner,
    fence: Option<&'a FenceHost>,
    sizing: Option<(usize, u32)>,
    table_controls: bool,
    copy: CopyButton,
    base: Option<&'a Path>,
    highlight: crate::HighlightPaint,
    find: crate::FindPaint,
    comment: crate::CommentPaint,
    jump: Option<&'a crate::app::link::Jump>,
    activate: Option<&'a OnJump>,
    /// This block is an embed past [`MAX_EMBEDS_PER_DOC`] in its
    /// document: it paints the cap notice, not the transclusion.
    embed_capped: bool,
    /// Answers a fold chevron press — see [`Editing::callout_toggle`].
    callout_toggle: Option<&'a OnToggle>,
    /// This block's callout or `<details>` is folded shut.
    folded: bool,
    /// Paint indentation guides for this block's nesting.
    indent_guides: bool,
    /// This block roots a fold that is currently shut: it wears the
    /// ellipsis that says content is hidden under it.
    folded_root: bool,
}

/// What a resizable painted block carries besides itself: where it landed,
/// for the height drag, and the grip along its foot that starts one, shown
/// while the block is hovered or being sized.
fn resizable(overlay: &Overlay, theme: &Theme) -> Vec<AnyElement> {
    let ix = overlay.block;
    let mut parts = Vec::new();
    if let Some(layouts) = overlay.layouts {
        let layouts = layouts.clone();
        parts.push(
            canvas(
                move |bounds, _, _| layouts.record_painted(ix, bounds),
                |_, _, _, _| (),
            )
            .absolute()
            .size_full()
            .into_any_element(),
        );
    }
    if let Some(resize) = overlay.fence.and_then(|host| host.resize.clone()) {
        let dragging = overlay.held_height().is_some();
        // Inside the block's foot rather than across its edge: the grip is
        // shown while the block is hovered, and the pointer has to stay over
        // the block to reach it. A strip only as wide as it needs, so the
        // controls a block keeps in its corners stay pressable.
        parts.push(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .flex()
                .justify_center()
                .child(
                    theme
                        .grip_handle()
                        .id(ElementId::named_usize("painted-grip", ix))
                        .debug_selector(|| "painted-grip".into())
                        .w(px(PAINTED_GRIP_WIDTH))
                        .when(!dragging, |el| {
                            el.invisible()
                                .group_hover(painted_group(ix), |el| el.visible())
                        })
                        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                            cx.stop_propagation();
                            resize(ix, event.position.y, window, cx);
                        }),
                )
                .into_any_element(),
        );
    }
    parts
}

/// How wide the grip along a resizable painted block's foot can be pressed.
const PAINTED_GRIP_WIDTH: f32 = 120.0;

fn painted_group(ix: usize) -> SharedString {
    SharedString::from(format!("painted-{ix}"))
}

impl<'a> Overlay<'a> {
    fn at(self, part: Part) -> Self {
        Self { part, ..self }
    }

    /// The height this block's resize handle is holding it at, if it is.
    fn held_height(&self) -> Option<u32> {
        self.sizing
            .filter(|(ix, _)| *ix == self.block)
            .map(|(_, height)| height)
    }

    fn here(&self) -> Cursor {
        Cursor::new(self.block, self.part, 0)
    }

    /// The caret to paint: where it is, only on the blink's lit half, and
    /// never over a non-empty selection.
    ///
    /// Separate from [`Self::caret`] because the blink must not reach anything
    /// but the quad — a block whose paint depends on holding the caret would
    /// otherwise swap itself out twice a second.
    fn caret_painted(&self) -> Option<usize> {
        let collapsed = self.selection.is_some_and(|s| s.is_collapsed());
        let shown = self
            .caret_shape
            .shown(self.window_active, self.caret_inactive);
        (self.caret_on && collapsed && shown)
            .then(|| self.caret())
            .flatten()
    }

    /// The caret's row at a soft wrap.
    fn affinity(&self) -> Affinity {
        self.selection
            .map_or_else(Affinity::default, |selection| selection.affinity)
    }

    /// The grapheme after the caret, which a solid block covers. None at the
    /// end of a row before a wrap, where that grapheme starts the next row.
    fn covered(&self, text: &str, offset: usize) -> Option<Range<usize>> {
        (self.affinity() == Affinity::Downstream)
            .then(|| glyph_at(text, offset))
            .flatten()
    }

    fn caret_hollow(&self) -> bool {
        !self.window_active
    }

    /// The caret's byte offset, if the head is in *this* text.
    fn caret(&self) -> Option<usize> {
        self.selection
            .map(|selection| selection.head)
            .filter(|head| head.block == self.block && head.part == self.part)
            .map(|head| head.offset)
    }

    /// The selected slice of this text, clipped to it.
    fn selected(&self, len: usize) -> Option<Range<usize>> {
        self.clip(self.selection?, len)
    }

    /// The annotated slices of this text, already resolved to their paint —
    /// the wash goes into a `move` closure that the theme does not travel into.
    fn annotated(&self, len: usize, theme: &Theme) -> Vec<(Range<usize>, AnnotationPaint)> {
        self.annotations
            .iter()
            .filter_map(|(range, kind)| {
                Some((
                    self.clip(*range, len)?,
                    kind.paint(theme, self.highlight, self.find, self.comment),
                ))
            })
            .collect()
    }

    /// A range clipped to this text, and `None` when it does not reach it.
    ///
    /// The comparison is on `(block, part)` alone: a range covers this text
    /// entirely when it starts before and ends after, and the offsets only
    /// matter at the two ends.
    fn clip(&self, selection: Selection, len: usize) -> Option<Range<usize>> {
        if selection.is_collapsed() {
            return None;
        }
        let (start, end) = selection.ordered();
        let here = self.here();
        let (first, last) = (
            Cursor::new(start.block, start.part, 0),
            Cursor::new(end.block, end.part, 0),
        );
        if here < first || here > last {
            return None;
        }
        let from = if here == first { start.offset } else { 0 };
        let to = if here == last { end.offset } else { len };
        (from < to).then_some(from..to.min(len))
    }

    /// Whether the selection touches this block at all. Paint caps
    /// (see [`caps`]) lift while it does, so the caret is never in
    /// text that was not painted.
    fn selection_touches_block(&self) -> bool {
        let Some(selection) = self.selection else {
            return false;
        };
        let (start, end) = selection.ordered();
        start.block <= self.block && self.block <= end.block
    }

    /// Whether a block painting something a caret cannot enter — a rule, a
    /// picture — falls inside the selection, and so should show that it is
    /// going to be taken.
    fn covers_block(&self) -> bool {
        let Some(selection) = self.selection.filter(|s| !s.is_collapsed()) else {
            return false;
        };
        let (start, end) = selection.ordered();
        start.block < self.block && self.block < end.block
    }
}

/// What gpui loads for an image URL as written in a document.
///
/// Anything with `://` is fetched as it stands. Anything else is a file: an
/// absolute path as it stands, a relative one joined onto `base` when there is
/// one.
pub fn image_source(url: &str, base: Option<&Path>) -> ImageSource {
    if url.contains("://") {
        return SharedString::from(url.to_string()).into();
    }
    // gpui reads a file only from a `PathBuf` — handed a string it looks for
    // an asset built into the binary and paints nothing.
    match base {
        Some(base) => base.join(url).into(),
        None => std::path::PathBuf::from(url).into(),
    }
}

/// Parse and render in one step — the common case for read-only content.
pub fn markdown(source: &str, window: &mut Window, cx: &mut App) -> AnyElement {
    let doc = crate::parse_with(source, &cx.marks());
    render(&doc, Caption::default(), window, cx)
}

/// Render a document.
pub fn render(doc: &Doc, caption: Caption, window: &mut Window, cx: &mut App) -> AnyElement {
    render_with(
        doc,
        Editing {
            caption,
            ..Editing::default()
        },
        window,
        cx,
    )
}

/// Render a document with a caret and a selection in it.
///
/// Both are painted from the shaped text's own layout handle, the same way the
/// inline-code wash is; layout does not depend on where the caret sits. The
/// editor supplies the selection and owns the focus and the keys.
pub fn render_with(doc: &Doc, editing: Editing, window: &mut Window, cx: &mut App) -> AnyElement {
    let theme = editing.theme(cx);
    let Editing {
        selection,
        caret_shape,
        caret_on,
        layouts,
        annotations,
        placeholder,
        caption,
        typography,
        text_color: _,
        font_body: _,
        toggle,
        image,
        image_menu,
        image_overlay,
        image_overlay_corner,
        fence,
        sizing,
        table_controls,
        copy,
        base,
        keep,
        scroll,
        jump,
        activate,
        callout_folds,
        callout_toggle,
        folded,
        fold_options,
        indent_guides,
        focus_block,
        focus_line: _,
        line_numbers: _,
    } = editing;
    let typography = typography.unwrap_or_else(|| cx.typography());
    let highlight = crate::paint::marks::highlight_paint_of(cx);
    let find = crate::paint::find::find_paint_of(cx);
    let comment = crate::paint::comment::comment_paint_of(cx);
    let jump = jump.map(|to| crate::app::link::Jump::new(doc, to));
    let runs = quote_runs(
        doc.blocks
            .iter()
            .map(|block| (block.quote.clone(), block.indent)),
    );
    let embed_capped = embed_capped_blocks(doc);
    let (callout_folded, callout_hidden) = fold_state(doc, &runs, callout_folds, selection);
    // What the host's folds hide, unioned with callout/details/comment
    // hiding. A hidden block keeps its index — the caret, anchors and
    // layouts all speak in block indices — it simply takes no height,
    // no gap, and is never built.
    let host_hidden = crate::fold::hidden(&doc.blocks, folded, fold_options);
    let hidden: Rc<[bool]> = callout_hidden
        .iter()
        .zip(&host_hidden)
        .map(|(callout, host)| *callout || *host)
        .collect();
    let folded_roots: Rc<[bool]> = (0..doc.blocks.len())
        .map(|ix| {
            folded.contains(&ix) && crate::fold::foldable(&doc.blocks, ix, fold_options).is_some()
        })
        .collect();
    // Shared, not cloned into both the column and what builds its
    // blocks: at 50k blocks every per-frame Vec clone is real work.
    // One pass with the hidden mask applied inline (this used to
    // build the gaps, then rebuild them zeroed for hidden blocks).
    let gaps: Rc<[Pixels]> = doc
        .blocks
        .iter()
        .enumerate()
        .map(|(ix, block)| {
            if hidden[ix] {
                return px(theme::layout::LENGTH_0);
            }
            px(match doc.blocks.get(ix.wrapping_sub(1)) {
                None => 0.0,
                Some(previous) if tight(previous, block) => typography.list_gap(),
                Some(_) => match &block.kind {
                    BlockKind::Heading { level, .. } => typography.heading_top(*level),
                    _ if matches!(doc.blocks[ix - 1].kind, BlockKind::Heading { .. }) => {
                        typography.heading_bottom()
                    }
                    _ => typography.block_gap(),
                },
            })
        })
        .collect();

    let Some(layouts) = layouts else {
        let mut column = div().flex().flex_col();
        for (ix, block) in doc.blocks.iter().enumerate() {
            if hidden[ix] {
                continue;
            }
            let overlay = Overlay {
                block: ix,
                part: Part::Body,
                selection,
                caret_on,
                caret_shape: caret_shape.unwrap_or_else(|| cx.caret_shape()),
                caret_height: cx.caret_height(),
                caret_inactive: cx.inactive_caret(),
                window_active: window.is_window_active(),
                layouts: None,
                annotations,
                placeholder: placeholder.as_ref(),
                caption,
                toggle: toggle.as_ref(),
                image: image.as_ref(),
                image_menu: image_menu.as_ref(),
                image_overlay: image_overlay.as_ref(),
                image_overlay_corner,
                fence: fence.as_ref(),
                sizing,
                table_controls,
                copy,
                base,
                highlight,
                find,
                comment,
                jump: jump.as_ref(),
                activate: activate.as_ref(),
                embed_capped: embed_capped.get(ix).copied().unwrap_or(false),
                callout_toggle: callout_toggle.as_ref(),
                folded: callout_folded[ix],
                indent_guides,
                folded_root: folded_roots[ix],
            };
            if hidden[ix] {
                continue;
            }
            let quote = Quote {
                run: runs[ix],
                gap: gaps[ix],
                folded: callout_folded[ix],
            };
            column = column.child(
                block_box(block, quote, overlay, &typography, &theme, window, cx)
                    .mt(gaps[ix])
                    .opacity(focus_opacity(focus_block, ix, selection)),
            );
        }
        return column.into_any_element();
    };

    let keys: Vec<u64> = layouts
        .hashes(&doc.blocks)
        .into_iter()
        .zip(&runs)
        .enumerate()
        .map(|(ix, (hash, run))| {
            block_key(
                hash,
                *run,
                &typography,
                table_controls,
                hidden[ix] || callout_folded[ix] || folded_roots[ix],
            )
        })
        .collect();
    layouts.prune(&keys);
    let guesses: Vec<Guess> = doc
        .blocks
        .iter()
        .enumerate()
        .zip(&runs)
        .map(|((ix, block), run)| {
            let mut guess = guess(block, *run, &typography, selection_touches(selection, ix));
            if hidden[ix] {
                guess = Guess {
                    chars: 0,
                    line: px(theme::layout::LENGTH_0),
                    rows: 0,
                    extra: px(theme::layout::LENGTH_0),
                    indent: px(theme::layout::LENGTH_0),
                };
            } else if callout_folded[ix] {
                // A folded callout's first block paints its label alone.
                guess.chars = 0;
                guess.rows = 0;
            }
            if table_controls && matches!(block.kind, BlockKind::Table { .. }) {
                guess.extra += px(2.0 * TABLE_CONTROL_SIZE);
            }
            guess
        })
        .collect();
    let mut kept = keep.to_vec();
    kept.extend(selection.map(|selection| selection.head.block));
    kept.extend(selection.map(|selection| selection.anchor.block));
    let owned = Owned {
        blocks: doc.blocks.clone(),
        runs,
        gaps: gaps.clone(),
        embed_capped,
        selection,
        caret_shape,
        caret_on,
        layouts: layouts.clone(),
        annotations: annotations.to_vec(),
        placeholder,
        caption,
        toggle,
        image,
        image_menu,
        image_overlay,
        image_overlay_corner,
        fence,
        sizing,
        table_controls,
        copy,
        base: base.map(Path::to_path_buf),
        highlight,
        find,
        comment,
        jump,
        activate,
        callout_toggle,
        folded: callout_folded.clone(),
        focus_block,
        hidden: hidden.clone(),
        indent_guides,
        folded_roots: folded_roots.clone(),
        typography,
        theme,
    };
    Column {
        layouts: layouts.clone(),
        keys: keys.into(),
        hidden,
        gaps,
        guesses: guesses.into(),
        keep: kept,
        scroll: scroll.cloned(),
        item_of: Rc::new(|at| at.block),
        build: Box::new(move |ix, window, cx| {
            let overlay = Overlay {
                block: ix,
                part: Part::Body,
                selection: owned.selection,
                caret_on: owned.caret_on,
                caret_shape: owned.caret_shape.unwrap_or_else(|| cx.caret_shape()),
                caret_height: cx.caret_height(),
                caret_inactive: cx.inactive_caret(),
                window_active: window.is_window_active(),
                layouts: Some(&owned.layouts),
                annotations: &owned.annotations,
                placeholder: owned.placeholder.as_ref(),
                caption: owned.caption,
                toggle: owned.toggle.as_ref(),
                image: owned.image.as_ref(),
                image_menu: owned.image_menu.as_ref(),
                image_overlay: owned.image_overlay.as_ref(),
                image_overlay_corner: owned.image_overlay_corner,
                fence: owned.fence.as_ref(),
                sizing: owned.sizing,
                table_controls: owned.table_controls,
                copy: owned.copy,
                base: owned.base.as_deref(),
                highlight: owned.highlight,
                find: owned.find,
                comment: owned.comment,
                jump: owned.jump.as_ref(),
                activate: owned.activate.as_ref(),
                embed_capped: owned.embed_capped.get(ix).copied().unwrap_or(false),
                callout_toggle: owned.callout_toggle.as_ref(),
                folded: owned.folded[ix],
                indent_guides: owned.indent_guides,
                folded_root: owned.folded_roots.get(ix).copied().unwrap_or(false),
            };
            if owned.hidden[ix] {
                return div().h(px(theme::layout::HEIGHT_0)).into_any_element();
            }
            let quote = Quote {
                run: owned.runs[ix],
                gap: owned.gaps[ix],
                folded: owned.folded[ix],
            };
            block_box(
                &owned.blocks[ix],
                quote,
                overlay,
                &owned.typography,
                &owned.theme,
                window,
                cx,
            )
            .opacity(focus_opacity(owned.focus_block, ix, owned.selection))
            .into_any_element()
        }),
    }
    .into_any_element()
}

/// What [`Column`] builds a block from, owned so it can build one at prepaint.
struct Owned {
    blocks: Vec<SharedBlock>,
    runs: Vec<Option<Run>>,
    gaps: Rc<[Pixels]>,
    /// Per-block embed cap flags; empty when the document is within
    /// [`MAX_EMBEDS_PER_DOC`], so ordinary notes allocate nothing.
    embed_capped: Rc<[bool]>,
    selection: Option<Selection>,
    caret_shape: Option<ui::input::CaretShape>,
    caret_on: bool,
    layouts: BlockLayouts,
    annotations: Vec<(Selection, Annotation)>,
    placeholder: Option<SharedString>,
    caption: Caption,
    toggle: Option<Toggle>,
    image: Option<OnImage>,
    image_menu: Option<OnImageMenu>,
    image_overlay: Option<ImageOverlay>,
    image_overlay_corner: ImageOverlayCorner,
    fence: Option<FenceHost>,
    sizing: Option<(usize, u32)>,
    table_controls: bool,
    copy: CopyButton,
    base: Option<std::path::PathBuf>,
    highlight: crate::HighlightPaint,
    find: crate::FindPaint,
    comment: crate::CommentPaint,
    jump: Option<crate::app::link::Jump>,
    activate: Option<OnJump>,
    callout_toggle: Option<OnToggle>,
    folded: Rc<[bool]>,
    focus_block: Option<usize>,
    hidden: Rc<[bool]>,
    indent_guides: bool,
    folded_roots: Rc<[bool]>,
    typography: Typography,
    theme: Theme,
}

/// Where a block stands in a blockquote, and the gap above it that a bar
/// carried on from the block before has to cross.
#[derive(Clone, Copy)]
struct Quote {
    run: Option<Run>,
    gap: Pixels,
    /// The callout this block heads is folded: label only.
    folded: bool,
}

/// Which blocks are folded shut, and which paint nothing at all: a
/// folded callout's body, a paragraph that is only an Obsidian comment,
/// an HTML comment block. A selection inside a fold or a comment
/// unhides it — the caret is never in text that is not painted.
fn fold_state(
    doc: &Doc,
    runs: &[Option<Run>],
    folds: &std::collections::HashMap<usize, bool>,
    selection: Option<Selection>,
) -> (Rc<[bool]>, Rc<[bool]>) {
    let mut folded = vec![false; doc.blocks.len()];
    let mut hidden = vec![false; doc.blocks.len()];
    let selected = |ix: usize| selection_touches(selection, ix);
    for (ix, block) in doc.blocks.iter().enumerate() {
        // A lone comment is source, not reading matter.
        if sole_comment(block) && !selected(ix) {
            hidden[ix] = true;
        }
        if let BlockKind::Html(raw) = &block.kind {
            if crate::raw_html::is_comment(raw) && !selected(ix) {
                hidden[ix] = true;
            }
            if let Some(details) = crate::raw_html::details_of(raw) {
                folded[ix] = folds.get(&ix).copied().unwrap_or(!details.open);
            }
        }
        // A callout's fold is decided at its first block and hides the
        // rest of the run.
        if runs[ix].is_some_and(|run| run.first)
            && let Some(callout) = block.quote.as_ref().and_then(|quote| quote.alert.as_ref())
            && callout.foldable()
        {
            let mut end = ix + 1;
            while end < doc.blocks.len() && runs[end].is_some_and(|run| !run.first) {
                end += 1;
            }
            let touched = (ix..end).any(|at| selected(at));
            if folds
                .get(&ix)
                .copied()
                .unwrap_or(callout.starts_collapsed())
                && !touched
            {
                folded[ix] = true;
                for at in ix + 1..end {
                    hidden[at] = true;
                }
            }
        }
    }
    (folded.into(), hidden.into())
}

/// A paragraph holding nothing but an Obsidian comment.
fn sole_comment(block: &Block) -> bool {
    let BlockKind::Paragraph(text) = &block.kind else {
        return false;
    };
    let mut covered = vec![false; text.text.len()];
    let mut any = false;
    for span in &text.marks {
        if span.mark == Mark::Comment {
            any = true;
            for slot in covered
                .iter_mut()
                .take(span.range.end)
                .skip(span.range.start)
            {
                *slot = true;
            }
        }
    }
    any && text
        .text
        .char_indices()
        .all(|(at, c)| covered[at] || c.is_whitespace())
}

/// The space between a blockquote's bar and the text inside it.
const QUOTE_INSET: f32 = 12.0;
const QUOTE_BAR: f32 = 2.0;

/// A block's box: its indent outside, and inside it the recorder and the
/// block itself.
fn block_box(
    block: &Block,
    quote: Quote,
    overlay: Overlay,
    typography: &Typography,
    theme: &Theme,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Div {
    let ix = overlay.block;
    // The block's own box, recorded for a gutter handle and a drop target.
    // A rule and an image hold no text, so a layout would not find them.
    let frame = overlay.layouts.map(|layouts| {
        let layouts = layouts.clone();
        canvas(
            move |bounds, _, _| layouts.record_block(ix, bounds),
            |_, _, _, _| (),
        )
        .absolute()
        .size_full()
    });
    // The indent sits on the outside and the recorder on the inside, so what
    // is recorded is the box the block's text actually occupies. Recorded
    // outside the padding, every level answered with the same left edge, and a
    // gutter handle placed from it stayed at the margin while the block it
    // belongs to moved right.
    // Indentation guides: one hairline per nesting level, under the
    // parent item's marker, reaching up across the gap so a run of
    // children reads as one connected outline. Quoted blocks sit inset
    // from their indent, so guides there would point at nothing.
    let guides: Vec<AnyElement> = if overlay.indent_guides && block.quote.is_none() {
        (1..=block.indent)
            .map(|level| {
                div()
                    .absolute()
                    .left(px((level - 1) as f32 * typography.indent() + 3.0))
                    .top(-quote.gap)
                    .bottom_0()
                    .w(px(theme::layout::WIDTH_1))
                    .bg(theme.border)
                    .into_any_element()
            })
            .collect()
    } else {
        Vec::new()
    };
    div()
        .relative()
        .children(guides)
        // Everything a block draws — cards, bands, captions — is set in the
        // document's face unless it names its own.
        .font_family(theme.font_body.clone())
        .pl(px(block.indent as f32 * typography.indent()))
        .child(
            div()
                .relative()
                .children(frame)
                // What a caret cannot enter still has to show it is inside the
                // selection, or a rule between two paragraphs looks untouched
                // right up until it disappears.
                .when(overlay.covers_block() && block.opaque(), |el| {
                    el.rounded(px(theme::layout::RADIUS_4)).bg(theme.selection)
                })
                .child(quoted(
                    block,
                    quote,
                    overlay,
                    block_element(block, overlay, typography, theme, window, cx),
                    typography,
                    theme,
                ))
                // A shut fold says so: Obsidian's ellipsis after the
                // heading, here a pill at the row's end so it never
                // covers the text it stands for.
                .when(overlay.folded_root, |el| {
                    el.child(
                        div()
                            .absolute()
                            .right_0()
                            .top_0()
                            .px(px(theme::layout::SPACE_6))
                            .rounded_full()
                            .bg(theme.surface_raised)
                            .border_1()
                            .border_color(theme.border_faint)
                            .text_size(px(typography.body.size()))
                            .line_height(px(typography.body.line_height()))
                            .text_color(theme.text_muted)
                            .child("…"),
                    )
                }),
        )
}

/// A block inside a blockquote: the bar at the quote's level, the alert's
/// label over the first block, and the block itself inset from the bar.
///
/// Each block paints its own piece of the bar, reaching up across the gap to
/// the block before it, so a run shows one unbroken bar.
fn quoted(
    block: &Block,
    quote: Quote,
    overlay: Overlay,
    element: AnyElement,
    typography: &Typography,
    theme: &Theme,
) -> AnyElement {
    let (Some(run), Some(quoted)) = (quote.run, block.quote.as_ref()) else {
        return element;
    };
    let callout = quoted.alert.as_ref();
    let color = callout.map_or(theme.border_strong, |alert| alert_color(alert, theme));
    let label = callout.filter(|_| run.first).map(|alert| {
        let icon = ui::icons::Icon::named(alert.icon_name())
            .unwrap_or_else(|| ui::icons::Icon::glyph(ui::icons::glyph::Info));
        let title = strip_comments(&alert.label());
        let mut row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(theme::layout::SPACE_6))
            .pb(px(theme::layout::SPACE_2))
            .text_size(px(typography.body.size()))
            .line_height(px(typography.body.line_height()))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(color)
            .child(
                ui::icons::icon(icon)
                    .size(px(theme::layout::SIZE_15))
                    .text_color(color),
            )
            .child(title);
        if alert.foldable() {
            let glyph = if quote.folded {
                ui::icons::glyph::ChevronRight
            } else {
                ui::icons::glyph::ChevronDown
            };
            let mut chevron = div()
                .id(ElementId::named_usize("callout-fold", overlay.block))
                .flex()
                .items_center()
                .child(
                    ui::icons::icon(glyph)
                        .size(px(theme::layout::SIZE_15))
                        .text_color(color),
                );
            if let Some(toggle) = overlay.callout_toggle.cloned() {
                let ix = overlay.block;
                chevron = chevron.cursor_pointer().on_mouse_down(
                    MouseButton::Left,
                    move |_, window, cx| {
                        cx.stop_propagation();
                        toggle(ix, window, cx);
                    },
                );
            }
            row = row.child(chevron);
        }
        row
    });
    let bar = div()
        .absolute()
        .left(px(
            -((block.indent - run.level.min(block.indent)) as f32) * typography.indent()
        ))
        .top(if run.first {
            px(theme::layout::LENGTH_0)
        } else {
            -quote.gap
        })
        .bottom_0()
        .w(px(QUOTE_BAR))
        .bg(color);
    let mut body = div()
        .relative()
        .child(bar)
        .pl(px(QUOTE_BAR + QUOTE_INSET))
        .pr(px(theme::layout::SPACE_10))
        .py(px(theme::layout::SPACE_2))
        .text_color(theme.text_muted)
        .children(label);
    // A folded callout paints its label alone; the body blocks are
    // hidden by `fold_state`, and this first block's own text with them.
    if !quote.folded {
        body = body.child(element);
    }
    if callout.is_some() {
        body = body
            .bg(color.opacity(0.08))
            .rounded(px(theme::layout::RADIUS_6));
    }
    body.into_any_element()
}

/// A callout title with any `%%comment%%` taken out: the comment is
/// source the reader was not meant to see, title included.
fn strip_comments(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    let mut rest = title;
    while let Some(at) = rest.find("%%") {
        out.push_str(&rest[..at]);
        match rest[at + 2..].find("%%") {
            Some(close) => rest = &rest[at + 2 + close + 2..],
            None => {
                out.push_str(&rest[at..]);
                return out.trim().to_string();
            }
        }
    }
    out.push_str(rest);
    out.trim().to_string()
}

/// What a block's height is cached under: its content and the type it is set
/// in, so an edit elsewhere that shifts its index keeps the height.
fn block_key(
    block: u64,
    run: Option<Run>,
    typography: &Typography,
    table_controls: bool,
    folded: bool,
) -> u64 {
    let mut hasher = DefaultHasher::new();
    folded.hash(&mut hasher);
    table_controls.hash(&mut hasher);
    block.hash(&mut hasher);
    run.map(|run| run.first).hash(&mut hasher);
    typography.body.size().to_bits().hash(&mut hasher);
    typography.body.line_height().to_bits().hash(&mut hasher);
    hasher.finish()
}

/// Whether `selection` touches block `ix` — the paint caps in
/// [`caps`] lift for that block.
fn selection_touches(selection: Option<Selection>, ix: usize) -> bool {
    let Some(selection) = selection else {
        return false;
    };
    let (start, end) = selection.ordered();
    start.block <= ix && ix <= end.block
}

/// The text of a block that paints an embed when it holds nothing
/// else, if it is that shape.
fn embed_text(block: &Block) -> Option<&Text> {
    match &block.kind {
        BlockKind::Paragraph(text)
        | BlockKind::Bullet(text)
        | BlockKind::Ordered { text, .. }
        | BlockKind::Task { text, .. } => Some(text),
        _ => None,
    }
}

/// Per-block flags for embeds past [`MAX_EMBEDS_PER_DOC`]. Empty —
/// allocating nothing — for a document within the cap, which is
/// nearly every document; the count pass is the same `sole_embed`
/// the height guess already asks of each block.
fn embed_capped_blocks(doc: &Doc) -> Rc<[bool]> {
    let embeds = doc
        .blocks
        .iter()
        .filter(|block| embed_text(block).is_some_and(|text| text.sole_embed().is_some()))
        .count();
    if embeds <= MAX_EMBEDS_PER_DOC {
        return Rc::from([]);
    }
    let mut ordinal = 0usize;
    doc.blocks
        .iter()
        .map(|block| {
            if embed_text(block).is_some_and(|text| text.sole_embed().is_some()) {
                let capped = !embed_expands(ordinal);
                ordinal += 1;
                capped
            } else {
                false
            }
        })
        .collect()
}

/// What a block is placed at before it has ever been built.
/// `selection_here` lifts the paint caps for this block, so its
/// guessed height is the full one it will actually paint at.
fn guess(block: &Block, run: Option<Run>, typography: &Typography, selection_here: bool) -> Guess {
    let body = px(typography.body.line_height());
    let prose = |chars: usize, line: Pixels| Guess {
        chars,
        line,
        rows: 0,
        extra: px(theme::layout::LENGTH_0),
        indent: px(theme::layout::LENGTH_0),
    };
    let guess = match &block.kind {
        // An embed alone in its block paints its target, not one line of
        // link text; guess a card's worth until it has been measured.
        BlockKind::Paragraph(text)
        | BlockKind::Bullet(text)
        | BlockKind::Ordered { text, .. }
        | BlockKind::Task { text, .. }
            if text.sole_embed().is_some() =>
        {
            Guess {
                extra: px(theme::layout::LENGTH_160),
                ..prose(0, body)
            }
        }
        BlockKind::Paragraph(text)
        | BlockKind::Bullet(text)
        | BlockKind::Ordered { text, .. }
        | BlockKind::Task { text, .. } => prose(text.text.len(), body),
        BlockKind::Heading { level, text } => prose(
            text.text.len(),
            px(typography.heading(*level).line_height()),
        ),
        BlockKind::Code { code, .. } => Guess {
            // Capped like the paint, plus a row for the truncation
            // notice, so the guess is near the measured height.
            rows: painted_rows(
                code_line_count(&code.text),
                MAX_PAINTED_CODE_LINES,
                selection_here,
            )
            .max(1),
            line: px(typography.code.line_height()),
            extra: px(2.0 * CODE_PADDING_Y) + body,
            ..prose(0, body)
        },
        BlockKind::Table { rows, .. } => {
            let painted = painted_rows(rows.len() + 1, MAX_PAINTED_TABLE_ROWS, selection_here);
            Guess {
                rows: painted,
                extra: px(2.0 * TABLE_CELL_PADDING + TABLE_DIVIDER) * painted as f32,
                ..prose(0, body)
            }
        }
        BlockKind::Image { alt, .. } => Guess {
            extra: px(theme::layout::LENGTH_240),
            ..prose(alt.text.len(), px(typography.caption.line_height()))
        },
        BlockKind::Bookmark { .. } => Guess {
            extra: body * 3.0,
            ..prose(0, body)
        },
        BlockKind::FootnoteDefinition { label, text } => {
            prose(label.len() + text.text.len() + 4, body)
        }
        BlockKind::LinkDefinition { label, url, title } => prose(
            label.len() + url.len() + title.as_ref().map_or(0, |title| title.len() + 3) + 4,
            body,
        ),
        BlockKind::Math { tex } => {
            // The typeset height, estimated from the tree; a formula
            // that does not parse paints its source, a line per line.
            let rows = match crate::math::parse(tex.text.trim()) {
                Ok(node) => (math::height_ems(&node) * 1.18).ceil().max(1.0) as usize,
                Err(_) => code_line_count(&tex.text) + 2,
            };
            Guess {
                rows,
                line: body,
                extra: body,
                ..prose(0, body)
            }
        }
        BlockKind::Rule => Guess {
            extra: body,
            ..prose(0, px(theme::layout::LENGTH_0))
        },
        BlockKind::Html(raw) => {
            let lines = crate::raw_html::text_of(raw).lines().count().max(1);
            Guess {
                rows: lines,
                extra: body,
                ..prose(0, body)
            }
        }
    };
    let quoted = run.is_some();
    let label =
        run.is_some_and(|run| run.first) && block.quote.as_ref().is_some_and(|q| q.alert.is_some());
    Guess {
        indent: px(block.indent as f32 * typography.indent())
            + if quoted {
                px(QUOTE_BAR + QUOTE_INSET + 10.0)
            } else {
                px(theme::layout::LENGTH_0)
            },
        extra: guess.extra
            + if quoted {
                px(theme::layout::LENGTH_4)
            } else {
                px(theme::layout::LENGTH_0)
            }
            + if label {
                body + px(theme::layout::LENGTH_2)
            } else {
                px(theme::layout::LENGTH_0)
            },
        ..guess
    }
}

/// Whether two adjacent blocks belong to the same list and should sit close.
fn tight(previous: &Block, next: &Block) -> bool {
    let marker = |block: &Block| {
        matches!(
            block.kind,
            BlockKind::Bullet(_) | BlockKind::Ordered { .. } | BlockKind::Task { .. }
        )
    };
    marker(previous) && (marker(next) || next.indent > previous.indent)
}

fn block_element(
    block: &Block,
    overlay: Overlay,
    typography: &Typography,
    theme: &Theme,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let body = overlay.at(Part::Body);
    match &block.kind {
        BlockKind::Paragraph(text) => {
            embed_element(text, body, theme, window, cx).unwrap_or_else(|| {
                text_element(
                    text,
                    typography.body.size(),
                    typography.body.line_height(),
                    FontWeight::NORMAL,
                    body,
                    theme,
                    cx,
                )
            })
        }
        BlockKind::Heading { level, text } => {
            let heading = typography.heading(*level);
            text_element(
                text,
                heading.size(),
                heading.line_height(),
                heading.weight,
                body,
                theme,
                cx,
            )
        }
        BlockKind::Bullet(text) => marker_row(
            disc(typography, theme),
            text,
            body,
            typography,
            theme,
            window,
            cx,
        ),
        BlockKind::Ordered { number, text } => marker_row(
            div()
                .flex_none()
                .w(px(ordered_marker_width(
                    *number,
                    typography.body.size(),
                    typography.marker_width(),
                )))
                .whitespace_nowrap()
                .text_size(px(typography.body.size()))
                .line_height(px(typography.body.line_height()))
                .text_color(theme.text_muted)
                .child(SharedString::from(format!("{number}.")))
                .into_any_element(),
            text,
            body,
            typography,
            theme,
            window,
            cx,
        ),
        BlockKind::Task { checked, text } => marker_row(
            checkbox(*checked, overlay, typography, theme),
            text,
            body,
            typography,
            theme,
            window,
            cx,
        ),
        BlockKind::Code {
            language,
            code,
            height,
        } => {
            let overlay = overlay.at(Part::Code);
            let height = overlay.held_height().or(*height);
            // The caret in the fence gives the source back. A painted block is
            // still an editable one, and typing into it otherwise edits what
            // the reader cannot see.
            let fence = overlay
                .caret()
                .is_none()
                .then(|| {
                    Some(fence::Fence {
                        language: language.as_deref()?,
                        code: &code.text,
                        height,
                        rewrite: overlay.fence.map(|host| {
                            let (rewrite, ix) = (host.rewrite.clone(), overlay.block);
                            Rc::new(move |code: String, window: &mut Window, cx: &mut App| {
                                rewrite(ix, code, window, cx)
                            }) as fence::Rewrite
                        }),
                    })
                })
                .flatten();
            let painted = match fence {
                Some(fence) => fence::render(
                    &fence,
                    overlay.block,
                    // Document zoom: this document's body against the
                    // app's base typography (the media-card ratio).
                    typography.body.size() / cx.typography().body.size(),
                    window,
                    cx,
                ),
                None => fence::Painted::Code(None),
            };
            match painted {
                // Painted, there is no text under the selection to carry it —
                // the wash an opaque block gets at the container comes here.
                fence::Painted::Block(element) => div()
                    .key_context(PAINTED_CONTEXT)
                    .relative()
                    .when_some(overlay.fence, |el, host| {
                        let (leave, ix) = (host.leave.clone(), overlay.block);
                        el.on_action(move |_: &LeaveBlock, window, cx| leave(ix, window, cx))
                    })
                    .when(overlay.covers_block(), |el| {
                        el.rounded(px(theme::layout::RADIUS_4)).bg(theme.selection)
                    })
                    .group(painted_group(overlay.block))
                    .child(element)
                    .children(resizable(&overlay, theme))
                    .into_any_element(),
                fence::Painted::Code(note) => code_block(
                    language.as_deref(),
                    &code.text,
                    note,
                    overlay,
                    typography,
                    theme,
                    window,
                    cx,
                ),
            }
        }
        BlockKind::Image {
            url, alt, width, ..
        } => image(url, alt, *width, overlay, typography, theme, window, cx),
        // The label stands where a list marker would: the definition's
        // body is prose, edited as prose, and its continuation blocks sit
        // indented under it.
        BlockKind::FootnoteDefinition { label, text } => marker_row(
            div()
                .flex_none()
                .text_size(px(typography.body.size()))
                .line_height(px(typography.body.line_height()))
                .text_color(theme.accent)
                .child(SharedString::from(format!("[^{label}]:")))
                .into_any_element(),
            text,
            body,
            typography,
            theme,
            window,
            cx,
        ),
        // Atomic and muted: a definition is machinery, shown so it is not
        // lost, spelled the way the file spells it. Its editing surface
        // is the source.
        BlockKind::LinkDefinition { label, url, title } => div()
            .text_size(px(typography.body.size()))
            .line_height(px(typography.body.line_height()))
            .text_color(theme.text_muted)
            .child(SharedString::from(match title {
                Some(title) => format!("[{label}]: {url} \"{title}\""),
                None => format!("[{label}]: {url}"),
            }))
            .into_any_element(),
        BlockKind::Bookmark { url, form } => match crate::app::link::card(
            crate::Link::new(url, overlay.base),
            match (*form, overlay.held_height()) {
                (Form::Embed(_), Some(held)) => Form::Embed(Some(held)),
                (form, _) => form,
            },
            window,
            cx,
        ) {
            // The app's own, painted where a fence's would be and kept apart
            // from the editor's keys the same way.
            Some(element) => div()
                .key_context(PAINTED_CONTEXT)
                .relative()
                .when_some(overlay.fence, |el, host| {
                    let (leave, ix) = (host.leave.clone(), overlay.block);
                    el.on_action(move |_: &LeaveBlock, window, cx| leave(ix, window, cx))
                })
                .when(overlay.covers_block(), |el| {
                    el.rounded(px(theme::layout::RADIUS_4)).bg(theme.selection)
                })
                .group(painted_group(overlay.block))
                .child(element)
                .children(match form {
                    Form::Embed(_) => resizable(&overlay, theme),
                    _ => Vec::new(),
                })
                .into_any_element(),
            None => bookmark(
                overlay.block,
                url,
                overlay.base,
                *form,
                typography,
                theme,
                cx,
            ),
        },
        BlockKind::Math { tex } => math_block(tex, overlay, typography, theme, window, cx),
        BlockKind::Table {
            align,
            header,
            rows,
        } => table(align, header, rows, overlay, typography, theme, window, cx),
        BlockKind::Rule => div()
            .h(px(theme::layout::HEIGHT_1))
            .w_full()
            .bg(theme.border)
            .into_any_element(),
        BlockKind::Html(raw) => html_block(raw, overlay, typography, theme, window, cx),
    }
}

/// Display math: typeset while the caret is elsewhere, its TeX source
/// while the caret is inside — the painted fence's rule, for the same
/// reason: typing into what you cannot see is how a formula gets ruined.
/// A formula that does not parse paints its source in the danger colour
/// with the error under it, never nothing. Rendering switched off in
/// Settings paints the source plainly, still editable in place.
fn math_block(
    tex: &Text,
    overlay: Overlay,
    typography: &Typography,
    theme: &Theme,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let overlay = overlay.at(Part::Code);
    let source = tex.text.trim();
    let editing = overlay.caret().is_some();
    if !editing && math::rendering(cx) {
        if source.is_empty() {
            return div()
                .flex()
                .justify_center()
                .w_full()
                .py(px(typography.body.size() * 0.45))
                .text_size(px(typography.body.size()))
                .text_color(theme.text_faint)
                .italic()
                .child("Empty math block — click to edit")
                .into_any_element();
        }
        match crate::math::parse(source) {
            Ok(node) => {
                let element = math::display(&node, typography.body.size(), theme);
                return div()
                    .key_context(PAINTED_CONTEXT)
                    .relative()
                    .when_some(overlay.fence, |el, host| {
                        let (leave, ix) = (host.leave.clone(), overlay.block);
                        el.on_action(move |_: &LeaveBlock, window, cx| leave(ix, window, cx))
                    })
                    .when(overlay.covers_block(), |el| {
                        el.rounded(px(theme::layout::RADIUS_4)).bg(theme.selection)
                    })
                    .group(painted_group(overlay.block))
                    .child(element)
                    .children(
                        (overlay.copy == CopyButton::Shown)
                            .then(|| copy_button(source, overlay.block, theme, window, cx)),
                    )
                    .into_any_element();
            }
            Err(error) => {
                // Fall through to the source panel, with the error as
                // its note: the reader sees what was written and why it
                // did not typeset, and a click puts the caret in it.
                return math_source(
                    tex,
                    Some(SharedString::from(format!("Math error: {error}"))),
                    overlay,
                    typography,
                    theme,
                    window,
                    cx,
                );
            }
        }
    }
    math_source(tex, None, overlay, typography, theme, window, cx)
}

/// The TeX itself, in the fence panel: the editing face of a math block,
/// and its face while rendering is off. The band names it, so the source
/// is never mistaken for a code fence that lost its language.
fn math_source(
    tex: &Text,
    note: Option<SharedString>,
    overlay: Overlay,
    typography: &Typography,
    theme: &Theme,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let ix = overlay.block;
    let limit = (!overlay.selection_touches_block()).then_some(MAX_PAINTED_CODE_LINES);
    let (underlay, over, lines) = code_lines(&tex.text, None, overlay, typography, theme, limit);
    let body = code_body(ix, underlay, over, lines, typography, None);
    fence_panel(theme)
        .child(
            fence_band(theme)
                .text_color(theme.text_muted)
                .child(SharedString::from("Math $$")),
        )
        .child(body)
        .children(note.map(|note| fence_note(note, theme)))
        .children(
            (overlay.copy == CopyButton::Shown)
                .then(|| copy_button(tex.text.trim(), ix, theme, window, cx)),
        )
        .into_any_element()
}

/// A real 5px disc rather than the "•" glyph, which reads too small at body size.
fn disc(typography: &Typography, theme: &Theme) -> AnyElement {
    div()
        .flex_none()
        .w(px(typography.marker_width()))
        .h(px(typography.body.line_height()))
        .flex()
        .items_center()
        .child(
            div()
                .ml(px(theme::layout::SPACE_1))
                .w(px(theme::layout::WIDTH_5))
                .h(px(theme::layout::HEIGHT_5))
                .rounded_full()
                .bg(theme.text_faint),
        )
        .into_any_element()
}

fn checkbox(checked: bool, overlay: Overlay, typography: &Typography, theme: &Theme) -> AnyElement {
    let ix = overlay.block;
    let mut box_ = div()
        .relative()
        .w(px(theme::layout::WIDTH_13))
        .h(px(theme::layout::HEIGHT_13))
        .rounded(px(theme::layout::RADIUS_3_5))
        .border_1()
        .flex()
        .items_center()
        .justify_center();
    box_ = if checked {
        box_.bg(theme.solid)
            .border_color(theme.solid)
            .text_style(TextStyle::Caption)
            .text_color(theme.on_solid)
            .child("✓")
    } else {
        box_.border_color(theme.border_strong)
    };
    // The box's own bounds rather than the marker column's: a caller hit-tests
    // these to tell a toggle from a caret placed in the gutter beside it.
    box_ = box_.children(overlay.layouts.map(|layouts| {
        let layouts = layouts.clone();
        canvas(
            move |bounds, _, _| layouts.record_checkbox(ix, bounds),
            |_, _, _, _| (),
        )
        .absolute()
        .size_full()
    }));
    // The cursor answers to either variant: a box an editor hit-tests is as
    // pressable as one the renderer listens to, and only the pointer says so.
    if overlay.toggle.is_some() {
        box_ = box_.cursor_pointer();
    }
    if let Some(Toggle::Handled(toggle)) = overlay.toggle.cloned() {
        box_ = box_.on_mouse_down(MouseButton::Left, move |_, window, cx| {
            // Stopped, or the press goes on to whatever placed a caret
            // under it and the toggle reads as a click that moved the
            // caret as well.
            cx.stop_propagation();
            toggle(ix, window, cx);
        });
    }

    div()
        .flex_none()
        .w(px(typography.marker_width()))
        .h(px(typography.body.line_height()))
        .flex()
        .items_center()
        .child(box_)
        .into_any_element()
}

/// What a callout paints its rule, tint and label in: Obsidian's hues
/// by type, aliases included, the accent for a type this build does
/// not know — a custom callout still reads as a callout.
pub(crate) fn alert_color(callout: &Callout, theme: &Theme) -> Hsla {
    match callout.kind.as_str() {
        "tip" | "hint" | "success" | "check" | "done" => theme.success,
        "important" | "question" | "help" | "faq" => theme.busy,
        "warning" | "caution" | "attention" | "todo" => theme.warning,
        "danger" | "error" | "failure" | "fail" | "missing" | "bug" => theme.danger,
        "example" | "abstract" | "summary" | "tldr" => theme.busy,
        "quote" | "cite" => theme.text_muted,
        _ => theme.accent,
    }
}

/// A raw HTML block painted through the safe subset: `<details>` folds,
/// a container paints the markdown inside it, anything else paints its
/// words — and an element with no words (a script, an iframe, an
/// unknown tag) paints a placeholder naming it, so it can be seen,
/// selected and deleted without ever running.
fn html_block(
    raw: &str,
    overlay: Overlay,
    typography: &Typography,
    theme: &Theme,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    #[cfg(feature = "mermaid")]
    if let Some(picture) = svg::inline_element(raw, cx) {
        return picture;
    }
    if let Some(details) = crate::raw_html::details_of(raw) {
        let glyph = if overlay.folded {
            ui::icons::glyph::ChevronRight
        } else {
            ui::icons::glyph::ChevronDown
        };
        let mut head = div()
            .id(ElementId::named_usize("details-fold", overlay.block))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(theme::layout::SPACE_6))
            .text_size(px(typography.body.size()))
            .line_height(px(typography.body.line_height()))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.text)
            .child(
                ui::icons::icon(glyph)
                    .size(px(theme::layout::SIZE_15))
                    .text_color(theme.text_muted),
            )
            .child(details.summary.clone());
        if let Some(toggle) = overlay.callout_toggle.cloned() {
            let ix = overlay.block;
            head = head
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    cx.stop_propagation();
                    toggle(ix, window, cx);
                });
        }
        let mut body = div().flex().flex_col().child(head);
        if !overlay.folded && !details.body.trim().is_empty() {
            body = body.child(
                div()
                    .pl(px(theme::layout::SPACE_21))
                    .pt(px(theme::layout::SPACE_4))
                    .child(inner_markdown(&details.body, overlay, window, cx)),
            );
        }
        return body.into_any_element();
    }
    if let Some((name, inner)) = crate::raw_html::container_of(raw) {
        if name == "blockquote" {
            return div()
                .border_l(px(QUOTE_BAR))
                .border_color(theme.border_strong)
                .pl(px(QUOTE_INSET))
                .text_color(theme.text_muted)
                .child(inner_markdown(&inner, overlay, window, cx))
                .into_any_element();
        }
        return inner_markdown(&inner, overlay, window, cx);
    }
    let text = crate::raw_html::text_of(raw);
    if text.is_empty() {
        let name = crate::raw_html::first_element(raw).unwrap_or_else(|| "html".to_string());
        return div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(theme::layout::SPACE_6))
            .rounded(px(theme::layout::RADIUS_6))
            .border_1()
            .border_color(theme.border)
            .px(px(theme::layout::SPACE_10))
            .py(px(theme::layout::SPACE_6))
            .text_size(px(typography.body.size()))
            .text_color(theme.text_muted)
            .child(format!("<{name}>"))
            .child(
                div()
                    .text_color(theme.text_faint)
                    .child("raw HTML, not rendered"),
            )
            .into_any_element();
    }
    let mono = crate::raw_html::first_element(raw).as_deref() == Some("pre");
    div()
        .text_size(px(typography.body.size()))
        .line_height(px(typography.body.line_height()))
        .text_color(theme.text)
        .when(mono, |el| el.font_family(theme.font_mono.clone()))
        .child(text)
        .into_any_element()
}

/// The markdown inside an HTML container, rendered as a document of its
/// own. Read-only: its blocks hold no caret here — the raw block is
/// edited in source mode, where its spelling is.
fn inner_markdown(source: &str, overlay: Overlay, window: &mut Window, cx: &mut App) -> AnyElement {
    let doc = crate::parse_with(source, &cx.marks());
    render_with(
        &doc,
        Editing {
            caption: overlay.caption,
            base: overlay.base,
            callout_toggle: overlay.callout_toggle.cloned(),
            ..Editing::default()
        },
        window,
        cx,
    )
}

fn marker_row(
    marker: AnyElement,
    text: &Text,
    overlay: Overlay,
    typography: &Typography,
    theme: &Theme,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let content = embed_element(text, overlay, theme, window, cx).unwrap_or_else(|| {
        text_element(
            text,
            typography.body.size(),
            typography.body.line_height(),
            FontWeight::NORMAL,
            overlay,
            theme,
            cx,
        )
    });
    div()
        .flex()
        .flex_row()
        .gap(px(typography.marker_gap()))
        .child(marker)
        .child(div().flex_1().min_w_0().child(content))
        .into_any_element()
}

/// What a block that is nothing but an embed paints: the app's element for
/// it (a transclusion, a picture, a placeholder), kept apart from the
/// editor's keys like a bookmark card. `None` — the block paints its link
/// text — when the text is not a sole embed, when the app has nothing for
/// it, or while the caret is in the block: that is when the embed is
/// being edited, and its spelling is what there is to edit.
fn embed_element(
    text: &Text,
    overlay: Overlay,
    theme: &Theme,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    if overlay.caret().is_some() {
        return None;
    }
    let (link, display) = text.sole_embed()?;
    let element = if overlay.embed_capped {
        // Past the per-document embed cap (see `caps`): say so where
        // the transclusion would be, rather than painting link text
        // that looks like a broken embed. The double-press-to-edit
        // wrapper below still applies.
        div()
            .border_l(px(theme::layout::BORDER_2))
            .border_color(theme.border)
            .pl(px(theme::layout::SPACE_12))
            .py(px(theme::layout::SPACE_4))
            .text_size(px(theme::layout::TEXT_13))
            .text_color(theme.text_muted)
            .child(SharedString::from(format!(
                "Embed not expanded: this note has more than {MAX_EMBEDS_PER_DOC} embeds. \
                 Double-click to edit it, or open the target directly."
            )))
            .into_any_element()
    } else {
        let url = link.to_url();
        crate::app::link::embed(
            crate::Link::new(&url, overlay.base),
            display,
            overlay.block,
            window,
            cx,
        )?
    };
    let ix = overlay.block;
    Some(
        div()
            .key_context(PAINTED_CONTEXT)
            .relative()
            .when_some(overlay.fence, |el, host| {
                let (leave, ix) = (host.leave.clone(), overlay.block);
                el.on_action(move |_: &LeaveBlock, window, cx| leave(ix, window, cx))
            })
            .when(overlay.covers_block(), |el| {
                el.rounded(px(theme::layout::RADIUS_4)).bg(theme.selection)
            })
            .when_some(overlay.activate.cloned(), |el, activate| {
                el.on_mouse_down(MouseButton::Left, move |event, window, cx| {
                    // A double press edits the embed. A single one is left
                    // to the element — its header, its links — and to the
                    // editor around it.
                    if event.click_count >= 2 {
                        cx.stop_propagation();
                        activate(ix, window, cx);
                    }
                })
            })
            .child(element)
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordered_marker_column_grows_with_font_and_digits() {
        // Default body size, single digit: the standing column.
        assert_eq!(ordered_marker_width(1, 14.0, 17.5), 17.5);
        assert_eq!(ordered_marker_width(9, 14.0, 17.5), 17.5);
        // Two digits at default size already outgrow the fixed column
        // that used to wrap the period onto its own line.
        assert!(ordered_marker_width(10, 14.0, 17.5) > 17.5);
        assert!(ordered_marker_width(100, 14.0, 17.5) > ordered_marker_width(10, 14.0, 17.5));
        // The base column is 1.25em now, so it already scales with
        // font/zoom: one digit fits it at any size, and digit growth
        // beyond it scales with the body size too.
        assert_eq!(ordered_marker_width(2, 20.0, 25.0), 25.0);
        assert!(ordered_marker_width(100, 20.0, 25.0) > ordered_marker_width(100, 14.0, 17.5));
        assert!(ordered_marker_width(100, 22.0, 27.5) > ordered_marker_width(100, 20.0, 25.0));
    }
}
