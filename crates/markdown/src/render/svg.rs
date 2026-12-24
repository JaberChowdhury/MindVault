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
use std::sync::{Arc, Mutex};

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

/// The font database with generic families (`sans-serif`,
/// `serif`, `monospace`) pointed at faces that actually exist,
/// plus the resolved sans family. `load_system_fonts` leaves
/// the generics unset (fontdb defaults like "Times New Roman"
/// may not exist), so SVG text with no `font-family` — or
/// `font-family="sans-serif"` — silently painted nothing.
/// Cached by the ui database generation.
fn prepared_fonts() -> (Arc<usvg::fontdb::Database>, String) {
    static PREPARED: Mutex<Option<(u64, Arc<usvg::fontdb::Database>, String)>> = Mutex::new(None);
    let base = ui::fonts::database();
    let mut held = PREPARED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((generation, db, sans)) = &*held
        && *generation == base.generation
    {
        return (db.clone(), sans.clone());
    }
    let mut db = (*base.fonts).clone();
    let pick = |db: &usvg::fontdb::Database, candidates: &[&str]| -> Option<String> {
        candidates
            .iter()
            .find(|name| {
                db.faces()
                    .any(|face| face.families.iter().any(|(family, _)| family == *name))
            })
            .map(|name| (*name).to_string())
            .or_else(|| {
                db.faces()
                    .next()
                    .and_then(|face| face.families.first().map(|(family, _)| family.clone()))
            })
    };
    let sans = pick(
        &db,
        &[
            "Inter",
            "Helvetica Neue",
            "Segoe UI",
            "Roboto",
            "Ubuntu",
            "Cantarell",
            "Noto Sans",
            "DejaVu Sans",
            "Liberation Sans",
            "Arial",
        ],
    )
    .unwrap_or_else(|| "sans-serif".to_string());
    if let Some(serif) = pick(
        &db,
        &["Georgia", "Noto Serif", "DejaVu Serif", "Liberation Serif"],
    ) {
        db.set_serif_family(serif);
    }
    if let Some(mono) = pick(
        &db,
        &[
            "JetBrains Mono",
            "SF Mono",
            "Consolas",
            "Ubuntu Mono",
            "DejaVu Sans Mono",
            "Liberation Mono",
            "Noto Sans Mono",
        ],
    ) {
        db.set_monospace_family(mono);
    }
    db.set_sans_serif_family(sans.clone());
    db.set_cursive_family(sans.clone());
    db.set_fantasy_family(sans.clone());
    let db = Arc::new(db);
    *held = Some((base.generation, db.clone(), sans.clone()));
    (db, sans)
}


/// Rasterise to a pixmap with a fully transparent backing —
/// no white/opaque plate is ever painted under an SVG, so the
/// theme (or glass) shows through wherever the SVG paints
/// nothing, and `fill-opacity` blends with it.
fn raster_pixmap(clean: &str) -> Option<(resvg::tiny_skia::Pixmap, u32, u32)> {
    let (fonts, sans) = prepared_fonts();
    let font_resolver = {
        let db = fonts.clone();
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
    let options = usvg::Options {
        font_family: sans,
        ..usvg::Options::default()
    };
    let tree = usvg::Tree::from_data(clean.as_bytes(), &options, &resolvers).ok()?;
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
    Some((pixmap, size.width(), size.height()))
}

/// Parse + rasterise sanitised SVG text. `None` on any failure
/// (caller paints its broken-image fallback).
pub fn raster(source: &str, cx: &mut App) -> Option<Arc<RenderImage>> {
    let clean = sanitize(source);
    let key = hash(clean.as_bytes());
    if let Some(image) = cx.default_global::<Cache>().images.get(&key) {
        return Some(image.clone());
    }
    let (pixmap, width, height) = raster_pixmap(&clean)?;
    let mut pixels = pixmap.take();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        gpui::swap_rgba_pa_to_bgra(pixel);
    }
    let buffer = image::RgbaImage::from_raw(width, height, pixels)?;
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
    use super::{is_svg, prepared_fonts, raster_pixmap, sanitize};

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

    #[test]
    fn generic_family_text_resolves_to_a_real_face() {
        // The blue/red seed bug: text with font-family="sans-serif"
        // (or none) painted nothing because the generics were unset.
        let (db, sans) = prepared_fonts();
        assert!(
            db.faces()
                .any(|face| face.families.iter().any(|(family, _)| family == &sans)),
            "resolved sans {sans:?} must be a loaded face"
        );
        assert_eq!(db.family_name(&usvg::fontdb::Family::SansSerif), sans);
        let source = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="60" font-family="sans-serif"><rect width="200" height="60" fill="#000"/><text x="10" y="38" font-size="24" fill="#fff">Renderer</text></svg>"##;
        let font_resolver = {
            let db = db.clone();
            usvg::FontdbResolver::new(move || db)
        };
        let resolvers = usvg::Resolvers {
            font: &font_resolver,
            image_href: usvg::ImageHrefResolver {
                resolve_data: usvg::ImageHrefResolver::default_data_resolver(),
                resolve_string: Box::new(|_, _, _| None),
            },
        };
        let options = usvg::Options {
            font_family: sans,
            ..usvg::Options::default()
        };
        let tree =
            usvg::Tree::from_data(source.as_bytes(), &options, &resolvers).expect("diagram parses");
        let mut pixmap = resvg::tiny_skia::Pixmap::new(200, 60).expect("pixmap");
        resvg::render(
            &tree,
            resvg::tiny_skia::Transform::identity(),
            &mut pixmap.as_mut(),
        );
        let bright = pixmap
            .pixels()
            .iter()
            .filter(|pixel| pixel.red() > 200 && pixel.green() > 200)
            .count();
        assert!(
            bright > 100,
            "label text must paint, got {bright} bright px"
        );
    }
    #[test]
    fn transparent_svg_has_no_backing_plate() {
        // No background rect: corners stay alpha 0 (theme shows
        // through), a fill-opacity rect blends (~50% alpha), an
        // opaque shape is alpha 255. No white plate anywhere.
        let source = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><rect x="10" y="10" width="40" height="40" fill="#2563eb" fill-opacity="0.5"/><circle cx="75" cy="75" r="15" fill="#059669"/></svg>"##;
        let (pixmap, width, _) = raster_pixmap(&sanitize(source)).expect("rasterises");
        let alpha = |x: u32, y: u32| pixmap.pixels()[(y * width + x) as usize].alpha();
        assert_eq!(alpha(6, 6), 0, "corner must be transparent");
        assert_eq!(alpha(291, 6), 0, "corner must be transparent");
        let semi = alpha(90, 90); // 3x raster
        assert!((100..=155).contains(&semi), "fill-opacity .5 alpha ~127, got {semi}");
        assert_eq!(alpha(225, 225), 255, "opaque shape alpha");
    }
}
