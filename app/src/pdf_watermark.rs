//! Watermark, page-number and page-background tab + PDF overlays.
//!
//! Layering in the exported PDF, back to front: page background,
//! watermark, document content, florilegium garden, page numbers.
//! Background and watermark are prepended content streams (drawn
//! under the text); page numbers are appended (drawn over it).
//! Text watermarks and page numbers use the PDF built-in Type1
//! fonts, so they stay vector with nothing to embed; SVG
//! watermarks/backgrounds convert through svg2pdf into form
//! XObjects (vector); raster images embed once as a shared
//! XObject with an alpha SMask when the source has transparency.
//! Background presets are procedural vector patterns generated
//! per page size — no raster assets ship with the app.

use std::path::PathBuf;

use gpui::{AnyElement, Context, PathPromptOptions, SharedString, prelude::*, px};
use theme::Theme;
use ui::stack;
use ui::widgets::{Controls as _, SliderDrag};

use crate::app::NotesApp;
use crate::pdf_export::PdfExportState;

// ------------------------------------------------------------- settings

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WatermarkKind {
    Text,
    Image,
    Svg,
}
impl WatermarkKind {
    pub const ALL: [Self; 3] = [Self::Text, Self::Image, Self::Svg];
    pub fn label(self) -> &'static str {
        match self {
            Self::Text => "Text",
            Self::Image => "Image",
            Self::Svg => "SVG",
        }
    }
    fn id(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Image => "image",
            Self::Svg => "svg",
        }
    }
    fn from_id(s: &str) -> Self {
        match s {
            "image" => Self::Image,
            "svg" => Self::Svg,
            _ => Self::Text,
        }
    }
}

/// PDF built-in fonts: vector text, zero embedding, every reader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkFont {
    HelveticaBold,
    Helvetica,
    Times,
    Courier,
}
impl MarkFont {
    pub const ALL: [Self; 4] = [
        Self::HelveticaBold,
        Self::Helvetica,
        Self::Times,
        Self::Courier,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::HelveticaBold => "Helvetica Bold",
            Self::Helvetica => "Helvetica",
            Self::Times => "Times",
            Self::Courier => "Courier",
        }
    }
    fn base_font(self) -> &'static str {
        match self {
            Self::HelveticaBold => "Helvetica-Bold",
            Self::Helvetica => "Helvetica",
            Self::Times => "Times-Roman",
            Self::Courier => "Courier",
        }
    }
    fn id(self) -> &'static str {
        match self {
            Self::HelveticaBold => "hb",
            Self::Helvetica => "h",
            Self::Times => "t",
            Self::Courier => "c",
        }
    }
    fn from_id(s: &str) -> Self {
        match s {
            "h" => Self::Helvetica,
            "t" => Self::Times,
            "c" => Self::Courier,
            _ => Self::HelveticaBold,
        }
    }
    /// Average glyph advance as a fraction of font size, for
    /// centering (built-in AFM averages; close enough on paper).
    fn width_factor(self) -> f32 {
        match self {
            Self::HelveticaBold => 0.60,
            Self::Helvetica => 0.55,
            Self::Times => 0.50,
            Self::Courier => 0.60,
        }
    }
    pub fn text_width(self, text: &str, size_pt: f32) -> f32 {
        text.chars().count() as f32 * size_pt * self.width_factor()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkLayout {
    Center,
    Tile,
}
impl MarkLayout {
    pub fn label(self) -> &'static str {
        match self {
            Self::Center => "Center",
            Self::Tile => "Tile",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WatermarkSettings {
    pub enabled: bool,
    pub kind: WatermarkKind,
    pub text: String,
    pub font: MarkFont,
    pub size_pt: f32,
    pub rotation_deg: f32,
    pub opacity: f32,
    pub color_hex: String,
    pub layout: MarkLayout,
    /// Image/SVG source path (kind decides how it embeds).
    pub file_path: String,
    /// Image/SVG width as a percentage of page width.
    pub file_scale_pct: f32,
    /// True: every page. False: first page only.
    pub all_pages: bool,
}

impl Default for WatermarkSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            kind: WatermarkKind::Text,
            text: "DRAFT".to_string(),
            font: MarkFont::HelveticaBold,
            size_pt: 72.0,
            rotation_deg: -35.0,
            opacity: 0.12,
            color_hex: "#808080".to_string(),
            layout: MarkLayout::Center,
            file_path: String::new(),
            file_scale_pct: 60.0,
            all_pages: true,
        }
    }
}

fn esc(s: &str) -> String {
    s.replace('%', "%25").replace('|', "%7C")
}
fn unesc(s: &str) -> String {
    s.replace("%7C", "|").replace("%25", "%")
}

impl WatermarkSettings {
    pub fn encode(&self) -> String {
        format!(
            "{}|{}|{}|{}|{:.1}|{:.1}|{:.3}|{}|{}|{}|{:.1}|{}",
            self.enabled as u8,
            self.kind.id(),
            esc(&self.text),
            self.font.id(),
            self.size_pt,
            self.rotation_deg,
            self.opacity,
            self.color_hex,
            if self.layout == MarkLayout::Tile {
                1
            } else {
                0
            },
            esc(&self.file_path),
            self.file_scale_pct,
            self.all_pages as u8,
        )
    }
    pub fn decode(s: &str) -> Option<Self> {
        let p: Vec<&str> = s.split('|').collect();
        if p.len() != 12 {
            return None;
        }
        Some(Self {
            enabled: p[0] == "1",
            kind: WatermarkKind::from_id(p[1]),
            text: unesc(p[2]),
            font: MarkFont::from_id(p[3]),
            size_pt: p[4].parse().ok()?,
            rotation_deg: p[5].parse().ok()?,
            opacity: p[6].parse().ok()?,
            color_hex: p[7].to_string(),
            layout: if p[8] == "1" {
                MarkLayout::Tile
            } else {
                MarkLayout::Center
            },
            file_path: unesc(p[9]),
            file_scale_pct: p[10].parse().ok()?,
            all_pages: p[11] == "1",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageNumPosition {
    BottomLeft,
    BottomCenter,
    BottomRight,
    TopLeft,
    TopCenter,
    TopRight,
}
impl PageNumPosition {
    pub const ALL: [Self; 6] = [
        Self::BottomLeft,
        Self::BottomCenter,
        Self::BottomRight,
        Self::TopLeft,
        Self::TopCenter,
        Self::TopRight,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::BottomLeft => "Bottom left",
            Self::BottomCenter => "Bottom center",
            Self::BottomRight => "Bottom right",
            Self::TopLeft => "Top left",
            Self::TopCenter => "Top center",
            Self::TopRight => "Top right",
        }
    }
    fn id(self) -> &'static str {
        match self {
            Self::BottomLeft => "bl",
            Self::BottomCenter => "bc",
            Self::BottomRight => "br",
            Self::TopLeft => "tl",
            Self::TopCenter => "tc",
            Self::TopRight => "tr",
        }
    }
    fn from_id(s: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|p| p.id() == s)
            .unwrap_or(Self::BottomCenter)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageNumFormat {
    Number,
    NumberOfTotal,
    PageNumber,
}
impl PageNumFormat {
    pub const ALL: [Self; 3] = [Self::Number, Self::NumberOfTotal, Self::PageNumber];
    pub fn label(self) -> &'static str {
        match self {
            Self::Number => "1",
            Self::NumberOfTotal => "1 of N",
            Self::PageNumber => "Page 1",
        }
    }
    fn id(self) -> &'static str {
        match self {
            Self::Number => "n",
            Self::NumberOfTotal => "nt",
            Self::PageNumber => "pn",
        }
    }
    fn from_id(s: &str) -> Self {
        match s {
            "nt" => Self::NumberOfTotal,
            "pn" => Self::PageNumber,
            _ => Self::Number,
        }
    }
    pub fn render(self, number: u32, last: u32) -> String {
        match self {
            Self::Number => format!("{number}"),
            Self::NumberOfTotal => format!("{number} of {last}"),
            Self::PageNumber => format!("Page {number}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PageNumberSettings {
    pub enabled: bool,
    pub position: PageNumPosition,
    pub format: PageNumFormat,
    pub start: u32,
    pub skip_first: bool,
    pub size_pt: f32,
    pub color_hex: String,
}

impl Default for PageNumberSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            position: PageNumPosition::BottomCenter,
            format: PageNumFormat::Number,
            start: 1,
            skip_first: false,
            size_pt: 10.0,
            color_hex: "#666666".to_string(),
        }
    }
}

impl PageNumberSettings {
    /// Reserve a safe band for the number: body margin on its side is at
    /// least 20mm, so flowing text can never run under it (the number sits
    /// 28pt from the edge, inside that band).
    pub fn safe_margins_mm(&self, top_mm: f32, bottom_mm: f32) -> (f32, f32) {
        if !self.enabled {
            return (top_mm, bottom_mm);
        }
        match self.position {
            PageNumPosition::BottomLeft
            | PageNumPosition::BottomCenter
            | PageNumPosition::BottomRight => (top_mm, bottom_mm.max(20.0)),
            PageNumPosition::TopLeft | PageNumPosition::TopCenter | PageNumPosition::TopRight => {
                (top_mm.max(20.0), bottom_mm)
            }
        }
    }
    pub fn encode(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}|{:.1}|{}",
            self.enabled as u8,
            self.position.id(),
            self.format.id(),
            self.start,
            self.skip_first as u8,
            self.size_pt,
            self.color_hex,
        )
    }
    pub fn decode(s: &str) -> Option<Self> {
        let p: Vec<&str> = s.split('|').collect();
        if p.len() != 7 {
            return None;
        }
        Some(Self {
            enabled: p[0] == "1",
            position: PageNumPosition::from_id(p[1]),
            format: PageNumFormat::from_id(p[2]),
            start: p[3].parse().ok()?,
            skip_first: p[4] == "1",
            size_pt: p[5].parse().ok()?,
            color_hex: p[6].to_string(),
        })
    }
}

// ---------------------------------------------------------- background

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackgroundPreset {
    None,
    PaperTexture,
    Lined,
    Grid,
    DotGrid,
    AgedParchment,
    DarkSlate,
    MinimalTint,
    Custom,
}
impl BackgroundPreset {
    pub const ALL: [Self; 9] = [
        Self::None,
        Self::PaperTexture,
        Self::Lined,
        Self::Grid,
        Self::DotGrid,
        Self::AgedParchment,
        Self::DarkSlate,
        Self::MinimalTint,
        Self::Custom,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::PaperTexture => "Paper texture",
            Self::Lined => "Notebook lined",
            Self::Grid => "Grid",
            Self::DotGrid => "Dot grid",
            Self::AgedParchment => "Aged parchment",
            Self::DarkSlate => "Dark slate",
            Self::MinimalTint => "Minimal tint",
            Self::Custom => "Custom image / SVG",
        }
    }
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::PaperTexture => "paper",
            Self::Lined => "lined",
            Self::Grid => "grid",
            Self::DotGrid => "dots",
            Self::AgedParchment => "parchment",
            Self::DarkSlate => "slate",
            Self::MinimalTint => "tint",
            Self::Custom => "custom",
        }
    }
    fn from_id(s: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|p| p.id() == s)
            .unwrap_or(Self::None)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackgroundFit {
    Cover,
    Contain,
    Stretch,
}
impl BackgroundFit {
    pub const ALL: [Self; 3] = [Self::Cover, Self::Contain, Self::Stretch];
    pub fn label(self) -> &'static str {
        match self {
            Self::Cover => "Cover",
            Self::Contain => "Contain",
            Self::Stretch => "Stretch",
        }
    }
    fn id(self) -> &'static str {
        match self {
            Self::Cover => "cover",
            Self::Contain => "contain",
            Self::Stretch => "stretch",
        }
    }
    fn from_id(s: &str) -> Self {
        match s {
            "contain" => Self::Contain,
            "stretch" => Self::Stretch,
            _ => Self::Cover,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BackgroundSettings {
    pub preset: BackgroundPreset,
    /// Pattern/line strength multiplier for presets; alpha for custom.
    pub opacity: f32,
    /// Tint colour for MinimalTint (and pattern ink where sensible).
    pub color_hex: String,
    pub file_path: String,
    pub fit: BackgroundFit,
}

impl Default for BackgroundSettings {
    fn default() -> Self {
        Self {
            preset: BackgroundPreset::None,
            opacity: 1.0,
            color_hex: "#f5efe4".to_string(),
            file_path: String::new(),
            fit: BackgroundFit::Cover,
        }
    }
}

impl BackgroundSettings {
    pub fn enabled(&self) -> bool {
        self.preset != BackgroundPreset::None
            && (self.preset != BackgroundPreset::Custom || !self.file_path.trim().is_empty())
    }
    pub fn encode(&self) -> String {
        format!(
            "{}|{:.3}|{}|{}|{}",
            self.preset.id(),
            self.opacity,
            self.color_hex,
            esc(&self.file_path),
            self.fit.id(),
        )
    }
    pub fn decode(s: &str) -> Option<Self> {
        let p: Vec<&str> = s.split('|').collect();
        if p.len() != 5 {
            return None;
        }
        Some(Self {
            preset: BackgroundPreset::from_id(p[0]),
            opacity: p[1].parse().ok()?,
            color_hex: p[2].to_string(),
            file_path: unesc(p[3]),
            fit: BackgroundFit::from_id(p[4]),
        })
    }
}

const SWATCHES: &[(&str, &str)] = &[
    ("Grey", "#808080"),
    ("Slate", "#64748b"),
    ("Coral", "#e85d4a"),
    ("Delft", "#1b3a9c"),
    ("Forest", "#1f5c3a"),
    ("Plum", "#5c2a5e"),
    ("Black", "#111111"),
    ("Cream", "#f5efe4"),
];

pub fn parse_hex(hex: &str) -> (f32, f32, f32) {
    let h = hex.trim().trim_start_matches('#');
    let v = u32::from_str_radix(h, 16).unwrap_or(0x808080);
    (
        ((v >> 16) & 0xff) as f32 / 255.0,
        ((v >> 8) & 0xff) as f32 / 255.0,
        (v & 0xff) as f32 / 255.0,
    )
}

// ------------------------------------------------------------ PDF overlay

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
    Some((
        num(arr.get(2)?)? - num(arr.first()?)?,
        num(arr.get(3)?)? - num(arr.get(1)?)?,
    ))
}

/// Escape text for a PDF literal string (WinAnsi-ish: latin-1 as
/// octal, anything else '?').
fn pdf_text(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '(' | ')' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            c if (' '..='~').contains(&c) => out.push(c),
            c if (c as u32) < 256 => out.push_str(&format!("\\{:03o}", c as u32)),
            _ => out.push('?'),
        }
    }
    out
}

/// A shared XObject (raster image or converted SVG form) plus its
/// natural size in points.
struct PreparedFile {
    id: lopdf::ObjectId,
    w_pt: f32,
    h_pt: f32,
    is_form: bool,
}

fn prepare_file(
    doc: &mut lopdf::Document,
    path: &str,
    svg: bool,
    body_font: &str,
) -> Option<PreparedFile> {
    let bytes = std::fs::read(path).ok()?;
    if svg {
        let text = String::from_utf8_lossy(&bytes);
        let (pdf, w, h) = crate::pdf_export::convert_svg(&text, body_font, "DejaVu Sans Mono")?;
        let (content, resources, w, h) = crate::pdf_export::svg_form_parts(&pdf, w, h, doc)?;
        let mut dict = lopdf::Dictionary::new();
        dict.set("Type", lopdf::Object::Name(b"XObject".to_vec()));
        dict.set("Subtype", lopdf::Object::Name(b"Form".to_vec()));
        dict.set(
            "BBox",
            lopdf::Object::Array(vec![
                lopdf::Object::Real(0.0),
                lopdf::Object::Real(0.0),
                lopdf::Object::Real(f64::from(w)),
                lopdf::Object::Real(f64::from(h)),
            ]),
        );
        dict.set("Resources", resources);
        let id = doc.add_object(lopdf::Object::Stream(
            lopdf::Stream::new(dict, content).with_compression(true),
        ));
        return Some(PreparedFile {
            id,
            w_pt: w,
            h_pt: h,
            is_form: true,
        });
    }
    let img = image::load_from_memory(&bytes).ok()?;
    let rgba = img.to_rgba8();
    let (w, h) = (rgba.width(), rgba.height());
    let has_alpha = rgba.pixels().any(|p| p.0[3] < 250);
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    let mut alpha = Vec::with_capacity((w * h) as usize);
    for p in rgba.pixels() {
        rgb.extend_from_slice(&p.0[..3]);
        alpha.push(p.0[3]);
    }
    let flate = |data: &[u8]| -> Option<Vec<u8>> {
        use std::io::Write as _;
        let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        enc.write_all(data).ok()?;
        enc.finish().ok()
    };
    let mut dict = lopdf::Dictionary::new();
    dict.set("Type", lopdf::Object::Name(b"XObject".to_vec()));
    dict.set("Subtype", lopdf::Object::Name(b"Image".to_vec()));
    dict.set("Width", lopdf::Object::Integer(i64::from(w)));
    dict.set("Height", lopdf::Object::Integer(i64::from(h)));
    dict.set("BitsPerComponent", lopdf::Object::Integer(8));
    dict.set("ColorSpace", lopdf::Object::Name(b"DeviceRGB".to_vec()));
    dict.set("Filter", lopdf::Object::Name(b"FlateDecode".to_vec()));
    if has_alpha {
        let mut smask = lopdf::Dictionary::new();
        smask.set("Type", lopdf::Object::Name(b"XObject".to_vec()));
        smask.set("Subtype", lopdf::Object::Name(b"Image".to_vec()));
        smask.set("Width", lopdf::Object::Integer(i64::from(w)));
        smask.set("Height", lopdf::Object::Integer(i64::from(h)));
        smask.set("BitsPerComponent", lopdf::Object::Integer(8));
        smask.set("ColorSpace", lopdf::Object::Name(b"DeviceGray".to_vec()));
        smask.set("Filter", lopdf::Object::Name(b"FlateDecode".to_vec()));
        let smask_id = doc.add_object(lopdf::Object::Stream(
            lopdf::Stream::new(smask, flate(&alpha)?).with_compression(false),
        ));
        dict.set("SMask", lopdf::Object::Reference(smask_id));
    }
    let id = doc.add_object(lopdf::Object::Stream(
        lopdf::Stream::new(dict, flate(&rgb)?).with_compression(false),
    ));
    Some(PreparedFile {
        id,
        w_pt: w as f32,
        h_pt: h as f32,
        is_form: false,
    })
}

/// Merge ExtGState/font/XObject resources into a page and add a
/// content stream at the front (background/watermark) or back
/// (page numbers) of its Contents.
#[allow(clippy::too_many_arguments)]
fn add_page_stream(
    doc: &mut lopdf::Document,
    page_id: lopdf::ObjectId,
    content: String,
    prepend: bool,
    alphas: &[(&str, f32)],
    fonts: &[(&str, &str)],
    xobjects: &[(&str, lopdf::ObjectId)],
) {
    if content.trim().is_empty() {
        return;
    }
    let mut stream =
        lopdf::Stream::new(lopdf::Dictionary::new(), content.into_bytes()).with_compression(true);
    let _ = stream.compress();
    let stream_id = doc.add_object(lopdf::Object::Stream(stream));

    fn resolve(doc: &lopdf::Document, obj: Option<&lopdf::Object>) -> lopdf::Dictionary {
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
                _ => None,
            };
        }
        found
    };
    let mut resources = resolve(doc, page_resources.as_ref());
    if !alphas.is_empty() {
        let mut ext = resolve(doc, resources.get(b"ExtGState").ok());
        for (name, a) in alphas {
            let mut gs = lopdf::Dictionary::new();
            gs.set("Type", lopdf::Object::Name(b"ExtGState".to_vec()));
            gs.set("ca", lopdf::Object::Real(f64::from(a.clamp(0.0, 1.0))));
            gs.set("CA", lopdf::Object::Real(f64::from(a.clamp(0.0, 1.0))));
            ext.set(*name, lopdf::Object::Dictionary(gs));
        }
        resources.set("ExtGState", lopdf::Object::Dictionary(ext));
    }
    if !fonts.is_empty() {
        let mut dict = resolve(doc, resources.get(b"Font").ok());
        for (name, base) in fonts {
            let mut font = lopdf::Dictionary::new();
            font.set("Type", lopdf::Object::Name(b"Font".to_vec()));
            font.set("Subtype", lopdf::Object::Name(b"Type1".to_vec()));
            font.set("BaseFont", lopdf::Object::Name(base.as_bytes().to_vec()));
            font.set("Encoding", lopdf::Object::Name(b"WinAnsiEncoding".to_vec()));
            dict.set(*name, lopdf::Object::Dictionary(font));
        }
        resources.set("Font", lopdf::Object::Dictionary(dict));
    }
    if !xobjects.is_empty() {
        let mut dict = resolve(doc, resources.get(b"XObject").ok());
        for (name, id) in xobjects {
            dict.set(*name, lopdf::Object::Reference(*id));
        }
        resources.set("XObject", lopdf::Object::Dictionary(dict));
    }
    let Ok(lopdf::Object::Dictionary(page_dict)) = doc.get_object_mut(page_id) else {
        return;
    };
    page_dict.set("Resources", lopdf::Object::Dictionary(resources));
    let new_ref = lopdf::Object::Reference(stream_id);
    match page_dict.get(b"Contents").cloned() {
        Ok(lopdf::Object::Reference(old)) => {
            let arr = if prepend {
                vec![new_ref, lopdf::Object::Reference(old)]
            } else {
                vec![lopdf::Object::Reference(old), new_ref]
            };
            page_dict.set("Contents", lopdf::Object::Array(arr));
        }
        Ok(lopdf::Object::Array(mut arr)) => {
            if prepend {
                arr.insert(0, new_ref);
            } else {
                arr.push(new_ref);
            }
            page_dict.set("Contents", lopdf::Object::Array(arr));
        }
        _ => page_dict.set("Contents", new_ref),
    }
}

// Deterministic speckle for paper/parchment/slate textures.
fn speckle(seed: &mut u64) -> f32 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    (*seed >> 40) as f32 / (1u64 << 24) as f32
}

fn background_ops(
    bg: &BackgroundSettings,
    page_w: f32,
    page_h: f32,
    custom: Option<&PreparedFile>,
) -> String {
    let strength = bg.opacity.clamp(0.05, 1.0);
    let mut out = String::new();
    let fill_rect = |out: &mut String, r: f32, g: f32, b: f32| {
        out.push_str(&format!(
            "q /BgGS gs {r:.3} {g:.3} {b:.3} rg 0 0 {page_w:.1} {page_h:.1} re f Q\n"
        ));
    };
    match bg.preset {
        BackgroundPreset::None => {}
        BackgroundPreset::Custom => {
            if let Some(file) = custom {
                let (tw, th) = match bg.fit {
                    BackgroundFit::Stretch => (page_w, page_h),
                    BackgroundFit::Cover | BackgroundFit::Contain => {
                        let s = if bg.fit == BackgroundFit::Cover {
                            (page_w / file.w_pt).max(page_h / file.h_pt)
                        } else {
                            (page_w / file.w_pt).min(page_h / file.h_pt)
                        };
                        (file.w_pt * s, file.h_pt * s)
                    }
                };
                let x = (page_w - tw) / 2.0;
                let y = (page_h - th) / 2.0;
                if file.is_form {
                    let s = tw / file.w_pt;
                    out.push_str(&format!(
                        "q /BgGS gs {s:.4} 0 0 {s:.4} {x:.1} {y:.1} cm /BgImg Do Q\n"
                    ));
                } else {
                    out.push_str(&format!(
                        "q /BgGS gs {tw:.1} 0 0 {th:.1} {x:.1} {y:.1} cm /BgImg Do Q\n"
                    ));
                }
            }
        }
        BackgroundPreset::MinimalTint => {
            let (r, g, b) = parse_hex(&bg.color_hex);
            // Opacity blends the tint toward white paper.
            let mix = |c: f32| 1.0 - (1.0 - c) * strength;
            out.push_str(&format!(
                "q {:.3} {:.3} {:.3} rg 0 0 {page_w:.1} {page_h:.1} re f Q\n",
                mix(r),
                mix(g),
                mix(b)
            ));
        }
        BackgroundPreset::DarkSlate => {
            let (r, g, b) = (0.13, 0.15, 0.18);
            let mix = |c: f32| 1.0 - (1.0 - c) * strength;
            out.push_str(&format!(
                "q {:.3} {:.3} {:.3} rg 0 0 {page_w:.1} {page_h:.1} re f Q\n",
                mix(r),
                mix(g),
                mix(b)
            ));
            let mut seed = 0x51a7e_u64;
            out.push_str("q /BgGS gs 0.75 0.80 0.88 rg\n");
            for _ in 0..500 {
                let x = speckle(&mut seed) * page_w;
                let y = speckle(&mut seed) * page_h;
                let s = 0.5 + speckle(&mut seed) * 0.9;
                out.push_str(&format!("{x:.1} {y:.1} {s:.2} {s:.2} re f\n"));
            }
            out.push_str("Q\n");
        }
        BackgroundPreset::PaperTexture | BackgroundPreset::AgedParchment => {
            let aged = bg.preset == BackgroundPreset::AgedParchment;
            let (r, g, b) = if aged {
                (0.94, 0.87, 0.70)
            } else {
                (0.985, 0.975, 0.95)
            };
            let mix = |c: f32| 1.0 - (1.0 - c) * strength;
            out.push_str(&format!(
                "q {:.3} {:.3} {:.3} rg 0 0 {page_w:.1} {page_h:.1} re f Q\n",
                mix(r),
                mix(g),
                mix(b)
            ));
            // Fibre speckle, two tones.
            let mut seed = if aged { 0x9a7c_u64 } else { 0x9a9e_u64 };
            for (tone, count) in [((0.72, 0.62, 0.45), 700), ((1.0, 0.99, 0.96), 500)] {
                out.push_str(&format!(
                    "q /BgGS gs {:.3} {:.3} {:.3} rg\n",
                    tone.0, tone.1, tone.2
                ));
                for _ in 0..count {
                    let x = speckle(&mut seed) * page_w;
                    let y = speckle(&mut seed) * page_h;
                    let w = 0.6 + speckle(&mut seed) * 2.2;
                    let h = 0.4 + speckle(&mut seed) * 0.7;
                    out.push_str(&format!("{x:.1} {y:.1} {w:.2} {h:.2} re f\n"));
                }
                out.push_str("Q\n");
            }
            if aged {
                // Edge vignette: stacked translucent border bands.
                for i in 0..8 {
                    let inset = i as f32 * 6.0;
                    out.push_str(&format!(
                        "q /BgGS gs 0.78 0.66 0.47 RG 6 w {:.1} {:.1} {:.1} {:.1} re S Q\n",
                        inset + 3.5,
                        inset + 3.5,
                        page_w - inset * 2.0 - 7.0,
                        page_h - inset * 2.0 - 7.0
                    ));
                }
            }
        }
        BackgroundPreset::Lined => {
            fill_rect(&mut out, 0.995, 0.99, 0.97);
            let step = 24.0;
            out.push_str("q /BgGS gs 0.62 0.72 0.88 RG 0.6 w\n");
            let mut y = page_h - 64.0;
            while y > 40.0 {
                out.push_str(&format!("36 {y:.1} m {:.1} {y:.1} l S\n", page_w - 36.0));
                y -= step;
            }
            // Margin rule.
            out.push_str(&format!(
                "0.90 0.55 0.50 RG 0.8 w 72 36 m 72 {:.1} l S\nQ\n",
                page_h - 36.0
            ));
        }
        BackgroundPreset::Grid => {
            fill_rect(&mut out, 0.995, 0.99, 0.97);
            let step = 18.0;
            out.push_str("q /BgGS gs 0.68 0.76 0.88 RG 0.45 w\n");
            let mut x = step;
            while x < page_w {
                out.push_str(&format!("{x:.1} 0 m {x:.1} {page_h:.1} l S\n"));
                x += step;
            }
            let mut y = step;
            while y < page_h {
                out.push_str(&format!("0 {y:.1} m {page_w:.1} {y:.1} l S\n"));
                y += step;
            }
            out.push_str("Q\n");
        }
        BackgroundPreset::DotGrid => {
            fill_rect(&mut out, 0.995, 0.99, 0.97);
            let step = 18.0;
            out.push_str("q /BgGS gs 0.45 0.52 0.65 rg\n");
            let mut x = step;
            while x < page_w {
                let mut y = step;
                while y < page_h {
                    out.push_str(&format!("{:.1} {:.1} 1.7 1.7 re f\n", x - 0.85, y - 0.85));
                    y += step;
                }
                x += step;
            }
            out.push_str("Q\n");
        }
    }
    out
}

fn watermark_ops(
    wm: &WatermarkSettings,
    page_w: f32,
    page_h: f32,
    file: Option<&PreparedFile>,
) -> String {
    let rad = wm.rotation_deg.to_radians();
    let (cos, sin) = (rad.cos(), rad.sin());
    let centers: Vec<(f32, f32)> = match wm.layout {
        MarkLayout::Center => vec![(page_w / 2.0, page_h / 2.0)],
        MarkLayout::Tile => {
            let (step_x, step_y) = match wm.kind {
                WatermarkKind::Text => (
                    wm.font.text_width(&wm.text, wm.size_pt) + 90.0,
                    wm.size_pt * 2.6 + 50.0,
                ),
                WatermarkKind::Image | WatermarkKind::Svg => {
                    let w = page_w * wm.file_scale_pct / 100.0;
                    (w + 50.0, w * 0.75 + 50.0)
                }
            };
            let mut v = Vec::new();
            let mut y = step_y / 2.0;
            let mut row = 0;
            while y < page_h + step_y / 2.0 {
                let offset = if row % 2 == 1 { step_x / 2.0 } else { 0.0 };
                let mut x = step_x / 2.0 - offset;
                while x < page_w + step_x / 2.0 {
                    v.push((x, y));
                    x += step_x.max(40.0);
                }
                y += step_y.max(40.0);
                row += 1;
            }
            v
        }
    };
    let mut out = String::new();
    for (cx, cy) in centers {
        match wm.kind {
            WatermarkKind::Text => {
                if wm.text.trim().is_empty() {
                    continue;
                }
                let (r, g, b) = parse_hex(&wm.color_hex);
                let w = wm.font.text_width(&wm.text, wm.size_pt);
                // Bake the centering offset into Tm: Td after a
                // rotated Tm does not land where it reads.
                let (ox, oy) = (w / 2.0, wm.size_pt * 0.35);
                let ex = cx - (cos * ox - sin * oy);
                let ey = cy - (sin * ox + cos * oy);
                out.push_str(&format!(
                    "q /WmGS gs {r:.3} {g:.3} {b:.3} rg BT /WmFont {:.1} Tf {cos:.4} {sin:.4} {:.4} {cos:.4} {ex:.1} {ey:.1} Tm ({}) Tj ET Q\n",
                    wm.size_pt,
                    -sin,
                    pdf_text(&wm.text)
                ));
            }
            WatermarkKind::Image | WatermarkKind::Svg => {
                let Some(file) = file else { continue };
                let tw = page_w * wm.file_scale_pct.clamp(5.0, 200.0) / 100.0;
                let th = tw * file.h_pt / file.w_pt.max(1.0);
                if file.is_form {
                    let s = tw / file.w_pt.max(1.0);
                    out.push_str(&format!(
                        "q /WmGS gs {cos:.4} {sin:.4} {:.4} {cos:.4} {cx:.1} {cy:.1} cm {s:.4} 0 0 {s:.4} {:.1} {:.1} cm /WmImg Do Q\n",
                        -sin,
                        -tw / 2.0,
                        -th / 2.0
                    ));
                } else {
                    out.push_str(&format!(
                        "q /WmGS gs {cos:.4} {sin:.4} {:.4} {cos:.4} {cx:.1} {cy:.1} cm {tw:.1} 0 0 {th:.1} {:.1} {:.1} cm /WmImg Do Q\n",
                        -sin,
                        -tw / 2.0,
                        -th / 2.0
                    ));
                }
            }
        }
    }
    out
}

fn page_number_ops(
    pn: &PageNumberSettings,
    page_w: f32,
    page_h: f32,
    number: u32,
    last: u32,
) -> String {
    let text = pn.format.render(number, last);
    let (r, g, b) = parse_hex(&pn.color_hex);
    let w = MarkFont::Helvetica.text_width(&text, pn.size_pt);
    let margin = 28.0;
    let x = match pn.position {
        PageNumPosition::BottomLeft | PageNumPosition::TopLeft => margin,
        PageNumPosition::BottomCenter | PageNumPosition::TopCenter => (page_w - w) / 2.0,
        PageNumPosition::BottomRight | PageNumPosition::TopRight => page_w - margin - w,
    };
    let y = match pn.position {
        PageNumPosition::BottomLeft
        | PageNumPosition::BottomCenter
        | PageNumPosition::BottomRight => margin,
        PageNumPosition::TopLeft | PageNumPosition::TopCenter | PageNumPosition::TopRight => {
            page_h - margin
        }
    };
    format!(
        "q {r:.3} {g:.3} {b:.3} rg BT /PnFont {:.1} Tf {x:.1} {y:.1} Td ({}) Tj ET Q\n",
        pn.size_pt,
        pdf_text(&text)
    )
}

/// Draw background + watermark under, and page numbers over, every
/// page of an already-built PDF. Any piece may be None/disabled.
pub fn overlay_pdf(
    doc: &mut lopdf::Document,
    background: Option<&BackgroundSettings>,
    watermark: Option<&WatermarkSettings>,
    page_numbers: Option<&PageNumberSettings>,
    body_font: &str,
) {
    let bg = background.filter(|b| b.enabled());
    let wm = watermark.filter(|w| w.enabled);
    let pn = page_numbers.filter(|p| p.enabled);
    if bg.is_none() && wm.is_none() && pn.is_none() {
        return;
    }
    let bg_file = bg.and_then(|b| {
        (b.preset == BackgroundPreset::Custom).then(|| {
            let svg = b.file_path.to_lowercase().ends_with(".svg");
            prepare_file(doc, &b.file_path, svg, body_font)
        })?
    });
    let wm_file = wm.and_then(|w| match w.kind {
        WatermarkKind::Text => None,
        WatermarkKind::Image => prepare_file(doc, &w.file_path, false, body_font),
        WatermarkKind::Svg => prepare_file(doc, &w.file_path, true, body_font),
    });
    let pages: Vec<(u32, lopdf::ObjectId)> = doc.get_pages().into_iter().collect();
    let total = pages.len() as u32;
    for (index, (_, page_id)) in pages.iter().enumerate() {
        let Some((page_w, page_h)) = media_box(doc, *page_id) else {
            continue;
        };
        // Background first, watermark over it, both under content:
        // one prepended stream keeps the order exact.
        let mut under = String::new();
        if let Some(b) = bg {
            under.push_str(&background_ops(b, page_w, page_h, bg_file.as_ref()));
        }
        if let Some(w) = wm {
            if w.all_pages || index == 0 {
                under.push_str(&watermark_ops(w, page_w, page_h, wm_file.as_ref()));
            }
        }
        if !under.is_empty() {
            // Two alpha states (bg strength, wm opacity): register
            // both by adding the stream twice-resource merge. The
            // bg ops reference /BgGS, wm ops /WmGS.
            let mut alphas: Vec<(&str, f32)> = Vec::new();
            if let Some(b) = bg {
                alphas.push((
                    "BgGS",
                    if b.preset == BackgroundPreset::Custom {
                        b.opacity
                    } else {
                        (b.opacity * 0.55).clamp(0.02, 0.9)
                    },
                ));
            }
            if let Some(w) = wm {
                alphas.push(("WmGS", w.opacity));
            }
            let fonts: Vec<(&str, &str)> = wm
                .map(|w| ("WmFont", w.font.base_font()))
                .into_iter()
                .collect();
            let xobjects: Vec<(&str, lopdf::ObjectId)> = [
                ("BgImg", bg_file.as_ref().map(|f| f.id)),
                ("WmImg", wm_file.as_ref().map(|f| f.id)),
            ]
            .into_iter()
            .filter_map(|(n, id)| id.map(|id| (n, id)))
            .collect();
            add_page_stream(doc, *page_id, under, true, &alphas, &fonts, &xobjects);
        }
        if let Some(p) = pn {
            if !(p.skip_first && index == 0) {
                let number = p.start + index as u32;
                let last = p.start + total.saturating_sub(1);
                let ops = page_number_ops(p, page_w, page_h, number, last);
                add_page_stream(
                    doc,
                    *page_id,
                    ops,
                    false,
                    &[],
                    &[("PnFont", MarkFont::Helvetica.base_font())],
                    &[],
                );
            }
        }
    }
}

// ------------------------------------------------------------------- tab UI

fn card(theme: &Theme, title: &str) -> gpui::Div {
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
}

fn note(theme: &Theme, text: &str) -> gpui::Div {
    gpui::div()
        .text_size(crate::ui_tokens::TEXT_LABEL)
        .text_color(theme.text_faint)
        .child(text.to_string())
}

fn toggle(
    theme: &Theme,
    label: &str,
    on: bool,
    id: &'static str,
    apply: impl Fn(&mut PdfExportState) + 'static,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let hover = theme.element_hover;
    stack::row()
        .items_center()
        .gap(px(theme::layout::space_8()))
        .child(
            gpui::div()
                .id(SharedString::from(format!("wm-toggle-{id}")))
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
                    apply(this.pdf_export_state_mut());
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

fn chip(
    theme: &Theme,
    label: &str,
    active: bool,
    id: String,
    apply: impl Fn(&mut PdfExportState) + 'static,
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
            apply(this.pdf_export_state_mut());
            this.persist_settings(cx);
            cx.notify();
        }))
        .into_any_element()
}

fn slider(
    theme: &Theme,
    label: &str,
    value: f32,
    min: f32,
    max: f32,
    format: impl Fn(f32) -> String,
    id: &'static str,
    apply: impl Fn(&mut PdfExportState, f32) + Clone + 'static,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let fraction = ((value - min) / (max - min)).clamp(0.0, 1.0);
    let slider_id: gpui::ElementId = SharedString::from(format!("wm-slider-{id}")).into();
    let el = theme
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
                apply(this.pdf_export_state_mut(), v);
                this.persist_settings(cx);
                cx.notify();
            }
        }));
    stack::row()
        .items_center()
        .gap(px(theme::layout::space_10()))
        .child(
            gpui::div()
                .w(px(theme::layout::WIDTH_104))
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(label.to_string()),
        )
        .child(el)
        .child(
            gpui::div()
                .w(px(theme::layout::WIDTH_56))
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_faint)
                .child(format(value)),
        )
        .into_any_element()
}

fn swatches(
    theme: &Theme,
    current: &str,
    id_prefix: &'static str,
    apply: impl Fn(&mut PdfExportState, String) + Clone + 'static,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let mut row = gpui::div()
        .flex()
        .flex_wrap()
        .gap(px(theme::layout::space_6()));
    for (name, hex) in SWATCHES {
        let (r, g, b) = parse_hex(hex);
        let active = current.eq_ignore_ascii_case(hex);
        let hex_owned = hex.to_string();
        let apply = apply.clone();
        row = row.child(
            gpui::div()
                .id(SharedString::from(format!("{id_prefix}-{name}")))
                .w(px(theme::layout::WIDTH_26))
                .h(px(theme::layout::HEIGHT_26))
                .rounded(px(theme::layout::RADIUS_PILL))
                .bg(gpui::rgb(
                    ((r * 255.0) as u32) << 16 | ((g * 255.0) as u32) << 8 | (b * 255.0) as u32,
                ))
                .border_2()
                .border_color(if active { theme.accent } else { theme.border })
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    apply(this.pdf_export_state_mut(), hex_owned.clone());
                    this.persist_settings(cx);
                    cx.notify();
                })),
        );
    }
    row.into_any_element()
}

fn pick_file_button(
    theme: &Theme,
    label: &str,
    id: &'static str,
    target: &'static str,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let hover = theme.element_hover;
    gpui::div()
        .id(SharedString::from(format!("wm-pick-{id}")))
        .px(px(theme::layout::space_10()))
        .py(px(theme::layout::space_6()))
        .rounded(px(theme::corner::radius(7.0)))
        .bg(theme.surface)
        .border_1()
        .border_color(theme.border)
        .text_size(crate::ui_tokens::TEXT_LABEL)
        .text_color(theme.text)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(label.to_string())
        .on_click(cx.listener(move |_this, _, _, cx| {
            let receiver = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Choose image or SVG".into()),
            });
            cx.spawn(async move |this, cx| {
                let Ok(Ok(Some(paths))) = receiver.await else {
                    return;
                };
                let Some(path) = paths.into_iter().next() else {
                    return;
                };
                this.update(cx, |this, cx| {
                    let st = this.pdf_export_state_mut();
                    let path_str = path.to_string_lossy().to_string();
                    let is_svg = path_str.to_lowercase().ends_with(".svg");
                    match target {
                        "watermark" => {
                            st.watermark.file_path = path_str;
                            st.watermark.kind = if is_svg {
                                WatermarkKind::Svg
                            } else {
                                WatermarkKind::Image
                            };
                            st.watermark.enabled = true;
                        }
                        _ => {
                            st.background.file_path = path_str;
                            st.background.preset = BackgroundPreset::Custom;
                        }
                    }
                    this.persist_settings(cx);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }))
        .into_any_element()
}

fn file_name(path: &str) -> String {
    if path.trim().is_empty() {
        "No file chosen".to_string()
    } else {
        PathBuf::from(path)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| path.to_string())
    }
}

/// Live paper preview: background preset, watermark and page
/// number composed like the exported page (ruled text lines on
/// top of background/watermark, page number over everything).
fn preview(st: &PdfExportState, theme: &Theme) -> AnyElement {
    let bg = &st.background;
    let wm = &st.watermark;
    let pn = &st.page_numbers;
    let (pw, ph) = (196.0f32, 278.0f32);
    let scale = pw / 595.0;

    let mut paper = gpui::div()
        .relative()
        .w(px(pw))
        .h(px(ph))
        .flex_none()
        .rounded(px(theme::corner::radius(6.0)))
        .border_1()
        .border_color(theme.border)
        .bg(gpui::white())
        .overflow_hidden();

    // Background layer.
    match bg.preset {
        BackgroundPreset::None => {}
        BackgroundPreset::Custom => {
            if !bg.file_path.trim().is_empty() && !bg.file_path.to_lowercase().ends_with(".svg") {
                paper = paper.child(
                    gpui::img(PathBuf::from(&bg.file_path))
                        .absolute()
                        .inset_0()
                        .size_full()
                        .object_fit(match bg.fit {
                            BackgroundFit::Cover => gpui::ObjectFit::Cover,
                            BackgroundFit::Contain => gpui::ObjectFit::Contain,
                            BackgroundFit::Stretch => gpui::ObjectFit::Fill,
                        })
                        .opacity(bg.opacity.clamp(0.05, 1.0)),
                );
            } else if !bg.file_path.trim().is_empty() {
                paper = paper.child(
                    gpui::div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(crate::ui_tokens::TEXT_LABEL)
                        .text_color(theme.text_faint)
                        .child(format!("SVG: {}", file_name(&bg.file_path))),
                );
            }
        }
        preset @ (BackgroundPreset::PaperTexture
        | BackgroundPreset::Lined
        | BackgroundPreset::Grid
        | BackgroundPreset::DotGrid
        | BackgroundPreset::AgedParchment
        | BackgroundPreset::DarkSlate
        | BackgroundPreset::MinimalTint) => {
            let (r, g, b) = match preset {
                BackgroundPreset::DarkSlate => (0.13, 0.15, 0.18),
                BackgroundPreset::AgedParchment => (0.94, 0.87, 0.70),
                BackgroundPreset::PaperTexture => (0.985, 0.975, 0.95),
                BackgroundPreset::MinimalTint => parse_hex(&bg.color_hex),
                BackgroundPreset::None
                | BackgroundPreset::Lined
                | BackgroundPreset::Grid
                | BackgroundPreset::DotGrid
                | BackgroundPreset::Custom => (0.995, 0.99, 0.97),
            };
            let mix = |c: f32| 1.0 - (1.0 - c) * bg.opacity.clamp(0.05, 1.0);
            paper = paper.child(gpui::div().absolute().inset_0().bg(gpui::rgb(
                ((mix(r) * 255.0) as u32) << 16
                    | ((mix(g) * 255.0) as u32) << 8
                    | (mix(b) * 255.0) as u32,
            )));
            // Pattern lines/dots.
            let line_color = gpui::rgba(0x7d94c466);
            match preset {
                BackgroundPreset::Lined => {
                    let mut y = 28.0;
                    while y < ph - 14.0 {
                        paper = paper.child(
                            gpui::div()
                                .absolute()
                                .left(px(theme::layout::space_12()))
                                .right(px(theme::layout::space_12()))
                                .top(px(y))
                                .h(px(theme::layout::HEIGHT_1))
                                .bg(line_color),
                        );
                        y += 24.0 * scale * 2.4;
                    }
                    paper = paper.child(
                        gpui::div()
                            .absolute()
                            .left(px(theme::layout::space_24()))
                            .top(px(theme::layout::space_10()))
                            .bottom(px(theme::layout::space_10()))
                            .w(px(theme::layout::WIDTH_1))
                            .bg(gpui::rgba(0xe08a8066)),
                    );
                }
                BackgroundPreset::Grid => {
                    let step = 18.0 * scale * 2.4;
                    let mut x = step;
                    while x < pw {
                        paper = paper.child(
                            gpui::div()
                                .absolute()
                                .left(px(x))
                                .top(px(theme::layout::space_0()))
                                .bottom(px(theme::layout::space_0()))
                                .w(px(theme::layout::WIDTH_1))
                                .bg(line_color),
                        );
                        x += step;
                    }
                    let mut y = step;
                    while y < ph {
                        paper = paper.child(
                            gpui::div()
                                .absolute()
                                .left(px(theme::layout::space_0()))
                                .right(px(theme::layout::space_0()))
                                .top(px(y))
                                .h(px(theme::layout::HEIGHT_1))
                                .bg(line_color),
                        );
                        y += step;
                    }
                }
                BackgroundPreset::DotGrid => {
                    let step = 18.0 * scale * 2.4;
                    let mut x = step;
                    while x < pw {
                        let mut y = step;
                        while y < ph {
                            paper = paper.child(
                                gpui::div()
                                    .absolute()
                                    .left(px(x - 1.0))
                                    .top(px(y - 1.0))
                                    .w(px(theme::layout::WIDTH_2))
                                    .h(px(theme::layout::HEIGHT_2))
                                    .rounded(px(theme::layout::RADIUS_PILL))
                                    .bg(gpui::rgba(0x73859e99)),
                            );
                            y += step;
                        }
                        x += step;
                    }
                }
                BackgroundPreset::None
                | BackgroundPreset::PaperTexture
                | BackgroundPreset::AgedParchment
                | BackgroundPreset::DarkSlate
                | BackgroundPreset::MinimalTint
                | BackgroundPreset::Custom => {}
            }
        }
    }

    // Watermark layer (under the ruled text).
    if wm.enabled {
        match wm.kind {
            WatermarkKind::Text => {
                if !wm.text.trim().is_empty() {
                    let (r, g, b) = parse_hex(&wm.color_hex);
                    let size = (wm.size_pt * scale).clamp(8.0, 64.0);
                    let centers: Vec<(f32, f32)> = match wm.layout {
                        MarkLayout::Center => vec![(pw / 2.0, ph / 2.0)],
                        MarkLayout::Tile => {
                            let mut v = Vec::new();
                            for row in 0..4 {
                                for col in 0..2 {
                                    v.push((
                                        pw * (0.28 + col as f32 * 0.48),
                                        ph * (0.16 + row as f32 * 0.24),
                                    ));
                                }
                            }
                            v
                        }
                    };
                    // gpui has no rotated div text; the preview
                    // shows text/size/opacity/placement, rotation
                    // applies in the exported PDF.
                    for (cx, cy) in centers {
                        paper = paper.child(
                            gpui::div()
                                .absolute()
                                .left(px(cx - pw / 2.0))
                                .top(px(cy - size / 2.0))
                                .w(px(pw))
                                .text_center()
                                .text_size(px(size))
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(gpui::rgba(
                                    ((r * 255.0) as u32) << 24
                                        | ((g * 255.0) as u32) << 16
                                        | ((b * 255.0) as u32) << 8
                                        | (wm.opacity.clamp(0.18, 1.0) * 255.0) as u32,
                                ))
                                .child(wm.text.clone()),
                        );
                    }
                }
            }
            WatermarkKind::Image => {
                if !wm.file_path.trim().is_empty() {
                    let w = pw * wm.file_scale_pct.clamp(5.0, 200.0) / 100.0;
                    paper = paper.child(
                        gpui::img(PathBuf::from(&wm.file_path))
                            .absolute()
                            .left(px((pw - w) / 2.0))
                            .top(px(ph / 2.0 - w / 3.0))
                            .w(px(w))
                            .opacity(wm.opacity.clamp(0.0, 1.0)),
                    );
                }
            }
            WatermarkKind::Svg => {
                if !wm.file_path.trim().is_empty() {
                    paper = paper.child(
                        gpui::div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(crate::ui_tokens::TEXT_LABEL)
                            .text_color(theme.text_faint)
                            .child(format!("SVG: {}", file_name(&wm.file_path))),
                    );
                }
            }
        }
    }

    // Ruled text lines over background + watermark.
    let dark = bg.preset == BackgroundPreset::DarkSlate;
    let rule = if dark {
        gpui::rgba(0xd8dee855)
    } else {
        gpui::rgba(0x9aa3b255)
    };
    let mut y = 30.0;
    while y < ph - 22.0 {
        paper = paper.child(
            gpui::div()
                .absolute()
                .left(px(theme::layout::space_20()))
                .right(px(theme::layout::space_18()))
                .top(px(y))
                .h(px(theme::layout::HEIGHT_2_4))
                .rounded(px(theme::layout::RADIUS_1))
                .bg(rule),
        );
        y += 13.0;
    }

    // Page number over everything.
    if pn.enabled && !pn.skip_first {
        let text = pn.format.render(pn.start, pn.start + 11);
        let (r, g, b) = parse_hex(&pn.color_hex);
        let size = (pn.size_pt * scale * 2.2).clamp(7.0, 20.0);
        let mut el = gpui::div()
            .absolute()
            .text_size(px(size))
            .text_color(gpui::rgb(
                ((r * 255.0) as u32) << 16 | ((g * 255.0) as u32) << 8 | (b * 255.0) as u32,
            ))
            .child(text);
        el = match pn.position {
            PageNumPosition::BottomLeft => el
                .left(px(theme::layout::space_12()))
                .bottom(px(theme::layout::space_10())),
            PageNumPosition::BottomCenter => el
                .left(px(theme::layout::space_0()))
                .right(px(theme::layout::space_0()))
                .bottom(px(theme::layout::space_10()))
                .text_center(),
            PageNumPosition::BottomRight => el
                .right(px(theme::layout::space_12()))
                .bottom(px(theme::layout::space_10())),
            PageNumPosition::TopLeft => el
                .left(px(theme::layout::space_12()))
                .top(px(theme::layout::space_10())),
            PageNumPosition::TopCenter => el
                .left(px(theme::layout::space_0()))
                .right(px(theme::layout::space_0()))
                .top(px(theme::layout::space_10()))
                .text_center(),
            PageNumPosition::TopRight => el
                .right(px(theme::layout::space_12()))
                .top(px(theme::layout::space_10())),
        };
        paper = paper.child(el);
    }

    paper.into_any_element()
}

pub fn render_tab(st: &PdfExportState, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let wm = &st.watermark;
    let pn = &st.page_numbers;
    let bg = &st.background;

    // ---- background card
    let mut preset_row = gpui::div()
        .flex()
        .flex_wrap()
        .gap(px(theme::layout::space_6()));
    for preset in BackgroundPreset::ALL {
        preset_row = preset_row.child(chip(
            theme,
            preset.label(),
            bg.preset == preset,
            format!("bg-preset-{}", preset.id()),
            move |s| s.background.preset = preset,
            cx,
        ));
    }
    let mut bg_card = card(theme, "Page background")
        .child(note(
            theme,
            "Add a paper texture or pattern behind your pages.",
        ))
        .child(preset_row)
        .child(
            stack::row()
                .gap(px(theme::layout::space_6()))
                .child(chip(
                    theme,
                    if bg.enabled() {
                        "Turn off background"
                    } else {
                        "Background off (None)"
                    },
                    !bg.enabled(),
                    "bg-turn-off".to_string(),
                    |s| s.background.preset = BackgroundPreset::None,
                    cx,
                ))
                .child(chip(
                    theme,
                    if st.decorations_on() {
                        "Turn all decorations off"
                    } else {
                        "All decorations off"
                    },
                    !st.decorations_on(),
                    "pdf-decorations-turn-all-off".to_string(),
                    |s| s.turn_off_decorations(),
                    cx,
                )),
        )
        .child(slider(
            theme,
            "Strength / opacity",
            bg.opacity,
            0.05,
            1.0,
            |v| format!("{:.0}%", v * 100.0),
            "bg-opacity",
            |s, v| s.background.opacity = v,
            cx,
        ));
    if bg.preset == BackgroundPreset::MinimalTint {
        bg_card = bg_card.child(note(theme, "Tint colour")).child(swatches(
            theme,
            &bg.color_hex,
            "bg-swatch",
            |s, hex| s.background.color_hex = hex,
            cx,
        ));
    }
    if bg.preset == BackgroundPreset::Custom {
        let mut fit_row = gpui::div()
            .flex()
            .flex_wrap()
            .gap(px(theme::layout::space_6()));
        for fit in BackgroundFit::ALL {
            fit_row = fit_row.child(chip(
                theme,
                fit.label(),
                bg.fit == fit,
                format!("bg-fit-{}", fit.id()),
                move |s| s.background.fit = fit,
                cx,
            ));
        }
        bg_card = bg_card
            .child(
                stack::row()
                    .items_center()
                    .gap(px(theme::layout::space_8()))
                    .child(pick_file_button(
                        theme,
                        "Choose image / SVG…",
                        "bg",
                        "background",
                        cx,
                    ))
                    .child(note(theme, &file_name(&bg.file_path))),
            )
            .child(fit_row);
    }
    if bg.preset == BackgroundPreset::DarkSlate {
        bg_card = bg_card.child(note(
            theme,
            "Dark slate sits under the normal dark text — pair it with a light-text theme or keep strength low.",
        ));
    }

    // ---- watermark card
    let mut kind_row = gpui::div()
        .flex()
        .flex_wrap()
        .gap(px(theme::layout::space_6()));
    for kind in WatermarkKind::ALL {
        kind_row = kind_row.child(chip(
            theme,
            kind.label(),
            wm.kind == kind,
            format!("wm-kind-{}", kind.id()),
            move |s| s.watermark.kind = kind,
            cx,
        ));
    }
    let mut wm_card = card(theme, "Watermark")
        .child(toggle(
            theme,
            "Watermark behind the text",
            wm.enabled,
            "enabled",
            |s| s.watermark.enabled = !s.watermark.enabled,
            cx,
        ))
        .child(stack::row().child(chip(
            theme,
            if wm.enabled {
                "Turn off watermark"
            } else {
                "Watermark off"
            },
            !wm.enabled,
            "wm-turn-off".to_string(),
            |s| s.watermark.enabled = false,
            cx,
        )))
        .child(kind_row);
    match wm.kind {
        WatermarkKind::Text => {
            let mut font_row = gpui::div()
                .flex()
                .flex_wrap()
                .gap(px(theme::layout::space_6()));
            for font in MarkFont::ALL {
                font_row = font_row.child(chip(
                    theme,
                    font.label(),
                    wm.font == font,
                    format!("wm-font-{}", font.id()),
                    move |s| s.watermark.font = font,
                    cx,
                ));
            }
            wm_card = wm_card
                .child(st.watermark_text.clone())
                .child(font_row)
                .child(slider(
                    theme,
                    "Size",
                    wm.size_pt,
                    12.0,
                    160.0,
                    |v| format!("{v:.0} pt"),
                    "wm-size",
                    |s, v| s.watermark.size_pt = v,
                    cx,
                ))
                .child(note(theme, "Colour"))
                .child(swatches(
                    theme,
                    &wm.color_hex,
                    "wm-swatch",
                    |s, hex| s.watermark.color_hex = hex,
                    cx,
                ));
        }
        WatermarkKind::Image | WatermarkKind::Svg => {
            wm_card = wm_card
                .child(
                    stack::row()
                        .items_center()
                        .gap(px(theme::layout::space_8()))
                        .child(pick_file_button(
                            theme,
                            "Choose file…",
                            "wm",
                            "watermark",
                            cx,
                        ))
                        .child(note(theme, &file_name(&wm.file_path))),
                )
                .child(slider(
                    theme,
                    "Width",
                    wm.file_scale_pct,
                    10.0,
                    150.0,
                    |v| format!("{v:.0}% of page"),
                    "wm-scale",
                    |s, v| s.watermark.file_scale_pct = v,
                    cx,
                ))
                .child(note(
                    theme,
                    if wm.kind == WatermarkKind::Svg {
                        "Images stay sharp and keep their transparency."
                    } else {
                        "Raster images embed once, shared by every page, transparency kept."
                    },
                ));
        }
    }
    let mut layout_row = gpui::div()
        .flex()
        .flex_wrap()
        .gap(px(theme::layout::space_6()));
    for layout in [MarkLayout::Center, MarkLayout::Tile] {
        layout_row = layout_row.child(chip(
            theme,
            layout.label(),
            wm.layout == layout,
            format!("wm-layout-{}", layout.label()),
            move |s| s.watermark.layout = layout,
            cx,
        ));
    }
    wm_card = wm_card
        .child(layout_row)
        .child(slider(
            theme,
            "Rotation",
            wm.rotation_deg,
            -90.0,
            90.0,
            |v| format!("{v:.0}°"),
            "wm-rotation",
            |s, v| s.watermark.rotation_deg = v,
            cx,
        ))
        .child(slider(
            theme,
            "Opacity",
            wm.opacity,
            0.02,
            0.9,
            |v| format!("{:.0}%", v * 100.0),
            "wm-opacity",
            |s, v| s.watermark.opacity = v,
            cx,
        ))
        .child(toggle(
            theme,
            "Every page (off: first page only)",
            wm.all_pages,
            "all-pages",
            |s| s.watermark.all_pages = !s.watermark.all_pages,
            cx,
        ));

    // ---- page numbers card
    let mut pos_row = gpui::div()
        .flex()
        .flex_wrap()
        .gap(px(theme::layout::space_6()));
    for pos in PageNumPosition::ALL {
        pos_row = pos_row.child(chip(
            theme,
            pos.label(),
            pn.position == pos,
            format!("pn-pos-{}", pos.id()),
            move |s| s.page_numbers.position = pos,
            cx,
        ));
    }
    let mut fmt_row = gpui::div()
        .flex()
        .flex_wrap()
        .gap(px(theme::layout::space_6()));
    for fmt in PageNumFormat::ALL {
        fmt_row = fmt_row.child(chip(
            theme,
            fmt.label(),
            pn.format == fmt,
            format!("pn-fmt-{}", fmt.id()),
            move |s| s.page_numbers.format = fmt,
            cx,
        ));
    }
    let start = pn.start;
    let pn_card = card(theme, "Page numbers")
        .child(toggle(
            theme,
            "Print page numbers",
            pn.enabled,
            "pn-enabled",
            |s| s.page_numbers.enabled = !s.page_numbers.enabled,
            cx,
        ))
        .child(stack::row().child(chip(
            theme,
            if pn.enabled {
                "Turn off page numbers"
            } else {
                "Page numbers off"
            },
            !pn.enabled,
            "pn-turn-off".to_string(),
            |s| s.page_numbers.enabled = false,
            cx,
        )))
        .child(pos_row)
        .child(fmt_row)
        .child(
            stack::row()
                .items_center()
                .gap(px(theme::layout::space_8()))
                .child(
                    gpui::div()
                        .w(px(theme::layout::WIDTH_104))
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .text_color(theme.text_muted)
                        .child("Start at"),
                )
                .child(chip(
                    theme,
                    "−",
                    false,
                    "pn-start-dec".to_string(),
                    |s| s.page_numbers.start = s.page_numbers.start.saturating_sub(1).max(1),
                    cx,
                ))
                .child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .text_color(theme.text)
                        .child(start.to_string()),
                )
                .child(chip(
                    theme,
                    "+",
                    false,
                    "pn-start-inc".to_string(),
                    |s| s.page_numbers.start = (s.page_numbers.start + 1).min(9999),
                    cx,
                )),
        )
        .child(toggle(
            theme,
            "Skip first page (numbering continues)",
            pn.skip_first,
            "pn-skip",
            |s| s.page_numbers.skip_first = !s.page_numbers.skip_first,
            cx,
        ))
        .child(slider(
            theme,
            "Size",
            pn.size_pt,
            7.0,
            20.0,
            |v| format!("{v:.0} pt"),
            "pn-size",
            |s, v| s.page_numbers.size_pt = v,
            cx,
        ))
        .child(note(theme, "Colour"))
        .child(swatches(
            theme,
            &pn.color_hex,
            "pn-swatch",
            |s, hex| s.page_numbers.color_hex = hex,
            cx,
        ));

    let controls = stack::column()
        .gap(px(theme::layout::space_12()))
        .flex_1()
        .min_w(px(theme::layout::WIDTH_0))
        .child(bg_card)
        .child(wm_card)
        .child(pn_card);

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
                .child(preview(st, theme))
                .child(note(theme, "Live — every tweak redraws it.")),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip() {
        let wm = WatermarkSettings {
            enabled: true,
            text: "CONFIDENTIAL | 100%".to_string(),
            file_path: "/tmp/a|b.png".to_string(),
            ..Default::default()
        };
        assert_eq!(WatermarkSettings::decode(&wm.encode()), Some(wm));
        let pn = PageNumberSettings {
            enabled: true,
            start: 5,
            skip_first: true,
            ..Default::default()
        };
        assert_eq!(PageNumberSettings::decode(&pn.encode()), Some(pn));
        let bg = BackgroundSettings {
            preset: BackgroundPreset::Custom,
            file_path: "/tmp/x|y.svg".to_string(),
            ..Default::default()
        };
        assert_eq!(BackgroundSettings::decode(&bg.encode()), Some(bg));
    }

    #[test]
    fn background_presets_emit_ops() {
        for preset in BackgroundPreset::ALL {
            if preset == BackgroundPreset::None || preset == BackgroundPreset::Custom {
                continue;
            }
            let bg = BackgroundSettings {
                preset,
                ..Default::default()
            };
            let ops = background_ops(&bg, 595.0, 842.0, None);
            assert!(ops.len() > 30, "{preset:?} ops too small");
            assert!(ops.contains(" re f") || ops.contains(" l S"), "{preset:?}");
        }
    }
}
