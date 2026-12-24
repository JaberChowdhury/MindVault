//! SVG pictures: local `.svg` embeds, inline `<svg>` HTML and
//! ` ```svg ` fences, rasterised crisp with resvg/usvg (the
//! mermaid pipeline) instead of gpui's 1x image loader.
//!
//! Sanitising: scripts, foreignObject and event handlers are
//! stripped textually, and usvg resolves no external references
//! (image hrefs only to embedded `data:`), so a vault SVG cannot
//! phone home or read local files through `<image href>`.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use gpui::{AnyElement, App, RenderImage, div, img, prelude::*, px};

/// Raster scale over the SVG's own units: crisp at document
/// zoom up to ~300% before any upscale shows.
const SCALE: f32 = 3.0;
/// Refuse absurd rasters (a 10000-unit viewBox at 3x).
const MAX_PIXELS: u64 = 16_000_000;
const CACHE_CAP: usize = 32;

#[derive(Default)]
struct Cache {
    images: HashMap<u64, Arc<RenderImage>>,
    order: Vec<u64>,
}

impl gpui::Global for Cache {}

fn hash(bytes: &[u8]) -> u64 {
    // FNV-1a; cache identity only.
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Strip active content from SVG source. usvg already ignores
/// scripts, but explicit stripping keeps the same bytes safe if
/// they are ever handed to a browser (HTML export inlines the
/// sanitised form too).
pub fn sanitize(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let lower = source.to_ascii_lowercase();
    let mut rest = source;
    let mut rest_lower = lower.as_str();
    loop {
        // Drop whole script / foreignObject elements.
        let cut = ["<script", "<foreignobject"]
            .iter()
            .filter_map(|tag| rest_lower.find(tag).map(|at| (at, *tag)))
            .min_by_key(|(at, _)| *at);
        let Some((at, tag)) = cut else { break };
        out.push_str(&rest[..at]);
        let close = format!("</{}>", &tag[1..]);
        match rest_lower[at..].find(&close) {
            Some(end) => {
                let skip = at + end + close.len();
                rest = &rest[skip..];
                rest_lower = &rest_lower[skip..];
            }
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    // Event-handler attributes and javascript: hrefs.
    let mut cleaned = String::with_capacity(out.len());
    let mut chars = out.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == ' ' || ch == '\t' || ch == '\n' {
            // Look ahead for on*= or href="javascript:
            let tail: String = chars
                .clone()
                .take(24)
                .collect::<String>()
                .to_ascii_lowercase();
            let is_handler = tail.starts_with("on")
                && tail[2..]
                    .chars()
                    .take_while(|c| c.is_ascii_alphabetic())
                    .count()
                    > 0
                && tail.contains('=');
            if is_handler {
                // Skip name, =, quoted value.
                for c in chars.by_ref() {
                    if c == '"' || c == '\'' {
                        for c in chars.by_ref() {
                            if c == '"' || c == '\'' {
                                break;
                            }
                        }
                        break;
                    }
                }
                continue;
            }
        }
        cleaned.push(ch);
    }
    cleaned
        .replace("javascript:", "blocked:")
        .replace("JavaScript:", "blocked:")
}

/// Parse + rasterise sanitised SVG text. `None` on any failure
/// (caller paints its broken-image fallback).
pub fn raster(source: &str, cx: &mut App) -> Option<Arc<RenderImage>> {
    let clean = sanitize(source);
    let key = hash(clean.as_bytes());
    if let Some(image) = cx.default_global::<Cache>().images.get(&key) {
        return Some(image.clone());
    }
    let fonts = ui::fonts::database();
    let font_resolver = {
        let db = fonts.fonts.clone();
        usvg::FontdbResolver::new(move || db)
    };
    // No external references: only embedded data: images resolve.
    let image_resolver = usvg::ImageHrefResolver {
        resolve_data: usvg::ImageHrefResolver::default_data_resolver(),
        // Never a file path or URL: no local reads, no network.
        resolve_string: Box::new(|_, _, _| None),
    };
    let resolvers = usvg::Resolvers {
        font: &font_resolver,
        image_href: image_resolver,
    };
    let tree =
        usvg::Tree::from_data(clean.as_bytes(), &usvg::Options::default(), &resolvers).ok()?;
    let size = tree.size().to_int_size().scale_by(SCALE)?;
    if u64::from(size.width()) * u64::from(size.height()) > MAX_PIXELS {
        return None;
    }
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size.width(), size.height())?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(SCALE, SCALE),
        &mut pixmap.as_mut(),
    );
    let mut pixels = pixmap.take();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        gpui::swap_rgba_pa_to_bgra(pixel);
    }
    let buffer = image::RgbaImage::from_raw(size.width(), size.height(), pixels)?;
    let image = Arc::new(RenderImage::new([image::Frame::new(buffer)]));
    let cache = cx.default_global::<Cache>();
    cache.images.insert(key, image.clone());
    cache.order.push(key);
    while cache.order.len() > CACHE_CAP {
        let old = cache.order.remove(0);
        cache.images.remove(&old);
    }
    Some(image)
}

/// An SVG picture element at its natural size (held in the
/// column), or `None` when it does not parse.
pub fn element(source: &str, width: Option<u32>, cx: &mut App) -> Option<AnyElement> {
    let image = raster(source, cx)?;
    let natural = image.size(0).width.0 as f32 / SCALE;
    let shown = width.map_or(natural, |width| width as f32);
    Some(
        div()
            .self_start()
            .max_w_full()
            .child(
                img(gpui::ImageSource::Render(image))
                    .w(px(shown))
                    .max_w_full(),
            )
            .into_any_element(),
    )
}

/// A local `.svg` file embed (`![x](a.svg)`, `![[a.svg]]` once
/// resolved to a path). Remote SVGs keep gpui's loader, which
/// fetches and rasterises them itself.
pub fn local_element(
    url: &str,
    base: Option<&Path>,
    width: Option<u32>,
    cx: &mut App,
) -> Option<AnyElement> {
    if url.contains("://") || !is_svg(url) {
        return None;
    }
    let path = match base {
        Some(base) => base.join(url),
        None => std::path::PathBuf::from(url),
    };
    let source = std::fs::read_to_string(path).ok()?;
    element(&source, width, cx)
}

pub fn is_svg(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    path.to_ascii_lowercase().ends_with(".svg")
}

/// Inline `<svg>…</svg>` in raw HTML, if the block is one.
pub fn inline_element(raw: &str, cx: &mut App) -> Option<AnyElement> {
    let trimmed = raw.trim();
    if !trimmed.to_ascii_lowercase().starts_with("<svg") {
        return None;
    }
    element(trimmed, None, cx)
}

#[cfg(test)]
mod tests {
    use super::{is_svg, sanitize};

    #[test]
    fn sanitize_strips_active_content() {
        let dirty = r#"<svg onload="alert(1)"><script>alert(2)</script><rect onclick='x()'/><a href="javascript:alert(3)"><circle r="4"/></a><foreignObject><div>hi</div></foreignObject></svg>"#;
        let clean = sanitize(dirty);
        assert!(!clean.contains("script"), "{clean}");
        assert!(!clean.contains("onload"), "{clean}");
        assert!(!clean.contains("onclick"), "{clean}");
        assert!(!clean.contains("javascript:"), "{clean}");
        assert!(!clean.contains("foreignObject"), "{clean}");
        assert!(clean.contains("<circle"), "{clean}");
    }

    #[test]
    fn svg_detection() {
        assert!(is_svg("a/b.svg"));
        assert!(is_svg("a.SVG?v=2"));
        assert!(!is_svg("a.png"));
        assert!(!is_svg("svg"));
    }
}
