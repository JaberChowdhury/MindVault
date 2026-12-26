//! In-app PDF viewer for vault attachments (Wave 10).
//!
//! Rendering is real rasterization, not a text dump: `hayro` (pure
//! Rust, no pdfium/native library, embedded standard-14 fonts and
//! CMaps) paints each page to a pixmap that GPUI shows as a
//! `RenderImage`, the same path drawing embeds use. The pane takes
//! the editor area like the canvas/base panes and the image preview
//! (attachments are not notes, so they do not enter the note tab
//! strip — see the wave report for that gap).
//!
//! Around the page: prev/next + jump-to-page, zoom (fit-width,
//! 50%–300%), a thumbnail rail (first pages, capped), in-PDF search
//! over the lopdf text layer with per-page hit counts and snippets,
//! a text-layer toggle, and copy-page-text. Honest limits: search
//! hits are not highlighted on the raster (hayro exposes no glyph
//! positions here), text selection is copy-page / text-layer rather
//! than drag-select over the raster, and encrypted or malformed
//! PDFs fall back to the extracted-text view with the reason shown.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{AnyElement, Context, SharedString, prelude::*, px};
use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::Pdf;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings};
use theme::Theme;
use ui::icons::glyph;
use ui::input::TextField;
use ui::scroll::{self, Axes};
use ui::stack;
use ui::tooltip::Tooltip;
use ui::widgets::{ButtonStyle, Buttons as _, Content as _};

use crate::app::NotesApp;
use crate::shell;

/// Largest PDF the viewer will load into memory.
pub(crate) const MAX_VIEWER_BYTES: u64 = 64 * 1024 * 1024;
/// Thumbnails rendered eagerly on open (the rail says when capped).
const MAX_THUMBS: usize = 24;
/// Pages whose text layer is extracted for search/copy.
const MAX_TEXT_PAGES: usize = 500;
/// Display width (px) fit-width aims for; the scroll pane centres it.
const FIT_WIDTH_PX: f32 = 800.0;
/// Zoom steps for the +/- controls, as a fraction of page points.
const ZOOM_STEPS: [f32; 8] = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 2.5, 3.0];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Zoom {
    FitWidth,
    Scale(f32),
}

impl Zoom {
    pub(crate) fn label(self) -> String {
        match self {
            Zoom::FitWidth => "Fit width".to_string(),
            Zoom::Scale(scale) => format!("{}%", (scale * 100.0).round() as i32),
        }
    }

    /// Display width in px for a page `page_pt` points wide.
    pub(crate) fn display_width(self, page_pt: f32) -> f32 {
        match self {
            Zoom::FitWidth => FIT_WIDTH_PX,
            Zoom::Scale(scale) => (page_pt * scale).clamp(120.0, 3200.0),
        }
    }

    fn stepped(self, page_pt: f32, up: bool) -> Zoom {
        let current = match self {
            Zoom::FitWidth => FIT_WIDTH_PX / page_pt.max(1.0),
            Zoom::Scale(scale) => scale,
        };
        let next = if up {
            ZOOM_STEPS
                .iter()
                .copied()
                .find(|step| *step > current + 0.01)
                .unwrap_or(3.0)
        } else {
            ZOOM_STEPS
                .iter()
                .rev()
                .copied()
                .find(|step| *step < current - 0.01)
                .unwrap_or(0.5)
        };
        Zoom::Scale(next)
    }
}

/// Parse a `#page=N` fragment (Obsidian PDF link syntax, 1-based).
pub(crate) fn page_from_fragment(fragment: Option<&str>) -> Option<usize> {
    let raw = fragment?.trim().strip_prefix("page=")?;
    let page: usize = raw.trim().parse().ok()?;
    page.checked_sub(1)
}

/// Clamp a 0-based page into `0..page_count` (0 when empty).
pub(crate) fn clamp_page(page: usize, page_count: usize) -> usize {
    page.min(page_count.saturating_sub(1))
}

/// One search hit: a page, how many times the query occurs there,
/// and a snippet around the first occurrence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SearchHit {
    pub(crate) page: usize,
    pub(crate) count: usize,
    pub(crate) snippet: String,
}

/// Case-insensitive search over per-page text.
pub(crate) fn search_pages(pages: &[String], query: &str) -> Vec<SearchHit> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    for (page, text) in pages.iter().enumerate() {
        let lower = text.to_lowercase();
        let count = lower.matches(&needle).count();
        if count == 0 {
            continue;
        }
        let at = lower.find(&needle).unwrap_or(0);
        let start = text[..at.min(text.len())]
            .rfind(|c: char| c.is_whitespace())
            .map_or(at.saturating_sub(40), |_| at.saturating_sub(40));
        let mut start = start.min(text.len());
        while start > 0 && !text.is_char_boundary(start) {
            start -= 1;
        }
        let mut end = (at + needle.len() + 60).min(text.len());
        while end < text.len() && !text.is_char_boundary(end) {
            end += 1;
        }
        let snippet = text[start..end]
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        hits.push(SearchHit {
            page,
            count,
            snippet,
        });
        if hits.len() >= 100 {
            break;
        }
    }
    hits
}

/// Rasterize one page of an already-parsed PDF at `scale`
/// (pixmap px per PDF point), capped so a huge page/zoom cannot
/// allocate unbounded memory. Returns the image and page size (pt).
fn render_page(pdf: &Pdf, page: usize, scale: f32) -> Option<(Arc<gpui::RenderImage>, (f32, f32))> {
    let pages = pdf.pages();
    let page_ref = pages.get(page)?;
    let (width_pt, height_pt) = page_ref.render_dimensions();
    if width_pt <= 0.0 || height_pt <= 0.0 {
        return None;
    }
    // Cap the pixmap at ~2600px wide / ~3600px tall.
    let scale = scale
        .min(2600.0 / width_pt)
        .min(3600.0 / height_pt)
        .clamp(0.05, 4.0);
    let cache = RenderCache::new();
    let pixmap = hayro::render(
        page_ref,
        &cache,
        &InterpreterSettings::default(),
        &RenderSettings::default(),
        &PixmapSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: WHITE,
        },
    );
    let png = pixmap.into_png().ok()?;
    let decoded = image::load_from_memory_with_format(&png, image::ImageFormat::Png).ok()?;
    let mut rgba = decoded.to_rgba8();
    let (width, height) = (rgba.width(), rgba.height());
    for pixel in rgba.as_mut().as_chunks_mut::<4>().0 {
        gpui::swap_rgba_pa_to_bgra(pixel);
    }
    let buffer = image::RgbaImage::from_raw(width, height, rgba.into_raw())?;
    Some((
        Arc::new(gpui::RenderImage::new([image::Frame::new(buffer)])),
        (width_pt, height_pt),
    ))
}

/// Load + parse a PDF file, bounded. `Err` is a user-facing reason.
fn load_pdf(path: &Path) -> Result<Pdf, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("Cannot read this PDF: {e}"))?;
    if meta.len() > MAX_VIEWER_BYTES {
        return Err(format!(
            "This PDF is {} MiB; the in-app viewer loads up to {} MiB. Open it in the default app.",
            meta.len() / (1024 * 1024),
            MAX_VIEWER_BYTES / (1024 * 1024)
        ));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("Cannot read this PDF: {e}"))?;
    if !bytes.starts_with(b"%PDF-") {
        return Err("This file is not a PDF (no %PDF header).".to_string());
    }
    Pdf::new(bytes).map_err(|e| {
        format!("This PDF could not be parsed ({e:?}); it may be encrypted or damaged.")
    })
}

/// Per-page text via lopdf (the same engine the export post-process
/// uses), capped. Empty strings for pages with no text layer.
pub(crate) fn page_texts(path: &Path, page_count: usize) -> Vec<String> {
    let Ok(doc) = lopdf::Document::load(path) else {
        return Vec::new();
    };
    let count = page_count.min(MAX_TEXT_PAGES);
    (1..=count)
        .map(|page| {
            doc.extract_text_with_limit(&[page as u32], 8 * 1024 * 1024)
                .unwrap_or_default()
        })
        .collect()
}

thread_local! {
    /// Embed previews by (path, mtime, page): painting an embed
    /// happens every frame, rasterizing must not. Byte-budgeted
    /// (Wave 16): a 720px-wide page raster is ~3 MiB, so the old
    /// 32-entry cap was a ~94 MiB worst case.
    static EMBED_CACHE: RefCell<crate::byte_cache::ByteCache<(PathBuf, u64, usize), Option<(Arc<gpui::RenderImage>, (f32, f32))>>> =
        RefCell::new(crate::byte_cache::ByteCache::new(16 * 1024 * 1024));
}

/// Rendered page for a `![[file.pdf#page=N]]` embed, cached.
pub(crate) fn embed_preview(
    path: &Path,
    page: usize,
) -> Option<(Arc<gpui::RenderImage>, (f32, f32))> {
    let mtime = std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    let key = (path.to_path_buf(), mtime, page);
    if let Some(cached) = EMBED_CACHE.with(|cache| cache.borrow_mut().get(&key)) {
        return cached;
    }
    let rendered = load_pdf(path).ok().and_then(|pdf| {
        let page = clamp_page(page, pdf.pages().len());
        let (_, (width_pt, _)) = render_page(&pdf, page, 0.1)?;
        let scale = (720.0 / width_pt.max(1.0)).clamp(0.4, 2.0);
        render_page(&pdf, page, scale)
    });
    let bytes = rendered.as_ref().map_or(64, |(image, _)| {
        crate::byte_cache::render_image_bytes(image)
    });
    EMBED_CACHE.with(|cache| cache.borrow_mut().insert(key, rendered.clone(), bytes));
    rendered
}

pub(crate) struct PdfViewerState {
    pub(crate) path: PathBuf,
    pdf: Option<Pdf>,
    pub(crate) page: usize,
    pub(crate) page_count: usize,
    pub(crate) zoom: Zoom,
    image: Option<Arc<gpui::RenderImage>>,
    page_pt: (f32, f32),
    thumbs: Vec<Option<Arc<gpui::RenderImage>>>,
    pub(crate) show_thumbs: bool,
    pub(crate) show_text: bool,
    texts: Option<Vec<String>>,
    pub(crate) error: Option<String>,
    pub(crate) notice: Option<String>,
    pub(crate) jump_field: gpui::Entity<TextField>,
    pub(crate) search_field: gpui::Entity<TextField>,
    pub(crate) search_query: String,
    pub(crate) search_hits: Vec<SearchHit>,
    pub(crate) searched: bool,
}

impl PdfViewerState {
    pub(crate) fn open(path: PathBuf, page: usize, cx: &mut Context<NotesApp>) -> Self {
        let jump_field = cx.new(|cx| TextField::new(cx).with_placeholder("Page"));
        let search_field = cx.new(|cx| TextField::new(cx).with_placeholder("Search in PDF…"));
        let mut state = Self {
            path,
            pdf: None,
            page: 0,
            page_count: 0,
            zoom: Zoom::FitWidth,
            image: None,
            page_pt: (595.0, 842.0),
            thumbs: Vec::new(),
            show_thumbs: true,
            show_text: false,
            texts: None,
            error: None,
            notice: None,
            jump_field,
            search_field,
            search_query: String::new(),
            search_hits: Vec::new(),
            searched: false,
        };
        match load_pdf(&state.path) {
            Ok(pdf) => {
                state.page_count = pdf.pages().len();
                state.page = clamp_page(page, state.page_count);
                state.pdf = Some(pdf);
                state.render_current();
                state.render_thumbs();
            }
            Err(error) => state.error = Some(error),
        }
        state
    }

    fn render_current(&mut self) {
        let Some(pdf) = &self.pdf else {
            return;
        };
        // Render ~1.6x the display width so text stays crisp.
        let display = self.zoom.display_width(self.page_pt.0);
        let scale = (display * 1.6 / self.page_pt.0.max(1.0)).clamp(0.4, 4.0);
        match render_page(pdf, self.page, scale) {
            Some((image, pt)) => {
                self.image = Some(image);
                self.page_pt = pt;
                self.error = None;
            }
            None => {
                self.image = None;
                self.error = Some(format!(
                    "Page {} could not be rendered. Open the file in the default app to read it.",
                    self.page + 1
                ));
            }
        }
    }

    fn render_thumbs(&mut self) {
        let Some(pdf) = &self.pdf else {
            return;
        };
        let count = self.page_count.min(MAX_THUMBS);
        self.thumbs = (0..count)
            .map(|page| render_page(pdf, page, 0.22).map(|(image, _)| image))
            .collect();
    }

    pub(crate) fn go_to(&mut self, page: usize) {
        let page = clamp_page(page, self.page_count);
        if page != self.page || self.image.is_none() {
            self.page = page;
            self.render_current();
        }
    }

    pub(crate) fn set_zoom(&mut self, zoom: Zoom) {
        if zoom != self.zoom {
            self.zoom = zoom;
            self.render_current();
        }
    }

    pub(crate) fn zoom_step(&mut self, up: bool) {
        let zoom = self.zoom.stepped(self.page_pt.0, up);
        self.set_zoom(zoom);
    }

    pub(crate) fn ensure_texts_public(&mut self) {
        // Warm the text cache; the slice itself is not needed here.
        let _ = self.ensure_texts();
    }

    fn ensure_texts(&mut self) -> &[String] {
        if self.texts.is_none() {
            self.texts = Some(page_texts(&self.path, self.page_count));
        }
        self.texts.as_deref().unwrap_or(&[])
    }

    pub(crate) fn run_search(&mut self, query: String) {
        self.search_query = query;
        self.searched = true;
        let hits = {
            let texts = self.ensure_texts().to_vec();
            search_pages(&texts, &self.search_query)
        };
        self.search_hits = hits;
        if let Some(first) = self.search_hits.first().map(|hit| hit.page) {
            self.go_to(first);
        }
    }

    pub(crate) fn current_page_text(&mut self) -> String {
        let page = self.page;
        self.ensure_texts().get(page).cloned().unwrap_or_default()
    }
}

/// The viewer pane: toolbar, thumbnail rail, page (or text layer),
/// search results. Rendered in place of the attachment preview
/// when the previewed file is a PDF.
pub(crate) fn render(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let Some(state) = app.pdf_viewer_state() else {
        return gpui::div().into_any_element();
    };
    let name = state
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("document.pdf")
        .to_string();
    let page = state.page;
    let page_count = state.page_count;
    let zoom = state.zoom;
    let display_w = zoom.display_width(state.page_pt.0);
    let display_h = if state.page_pt.0 > 0.0 {
        display_w * state.page_pt.1 / state.page_pt.0
    } else {
        display_w * 1.414
    };

    let icon_btn = |id: &'static str, icon: &'static [u8], active: bool| {
        shell::icon(theme, app.painter(), id, icon, active).id(id)
    };

    let toolbar = shell::bar()
        .h(px(44.0))
        .gap(px(4.0))
        .px(px(8.0))
        .child(
            icon_btn("pdf-viewer-back", glyph::ChevronLeft, false)
                .tooltip(|window, cx| Tooltip::text("Back to note", window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.close_attachment_preview(cx))),
        )
        .child(
            stack::column()
                .flex_1()
                .min_w_0()
                .child(
                    gpui::div()
                        .text_color(theme.text)
                        .text_size(crate::ui_tokens::TEXT_BODY)
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(name),
                )
                .child(
                    gpui::div()
                        .text_color(theme.text_muted)
                        .text_size(crate::ui_tokens::TEXT_LABEL)
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(format!(
                            "PDF · {} page{} · {}",
                            page_count,
                            if page_count == 1 { "" } else { "s" },
                            state.path.display()
                        )),
                ),
        )
        .child(
            icon_btn("pdf-viewer-prev", glyph::ChevronLeft, false)
                .tooltip(|window, cx| Tooltip::text("Previous page", window, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pdf_viewer_go(page.saturating_sub(1), cx)
                })),
        )
        .child(gpui::div().w(px(56.0)).child(state.jump_field.clone()))
        .child(
            theme
                .button("Go", ButtonStyle::Secondary, None)
                .id("pdf-viewer-jump")
                .on_click(cx.listener(|this, _, _, cx| this.pdf_viewer_jump(cx))),
        )
        .child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(format!("of {page_count}")),
        )
        .child(
            icon_btn("pdf-viewer-next", glyph::ChevronRight, false)
                .tooltip(|window, cx| Tooltip::text("Next page", window, cx))
                .on_click(cx.listener(move |this, _, _, cx| this.pdf_viewer_go(page + 1, cx))),
        )
        .child(
            icon_btn("pdf-viewer-zoom-out", glyph::Minus, false)
                .tooltip(|window, cx| Tooltip::text("Zoom out", window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.pdf_viewer_zoom_step(false, cx))),
        )
        .child(
            gpui::div()
                .id("pdf-viewer-zoom-label")
                .role(gpui::Role::Button)
                .aria_label("Fit width")
                .px(px(6.0))
                .py(px(4.0))
                .rounded(px(theme::corner::radius(6.0)))
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text)
                .cursor_pointer()
                .hover(|el| el.bg(theme.element_hover))
                .tooltip(|window, cx| Tooltip::text("Fit width", window, cx))
                .on_click(
                    cx.listener(|this, _, _, cx| this.pdf_viewer_set_zoom(Zoom::FitWidth, cx)),
                )
                .child(zoom.label()),
        )
        .child(
            icon_btn("pdf-viewer-zoom-in", glyph::Plus, false)
                .tooltip(|window, cx| Tooltip::text("Zoom in", window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.pdf_viewer_zoom_step(true, cx))),
        )
        .child(
            icon_btn("pdf-viewer-thumbs", glyph::LayoutGrid, state.show_thumbs)
                .tooltip(|window, cx| Tooltip::text("Page thumbnails", window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.pdf_viewer_toggle_thumbs(cx))),
        )
        .child(
            icon_btn("pdf-viewer-text", glyph::FileText, state.show_text)
                .tooltip(|window, cx| Tooltip::text("Text layer", window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.pdf_viewer_toggle_text(cx))),
        )
        .child(
            icon_btn("pdf-viewer-copy", glyph::Copy, false)
                .tooltip(|window, cx| Tooltip::text("Copy page text", window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.pdf_viewer_copy_page(cx))),
        )
        .child(
            theme
                .button("Open in default app", ButtonStyle::Secondary, None)
                .id("pdf-viewer-open-default")
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(path) = this.pdf_viewer_state().map(|s| s.path.clone()) {
                        this.open_path_in_default_app(&path, cx);
                    }
                })),
        );

    let search_bar = shell::bar()
        .h(px(36.0))
        .gap(px(6.0))
        .px(px(8.0))
        .child(gpui::div().w(px(260.0)).child(state.search_field.clone()))
        .child(
            theme
                .button("Search", ButtonStyle::Secondary, None)
                .id("pdf-viewer-search-run")
                .on_click(cx.listener(|this, _, _, cx| this.pdf_viewer_search(cx))),
        )
        .child(gpui::div().text_size(crate::ui_tokens::TEXT_SMALL).text_color(theme.text_muted).child(
            if state.searched {
                let total: usize = state.search_hits.iter().map(|hit| hit.count).sum();
                format!(
                    "{} match{} on {} page{} for “{}” (hits listed right; not highlighted on the page)",
                    total,
                    if total == 1 { "" } else { "es" },
                    state.search_hits.len(),
                    if state.search_hits.len() == 1 { "" } else { "s" },
                    state.search_query
                )
            } else if let Some(notice) = &state.notice {
                notice.clone()
            } else {
                format!("Page {} of {}", page + 1, page_count)
            },
        ));

    // Thumbnail rail.
    let mut rail = stack::column()
        .flex_none()
        .w(px(132.0))
        .gap(px(8.0))
        .p(px(10.0));
    if state.show_thumbs {
        for (index, thumb) in state.thumbs.iter().enumerate() {
            let active = index == page;
            let mut card = stack::column()
                .id(SharedString::from(format!("pdf-thumb-{index}")))
                .gap(px(3.0))
                .p(px(4.0))
                .rounded(px(theme::corner::radius(8.0)))
                .border_1()
                .border_color(if active { theme.accent } else { theme.border })
                .bg(if active {
                    theme.element_active
                } else {
                    theme.surface_card
                })
                .cursor_pointer()
                .role(gpui::Role::Button)
                .aria_label(format!("Page {}", index + 1))
                .aria_selected(active)
                .hover(|el| el.bg(theme.element_hover))
                .on_click(cx.listener(move |this, _, _, cx| this.pdf_viewer_go(index, cx)));
            if let Some(image) = thumb {
                card = card.child(
                    gpui::img(gpui::ImageSource::Render(image.clone()))
                        .w(px(104.0))
                        .rounded(px(theme::corner::radius(3.0)))
                        .border_1()
                        .border_color(theme.border_faint),
                );
            }
            card = card.child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .text_color(if active { theme.text } else { theme.text_muted })
                    .text_center()
                    .child(format!("{}", index + 1)),
            );
            rail = rail.child(card);
        }
        if page_count > state.thumbs.len() {
            rail = rail.child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .text_color(theme.text_faint)
                    .child(format!(
                        "Thumbnails for first {} of {page_count} pages",
                        state.thumbs.len()
                    )),
            );
        }
    }

    // Page / text / error body.
    let body: AnyElement = if let Some(error) = &state.error {
        let fallback = crate::pdf_text::extract(&state.path);
        stack::column()
            .flex_1()
            .min_h_0()
            .p(px(24.0))
            .gap(px(12.0))
            .child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_BODY)
                    .text_color(theme.danger)
                    .child(error.clone()),
            )
            .child(match fallback {
                Some(text) => scroll::pane("pdf-viewer-fallback-text", Axes::Vertical)
                    .flex_1()
                    .min_h_0()
                    .child(
                        gpui::div()
                            .max_w(px(760.0))
                            .text_color(theme.text)
                            .text_size(crate::ui_tokens::TEXT_BODY)
                            .child(text),
                    )
                    .into_any_element(),
                None => gpui::div()
                    .text_color(theme.text_muted)
                    .text_size(crate::ui_tokens::TEXT_BODY)
                    .child("No extractable text either — this may be a scanned or encrypted PDF.")
                    .into_any_element(),
            })
            .into_any_element()
    } else if state.show_text {
        let text = state
            .texts
            .as_ref()
            .and_then(|texts| texts.get(page))
            .cloned()
            .unwrap_or_default();
        scroll::pane("pdf-viewer-text-scroll", Axes::Vertical)
            .flex_1()
            .min_h_0()
            .child(
                gpui::div()
                    .max_w(px(820.0))
                    .mx_auto()
                    .p(px(24.0))
                    .rounded(px(theme::corner::radius(8.0)))
                    .bg(theme.surface_card)
                    .border_1()
                    .border_color(theme.border)
                    .text_color(theme.text)
                    .text_size(crate::ui_tokens::TEXT_BODY)
                    .child(if text.trim().is_empty() {
                        "This page has no text layer (scanned image?). Use Copy page text on a text page, or open in the default app.".to_string()
                    } else {
                        text
                    }),
            )
            .into_any_element()
    } else if let Some(image) = &state.image {
        scroll::pane("pdf-viewer-page-scroll", Axes::Both)
            .flex_1()
            .min_h_0()
            .child(
                gpui::div().flex().justify_center().p(px(20.0)).child(
                    gpui::img(gpui::ImageSource::Render(image.clone()))
                        .w(px(display_w))
                        .h(px(display_h))
                        .rounded(px(theme::corner::radius(4.0)))
                        .border_1()
                        .border_color(theme.border_strong),
                ),
            )
            .into_any_element()
    } else {
        stack::column()
            .flex_1()
            .items_center()
            .justify_center()
            .child(theme.empty_state(
                glyph::FileText,
                "Nothing to render",
                "This PDF has no pages the viewer can paint.",
            ))
            .into_any_element()
    };

    // Search results rail (only after a search).
    let mut results = stack::column().flex_none().w(px(0.0));
    if state.searched {
        let mut list = stack::column()
            .flex_none()
            .w(px(280.0))
            .gap(px(6.0))
            .p(px(10.0));
        list = list.child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child("Search results"),
        );
        if state.search_hits.is_empty() {
            list = list.child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(theme.text_muted)
                    .child("No matches in the text layer."),
            );
        }
        for hit in &state.search_hits {
            let target = hit.page;
            list = list.child(
                stack::column()
                    .id(SharedString::from(format!("pdf-hit-{}", hit.page)))
                    .gap(px(2.0))
                    .p(px(8.0))
                    .rounded(px(theme::corner::radius(8.0)))
                    .border_1()
                    .border_color(if hit.page == page {
                        theme.accent
                    } else {
                        theme.border
                    })
                    .bg(theme.surface_card)
                    .cursor_pointer()
                    .role(gpui::Role::Button)
                    .aria_label(format!("Page {} search result", hit.page + 1))
                    .hover(|el| el.bg(theme.element_hover))
                    .on_click(cx.listener(move |this, _, _, cx| this.pdf_viewer_go(target, cx)))
                    .child(
                        gpui::div()
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text)
                            .child(format!(
                                "Page {} · {} match{}",
                                hit.page + 1,
                                hit.count,
                                if hit.count == 1 { "" } else { "es" }
                            )),
                    )
                    .child(
                        gpui::div()
                            .text_size(crate::ui_tokens::TEXT_LABEL)
                            .text_color(theme.text_muted)
                            .child(hit.snippet.clone()),
                    ),
            );
        }
        results = list;
    }

    shell::page(theme)
        .child(toolbar)
        .child(search_bar)
        .child(
            stack::row()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .child(if state.show_thumbs {
                    scroll::pane("pdf-viewer-thumbs-scroll", Axes::Vertical)
                        .flex_none()
                        .h_full()
                        .child(rail)
                        .into_any_element()
                } else {
                    gpui::div().into_any_element()
                })
                .child(
                    gpui::div()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .child(body),
                )
                .child(if state.searched {
                    scroll::pane("pdf-viewer-results-scroll", Axes::Vertical)
                        .flex_none()
                        .h_full()
                        .child(results)
                        .into_any_element()
                } else {
                    gpui::div().into_any_element()
                }),
        )
        .into_any_element()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn sample_pdf() -> Vec<u8> {
        crate::pdf_export::export_markdown_to_pdf(
            "# Alpha\n\nHello searchable world.\n\n## Beta\n\nSecond searchable mention.\n",
            &crate::pdf_export::PdfExportOptions::default(),
        )
        .expect("export sample")
    }

    #[test]
    fn page_fragment_parses_obsidian_syntax() {
        assert_eq!(page_from_fragment(Some("page=3")), Some(2));
        assert_eq!(page_from_fragment(Some("page=1")), Some(0));
        assert_eq!(page_from_fragment(Some("page=0")), None);
        assert_eq!(page_from_fragment(Some("heading")), None);
        assert_eq!(page_from_fragment(None), None);
        assert_eq!(clamp_page(99, 4), 3);
        assert_eq!(clamp_page(2, 0), 0);
    }

    #[test]
    fn zoom_steps_and_fit_width() {
        assert_eq!(Zoom::FitWidth.display_width(595.0), FIT_WIDTH_PX);
        assert_eq!(Zoom::Scale(2.0).display_width(595.0), 1190.0);
        assert_eq!(Zoom::Scale(1.0).stepped(595.0, true), Zoom::Scale(1.25));
        assert_eq!(Zoom::Scale(1.0).stepped(595.0, false), Zoom::Scale(0.75));
        assert_eq!(Zoom::Scale(3.0).stepped(595.0, true), Zoom::Scale(3.0));
    }

    #[test]
    fn search_pages_counts_and_snippets() {
        let pages = vec![
            "Hello searchable world, searchable again".to_string(),
            "nothing here".to_string(),
            "Searchable at the start".to_string(),
        ];
        let hits = search_pages(&pages, "searchable");
        assert_eq!(hits.len(), 2);
        assert_eq!((hits[0].page, hits[0].count), (0, 2));
        assert_eq!((hits[1].page, hits[1].count), (2, 1));
        assert!(hits[0].snippet.to_lowercase().contains("searchable"));
        assert!(search_pages(&pages, "  ").is_empty());
        assert!(search_pages(&pages, "absent").is_empty());
    }

    #[test]
    fn hayro_renders_exported_pdf_page() {
        let bytes = sample_pdf();
        let pdf = Pdf::new(bytes).expect("parse");
        assert!(!pdf.pages().is_empty());
        let (image, pt) = render_page(&pdf, 0, 1.5).expect("render page");
        assert!(pt.0 > 100.0 && pt.1 > 100.0);
        assert!(image.size(0).width.0 > 100);
        assert!(render_page(&pdf, 999, 1.0).is_none());
    }

    #[test]
    fn page_texts_extracts_searchable_text() {
        let dir = std::env::temp_dir().join(format!("mv-pdfview-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join("sample.pdf");
        std::fs::write(&path, sample_pdf()).expect("write");
        let texts = page_texts(&path, 10);
        assert!(!texts.is_empty());
        let joined = texts.join("\n").to_lowercase();
        assert!(joined.contains("searchable"), "text layer: {joined}");
        let hits = search_pages(&texts, "searchable");
        assert!(!hits.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
