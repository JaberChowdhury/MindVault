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

// ---- theme adaptation -------------------------------------------------
//
// A transparent SVG authored for a light page (black strokes and
// labels, saturated rails) is unreadable on a dark theme, and the
// mirror image (white linework) vanishes on light. Adaptation
// rewrites only *monochrome* paint tokens in the source — near-
// black/grey becomes theme-ink shades on dark, near-white/pale
// grey becomes ink shades on light — preserving the lightness
// hierarchy, every alpha, and every saturated colour exactly
// (blue/orange/green/red rails stay put). Embedded raster images
// are never touched (source rewrite, not pixel surgery), and
// gradient stops remap individually so a grey ramp stays a ramp.
//
// Guards, from the parsed tree:
// * An explicit full-canvas background rect makes the art
//   self-contained: nothing remaps (its ink already contrasts
//   its own plate); only `currentColor`/default fill resolve to
//   a colour contrasting that plate.
// * Large saturated fills (coloured boxes) protect *text* paint:
//   white labels on blue boxes stay white in light themes, black
//   labels on yellow stay black in dark. Strokes/shape fills
//   still adapt. Tradeoff: bare text beside coloured boxes in
//   such a diagram keeps its authored colour.
// * Mask/clip/filter subtrees never remap (luminance semantics).

/// What the current theme needs monochrome SVG paint to become.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Adapt {
    /// Theme background is darker than its ink.
    pub dark: bool,
    /// Theme ink as RGB 0..=1 (hue donor for remapped greys).
    pub ink: [f32; 3],
}

impl Adapt {
    fn from_theme(cx: &App) -> Self {
        let theme = theme::Theme::of(cx);
        let ink = theme::hsl_to_rgb(theme.text.h, theme.text.s, theme.text.l);
        let bg = theme::hsl_to_rgb(theme.bg.h, theme.bg.s, theme.bg.l);
        let lum = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        Self {
            dark: lum(bg) < lum(ink),
            ink,
        }
    }

    fn ink_hex(&self) -> String {
        hex(self.ink, 1.0)
    }
}

fn hex(rgb: [f32; 3], alpha: f32) -> String {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    if alpha >= 0.999 {
        format!(
            "#{:02x}{:02x}{:02x}",
            byte(rgb[0]),
            byte(rgb[1]),
            byte(rgb[2])
        )
    } else {
        format!(
            "rgba({},{},{},{:.3})",
            byte(rgb[0]),
            byte(rgb[1]),
            byte(rgb[2]),
            alpha.clamp(0.0, 1.0)
        )
    }
}

/// (h, s, l) with h in turns, s/l 0..=1.
fn rgb_to_hsl(rgb: [f32; 3]) -> (f32, f32, f32) {
    let max = rgb[0].max(rgb[1]).max(rgb[2]);
    let min = rgb[0].min(rgb[1]).min(rgb[2]);
    let l = (max + min) / 2.0;
    if (max - min).abs() < f32::EPSILON {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let h = if max == rgb[0] {
        ((rgb[1] - rgb[2]) / d).rem_euclid(6.0)
    } else if max == rgb[1] {
        (rgb[2] - rgb[0]) / d + 2.0
    } else {
        (rgb[0] - rgb[1]) / d + 4.0
    };
    (h / 6.0, s, l)
}

fn is_monochrome(rgb: [f32; 3]) -> bool {
    let spread = rgb[0].max(rgb[1]).max(rgb[2]) - rgb[0].min(rgb[1]).min(rgb[2]);
    spread <= 0.08 || rgb_to_hsl(rgb).1 <= 0.15
}

/// Remap one parsed colour, or `None` to keep it verbatim.
fn remap_color(rgb: [f32; 3], alpha: f32, adapt: &Adapt) -> Option<String> {
    if !is_monochrome(rgb) {
        return None;
    }
    let (_, _, l) = rgb_to_hsl(rgb);
    let (ink_h, ink_s, _) = rgb_to_hsl(adapt.ink);
    let new_l = if adapt.dark {
        if l > 0.48 {
            return None;
        }
        // Black -> ink-bright, mid grey -> mid-light: hierarchy kept.
        0.94 - l * 0.85
    } else {
        if l < 0.72 {
            return None;
        }
        // White -> ink-dark, pale grey -> dark grey.
        0.10 + (1.0 - l) * 0.55
    };
    let out = theme::hsl_to_rgb(ink_h, ink_s.min(0.25), new_l);
    Some(hex(out, alpha))
}

fn named_color(name: &str) -> Option<[f32; 3]> {
    let rgb = match name {
        "black" => (0, 0, 0),
        "white" => (255, 255, 255),
        "silver" => (192, 192, 192),
        "gray" | "grey" => (128, 128, 128),
        "darkgray" | "darkgrey" => (169, 169, 169),
        "dimgray" | "dimgrey" => (105, 105, 105),
        "lightgray" | "lightgrey" => (211, 211, 211),
        "slategray" | "slategrey" => (112, 128, 144),
        "darkslategray" | "darkslategrey" => (47, 79, 79),
        "gainsboro" => (220, 220, 220),
        "whitesmoke" => (245, 245, 245),
        "snow" => (255, 250, 250),
        "ivory" => (255, 255, 240),
        "red" => (255, 0, 0),
        "green" => (0, 128, 0),
        "blue" => (0, 0, 255),
        "yellow" => (255, 255, 0),
        "orange" => (255, 165, 0),
        "purple" => (128, 0, 128),
        "pink" => (255, 192, 203),
        "brown" => (165, 42, 42),
        "cyan" | "aqua" => (0, 255, 255),
        "magenta" | "fuchsia" => (255, 0, 255),
        "lime" => (0, 255, 0),
        "navy" => (0, 0, 128),
        "teal" => (0, 128, 128),
        "maroon" => (128, 0, 0),
        "olive" => (128, 128, 0),
        _ => return None,
    };
    Some([
        rgb.0 as f32 / 255.0,
        rgb.1 as f32 / 255.0,
        rgb.2 as f32 / 255.0,
    ])
}

/// Parse a CSS colour token to (rgb, alpha).
fn parse_color(token: &str) -> Option<([f32; 3], f32)> {
    let token = token.trim().trim_end_matches("!important").trim();
    if let Some(hexpart) = token.strip_prefix('#') {
        let digits: Vec<u8> = hexpart
            .chars()
            .map(|c| c.to_digit(16).map(|d| d as u8))
            .collect::<Option<_>>()?;
        let pair = |i: usize| (digits[i] * 16 + digits[i + 1]) as f32 / 255.0;
        return match digits.len() {
            3 => Some((
                [
                    digits[0] as f32 / 15.0,
                    digits[1] as f32 / 15.0,
                    digits[2] as f32 / 15.0,
                ],
                1.0,
            )),
            4 => Some((
                [
                    digits[0] as f32 / 15.0,
                    digits[1] as f32 / 15.0,
                    digits[2] as f32 / 15.0,
                ],
                digits[3] as f32 / 15.0,
            )),
            6 => Some(([pair(0), pair(2), pair(4)], 1.0)),
            8 => Some(([pair(0), pair(2), pair(4)], pair(6))),
            _ => None,
        };
    }
    let lower = token.to_ascii_lowercase();
    for (func, hsl) in [("rgb", false), ("hsl", true)] {
        if let Some(inner) = lower
            .strip_prefix(func)
            .and_then(|rest| rest.strip_prefix('a').unwrap_or(rest).strip_prefix('('))
            .and_then(|rest| rest.strip_suffix(')'))
        {
            let parts: Vec<&str> = inner
                .split([' ', ',', '/'])
                .filter(|p| !p.is_empty())
                .collect();
            if parts.len() < 3 {
                return None;
            }
            let num = |p: &str| -> Option<f32> {
                if let Some(pct) = p.strip_suffix('%') {
                    pct.parse::<f32>().ok().map(|v| v / 100.0)
                } else {
                    p.parse::<f32>().ok()
                }
            };
            let alpha = parts.get(3).and_then(|p| num(p)).unwrap_or(1.0);
            if hsl {
                let h = parts[0].trim_end_matches("deg").parse::<f32>().ok()? / 360.0;
                let s = num(parts[1])?;
                let l = num(parts[2])?;
                return Some((theme::hsl_to_rgb(h.rem_euclid(1.0), s, l), alpha));
            }
            let chan = |p: &str| -> Option<f32> {
                if p.ends_with('%') {
                    num(p)
                } else {
                    p.parse::<f32>().ok().map(|v| v / 255.0)
                }
            };
            return Some(([chan(parts[0])?, chan(parts[1])?, chan(parts[2])?], alpha));
        }
    }
    named_color(&lower).map(|rgb| (rgb, 1.0))
}

/// Composition facts the guards need, from the parsed tree.
#[derive(Default)]
struct Analysis {
    /// Average colour of an explicit full-canvas background fill.
    background: Option<[f32; 3]>,
    /// Fraction of canvas covered by saturated fills.
    saturated_fill: f32,
}

fn paint_color(paint: &usvg::Paint) -> Option<[f32; 3]> {
    match paint {
        usvg::Paint::Color(c) => Some([
            c.red as f32 / 255.0,
            c.green as f32 / 255.0,
            c.blue as f32 / 255.0,
        ]),
        usvg::Paint::LinearGradient(g) => average_stops(g.stops()),
        usvg::Paint::RadialGradient(g) => average_stops(g.stops()),
        usvg::Paint::Pattern(_) => None,
    }
}

fn average_stops(stops: &[usvg::Stop]) -> Option<[f32; 3]> {
    if stops.is_empty() {
        return None;
    }
    let mut sum = [0.0f32; 3];
    for stop in stops {
        let c = stop.color();
        sum[0] += c.red as f32 / 255.0;
        sum[1] += c.green as f32 / 255.0;
        sum[2] += c.blue as f32 / 255.0;
    }
    let n = stops.len() as f32;
    Some([sum[0] / n, sum[1] / n, sum[2] / n])
}

fn analyse(group: &usvg::Group, canvas: (f32, f32), out: &mut Analysis) {
    for node in group.children() {
        match node {
            usvg::Node::Group(child) => analyse(child, canvas, out),
            usvg::Node::Path(path) => {
                let Some(fill) = path.fill() else { continue };
                let Some(bbox) = path.abs_bounding_box() else {
                    continue;
                };
                let frac = (bbox.width() * bbox.height()) / (canvas.0 * canvas.1);
                if out.background.is_none()
                    && bbox.width() >= canvas.0 * 0.95
                    && bbox.height() >= canvas.1 * 0.95
                    && fill.opacity().get() > 0.9
                {
                    out.background = paint_color(fill.paint());
                }
                if let Some(rgb) = paint_color(fill.paint())
                    && !is_monochrome(rgb)
                {
                    out.saturated_fill = (out.saturated_fill + frac).min(1.0);
                }
            }
            usvg::Node::Image(_) | usvg::Node::Text(_) => {}
        }
    }
}

const PAINT_ATTRS: [&str; 6] = [
    "fill",
    "stroke",
    "stop-color",
    "color",
    "flood-color",
    "lighting-color",
];

/// Rewrite paint tokens in one declaration value (`fill: …` body or
/// a presentation attribute value).
fn adapt_value(value: &str, adapt: &Adapt, protect_text: bool) -> String {
    let trimmed = value.trim();
    if trimmed.eq_ignore_ascii_case("currentcolor") {
        return adapt.ink_hex();
    }
    if protect_text {
        return value.to_string();
    }
    match parse_color(trimmed) {
        Some((rgb, alpha)) => remap_color(rgb, alpha, adapt).unwrap_or_else(|| value.to_string()),
        None => value.to_string(),
    }
}

/// Rewrite `prop: value;` declarations in a style body.
fn adapt_declarations(body: &str, adapt: &Adapt, protect_text: bool) -> String {
    body.split(';')
        .map(|decl| {
            let Some((prop, value)) = decl.split_once(':') else {
                return decl.to_string();
            };
            if PAINT_ATTRS.contains(&prop.trim().to_ascii_lowercase().as_str()) {
                format!("{prop}:{}", adapt_value(value, adapt, protect_text))
            } else {
                decl.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(";")
}

/// Rewrite a `<style>` body: declarations only, selectors untouched.
fn adapt_style_sheet(body: &str, adapt: &Adapt, protect_text: bool) -> String {
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}') else {
            break;
        };
        out.push_str(&rest[..=open]);
        out.push_str(&adapt_declarations(
            &rest[open + 1..open + close],
            adapt,
            protect_text,
        ));
        rest = &rest[open + close..];
    }
    out.push_str(rest);
    out
}

/// Theme-adapt sanitised SVG source. Pure given the analysis.
fn adapt_source(source: &str, adapt: &Adapt, analysis: &Analysis) -> String {
    // A background declared on the root (`style="background:#111"`,
    // `bgcolor=`) is an explicit plate just like a full-canvas rect.
    let mut style_bg = None;
    let root_bg = analysis.background.or_else(|| {
        let lower = source.to_ascii_lowercase();
        let at = lower.find("<svg")?;
        let tag = &source[at..source[at..].find('>')? + at];
        for key in [
            "background-color:",
            "background:",
            "bgcolor=\"",
            "bgcolor='",
        ] {
            if let Some(pos) = tag.to_ascii_lowercase().find(key) {
                let value = tag[pos + key.len()..]
                    .trim_start()
                    .split([';', '"', '\'', ' '])
                    .next()
                    .unwrap_or("");
                if let Some((rgb, alpha)) = parse_color(value)
                    && alpha > 0.9
                {
                    style_bg = Some(rgb);
                    return Some(rgb);
                }
            }
        }
        None
    });
    let analysis = &Analysis {
        background: root_bg,
        saturated_fill: analysis.saturated_fill,
    };
    // Self-contained art: only currentColor/default resolve, to a
    // colour contrasting its own background plate.
    let (effective, remap) = match analysis.background {
        Some(bg) => {
            let lum = 0.2126 * bg[0] + 0.7152 * bg[1] + 0.0722 * bg[2];
            let ink = if lum > 0.5 {
                [0.05, 0.05, 0.05]
            } else {
                [0.95, 0.95, 0.95]
            };
            (
                Adapt {
                    dark: lum <= 0.5,
                    ink,
                },
                false,
            )
        }
        None => (*adapt, true),
    };
    let protect_text = analysis.saturated_fill > 0.05;
    let mut out = String::with_capacity(source.len() + 64);
    let mut rest = source;
    let mut skip_depth = 0usize;
    let mut root_seen = false;
    while let Some(lt) = rest.find('<') {
        out.push_str(&rest[..lt]);
        rest = &rest[lt..];
        // Comments / declarations / processing instructions verbatim.
        if rest.starts_with("<!--") || rest.starts_with("<!") || rest.starts_with("<?") {
            let end = rest.find('>').map_or(rest.len(), |i| i + 1);
            out.push_str(&rest[..end]);
            rest = &rest[end..];
            continue;
        }
        let Some(gt) = rest.find('>') else {
            break;
        };
        let tag = &rest[..=gt];
        let inner = tag[1..tag.len() - 1].trim();
        let closing = inner.starts_with('/');
        let name: String = inner
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == ':')
            .collect::<String>()
            .to_ascii_lowercase();
        let self_closing = inner.ends_with('/');
        if ["mask", "clippath", "filter"].contains(&name.as_str()) {
            if closing {
                skip_depth = skip_depth.saturating_sub(1);
            } else if !self_closing {
                skip_depth += 1;
            }
            out.push_str(tag);
            rest = &rest[gt + 1..];
            continue;
        }
        if skip_depth > 0 || closing {
            out.push_str(tag);
            rest = &rest[gt + 1..];
            continue;
        }
        if name == "style" && !self_closing {
            out.push_str(tag);
            rest = &rest[gt + 1..];
            if let Some(end) = rest.to_ascii_lowercase().find("</style") {
                if remap {
                    out.push_str(&adapt_style_sheet(&rest[..end], &effective, protect_text));
                } else {
                    out.push_str(&rest[..end]);
                }
                rest = &rest[end..];
            }
            continue;
        }
        // Rewrite paint attributes in this tag.
        let is_text = name == "text" || name == "tspan" || name == "textpath";
        let protect = protect_text && is_text;
        let mut rewritten = String::with_capacity(tag.len() + 48);
        let mut cursor = tag;
        // Tag name verbatim.
        let name_end = cursor
            .find(|c: char| c.is_whitespace() || c == '/' || c == '>')
            .unwrap_or(cursor.len());
        rewritten.push_str(&cursor[..name_end]);
        cursor = &cursor[name_end..];
        let mut has_fill = false;
        let mut has_color = false;
        while let Some(eq) = cursor.find('=') {
            let attr = cursor[..eq]
                .rsplit(|c: char| c.is_whitespace())
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            let after_eq = &cursor[eq + 1..];
            let quote_at = after_eq.find(['"', '\'']);
            let Some(quote_at) = quote_at else { break };
            let quote = after_eq.as_bytes()[quote_at] as char;
            let value_start = eq + 1 + quote_at + 1;
            let Some(value_len) = cursor[value_start..].find(quote) else {
                break;
            };
            let value = &cursor[value_start..value_start + value_len];
            has_fill |= attr == "fill";
            has_color |= attr == "color";
            rewritten.push_str(&cursor[..value_start]);
            if attr == "style" {
                rewritten.push_str(&adapt_declarations(value, &effective, protect || !remap));
            } else if PAINT_ATTRS.contains(&attr.as_str()) {
                // currentColor always resolves; explicit colours
                // remap only when the art is not self-contained.
                let is_current = value.trim().eq_ignore_ascii_case("currentcolor");
                if is_current || remap {
                    rewritten.push_str(&adapt_value(value, &effective, protect));
                } else {
                    rewritten.push_str(value);
                }
            } else {
                rewritten.push_str(value);
            }
            cursor = &cursor[value_start + value_len..];
        }
        // Root: default fill is black and default colour inherits
        // black — point both at ink so unpainted text/linework
        // follows the theme. Skipped when coloured boxes likely
        // carry default-black labels (protect_text).
        if name == "svg" && !root_seen {
            root_seen = true;
            {
                let inject = if protect_text {
                    String::new()
                } else {
                    format!(
                        "{}{}",
                        if has_fill {
                            String::new()
                        } else {
                            format!(" fill=\"{}\"", effective.ink_hex())
                        },
                        if has_color {
                            String::new()
                        } else {
                            format!(" color=\"{}\"", effective.ink_hex())
                        }
                    )
                };
                if let Some(stripped) = cursor.strip_suffix("/>") {
                    rewritten.push_str(stripped);
                    rewritten.push_str(&inject);
                    rewritten.push_str("/>");
                    out.push_str(&rewritten);
                    if let Some(bg) = style_bg {
                        out.push_str(&format!(
                            "<rect width=\"100%\" height=\"100%\" fill=\"{}\"/>",
                            hex(bg, 1.0)
                        ));
                    }
                    rest = &rest[gt + 1..];
                    continue;
                } else if let Some(stripped) = cursor.strip_suffix('>') {
                    rewritten.push_str(stripped);
                    rewritten.push_str(&inject);
                    rewritten.push('>');
                    out.push_str(&rewritten);
                    if let Some(bg) = style_bg {
                        out.push_str(&format!(
                            "<rect width=\"100%\" height=\"100%\" fill=\"{}\"/>",
                            hex(bg, 1.0)
                        ));
                    }
                    rest = &rest[gt + 1..];
                    continue;
                }
            }
        }
        rewritten.push_str(cursor);
        out.push_str(&rewritten);
        rest = &rest[gt + 1..];
    }
    out.push_str(rest);
    out
}

/// Adapt SVG source for a light paper page (PDF export): white
/// linework becomes ink, explicit backgrounds stay self-contained.
pub fn adapt_light(source: &str) -> String {
    let clean = sanitize(source);
    let adapt = Adapt {
        dark: false,
        ink: [0.05, 0.05, 0.05],
    };
    // Analysis needs a parse; without one, still adapt with the
    // root-background guard inside adapt_source.
    let (fonts, sans) = prepared_fonts();
    let font_resolver = {
        let db = fonts.clone();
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
    let mut analysis = Analysis::default();
    if let Ok(tree) = usvg::Tree::from_data(clean.as_bytes(), &options, &resolvers) {
        let size = tree.size();
        analyse(tree.root(), (size.width(), size.height()), &mut analysis);
    }
    adapt_source(&clean, &adapt, &analysis)
}

/// Rasterise to a pixmap with a fully transparent backing —
/// no white/opaque plate is ever painted under an SVG, so the
/// theme (or glass) shows through wherever the SVG paints
/// nothing, and `fill-opacity` blends with it.
fn raster_pixmap(
    clean: &str,
    adapt: Option<&Adapt>,
) -> Option<(resvg::tiny_skia::Pixmap, u32, u32)> {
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
    // Theme-adapt monochrome paint, then reparse the rewritten
    // source (usvg trees are immutable). Guards come from this
    // first parse: explicit background, saturated-fill coverage.
    let tree = match adapt {
        Some(adapt) => {
            let size = tree.size();
            let mut analysis = Analysis::default();
            analyse(tree.root(), (size.width(), size.height()), &mut analysis);
            let adapted = adapt_source(clean, adapt, &analysis);
            if adapted == clean {
                tree
            } else {
                usvg::Tree::from_data(adapted.as_bytes(), &options, &resolvers).unwrap_or(tree)
            }
        }
        None => tree,
    };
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
    let adapt = Adapt::from_theme(cx);
    let mut key_bytes = clean.clone().into_bytes();
    key_bytes.push(u8::from(adapt.dark));
    for channel in adapt.ink {
        key_bytes.extend_from_slice(&channel.to_bits().to_le_bytes());
    }
    let key = hash(&key_bytes);
    if let Some(image) = cx.default_global::<Cache>().images.get(&key) {
        return Some(image.clone());
    }
    let (pixmap, width, height) = raster_pixmap(&clean, Some(&adapt))?;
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
        let (pixmap, width, _) = raster_pixmap(&sanitize(source), None).expect("rasterises");
        let alpha = |x: u32, y: u32| pixmap.pixels()[(y * width + x) as usize].alpha();
        assert_eq!(alpha(6, 6), 0, "corner must be transparent");
        assert_eq!(alpha(291, 6), 0, "corner must be transparent");
        let semi = alpha(90, 90); // 3x raster
        assert!(
            (100..=155).contains(&semi),
            "fill-opacity .5 alpha ~127, got {semi}"
        );
        assert_eq!(alpha(225, 225), 255, "opaque shape alpha");
    }
    const DARK: super::Adapt = super::Adapt {
        dark: true,
        ink: [0.95, 0.95, 0.95],
    };
    const LIGHT: super::Adapt = super::Adapt {
        dark: false,
        ink: [0.05, 0.05, 0.05],
    };

    fn pixel(source: &str, adapt: &super::Adapt, x: u32, y: u32) -> (u8, u8, u8, u8) {
        let (pixmap, width, _) = raster_pixmap(&sanitize(source), Some(adapt)).expect("rasterises");
        let p = pixmap.pixels()[(y * width + x) as usize];
        (p.red(), p.green(), p.blue(), p.alpha())
    }

    #[test]
    fn stick_diagram_adapts_both_themes_saturated_kept() {
        // MD's stick diagram shape: black labels/linework, blue /
        // orange / green / red rails, transparent background.
        let source = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><line x1="10" y1="20" x2="190" y2="20" stroke="#2563eb" stroke-width="4"/><line x1="10" y1="50" x2="190" y2="50" stroke="#000000" stroke-width="4"/><line x1="10" y1="80" x2="190" y2="80" stroke="#dc2626" stroke-width="4"/><text x="10" y="45" font-size="14" fill="black">VDD</text></svg>"##;
        // Dark: black line (y=50 -> 150 at 3x) becomes bright,
        // blue and red rails unchanged.
        let (r, g, b, _) = pixel(source, &DARK, 300, 150);
        assert!(r > 200 && g > 200 && b > 200, "dark ink {r},{g},{b}");
        let (r, g, b, _) = pixel(source, &DARK, 300, 60);
        assert!((r, g, b) == (0x25, 0x63, 0xeb), "blue kept {r},{g},{b}");
        let (r, g, b, _) = pixel(source, &DARK, 300, 240);
        assert!((r, g, b) == (0xdc, 0x26, 0x26), "red kept {r},{g},{b}");
        // Light: black stays black, rails stay.
        let (r, g, b, _) = pixel(source, &LIGHT, 300, 150);
        assert!(r < 40 && g < 40 && b < 40, "light ink {r},{g},{b}");
        // Mirror: white linework on light becomes dark; on dark stays.
        let white = source
            .replace("#000000", "#ffffff")
            .replace("black", "white");
        let (r, _, _, _) = pixel(&white, &LIGHT, 300, 150);
        assert!(r < 60, "white on light -> dark, got {r}");
        let (r, _, _, _) = pixel(&white, &DARK, 300, 150);
        assert!(r > 200, "white on dark kept, got {r}");
    }

    #[test]
    fn explicit_background_is_self_contained() {
        // White plate + black text: dark theme must not flip the
        // text to white-on-white, nor the plate.
        let source = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><rect width="100" height="100" fill="#ffffff"/><rect x="10" y="10" width="40" height="40" fill="#000000"/></svg>"##;
        let (r, _, _, _) = pixel(source, &DARK, 15, 15);
        assert!(r > 240, "white plate kept, got {r}");
        let (r, _, _, _) = pixel(source, &DARK, 90, 90);
        assert!(r < 20, "black on plate kept, got {r}");
        // Dark plate + currentColor text resolves light.
        let source = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><rect width="100" height="100" fill="#111111"/><rect x="10" y="10" width="40" height="40" fill="currentColor"/></svg>"##;
        let (r, _, _, _) = pixel(source, &LIGHT, 90, 90);
        assert!(r > 200, "currentColor contrasts dark plate, got {r}");
    }

    #[test]
    fn white_labels_on_saturated_boxes_protected() {
        let source = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><rect x="10" y="10" width="180" height="80" fill="#2563eb"/><text x="30" y="60" font-size="28" fill="#ffffff">Label</text><line x1="10" y1="95" x2="190" y2="95" stroke="#ffffff" stroke-width="3"/></svg>"##;
        let adapted = super::adapt_source(
            source,
            &LIGHT,
            &super::Analysis {
                background: None,
                saturated_fill: 0.7,
            },
        );
        assert!(adapted.contains(r##"fill="#ffffff">Label"##), "{adapted}");
        // The bare white stroke still adapts on light.
        assert!(!adapted.contains(r##"stroke="#ffffff""##), "{adapted}");
    }

    #[test]
    fn current_color_default_fill_and_opacity() {
        // No fill anywhere: default black follows ink on dark.
        let source = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><rect x="10" y="10" width="40" height="40"/><rect x="60" y="10" width="30" height="40" fill="currentColor" fill-opacity="0.5"/></svg>"##;
        let (r, _, _, a) = pixel(source, &DARK, 90, 90);
        assert!(r > 200 && a == 255, "default fill ink {r} a{a}");
        let (r, _, _, a) = pixel(source, &DARK, 225, 90);
        assert!(
            r > 90 && (100..=155).contains(&a),
            "currentColor half {r} a{a}"
        );
        // Grey hierarchy + gradient stops + style declarations.
        let adapted = super::adapt_source(
            r##"<svg><style>.a{fill:#222}.b{stroke:rgb(0,0,0)}</style><linearGradient><stop offset="0" stop-color="#000"/><stop offset="1" stop-color="#888"/></linearGradient><rect fill="#f59e0b" fill-opacity="0.5"/></svg>"##,
            &DARK,
            &super::Analysis::default(),
        );
        assert!(!adapted.contains("#222"), "{adapted}");
        assert!(adapted.contains("#f59e0b"), "saturated kept {adapted}");
        assert!(adapted.contains(r##"fill-opacity="0.5""##), "{adapted}");
    }
}
