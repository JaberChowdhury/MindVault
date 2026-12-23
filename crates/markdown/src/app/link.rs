//! What a link is to the app: what opens it, what it shows on hover, and
//! what its chip and its card say.
//!
//! Installed once at boot with [`crate::AppExt::set_links`]. Without it a
//! link goes to [`App::open_url`] and shows nothing on hover. A `#fragment`
//! link reaches none of it: it names a heading of the document it is in — see
//! [`heading`].

use std::{path::Path, rc::Rc, time::Duration};

use gpui::{AnyElement, App, Global, Modifiers, Window};

use crate::{Doc, Form, Preview, render::OnJump};

/// A link where it is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Link<'a> {
    /// As written.
    pub url: &'a str,
    /// The document's [`crate::render::Editing::base`].
    pub base: Option<&'a Path>,
    /// The modifiers held when the link was pressed, for hosts that
    /// route Ctrl/Cmd+click differently (MindVault local change: its
    /// reader-mode web viewer). Default where no press is involved
    /// (hover, preview).
    pub modifiers: Modifiers,
}

impl<'a> Link<'a> {
    pub fn new(url: &'a str, base: Option<&'a Path>) -> Self {
        Self {
            url,
            base,
            modifiers: Modifiers::default(),
        }
    }

    pub fn with_modifiers(mut self, modifiers: Modifiers) -> Self {
        self.modifiers = modifiers;
        self
    }

    /// Whether it names a web page: `http://` or `https://`.
    pub fn is_web(&self) -> bool {
        let scheme = self.url.split_once("://").map_or("", |(scheme, _)| scheme);
        scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
    }
}

/// The app's side of every link a document paints.
///
/// Associated functions rather than methods: [`crate::AppExt::set_links`]
/// keeps each one as a plain function pointer.
pub trait Links: 'static {
    /// Opens a link a reader clicked: an inline link or a bookmark card.
    fn open(link: Link<'_>, _window: &mut Window, cx: &mut App) {
        cx.open_url(link.url);
    }

    /// What a chip, a bookmark and an embed say about the link. Asked at
    /// paint. `None` for a link the app has nothing for *yet*: the bookmark
    /// paints its host, and repaints when the app notifies.
    fn preview(_link: Link<'_>, _cx: &App) -> Option<Preview> {
        None
    }

    /// The card painted for a bookmark block, in place of the bookmark.
    /// `None` leaves the bookmark.
    ///
    /// The element sits inside [`crate::render::PAINTED_CONTEXT`]. A press it
    /// does not stop reaches the editor.
    fn card(
        _link: Link<'_>,
        _form: Form,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Option<AnyElement> {
        None
    }

    /// What an embed alone in its block paints: `![[note]]` transcluded,
    /// `![[image.png]]` shown. The link's URL is the embed's
    /// [`crate::Wikilink::to_url`] spelling, `display` is the text written
    /// for it — an alias, or an image's width — and `block` is its block's
    /// index in the document, for element ids. `None` leaves the embed
    /// painted as the link it otherwise is.
    ///
    /// The element sits inside [`crate::render::PAINTED_CONTEXT`], like a
    /// bookmark card. A press it does not stop reaches the editor; a
    /// double press asks the editor for the caret (see
    /// [`crate::Editing::activate`]), which is how the embed is edited.
    fn embed(
        _link: Link<'_>,
        _display: &str,
        _block: usize,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Option<AnyElement> {
        None
    }

    /// The card shown while the pointer rests on the link, in a
    /// hoverable tooltip: the pointer may travel into it, scroll it
    /// and press what it offers. Asked every frame the card is
    /// open, so it tracks the target as it is edited. `None` shows
    /// nothing.
    fn hover(link: Link<'_>, _window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        link.is_web()
            .then(|| crate::render::hover_bookmark(link, cx))
    }

    /// Extra wait before [`Self::hover`]'s card paints, beyond the
    /// tooltip's own fixed delay — the app's page-preview delay
    /// setting, for the links it applies to. Asked once, when the
    /// card is first requested.
    fn hover_delay(_link: Link<'_>, _cx: &App) -> Duration {
        Duration::ZERO
    }
}

/// [`Links`] with nothing installed.
struct Unhandled;

impl Links for Unhandled {}

#[derive(Clone, Copy)]
struct Installed {
    open: fn(Link<'_>, &mut Window, &mut App),
    preview: fn(Link<'_>, &App) -> Option<Preview>,
    card: fn(Link<'_>, Form, &mut Window, &mut App) -> Option<AnyElement>,
    embed: fn(Link<'_>, &str, usize, &mut Window, &mut App) -> Option<AnyElement>,
    hover: fn(Link<'_>, &mut Window, &mut App) -> Option<AnyElement>,
    hover_delay: fn(Link<'_>, &App) -> Duration,
}

impl Global for Installed {}

impl Installed {
    fn of<L: Links>() -> Self {
        Self {
            open: L::open,
            preview: L::preview,
            card: L::card,
            embed: L::embed,
            hover: L::hover,
            hover_delay: L::hover_delay,
        }
    }

    fn get(cx: &App) -> Self {
        cx.try_global::<Self>()
            .copied()
            .unwrap_or_else(Self::of::<Unhandled>)
    }
}

pub(crate) fn set_links<L: Links>(cx: &mut App) {
    cx.set_global(Installed::of::<L>());
}

pub(crate) fn open(link: Link<'_>, window: &mut Window, cx: &mut App) {
    (Installed::get(cx).open)(link, window, cx)
}

pub(crate) fn preview(link: Link<'_>, cx: &App) -> Option<Preview> {
    (Installed::get(cx).preview)(link, cx)
}

pub(crate) fn card(
    link: Link<'_>,
    form: Form,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    (Installed::get(cx).card)(link, form, window, cx)
}

pub(crate) fn embed(
    link: Link<'_>,
    display: &str,
    block: usize,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    (Installed::get(cx).embed)(link, display, block, window, cx)
}

pub(crate) fn hover(link: Link<'_>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    (Installed::get(cx).hover)(link, window, cx)
}

pub(crate) fn hover_delay(link: Link<'_>, cx: &App) -> Duration {
    (Installed::get(cx).hover_delay)(link, cx)
}

/// The block of the heading `fragment` (without its `#`) names in `doc`. A
/// slug already taken by an earlier heading gets `-1`, `-2`, … as on GitHub.
/// The fragment is compared as written: no percent-decoding.
pub fn heading(doc: &Doc, fragment: &str) -> Option<usize> {
    doc.anchors()
        .into_iter()
        .find_map(|(anchor, block)| (anchor == fragment).then_some(block))
}

/// A document's heading anchors and footnote definitions, and the host's
/// [`OnJump`], taken together at render so a click resolves against the
/// document it was painted from.
#[derive(Clone)]
pub(crate) struct Jump {
    to: OnJump,
    anchors: Rc<[(String, usize)]>,
    footnotes: Rc<[(String, usize)]>,
}

impl Jump {
    /// A jump table built by the caller: live preview's, whose targets
    /// are source byte offsets rather than block indices — the
    /// [`OnJump`] it is handed reads them that way.
    pub(crate) fn from_parts(
        to: OnJump,
        anchors: Vec<(String, usize)>,
        footnotes: Vec<(String, usize)>,
    ) -> Self {
        Self {
            to,
            anchors: anchors.into(),
            footnotes: footnotes.into(),
        }
    }

    pub(crate) fn new(doc: &Doc, to: OnJump) -> Self {
        Self {
            to,
            anchors: doc.anchors().into(),
            footnotes: doc
                .blocks
                .iter()
                .enumerate()
                .filter_map(|(ix, block)| match &block.kind {
                    crate::BlockKind::FootnoteDefinition { label, .. } => {
                        Some((crate::normalize_label(label), ix))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
                .into(),
        }
    }
}

thread_local! {
    /// The modifiers of the last press on document text. gpui's
    /// `InteractiveText` reports which range was clicked but not the
    /// modifiers held, so the renderer's mouse-down handler records
    /// them here and [`follow`] picks them up on the release that
    /// completes the click (MindVault local change).
    static PRESS_MODIFIERS: std::cell::Cell<Modifiers> =
        const { std::cell::Cell::new(Modifiers {
            control: false,
            alt: false,
            shift: false,
            platform: false,
            function: false,
        }) };
}

/// Record a press's modifiers for the click it may complete.
pub(crate) fn note_press(modifiers: Modifiers) {
    PRESS_MODIFIERS.with(|cell| cell.set(modifiers));
}

fn take_press() -> Modifiers {
    PRESS_MODIFIERS.with(|cell| cell.replace(Modifiers::default()))
}

/// A clicked link: a `#fragment` jumps to its heading and a footnote
/// reference to its definition, or does nothing when it names neither or
/// no [`Jump`] is given; anything else goes to [`open`].
pub(crate) fn follow(link: Link<'_>, jump: Option<&Jump>, window: &mut Window, cx: &mut App) {
    let link = link.with_modifiers(take_press());
    if let Some(label) = crate::footnote_label(link.url) {
        if let Some(jump) = jump
            && let Some(&(_, block)) = jump
                .footnotes
                .iter()
                .find(|(defined, _)| *defined == crate::normalize_label(&label))
        {
            (jump.to)(block, window, cx);
        }
        return;
    }
    let Some(fragment) = link.url.strip_prefix('#') else {
        open(link, window, cx);
        return;
    };
    if let Some(jump) = jump
        && let Some(&(_, block)) = jump.anchors.iter().find(|(anchor, _)| anchor == fragment)
    {
        (jump.to)(block, window, cx);
    }
}
