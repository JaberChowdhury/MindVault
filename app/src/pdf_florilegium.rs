//! Florilegium tab + PDF overlay: procedural Delft-blue margins
//! (crate `florilegium`, Rust port of kevinraymond/florilegium, MIT)
//! drawn as true vector content into each exported page.

use florilegium::{Options, PageCtx, Paint, Pt, Rect, Seg, Shape, Theme as FlTheme};
use gpui::{AnyElement, Context, SharedString, prelude::*, px};
use theme::Theme;
use ui::stack;
use ui::widgets::{Controls as _, SliderDrag};

use crate::app::NotesApp;
use crate::pdf_export::PdfExportState;

#[derive(Clone, Debug, PartialEq)]
pub struct FlorilegiumSettings {
    pub enabled: bool,
    pub seed: u64,
    pub theme: FlTheme,
    pub ink_hex: String,
    pub density: f32,
    /// Garden strip width; becomes the left margin when enabled.
    pub margin_mm: f32,
    pub visitors: bool,
    pub shells: bool,
    pub tracery: bool,
    pub aging: bool,
    pub section_flowers: bool,
    pub decorated_initial: bool,
}

impl Default for FlorilegiumSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            seed: 6,
            theme: FlTheme::Species,
            ink_hex: "#2456c4".to_string(),
            density: 1.0,
            margin_mm: 48.0,
            visitors: true,
            shells: true,
            tracery: false,
            aging: false,
            section_flowers: true,
            decorated_initial: false,
        }
    }
}

impl FlorilegiumSettings {
    pub fn options(&self) -> Options {
        Options {
            seed: self.seed,
            theme: self.theme,
            ink: Paint::from_hex(&self.ink_hex).unwrap_or(Paint::rgb(0.141, 0.337, 0.769)),
            density: self.density,
            visitors: self.visitors,
            shells: self.shells,
            tracery: self.tracery,
            aging: self.aging,
            section_flowers: self.section_flowers,
            decorated_initial: self.decorated_initial,
        }
    }

    /// Pipe-joined persistence (one string in PersistedPdfState).
    pub fn encode(&self) -> String {
        format!(
            "{}|{}|{}|{}|{:.2}|{:.1}|{}|{}|{}|{}|{}|{}",
            self.enabled as u8,
            self.seed,
            self.theme.id(),
            self.ink_hex,
            self.density,
            self.margin_mm,
            self.visitors as u8,
            self.shells as u8,
            self.tracery as u8,
            self.aging as u8,
            self.section_flowers as u8,
            self.decorated_initial as u8,
        )
    }

    pub fn decode(s: &str) -> Option<Self> {
        let parts: Vec<&str> = s.split('|').collect();
        if parts.len() != 12 {
            return None;
        }
        let b = |i: usize| parts[i] == "1";
        Some(Self {
            enabled: b(0),
            seed: parts[1].parse().ok()?,
            theme: FlTheme::from_id(parts[2]),
            ink_hex: parts[3].to_string(),
            density: parts[4].parse().ok()?,
            margin_mm: parts[5].parse().ok()?,
            visitors: b(6),
            shells: b(7),
            tracery: b(8),
            aging: b(9),
            section_flowers: b(10),
            decorated_initial: b(11),
        })
    }

    fn preset(name: &str) -> Self {
        let mut s = Self {
            enabled: true,
            ..Self::default()
        };
        match name {
            "Sepia" => {
                s.ink_hex = "#5b2a1f".to_string();
                s.density = 0.85;
            }
            "Minimal" => {
                s.density = 0.45;
                s.margin_mm = 36.0;
                s.visitors = false;
                s.shells = false;
            }
            "Full garden" => {
                s.density = 1.35;
                s.margin_mm = 62.0;
                s.tracery = true;
                s.aging = true;
                s.decorated_initial = true;
            }
            _ => {} // Delft
        }
        s
    }

    /// Preset catalogue for the tab UI: name + one-line description.
    pub const PRESETS: [(&str, &str); 4] = [
        ("Delft", "Classic cobalt blue, balanced density"),
        ("Sepia", "Warm brown ink, a little softer"),
        ("Minimal", "Narrow and sparse, no visitors or shells"),
        ("Full garden", "Wide and dense, tracery, aging, initial"),
    ];

    /// True when current settings match a preset (seed/theme aside,
    /// those stay the user's own choice).
    fn matches_preset(&self, name: &str) -> bool {
        let p = Self::preset(name);
        self.enabled
            && self.ink_hex.eq_ignore_ascii_case(&p.ink_hex)
            && (self.density - p.density).abs() < 0.01
            && (self.margin_mm - p.margin_mm).abs() < 0.5
            && self.visitors == p.visitors
            && self.shells == p.shells
            && self.tracery == p.tracery
            && self.aging == p.aging
            && self.decorated_initial == p.decorated_initial
    }
}

const INKS: &[(&str, &str)] = &[
    ("Delft", "#2456c4"),
    ("Sepia", "#5b2a1f"),
    ("Copper", "#b85a29"),
    ("Forest", "#1f5c3a"),
    ("Plum", "#5c2a5e"),
    ("Slate", "#334155"),
    ("Crimson", "#9c1b2e"),
    ("Teal", "#0f5e63"),
];

// ------------------------------------------------------------ PDF overlay

/// Draw the garden into every page of an already-built PDF.
/// `left_margin_pt` is where the text block starts; the garden
/// strip lives between the page edge and it. `headings` are the
/// document's heading texts, located in the content streams for
/// section flowers (best effort: unmatched headings get no flower).
/// `initial` is the decorated-initial letter for page one.
pub fn overlay_pdf(
    doc: &mut lopdf::Document,
    settings: &FlorilegiumSettings,
    left_margin_pt: f32,
    top_margin_pt: f32,
    headings: &[String],
    initial: Option<char>,
) {
    let opts = settings.options();
    let pages: Vec<(u32, lopdf::ObjectId)> = doc.get_pages().into_iter().collect();
    let total = pages.len();
    if total == 0 {
        return;
    }
    let heading_ys = locate_headings(doc, &pages, headings);
    for (index, (_, page_id)) in pages.iter().enumerate() {
        let Some((page_w, page_h)) = media_box(doc, *page_id) else {
            continue;
        };
        let margin = Rect::new(12.0, 30.0, (left_margin_pt - 22.0).max(30.0), page_h - 60.0);
        let text = Rect::new(
            left_margin_pt,
            top_margin_pt,
            page_w - left_margin_pt - 40.0,
            page_h - top_margin_pt - 40.0,
        );
        // Decorated initial frame sits at the garden's inner top,
        // letter drawn inside it (never over the text block).
        let initial_rect = Rect::new(margin.right() - 56.0, margin.y + 2.0, 52.0, 52.0);
        let text_for_grow = if settings.decorated_initial {
            initial_rect
        } else {
            text
        };
        let ys: Vec<f32> = heading_ys
            .iter()
            .filter(|(p, _)| *p == index)
            .map(|(_, y)| *y)
            .collect();
        let ctx = PageCtx {
            page: index,
            pages: total,
            heading_ys: ys,
        };
        let shapes = florilegium::grow_page(&opts, &ctx, margin, text_for_grow);
        let mut content = shapes_to_pdf(&shapes, page_h, margin);
        // Text-aware fill: where the page's content ends well above
        // the foot (last page especially), the garden grows into
        // the free region below the text, full width, like the
        // upstream \\florilegiumtextend.
        if let Some(bottom) = content_bottom_pt(doc, *page_id, page_h) {
            let top = bottom + 16.0;
            let foot = page_h - 38.0;
            if foot - top >= 100.0 {
                let fill = Rect::new(
                    (left_margin_pt - 16.0).max(margin.right() - 16.0),
                    top,
                    page_w - left_margin_pt - 20.0,
                    foot - top,
                );
                let fill_shapes = florilegium::grow_fill(&opts, &ctx, fill);
                content.push_str(&shapes_to_pdf(&fill_shapes, page_h, fill));
            }
        }
        if index == 0 && settings.decorated_initial {
            if let Some(letter) = initial {
                content.push_str(&initial_letter_ops(letter, initial_rect, page_h, opts.ink));
            }
        }
        append_page_content(doc, *page_id, content);
    }
}

/// Lowest painted content on a page, points from the top: text
/// baselines (+descender), painted path bounds and XObject boxes,
/// tracking CTM and text state. Footer-zone marks (page numbers,
/// y < 50pt from the foot) are ignored so they don't block fill.
fn content_bottom_pt(doc: &lopdf::Document, page_id: lopdf::ObjectId, page_h: f32) -> Option<f32> {
    let content = doc.get_page_content(page_id);
    if content.is_empty() {
        return None;
    }
    let parsed = lopdf::content::Content::decode(&content).ok()?;
    let num = |o: &lopdf::Object| -> f32 {
        match o {
            lopdf::Object::Integer(v) => *v as f32,
            lopdf::Object::Real(v) => *v as f32,
            lopdf::Object::Null
            | lopdf::Object::Boolean(_)
            | lopdf::Object::Name(_)
            | lopdf::Object::String(..)
            | lopdf::Object::Array(_)
            | lopdf::Object::Dictionary(_)
            | lopdf::Object::Stream(_)
            | lopdf::Object::Reference(_) => 0.0,
        }
    };
    // CTM as [a b c d e f]; point -> (a*x + c*y + e, b*x + d*y + f)
    type Mat = [f32; 6];
    let mul = |m: Mat, n: Mat| -> Mat {
        [
            m[0] * n[0] + m[1] * n[2],
            m[0] * n[1] + m[1] * n[3],
            m[2] * n[0] + m[3] * n[2],
            m[2] * n[1] + m[3] * n[3],
            m[4] * n[0] + m[5] * n[2] + n[4],
            m[4] * n[1] + m[5] * n[3] + n[5],
        ]
    };
    let apply = |m: Mat, x: f32, y: f32| (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]);
    let mut ctm: Mat = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let mut stack: Vec<Mat> = Vec::new();
    let (mut tx, mut ty, mut leading, mut font_size) = (0.0f32, 0.0f32, 0.0f32, 11.0f32);
    let mut path_min_y = f32::INFINITY;
    let mut lowest = f32::INFINITY; // PDF coords: smaller = lower
    let note = |y_pdf: f32, lowest: &mut f32| {
        if y_pdf >= 50.0 && y_pdf < *lowest {
            *lowest = y_pdf;
        }
    };
    for op in &parsed.operations {
        let a = &op.operands;
        match op.operator.as_str() {
            "q" => stack.push(ctm),
            "Q" => {
                if let Some(m) = stack.pop() {
                    ctm = m;
                }
            }
            "cm" if a.len() >= 6 => {
                let m = [
                    num(&a[0]),
                    num(&a[1]),
                    num(&a[2]),
                    num(&a[3]),
                    num(&a[4]),
                    num(&a[5]),
                ];
                ctm = mul(m, ctm);
            }
            "BT" => {
                tx = 0.0;
                ty = 0.0;
            }
            "Td" | "TD" if a.len() >= 2 => {
                tx += num(&a[0]);
                ty += num(&a[1]);
                if op.operator == "TD" {
                    leading = -num(&a[1]);
                }
            }
            "Tm" if a.len() >= 6 => {
                tx = num(&a[4]);
                ty = num(&a[5]);
            }
            "TL" if !a.is_empty() => leading = num(&a[0]),
            "T*" => ty -= leading,
            "Tf" if a.len() >= 2 => font_size = num(&a[1]),
            "Tj" | "TJ" | "'" | "\"" => {
                let (_, y) = apply(ctm, tx, ty);
                note(y - font_size * 0.3, &mut lowest);
            }
            "m" | "l" if a.len() >= 2 => {
                let (_, y) = apply(ctm, num(&a[0]), num(&a[1]));
                path_min_y = path_min_y.min(y);
            }
            "c" if a.len() >= 6 => {
                for i in [1, 3, 5] {
                    let (_, y) = apply(ctm, num(&a[i - 1]), num(&a[i]));
                    path_min_y = path_min_y.min(y);
                }
            }
            "v" | "y" if a.len() >= 4 => {
                for i in [1, 3] {
                    let (_, y) = apply(ctm, num(&a[i - 1]), num(&a[i]));
                    path_min_y = path_min_y.min(y);
                }
            }
            "re" if a.len() >= 4 => {
                // Skip page-size backgrounds/clips.
                if num(&a[2]).abs() < page_h && num(&a[3]).abs() < page_h * 0.9 {
                    let (_, y1) = apply(ctm, num(&a[0]), num(&a[1]));
                    let (_, y2) = apply(ctm, num(&a[0]), num(&a[1]) + num(&a[3]));
                    path_min_y = path_min_y.min(y1.min(y2));
                }
            }
            "f" | "f*" | "B" | "B*" | "b" | "b*" | "S" | "s" => {
                if path_min_y.is_finite() {
                    note(path_min_y, &mut lowest);
                }
                path_min_y = f32::INFINITY;
            }
            "n" | "W" | "W*" => path_min_y = f32::INFINITY,
            "Do" => {
                for (x, y) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
                    let (_, py) = apply(ctm, x, y);
                    note(py, &mut lowest);
                }
            }
            _ => {}
        }
    }
    if lowest.is_finite() {
        Some(page_h - lowest)
    } else {
        None
    }
}

fn media_box(doc: &lopdf::Document, page_id: lopdf::ObjectId) -> Option<(f32, f32)> {
    let dict = doc.get_dictionary(page_id).ok()?;
    let arr = dict.get(b"MediaBox").ok()?.as_array().ok()?;
    let num = |o: &lopdf::Object| -> Option<f32> {
        match o {
            lopdf::Object::Integer(v) => Some(*v as f32),
            lopdf::Object::Real(v) => Some(*v as f32),
            lopdf::Object::Null
            | lopdf::Object::Boolean(_)
            | lopdf::Object::Name(_)
            | lopdf::Object::String(..)
            | lopdf::Object::Array(_)
            | lopdf::Object::Dictionary(_)
            | lopdf::Object::Stream(_)
            | lopdf::Object::Reference(_) => None,
        }
    };
    let x0 = num(arr.first()?)?;
    let y0 = num(arr.get(1)?)?;
    let x1 = num(arr.get(2)?)?;
    let y1 = num(arr.get(3)?)?;
    Some((x1 - x0, y1 - y0))
}

/// Alpha buckets shared by every page (ExtGState resources).
fn alpha_name(alpha: f32) -> String {
    let bucket = (alpha.clamp(0.0, 1.0) * 20.0).round() as u32;
    format!("FlGS{bucket}")
}

fn shapes_to_pdf(shapes: &[Shape], page_h: f32, clip: Rect) -> String {
    let mut out = String::with_capacity(shapes.len() * 160);
    out.push_str(&format!(
        "q\n{:.1} {:.1} {:.1} {:.1} re W n\n1 J 1 j\n",
        clip.x - 4.0,
        page_h - clip.bottom() - 4.0,
        clip.w + 8.0,
        clip.h + 8.0
    ));
    let mut current_alpha = -1.0f32;
    for shape in shapes {
        let paint = shape.fill.or(shape.stroke);
        let Some(paint) = paint else { continue };
        let alpha = (paint.a.clamp(0.0, 1.0) * 20.0).round() / 20.0;
        if (alpha - current_alpha).abs() > f32::EPSILON {
            out.push_str(&format!("/{} gs\n", alpha_name(alpha)));
            current_alpha = alpha;
        }
        if let Some(f) = shape.fill {
            out.push_str(&format!("{:.3} {:.3} {:.3} rg\n", f.r, f.g, f.b));
        }
        if let Some(st) = shape.stroke {
            out.push_str(&format!(
                "{:.3} {:.3} {:.3} RG {:.2} w\n",
                st.r, st.g, st.b, shape.width
            ));
        }
        for seg in &shape.path {
            match seg {
                Seg::Move(p) => out.push_str(&format!("{:.1} {:.1} m\n", p.x, page_h - p.y)),
                Seg::Line(p) => out.push_str(&format!("{:.1} {:.1} l\n", p.x, page_h - p.y)),
                Seg::Cubic(a, b, c) => out.push_str(&format!(
                    "{:.1} {:.1} {:.1} {:.1} {:.1} {:.1} c\n",
                    a.x,
                    page_h - a.y,
                    b.x,
                    page_h - b.y,
                    c.x,
                    page_h - c.y
                )),
                Seg::Close => out.push_str("h\n"),
            }
        }
        out.push_str(match (shape.fill.is_some(), shape.stroke.is_some()) {
            (true, true) => "B\n",
            (true, false) => "f\n",
            _ => "S\n",
        });
    }
    out.push_str("Q\n");
    out
}

fn initial_letter_ops(letter: char, rect: Rect, page_h: f32, ink: Paint) -> String {
    // Built-in Helvetica-Bold needs no embedding; the letter is one
    // glyph in a vine frame, exactly the upstream's drop initial.
    let size = 34.0;
    let x = rect.x + rect.w / 2.0 - size * 0.32;
    let y = page_h - (rect.y + rect.h / 2.0 + size * 0.36);
    format!(
        "q /FlGS20 gs {:.3} {:.3} {:.3} rg BT /FlInitial {:.0} Tf {:.1} {:.1} Td ({}) Tj ET Q\n",
        ink.r, ink.g, ink.b, size, x, y, letter
    )
}

fn append_page_content(doc: &mut lopdf::Document, page_id: lopdf::ObjectId, content: String) {
    // ExtGState + font resources merged into the page Resources.
    let mut gstates = lopdf::Dictionary::new();
    for bucket in 0..=20u32 {
        let mut gs = lopdf::Dictionary::new();
        gs.set("Type", lopdf::Object::Name(b"ExtGState".to_vec()));
        gs.set("ca", lopdf::Object::Real(f64::from(bucket as f32 / 20.0)));
        gs.set("CA", lopdf::Object::Real(f64::from(bucket as f32 / 20.0)));
        gstates.set(
            format!("FlGS{bucket}").as_str(),
            lopdf::Object::Dictionary(gs),
        );
    }
    let mut font = lopdf::Dictionary::new();
    font.set("Type", lopdf::Object::Name(b"Font".to_vec()));
    font.set("Subtype", lopdf::Object::Name(b"Type1".to_vec()));
    font.set("BaseFont", lopdf::Object::Name(b"Helvetica-Bold".to_vec()));

    let mut stream =
        lopdf::Stream::new(lopdf::Dictionary::new(), content.into_bytes()).with_compression(true);
    // lopdf only compresses on save for streams it created itself;
    // compress explicitly or the garden ships as ~600KB/page raw.
    let _ = stream.compress();
    let stream_id = doc.add_object(lopdf::Object::Stream(stream));

    // Resources may be a reference, shared, or inherited from the
    // page tree; resolve and clone into the page dict so existing
    // fonts/XObjects keep working.
    fn resolve_dict(doc: &lopdf::Document, obj: Option<&lopdf::Object>) -> lopdf::Dictionary {
        match obj {
            Some(lopdf::Object::Dictionary(d)) => d.clone(),
            Some(lopdf::Object::Reference(id)) => match doc.get_object(*id) {
                Ok(lopdf::Object::Dictionary(d)) => d.clone(),
                _ => lopdf::Dictionary::new(),
            },
            _ => lopdf::Dictionary::new(),
        }
    }
    let page_resources = {
        let mut found = None;
        let mut cur = Some(page_id);
        for _ in 0..8 {
            let Some(id) = cur else { break };
            let Ok(lopdf::Object::Dictionary(d)) = doc.get_object(id) else {
                break;
            };
            if let Ok(res) = d.get(b"Resources") {
                found = Some(res.clone());
                break;
            }
            cur = match d.get(b"Parent") {
                Ok(lopdf::Object::Reference(p)) => Some(*p),
                Ok(_) | Err(_) => None,
            };
        }
        found
    };
    let mut resources = resolve_dict(doc, page_resources.as_ref());
    let mut ext = resolve_dict(doc, resources.get(b"ExtGState").ok());
    for (k, v) in gstates.into_iter() {
        ext.set(k, v);
    }
    resources.set("ExtGState", lopdf::Object::Dictionary(ext));
    let mut fonts = resolve_dict(doc, resources.get(b"Font").ok());
    fonts.set("FlInitial", lopdf::Object::Dictionary(font));
    resources.set("Font", lopdf::Object::Dictionary(fonts));
    let Ok(lopdf::Object::Dictionary(page_dict)) = doc.get_object_mut(page_id) else {
        return;
    };
    page_dict.set("Resources", lopdf::Object::Dictionary(resources));

    match page_dict.get(b"Contents").cloned() {
        Ok(lopdf::Object::Reference(old)) => {
            page_dict.set(
                "Contents",
                lopdf::Object::Array(vec![
                    lopdf::Object::Reference(old),
                    lopdf::Object::Reference(stream_id),
                ]),
            );
        }
        Ok(lopdf::Object::Array(mut arr)) => {
            arr.push(lopdf::Object::Reference(stream_id));
            page_dict.set("Contents", lopdf::Object::Array(arr));
        }
        _ => {
            page_dict.set("Contents", lopdf::Object::Reference(stream_id));
        }
    }
}

/// Best-effort heading positions: scan each page's content stream
/// for text-show operations whose decoded string starts a heading,
/// tracking the text matrix. Returns (page index, y from top).
fn locate_headings(
    doc: &lopdf::Document,
    pages: &[(u32, lopdf::ObjectId)],
    headings: &[String],
) -> Vec<(usize, f32)> {
    if headings.is_empty() {
        return Vec::new();
    }
    let needles: Vec<String> = headings
        .iter()
        .map(|h| h.chars().take(24).collect::<String>().to_lowercase())
        .collect();
    let mut found = Vec::new();
    let mut used = vec![false; needles.len()];
    for (index, (_, page_id)) in pages.iter().enumerate() {
        let Some((_, page_h)) = media_box(doc, *page_id) else {
            continue;
        };
        let content = doc.get_page_content(*page_id);
        if content.is_empty() {
            continue;
        };
        let Ok(parsed) = lopdf::content::Content::decode(&content) else {
            continue;
        };
        let (mut tx, mut ty) = (0.0f32, 0.0f32);
        let num = |o: &lopdf::Object| -> f32 {
            match o {
                lopdf::Object::Integer(v) => *v as f32,
                lopdf::Object::Real(v) => *v as f32,
                lopdf::Object::Null
                | lopdf::Object::Boolean(_)
                | lopdf::Object::Name(_)
                | lopdf::Object::String(..)
                | lopdf::Object::Array(_)
                | lopdf::Object::Dictionary(_)
                | lopdf::Object::Stream(_)
                | lopdf::Object::Reference(_) => 0.0,
            }
        };
        for op in &parsed.operations {
            match op.operator.as_str() {
                "Tm" if op.operands.len() >= 6 => {
                    tx = num(&op.operands[4]);
                    ty = num(&op.operands[5]);
                }
                "Td" | "TD" if op.operands.len() >= 2 => {
                    tx += num(&op.operands[0]);
                    ty += num(&op.operands[1]);
                }
                "Tj" | "'" | "\"" => {
                    if let Some(lopdf::Object::String(bytes, _)) = op.operands.last() {
                        let text = String::from_utf8_lossy(bytes).to_lowercase();
                        for (i, needle) in needles.iter().enumerate() {
                            if !used[i]
                                && needle.len() >= 3
                                && text.contains(&needle[..needle.len().min(12)])
                            {
                                used[i] = true;
                                found.push((index, page_h - ty));
                            }
                        }
                    }
                }
                _ => {}
            }
            let _ = tx;
        }
    }
    found
}

/// Heading texts + first letter from markdown, for the overlay.
pub fn headings_and_initial(markdown: &str) -> (Vec<String>, Option<char>) {
    let mut headings = Vec::new();
    let mut initial = None;
    let mut in_fence = false;
    for line in markdown.lines() {
        let t = line.trim();
        if t.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if let Some(rest) = t.strip_prefix('#') {
            let text = rest.trim_start_matches('#').trim();
            if !text.is_empty() {
                headings.push(text.to_string());
            }
            continue;
        }
        if initial.is_none() {
            if let Some(c) = t.chars().find(|c| c.is_alphabetic()) {
                if !t.starts_with(['-', '*', '>', '|', '!']) {
                    initial = Some(c.to_ascii_uppercase());
                }
            }
        }
    }
    (headings, initial)
}

// ------------------------------------------------------------------- tab UI

fn toggle_row(
    theme: &Theme,
    label: &str,
    on: bool,
    id: &'static str,
    apply: impl Fn(&mut FlorilegiumSettings) + 'static,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let hover = theme.element_hover;
    stack::row()
        .items_center()
        .gap(px(theme::layout::space_8()))
        .child(
            gpui::div()
                .id(SharedString::from(format!("fl-toggle-{id}")))
                .w(px(theme::layout::WIDTH_38))
                .h(px(theme::layout::HEIGHT_22))
                .rounded(px(theme::layout::RADIUS_PILL))
                .bg(if on { theme.accent } else { theme.border })
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .child(
                    gpui::div()
                        .w(px(theme::layout::WIDTH_16))
                        .h(px(theme::layout::HEIGHT_16))
                        .mt(px(theme::layout::space_3()))
                        .ml(if on {
                            px(theme::layout::LENGTH_19)
                        } else {
                            px(theme::layout::LENGTH_3)
                        })
                        .rounded(px(theme::layout::RADIUS_PILL))
                        .bg(gpui::white()),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    apply(&mut this.pdf_export_state_mut().florilegium);
                    this.persist_settings(cx);
                    cx.notify();
                })),
        )
        .child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text)
                .child(label.to_string()),
        )
        .into_any_element()
}

fn chip_row(
    theme: &Theme,
    label: &str,
    active: bool,
    id: String,
    apply: impl Fn(&mut FlorilegiumSettings) + 'static,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let (bg, border, text) = if active {
        (theme.accent, theme.accent, gpui::white())
    } else {
        (gpui::transparent_black(), theme.border, theme.text_muted)
    };
    gpui::div()
        .id(SharedString::from(id))
        .px(px(theme::layout::space_9()))
        .py(px(theme::layout::space_4()))
        .rounded(px(theme::corner::radius(7.0)))
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_size(crate::ui_tokens::TEXT_LABEL)
        .text_color(text)
        .cursor_pointer()
        .child(label.to_string())
        .on_click(cx.listener(move |this, _, _, cx| {
            apply(&mut this.pdf_export_state_mut().florilegium);
            this.persist_settings(cx);
            cx.notify();
        }))
        .into_any_element()
}

fn slider_row(
    theme: &Theme,
    label: &str,
    value: f32,
    min: f32,
    max: f32,
    format: impl Fn(f32) -> String,
    id: &'static str,
    apply: impl Fn(&mut FlorilegiumSettings, f32) + Clone + 'static,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let fraction = ((value - min) / (max - min)).clamp(0.0, 1.0);
    let slider_id: gpui::ElementId = SharedString::from(format!("fl-slider-{id}")).into();
    let slider = theme
        .slider(fraction)
        .id(slider_id.clone())
        .flex_1()
        .on_drag(SliderDrag(slider_id.clone()), |_, _, _, cx| {
            cx.new(|_| gpui::Empty)
        })
        .on_drag_move(cx.listener({
            move |this, event: &gpui::DragMoveEvent<SliderDrag>, _window, cx| {
                let Some(f) = ui::widgets::slider_fraction(event, slider_id.clone(), cx) else {
                    return;
                };
                let v = (min + f * (max - min)).clamp(min, max);
                apply(&mut this.pdf_export_state_mut().florilegium, v);
                this.persist_settings(cx);
                cx.notify();
            }
        }));
    stack::row()
        .items_center()
        .gap(px(theme::layout::space_10()))
        .child(
            gpui::div()
                .w(px(theme::layout::WIDTH_92))
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(label.to_string()),
        )
        .child(slider)
        .child(
            gpui::div()
                .w(px(theme::layout::WIDTH_52))
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_faint)
                .child(format(value)),
        )
        .into_any_element()
}

/// Cap on total cached preview segments (~24 B/seg + shape overhead),
/// main preview plus preset minis: beyond this a preview is rendered
/// but not retained, so the modal cannot pin unbounded memory. The
/// whole cache is dropped on modal close / export done.
const PREVIEW_CACHE_MAX_SEGS: usize = 600_000;

type PreviewCache =
    std::sync::Mutex<Option<std::collections::HashMap<String, std::sync::Arc<Vec<Shape>>>>>;
static PREVIEW_CACHE: PreviewCache = std::sync::Mutex::new(None);

/// Drop the cached garden preview (modal close / export done).
pub fn clear_preview_cache() {
    if let Ok(mut cache) = PREVIEW_CACHE.lock() {
        *cache = None;
    }
}

/// Live first-page preview: the actual garden shapes, scaled into a
/// paper thumbnail with ruled text lines. Cached by settings as a
/// shared `Arc` (no per-frame clone of tens of thousands of shapes).
fn preview(settings: &FlorilegiumSettings, theme: &Theme) -> AnyElement {
    preview_sized(settings, theme, 196.0, 278.0)
}

fn preview_sized(settings: &FlorilegiumSettings, theme: &Theme, w: f32, h: f32) -> AnyElement {
    let key = settings.encode();
    let shapes: std::sync::Arc<Vec<Shape>> = {
        let mut guard = PREVIEW_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        let cache = guard.get_or_insert_with(Default::default);
        match cache.get(&key) {
            Some(shapes) => std::sync::Arc::clone(shapes),
            _ if !settings.enabled => std::sync::Arc::new(Vec::new()),
            _ => {
                let opts = settings.options();
                let margin_mm = settings.margin_mm;
                let margin = Rect::new(12.0, 30.0, margin_mm * 2.835 - 22.0, 782.0);
                let ctx = PageCtx {
                    page: 0,
                    pages: 4,
                    heading_ys: vec![150.0, 380.0, 610.0],
                };
                let text = if settings.decorated_initial {
                    Rect::new(margin.right() - 56.0, margin.y + 2.0, 52.0, 52.0)
                } else {
                    Rect::new(margin.right() + 10.0, 40.0, 300.0, 760.0)
                };
                let shapes = std::sync::Arc::new(florilegium::grow_page(&opts, &ctx, margin, text));
                // Cap total retained segments across main + preset previews.
                let segs: usize = shapes.iter().map(|s| s.path.len()).sum();
                let cached: usize = cache
                    .values()
                    .flat_map(|v| v.iter())
                    .map(|s| s.path.len())
                    .sum();
                if cached + segs <= PREVIEW_CACHE_MAX_SEGS {
                    cache.insert(key, std::sync::Arc::clone(&shapes));
                }
                shapes
            }
        }
    };
    let border = theme.border;
    gpui::div()
        .w(px(w))
        .h(px(h))
        .flex_none()
        .rounded(px(theme::corner::radius(6.0)))
        .border_1()
        .border_color(border)
        .bg(gpui::white())
        .overflow_hidden()
        .child(
            gpui::canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    // A4 595x842pt into the thumbnail.
                    let sx = f32::from(bounds.size.width) / 595.0;
                    let sy = f32::from(bounds.size.height) / 842.0;
                    let ox = f32::from(bounds.origin.x);
                    let oy = f32::from(bounds.origin.y);
                    let map =
                        |p: florilegium::Pt| gpui::point(px(ox + p.x * sx), px(oy + p.y * sy));
                    for shape in shapes.iter() {
                        let Some(paint) = shape.fill.or(shape.stroke) else {
                            continue;
                        };
                        let color = gpui::rgba(
                            ((paint.r * 255.0) as u32) << 24
                                | ((paint.g * 255.0) as u32) << 16
                                | ((paint.b * 255.0) as u32) << 8
                                | (paint.a * 255.0) as u32,
                        );
                        let mut builder = if shape.fill.is_some() {
                            gpui::PathBuilder::fill()
                        } else {
                            gpui::PathBuilder::stroke(px((shape.width * sx).max(0.4)))
                        };
                        for seg in &shape.path {
                            match seg {
                                Seg::Move(p) => builder.move_to(map(*p)),
                                Seg::Line(p) => builder.line_to(map(*p)),
                                Seg::Cubic(a, b, c) => builder.curve_to(
                                    map(*c),
                                    map(Pt::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0)),
                                ),
                                Seg::Close => builder.close(),
                            }
                        }
                        if let Ok(path) = builder.build() {
                            window.paint_path(path, color);
                        }
                    }
                    // Ruled text lines in the text block.
                    let text_x = ox + (settings_margin_pt(&shapes) + 14.0) * sx;
                    let mut y = oy + 64.0 * sy;
                    while y < oy + f32::from(bounds.size.height) - 24.0 * sy {
                        window.paint_quad(gpui::quad(
                            gpui::Bounds {
                                origin: gpui::point(px(text_x), px(y)),
                                size: gpui::size(
                                    px(f32::from(bounds.size.width) - (text_x - ox) - 18.0 * sx),
                                    px(2.2 * sy),
                                ),
                            },
                            px(theme::layout::LENGTH_1),
                            gpui::rgba(0x9aa3b255),
                            px(theme::layout::LENGTH_0),
                            gpui::transparent_black(),
                            gpui::BorderStyle::default(),
                        ));
                        y += 17.0 * sy;
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
}

fn settings_margin_pt(_shapes: &[Shape]) -> f32 {
    // Garden strip right edge ≈ left margin; shapes carry it, but
    // the preview knows it from the encode key — recompute cheaply
    // from the widest shape x is wrong (section flowers), so the
    // caller passes margin via the static below.
    PREVIEW_MARGIN_PT.with(|m| m.get())
}

thread_local! {
    static PREVIEW_MARGIN_PT: std::cell::Cell<f32> = const { std::cell::Cell::new(136.0) };
}

pub fn render_tab(st: &PdfExportState, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let settings = &st.florilegium;
    PREVIEW_MARGIN_PT.with(|m| {
        m.set(if settings.enabled {
            settings.margin_mm * 2.835
        } else {
            64.0
        })
    });
    let card = |title: &str| {
        gpui::div()
            .flex()
            .flex_col()
            .gap(px(theme::layout::space_8()))
            .p(px(theme::layout::space_16()))
            .rounded(px(theme::corner::radius(10.0)))
            .bg(theme.card_glass_bg())
            .border_1()
            .border_color(theme.border_faint)
            .child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child(title.to_string()),
            )
    };
    let note = |text: &str| {
        gpui::div()
            .text_size(crate::ui_tokens::TEXT_LABEL)
            .text_color(theme.text_faint)
            .child(text.to_string())
    };

    // Preset cards: real mini preview + what it changes. Clicking
    // one also turns florilegium on.
    let mut presets = gpui::div()
        .flex()
        .flex_wrap()
        .gap(px(theme::layout::space_8()));
    for (name, desc) in FlorilegiumSettings::PRESETS {
        let active = settings.matches_preset(name);
        let mut preset_settings = FlorilegiumSettings::preset(name);
        preset_settings.seed = settings.seed;
        preset_settings.theme = settings.theme;
        presets = presets.child(
            stack::row()
                .id(SharedString::from(format!("fl-preset-{name}")))
                .flex_1()
                .min_w(px(theme::layout::WIDTH_200))
                .items_center()
                .gap(px(theme::layout::space_10()))
                .p(px(theme::layout::space_8()))
                .rounded(px(theme::corner::radius(9.0)))
                .bg(if active {
                    theme.card_selected_bg()
                } else {
                    gpui::transparent_black()
                })
                .border_1()
                .border_color(if active { theme.accent } else { theme.border })
                .cursor_pointer()
                .child(preview_sized(&preset_settings, theme, 44.0, 62.0))
                .child(
                    stack::column()
                        .gap(px(theme::layout::space_2()))
                        .min_w(px(theme::layout::WIDTH_0))
                        .child(
                            gpui::div()
                                .text_size(crate::ui_tokens::TEXT_SMALL)
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme.text)
                                .child(if active {
                                    format!("{name}  ✓")
                                } else {
                                    name.to_string()
                                }),
                        )
                        .child(note(desc)),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let seed = this.pdf_export_state_mut().florilegium.seed;
                    let fl_theme = this.pdf_export_state_mut().florilegium.theme;
                    let mut next = FlorilegiumSettings::preset(name);
                    next.seed = seed;
                    next.theme = fl_theme;
                    this.pdf_export_state_mut().florilegium = next;
                    this.persist_settings(cx);
                    cx.notify();
                })),
        );
    }

    let mut themes = gpui::div()
        .flex()
        .flex_wrap()
        .gap(px(theme::layout::space_6()));
    for t in FlTheme::ALL {
        themes = themes.child(chip_row(
            theme,
            t.label(),
            settings.theme == t,
            format!("fl-theme-{}", t.id()),
            move |s| s.theme = t,
            cx,
        ));
    }

    let mut inks = gpui::div()
        .flex()
        .flex_wrap()
        .gap(px(theme::layout::space_6()));
    for (name, hex) in INKS {
        let paint = Paint::from_hex(hex).unwrap_or(Paint::rgb(0.1, 0.2, 0.6));
        let active = settings.ink_hex.eq_ignore_ascii_case(hex);
        let hex_owned = hex.to_string();
        inks = inks.child(
            gpui::div()
                .id(SharedString::from(format!("fl-ink-{name}")))
                .w(px(theme::layout::WIDTH_26))
                .h(px(theme::layout::HEIGHT_26))
                .rounded(px(theme::layout::RADIUS_PILL))
                .bg(gpui::rgb(
                    ((paint.r * 255.0) as u32) << 16
                        | ((paint.g * 255.0) as u32) << 8
                        | (paint.b * 255.0) as u32,
                ))
                .border_2()
                .border_color(if active { theme.accent } else { theme.border })
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pdf_export_state_mut().florilegium.ink_hex = hex_owned.clone();
                    this.persist_settings(cx);
                    cx.notify();
                })),
        );
    }

    let seed = settings.seed;
    let seed_row = stack::row()
        .items_center()
        .gap(px(theme::layout::space_8()))
        .child(
            gpui::div()
                .w(px(theme::layout::WIDTH_92))
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child("Seed"),
        )
        .child(
            gpui::div()
                .px(px(theme::layout::space_10()))
                .py(px(theme::layout::space_5()))
                .rounded(px(theme::corner::radius(7.0)))
                .bg(theme.input_bg)
                .border_1()
                .border_color(theme.border)
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text)
                .child(seed.to_string()),
        )
        .child(chip_row(
            theme,
            "−",
            false,
            "fl-seed-dec".to_string(),
            |s| s.seed = s.seed.saturating_sub(1),
            cx,
        ))
        .child(chip_row(
            theme,
            "+",
            false,
            "fl-seed-inc".to_string(),
            |s| s.seed = s.seed.wrapping_add(1),
            cx,
        ))
        .child(chip_row(
            theme,
            "Randomize",
            false,
            "fl-seed-rand".to_string(),
            |s| {
                s.seed = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos() as u64 % 100_000)
                    .unwrap_or(6)
            },
            cx,
        ));

    let mut controls = stack::column()
        .gap(px(theme::layout::space_12()))
        .flex_1()
        .min_w(px(theme::layout::WIDTH_0))
        .child(
            card("Florilegium margin")
                .child(toggle_row(
                    theme,
                    if settings.enabled {
                        "On — a garden grows in the left margin of every page"
                    } else {
                        "Off — plain margins (default)"
                    },
                    settings.enabled,
                    "enabled",
                    |s| s.enabled = !s.enabled,
                    cx,
                ))
                .child(note(
                    "A decorative garden grows in the left margin of every page.",
                )),
        )
        .child(
            card("Preset")
                .child(note("Pick a style to turn it on, then fine-tune below."))
                .child(presets),
        );
    if settings.enabled {
        controls = controls
            .child(
                card("Garden")
                    .child(
                        gpui::div()
                            .text_size(crate::ui_tokens::TEXT_LABEL)
                            .text_color(theme.text_muted)
                            .child("Style"),
                    )
                    .child(themes)
                    .child(seed_row)
                    .child(slider_row(
                        theme,
                        "Density",
                        settings.density,
                        0.2,
                        1.6,
                        |v| format!("{v:.2}×"),
                        "density",
                        |s, v| s.density = v,
                        cx,
                    ))
                    .child(slider_row(
                        theme,
                        "Margin width",
                        settings.margin_mm,
                        28.0,
                        72.0,
                        |v| format!("{v:.0} mm"),
                        "margin",
                        |s, v| s.margin_mm = v,
                        cx,
                    ))
                    .child(
                        gpui::div()
                            .text_size(crate::ui_tokens::TEXT_LABEL)
                            .text_color(theme.text_muted)
                            .child("Ink"),
                    )
                    .child(inks),
            )
            .child(
                card("Visitors & ornaments")
                    .child(toggle_row(
                        theme,
                        "Visitors — butterflies, bees, birds",
                        settings.visitors,
                        "visitors",
                        |s| s.visitors = !s.visitors,
                        cx,
                    ))
                    .child(toggle_row(
                        theme,
                        "Shells on the ground",
                        settings.shells,
                        "shells",
                        |s| s.shells = !s.shells,
                        cx,
                    ))
                    .child(toggle_row(
                        theme,
                        "Gothic tracery headpiece",
                        settings.tracery,
                        "tracery",
                        |s| s.tracery = !s.tracery,
                        cx,
                    ))
                    .child(toggle_row(
                        theme,
                        "Aging — buds become fruit across pages",
                        settings.aging,
                        "aging",
                        |s| s.aging = !s.aging,
                        cx,
                    ))
                    .child(toggle_row(
                        theme,
                        "Copper flower beside headings",
                        settings.section_flowers,
                        "sections",
                        |s| s.section_flowers = !s.section_flowers,
                        cx,
                    ))
                    .child(toggle_row(
                        theme,
                        "Decorated initial letter",
                        settings.decorated_initial,
                        "initial",
                        |s| s.decorated_initial = !s.decorated_initial,
                        cx,
                    )),
            );
    }

    stack::row()
        .gap(px(theme::layout::space_16()))
        .items_start()
        .child(controls)
        .child(
            stack::column()
                .gap(px(theme::layout::space_6()))
                .child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_LABEL)
                        .text_color(theme.text_muted)
                        .child("First page preview"),
                )
                .child(preview(settings, theme))
                .child(note("Live — every tweak regrows it.")),
        )
        .into_any_element()
}
