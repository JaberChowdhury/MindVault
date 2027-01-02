//! Where a picture comes from.
//!
//! Four ways in, and they differ only in what they have to go on. A pasted URL
//! and the slash menu already name a place to fetch from. A dropped file names
//! one on disk. A pasted screenshot names nothing at all — it is bytes, and
//! bytes have to be put somewhere before a document can point at them, which is
//! the app's decision and not this library's. Hence [`crate::AppExt::set_image_store`],
//! installed once at boot like `markdown::AppExt::set_links`.

use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, App, Axis, Context, CursorStyle, Entity, ExternalPaths, Focusable as _, Global,
    MouseButton, Point, Window, div, img, prelude::*, px,
};
use markdown::{Block, BlockKind, Cursor, Part, Selection, Text};
use theme::Theme;
use ui::{
    input::TextField,
    popover,
    widgets::{Layout as _, SplitStyle},
};

use crate::{
    anchor::Delta,
    editor::{
        Editor, MIN_IMAGE_WIDTH,
        keys::{CancelUrl, ConfirmUrl},
    },
    history::EditKind,
};

/// The key context the URL prompt claims, so `enter` fills the picture in
/// rather than splitting the document behind it.
pub const PROMPT_CONTEXT: &str = "BezelImagePrompt";

/// Wide enough for a URL to be read back before it is confirmed.
const PROMPT_WIDTH: f32 = 280.0;

/// A picture with no address of its own, and what the app is asked about.
pub enum Source<'a> {
    /// Bytes off the clipboard — a screenshot, which has no name anywhere.
    Bytes(&'a gpui::Image),
    /// A file dragged in from outside, which has one until it is moved.
    File(&'a Path),
}

/// Who owns the pictures a document points at.
///
/// Plain `fn` fields rather than a trait: a store needs *state* — which
/// article is open, where the vault is — and in gpui that state lives in the
/// app, not in a capture. So the store is handed `&App`, the editor doing the
/// asking and its base, and looks its answer up the same way everything else
/// here does.
/// Nothing to box, and [`Default`] means a field added later is not a break.
#[derive(Clone, Copy)]
pub struct ImageStore {
    /// The URL to write down for `source`, and `None` for one the app will not
    /// keep — a dropped file then stays where it already is, and a screenshot
    /// is let go.
    ///
    /// `editor` is which document is asking, because an app with two windows
    /// open has two answers and a bare call has no way to tell them apart. It
    /// is being updated while this runs, so reading it panics; `base` is its
    /// [`Editor::base`].
    pub keep: fn(
        source: Source,
        editor: &Entity<Editor>,
        base: Option<&Path>,
        cx: &App,
    ) -> Option<String>,
    /// Whether a file is a picture at all. Defaults to [`markdown::is_image`],
    /// which guesses from the extension — an app with its own decoder, or one
    /// that wants a file the guess rejects, says so here.
    pub accepts: fn(path: &Path) -> bool,
    /// The markdown to insert for a dropped/pasted file that is not a
    /// picture — a PDF, a recording, a zip. The app copies it where it
    /// belongs and answers with the link/embed spelling it wants
    /// (`![[report.pdf]]`, `[report.pdf](attachments/report.pdf)`);
    /// `None` leaves the editor to link the file where it stands.
    /// Without this, non-picture files used to vanish on drop.
    pub keep_file:
        fn(path: &Path, editor: &Entity<Editor>, base: Option<&Path>, cx: &App) -> Option<String>,
}

impl Default for ImageStore {
    fn default() -> Self {
        Self {
            keep: |_, _, _, _| None,
            accepts: |path| markdown::is_image(&path.to_string_lossy()),
            keep_file: |_, _, _, _| None,
        }
    }
}

struct Installed(ImageStore);

impl Global for Installed {}

/// `cx.set_image_store(my_store)` — call once at boot. Without it a
/// screenshot cannot be pasted at all: there is nowhere to put the bytes, and
/// a document holds a URL.
pub(crate) fn set_image_store(cx: &mut App, store: ImageStore) {
    cx.set_global(Installed(store));
}

/// The installed store, or the one that keeps nothing — which is what a build
/// that installed none behaves as.
pub(crate) fn store(cx: &App) -> ImageStore {
    cx.try_global::<Installed>().map_or_else(
        ImageStore::default,
        // Copied out before the call: a store reads its own globals off the
        // same `cx` this borrows.
        |installed| installed.0,
    )
}

/// What to write down for the pictures among `paths`. The store says where
/// each one belongs, and a picture it does not want paints from where it
/// already is.
fn image_urls(
    cx: &App,
    paths: &[PathBuf],
    editor: &Entity<Editor>,
    base: Option<&Path>,
) -> Vec<String> {
    let store = store(cx);
    paths
        .iter()
        .filter(|path| (store.accepts)(path))
        .map(|path| {
            (store.keep)(Source::File(path), editor, base, cx)
                .unwrap_or_else(|| path.to_string_lossy().into_owned())
        })
        .collect()
}

/// Dropped/pasted paths split into pictures the store accepts and
/// everything else.
fn split_paths(cx: &App, paths: &[PathBuf]) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let store = store(cx);
    paths
        .iter()
        .cloned()
        .partition(|path| (store.accepts)(path))
}

/// A markdown link target: angle-bracketed when it carries spaces or
/// parentheses a bare target cannot spell.
fn link_target(url: &str) -> String {
    if url
        .chars()
        .any(|c| c.is_whitespace() || matches!(c, '(' | ')' | '<' | '>'))
    {
        format!("<{}>", url.replace('>', "%3E"))
    } else {
        url.to_string()
    }
}

/// An open prompt: the image it will fill, the field being typed into, and
/// where the card hangs.
pub(crate) struct Prompt {
    block: usize,
    field: Entity<TextField>,
    at: Point<gpui::Pixels>,
}

impl Editor {
    /// Ask for the URL of the image at `ix`, and hand it the keys.
    pub(super) fn prompt_for_url(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(bounds) = self.layouts.block_bounds(ix) else {
            return;
        };
        // The context goes on the *field*: gpui resolves a chord to the binding
        // matching deepest in the focus path, and nothing is deeper than the
        // focused field — a container around it cannot win `enter`.
        let field = cx.new(|cx| {
            TextField::new(cx)
                .with_placeholder("Paste an image URL")
                .with_key_context(PROMPT_CONTEXT)
                .with_frame(false)
        });
        window.focus(&field.focus_handle(cx), cx);
        self.slash = None;
        self.url_prompt = Some(Prompt {
            block: ix,
            field,
            at: gpui::point(
                bounds.origin.x - self.origin.x,
                bounds.origin.y - self.origin.y + bounds.size.height,
            ),
        });
        cx.notify();
    }

    /// Take what was typed. An image already carries its caption, and
    /// [`markdown::Doc::set_kind`] carries it across the turn.
    pub(super) fn confirm_url(
        &mut self,
        _: &ConfirmUrl,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(prompt) = self.url_prompt.take() else {
            return;
        };
        let url = prompt.field.read(cx).content().trim().to_string();
        self.focus_handle.clone().focus(window, cx);
        if url.is_empty() {
            return cx.notify();
        }
        self.edit(EditKind::Structure, cx, |this| {
            this.doc.edit().set_kind(
                prompt.block,
                BlockKind::Image {
                    url,
                    alt: Text::default(),
                    width: None,
                    title: None,
                    reference: None,
                },
            );
            this.selection =
                Selection::at(Cursor::new(prompt.block, Part::Caption, 0).clamp(&this.doc));
            vec![]
        });
    }

    pub(super) fn cancel_url(
        &mut self,
        _: &CancelUrl,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.url_prompt.take().is_some() {
            self.focus_handle.clone().focus(window, cx);
            cx.notify();
        }
    }

    /// Files dragged in from outside. Pictures become image blocks
    /// (or image markdown in a text buffer); anything else is kept by
    /// the store and inserted as the markdown it answers with, so a
    /// dropped PDF lands as an embed instead of vanishing.
    pub(super) fn drop_paths(&mut self, paths: &ExternalPaths, cx: &mut Context<Self>) {
        let (images, files) = split_paths(cx, paths.paths());
        if !self.blocks() {
            // A text buffer has no blocks to give a picture to; the
            // markdown spelling goes in at the caret instead.
            let mut lines: Vec<String> =
                image_urls(cx, &images, &cx.entity(), self.base.as_deref())
                    .into_iter()
                    .map(|url| format!("![]({})", link_target(&url)))
                    .collect();
            lines.extend(
                files
                    .iter()
                    .map(|path| self.file_markdown_or_link(path, &cx.entity(), cx)),
            );
            if !lines.is_empty() {
                self.paste_literal(&lines.join("\n"), cx);
            }
            return;
        }
        let ix = self.dropping.take().unwrap_or(self.cursor().block);
        if !files.is_empty() {
            // Links first, at the end of the drop block, parsed as
            // markdown so embeds paint; pictures then land after the
            // same block. (The reverse order would paste into an
            // image caption.)
            let end = self
                .doc
                .blocks
                .get(ix)
                .and_then(|block| block.text_at(Part::Body))
                .map_or(0, |text| text.text.len());
            self.selection = Selection::at(Cursor::new(ix, Part::Body, end).clamp(&self.doc));
            let markdown = files
                .iter()
                .map(|path| self.file_markdown_or_link(path, &cx.entity(), cx))
                .collect::<Vec<_>>()
                .join("\n\n");
            self.paste_markdown(&format!("\n\n{markdown}"), cx);
        }
        if !images.is_empty() {
            let urls = image_urls(cx, &images, &cx.entity(), self.base.as_deref());
            self.place_images(ix, urls, cx);
        }
        cx.notify();
    }

    /// The markdown for one non-picture file, when the store keeps
    /// such files. `None` is the store declining — paste then falls
    /// back to the path text, drop to a plain link where it stands.
    fn file_markdown(&self, path: &Path, editor: &Entity<Editor>, cx: &App) -> Option<String> {
        (store(cx).keep_file)(path, editor, self.base.as_deref(), cx)
    }

    fn file_markdown_or_link(&self, path: &Path, editor: &Entity<Editor>, cx: &App) -> String {
        self.file_markdown(path, editor, cx).unwrap_or_else(|| {
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("file");
            format!("[{name}]({})", link_target(&path.to_string_lossy()))
        })
    }

    /// A file dragged from the host's explorer ([`super::FileDrop`]):
    /// its markdown goes in at the caret under the pointer — or at the
    /// caret, when the drag never hovered a block — as one undo step.
    /// In source mode that is the same insert, spelled out.
    pub(super) fn drop_file(&mut self, drop: &super::FileDrop, cx: &mut Context<Self>) {
        let at = self
            .dropping_at
            .take()
            .and_then(|position| self.layouts.hit(position))
            .map(|(hit, _)| hit);
        self.dropping = None;
        if let Some(at) = at {
            self.selection = Selection::at(at.clamp(&self.doc));
        }
        if drop.markdown.is_empty() {
            // A folder (or folder-only selection) dragged onto the
            // document: it has no markdown spelling, insert nothing.
            cx.notify();
            return;
        }
        let markdown = drop.markdown.clone();
        self.edit(EditKind::Insert, cx, |this| {
            let splice = this
                .doc
                .edit()
                .replace(this.selection, Text::plain(markdown));
            this.selection = Selection::at(splice.caret.clamp(&this.doc));
            vec![Delta::Spliced(splice)]
        });
        cx.notify();
    }

    /// Files copied in a file manager, which is a drop by another route — the
    /// clipboard holds the same paths. Pictures become image blocks;
    /// other files insert as the store's markdown. `false` only when
    /// there is nothing here to place, leaving the paste to the path
    /// text the platform put alongside them.
    pub(super) fn paste_paths(&mut self, paths: &ExternalPaths, cx: &mut Context<Self>) -> bool {
        if !self.blocks() {
            return false;
        }
        let (images, files) = split_paths(cx, paths.paths());
        if images.is_empty() && files.is_empty() {
            return false;
        }
        let mut placed = false;
        if !images.is_empty() {
            let urls = image_urls(cx, &images, &cx.entity(), self.base.as_deref());
            placed = !urls.is_empty();
            self.place_images(self.cursor().block, urls, cx);
        }
        // Only files the store keeps; the rest keep the path-text
        // fallback the clipboard already carries.
        let kept: Vec<String> = files
            .iter()
            .filter_map(|path| self.file_markdown(path, &cx.entity(), cx))
            .collect();
        if !kept.is_empty() {
            self.paste_markdown(&kept.join("\n\n"), cx);
            return true;
        }
        placed
    }

    /// Bytes off the clipboard. `false` when no store is installed, which
    /// leaves the paste to whatever else the clipboard was carrying.
    pub(super) fn paste_image(&mut self, image: &gpui::Image, cx: &mut Context<Self>) -> bool {
        let editor = cx.entity();
        let Some(url) = (store(cx).keep)(Source::Bytes(image), &editor, self.base.as_deref(), cx)
        else {
            return false;
        };
        self.place_images(self.cursor().block, vec![url], cx);
        true
    }

    /// Put pictures into the document after block `ix` — or in its place, when
    /// that block is the empty paragraph a caret was left sitting in.
    fn place_images(&mut self, ix: usize, urls: Vec<String>, cx: &mut Context<Self>) {
        if urls.is_empty() {
            return;
        }
        self.edit(EditKind::Structure, cx, |this| {
            let here = this.doc.blocks.get(ix);
            let indent = here.map_or(0, |block| block.indent);
            let empty = here.is_some_and(
                |block| matches!(&block.kind, BlockKind::Paragraph(text) if text.is_empty()),
            );
            let mut deltas = Vec::new();
            let first = if empty {
                this.doc.edit().blocks.remove(ix);
                deltas.push(Delta::Moved {
                    at: ix..ix + 1,
                    to: None,
                });
                ix
            } else {
                (ix + 1).min(this.doc.blocks.len())
            };
            let last = first + urls.len() - 1;
            for (offset, url) in urls.into_iter().enumerate() {
                this.doc.edit().blocks.insert(
                    first + offset,
                    Block::at(
                        BlockKind::Image {
                            url,
                            alt: Text::default(),
                            width: None,
                            title: None,
                            reference: None,
                        },
                        indent,
                    )
                    .into(),
                );
            }
            this.doc.edit().repair();
            this.selection = Selection::at(Cursor::new(last, Part::Caption, 0).clamp(&this.doc));
            deltas.push(Delta::Opened {
                at: first,
                count: last + 1 - first,
            });
            deltas
        });
    }

    /// The click target over an image with no URL yet — the row that says so
    /// is painted by the renderer, and this is what answers a press on it.
    ///
    /// The one under the pointer, else the one the caret is in, which is
    /// [`Editor::language_chip`]'s rule and for the same reason: one element
    /// placed from the recorded frames, rather than one per block.
    pub(super) fn image_target(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.blocks() {
            return None;
        }
        let blank = |ix: &usize| {
            matches!(
                self.doc.blocks.get(*ix).map(|block| &block.kind),
                Some(BlockKind::Image { url, .. }) if url.is_empty()
            )
        };
        let ix = [self.hovered, Some(self.cursor().block)]
            .into_iter()
            .flatten()
            .find(blank)?;
        let bounds = self.layouts.block_bounds(ix)?;
        Some(
            div()
                .id("image-target")
                .absolute()
                .left(bounds.origin.x - self.origin.x)
                .top(bounds.origin.y - self.origin.y)
                .w(bounds.size.width)
                .h(bounds.size.height)
                .cursor(CursorStyle::PointingHand)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
                        // The editor's own press listener runs after this one
                        // and would take the focus straight back.
                        this.press_claimed = true;
                        this.prompt_for_url(ix, window, cx);
                    }),
                )
                .into_any_element(),
        )
    }

    /// How wide the picture at `ix` is allowed to be: from its own left edge
    /// to the editor's right one, so an indented image gets the narrower
    /// column it actually sits in.
    ///
    /// Never below [`MIN_IMAGE_WIDTH`]: a window narrower than the floor would
    /// otherwise put the ceiling under it, which clamps the wrong way round
    /// and panics rather than giving back a small picture.
    pub(super) fn column_width(&self, ix: usize) -> Option<u32> {
        let bounds = self.layouts.picture_bounds(ix)?;
        let column = self.origin.x + self.width - bounds.origin.x;
        Some(column.max(px(MIN_IMAGE_WIDTH)).as_f32().round() as u32)
    }

    /// The width a drag reaching `x` asks for, bounded by the column.
    pub(super) fn dragged_width(&self, ix: usize, x: gpui::Pixels) -> Option<u32> {
        let bounds = self.layouts.picture_bounds(ix)?;
        let asked = (x - bounds.origin.x)
            .max(px(MIN_IMAGE_WIDTH))
            .as_f32()
            .round() as u32;
        Some(asked.min(self.column_width(ix)?))
    }

    /// Where the picture at `ix` sits at `width`, in this editor's own
    /// coordinates.
    ///
    /// The width is taken from `width` rather than from the box that painted,
    /// which is a frame behind: a handle placed from that box would sit at the
    /// picture's previous edge until something unrelated asked for another
    /// frame. The origin and the height are read back, because neither is
    /// something this can work out and both are right for the picture as it
    /// stands.
    pub(super) fn picture_box(
        &self,
        ix: usize,
        width: Option<u32>,
    ) -> Option<gpui::Bounds<gpui::Pixels>> {
        let painted = self.layouts.picture_bounds(ix)?;
        // Zero until the picture has decoded — nothing to grab yet.
        if painted.size.width <= px(theme::layout::LENGTH_0) {
            return None;
        }
        let column = self.column_width(ix)?;
        let width = width.map_or(painted.size.width, |width| px(width.min(column) as f32));
        Some(gpui::Bounds::new(
            gpui::point(
                painted.origin.x - self.origin.x,
                painted.origin.y - self.origin.y,
            ),
            gpui::size(width, painted.size.height),
        ))
    }

    /// End a resize, writing the width down. `false` when none was running,
    /// which is what leaves the release to whatever else claims it.
    pub(super) fn drop_resize(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((ix, live)) = self.resizing.take() else {
            return false;
        };
        // Dragged back out to the column: forget the width rather than pin it
        // a pixel short, so letting go all the way round-trips as plain
        // `![alt](url)` again.
        let width = match (live, self.column_width(ix)) {
            (Some(live), Some(full)) if live + 2 >= full => None,
            _ => live,
        };
        let current = self.doc.blocks.get(ix).and_then(|block| match &block.kind {
            BlockKind::Image { width, .. } => Some(*width),
            _ => None,
        });
        if current != Some(width) {
            self.edit(EditKind::Structure, cx, |this| {
                if let Some(BlockKind::Image { width: at, .. }) = this
                    .doc
                    .edit()
                    .blocks
                    .get_mut(ix)
                    .map(|block| &mut block.kind)
                {
                    *at = width;
                }
                vec![]
            });
            // Made where the handle was, not at the caret — see `drop_height`.
            self.reveal = None;
            // Handed back its natural width, which only the paint that
            // measures it knows: the next frame still places the handle from
            // the width being left behind, and this asks for the one after,
            // which can see the picture it belongs to.
            if width.is_none() {
                window.refresh();
            }
        } else {
            // The stand-in picture is painted from `resizing` and this frame
            // no longer has one, which an edit would have said for us.
            cx.notify();
        }
        true
    }

    /// The grab strip along a picture's right edge — the one under the
    /// pointer, else the one being resized (which can end up outside the
    /// image once a drag overshoots its bounds).
    ///
    /// Painted with [`ui::widgets::Layout::split_handle`] rather than a
    /// bespoke bar: a pane divider and an image's edge are the same shape,
    /// a hairline in a wider grab strip, so the resized picture matches the
    /// rest of the app's resize affordances instead of inventing a second one.
    pub(super) fn resize_handle(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let has_url = |ix: &usize| {
            matches!(
                self.doc.blocks.get(*ix).map(|block| &block.kind),
                Some(BlockKind::Image { url, .. }) if !url.is_empty()
            )
        };
        let ix = [self.resizing.map(|(ix, _)| ix), self.hovered]
            .into_iter()
            .flatten()
            .find(has_url)?;
        let dragging = self.resizing.is_some_and(|(resizing, _)| resizing == ix);
        // The document's own value, so a press that never moves releases into
        // the width it started from and writes nothing.
        let current = match self.doc.blocks.get(ix).map(|block| &block.kind) {
            Some(BlockKind::Image { width, .. }) => *width,
            _ => None,
        };
        let picture = self.picture_box(ix, current)?;
        Some(
            theme
                .split_handle(Axis::Horizontal, SplitStyle::Line { dragging })
                .id("image-resize-handle")
                .absolute()
                .left(picture.origin.x + picture.size.width - px(theme::layout::LENGTH_4_5))
                .top(picture.origin.y)
                .h(picture.size.height)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
                        this.press_claimed = true;
                        this.resizing = Some((ix, current));
                        cx.notify();
                    }),
                )
                .into_any_element(),
        )
    }

    /// The picture at its live width while a resize is in flight — painted a
    /// second time, directly over the real one, because that one is
    /// [`markdown::Doc`] data and the document holds nothing until the handle
    /// is released.
    pub(super) fn resize_preview(&self) -> Option<AnyElement> {
        // Nothing dragged yet, so nothing to stand in for: the picture already
        // painted is the picture this width means.
        let (ix, live) = match self.resizing? {
            (ix, Some(live)) => (ix, live),
            _ => return None,
        };
        let Some(BlockKind::Image { url, .. }) = self.doc.blocks.get(ix).map(|block| &block.kind)
        else {
            return None;
        };
        let box_ = self.picture_box(ix, Some(live))?;
        let picture = img(markdown::image_source(url, self.base.as_deref()));
        Some(
            div()
                .absolute()
                .left(box_.origin.x)
                .top(box_.origin.y)
                // No height: the picture derives its own from the width it is
                // given, which is right whatever it is a picture of. Computing
                // one here would need an aspect ratio, and the only box to
                // read one off spans the column rather than the picture until
                // a width has been written down.
                .w(box_.size.width)
                .overflow_hidden()
                .child(picture.w(box_.size.width))
                .into_any_element(),
        )
    }

    /// The prompt itself, under the picture it belongs to.
    pub(super) fn url_prompt(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let prompt = self.url_prompt.as_ref()?;
        Some(popover::menu_at(
            "image-url",
            prompt.at,
            popover::popover_card(theme)
                .w(px(PROMPT_WIDTH))
                // Without this the editor's own press listener runs next and
                // takes the focus back off the field being clicked into.
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &gpui::MouseDownEvent, _, _| this.press_claimed = true),
                )
                .on_mouse_down_out(
                    cx.listener(|this, _, window, cx| this.cancel_url(&CancelUrl, window, cx)),
                )
                // The card is this field's frame; a box on the field would be a
                // second one. Padded like a menu row so the text lands where a
                // row's would.
                .child(
                    div()
                        .px(px(theme::layout::SPACE_8))
                        .py(px(theme::layout::SPACE_6))
                        .child(prompt.field.clone().into_any_element()),
                )
                .into_any_element(),
            None,
        ))
    }
}

impl Editor {
    /// The picture under `position`, as its right-click menu's target.
    pub(super) fn image_target_at(
        &self,
        position: Point<gpui::Pixels>,
    ) -> Option<markdown::PictureMenu> {
        let ix = self.layouts.block_at(position)?;
        if !self.layouts.picture_bounds(ix)?.contains(&position) {
            return None;
        }
        let BlockKind::Image { url, .. } = &self.doc.blocks.get(ix)?.kind else {
            return None;
        };
        Some(markdown::PictureMenu::new(url, self.base()))
    }
}
