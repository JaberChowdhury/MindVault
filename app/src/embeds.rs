//! Embeds and transclusion: what `![[note]]`, `![[note#heading]]`,
//! `![[note#^block]]`, `![[image.png]]` and `![[file.pdf]]` paint when they
//! stand alone in a block.
//!
//! The markdown crate recognises the spelling ([`markdown::Text::sole_embed`])
//! and asks the app, through [`markdown::Links::embed`], what to paint; this
//! module is the answer. A note embed paints the target — whole, one
//! heading's section, or one anchored block — read-only, under a header that
//! opens the source at the heading or block named. An image paints the
//! picture; a PDF or other file paints a card that opens it, there being no
//! viewer to embed yet. Anything unresolved paints an honest placeholder
//! that says what is missing and, for a note, creates it on click — the
//! same promise clicking a plain `[[wikilink]]` already makes.
//!
//! Transclusion is recursive — an embedded note may embed another — so a
//! thread-local stack of the targets currently being painted bounds it:
//! a target already on the stack is a loop, and [`MAX_DEPTH`] levels is
//! deep enough for any note that is not trying to be a fractal. Rendering
//! is synchronous element-building, so the stack only has to live for the
//! duration of one paint.

use std::cell::RefCell;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, App, CursorStyle, MouseButton, WeakEntity, Window, div, img, prelude::*, px,
};
use theme::Theme;
use ui::scroll::{self, Axes};
use ui::tooltip::Tooltip;

use crate::app::NotesApp;

/// How many levels of transclusion paint before the next one is a
/// placeholder instead. Obsidian has no stated limit; a vault that nests
/// embeds deeper than this is almost certainly looping through distinct
/// fragments, which the cycle check alone cannot see.
const MAX_DEPTH: usize = 4;

/// Source bytes one note embed will clone, hash and parse per paint
/// (Wave 6.5). An embed of a 5 MiB note otherwise cloned and hashed
/// the whole note on every frame it was visible, then rendered every
/// block of it — the transclusion is a preview, so it previews a
/// bounded prefix and says so.
const MAX_EMBED_SOURCE_BYTES: usize = 256 * 1024;

/// Blocks one transclusion paints. The embedded render has no layout
/// sink, so it is not virtualised: every block builds every frame.
const MAX_EMBED_BLOCKS: usize = 200;

/// `source` bounded to [`MAX_EMBED_SOURCE_BYTES`] at a char boundary,
/// and whether anything was cut.
fn capped_source(source: &str) -> (String, bool) {
    if source.len() <= MAX_EMBED_SOURCE_BYTES {
        return (source.to_string(), false);
    }
    let mut end = MAX_EMBED_SOURCE_BYTES;
    while end > 0 && !source.is_char_boundary(end) {
        end -= 1;
    }
    (source[..end].to_string(), true)
}

thread_local! {
    /// Targets whose transclusion is being painted right now, outermost
    /// first. See the module docs.
    static PAINTING: RefCell<Vec<(String, usize)>> = const { RefCell::new(Vec::new()) };
    /// Extracted transclusions by target key, with the hash of the source
    /// they were extracted from. Painting happens every frame (the caret
    /// blinks), and re-parsing the target note each time is the one cost
    /// worth not paying; the hash is what keeps the cache honest when the
    /// target is edited.
    /// Byte-budgeted by source length (Wave 16): a parsed `Doc`
    /// runs a few times its source, and sources cap at
    /// [`MAX_EMBED_SOURCE_BYTES`], so the old 64-entry cap could
    /// retain tens of MiB of transclusions.
    static EXTRACTED: RefCell<crate::byte_cache::ByteCache<String, (u64, markdown::Doc)>> =
        RefCell::new(crate::byte_cache::ByteCache::new(4 * 1024 * 1024));
}

/// Why a transclusion is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refusal {
    /// The target is already being painted further out: `![[A]]` in A, or
    /// A embedding B embedding A.
    Cycle,
    /// [`MAX_DEPTH`] levels are already painting.
    TooDeep,
}

/// Whether painting `key` inside `stack` is refused, and why.
fn refusal(stack: &[String], key: &str) -> Option<Refusal> {
    if stack.iter().any(|painting| painting == key) {
        Some(Refusal::Cycle)
    } else if stack.len() >= MAX_DEPTH {
        Some(Refusal::TooDeep)
    } else {
        None
    }
}

/// One level of transclusion being painted; dropping it leaves the level.
/// The note index rides along so a same-note embed (`![[#heading]]`)
/// inside a transclusion resolves against the note being transcluded,
/// not whichever tab happens to be active.
struct Painting(String);

impl Painting {
    fn enter(key: String, note: usize) -> Result<Self, Refusal> {
        PAINTING.with(|stack| {
            let mut stack = stack.borrow_mut();
            let keys: Vec<String> = stack.iter().map(|(key, _)| key.clone()).collect();
            match refusal(&keys, &key) {
                Some(refusal) => Err(refusal),
                None => {
                    stack.push((key.clone(), note));
                    Ok(Self(key))
                }
            }
        })
    }

    /// The note whose transclusion is innermost, if any is painting.
    fn innermost_note() -> Option<usize> {
        PAINTING.with(|stack| stack.borrow().last().map(|(_, note)| *note))
    }
}

impl Drop for Painting {
    fn drop(&mut self) {
        PAINTING.with(|stack| {
            let mut stack = stack.borrow_mut();
            if let Some(at) = stack.iter().rposition(|(painting, _)| painting == &self.0) {
                stack.remove(at);
            }
        });
    }
}

/// What an embed target resolved to, cloned out of the app so the element
/// can be built without holding the app borrowed — building it paints
/// nested embeds, which ask the app again.
enum Gathered {
    Note {
        /// Index into the app's notes, for nested same-note embeds.
        index: usize,
        title: String,
        /// The note's markdown body, frontmatter already split off,
        /// bounded to [`MAX_EMBED_SOURCE_BYTES`].
        source: String,
        /// Whether `source` was cut at the cap.
        truncated: bool,
        /// The folder relative links inside the transclusion resolve
        /// against: the target note's own folder.
        dir: Option<PathBuf>,
        /// Identity for the cycle check and the extraction cache: the
        /// note (by path where it has one) plus the fragment named.
        key: String,
    },
    Attachment {
        path: PathBuf,
    },
    /// An Excalidraw drawing: paints its rendered preview, click
    /// opens it in the drawing pane.
    Drawing {
        path: PathBuf,
        title: String,
        /// The whole file text (the preview renderer parses it).
        source: String,
    },
    /// A note no candidate answers to; clicking the placeholder creates it.
    MissingNote,
    /// An attachment name no file in the vault answers to.
    MissingAttachment,
}

/// Resolve `target` against the app's notes and attachments. `base` is the
/// folder of the note the embed is written in.
fn gather(app: &NotesApp, target: &markdown::Wikilink, base: Option<&Path>) -> Gathered {
    let name = target.note();
    // Resolve once. `wikilink_candidates` rebuilds a candidate (with
    // allocations) for every note in the vault, and this used to run
    // it up to three times per embed per frame — at 10k notes and a
    // screenful of embeds that is the frame. Attachment names do not
    // resolve at all unless they name a drawing.
    let drawing_name = crate::excalidraw::is_drawing_name(name);
    let resolved = if name.is_empty() || (crate::wikilinks::is_attachment(name) && !drawing_name) {
        None
    } else {
        crate::wikilinks::resolve(name, &app.wikilink_candidates())
    };
    // A drawing embed (`![[Sketch.excalidraw]]`, or `![[Sketch]]`
    // where Sketch is a drawing note) paints the rendered scene,
    // Obsidian-Excalidraw style, not the markdown face.
    let drawing_note = resolved
        .and_then(|found| app.notes.get(found))
        .filter(|note| {
            note.path
                .as_deref()
                .is_some_and(crate::excalidraw::is_drawing_path)
        });
    if drawing_name || drawing_note.is_some() {
        if let Some(note) = drawing_note
            && let Some(path) = &note.path
        {
            let source = std::fs::read_to_string(path).unwrap_or_default();
            return Gathered::Drawing {
                path: path.clone(),
                title: note.title.clone(),
                source,
            };
        }
        if drawing_name {
            return Gathered::MissingAttachment;
        }
    }
    if crate::wikilinks::is_attachment(name) {
        return match find_attachment(app, name, base) {
            Some(path) => Gathered::Attachment { path },
            None => Gathered::MissingAttachment,
        };
    }
    let found = if name.is_empty() {
        // `![[#heading]]` transcludes this note's own section — the note
        // being transcluded when nested, else the active tab's.
        Painting::innermost_note().or_else(|| app.active_note())
    } else {
        resolved
    };
    let Some(found) = found else {
        return Gathered::MissingNote;
    };
    let Some(note) = app.notes.get(found) else {
        return Gathered::MissingNote;
    };
    // The live body of an open note, the index's copy of an unopened one
    // (an unopened note's in-memory source is empty), and only then the
    // file itself — the index is still building, or the note arrived by a
    // path that never indexed it.
    // Bounded before cloning where the body is borrowed: embedding a
    // huge note must not clone (then hash, then parse) all of it on
    // every frame. See `MAX_EMBED_SOURCE_BYTES`.
    let (source, truncated) = if app.open.contains_key(&found) {
        capped_source(&note.source)
    } else if let Some(entry) = note.path.as_deref().and_then(|path| app.index.get(path)) {
        capped_source(&entry.body)
    } else if !note.source.is_empty() {
        capped_source(&note.source)
    } else if let Some(path) = &note.path {
        let body = std::fs::read_to_string(path)
            .map(|contents| crate::frontmatter::split(&contents).1)
            .unwrap_or_default();
        capped_source(&body)
    } else {
        (String::new(), false)
    };
    let identity = note
        .path
        .as_deref()
        .map_or_else(|| note.title.clone(), |path| path.display().to_string());
    Gathered::Note {
        index: found,
        title: note.title.clone(),
        source,
        truncated,
        dir: app.note_dir(found),
        key: format!(
            "{}#{}",
            identity.to_lowercase(),
            target.fragment().unwrap_or_default().to_lowercase()
        ),
    }
}

/// The vault file an attachment embed names: where the link says, relative
/// to the linking note or the vault root, then by name anywhere in the
/// vault — Obsidian resolves `![[pic.png]]` by name, and the attachments
/// folder is exactly where such a name would otherwise not be found from.
pub(crate) fn find_attachment(app: &NotesApp, name: &str, base: Option<&Path>) -> Option<PathBuf> {
    let mut places = Vec::new();
    if let Some(base) = base {
        places.push(base.join(name));
    }
    if let Some(vault) = &app.vault_path {
        places.push(vault.join(name));
    }
    if let Some(found) = places.into_iter().find(|path| path.is_file()) {
        return Some(found);
    }
    // Borrowed, not cloned into a Vec first: this runs per visible
    // attachment embed per frame, over every attachment in the vault.
    pick_attachment(
        app.attachments.iter().map(|attachment| &attachment.path),
        app.vault_path.as_deref(),
        name,
    )
}

/// The attachment a name picks out of `paths`: an exact vault-relative
/// match first, then a file whose name matches (the shortest path, so the
/// answer is stable), both case-insensitive.
fn pick_attachment<'a>(
    paths: impl IntoIterator<Item = &'a PathBuf>,
    vault: Option<&Path>,
    name: &str,
) -> Option<PathBuf> {
    let wanted = name.trim().trim_start_matches('/').replace('\\', "/");
    let wanted_lower = wanted.to_lowercase();
    let basename = wanted_lower.rsplit('/').next().unwrap_or_default();
    paths
        .into_iter()
        .filter_map(|path| {
            let relative = vault
                .and_then(|vault| path.strip_prefix(vault).ok())
                .map(|relative| {
                    relative
                        .components()
                        .filter_map(|component| component.as_os_str().to_str())
                        .collect::<Vec<_>>()
                        .join("/")
                        .to_lowercase()
                });
            let file_name = path
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_lowercase);
            let rank = if relative.as_deref() == Some(wanted_lower.as_str()) {
                0
            } else if relative
                .as_deref()
                .is_some_and(|relative| relative.ends_with(&format!("/{wanted_lower}")))
            {
                1
            } else if file_name.as_deref() == Some(basename) {
                2
            } else {
                return None;
            };
            Some((rank, path.components().count(), path.clone()))
        })
        .min()
        .map(|(_, _, path)| path)
}

/// The section of `source` an embed names — whole note, heading section or
/// anchored block — or `None` when the heading or block is not there.
/// Cached by target key against the source's hash; see [`EXTRACTED`].
fn extracted(
    key: &str,
    source: &str,
    target: &markdown::Wikilink,
    cx: &App,
) -> Option<markdown::Doc> {
    let mut hasher = DefaultHasher::new();
    source.hash(&mut hasher);
    let hash = hasher.finish();
    let cached = EXTRACTED.with(|cache| {
        cache
            .borrow_mut()
            .get(&key.to_string())
            .filter(|(seen, _)| *seen == hash)
            .map(|(_, doc)| doc)
    });
    if let Some(doc) = cached {
        return Some(doc);
    }
    use markdown::AppExt as _;
    let doc = markdown::parse_with(source, &cx.marks());
    let section = if let Some(id) = target.block_id() {
        doc.block_section(id)
    } else if let Some(heading) = target.heading() {
        doc.heading_section(heading)
    } else {
        Some(doc.without_block_ids())
    }?;
    EXTRACTED.with(|cache| {
        cache
            .borrow_mut()
            .insert(key.to_string(), (hash, section.clone()), source.len());
    });
    Some(section)
}

/// The width an image embed's display text states: `![[pic.png|480]]`, or
/// `|480x320` of which the width is honoured and the height left to the
/// picture's own ratio.
fn image_width(display: &str) -> Option<u32> {
    let (width, _) = display
        .trim()
        .split_once('x')
        .unwrap_or((display.trim(), ""));
    width
        .trim()
        .parse::<u32>()
        .ok()
        .filter(|width| (16..=8192).contains(width))
}

/// What an embed paints. Called from [`markdown::Links::embed`] with the
/// app's weak entity; `None` only when the app is gone, leaving the embed
/// painted as its link text.
pub(crate) fn element(
    host: WeakEntity<NotesApp>,
    target: markdown::Wikilink,
    display: &str,
    block: usize,
    base: Option<PathBuf>,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    if crate::wikilinks::host_leased() {
        return None;
    }
    let gathered = host
        .read_with(cx, |app, _| gather(app, &target, base.as_deref()))
        .ok()?;
    let theme = Theme::of(cx).clone();
    Some(match gathered {
        Gathered::Attachment { path } => {
            attachment_element(&host, &target, display, block, &path, &theme, cx)
        }
        Gathered::Drawing {
            path,
            title,
            source,
        } => drawing_element(
            &host, &target, display, block, &path, &title, &source, &theme,
        ),
        Gathered::MissingAttachment => placeholder(
            &host,
            &target,
            block,
            &theme,
            format!("No file in the vault matches ![[{}]]", target.note()),
            "Click to look again",
        ),
        Gathered::MissingNote => placeholder(
            &host,
            &target,
            block,
            &theme,
            format!("{} does not exist yet", target.note()),
            "Click to create it and embed it",
        ),
        Gathered::Note {
            index,
            title,
            source,
            truncated,
            dir,
            key,
        } => note_element(
            &host, &target, block, index, &title, &source, truncated, dir, &key, window, cx, &theme,
        ),
    })
}

/// A note transcluded: a header naming the source (clicking it opens the
/// note at the heading or block named) over the extracted content,
/// read-only.
#[allow(clippy::too_many_arguments)]
fn note_element(
    host: &WeakEntity<NotesApp>,
    target: &markdown::Wikilink,
    block: usize,
    index: usize,
    title: &str,
    source: &str,
    truncated: bool,
    dir: Option<PathBuf>,
    key: &str,
    window: &mut Window,
    cx: &mut App,
    theme: &Theme,
) -> AnyElement {
    let _painting = match Painting::enter(key.to_string(), index) {
        Ok(painting) => painting,
        Err(Refusal::Cycle) => {
            return placeholder(
                host,
                target,
                block,
                theme,
                format!("Embed loop: {title} is already shown above"),
                "Click to open it instead",
            );
        }
        Err(Refusal::TooDeep) => {
            return placeholder(
                host,
                target,
                block,
                theme,
                format!("{title} is embedded too deeply to show"),
                "Click to open it instead",
            );
        }
    };
    let Some(mut doc) = extracted(key, source, target, cx) else {
        let missing = match (target.heading(), target.block_id()) {
            (_, Some(id)) => format!("No block ^{id} in {title}"),
            (Some(heading), _) => format!("No heading \"{heading}\" in {title}"),
            _ => format!("Nothing to embed from {title}"),
        };
        return placeholder(
            host,
            target,
            block,
            theme,
            missing,
            "Click to open the note",
        );
    };
    // Bound the un-virtualised embedded render (see `MAX_EMBED_BLOCKS`).
    let total_blocks = doc.blocks.len();
    let blocks_cut = total_blocks > MAX_EMBED_BLOCKS;
    if blocks_cut {
        doc.blocks.truncate(MAX_EMBED_BLOCKS);
    }
    let label = match (target.heading(), target.block_id()) {
        (_, Some(id)) => format!("{title} › ^{id}"),
        (Some(heading), _) => format!("{title} › {heading}"),
        _ => title.to_string(),
    };
    let body: AnyElement = if doc.blocks.iter().all(|block| {
        block
            .text_at(markdown::Part::Body)
            .is_none_or(|text| text.text.trim().is_empty())
    }) {
        div()
            .text_color(theme.text_faint)
            .child("(empty)")
            .into_any_element()
    } else {
        markdown::render_with(
            &doc,
            markdown::Editing {
                caption: markdown::Caption::Hidden,
                copy: markdown::CopyButton::Hidden,
                base: dir.as_deref(),
                ..markdown::Editing::default()
            },
            window,
            cx,
        )
    };
    div()
        .flex()
        .flex_col()
        .gap(px(theme::layout::space_6()))
        .border_l(px(theme::layout::BORDER_2))
        .border_color(theme.accent)
        .pl(px(theme::layout::space_12()))
        .py(px(theme::layout::space_4()))
        .child(header(host, target, block, theme, label))
        .child(body)
        .children((truncated || blocks_cut).then(|| {
            div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(format!(
                    "Embed preview truncated ({} of {title} shown). Click the header to open it in full.",
                    if blocks_cut {
                        format!("first {MAX_EMBED_BLOCKS} blocks")
                    } else {
                        format!("first {} KiB", MAX_EMBED_SOURCE_BYTES / 1024)
                    }
                ))
                .into_any_element()
        }))
        .into_any_element()
}

/// The header over a transclusion, and the way back to its source.
fn header(
    host: &WeakEntity<NotesApp>,
    target: &markdown::Wikilink,
    block: usize,
    theme: &Theme,
    label: String,
) -> AnyElement {
    let host = host.clone();
    let target = target.clone();
    div()
        .id(gpui::ElementId::Name(
            format!("embed-header-{block}-{}", target.destination).into(),
        ))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(theme::layout::space_8()))
        .cursor(CursorStyle::PointingHand)
        .text_size(crate::ui_tokens::TEXT_SMALL)
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.text_muted)
        .hover(|el| el.text_color(theme.accent))
        // The press is the header's: stopped, so the editor does not also
        // take it as a caret placed beside the embed.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| {
            host.update(cx, |app, cx| app.open_wikilink(&target, window, cx))
                .ok();
        })
        .child(div().truncate().child(label))
        .child(
            div()
                .flex_none()
                .text_color(theme.text_faint)
                .child("Open ↗"),
        )
        .into_any_element()
}

/// An attachment embed: picture for image, rendered page for PDF,
/// player card for audio/video, open-card for the rest.
fn attachment_element(
    host: &WeakEntity<NotesApp>,
    target: &markdown::Wikilink,
    display: &str,
    block: usize,
    path: &Path,
    theme: &Theme,
    cx: &mut App,
) -> AnyElement {
    let kind = crate::attachments::classify(path);
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_string();
    if kind == crate::attachments::Kind::Pdf {
        // `![[file.pdf#page=3]]` paints that page (hayro raster,
        // cached); clicking opens the viewer at the same page.
        let page = crate::pdf_viewer::page_from_fragment(target.fragment()).unwrap_or(0);
        if let Some((image, (natural_w, natural_h))) = crate::pdf_viewer::embed_preview(path, page)
        {
            let width = image_width(display)
                .map(|width| width as f32)
                .unwrap_or_else(|| natural_w.min(720.0));
            let height = if natural_w > 0.0 {
                width * natural_h / natural_w
            } else {
                width * 1.414
            };
            let host = host.clone();
            let target = target.clone();
            return div()
                .flex()
                .flex_col()
                .gap(px(theme::layout::space_4()))
                .child(
                    div()
                        .id(gpui::ElementId::Name(
                            format!("embed-pdf-{block}-{}", target.destination).into(),
                        ))
                        .self_start()
                        .max_w_full()
                        .cursor(CursorStyle::PointingHand)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, window, cx| {
                            host.update(cx, |app, cx| app.open_wikilink(&target, window, cx))
                                .ok();
                        })
                        .child(
                            img(gpui::ImageSource::Render(image))
                                .w(px(width))
                                .h(px(height))
                                .max_w_full()
                                .rounded(px(theme::corner::radius(6.0)))
                                .border_1()
                                .border_color(theme.border),
                        ),
                )
                .child(
                    div()
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .text_color(theme.text_muted)
                        .child(format!(
                            "{name} · page {} — click to open in viewer",
                            page + 1
                        )),
                )
                .into_any_element();
        }
        return placeholder(
            host,
            target,
            block,
            theme,
            format!("PDF · {name} · page {}", page + 1),
            "Click to open it in the PDF viewer",
        );
    }
    if kind != crate::attachments::Kind::Image {
        let hint = match kind {
            crate::attachments::Kind::Audio | crate::attachments::Kind::Video => {
                "Click to open the player"
            }
            crate::attachments::Kind::Canvas
            | crate::attachments::Kind::Base
            | crate::attachments::Kind::Todo
            | crate::attachments::Kind::Image
            | crate::attachments::Kind::Pdf
            | crate::attachments::Kind::Archive
            | crate::attachments::Kind::Other => "Click to open it in its app",
        };
        return placeholder(
            host,
            target,
            block,
            theme,
            format!("{} · {name}", kind.label()),
            hint,
        );
    }
    let width = image_width(display);
    let caption = (width.is_none()
        && !display.trim().is_empty()
        && display.trim() != target.destination.trim())
    .then(|| display.trim().to_string());
    let host = host.clone();
    let target = target.clone();
    // SVG wikilink embeds go through the sanitised resvg
    // raster (crisp, no external refs); raster images keep
    // gpui's loader.
    let picture: AnyElement = if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
        && let Some(picture) =
            markdown::render::svg::local_element(&path.to_string_lossy(), None, width, cx)
    {
        picture
    } else {
        img(path.to_path_buf())
            .max_w_full()
            .rounded(px(theme::corner::radius(6.0)))
            .border_1()
            .border_color(theme.border)
            .when_some(width, |el, width| el.w(px(width as f32)))
            .into_any_element()
    };
    div()
        .flex()
        .flex_col()
        .gap(px(theme::layout::space_4()))
        .child(
            div()
                .id(gpui::ElementId::Name(
                    format!("embed-image-{block}-{}", target.destination).into(),
                ))
                .self_start()
                .max_w_full()
                .cursor(CursorStyle::PointingHand)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| {
                    host.update(cx, |app, cx| app.open_wikilink(&target, window, cx))
                        .ok();
                })
                .child(picture),
        )
        .children(caption.map(|caption| {
            div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(caption)
        }))
        .into_any_element()
}

/// A drawing embed: the scene rendered to an image (cached in
/// `excalidraw::preview`), click opens the drawing pane. An empty or
/// unreadable drawing paints an honest placeholder instead.
#[allow(clippy::too_many_arguments)]
fn drawing_element(
    host: &WeakEntity<NotesApp>,
    target: &markdown::Wikilink,
    display: &str,
    block: usize,
    path: &Path,
    title: &str,
    source: &str,
    theme: &Theme,
) -> AnyElement {
    let Some((image, (natural_w, natural_h))) = crate::excalidraw::preview(source) else {
        return placeholder(
            host,
            target,
            block,
            theme,
            format!("Drawing \u{00b7} {title}"),
            "Click to open it",
        );
    };
    let width = image_width(display)
        .map(|width| width as f32)
        .unwrap_or_else(|| natural_w.min(720.0));
    let height = if natural_w > 0.0 {
        width * natural_h / natural_w
    } else {
        width
    };
    let host = host.clone();
    let target = target.clone();
    let path = path.to_path_buf();
    div()
        .id(gpui::ElementId::Name(
            format!("embed-drawing-{block}-{}", target.destination).into(),
        ))
        .self_start()
        .max_w_full()
        .cursor(CursorStyle::PointingHand)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, cx| {
            let path = path.clone();
            host.update(cx, |app, cx| app.open_drawing_path(path, cx))
                .ok();
        })
        .child(
            img(gpui::ImageSource::Render(image))
                .w(px(width))
                .h(px(height))
                .max_w_full()
                .rounded(px(theme::corner::radius(6.0)))
                .border_1()
                .border_color(theme.border),
        )
        .into_any_element()
}

/// An embed that cannot paint its target: what is missing, and what a
/// click does about it. The click is the wikilink's own — create the note,
/// open the file, jump to the fragment — so the placeholder is a promise
/// the app already keeps elsewhere.
fn placeholder(
    host: &WeakEntity<NotesApp>,
    target: &markdown::Wikilink,
    block: usize,
    theme: &Theme,
    title: String,
    hint: &'static str,
) -> AnyElement {
    let host = host.clone();
    let target = target.clone();
    div()
        .id(gpui::ElementId::Name(
            format!("embed-placeholder-{block}-{}", target.destination).into(),
        ))
        .flex()
        .flex_col()
        .gap(px(theme::layout::space_2()))
        .rounded(px(theme::corner::radius(8.0)))
        .border_1()
        .border_dashed()
        .border_color(theme.border_strong)
        .bg(theme.surface_card)
        .px(px(theme::layout::space_12()))
        .py(px(theme::layout::space_10()))
        .cursor(CursorStyle::PointingHand)
        .hover(|el| el.bg(theme.element_hover))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| {
            host.update(cx, |app, cx| app.open_wikilink(&target, window, cx))
                .ok();
        })
        .child(div().text_color(theme.text).child(title))
        .child(
            div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(hint),
        )
        .into_any_element()
}

/// The hover preview for a wikilink (Obsidian's Page preview): the
/// target rendered — the whole note, its heading section, or its
/// anchored block — in a scrollable Bezel hover card. The header
/// opens the note at the fragment named; the card itself is
/// read-only and says so, editing being the note's own job (an
/// editor entity per hover would fight the editor already open on
/// the same note). `None` when the setting is off, or when Ctrl is
/// required and not held. The delay setting is honoured before
/// this is asked (see `markdown::Links::hover_delay`).
pub(crate) fn hover(
    host: WeakEntity<NotesApp>,
    target: &markdown::Wikilink,
    base: Option<PathBuf>,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let (enabled, require_ctrl) = host
        .read_with(cx, |app, _| {
            (
                app.settings().page_preview_enabled,
                app.settings().page_preview_require_ctrl,
            )
        })
        .ok()?;
    let modifiers = window.modifiers();
    if !crate::link_intel::preview_allowed(
        enabled,
        require_ctrl,
        modifiers.control,
        modifiers.secondary(cx),
    ) {
        return None;
    }
    let gathered = host
        .read_with(cx, |app, _| gather(app, target, base.as_deref()))
        .ok()?;
    let theme = Theme::of(cx).clone();
    Some(match gathered {
        Gathered::Note {
            title,
            source,
            truncated,
            dir,
            key,
            ..
        } => note_preview(
            &host, target, &title, &source, truncated, dir, &key, &theme, window, cx,
        ),
        Gathered::Drawing { title, .. } => preview_message(
            &host,
            target,
            title,
            "Excalidraw drawing — click the title to open it.".to_string(),
            &theme,
        ),
        Gathered::Attachment { path } => {
            let kind = crate::attachments::classify(&path);
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                .to_string();
            preview_message(
                &host,
                target,
                name,
                format!(
                    "{} in the vault — click the title to open it.",
                    kind.label()
                ),
                &theme,
            )
        }
        Gathered::MissingNote => preview_message(
            &host,
            target,
            target.note().to_string(),
            "Not created yet — click the title to create it.".to_string(),
            &theme,
        ),
        Gathered::MissingAttachment => preview_message(
            &host,
            target,
            target.note().to_string(),
            "No file in the vault matches this name.".to_string(),
            &theme,
        ),
    })
}

/// A note previewed: header, the extracted section rendered and
/// scrollable, and the read-only footer. Extraction is the
/// embed's own (cached, heading/block aware), bounded to
/// `link_intel::PREVIEW_MAX_BLOCKS` painted blocks.
#[allow(clippy::too_many_arguments)]
fn note_preview(
    host: &WeakEntity<NotesApp>,
    target: &markdown::Wikilink,
    title: &str,
    source: &str,
    source_truncated: bool,
    dir: Option<PathBuf>,
    key: &str,
    theme: &Theme,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let heading = crate::link_intel::preview_title(title, target.heading(), target.block_id());
    let Some(mut doc) = extracted(key, source, target, cx) else {
        let message = match (target.heading(), target.block_id()) {
            (_, Some(id)) => format!("No block ^{id} in this note."),
            (Some(heading), _) => format!("No heading \"{heading}\" in this note."),
            _ => "An empty note.".to_string(),
        };
        return preview_message(host, target, heading, message, theme);
    };
    let total_blocks = doc.blocks.len();
    let truncation = crate::link_intel::preview_truncation(total_blocks).or_else(|| {
        source_truncated.then(|| {
            "Preview shows the first part of a very large note. \
             Click the title to open it in full."
                .to_string()
        })
    });
    doc.blocks.truncate(crate::link_intel::PREVIEW_MAX_BLOCKS);
    let empty = doc.blocks.iter().all(|block| {
        block
            .text_at(markdown::Part::Body)
            .is_none_or(|text| text.text.trim().is_empty())
    });
    let body: AnyElement = if empty {
        div()
            .text_color(theme.text_faint)
            .child("An empty note.")
            .into_any_element()
    } else {
        markdown::render_with(
            &doc,
            markdown::Editing {
                caption: markdown::Caption::Hidden,
                copy: markdown::CopyButton::Hidden,
                base: dir.as_deref(),
                ..markdown::Editing::default()
            },
            window,
            cx,
        )
    };
    preview_card(
        host,
        target,
        heading,
        scroll::claiming_pane(
            gpui::ElementId::Name(format!("page-preview-{key}").into()),
            Axes::Vertical,
            window,
            cx,
        )
        .max_h(px(theme::layout::HEIGHT_360))
        .px(px(theme::layout::space_14()))
        .py(px(theme::layout::space_10()))
        .child(body)
        .into_any_element(),
        truncation,
        theme,
    )
}

/// A preview with nothing to render: the same card, a sentence
/// where the note would be.
fn preview_message(
    host: &WeakEntity<NotesApp>,
    target: &markdown::Wikilink,
    title: String,
    message: String,
    theme: &Theme,
) -> AnyElement {
    preview_card(
        host,
        target,
        title,
        div()
            .px(px(theme::layout::space_14()))
            .py(px(theme::layout::space_10()))
            .text_color(theme.text_muted)
            .child(message)
            .into_any_element(),
        None,
        theme,
    )
}

/// The card every preview wears: Bezel's popover surface at reading
/// width, a header that opens the target, the body, and a footer
/// that is honest about the card being read-only.
fn preview_card(
    host: &WeakEntity<NotesApp>,
    target: &markdown::Wikilink,
    title: String,
    body: AnyElement,
    note: Option<String>,
    theme: &Theme,
) -> AnyElement {
    let host = host.clone();
    let target = target.clone();
    ui::popover::popover_card_flush(theme)
        .w(px(theme::layout::WIDTH_440))
        .flex()
        .flex_col()
        .child(
            div()
                .id(gpui::ElementId::Name(
                    format!("page-preview-open-{}", target.destination).into(),
                ))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(theme::layout::space_8()))
                .px(px(theme::layout::space_14()))
                .py(px(theme::layout::space_10()))
                .border_b_1()
                .border_color(theme.border_faint)
                .cursor(CursorStyle::PointingHand)
                .hover(|el| el.bg(theme.element_hover))
                .tooltip(|window, cx| Tooltip::text("Open note", window, cx))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| {
                    host.update(cx, |app, cx| app.open_wikilink(&target, window, cx))
                        .ok();
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(title),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .text_color(theme.text_faint)
                        .child("Open ↗"),
                ),
        )
        .child(body)
        .child(
            div()
                .px(px(theme::layout::space_14()))
                .py(px(theme::layout::space_8()))
                .border_t_1()
                .border_color(theme.border_faint)
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_faint)
                .child(note.unwrap_or_else(|| {
                    "Read-only preview — click the title to open and edit.".to_string()
                })),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stack(keys: &[&str]) -> Vec<String> {
        keys.iter().map(|key| key.to_string()).collect()
    }

    #[test]
    fn a_target_already_painting_is_a_loop() {
        assert_eq!(refusal(&stack(&["a#"]), "a#"), Some(Refusal::Cycle));
        assert_eq!(refusal(&stack(&["a#", "b#"]), "a#"), Some(Refusal::Cycle));
        // The same note under a different fragment is not yet a loop; the
        // depth bound is what eventually stops fragment-hopping.
        assert_eq!(refusal(&stack(&["a#one"]), "a#two"), None);
        assert_eq!(refusal(&stack(&[]), "a#"), None);
    }

    #[test]
    fn nesting_is_bounded() {
        let deep = stack(&["a#", "b#", "c#", "d#"]);
        assert_eq!(deep.len(), MAX_DEPTH);
        assert_eq!(refusal(&deep, "e#"), Some(Refusal::TooDeep));
        // A loop is reported as a loop even at the bound.
        assert_eq!(refusal(&deep, "a#"), Some(Refusal::Cycle));
    }

    #[test]
    fn attachments_resolve_by_path_then_by_name() {
        let vault = Path::new("/vault");
        let paths = vec![
            PathBuf::from("/vault/attachments/pic.png"),
            PathBuf::from("/vault/deep/nested/pic.png"),
            PathBuf::from("/vault/attachments/report.pdf"),
        ];
        assert_eq!(
            pick_attachment(&paths, Some(vault), "attachments/pic.png"),
            Some(PathBuf::from("/vault/attachments/pic.png"))
        );
        // By bare name the shallower file wins, case-insensitively.
        assert_eq!(
            pick_attachment(&paths, Some(vault), "PIC.PNG"),
            Some(PathBuf::from("/vault/attachments/pic.png"))
        );
        assert_eq!(
            pick_attachment(&paths, Some(vault), "nested/pic.png"),
            Some(PathBuf::from("/vault/deep/nested/pic.png"))
        );
        assert_eq!(pick_attachment(&paths, Some(vault), "missing.png"), None);
    }

    #[test]
    fn embed_source_is_capped_at_a_char_boundary() {
        let (small, cut) = capped_source("hello");
        assert_eq!(small, "hello");
        assert!(!cut);
        // Multi-byte chars straddling the cap must not split.
        let big = "é".repeat(MAX_EMBED_SOURCE_BYTES);
        let (capped, cut) = capped_source(&big);
        assert!(cut);
        assert!(capped.len() <= MAX_EMBED_SOURCE_BYTES);
        assert!(capped.chars().all(|c| c == 'é'));
    }

    #[test]
    fn image_widths_parse_from_the_display_text() {
        assert_eq!(image_width("480"), Some(480));
        assert_eq!(image_width("480x320"), Some(480));
        assert_eq!(image_width("a caption"), None);
        assert_eq!(image_width("pic.png"), None);
        assert_eq!(image_width("0"), None);
    }
}
