use std::path::PathBuf;

use gpui::{
    AnimationExt, AnyElement, Context, ElementId, Entity, SharedString, Window, prelude::*, px,
};
use markdown::fence::mermaid::{png as mermaid_png, svg as mermaid_svg};
use markdown2pdf::config::{ConfigSource, load_config_strict_with_overrides};
use markdown2pdf::fonts::{FontConfig, FontSource};
use theme::{Appearance, Theme};
use ui::input::{FieldEvent, TextField};
use ui::scroll;
use ui::stack;
use ui::widgets::{Controls as _, SliderDrag};

use crate::app::NotesApp;
use crate::modal;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageSize {
    A4,
    Letter,
    A3,
    Legal,
}
impl PageSize {
    pub const ALL: [Self; 4] = [Self::A4, Self::Letter, Self::A3, Self::Legal];
    pub fn label(self) -> &'static str {
        match self {
            Self::A4 => "A4",
            Self::Letter => "Letter",
            Self::A3 => "A3",
            Self::Legal => "Legal",
        }
    }
    pub fn config_value(self) -> &'static str {
        match self {
            Self::A4 => "A4",
            Self::Letter => "Letter",
            Self::A3 => "A3",
            Self::Legal => "Legal",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    Portrait,
    Landscape,
}
impl Orientation {
    pub const ALL: [Self; 2] = [Self::Portrait, Self::Landscape];
    pub fn label(self) -> &'static str {
        match self {
            Self::Portrait => "Portrait",
            Self::Landscape => "Landscape",
        }
    }
    pub fn config_value(self) -> &'static str {
        match self {
            Self::Portrait => "portrait",
            Self::Landscape => "landscape",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
    Justify,
}
impl Align {
    pub const ALL: [Self; 4] = [Self::Left, Self::Center, Self::Right, Self::Justify];
    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Center => "Center",
            Self::Right => "Right",
            Self::Justify => "Justify",
        }
    }
    pub fn config_value(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Center => "center",
            Self::Right => "right",
            Self::Justify => "justify",
        }
    }
}

const THEMES: &[&str] = &[
    "default", "github", "academic", "minimal", "compact", "modern",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PdfTab {
    Style,
    Document,
    Layout,
    Florilegium,
    Watermark,
    Security,
    Batch,
}

impl PdfTab {
    pub fn label(self) -> &'static str {
        match self {
            PdfTab::Style => "Style",
            PdfTab::Document => "Document",
            PdfTab::Layout => "Layout",
            PdfTab::Florilegium => "Florilegium",
            PdfTab::Watermark => "Watermark & Pages",
            PdfTab::Security => "Security",
            PdfTab::Batch => "Batch / Book",
        }
    }
    fn index(self) -> usize {
        match self {
            PdfTab::Style => 0,
            PdfTab::Document => 1,
            PdfTab::Layout => 2,
            PdfTab::Florilegium => 3,
            PdfTab::Watermark => 4,
            PdfTab::Security => 5,
            PdfTab::Batch => 6,
        }
    }
}

pub struct PdfExportState {
    pub open: bool,
    pub tab: PdfTab,
    pub theme: &'static str,
    pub page_size: PageSize,
    pub orientation: Orientation,
    pub align: Align,
    pub toc: bool,
    pub body_font: String,
    pub code_font: String,
    pub status: Option<String>,
    pub error: Option<String>,
    pub exporting: bool,
    pub progress: u8,
    pub progress_label: String,
    pub font_filter: String,
    pub batch: crate::pdf_batch::BatchState,
    pub florilegium: crate::pdf_florilegium::FlorilegiumSettings,
    pub watermark: crate::pdf_watermark::WatermarkSettings,
    pub page_numbers: crate::pdf_watermark::PageNumberSettings,
    pub background: crate::pdf_watermark::BackgroundSettings,
    pub watermark_text: Entity<TextField>,
    /// Password lock for this export only; never persisted.
    pub security: crate::pdf_security::PdfSecurity,
    pub security_user: Entity<TextField>,
    pub security_confirm: Entity<TextField>,
    pub security_owner: Entity<TextField>,
    pub security_show_user: bool,
    pub security_show_confirm: bool,
    pub security_show_owner: bool,
    pub picking_body_font: bool,
    pub picking_code_font: bool,
    /// Set by the dialog's explicit "Save as…" button: only then
    /// does the native dialog open. Plain Export saves beside the
    /// note in-app (MD 2026-12-23).
    pub save_as_next: bool,
    /// Last exported PDF, for the dialog's Reveal button.
    pub last_path: Option<PathBuf>,
    pub system_fonts: Vec<String>,
    pub title: Entity<TextField>,
    pub author: Entity<TextField>,
    pub subject: Entity<TextField>,
    pub font_size: Entity<TextField>,
    pub line_height: Entity<TextField>,
    pub margin_top: Entity<TextField>,
    pub margin_right: Entity<TextField>,
    pub margin_bottom: Entity<TextField>,
    pub margin_left: Entity<TextField>,
    pub font_filter_input: Entity<TextField>,
}

impl PdfExportState {
    /// Plain-page reset for every decorative PDF layer. Page
    /// numbers are content, not decoration, so they stay as set.
    pub fn turn_off_decorations(&mut self) {
        self.florilegium.enabled = false;
        self.watermark.enabled = false;
        self.background.preset = crate::pdf_watermark::BackgroundPreset::None;
    }

    pub fn decorations_on(&self) -> bool {
        self.florilegium.enabled || self.watermark.enabled || self.background.enabled()
    }

    pub fn new(cx: &mut Context<NotesApp>) -> Self {
        let make = |cx: &mut Context<NotesApp>, placeholder: &str, value: &str| {
            cx.new(|cx| {
                let mut f = TextField::new(cx).with_placeholder(placeholder);
                if !value.is_empty() {
                    f.set_content(value.to_string(), cx);
                }
                f
            })
        };

        let title = make(cx, "Document title (optional)", "");
        let author = make(cx, "Author (optional)", "");
        let subject = make(cx, "Subject (optional)", "");
        let font_size = make(cx, "11", "11");
        let line_height = make(cx, "1.5", "1.5");
        let margin_top = make(cx, "22.6", "22.6");
        let margin_right = make(cx, "22.6", "22.6");
        let margin_bottom = make(cx, "22.6", "22.6");
        let margin_left = make(cx, "22.6", "22.6");
        let font_filter_input = cx.new(|cx| TextField::new(cx).with_placeholder("Filter fonts..."));
        cx.subscribe(&font_filter_input, |this, _, event, cx| {
            if let FieldEvent::Changed(_) = event {
                this.pdf_export_state_mut().font_filter = this
                    .pdf_export_state()
                    .font_filter_input
                    .read(cx)
                    .content()
                    .to_string();
                cx.notify();
            }
        })
        .detach();
        let watermark_text =
            cx.new(|cx| TextField::new(cx).with_placeholder("Watermark text, e.g. DRAFT"));
        watermark_text.update(cx, |f, cx| f.set_content("DRAFT".to_string(), cx));
        cx.subscribe(&watermark_text, |this, _, event, cx| {
            if let FieldEvent::Changed(_) = event {
                this.pdf_export_state_mut().watermark.text = this
                    .pdf_export_state()
                    .watermark_text
                    .read(cx)
                    .content()
                    .to_string();
                this.persist_settings(cx);
                cx.notify();
            }
        })
        .detach();

        let secure_field = |cx: &mut Context<NotesApp>, placeholder: &str| {
            let field = cx.new(|cx| {
                TextField::new(cx)
                    .with_placeholder(placeholder)
                    .with_secure(true)
            });
            cx.subscribe(&field, |_, _, event, cx| {
                if let FieldEvent::Changed(_) = event {
                    cx.notify();
                }
            })
            .detach();
            field
        };
        let security_user = secure_field(cx, "Password to open the PDF");
        let security_confirm = secure_field(cx, "Type it again");
        let security_owner = secure_field(cx, "Optional; lifts restrictions");

        let system_fonts = load_system_fonts();

        Self {
            open: false,
            tab: PdfTab::Style,
            theme: "default",
            page_size: PageSize::A4,
            orientation: Orientation::Portrait,
            align: Align::Left,
            toc: false,
            body_font: "Noto Sans".to_string(),
            code_font: "DejaVu Sans Mono".to_string(),
            status: None,
            error: None,
            exporting: false,
            progress: 0,
            progress_label: String::new(),
            font_filter: String::new(),
            batch: crate::pdf_batch::BatchState::default(),
            florilegium: crate::pdf_florilegium::FlorilegiumSettings::default(),
            watermark: crate::pdf_watermark::WatermarkSettings::default(),
            page_numbers: crate::pdf_watermark::PageNumberSettings::default(),
            background: crate::pdf_watermark::BackgroundSettings::default(),
            watermark_text,
            security: crate::pdf_security::PdfSecurity::new(),
            security_user,
            security_confirm,
            security_owner,
            security_show_user: false,
            security_show_confirm: false,
            security_show_owner: false,
            picking_body_font: false,
            picking_code_font: false,
            save_as_next: false,
            last_path: None,
            system_fonts,
            title,
            author,
            subject,
            font_size,
            line_height,
            margin_top,
            margin_right,
            margin_bottom,
            margin_left,
            font_filter_input,
        }
    }
}

fn load_system_fonts() -> Vec<String> {
    // Shared with Settings → Appearance → Fonts: system families
    // plus the bundled Geist faces, loaded once.
    crate::fonts::available_families().to_vec()
}

fn field_value(field: &Entity<TextField>, cx: &Context<NotesApp>) -> String {
    field.read(cx).content().to_string()
}

fn parse_f32(value: &str, default: f32) -> f32 {
    value.trim().parse::<f32>().unwrap_or(default)
}

/// Raster fences (highlighted code, diagram fallback) render at 600 DPI and
/// are swapped into the finished PDF losslessly by [`post_process_pdf`]:
/// the backend places images at 300 DPI and re-encodes colour rasters as
/// JPEG (printpdf `ImageCompression::Auto` -> DCTDecode q85), which is what
/// made diagram/code text look pixelated. Mermaid diagrams normally skip
/// raster entirely and embed as vector Form XObjects.
const PDF_IMAGE_DPI: f32 = 400.0;
/// DPI the backend assumes when sizing an image from its pixel dimensions.
const PDF_PLACE_DPI: f32 = 300.0;
/// Code-line leading, as a multiple of the font size.
const PDF_CODE_LINE_HEIGHT: f32 = 1.45;

/// Paint an `Hsla` onto an opaque backdrop. The app's code wash and borders
/// are translucent (black at 6–8% in the light palette); drawing them as if
/// they were opaque turned the PDF's paper code panel into a black box.
fn hsla_bytes_over(color: gpui::Hsla, bg: [u8; 3]) -> [u8; 3] {
    let rgba: gpui::Rgba = color.into();
    let a = rgba.a.clamp(0.0, 1.0);
    let mix = |c: f32, b: u8| -> u8 {
        let v = (c.clamp(0.0, 1.0) * a + (b as f32 / 255.0) * (1.0 - a)) * 255.0;
        v.round().clamp(0.0, 255.0) as u8
    };
    [mix(rgba.r, bg[0]), mix(rgba.g, bg[1]), mix(rgba.b, bg[2])]
}

fn rgb_hex(rgb: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2])
}

fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Map tree-sitter spans (byte ranges over `code`) onto individual lines.
fn code_line_spans(
    code: &str,
    lines: &[&str],
    spans: &[(std::ops::Range<usize>, theme::HighlightKind)],
) -> Vec<Vec<(std::ops::Range<usize>, theme::HighlightKind)>> {
    let mut line_starts = Vec::with_capacity(lines.len());
    let mut offset = 0usize;
    for line in lines {
        line_starts.push(offset);
        offset += line.len() + 1; // '\n'
    }
    let mut out = vec![Vec::new(); lines.len()];
    // Walk each span across only the lines it touches: a big block has
    // thousands of lines and tens of thousands of spans, and a nested scan of
    // every line per span would be quadratic.
    for (range, kind) in spans {
        let mut li = line_starts
            .partition_point(|&start| start <= range.start)
            .saturating_sub(1);
        while li < lines.len() {
            let ls = line_starts[li];
            let le = (ls + lines[li].len()).min(code.len());
            let start = range.start.max(ls);
            let end = range.end.min(le);
            if start < end {
                out[li].push((start - ls..end - ls, *kind));
            }
            if range.end <= le {
                break;
            }
            li += 1;
        }
    }
    out
}

type StyledRun = (String, Option<theme::HighlightKind>);
type StyledRow = Vec<StyledRun>;

/// `line` split into colored runs; `None` is the plain foreground color.
fn styled_runs(
    line: &str,
    spans: &[(std::ops::Range<usize>, theme::HighlightKind)],
) -> Vec<StyledRun> {
    let mut runs = Vec::new();
    let mut pos = 0usize;
    for (range, kind) in spans {
        let start = range.start.min(line.len());
        let end = range.end.min(line.len());
        if start > pos {
            runs.push((line[pos..start].to_string(), None));
        }
        let start = start.max(pos);
        if start < end {
            runs.push((line[start..end].to_string(), Some(*kind)));
            pos = end;
        }
    }
    if pos < line.len() {
        runs.push((line[pos..].to_string(), None));
    }
    if runs.is_empty() {
        runs.push((String::new(), None));
    }
    runs
}

/// Append `chars` to `row`, merging neighbors that share a color.
fn push_run_group(row: &mut StyledRow, chars: &[(char, Option<theme::HighlightKind>)]) {
    for (ch, kind) in chars {
        if let Some((text, held)) = row.last_mut()
            && held == kind
        {
            text.push(*ch);
            continue;
        }
        row.push((ch.to_string(), *kind));
    }
}

/// Soft-wrap one line's colored runs into rows of at most `max_chars`,
/// breaking on whitespace where possible. Continuation rows repeat the source
/// line's leading indentation so wrapped code stays readable.
fn wrap_runs(runs: Vec<StyledRun>, max_chars: usize, indent: usize) -> Vec<StyledRow> {
    let chars: Vec<(char, Option<theme::HighlightKind>)> = runs
        .iter()
        .flat_map(|(text, kind)| text.chars().map(move |c| (c, *kind)))
        .collect();

    let mut rows: Vec<StyledRow> = Vec::new();
    let mut start = 0usize;
    while start < chars.len() {
        let prefix = if rows.is_empty() {
            0
        } else {
            indent.min(max_chars / 3)
        };
        let room = max_chars.saturating_sub(prefix).max(1);
        let tentative = (start + room).min(chars.len());
        let end = if tentative == chars.len() {
            tentative
        } else {
            match chars[start..tentative].iter().rposition(|(c, _)| *c == ' ') {
                Some(rel) if rel > 0 => start + rel + 1,
                _ => tentative,
            }
        };

        let mut row: StyledRow = Vec::new();
        if prefix > 0 {
            row.push((" ".repeat(prefix), None));
        }
        push_run_group(&mut row, &chars[start..end]);
        rows.push(row);
        start = end;
    }

    if rows.is_empty() {
        rows.push(vec![(String::new(), None)]);
    }
    rows
}

/// Pick a family that the SVG rasterizer can actually resolve. `fontdb` does
/// not apply fontconfig aliases, so a UI family like `Courier` silently falls
/// back to a proportional face — which overflows the measured column and clips
/// the right edge of every line.
fn resolve_code_family(db: &usvg::fontdb::Database, requested: &str) -> String {
    let has = |name: &str| {
        db.faces().any(|face| {
            face.families
                .iter()
                .any(|(family, _)| family.eq_ignore_ascii_case(name))
        })
    };
    if has(requested) {
        return requested.to_string();
    }
    for candidate in [
        "DejaVu Sans Mono",
        "Liberation Mono",
        "Noto Sans Mono",
        "Nimbus Mono PS",
        "Courier New",
        "Courier",
        "Ubuntu Mono",
        "JetBrains Mono",
        "Fira Code",
    ] {
        if has(candidate) {
            return candidate.to_string();
        }
    }
    for face in db.faces() {
        if face.monospaced
            && let Some((family, _)) = face.families.first()
        {
            return family.clone();
        }
    }
    requested.to_string()
}

/// Rasterize one page-sized slice of a highlighted code block.
#[allow(clippy::too_many_arguments)]
fn render_code_chunk(
    rows: &[StyledRow],
    width: f32,
    font_size: f32,
    line_h: f32,
    pad_x: f32,
    pad_y: f32,
    theme: &Theme,
    font_family: &str,
) -> Option<Vec<u8>> {
    let height = (pad_y * 2.0 + rows.len() as f32 * line_h).ceil();
    if height > 4000.0 || width > 4000.0 {
        return None;
    }

    let paper = [255u8, 255, 255];
    let bg_rgb = hsla_bytes_over(theme.code_wash, paper);
    let bg = rgb_hex(bg_rgb);
    let fg = rgb_hex(hsla_bytes_over(theme.code_text, bg_rgb));
    let border = rgb_hex(hsla_bytes_over(theme.border, bg_rgb));
    let radius = (font_size * 0.32).round();

    let mut svg = String::new();
    svg.push_str(&format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='{width}' height='{height}' viewBox='0 0 {width} {height}'>"
    ));
    svg.push_str(&format!(
        "<rect x='0' y='0' width='{width}' height='{height}' rx='{radius}' fill='{bg}' stroke='{border}' stroke-width='1.5'/>",
    ));
    svg.push_str(&format!(
        "<style>text{{font-family:'{}',monospace;font-size:{font_size}px;}}</style>",
        xml_escape(font_family),
    ));

    for (li, row) in rows.iter().enumerate() {
        let y = pad_y + li as f32 * line_h + font_size * 0.8;
        svg.push_str(&format!("<text x='{pad_x}' y='{y}' xml:space='preserve'>"));
        if row.is_empty() || row.iter().all(|(text, _)| text.is_empty()) {
            svg.push_str(&format!("<tspan fill='{fg}'> </tspan>"));
        }
        for (text, kind) in row {
            if text.is_empty() {
                continue;
            }
            let color = match kind {
                Some(kind) => rgb_hex(hsla_bytes_over(theme.syntax.color(*kind), bg_rgb)),
                None => fg.clone(),
            };
            svg.push_str(&format!(
                "<tspan fill='{color}'>{}</tspan>",
                xml_escape(text)
            ));
        }
        svg.push_str("</text>");
    }
    svg.push_str("</svg>");

    let mut options = usvg::Options::default();
    let fonts = ui::fonts::database();
    let font_resolver = {
        let db = fonts.fonts;
        usvg::FontdbResolver::new(move || db)
    };
    let resolvers = usvg::Resolvers {
        font: &font_resolver,
        ..usvg::Resolvers::default()
    };
    options.font_family = font_family.to_string();
    let tree = usvg::Tree::from_data(svg.as_bytes(), &options, &resolvers).ok()?;
    let size = tree.size().to_int_size();
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size.width(), size.height())?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::default(),
        &mut pixmap.as_mut(),
    );
    let mut pixels = pixmap.take();
    // Flatten premultiplied alpha on white for the PDF page.
    for pxp in pixels.as_chunks_mut::<4>().0 {
        let a = u16::from(pxp[3]);
        for c in &mut pxp[..3] {
            *c = (u16::from(*c) + 255 - a).min(255) as u8;
        }
        pxp[3] = 255;
    }
    let buffer = image::RgbaImage::from_raw(size.width(), size.height(), pixels)?;
    encode_png(&image::DynamicImage::ImageRgba8(buffer))
}

/// Highlight a fenced code block and rasterize it into one or more PNGs.
///
/// `markdown2pdf` draws code as plain monospace text (no token colors), so the
/// app's highlighted block is baked here instead. Long lines are soft-wrapped
/// to the PDF column so the code keeps the document's font size, and a block
/// taller than a page is split into page-height images: a single oversized
/// image is capped at 4000 px by the PDF backend and then shrinks to nothing.
fn highlighted_code_pngs(
    code: &str,
    language: &str,
    theme: &Theme,
    font_size_pt: f32,
    max_chunk_height_pt: f32,
    max_width_pt: f32,
) -> Option<Vec<Vec<u8>>> {
    let code = code
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\t', "    ");
    let lines: Vec<&str> = code.lines().collect();
    if lines.is_empty() {
        return None;
    }

    // Unknown languages are left alone so the PDF keeps the plain fence
    // rather than an uncolored image of it.
    let spans = syntax::highlight(&code, language)?;
    let line_spans = code_line_spans(&code, &lines, &spans);

    let scale = PDF_IMAGE_DPI / 72.0;
    let font_size = (font_size_pt.max(4.0) * scale).round();
    let line_h = (font_size * PDF_CODE_LINE_HEIGHT).round().max(font_size);
    let char_w = font_size * 0.62;
    let pad_x = (font_size * 0.85).round();
    let pad_y = (font_size * 0.45).round();

    let font_family = resolve_code_family(&ui::fonts::database().fonts, &theme.font_mono);
    let max_cols =
        (((max_width_pt.max(120.0) * scale - pad_x * 2.0) / char_w).floor() as usize).max(20);
    let _observed = lines.iter().map(|l| l.chars().count()).max().unwrap_or(1);
    let width = (max_width_pt.max(120.0) * scale).ceil();

    let mut rows: Vec<StyledRow> = Vec::new();
    for (li, line) in lines.iter().enumerate() {
        let indent = line.chars().take_while(|c| *c == ' ').count();
        rows.extend(wrap_runs(
            styled_runs(line, &line_spans[li]),
            max_cols,
            indent,
        ));
    }

    let page_px = (max_chunk_height_pt.max(120.0) * scale) - pad_y * 2.0;
    let cap_px = 3800.0 - pad_y * 2.0;
    let max_lines = ((page_px.min(cap_px) / line_h).floor() as usize).max(1);

    let mut out = Vec::new();
    for chunk in rows.chunks(max_lines) {
        if let Some(png) = render_code_chunk(
            chunk,
            width,
            font_size,
            line_h,
            pad_x,
            pad_y,
            theme,
            &font_family,
        ) {
            out.push(png);
        }
    }
    Some(out)
}

/// Usable content box of the exported page, in points.
fn page_content_size_pt(
    size: PageSize,
    orientation: Orientation,
    margin_top_mm: f32,
    margin_bottom_mm: f32,
    margin_left_mm: f32,
    margin_right_mm: f32,
) -> (f32, f32) {
    const MM_TO_PT: f32 = 72.0 / 25.4;
    let (w_mm, h_mm) = match size {
        PageSize::A4 => (210.0, 297.0),
        PageSize::Letter => (215.9, 279.4),
        PageSize::A3 => (297.0, 420.0),
        PageSize::Legal => (215.9, 355.6),
    };
    let (w_mm, h_mm) = match orientation {
        Orientation::Portrait => (w_mm, h_mm),
        Orientation::Landscape => (h_mm, w_mm),
    };
    let width = ((w_mm - margin_left_mm - margin_right_mm).max(40.0) * MM_TO_PT - 10.0).max(80.0);
    let height = ((h_mm - margin_top_mm - margin_bottom_mm).max(40.0) * MM_TO_PT - 10.0).max(80.0);
    (width, height)
}

/// Split a line into `('\n'-less text, next line offset)`.
fn next_line(text: &str, at: usize) -> (usize, usize) {
    match text[at..].find('\n') {
        Some(rel) => (at + rel, at + rel + 1),
        None => (text.len(), text.len()),
    }
}

/// A fence opening indented by at most three spaces — top level, or nested in
/// a list item. The indentation is kept when the block is replaced, so the
/// image stays inside the list. Deeper indentation is an indented code block,
/// where a backtick run is literal text and must not be treated as a fence.
fn fence_open(line: &str) -> Option<(usize, char, usize, &str)> {
    let line = line.trim_end_matches('\r');
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    let ch = rest.chars().next()?;
    if ch != '`' && ch != '~' {
        return None;
    }
    let run = rest.chars().take_while(|c| *c == ch).count();
    if run < 3 {
        return None;
    }
    Some((indent, ch, run, &rest[run..]))
}

fn fence_close(line: &str, ch: char, run: usize) -> bool {
    let line = line.trim_end_matches('\r');
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return false;
    }
    let count = trimmed.chars().take_while(|c| *c == ch).count();
    count >= run && trimmed[count..].trim().is_empty()
}

/// One piece of a document, after fences have been lifted out of the text.
enum Block {
    /// Literal markdown, kept as-is.
    Text(String),
    /// A fenced block, with its source kept for the fallback.
    Fence {
        indent: usize,
        lang: String,
        code: String,
        raw: String,
    },
}

impl Block {
    /// A fence with no language is plain preformatted text: it is left to the
    /// PDF engine rather than rasterized.
    fn rasterized(&self) -> bool {
        matches!(self, Self::Fence { lang, .. } if !lang.is_empty())
    }

    fn is_mermaid(&self) -> bool {
        matches!(self, Self::Fence { lang, .. } if lang == "mermaid")
    }
}

/// Split `markdown` into text runs and fenced blocks.
///
/// An unterminated fence is left in the text, so a broken document still
/// exports.
fn split_blocks(markdown: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut text_start = 0usize;
    let mut i = 0usize;
    while i < markdown.len() {
        let (line_end, next) = next_line(markdown, i);
        let Some((indent, ch, run, info)) = fence_open(&markdown[i..line_end]) else {
            i = next;
            continue;
        };

        // Find the matching close: same character, at least as long.
        let content_start = next;
        let mut j = content_start;
        let mut close = None;
        while j < markdown.len() {
            let (close_end, after_close) = next_line(markdown, j);
            if fence_close(&markdown[j..close_end], ch, run) {
                close = Some((j, after_close));
                break;
            }
            j = after_close;
        }
        let Some((content_end, after_fence)) = close else {
            break;
        };

        if text_start < i {
            blocks.push(Block::Text(markdown[text_start..i].to_string()));
        }
        let lang = info.split_whitespace().next().unwrap_or("").to_lowercase();
        blocks.push(Block::Fence {
            indent,
            lang,
            code: markdown[content_start..content_end]
                .trim_end_matches(['\r', '\n'])
                .to_string(),
            raw: markdown[i..after_fence].to_string(),
        });
        i = after_fence;
        text_start = after_fence;
    }
    if text_start < markdown.len() {
        blocks.push(Block::Text(markdown[text_start..].to_string()));
    }
    blocks
}

/// PNG-encode with best compression: diagram/code rasters are mostly
/// flat colour and compress 5-10x; default encoding made exports
/// multi-megabyte.
fn encode_png(img: &image::DynamicImage) -> Option<Vec<u8>> {
    let mut buf = std::io::Cursor::new(Vec::new());
    let encoder = image::codecs::png::PngEncoder::new_with_quality(
        &mut buf,
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::Adaptive,
    );
    img.write_with_encoder(encoder).ok()?;
    Some(buf.into_inner())
}

/// Fit a diagram PNG to the PDF column: upscale when it would print
/// narrower than the column (tiny flowchart text), then slice into
/// page-height chunks so a tall diagram is not cut mid-node by the
/// renderer's own page splitting. Images print at 300 DPI.
fn fit_diagram_pngs(png: Vec<u8>, max_width_pt: f32, max_height_pt: f32) -> Vec<Vec<u8>> {
    let Ok(img) = image::load_from_memory(&png) else {
        return vec![png];
    };
    let col_px = (max_width_pt * PDF_IMAGE_DPI / 72.0).round() as u32;
    let page_px = (max_height_pt * PDF_IMAGE_DPI / 72.0).round() as u32;
    let mut img = img;
    if img.width() < col_px * 60 / 100 && img.width() > 0 {
        // Upscale narrow diagrams toward the column, capped at 1.5x so
        // text grows without ballooning file size / page count.
        let target = col_px.min(img.width() * 3 / 2);
        let h = (img.height() as u64 * target as u64 / img.width() as u64) as u32;
        img = img.resize_exact(target, h.max(1), image::imageops::FilterType::Lanczos3);
    }
    if img.height() <= page_px.max(1) {
        return vec![encode_png(&img).unwrap_or(png)];
    }
    if img.height() <= page_px * 8 / 5 {
        // Slightly-too-tall: scale to one page instead of slicing
        // through nodes.
        let w = (img.width() as u64 * page_px as u64 / img.height() as u64) as u32;
        let img = img.resize_exact(w.max(1), page_px, image::imageops::FilterType::Lanczos3);
        return vec![encode_png(&img).unwrap_or(png)];
    }
    let mut out = Vec::new();
    let mut y = 0;
    while y < img.height() {
        let h = page_px.min(img.height() - y);
        let slice = img.crop_imm(0, y, img.width(), h);
        if let Some(bytes) = encode_png(&slice) {
            out.push(bytes);
        }
        y += h;
    }
    if out.is_empty() { vec![png] } else { out }
}

/// What replaces a tagged placeholder image in the finished PDF.
///
/// The backend (`markdown2pdf` -> printpdf) only accepts raster images and
/// re-encodes colour ones as JPEG, so fences are emitted as tiny grayscale
/// placeholders (lossless in printpdf, layout-sized) carrying a tag in their
/// first row; [`post_process_pdf`] swaps each tagged XObject for the real
/// content: a vector Form XObject for mermaid, a lossless 400-DPI raster
/// for highlighted code.
enum Replacement {
    Vector {
        /// svg2pdf output for the whole diagram (converted once, at render
        /// time, so an unconvertible diagram can fall back to raster).
        svg_pdf: Vec<u8>,
        /// Diagram size in points.
        size_pt: (f32, f32),
        /// Slice of the diagram this placeholder covers, as fractions of
        /// its height from the top (tall diagrams slice across pages).
        y0: f32,
        y1: f32,
    },
    Raster {
        png: Vec<u8>,
    },
}

struct FenceImage {
    placeholder: Vec<u8>,
    replacement: Replacement,
}

/// Grayscale placeholder of `w`x`h` pixels (sized for 300-DPI placement)
/// whose first row encodes `index` into the replacements list.
fn tagged_placeholder(w: u32, h: u32, index: usize) -> Vec<u8> {
    // Tag as 32 black/white blocks across the top edge: the backend may
    // resample an oversized placeholder to fit the page, which destroys
    // single-pixel tags but leaves block centres readable.
    let w = w.max(320);
    let h = h.max(48);
    let mut img = image::GrayImage::from_pixel(w, h, image::Luma([255]));
    let bits = tag_bits(index);
    for (i, bit) in bits.iter().enumerate() {
        let v = if *bit { 0 } else { 255 };
        // Proportional boundaries: integer block width would drift against
        // the reader's relative sampling when w is not divisible by 32.
        let x0 = (i as u32 * w) / 32;
        let x1 = ((i as u32 + 1) * w) / 32;
        for x in x0..x1 {
            for y in 0..24 {
                img.put_pixel(x, y, image::Luma([v]));
            }
        }
    }
    encode_png(&image::DynamicImage::ImageLuma8(img)).unwrap_or_default()
}

/// Magic (8) + index (16) + checksum (8) as tag bits.
fn tag_bits(index: usize) -> [bool; 32] {
    let idx = (index as u16).to_be_bytes();
    let bytes = [0x4D, idx[0], idx[1], 0x4D ^ idx[0] ^ idx[1]];
    let mut bits = [false; 32];
    for (i, byte) in bytes.iter().enumerate() {
        for b in 0..8 {
            bits[i * 8 + b] = byte & (0x80 >> b) != 0;
        }
    }
    bits
}

/// Read a block tag from grayscale pixels of width `w`, if present.
fn read_tag(pixels: &[u8], w: usize) -> Option<usize> {
    if w < 64 || pixels.len() < w * 4 {
        return None;
    }
    let y = 8usize;
    let mut bytes = [0u8; 4];
    for i in 0..32 {
        let x = ((2 * i + 1) * w) / 64;
        if pixels[y * w + x] < 128 {
            bytes[i / 8] |= 0x80 >> (i % 8);
        }
    }
    if bytes[0] == 0x4D && bytes[3] == (0x4D ^ bytes[1] ^ bytes[2]) {
        Some(usize::from(u16::from_be_bytes([bytes[1], bytes[2]])))
    } else {
        None
    }
}

fn placeholder_for_raster(png: &[u8], index: usize) -> Vec<u8> {
    // PNG IHDR width/height; the raster is rendered at PDF_IMAGE_DPI but
    // placed at PDF_PLACE_DPI, so the placeholder is proportionally smaller.
    let dim = |at: usize| -> u32 {
        png.get(at..at + 4)
            .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
            .unwrap_or(300)
    };
    let ratio = PDF_PLACE_DPI / PDF_IMAGE_DPI;
    tagged_placeholder(
        ((dim(16) as f32 * ratio).round() as u32).max(16),
        ((dim(20) as f32 * ratio).round() as u32).max(2),
        index,
    )
}

/// Lay a mermaid diagram out as vector slices: placed size in points
/// (upscale narrow, cap at column, slice taller than a page), one tagged
/// placeholder per slice.
fn mermaid_vector_images(
    svg_pdf: Vec<u8>,
    size_pt: (f32, f32),
    svg_w: f32,
    svg_h: f32,
    max_width_pt: f32,
    max_height_pt: f32,
    base_index: usize,
) -> Vec<FenceImage> {
    // SVG units are 96-DPI pixels.
    let mut w = svg_w * 72.0 / 96.0;
    let mut h = svg_h * 72.0 / 96.0;
    if w > 0.0 && w < max_width_pt * 0.6 {
        let s = (max_width_pt / w).min(1.5);
        w *= s;
        h *= s;
    }
    if w > max_width_pt && w > 0.0 {
        let s = max_width_pt / w;
        w *= s;
        h *= s;
    }
    if h > max_height_pt && h <= max_height_pt * 1.6 && h > 0.0 {
        let s = max_height_pt / h;
        w *= s;
        h *= s;
    }
    let slices = if h <= max_height_pt || h <= 0.0 {
        vec![(0.0, 1.0, h)]
    } else {
        let mut out = Vec::new();
        let mut y = 0.0;
        while y < h {
            let sh = max_height_pt.min(h - y);
            out.push((y / h, (y + sh) / h, sh));
            y += sh;
        }
        out
    };
    slices
        .into_iter()
        .enumerate()
        .map(|(i, (y0, y1, slice_h))| FenceImage {
            placeholder: tagged_placeholder(
                (w * PDF_PLACE_DPI / 72.0).round() as u32,
                (slice_h * PDF_PLACE_DPI / 72.0).round() as u32,
                base_index + i,
            ),
            replacement: Replacement::Vector {
                svg_pdf: svg_pdf.clone(),
                size_pt,
                y0,
                y1,
            },
        })
        .collect()
}

/// Copy an object graph from `src` into `dst`, remapping references.
fn copy_pdf_object(
    src: &lopdf::Document,
    obj: &lopdf::Object,
    dst: &mut lopdf::Document,
    map: &mut std::collections::HashMap<lopdf::ObjectId, lopdf::ObjectId>,
) -> lopdf::Object {
    use lopdf::Object;
    match obj {
        Object::Reference(id) => {
            if let Some(new) = map.get(id) {
                return Object::Reference(*new);
            }
            let new_id = dst.add_object(Object::Null);
            map.insert(*id, new_id);
            let copied = src
                .get_object(*id)
                .map(|o| copy_pdf_object(src, o, dst, map))
                .unwrap_or(Object::Null);
            dst.objects.insert(new_id, copied);
            Object::Reference(new_id)
        }
        Object::Array(items) => Object::Array(
            items
                .iter()
                .map(|o| copy_pdf_object(src, o, dst, map))
                .collect(),
        ),
        Object::Dictionary(dict) => {
            let mut out = lopdf::Dictionary::new();
            for (k, v) in dict.iter() {
                out.set(k.clone(), copy_pdf_object(src, v, dst, map));
            }
            Object::Dictionary(out)
        }
        Object::Stream(stream) => {
            let mut dict = lopdf::Dictionary::new();
            for (k, v) in stream.dict.iter() {
                if k != b"Length" {
                    dict.set(k.clone(), copy_pdf_object(src, v, dst, map));
                }
            }
            // Content is already filtered as its dict describes.
            Object::Stream(lopdf::Stream::new(dict, stream.content.clone()).with_compression(false))
        }
        other @ (Object::Null
        | Object::Boolean(_)
        | Object::Integer(_)
        | Object::Real(_)
        | Object::Name(_)
        | Object::String(..)) => other.clone(),
    }
}

static FONTDB: std::sync::Mutex<Option<svg2pdf::usvg::fontdb::Database>> =
    std::sync::Mutex::new(None);

/// Free everything an export retained (garden preview, system font
/// database) and return the heap peak to the OS. Call after every
/// export/batch and when the export dialog closes.
pub fn release_export_memory(context: &str) {
    crate::pdf_florilegium::clear_preview_cache();
    if let Ok(mut cache) = FONTDB.lock() {
        *cache = None;
    }
    crate::diagnostics::release_allocator_memory(context);
}

/// Convert one mermaid SVG to PDF form content + resources transplanted
/// into `dst`, returning (content, resources, width_pt, height_pt).
pub(crate) fn convert_svg(svg: &str, font: &str, mono_font: &str) -> Option<(Vec<u8>, f32, f32)> {
    let first = convert_svg_inner(svg, font, mono_font)?;
    // A diagram whose labels vanished (a named face the converter cannot
    // embed — variable/collection system fonts on Windows do this) retries
    // in the bundled Geist faces, which always embed. Shapes alone are
    // never shipped when the SVG had text.
    if svg.contains("<text") && !pdf_has_text(&first.0) {
        let retry = normalize_svg_fonts(svg);
        if let Some(converted) = convert_svg_inner(&retry, "Geist", "Geist Mono")
            && pdf_has_text(&converted.0)
        {
            return Some(converted);
        }
    }
    Some(first)
}

/// Whether a converted diagram PDF actually draws text.
fn pdf_has_text(pdf: &[u8]) -> bool {
    let Ok(doc) = lopdf::Document::load_mem(pdf) else {
        return false;
    };
    doc.get_pages().values().any(|page| {
        let content = doc.get_page_content(*page);
        content.windows(3).any(|w| w == b" Tj" || w == b" TJ")
            || content.windows(2).any(|w| w == b" '" || w == b" \"")
    })
}

/// Point every font-family in `svg` at the bundled faces (mono where the
/// declaration says so), for the label-vanishing retry above.
fn normalize_svg_fonts(svg: &str) -> String {
    let mut out = String::with_capacity(svg.len());
    let mut rest = svg;
    while let Some(at) = rest.find("font-family") {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        // Declaration `font-family:…;` / `font-family:…"` or attribute
        // `font-family="…"`.
        let after = &tail["font-family".len()..];
        let (sep, value_start) = if let Some(v) = after.strip_prefix(':') {
            (":", v)
        } else if let Some(v) = after.strip_prefix("=\"") {
            ("=\"", v)
        } else {
            out.push_str("font-family");
            rest = after;
            continue;
        };
        let end = value_start
            .find([';', '"', '}'])
            .unwrap_or(value_start.len());
        let value = &value_start[..end];
        let family = if value.to_ascii_lowercase().contains("mono") {
            "Geist Mono"
        } else {
            "Geist"
        };
        out.push_str("font-family");
        out.push_str(sep);
        out.push_str(family);
        rest = &value_start[end..];
    }
    out.push_str(rest);
    out
}

fn convert_svg_inner(svg: &str, font: &str, mono_font: &str) -> Option<(Vec<u8>, f32, f32)> {
    let mut options = svg2pdf::usvg::Options::default();
    // Loading system fonts per diagram dominated export time; cache
    // for the export, released by `release_export_memory` after it
    // (a system font database is tens of MB retained forever).
    *options.fontdb_mut() = {
        let mut cache = FONTDB.lock().unwrap_or_else(|e| e.into_inner());
        cache
            .get_or_insert_with(|| {
                let mut db = svg2pdf::usvg::fontdb::Database::new();
                db.load_system_fonts();
                db
            })
            .clone()
    };
    // Bundled faces (OFL) so Geist/Geist Mono labels embed anywhere.
    for bytes in [
        &include_bytes!("../../crates/ui/assets/fonts/Geist.ttf")[..],
        &include_bytes!("../../crates/ui/assets/fonts/Geist-Bold.ttf")[..],
        &include_bytes!("../../crates/ui/assets/fonts/GeistMono.ttf")[..],
    ] {
        options.fontdb_mut().load_font_data(bytes.to_vec());
    }
    // Generic families must resolve to a face that exists: naming a missing
    // one (the default body font on a machine without it) drops every
    // label that falls back to sans-serif/monospace.
    let has_family = |db: &svg2pdf::usvg::fontdb::Database, name: &str| {
        db.faces()
            .any(|face| face.families.iter().any(|(family, _)| family == name))
    };
    let sans = if has_family(&options.fontdb, font) {
        font
    } else {
        "Geist"
    };
    let mono = if has_family(&options.fontdb, mono_font) {
        mono_font
    } else {
        "Geist Mono"
    };
    options.fontdb_mut().set_sans_serif_family(sans);
    options.fontdb_mut().set_serif_family("DejaVu Serif");
    options.fontdb_mut().set_monospace_family(mono);
    options.font_family = sans.to_string();
    options.font_size = 14.0;
    let tree = match svg2pdf::usvg::Tree::from_str(svg, &options) {
        Ok(tree) => tree,
        Err(_) => return None,
    };
    let conversion = svg2pdf::ConversionOptions {
        compress: true,
        embed_text: true,
        ..Default::default()
    };
    let pdf = svg2pdf::to_pdf(&tree, conversion, svg2pdf::PageOptions { dpi: 96.0 }).ok()?;
    Some((
        pdf,
        tree.size().width() * 72.0 / 96.0,
        tree.size().height() * 72.0 / 96.0,
    ))
}

/// Transplant a converted diagram PDF's page into `dst` as form parts.
pub(crate) fn svg_form_parts(
    pdf: &[u8],
    w: f32,
    h: f32,
    dst: &mut lopdf::Document,
) -> Option<(Vec<u8>, lopdf::Object, f32, f32)> {
    let src = lopdf::Document::load_mem(pdf).ok()?;
    let page_id = *src.get_pages().values().next()?;
    let content = src.get_page_content(page_id);
    let resources = match src.get_page_resources(page_id) {
        Ok((Some(dict), _)) => {
            let mut map = std::collections::HashMap::new();
            copy_pdf_object(
                &src,
                &lopdf::Object::Dictionary(dict.clone()),
                dst,
                &mut map,
            )
        }
        _ => lopdf::Object::Dictionary(lopdf::Dictionary::new()),
    };
    Some((content, resources, w, h))
}

/// Backend metadata defaults are wrong ("markdown2pdf" title, epoch dates,
/// empty producer); correct them in the Info dictionary.
fn fix_metadata(doc: &mut lopdf::Document) {
    let info_id = match doc.trailer.get(b"Info") {
        Ok(lopdf::Object::Reference(id)) => Some(*id),
        _ => None,
    };
    let Some(info_id) = info_id else { return };
    let now = chrono::Utc::now().format("D:%Y%m%d%H%M%SZ").to_string();
    if let Ok(lopdf::Object::Dictionary(info)) = doc.get_object_mut(info_id) {
        let backend_title = matches!(
            info.get(b"Title"),
            Ok(lopdf::Object::String(s, _))
                if s.iter().copied().filter(|b| b.is_ascii_alphanumeric()).collect::<Vec<_>>()
                    == b"markdown2pdf"
        );
        if backend_title {
            info.remove(b"Title");
        }
        info.set(
            "Producer",
            lopdf::Object::String(b"MindVault".to_vec(), lopdf::StringFormat::Literal),
        );
        info.set(
            "Creator",
            lopdf::Object::String(b"MindVault".to_vec(), lopdf::StringFormat::Literal),
        );
        for key in ["CreationDate", "ModDate"] {
            info.set(
                key,
                lopdf::Object::String(now.clone().into_bytes(), lopdf::StringFormat::Literal),
            );
        }
    }
}

/// Swap every tagged placeholder XObject for its real content. On any
/// failure the original bytes are returned: a JPEG diagram beats no PDF.
/// Florilegium overlay inputs for [`post_process_pdf`].
pub struct FlOverlay {
    pub settings: crate::pdf_florilegium::FlorilegiumSettings,
    pub left_margin_pt: f32,
    pub top_margin_pt: f32,
    pub headings: Vec<String>,
    pub initial: Option<char>,
}

/// Watermark / page-number / background overlay inputs for
/// [`post_process_pdf`] (see `pdf_watermark`).
#[derive(Default)]
pub struct MarkOverlays {
    pub background: Option<crate::pdf_watermark::BackgroundSettings>,
    pub watermark: Option<crate::pdf_watermark::WatermarkSettings>,
    pub page_numbers: Option<crate::pdf_watermark::PageNumberSettings>,
    pub body_font: String,
}

/// True when a fenced block holds anything but blank lines. An
/// empty fence otherwise reaches the backend, which paints its
/// code-block background as a bare grey bar.
fn fence_has_content(raw: &str) -> bool {
    raw.lines().skip(1).any(|line| {
        let t = line.trim();
        !t.is_empty() && !t.starts_with("```") && !t.starts_with("~~~")
    })
}

/// Remove large filled rectangles (code-block / blockquote /
/// admonition backgrounds) from the backend's page content, so a
/// page background or watermark shows through them instead of
/// being covered by opaque theme-coloured bars. Thin rules,
/// highlights and glyphs are far narrower/shorter and stay.
fn strip_block_backgrounds(doc: &mut lopdf::Document) {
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
    let pages: Vec<lopdf::ObjectId> = doc.get_pages().into_values().collect();
    for page_id in pages {
        let content = doc.get_page_content(page_id);
        let Ok(parsed) = lopdf::content::Content::decode(&content) else {
            continue;
        };
        let ops = &parsed.operations;
        let mut keep = vec![true; ops.len()];
        let mut i = 0;
        while i < ops.len() {
            // q <r g b rg> x y m x y l x y l x y l h f Q
            let seq = ["q", "rg", "m", "l", "l", "l", "h", "f", "Q"];
            if i + seq.len() <= ops.len()
                && seq
                    .iter()
                    .enumerate()
                    .all(|(j, op)| ops[i + j].operator == *op)
            {
                let xs: Vec<f32> = (2..6).map(|j| num(&ops[i + j].operands[0])).collect();
                let ys: Vec<f32> = (2..6).map(|j| num(&ops[i + j].operands[1])).collect();
                let w = xs.iter().cloned().fold(f32::MIN, f32::max)
                    - xs.iter().cloned().fold(f32::MAX, f32::min);
                let h = ys.iter().cloned().fold(f32::MIN, f32::max)
                    - ys.iter().cloned().fold(f32::MAX, f32::min);
                if w >= 120.0 && h >= 4.0 {
                    keep[i..i + seq.len()].fill(false);
                    i += seq.len();
                    continue;
                }
            }
            i += 1;
        }
        if keep.iter().all(|k| *k) {
            continue;
        }
        let filtered: lopdf::content::Content = lopdf::content::Content {
            operations: ops
                .iter()
                .zip(&keep)
                .filter(|(_, k)| **k)
                .map(|(op, _)| op.clone())
                .collect::<Vec<_>>(),
        };
        if let Ok(bytes) = filtered.encode() {
            let _ = doc.change_page_content(page_id, bytes);
        }
    }
}

fn post_process_pdf(
    bytes: Vec<u8>,
    replacements: &[Replacement],
    florilegium: Option<&FlOverlay>,
    marks: &MarkOverlays,
) -> Vec<u8> {
    let Ok(mut doc) = lopdf::Document::load_mem(&bytes) else {
        return bytes;
    };
    fix_metadata(&mut doc);
    // Opaque block backgrounds would cover the page background /
    // watermark; make them transparent when either is on.
    let decorated = marks.background.as_ref().is_some_and(|bg| bg.enabled())
        || marks.watermark.as_ref().is_some_and(|wm| wm.enabled);
    if decorated {
        strip_block_backgrounds(&mut doc);
    }
    // Layering: background + watermark under the content first,
    // florilegium garden over it, page numbers last (in
    // pdf_watermark::overlay_pdf, split so the garden lands
    // between watermark and page numbers).
    crate::pdf_watermark::overlay_pdf(
        &mut doc,
        marks.background.as_ref(),
        marks.watermark.as_ref(),
        None,
        &marks.body_font,
    );
    if let Some(fl) = florilegium {
        crate::pdf_florilegium::overlay_pdf(
            &mut doc,
            &fl.settings,
            fl.left_margin_pt,
            fl.top_margin_pt,
            &fl.headings,
            fl.initial,
        );
    }
    crate::pdf_watermark::overlay_pdf(
        &mut doc,
        None,
        None,
        marks.page_numbers.as_ref(),
        &marks.body_font,
    );
    // Find tagged placeholders first (immutable pass), then replace.
    let mut tagged: Vec<(lopdf::ObjectId, usize)> = Vec::new();
    for (id, obj) in doc.objects.iter() {
        let lopdf::Object::Stream(stream) = obj else {
            continue;
        };
        if stream
            .dict
            .get(b"Subtype")
            .ok()
            .and_then(|o| o.as_name().ok())
            != Some(b"Image".as_slice())
        {
            continue;
        }
        let Ok(pixels) = stream.decompressed_content() else {
            continue;
        };
        let width = match stream.dict.get(b"Width") {
            Ok(lopdf::Object::Integer(v)) => *v as usize,
            _ => continue,
        };
        if let Some(index) = read_tag(&pixels, width) {
            if index < replacements.len() {
                tagged.push((*id, index));
            }
        }
    }
    if tagged.is_empty() {
        let mut out = Vec::new();
        return if doc.save_to(&mut out).is_ok() && out.starts_with(b"%PDF") {
            out
        } else {
            bytes
        };
    }
    // Convert each distinct SVG once; slices share content/resources.
    // Slices of one diagram share the same converted PDF; transplant once
    // per distinct diagram (keyed by a cheap hash of its bytes).
    let mut forms: std::collections::HashMap<u64, Option<(Vec<u8>, lopdf::Object, f32, f32)>> =
        std::collections::HashMap::new();
    for (_, index) in &tagged {
        if let Replacement::Vector {
            svg_pdf, size_pt, ..
        } = &replacements[*index]
        {
            let key = {
                use std::hash::{Hash, Hasher};
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                svg_pdf.hash(&mut hasher);
                hasher.finish()
            };
            if let std::collections::hash_map::Entry::Vacant(entry) = forms.entry(key) {
                let parts = svg_form_parts(svg_pdf, size_pt.0, size_pt.1, &mut doc);
                entry.insert(parts);
            }
        }
    }
    for (id, index) in tagged {
        let replacement = &replacements[index];
        let new_obj = match replacement {
            Replacement::Vector {
                svg_pdf, y0, y1, ..
            } => {
                let key = {
                    use std::hash::{Hash, Hasher};
                    let mut hasher = std::collections::hash_map::DefaultHasher::new();
                    svg_pdf.hash(&mut hasher);
                    hasher.finish()
                };
                let Some(Some((content, resources, w, h))) = forms.get(&key) else {
                    continue;
                };
                let (w, h) = (*w, *h);
                if w <= 0.0 || h <= 0.0 {
                    continue;
                }
                let delta = (y1 - y0).max(0.001);
                let mut dict = lopdf::Dictionary::new();
                dict.set("Type", lopdf::Object::Name(b"XObject".to_vec()));
                dict.set("Subtype", lopdf::Object::Name(b"Form".to_vec()));
                dict.set(
                    "BBox",
                    lopdf::Object::Array(vec![
                        lopdf::Object::Real(0.0),
                        lopdf::Object::Real(f64::from(h * (1.0 - y1))),
                        lopdf::Object::Real(f64::from(w)),
                        lopdf::Object::Real(f64::from(h * (1.0 - y0))),
                    ]),
                );
                // Map the slice region onto the unit square the image
                // placement matrix already scales to the placed rectangle.
                dict.set(
                    "Matrix",
                    lopdf::Object::Array(vec![
                        lopdf::Object::Real(f64::from(1.0 / w)),
                        lopdf::Object::Real(0.0),
                        lopdf::Object::Real(0.0),
                        lopdf::Object::Real(f64::from(1.0 / (h * delta))),
                        lopdf::Object::Real(0.0),
                        lopdf::Object::Real(f64::from(-(1.0 - y1) / delta)),
                    ]),
                );
                dict.set("Resources", resources.clone());
                lopdf::Object::Stream(
                    lopdf::Stream::new(dict, content.clone()).with_compression(false),
                )
            }
            Replacement::Raster { png } => {
                let Ok(img) = image::load_from_memory(png) else {
                    continue;
                };
                let rgb = img.to_rgb8();
                let (w, h) = (rgb.width(), rgb.height());
                let mut encoder =
                    flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
                use std::io::Write as _;
                // PNG Sub predictor rows: flat code backgrounds compress
                // far better than raw RGB (11 MB -> ~2 MB on the showcase).
                let row = (w * 3) as usize;
                let mut filtered = Vec::with_capacity((row + 1) * h as usize);
                for y in 0..h as usize {
                    filtered.push(1);
                    let line = &rgb.as_raw()[y * row..(y + 1) * row];
                    for (i, byte) in line.iter().enumerate() {
                        let left = if i >= 3 { line[i - 3] } else { 0 };
                        filtered.push(byte.wrapping_sub(left));
                    }
                }
                if encoder.write_all(&filtered).is_err() {
                    continue;
                }
                let Ok(data) = encoder.finish() else {
                    continue;
                };
                let mut dict = lopdf::Dictionary::new();
                dict.set("Type", lopdf::Object::Name(b"XObject".to_vec()));
                dict.set("Subtype", lopdf::Object::Name(b"Image".to_vec()));
                dict.set("Width", lopdf::Object::Integer(i64::from(w)));
                dict.set("Height", lopdf::Object::Integer(i64::from(h)));
                dict.set("BitsPerComponent", lopdf::Object::Integer(8));
                dict.set("ColorSpace", lopdf::Object::Name(b"DeviceRGB".to_vec()));
                dict.set("Filter", lopdf::Object::Name(b"FlateDecode".to_vec()));
                let mut parms = lopdf::Dictionary::new();
                parms.set("Predictor", lopdf::Object::Integer(15));
                parms.set("Colors", lopdf::Object::Integer(3));
                parms.set("BitsPerComponent", lopdf::Object::Integer(8));
                parms.set("Columns", lopdf::Object::Integer(i64::from(w)));
                dict.set("DecodeParms", lopdf::Object::Dictionary(parms));
                lopdf::Object::Stream(lopdf::Stream::new(dict, data).with_compression(false))
            }
        };
        doc.objects.insert(id, new_obj);
    }
    let mut out = Vec::new();
    if doc.save_to(&mut out).is_ok() && out.starts_with(b"%PDF") {
        out
    } else {
        bytes
    }
}

/// Render one fenced block for the PDF page as tagged placeholders plus
/// their replacements (vector mermaid, lossless highlighted code).
///
/// A PDF is paper: light in every appearance. The placeholders exist because
/// `markdown2pdf` rasterizes SVG text with an empty font database, draws
/// code without token colors, and JPEG-compresses colour images; the real
/// content is swapped in by [`post_process_pdf`].
fn render_fence(
    indent: usize,
    lang: &str,
    code: &str,
    theme: &Theme,
    font_size: f32,
    max_code_height_pt: f32,
    max_code_width_pt: f32,
    base_index: usize,
) -> Option<Vec<FenceImage>> {
    if lang.is_empty() {
        return None;
    }
    if lang == "chart" {
        // Vector chart, same path as mermaid; a chart that does not
        // parse falls through to the highlighted-code rendering, so
        // the YAML itself is what lands on paper.
        if let Some((svg, w, h)) = crate::chart::svg_for_code(code)
            && let Some((svg_pdf, svg_w_pt, svg_h_pt)) =
                convert_svg(&svg, &theme.font_sans, &theme.font_mono)
        {
            return Some(mermaid_vector_images(
                svg_pdf,
                (svg_w_pt, svg_h_pt),
                w,
                h,
                max_code_width_pt,
                max_code_height_pt,
                base_index,
            ));
        }
    }
    if lang == "mermaid" {
        let label_px = (font_size * 96.0 / 72.0).max(10.0);
        if let Some((svg, w, h)) = mermaid_svg(code, label_px, theme)
            && let Some((svg_pdf, svg_w_pt, svg_h_pt)) =
                convert_svg(&svg, &theme.font_sans, &theme.font_mono)
        {
            return Some(mermaid_vector_images(
                svg_pdf,
                (svg_w_pt, svg_h_pt),
                w,
                h,
                max_code_width_pt,
                max_code_height_pt,
                base_index,
            ));
        }
        // Vector failed: lossless 400-DPI raster fallback.
        let png = mermaid_png(code, label_px, theme, PDF_IMAGE_DPI / 96.0)?;
        return Some(
            fit_diagram_pngs(png, max_code_width_pt, max_code_height_pt)
                .into_iter()
                .enumerate()
                .map(|(i, png)| FenceImage {
                    placeholder: placeholder_for_raster(&png, base_index + i),
                    replacement: Replacement::Raster { png },
                })
                .collect(),
        );
    }
    if lang == "svg" {
        // Vector, sanitised, same placeholder path as mermaid.
        let clean = markdown::render::svg::adapt_light(code);
        if let Some((svg_pdf, svg_w_pt, svg_h_pt)) =
            convert_svg(&clean, &theme.font_sans, &theme.font_mono)
        {
            return Some(mermaid_vector_images(
                svg_pdf,
                (svg_w_pt, svg_h_pt),
                svg_w_pt * 96.0 / 72.0,
                svg_h_pt * 96.0 / 72.0,
                max_code_width_pt,
                max_code_height_pt,
                base_index,
            ));
        }
    }
    let width = max_code_width_pt - indent as f32 * font_size * 0.6;
    Some(
        highlighted_code_pngs(
            code,
            lang,
            theme,
            font_size,
            max_code_height_pt,
            width.max(160.0),
        )?
        .into_iter()
        .enumerate()
        .map(|(i, png)| FenceImage {
            placeholder: placeholder_for_raster(&png, base_index + i),
            replacement: Replacement::Raster { png },
        })
        .collect(),
    )
}

/// Render one fenced block, write its placeholders to temp files named from
/// `first` on, and return the paths plus replacements (tagged from
/// `base_index`). `None` when the block cannot be drawn.
#[allow(clippy::too_many_arguments)]
fn render_fence_files(
    indent: usize,
    lang: &str,
    code: &str,
    theme: &Theme,
    font_size: f32,
    max_code_height_pt: f32,
    max_code_width_pt: f32,
    first: usize,
    base_index: usize,
) -> Option<(Vec<PathBuf>, Vec<Replacement>)> {
    let images = render_fence(
        indent,
        lang,
        code,
        theme,
        font_size,
        max_code_height_pt,
        max_code_width_pt,
        base_index,
    )?;
    let mut paths = Vec::with_capacity(images.len());
    let mut replacements = Vec::with_capacity(images.len());
    for (offset, image) in images.into_iter().enumerate() {
        // Unique per export, not just per process: two exports in
        // flight (or two tests) must not overwrite each other's
        // placeholders — the vector diagram would be swapped for
        // whatever the other export wrote.
        static EXPORT_SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let seq = EXPORT_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = std::env::temp_dir().join(format!(
            "mindvault-pdf-{}-{}-{}.png",
            std::process::id(),
            seq,
            first + offset
        ));
        std::fs::write(&tmp, image.placeholder).ok()?;
        paths.push(tmp);
        replacements.push(image.replacement);
    }
    if paths.is_empty() {
        return None;
    }
    Some((paths, replacements))
}

/// Append `paths` to `out` as markdown images at the fence's indentation.
fn emit_images(
    out: &mut String,
    temps: &mut Vec<PathBuf>,
    idx: &mut usize,
    paths: Vec<PathBuf>,
    indent: usize,
    alt: &str,
) {
    for path in paths {
        let target = path.to_string_lossy().replace('\\', "/");
        for _ in 0..indent {
            out.push(' ');
        }
        out.push_str("![");
        out.push_str(alt);
        out.push_str("](");
        out.push_str(&target);
        out.push_str(")\n\n");
        temps.push(path);
        *idx += 1;
    }
}

/// Replace every SVG picture in a text block — inline `<svg>…</svg>`,
/// `![alt](x.svg)` / `![[x.svg]]` embeds, `<img src="x.svg">` — with
/// a placeholder image whose replacement is the vector form, the
/// same path svg fences take. Without this the PDF lexer prints
/// inline SVG as raw code and rasterises embeds with no fonts.
/// Remote SVGs keep the export's no-network behaviour (alt text).
#[allow(clippy::too_many_arguments)]
fn extract_svg_images(
    text: &str,
    base_dir: Option<&std::path::Path>,
    theme: &Theme,
    font_size: f32,
    max_height_pt: f32,
    max_width_pt: f32,
    idx: &mut usize,
    temps: &mut Vec<PathBuf>,
    replacements: &mut Vec<Replacement>,
) -> String {
    // (start, end, svg source) for each occurrence, in order.
    let mut found: Vec<(usize, usize, String)> = Vec::new();
    let lower = text.to_ascii_lowercase();
    // Inline <svg>…</svg> (skip inside inline code spans on its line).
    let mut at = 0;
    while let Some(rel) = lower[at..].find("<svg") {
        let start = at + rel;
        let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
        let ticks = text[line_start..start].matches('`').count();
        if ticks % 2 == 1 {
            at = start + 4;
            continue;
        }
        match lower[start..].find("</svg>") {
            Some(rel_end) => {
                let end = start + rel_end + "</svg>".len();
                found.push((start, end, text[start..end].to_string()));
                at = end;
            }
            None => break,
        }
    }
    // Embeds: ![alt](path.svg), ![[path.svg|400]], <img src="path.svg">
    let mut scan = 0;
    while scan < text.len() {
        let rest = &text[scan..];
        let candidates = [
            rest.find("![[").map(|i| (i, 0)),
            rest.find("![").map(|i| (i, 1)),
            rest.to_ascii_lowercase().find("<img").map(|i| (i, 2)),
        ];
        let Some((rel, kind)) = candidates.into_iter().flatten().min_by_key(|(i, _)| *i) else {
            break;
        };
        let start = scan + rel;
        let (end, target) = match kind {
            0 => {
                let Some(close) = text[start..].find("]]") else {
                    break;
                };
                let inner = &text[start + 3..start + close];
                let target = inner.split('|').next().unwrap_or("").trim();
                (start + close + 2, target.to_string())
            }
            1 => {
                let Some(close) = text[start..].find("](") else {
                    scan = start + 2;
                    continue;
                };
                let after = &text[start + close + 2..];
                let Some(paren) = after.find(')') else { break };
                let target = after[..paren]
                    .trim()
                    .trim_matches(['<', '>'])
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_string();
                (start + close + 2 + paren + 1, target)
            }
            _ => {
                let Some(close) = text[start..].find('>') else {
                    break;
                };
                let tag = &text[start..start + close];
                let Some(src_at) = tag.to_ascii_lowercase().find("src=") else {
                    scan = start + close + 1;
                    continue;
                };
                let value = tag[src_at + 4..].trim_start_matches(['"', '\'']);
                let target = value
                    .split(['"', '\'', ' ', '>'])
                    .next()
                    .unwrap_or("")
                    .to_string();
                (start + close + 1, target)
            }
        };
        scan = end;
        if !markdown::render::svg::is_svg(&target)
            || target.contains("://")
            || found.iter().any(|(s, e, _)| start >= *s && start < *e)
        {
            continue;
        }
        let path = match base_dir {
            Some(dir) if !std::path::Path::new(&target).is_absolute() => dir.join(&target),
            _ => PathBuf::from(&target),
        };
        if let Ok(source) = std::fs::read_to_string(&path) {
            found.push((start, end, source));
        }
    }
    if found.is_empty() {
        return text.to_string();
    }
    found.sort_by_key(|(start, _, _)| *start);
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for (start, end, source) in found {
        if start < cursor {
            continue;
        }
        out.push_str(&text[cursor..start]);
        match render_fence_files(
            0,
            "svg",
            &source,
            theme,
            font_size,
            max_height_pt,
            max_width_pt,
            *idx,
            replacements.len(),
        ) {
            Some((paths, mut reps)) => {
                replacements.append(&mut reps);
                let mut images = String::new();
                let mut sink_temps = Vec::new();
                emit_images(&mut images, &mut sink_temps, idx, paths, 0, "SVG diagram");
                temps.extend(sink_temps);
                out.push_str("\n\n");
                out.push_str(images.trim_end());
                out.push_str("\n\n");
            }
            // Unparseable SVG: keep the original markup rather than
            // dropping the picture silently.
            None => out.push_str(&text[start..end]),
        }
        cursor = end;
    }
    out.push_str(&text[cursor..]);
    out
}

/// Emoji shortcodes commonly used in notes, mapped to Unicode. The PDF
/// font fallback chain (DejaVu / Noto) covers most of these glyphs.
const EMOJI_SHORTCODES: &[(&str, &str)] = &[
    ("rocket", "▲"),
    ("white_check_mark", "✔"),
    ("warning", "⚠"),
    ("sparkles", "★"),
    ("bug", "●"),
    ("memo", "✎"),
    ("bulb", "☀"),
    ("fire", "▲"),
    ("star", "★"),
    ("heart", "♥"),
    ("thumbsup", "✔"),
    ("+1", "✔"),
    ("tada", "★"),
    ("eyes", "◎"),
    ("wrench", "⚒"),
    ("gear", "⚙"),
    ("lock", "⚿"),
    ("key", "⚿"),
    ("book", "▤"),
    ("books", "▤"),
    ("calendar", "▦"),
    ("clock", "◷"),
    ("pin", "⚲"),
    ("pushpin", "⚲"),
    ("link", "∞"),
    ("mag", "⌕"),
    ("pencil", "✎"),
    ("x", "✗"),
    ("heavy_check_mark", "✔"),
    ("question", "?"),
    ("exclamation", "!"),
    ("information_source", "i"),
    ("zap", "↯"),
    ("package", "▣"),
    ("chart_with_upwards_trend", "↗"),
    ("chart_with_downwards_trend", "↘"),
    ("moneybag", "$"),
    ("computer", "▭"),
    ("iphone", "▯"),
    ("globe_with_meridians", "◎"),
    ("art", "◐"),
    ("musical_note", "♪"),
    ("camera", "◎"),
    ("hourglass", "◷"),
    ("construction", "⚠"),
    ("recycle", "♻"),
    ("bell", "♪"),
    ("bookmark", "⚲"),
    ("label", "⚲"),
    ("test_tube", "⚗"),
];

fn emoji_for(shortcode: &str) -> Option<&'static str> {
    EMOJI_SHORTCODES
        .iter()
        .find(|(name, _)| *name == shortcode)
        .map(|(_, glyph)| *glyph)
}

/// Remove `%% ... %%` Obsidian comments (inline and multi-line),
/// leaving `%%` inside inline code spans literal.
fn strip_obsidian_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        // Find the next %% that is not inside a code span on its line.
        let mut in_code = false;
        let mut found = None;
        let bytes = rest.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'`' => in_code = !in_code,
                b'\n' => in_code = false,
                b'%' if !in_code && bytes.get(i + 1) == Some(&b'%') => {
                    found = Some(i);
                    break;
                }
                _ => {}
            }
            i += 1;
        }
        let Some(start) = found else {
            out.push_str(rest);
            return out;
        };
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find("%%") {
            Some(end) => rest = &after[end + 2..],
            None => {
                out.push_str(&rest[start..]);
                return out;
            }
        }
    }
}

/// Inline transforms for one line segment outside code spans.
fn preprocess_inline(segment: &str, base_dir: Option<&std::path::Path>) -> String {
    let mut s = segment.to_string();

    // Embeds first: ![[target]] / ![[image.png|400]]
    while let Some(start) = s.find("![[") {
        let Some(rel_end) = s[start..].find("]]") else {
            break;
        };
        let inner = s[start + 3..start + rel_end].to_string();
        let (target, _size) = match inner.split_once('|') {
            Some((t, sz)) => (t.trim(), Some(sz.trim())),
            None => (inner.trim(), None),
        };
        let is_image = ["png", "jpg", "jpeg", "gif", "webp", "svg", "bmp"]
            .iter()
            .any(|ext| target.to_lowercase().ends_with(&format!(".{ext}")));
        let replacement = if is_image {
            match base_dir.map(|d| d.join(target)).filter(|p| p.exists()) {
                Some(path) => format!("![{target}]({})", path.display()),
                None => format!("*[Embedded image: {target}]*"),
            }
        } else {
            format!("*[Embedded: {target}]*")
        };
        s.replace_range(start..start + rel_end + 2, &replacement);
    }

    // Wikilinks: [[target|alias]] -> alias, [[target#heading]] -> target
    while let Some(start) = s.find("[[") {
        let Some(rel_end) = s[start..].find("]]") else {
            break;
        };
        let inner = s[start + 2..start + rel_end].to_string();
        let label = match inner.split_once('|') {
            Some((_, alias)) => alias.trim().to_string(),
            None => inner
                .split(['#', '^'])
                .next()
                .unwrap_or(&inner)
                .trim()
                .to_string(),
        };
        s.replace_range(start..start + rel_end + 2, &label);
    }

    // Local relative images -> absolute (renderer resolves against CWD,
    // not the note's folder). Remote images keep alt-text placeholder
    // behaviour of the renderer (no network fetch in export).
    if let Some(dir) = base_dir {
        let mut out = String::with_capacity(s.len());
        let mut rest = s.as_str();
        while let Some(start) = rest.find("](") {
            out.push_str(&rest[..start + 2]);
            let after = &rest[start + 2..];
            let Some(end) = after.find(')') else {
                out.push_str(after);
                rest = "";
                break;
            };
            let target = after[..end].trim();
            let path_part = target.split_whitespace().next().unwrap_or(target);
            let is_remote = path_part.starts_with("http://")
                || path_part.starts_with("https://")
                || path_part.starts_with("data:");
            if !is_remote && !path_part.starts_with('/') && !path_part.starts_with('#') {
                let candidate = dir.join(path_part);
                if candidate.exists() {
                    out.push_str(&candidate.display().to_string());
                    out.push(')');
                    rest = &after[end + 1..];
                    continue;
                }
            }
            out.push_str(&after[..=end]);
            rest = &after[end + 1..];
        }
        out.push_str(rest);
        s = out;
    }

    // Raw emoji have no glyph in the embedded text fonts (and colour
    // emoji fonts embed broken), so map common ones to symbols the
    // body font covers instead of printing tofu boxes.
    for (from, to) in [
        ("🚀", "▲"),
        ("✅", "✔"),
        ("⚠️", "⚠"),
        ("✨", "★"),
        ("🐛", "●"),
        ("📝", "✎"),
        ("💡", "☀"),
        ("🔥", "▲"),
        ("🎉", "★"),
        ("👍", "✔"),
        ("❤️", "♥"),
        ("⭐", "★"),
        ("📌", "⚲"),
        ("🔗", "∞"),
        ("📚", "▤"),
        ("📖", "▤"),
        ("🗓️", "▦"),
        ("📅", "▦"),
        ("⏰", "◷"),
        ("🔒", "⚿"),
        ("🔑", "⚿"),
        ("⚙️", "⚙"),
        ("🛠️", "⚒"),
        ("🧪", "⚗"),
        ("📦", "▣"),
        ("💻", "▭"),
        ("📱", "▯"),
        ("🌐", "◎"),
        ("🎨", "◐"),
        ("🎵", "♪"),
        ("🔔", "♪"),
        ("♻️", "♻"),
        ("🚧", "⚠"),
        ("❓", "?"),
        ("❗", "!"),
        ("ℹ️", "i"),
        ("⚡", "↯"),
        ("📈", "↗"),
        ("📉", "↘"),
        ("💰", "$"),
    ] {
        s = s.replace(from, to);
    }

    // Inline HTML the PDF lexer leaves literal.
    for (from, to) in [
        ("<br>", "  \n"),
        ("<br/>", "  \n"),
        ("<br />", "  \n"),
        ("<kbd>", "`"),
        ("</kbd>", "`"),
        ("<mark>", "=="),
        ("</mark>", "=="),
        ("<del>", "~~"),
        ("</del>", "~~"),
        ("<ins>", ""),
        ("</ins>", ""),
        ("<small>", ""),
        ("</small>", ""),
        ("<u>", ""),
        ("</u>", ""),
    ] {
        s = s.replace(from, to);
    }

    // Emoji shortcodes :rocket: -> glyph (only known names, so times
    // like 12:30:45 and URLs are untouched).
    let mut out = String::with_capacity(s.len());
    let mut rest = s.as_str();
    while let Some(start) = rest.find(':') {
        let after = &rest[start + 1..];
        let name_len = after
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '+' || *c == '-')
            .map(|c| c.len_utf8())
            .sum::<usize>();
        if name_len > 0
            && after[name_len..].starts_with(':')
            && let Some(glyph) = emoji_for(&after[..name_len])
        {
            out.push_str(&rest[..start]);
            out.push_str(glyph);
            rest = &after[name_len + 1..];
        } else {
            out.push_str(&rest[..=start]);
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// Apply inline transforms outside `code spans` (backtick-delimited).
fn preprocess_line(line: &str, base_dir: Option<&std::path::Path>) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    loop {
        match rest.find('`') {
            None => {
                out.push_str(&preprocess_inline(rest, base_dir));
                break;
            }
            Some(start) => {
                let run = rest[start..].chars().take_while(|c| *c == '`').count();
                let ticks = &rest[start..start + run];
                match rest[start + run..].find(ticks) {
                    Some(rel) => {
                        out.push_str(&preprocess_inline(&rest[..start], base_dir));
                        out.push_str(&rest[start..start + run + rel + run]);
                        rest = &rest[start + run + rel + run..];
                    }
                    None => {
                        out.push_str(&preprocess_inline(rest, base_dir));
                        break;
                    }
                }
            }
        }
    }
    out
}

/// Inline math inside a table cell breaks the backend's row-height
/// measure: `count_wrapped_lines` does not count the rendered math
/// width, so a cell that wraps to 3 lines is given a 2-line row and
/// the last line collides with the next row (MD 2026-12-25, DBMS
/// table with `$\sigma$`/`$\bowtie$`). Flatten simple inline math in
/// table rows to the Unicode glyphs it renders as, so measuring and
/// drawing see the same text. Code spans are left alone.
fn table_math_to_unicode(line: &str) -> String {
    fn glyph(cmd: &str) -> Option<&'static str> {
        Some(match cmd {
            "alpha" => "\u{03b1}",
            "beta" => "\u{03b2}",
            "gamma" => "\u{03b3}",
            "delta" => "\u{03b4}",
            "epsilon" => "\u{03b5}",
            "theta" => "\u{03b8}",
            "lambda" => "\u{03bb}",
            "mu" => "\u{03bc}",
            "pi" => "\u{03c0}",
            "rho" => "\u{03c1}",
            "sigma" => "\u{03c3}",
            "tau" => "\u{03c4}",
            "phi" => "\u{03c6}",
            "omega" => "\u{03c9}",
            "Sigma" => "\u{03a3}",
            "Pi" => "\u{03a0}",
            "Delta" => "\u{0394}",
            "Omega" => "\u{03a9}",
            "bowtie" => "\u{22c8}",
            "div" => "\u{00f7}",
            "times" => "\u{00d7}",
            "leq" => "\u{2264}",
            "geq" => "\u{2265}",
            "neq" => "\u{2260}",
            "approx" => "\u{2248}",
            "infty" => "\u{221e}",
            "sum" => "\u{2211}",
            "prod" => "\u{220f}",
            "in" => "\u{2208}",
            "notin" => "\u{2209}",
            "subset" => "\u{2282}",
            "supset" => "\u{2283}",
            "cup" => "\u{222a}",
            "cap" => "\u{2229}",
            "emptyset" => "\u{2205}",
            "forall" => "\u{2200}",
            "exists" => "\u{2203}",
            "rightarrow" => "\u{2192}",
            "leftarrow" => "\u{2190}",
            "Rightarrow" => "\u{21d2}",
            "cdot" => "\u{00b7}",
            "pm" => "\u{00b1}",
            "sqrt" => "\u{221a}",
            _ => return None,
        })
    }
    fn flatten_math(math: &str) -> String {
        let mut out = String::new();
        let mut rest = math;
        while let Some(pos) = rest.find('\\') {
            out.push_str(&rest[..pos]);
            let after = &rest[pos + 1..];
            let name_len = after
                .chars()
                .take_while(|c| c.is_ascii_alphabetic())
                .map(|c| c.len_utf8())
                .sum::<usize>();
            if name_len == 0 {
                rest = after;
                continue;
            }
            match glyph(&after[..name_len]) {
                Some(g) => out.push_str(g),
                None => out.push_str(&after[..name_len]),
            }
            rest = &after[name_len..];
        }
        out.push_str(rest);
        out.chars().filter(|c| !matches!(c, '{' | '}')).collect()
    }
    fn flatten_segment(seg: &str) -> String {
        let mut out = String::with_capacity(seg.len());
        let mut rest = seg;
        while let Some(start) = rest.find('$') {
            if rest[start..].starts_with("$$") {
                out.push_str(&rest[..start + 2]);
                rest = &rest[start + 2..];
                continue;
            }
            let Some(rel) = rest[start + 1..].find('$') else {
                break;
            };
            out.push_str(&rest[..start]);
            out.push_str(&flatten_math(&rest[start + 1..start + 1 + rel]));
            rest = &rest[start + 1 + rel + 1..];
        }
        out.push_str(rest);
        out
    }
    // Skip `code spans`: a literal $...$ there is not math.
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    loop {
        match rest.find('`') {
            None => {
                out.push_str(&flatten_segment(rest));
                break;
            }
            Some(start) => {
                let run = rest[start..].chars().take_while(|c| *c == '`').count();
                let ticks = &rest[start..start + run];
                match rest[start + run..].find(ticks) {
                    Some(rel) => {
                        out.push_str(&flatten_segment(&rest[..start]));
                        out.push_str(&rest[start..start + run + rel + run]);
                        rest = &rest[start + run + rel + run..];
                    }
                    None => {
                        out.push_str(&flatten_segment(rest));
                        break;
                    }
                }
            }
        }
    }
    out
}

/// Prepare a text block (no fenced code) for the PDF renderer: Obsidian
/// syntax the lexer does not know is normalised instead of printed
/// literally. Fenced blocks never pass through here.
fn preprocess_text(text: &str, base_dir: Option<&std::path::Path>) -> String {
    let text = strip_obsidian_comments(text);
    let mut out_lines: Vec<String> = Vec::new();
    let mut in_footnote_continuation = false;
    for raw_line in text.lines() {
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim();

        // Whitespace-only lines must be truly empty: an indented
        // blank line (4+ spaces / a tab, common in copied notes)
        // parses as an empty indented code block, which the backend
        // paints as a grey bar between list items / paragraphs.
        if trimmed.is_empty() {
            out_lines.push(String::new());
            continue;
        }

        // Abbreviation definitions *[HTML]: ... are metadata.
        if trimmed.starts_with("*[") && trimmed.contains("]:") {
            continue;
        }
        // HTML block wrappers: keep children, drop the tags.
        if matches!(
            trimmed,
            "</details>" | "</div>" | "</section>" | "</center>"
        ) || (trimmed.starts_with("<div") && trimmed.ends_with('>'))
            || (trimmed.starts_with("<section") && trimmed.ends_with('>'))
            || (trimmed.starts_with("<center") && trimmed.ends_with('>'))
        {
            continue;
        }
        if trimmed == "<details>" || trimmed.starts_with("<details ") {
            continue;
        }
        if let Some(summary) = trimmed
            .strip_prefix("<summary>")
            .and_then(|r| r.strip_suffix("</summary>"))
        {
            out_lines.push(format!("**{}**", summary.trim()));
            continue;
        }

        // Footnote continuation paragraphs (4-space indent after a
        // definition) would render as a code block; fold into the
        // definition line.
        let is_footnote_def = trimmed.starts_with("[^") && trimmed.contains("]:");
        if in_footnote_continuation && line.starts_with("    ") && !trimmed.is_empty() {
            if let Some(last) = out_lines.iter_mut().rev().find(|l| !l.trim().is_empty()) {
                last.push(' ');
                last.push_str(trimmed);
            }
            continue;
        }
        if is_footnote_def {
            in_footnote_continuation = true;
        } else if !trimmed.is_empty() && !line.starts_with("    ") {
            in_footnote_continuation = false;
        }

        let mut line = preprocess_line(line, base_dir);

        // Callout fold markers: > [!NOTE]- Title / > [!TIP]+ Title
        let t = line.trim_start().to_string();
        if let Some(rest) = t.strip_prefix("> [!")
            && let Some(close) = rest.find(']')
        {
            let after = &rest[close + 1..];
            if let Some(title) = after.strip_prefix('-').or_else(|| after.strip_prefix('+')) {
                let indent = &line[..line.len() - t.len()];
                line = format!("{indent}> [!{}]{}", &rest[..close], title);
            }
        }

        // Extended task states: - [/] doing, - [-] cancelled, - [>] deferred
        for (from, to) in [
            ("- [/] ", "- [ ] (in progress) "),
            ("- [-] ", "- [x] (cancelled) "),
            ("- [>] ", "- [ ] (deferred) "),
            ("- [<] ", "- [ ] (scheduled) "),
            ("- [!] ", "- [ ] (important) "),
            ("- [?] ", "- [ ] (question) "),
        ] {
            if let Some(pos) = line.find(from) {
                line.replace_range(pos..pos + from.len(), to);
            }
        }

        // Heading attribute {#custom-id}
        if line.trim_start().starts_with('#')
            && let Some(open) = line.rfind(" {#")
            && line.trim_end().ends_with('}')
        {
            line.truncate(open);
        }

        // Block id anchor ^some-id at end of a paragraph line.
        if let Some(pos) = line.rfind(" ^") {
            let tail = &line[pos + 2..];
            if !tail.is_empty()
                && tail
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            {
                line.truncate(pos);
            }
        }

        // ==highlight== inside table cells renders blank in the PDF
        // lexer; bold keeps the emphasis visible there.
        if line.trim_start().starts_with('|') {
            line = line.replace("==", "**");
            line = table_math_to_unicode(&line);
        }

        out_lines.push(line);
    }
    let mut out = out_lines.join("\n");
    if text.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// Split YAML frontmatter off, returning (title, author, body).
fn split_frontmatter(markdown: &str) -> (Option<String>, Option<String>, &str) {
    let Some(rest) = markdown
        .strip_prefix("---\n")
        .or_else(|| markdown.strip_prefix("---\r\n"))
    else {
        return (None, None, markdown);
    };
    let Some(end) = rest.find("\n---") else {
        return (None, None, markdown);
    };
    let yaml = &rest[..end];
    let after = &rest[end + 4..];
    let body = after.strip_prefix('\n').unwrap_or(after);
    let field = |name: &str| {
        yaml.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            (key.trim() == name).then(|| {
                value
                    .trim()
                    .trim_matches('"')
                    .trim_matches('\'')
                    .to_string()
            })
        })
    };
    (field("title"), field("author"), body)
}

/// Options for a headless PDF export (dialog defaults).
pub struct PdfExportOptions {
    pub theme: &'static str,
    pub page_size: PageSize,
    pub orientation: Orientation,
    pub align: Align,
    pub toc: bool,
    pub body_font: String,
    pub code_font: String,
    pub title: String,
    pub author: String,
    pub subject: String,
    pub font_size: f32,
    pub line_height: f32,
    /// Margins in mm: top, right, bottom, left.
    pub margins_mm: (f32, f32, f32, f32),
    /// Note folder, for resolving relative image/embed paths.
    pub base_dir: Option<PathBuf>,
    /// Florilegium margin garden (None = plain margins).
    pub florilegium: Option<crate::pdf_florilegium::FlorilegiumSettings>,
    pub watermark: Option<crate::pdf_watermark::WatermarkSettings>,
    pub page_numbers: Option<crate::pdf_watermark::PageNumberSettings>,
    pub background: Option<crate::pdf_watermark::BackgroundSettings>,
    /// AES-256 password lock (None/off = plain PDF).
    pub security: Option<crate::pdf_security::PdfSecurity>,
}

impl Default for PdfExportOptions {
    fn default() -> Self {
        Self {
            theme: "default",
            page_size: PageSize::A4,
            orientation: Orientation::Portrait,
            align: Align::Left,
            toc: false,
            body_font: "Noto Sans".to_string(),
            code_font: "DejaVu Sans Mono".to_string(),
            title: String::new(),
            author: String::new(),
            subject: String::new(),
            font_size: 11.0,
            line_height: 1.5,
            margins_mm: (22.6, 22.6, 22.6, 22.6),
            base_dir: None,
            florilegium: None,
            watermark: None,
            page_numbers: None,
            background: None,
            security: None,
        }
    }
}

/// Font selection for the backend. Geist/Geist Mono are bundled with the
/// app (OFL) so they embed even where the system lacks them; every other
/// family resolves from system fonts with a coverage fallback chain.
fn font_config(body_font: &str, code_font: &str) -> FontConfig {
    let mut fonts = FontConfig::new().with_fallback_fonts([
        "Noto Sans",
        "DejaVu Sans",
        "Noto Serif",
        "Symbola",
        "DejaVu Sans Mono",
    ]);
    fonts = if body_font.eq_ignore_ascii_case("Geist") {
        fonts
            .with_default_font_source(FontSource::bytes(include_bytes!(
                "../../crates/ui/assets/fonts/Geist.ttf"
            )))
            .add_fallback_font_source(FontSource::bytes(include_bytes!(
                "../../crates/ui/assets/fonts/Geist-Bold.ttf"
            )))
    } else {
        fonts.with_default_font(body_font)
    };
    if code_font.eq_ignore_ascii_case("Geist Mono") {
        fonts.with_code_font_source(FontSource::bytes(include_bytes!(
            "../../crates/ui/assets/fonts/GeistMono.ttf"
        )))
    } else {
        fonts.with_code_font(code_font)
    }
}

/// Export markdown (body only; frontmatter is metadata) to PDF bytes.
/// Synchronous core of the export dialog, so the CLI and tests can use it.
pub fn export_markdown_to_pdf(markdown: &str, opts: &PdfExportOptions) -> Result<Vec<u8>, String> {
    // Headless callers (CLI/tests) never ran app startup; without this
    // syntax::highlight returns None and code exports monochrome.
    static INSTALL: std::sync::Once = std::sync::Once::new();
    INSTALL.call_once(syntax::grammars::install);

    let (fm_title, fm_author, markdown) = split_frontmatter(markdown);
    let title = if opts.title.is_empty() {
        fm_title.unwrap_or_default()
    } else {
        opts.title.clone()
    };
    let author = if opts.author.is_empty() {
        fm_author.unwrap_or_default()
    } else {
        opts.author.clone()
    };
    let (mt, mr, mb, ml) = opts.margins_mm;
    let (mt, mb) = opts
        .page_numbers
        .as_ref()
        .map_or((mt, mb), |pn| pn.safe_margins_mm(mt, mb));
    // Florilegium: the garden strip becomes the left margin.
    let ml = match &opts.florilegium {
        Some(fl) if fl.enabled => ml.max(fl.margin_mm),
        _ => ml,
    };
    let toml = build_config_toml(
        opts.theme,
        opts.page_size,
        opts.orientation,
        opts.align,
        opts.toc,
        &title,
        &author,
        &opts.subject,
        opts.font_size,
        opts.line_height,
        mt,
        mr,
        mb,
        ml,
        !opts.page_numbers.as_ref().is_some_and(|pn| pn.enabled),
    );
    let (max_code_width_pt, max_code_height_pt) =
        page_content_size_pt(opts.page_size, opts.orientation, mt, mb, ml, mr);
    let render_font_size = opts.font_size.clamp(6.0, 72.0);
    let mut paper_theme = Theme::for_appearance(Appearance::Light);
    paper_theme.font_sans = opts.body_font.clone().into();
    paper_theme.font_mono = opts.code_font.clone().into();

    let mut out = String::with_capacity(markdown.len());
    let mut temps: Vec<PathBuf> = Vec::new();
    let mut replacements: Vec<Replacement> = Vec::new();
    let mut idx = 0usize;
    for block in split_blocks(markdown) {
        match block {
            Block::Text(text) => {
                let text = extract_svg_images(
                    &text,
                    opts.base_dir.as_deref(),
                    &paper_theme,
                    render_font_size,
                    max_code_height_pt,
                    max_code_width_pt,
                    &mut idx,
                    &mut temps,
                    &mut replacements,
                );
                out.push_str(&preprocess_text(&text, opts.base_dir.as_deref()))
            }
            Block::Fence {
                indent,
                lang,
                code,
                raw,
            } => {
                let alt = if lang == "mermaid" {
                    "Mermaid diagram"
                } else if lang == "chart" {
                    "Chart"
                } else {
                    "Code block"
                };
                match render_fence_files(
                    indent,
                    &lang,
                    &code,
                    &paper_theme,
                    render_font_size,
                    max_code_height_pt,
                    max_code_width_pt,
                    idx,
                    replacements.len(),
                ) {
                    Some((paths, mut reps)) => {
                        replacements.append(&mut reps);
                        emit_images(&mut out, &mut temps, &mut idx, paths, indent, alt)
                    }
                    None if fence_has_content(&raw) => out.push_str(&raw),
                    None => {}
                }
            }
        }
    }

    let result = (|| -> Result<Vec<u8>, String> {
        let style =
            load_config_strict_with_overrides(ConfigSource::Default, Some(opts.theme), Some(&toml))
                .map_err(|e| e.to_string())?;
        let fonts = font_config(&opts.body_font, &opts.code_font);
        markdown2pdf::parse_into_bytes_with_style(out, style, Some(&fonts))
            .map_err(|e| e.to_string())
    })();
    for temp in temps {
        crate::diagnostics::warn_on_err(
            "removing PDF export temp file",
            std::fs::remove_file(temp),
        );
    }
    let overlay = opts.florilegium.as_ref().filter(|fl| fl.enabled).map(|fl| {
        let (headings, initial) = crate::pdf_florilegium::headings_and_initial(markdown);
        FlOverlay {
            settings: fl.clone(),
            left_margin_pt: ml * 2.835,
            top_margin_pt: mt * 2.835,
            headings,
            initial,
        }
    });
    let marks = MarkOverlays {
        background: opts.background.clone(),
        watermark: opts.watermark.clone(),
        page_numbers: opts.page_numbers.clone(),
        body_font: opts.body_font.clone(),
    };
    let bytes =
        result.map(|bytes| post_process_pdf(bytes, &replacements, overlay.as_ref(), &marks))?;
    match &opts.security {
        Some(sec) if sec.enabled => crate::pdf_security::encrypt_pdf(bytes, sec),
        _ => Ok(bytes),
    }
}

pub fn open_export_dialog(app: &mut NotesApp, _window: &mut Window, cx: &mut Context<NotesApp>) {
    let Some((note_title, markdown, note_path)) = app.active_note_export_info() else {
        app.pdf_export_state_mut().error = Some("No active note to export.".to_string());
        app.pdf_export_state_mut().open = true;
        cx.notify();
        return;
    };

    // Plugin markdown post-processors transform the export copy
    // only; the stored note is never touched (see `plugins.rs`).
    let export_path = note_path
        .as_ref()
        .map(|path| path.to_string_lossy().to_string());
    let markdown = app.apply_plugin_post_processors(&markdown, export_path.as_deref(), cx);

    let mut default_name = if note_title.trim().is_empty() {
        "note".to_string()
    } else {
        note_title
    };
    default_name = sanitize_filename(&default_name);
    if default_name.to_lowercase().ends_with(".pdf") {
        default_name.truncate(default_name.len().saturating_sub(4));
    }
    default_name.push_str(".pdf");

    let state = app.pdf_export_state();
    let theme = state.theme;
    let page_size = state.page_size;
    let orientation = state.orientation;
    let align = state.align;
    let toc = state.toc;
    let body_font = state.body_font.clone();
    let code_font = state.code_font.clone();
    let title = field_value(&state.title, cx);
    let author = field_value(&state.author, cx);
    let subject = field_value(&state.subject, cx);
    let font_size = parse_f32(&field_value(&state.font_size, cx), 11.0);
    let line_height = parse_f32(&field_value(&state.line_height, cx), 1.5);
    let mt = parse_f32(&field_value(&state.margin_top, cx), 22.6);
    let mr = parse_f32(&field_value(&state.margin_right, cx), 22.6);
    let mb = parse_f32(&field_value(&state.margin_bottom, cx), 22.6);
    let (mt, mb) = state.page_numbers.safe_margins_mm(mt, mb);
    let ml = parse_f32(&field_value(&state.margin_left, cx), 22.6);
    let florilegium = state.florilegium.clone();
    let mut security = state.security.clone();
    security.user_password = field_value(&state.security_user, cx);
    security.owner_password = field_value(&state.security_owner, cx);
    if let Err(err) = security.validate(&field_value(&state.security_confirm, cx)) {
        let st = app.pdf_export_state_mut();
        st.exporting = false;
        st.error = Some(err);
        st.tab = PdfTab::Security;
        cx.notify();
        return;
    }
    let marks = MarkOverlays {
        background: Some(state.background.clone()),
        watermark: Some(state.watermark.clone()),
        page_numbers: Some(state.page_numbers.clone()),
        body_font: body_font.clone(),
    };
    // Florilegium: the garden strip becomes the left margin.
    let ml = if florilegium.enabled {
        ml.max(florilegium.margin_mm)
    } else {
        ml
    };
    let (fl_headings, fl_initial) = crate::pdf_florilegium::headings_and_initial(&markdown);

    let dir = note_path
        .as_ref()
        .and_then(|p| p.parent().map(PathBuf::from))
        .or_else(|| app.vault_path().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."));
    // Default: save beside the note, in-app, never overwriting an
    // earlier export. The native dialog opens only when the user
    // pressed the dialog's explicit "Save as…" button.
    let save_as = std::mem::take(&mut app.pdf_export_state_mut().save_as_next);
    let receiver = if save_as {
        Some(cx.prompt_for_new_path(&dir, Some(&default_name)))
    } else {
        None
    };
    let default_path = crate::explorer_ops::unique_save_path(&dir, &default_name, |p| p.exists());

    cx.spawn(async move |this, cx| {
        let chosen = match receiver {
            Some(receiver) => receiver.await.ok().and_then(|r| r.ok()).flatten(),
            None => Some(default_path),
        };
        let Some(path) = chosen else {
            this.update(cx, |this, cx| {
                let st = this.pdf_export_state_mut();
                st.exporting = false;
                st.progress = 0;
                st.progress_label.clear();
                cx.notify();
            })
            .ok();
            return;
        };
        let mut path = path;
        if path.extension().is_none() {
            path.set_extension("pdf");
        }

        this.update(cx, |this, cx| {
            let st = this.pdf_export_state_mut();
            st.exporting = true;
            st.error = None;
            st.progress = 5;
            st.progress_label = "Preparing markdown…".to_string();
            st.status = Some("Exporting PDF…".to_string());
            cx.notify();
        })
        .ok();

        let toml = build_config_toml(
            theme,
            page_size,
            orientation,
            align,
            toc,
            &title,
            &author,
            &subject,
            font_size,
            line_height,
            mt,
            mr,
            mb,
            ml,
            !marks.page_numbers.as_ref().is_some_and(|pn| pn.enabled),
        );

        let blocks = split_blocks(&markdown);
        let mermaid_total = blocks.iter().filter(|block| block.is_mermaid()).count();
        let code_total = blocks
            .iter()
            .filter(|block| block.rasterized() && !block.is_mermaid())
            .count();
        this.update(cx, |this, cx| {
            let st = this.pdf_export_state_mut();
            st.progress = 10;
            st.progress_label = match (mermaid_total, code_total) {
                (0, 0) => "Preparing document…".to_string(),
                (m, 0) => format!(
                    "Rendering {m} mermaid diagram{}…",
                    if m == 1 { "" } else { "s" }
                ),
                (0, c) => format!(
                    "Highlighting {c} code block{}…",
                    if c == 1 { "" } else { "s" }
                ),
                (m, c) => format!(
                    "Rendering {m} diagram{} and {c} code block{}…",
                    if m == 1 { "" } else { "s" },
                    if c == 1 { "" } else { "s" }
                ),
            };
            cx.notify();
        })
        .ok();

        let (max_code_width_pt, max_code_height_pt) =
            page_content_size_pt(page_size, orientation, mt, mb, ml, mr);
        let render_font_size = font_size.clamp(6.0, 72.0);
        let mut paper_theme = Theme::for_appearance(Appearance::Light);
        paper_theme.font_sans = body_font.clone().into();
        paper_theme.font_mono = code_font.clone().into();
        let note_dir = note_path
            .as_ref()
            .and_then(|p| p.parent().map(PathBuf::from));

        // One background job per fenced block: the bar then tracks real work
        // instead of sitting at one value through a single long job.
        let total = (mermaid_total + code_total).max(1);
        let mut done = 0usize;
        let mut mermaid_done = 0usize;
        let mut code_done = 0usize;
        let mut out = String::with_capacity(markdown.len());
        let mut temps: Vec<PathBuf> = Vec::new();
        let mut replacements: Vec<Replacement> = Vec::new();
        let mut idx = 0usize;

        for block in blocks {
            match block {
                Block::Text(text) => {
                    let text = extract_svg_images(
                        &text,
                        note_dir.as_deref(),
                        &paper_theme,
                        render_font_size,
                        max_code_height_pt,
                        max_code_width_pt,
                        &mut idx,
                        &mut temps,
                        &mut replacements,
                    );
                    out.push_str(&preprocess_text(&text, note_dir.as_deref()))
                }
                Block::Fence {
                    indent,
                    lang,
                    code,
                    raw,
                } => {
                    let is_mermaid = lang == "mermaid";
                    let rasterizable = !lang.is_empty();
                    let theme = paper_theme.clone();
                    let base_index = replacements.len();
                    let paths = cx
                        .background_executor()
                        .spawn(async move {
                            render_fence_files(
                                indent,
                                &lang,
                                &code,
                                &theme,
                                render_font_size,
                                max_code_height_pt,
                                max_code_width_pt,
                                idx,
                                base_index,
                            )
                        })
                        .await;
                    let alt = if is_mermaid {
                        "Mermaid diagram"
                    } else {
                        "Code block"
                    };
                    match paths {
                        Some((paths, mut reps)) => {
                            replacements.append(&mut reps);
                            emit_images(&mut out, &mut temps, &mut idx, paths, indent, alt)
                        }
                        None if fence_has_content(&raw) => out.push_str(&raw),
                        None => {}
                    }
                    if !rasterizable {
                        continue;
                    }
                    done += 1;
                    let label = if is_mermaid {
                        mermaid_done += 1;
                        format!("Rendering diagram {mermaid_done} of {mermaid_total}…")
                    } else {
                        code_done += 1;
                        format!("Highlighting code block {code_done} of {code_total}…")
                    };
                    let progress = 10 + (65 * done) / total;
                    let progress = progress.min(75) as u8;
                    this.update(cx, |this, cx| {
                        let st = this.pdf_export_state_mut();
                        st.progress = progress;
                        st.progress_label = label;
                        cx.notify();
                    })
                    .ok();
                }
            }
        }
        let markdown = out;

        this.update(cx, |this, cx| {
            let st = this.pdf_export_state_mut();
            st.progress = 75;
            st.progress_label = "Generating PDF layout…".to_string();
            cx.notify();
        })
        .ok();

        let pdf_job = cx.background_executor().spawn({
            let body_font = body_font.clone();
            let code_font = code_font.clone();
            let toml = toml.clone();
            async move {
                let result = (|| -> Result<Vec<u8>, String> {
                    let style = load_config_strict_with_overrides(
                        ConfigSource::Default,
                        Some(theme),
                        Some(&toml),
                    )
                    .map_err(|e| e.to_string())?;
                    let fonts = font_config(&body_font, &code_font);
                    markdown2pdf::parse_into_bytes_with_style(markdown, style, Some(&fonts))
                        .map_err(|e| e.to_string())
                        .and_then(|bytes| {
                            let overlay = if florilegium.enabled {
                                Some(FlOverlay {
                                    settings: florilegium.clone(),
                                    left_margin_pt: ml * 2.835,
                                    top_margin_pt: mt * 2.835,
                                    headings: fl_headings.clone(),
                                    initial: fl_initial,
                                })
                            } else {
                                None
                            };
                            let bytes =
                                post_process_pdf(bytes, &replacements, overlay.as_ref(), &marks);
                            if security.enabled {
                                crate::pdf_security::encrypt_pdf(bytes, &security)
                            } else {
                                Ok(bytes)
                            }
                        })
                })();
                // Temp diagram files are no longer needed after parsing.
                for temp in temps {
                    crate::diagnostics::warn_on_err(
                        "removing PDF export temp file",
                        std::fs::remove_file(temp),
                    );
                }
                result
            }
        });
        let result = pdf_job.await;

        this.update(cx, |this, cx| {
            let st = this.pdf_export_state_mut();
            st.progress = 95;
            st.progress_label = "Saving file…".to_string();
            cx.notify();
        })
        .ok();

        let (path_for_save, save_result) = match result {
            Ok(bytes) => {
                let path_for_save = path.clone();
                let save_job = cx.background_executor().spawn(async move {
                    // Atomic: overwriting an existing PDF export must
                    // not truncate it on failure (data-safety guarantee).
                    crate::save::atomic_write_bytes(&path_for_save, &bytes)
                        .map_err(|e| e.to_string())
                        .map(|_| path_for_save)
                });
                match save_job.await {
                    Ok(saved) => (saved, Ok(())),
                    Err(err) => (path.clone(), Err(err)),
                }
            }
            Err(err) => (path.clone(), Err(err)),
        };

        this.update(cx, |this, cx| {
            let st = this.pdf_export_state_mut();
            st.exporting = false;
            st.progress = 0;
            st.progress_label.clear();
            match save_result {
                Ok(()) => {
                    // Passwords are single-export: clear fields + state.
                    st.security.user_password.clear();
                    st.security.owner_password.clear();
                    let fields = [
                        st.security_user.clone(),
                        st.security_confirm.clone(),
                        st.security_owner.clone(),
                    ];
                    for field in fields {
                        field.update(cx, |f, cx| f.set_content(String::new(), cx));
                    }
                    st.error = None;
                    st.status = Some(format!("Exported PDF to {}", path_for_save.display()));
                    st.last_path = Some(path_for_save.clone());
                    this.show_notice(format!("Exported PDF to {}", path_for_save.display()), cx);
                }
                Err(err) => {
                    st.status = None;
                    st.error = Some(err);
                }
            }
            cx.notify();
        })
        .ok();
        // Export allocations (lopdf docs, diagram rasters, garden
        // shapes) are all dropped by now; return the heap peak to
        // the OS instead of holding it as RSS.
        release_export_memory("PDF export");
    })
    .detach();
}

fn build_config_toml(
    _theme: &str,
    page_size: PageSize,
    orientation: Orientation,
    align: Align,
    toc: bool,
    title: &str,
    author: &str,
    subject: &str,
    font_size: f32,
    line_height: f32,
    mt: f32,
    mr: f32,
    mb: f32,
    ml: f32,
    backend_footer: bool,
) -> String {
    let mut out = String::new();
    out.push_str("[page]\n");
    out.push_str(&format!("size = \"{}\"\n", page_size.config_value()));
    out.push_str(&format!(
        "orientation = \"{}\"\n",
        orientation.config_value()
    ));
    out.push_str(&format!(
        "margins = {{ top = {:.2}, right = {:.2}, bottom = {:.2}, left = {:.2} }}\n",
        mt, mr, mb, ml
    ));

    out.push_str("\n[defaults]\n");
    out.push_str(&format!(
        "font_size_pt = {:.2}\n",
        font_size.clamp(6.0, 72.0)
    ));
    out.push_str(&format!(
        "line_height = {:.2}\n",
        line_height.clamp(0.8, 4.0)
    ));

    out.push_str("\n[paragraph]\n");
    out.push_str(&format!("text_align = \"{}\"\n", align.config_value()));

    // The backend footer is the default page number; when the Watermark &
    // Pages numbers are on, ours replace it (both at bottom-center collided
    // with each other and with the last body line).
    if backend_footer {
        out.push_str("\n[footer]\n");
        out.push_str("center = \"{page} / {total_pages}\"\n");
        out.push_str("show_on_first_page = false\n");
    }

    out.push_str("\n[toc]\n");
    out.push_str(&format!(
        "enabled = {}\n",
        if toc { "true" } else { "false" }
    ));
    out.push_str("max_depth = 3\n");

    out.push_str("\n[metadata]\n");
    out.push_str("creator = \"MindVault\"\n");
    if !title.trim().is_empty() || !author.trim().is_empty() || !subject.trim().is_empty() {
        if !title.trim().is_empty() {
            out.push_str(&format!("title = {:?}\n", title.trim()));
        }
        if !author.trim().is_empty() {
            out.push_str(&format!("author = {:?}\n", author.trim()));
        }
        if !subject.trim().is_empty() {
            out.push_str(&format!("subject = {:?}\n", subject.trim()));
        }
    }

    out
}

fn sanitize_filename(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    out = out.trim().trim_matches('.').to_string();
    if out.is_empty() {
        "note".to_string()
    } else {
        out
    }
}

fn chip(theme: &Theme, label: &str, active: bool) -> gpui::Div {
    let (bg, border, text) = if active {
        (theme.accent, theme.accent, gpui::white())
    } else {
        (gpui::transparent_black(), theme.border, theme.text_muted)
    };
    gpui::div()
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
}

fn section_title(theme: &Theme, title: &str) -> gpui::Div {
    gpui::div()
        .text_size(crate::ui_tokens::TEXT_LABEL)
        .text_color(theme.text_muted)
        .mt(px(theme::layout::space_2()))
        .mb(px(theme::layout::space_2()))
        .child(title.to_string())
}

fn labeled_row(label: &str, theme: &Theme, field: Entity<TextField>) -> AnyElement {
    stack::row()
        .items_center()
        .gap(px(theme::layout::space_8()))
        .child(
            gpui::div()
                .w(px(theme::layout::WIDTH_92))
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_muted)
                .child(label.to_string()),
        )
        .child(
            gpui::div()
                .flex_1()
                .min_w(px(theme::layout::WIDTH_0))
                .child(field),
        )
        .into_any_element()
}

fn card_block(theme: &Theme, title: &str) -> gpui::Div {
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

fn exporting_indicator(
    theme: &Theme,
    painter: motion::Painter,
    progress: u8,
    label: &str,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let track = theme.border.opacity(0.7);
    let accent = theme.accent;
    let pct = progress.min(100);
    let label = if label.is_empty() {
        "Preparing…".to_string()
    } else {
        label.to_string()
    };

    gpui::div()
        .flex()
        .flex_col()
        .gap(px(theme::layout::space_8()))
        .w_full()
        .min_w(px(theme::layout::WIDTH_0))
        .p(px(theme::layout::space_10()))
        .rounded(px(theme::corner::radius(10.0)))
        .bg(theme.surface)
        .border_1()
        .border_color(theme.border)
        .overflow_hidden()
        .child(
            stack::row()
                .items_center()
                .gap(px(theme::layout::space_8()))
                .min_w(px(theme::layout::WIDTH_0))
                .child(ui::loaders::gradient_spinner(
                    "pdf-export-spinner",
                    theme,
                    4.0,
                    painter,
                    cx,
                ))
                .child(
                    gpui::div()
                        .flex_1()
                        .min_w(px(theme::layout::WIDTH_0))
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.text)
                        .overflow_hidden()
                        .child("Rendering PDF"),
                )
                .child(
                    gpui::div()
                        .flex_none()
                        .text_size(crate::ui_tokens::TEXT_BODY)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(format!("{pct}%")),
                ),
        )
        .child(
            gpui::div()
                .w_full()
                .min_w(px(theme::layout::WIDTH_0))
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_muted)
                .overflow_hidden()
                .child(label),
        )
        .child(
            gpui::div()
                .relative()
                .h(px(theme::layout::HEIGHT_6))
                .w_full()
                .rounded(px(theme::corner::radius(999.0)))
                .bg(track)
                .overflow_hidden()
                .child(
                    gpui::div()
                        .h_full()
                        .rounded(px(theme::corner::radius(999.0)))
                        .bg(accent)
                        .w(gpui::relative(f32::from(pct) / 100.0)),
                ),
        )
        .into_any_element()
}

fn set_number_field(
    field: &Entity<TextField>,
    value: f32,
    decimals: usize,
    cx: &mut Context<NotesApp>,
) {
    let v = if decimals == 0 {
        format!("{:.0}", value.round())
    } else {
        let s = format!("{:.*}", decimals, value);
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    field.update(cx, |f, cx| f.set_content(v, cx));
}

fn number_row(
    label: &str,
    field: &Entity<TextField>,
    id: &'static str,
    min: f32,
    max: f32,
    step: f32,
    decimals: usize,
    theme: &Theme,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let value = parse_f32(&field_value(field, cx), min).clamp(min, max);
    let fraction = ((value - min) / (max - min)).clamp(0.0, 1.0);
    let slider_id: gpui::ElementId = SharedString::from(format!("pdf-num-{id}")).into();
    let slider = theme
        .slider(fraction)
        .id(slider_id.clone())
        .w(px(theme::layout::WIDTH_180))
        .on_drag(SliderDrag(slider_id.clone()), |_, _, _, cx| {
            cx.new(|_| gpui::Empty)
        })
        .on_drag_move(cx.listener({
            let field = field.clone();
            move |this, event: &gpui::DragMoveEvent<SliderDrag>, _window, cx| {
                let Some(f) = ui::widgets::slider_fraction(event, slider_id.clone(), cx) else {
                    return;
                };
                let v = (min + f * (max - min)).clamp(min, max);
                let stepped = (v / step).round() * step;
                set_number_field(&field, stepped.clamp(min, max), decimals, cx);
                this.persist_settings(cx);
            }
        }));

    let stepper_btn =
        |btn_id: &'static str, label: &'static str, delta: f32, field: Entity<TextField>| {
            let bg = theme.surface;
            let hover = theme.element_hover;
            gpui::div()
                .id(SharedString::from(format!("pdf-{id}-{btn_id}")))
                .w(px(theme::layout::WIDTH_28))
                .h(px(theme::layout::HEIGHT_28))
                .rounded(px(theme::corner::radius(7.0)))
                .bg(bg)
                .border_1()
                .border_color(theme.border)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_size(crate::ui_tokens::TEXT_BODY)
                .text_color(theme.text)
                .hover(move |s| s.bg(hover))
                .child(label.to_string())
                .on_click(cx.listener(move |this, _, _, cx| {
                    let cur = parse_f32(&field_value(&field, cx), min);
                    let next = (cur + delta).clamp(min, max);
                    let stepped = (next / step).round() * step;
                    set_number_field(&field, stepped.clamp(min, max), decimals, cx);
                    this.persist_settings(cx);
                }))
        };

    stack::row()
        .gap(px(theme::layout::space_10()))
        .items_center()
        .child(
            gpui::div()
                .w(px(theme::layout::WIDTH_82))
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(label.to_string()),
        )
        .child(stepper_btn("dec", "−", -step, field.clone()))
        .child(
            gpui::div()
                .w(px(theme::layout::WIDTH_72))
                .child(field.clone()),
        )
        .child(stepper_btn("inc", "+", step, field.clone()))
        .child(slider)
        .child(
            gpui::div()
                .w(px(theme::layout::WIDTH_44))
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_faint)
                .child({
                    if decimals == 0 {
                        format!("{:.0}", value)
                    } else {
                        format!("{:.2}", value)
                            .trim_end_matches('0')
                            .trim_end_matches('.')
                            .to_string()
                    }
                }),
        )
        .into_any_element()
}

fn nav_item(
    theme: &Theme,
    tab: PdfTab,
    active: bool,
    icon: &'static [u8],
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let hover = theme.element_hover;
    let bg = if active {
        theme.element_active
    } else {
        gpui::transparent_black()
    };
    let text = if active { theme.text } else { theme.text_muted };
    let icon_color = if active { theme.text } else { theme.text_muted };
    gpui::div()
        .id(SharedString::from(format!(
            "pdf-tab-{}",
            tab.label().to_lowercase()
        )))
        .flex()
        .items_center()
        .gap(px(theme::layout::space_8()))
        .h(px(theme::layout::HEIGHT_32))
        .px(px(theme::layout::space_8()))
        .rounded(px(theme::corner::radius(8.0)))
        .bg(bg)
        .hover(move |s| s.bg(hover))
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| {
            this.pdf_export_state_mut().tab = tab;
            cx.notify();
        }))
        .child(
            ui::icons::icon(icon)
                .size(crate::ui_tokens::icon_14())
                .text_color(icon_color),
        )
        .child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_BODY)
                .text_color(text)
                .child(tab.label()),
        )
        .into_any_element()
}

pub fn render(
    app: &NotesApp,
    theme: &Theme,
    _window: &mut Window,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let st = app.pdf_export_state();
    let active_tab = st.tab;

    // --- Style tab ---
    let mut style_tab = stack::column().gap(px(theme::layout::space_12()));
    style_tab = style_tab.child(crate::pdf_batch::preset_row(app, theme, cx));

    let mut font_block = card_block(theme, "Fonts");
    font_block = font_block.child(
        stack::row()
            .gap(px(theme::layout::space_8()))
            .items_center()
            .child(
                gpui::div()
                    .w(px(theme::layout::WIDTH_72))
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .text_color(theme.text_muted)
                    .child("Body"),
            )
            .child(
                gpui::div()
                    .id("pdf-body-font")
                    .flex_1()
                    .min_w(px(theme::layout::WIDTH_0))
                    .px(px(theme::layout::space_10()))
                    .py(px(theme::layout::space_6()))
                    .rounded(px(theme::corner::radius(8.0)))
                    .bg(theme.input_bg)
                    .border_1()
                    .border_color(theme.border)
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(theme.text)
                    .cursor_pointer()
                    .child(st.body_font.clone())
                    .on_click(cx.listener(|this, _, _, cx| {
                        let st = this.pdf_export_state_mut();
                        st.picking_body_font = !st.picking_body_font;
                        st.picking_code_font = false;
                        st.font_filter.clear();
                        st.font_filter_input
                            .update(cx, |f, cx| f.set_content(String::new(), cx));
                        cx.notify();
                    })),
            ),
    );
    font_block = font_block.child(
        stack::row()
            .gap(px(theme::layout::space_8()))
            .items_center()
            .child(
                gpui::div()
                    .w(px(theme::layout::WIDTH_72))
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .text_color(theme.text_muted)
                    .child("Code"),
            )
            .child(
                gpui::div()
                    .id("pdf-code-font")
                    .flex_1()
                    .min_w(px(theme::layout::WIDTH_0))
                    .px(px(theme::layout::space_10()))
                    .py(px(theme::layout::space_6()))
                    .rounded(px(theme::corner::radius(8.0)))
                    .bg(theme.input_bg)
                    .border_1()
                    .border_color(theme.border)
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(theme.text)
                    .cursor_pointer()
                    .child(st.code_font.clone())
                    .on_click(cx.listener(|this, _, _, cx| {
                        let st = this.pdf_export_state_mut();
                        st.picking_code_font = !st.picking_code_font;
                        st.picking_body_font = false;
                        st.font_filter.clear();
                        st.font_filter_input
                            .update(cx, |f, cx| f.set_content(String::new(), cx));
                        cx.notify();
                    })),
            ),
    );
    if st.picking_body_font || st.picking_code_font {
        let filter_value = field_value(&st.font_filter_input, cx);
        let fonts_filtered: Vec<String> = st
            .system_fonts
            .iter()
            .filter(|n| {
                filter_value.is_empty() || n.to_lowercase().contains(&filter_value.to_lowercase())
            })
            .take(60)
            .cloned()
            .collect();
        let picking_body = st.picking_body_font;
        let mut list = stack::column().gap(px(theme::layout::space_2()));
        for name in fonts_filtered {
            let name_for_click = name.clone();
            let name_for_preview = name.clone();
            let label = name;
            list = list.child(
                gpui::div()
                    .id(SharedString::from(format!(
                        "pdf-font-{}-{}",
                        if picking_body { "body" } else { "code" },
                        label
                    )))
                    .px(px(theme::layout::space_8()))
                    .py(px(theme::layout::space_6()))
                    .rounded(px(theme::corner::radius(6.0)))
                    .hover(|s| s.bg(theme.element_hover))
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(theme.text)
                    .cursor_pointer()
                    .font_family(name_for_preview)
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let st = this.pdf_export_state_mut();
                        if picking_body {
                            st.body_font = name_for_click.clone();
                            st.picking_body_font = false;
                        } else {
                            st.code_font = name_for_click.clone();
                            st.picking_code_font = false;
                        }
                        this.persist_settings(cx);
                        cx.notify();
                    })),
            );
        }
        font_block = font_block.child(
            stack::column()
                .gap(px(theme::layout::space_6()))
                .p(px(theme::layout::space_8()))
                .rounded(px(theme::corner::radius(8.0)))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface_raised)
                .child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_LABEL)
                        .text_color(theme.text_muted)
                        .child(if st.picking_body_font {
                            "Select body font"
                        } else {
                            "Select code font"
                        }),
                )
                .child(st.font_filter_input.clone())
                .child(
                    gpui::div()
                        .id("pdf-font-list")
                        .max_h(px(theme::layout::HEIGHT_220))
                        .overflow_y_scroll()
                        .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
                        .child(list),
                ),
        );
    }
    let mut theme_block = card_block(theme, "Style");
    theme_block = theme_block.child(section_title(theme, "Theme"));
    let mut theme_row = gpui::div()
        .flex()
        .flex_wrap()
        .gap(px(theme::layout::space_6()));
    for name in THEMES {
        let name_static = *name;
        let active = st.theme == name_static;
        theme_row = theme_row.child(
            chip(theme, name, active)
                .id(SharedString::from(format!("pdf-theme-{name}")))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pdf_export_state_mut().theme = name_static;
                    this.persist_settings(cx);
                    cx.notify();
                })),
        );
    }
    theme_block = theme_block.child(theme_row);
    theme_block = theme_block.child(section_title(theme, "Page"));
    let mut page_row = gpui::div()
        .flex()
        .flex_wrap()
        .gap(px(theme::layout::space_6()));
    for size in PageSize::ALL {
        let active = st.page_size == size;
        page_row = page_row.child(
            chip(theme, size.label(), active)
                .id(SharedString::from(format!("pdf-size-{}", size.label())))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pdf_export_state_mut().page_size = size;
                    this.persist_settings(cx);
                    cx.notify();
                })),
        );
    }
    for ori in Orientation::ALL {
        let active = st.orientation == ori;
        page_row = page_row.child(
            chip(theme, ori.label(), active)
                .id(SharedString::from(format!("pdf-ori-{}", ori.label())))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pdf_export_state_mut().orientation = ori;
                    this.persist_settings(cx);
                    cx.notify();
                })),
        );
    }
    theme_block = theme_block.child(page_row);
    theme_block = theme_block.child(section_title(theme, "Paragraph"));
    let mut align_row = gpui::div()
        .flex()
        .flex_wrap()
        .gap(px(theme::layout::space_6()));
    for a in Align::ALL {
        let active = st.align == a;
        align_row = align_row.child(
            chip(theme, a.label(), active)
                .id(SharedString::from(format!("pdf-align-{}", a.label())))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pdf_export_state_mut().align = a;
                    this.persist_settings(cx);
                    cx.notify();
                })),
        );
    }
    theme_block = theme_block.child(align_row);

    style_tab = style_tab.child(font_block).child(theme_block);

    // --- Document tab ---
    let mut doc_tab = stack::column().gap(px(theme::layout::space_12()));
    let mut meta = card_block(theme, "Metadata");
    meta = meta.child(labeled_row("Title", theme, st.title.clone()));
    meta = meta.child(labeled_row("Author", theme, st.author.clone()));
    meta = meta.child(labeled_row("Subject", theme, st.subject.clone()));
    let toc = st.toc;
    meta = meta.child(
        gpui::div()
            .id("pdf-toc-toggle")
            .mt(px(theme::layout::space_4()))
            .px(px(theme::layout::space_10()))
            .py(px(theme::layout::space_7()))
            .rounded(px(theme::corner::radius(8.0)))
            .bg(if toc {
                theme.element_hover
            } else {
                theme.surface
            })
            .border_1()
            .border_color(if toc { theme.accent } else { theme.border })
            .text_size(crate::ui_tokens::TEXT_SMALL)
            .text_color(theme.text)
            .cursor_pointer()
            .child(if toc {
                "Table of contents: On"
            } else {
                "Table of contents: Off"
            })
            .on_click(cx.listener(|this, _, _, cx| {
                let st = this.pdf_export_state_mut();
                st.toc = !st.toc;
                this.persist_settings(cx);
                cx.notify();
            })),
    );
    doc_tab = doc_tab.child(meta);

    // --- Layout tab ---
    let mut layout_tab = stack::column().gap(px(theme::layout::space_12()));
    let mut layout = card_block(theme, "Typography");
    layout = layout.child(number_row(
        "Font size",
        &st.font_size,
        "font-size",
        6.0,
        72.0,
        0.5,
        1,
        theme,
        cx,
    ));
    layout = layout.child(number_row(
        "Line height",
        &st.line_height,
        "line-height",
        0.8,
        4.0,
        0.1,
        2,
        theme,
        cx,
    ));
    layout_tab = layout_tab.child(layout);
    let mut margins = card_block(theme, "Margins (mm)");
    margins = margins.child(number_row(
        "Top",
        &st.margin_top,
        "mt",
        0.0,
        80.0,
        1.0,
        1,
        theme,
        cx,
    ));
    margins = margins.child(number_row(
        "Right",
        &st.margin_right,
        "mr",
        0.0,
        80.0,
        1.0,
        1,
        theme,
        cx,
    ));
    margins = margins.child(number_row(
        "Bottom",
        &st.margin_bottom,
        "mb",
        0.0,
        80.0,
        1.0,
        1,
        theme,
        cx,
    ));
    margins = margins.child(number_row(
        "Left",
        &st.margin_left,
        "ml",
        0.0,
        80.0,
        1.0,
        1,
        theme,
        cx,
    ));
    layout_tab = layout_tab.child(margins);

    let (tab_title, tab_desc) = match active_tab {
        PdfTab::Style => (
            "Style",
            "Choose theme, page size, and fonts for the exported PDF.",
        ),
        PdfTab::Document => ("Document", "Set document metadata and table of contents."),
        PdfTab::Layout => ("Layout", "Adjust typography and page margins."),
        PdfTab::Florilegium => (
            "Florilegium",
            "Procedural Delft-blue margins, grown from a seed into every page.",
        ),
        PdfTab::Watermark => (
            "Watermark & Pages",
            "Page background, watermark behind the text, and printed page numbers.",
        ),
        PdfTab::Security => (
            "Security",
            "Protect the exported PDF with a password. It is never saved.",
        ),
        PdfTab::Batch => (
            "Batch / Book",
            "Export a folder or the whole vault — separate PDFs, or one book with a contents page.",
        ),
    };

    let mut status_block = stack::column().gap(px(theme::layout::space_8())).w_full();
    if let Some(err) = &st.error {
        status_block = status_block.child(
            gpui::div()
                .w_full()
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.danger)
                .child(err.clone()),
        );
    } else if let Some(status) = &st.status {
        let color = if st.exporting {
            theme.text_muted
        } else {
            theme.success
        };
        status_block = status_block.child(
            gpui::div()
                .w_full()
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(color)
                .child(status.clone()),
        );
    } else {
        status_block = status_block.child(
            gpui::div()
                .w_full()
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_muted)
                .child(if active_tab == PdfTab::Batch {
                    "Export a folder or the whole vault to PDF."
                } else {
                    "Export saves the PDF beside the note. Save as\u{2026} picks another place."
                }),
        );
    }
    if st.exporting {
        status_block = status_block.child(exporting_indicator(
            theme,
            app.painter(),
            st.progress,
            &st.progress_label,
            cx,
        ));
    }
    let actions = stack::column()
        .gap(px(theme::layout::space_8()))
        .w_full()
        .child(
            gpui::div()
                .id("pdf-export-run")
                .w_full()
                .px(px(theme::layout::space_14()))
                .py(px(theme::layout::space_9()))
                .rounded(px(theme::corner::radius(8.0)))
                .bg(if st.exporting {
                    theme.accent.opacity(0.65)
                } else {
                    theme.accent
                })
                .text_color(gpui::white())
                .cursor_pointer()
                .text_center()
                .child(if st.exporting {
                    "Exporting…"
                } else if active_tab == PdfTab::Batch {
                    "Export batch…"
                } else {
                    "Export PDF"
                })
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.pdf_export_state().exporting {
                        return;
                    }
                    if this.pdf_export_state().tab == PdfTab::Batch {
                        crate::pdf_batch::run_batch(this, cx);
                        return;
                    }
                    let st = this.pdf_export_state_mut();
                    st.exporting = true;
                    st.progress = 0;
                    st.progress_label = "Choosing file…".to_string();
                    st.error = None;
                    st.status = None;
                    cx.notify();
                    open_export_dialog(this, window, cx);
                })),
        )
        .child(
            gpui::div()
                .id("pdf-export-save-as")
                .w_full()
                .px(px(theme::layout::space_14()))
                .py(px(theme::layout::space_9()))
                .rounded(px(theme::layout::RADIUS_8))
                .bg(theme.surface)
                .border_1()
                .border_color(theme.border)
                .text_color(theme.text)
                .cursor_pointer()
                .text_center()
                .child("Save as\u{2026}")
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.pdf_export_state().exporting
                        || this.pdf_export_state().tab == PdfTab::Batch
                    {
                        return;
                    }
                    let st = this.pdf_export_state_mut();
                    st.save_as_next = true;
                    st.exporting = true;
                    st.progress = 0;
                    st.progress_label = "Choosing file\u{2026}".to_string();
                    st.error = None;
                    st.status = None;
                    cx.notify();
                    open_export_dialog(this, window, cx);
                })),
        )
        .when_some(st.last_path.clone(), |col, path| {
            col.child(
                gpui::div()
                    .id("pdf-export-reveal")
                    .w_full()
                    .px(px(theme::layout::space_14()))
                    .py(px(theme::layout::space_9()))
                    .rounded(px(theme::layout::RADIUS_8))
                    .bg(theme.surface)
                    .border_1()
                    .border_color(theme.border)
                    .text_color(theme.text)
                    .cursor_pointer()
                    .text_center()
                    .child("Reveal in file manager")
                    .on_click(cx.listener(move |_this, _, _, cx| {
                        cx.reveal_path(&path);
                    })),
            )
        })
        .child(
            gpui::div()
                .id("pdf-export-cancel")
                .w_full()
                .px(px(theme::layout::space_14()))
                .py(px(theme::layout::space_9()))
                .rounded(px(theme::corner::radius(8.0)))
                .bg(theme.surface)
                .border_1()
                .border_color(theme.border)
                .text_color(theme.text)
                .cursor_pointer()
                .text_center()
                .child("Cancel")
                .on_click(cx.listener(|this, _, _, cx| this.close_pdf_export(cx))),
        );

    let nav = stack::column()
        .flex_none()
        .w(px(modal::NAV_W))
        .h_full()
        .bg(theme.sidebar_bg())
        .border_r_1()
        .border_color(theme.border_faint)
        .p(px(theme::layout::space_12()))
        .gap(px(theme::layout::space_4()))
        .child(
            gpui::div()
                .px(px(theme::layout::space_8()))
                .pt(px(theme::layout::space_6()))
                .pb(px(theme::layout::space_4()))
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_faint)
                .child("OPTIONS"),
        )
        .child(nav_item(
            theme,
            PdfTab::Style,
            active_tab == PdfTab::Style,
            ui::icons::glyph::Palette,
            cx,
        ))
        .child(nav_item(
            theme,
            PdfTab::Document,
            active_tab == PdfTab::Document,
            ui::icons::glyph::FileText,
            cx,
        ))
        .child(nav_item(
            theme,
            PdfTab::Layout,
            active_tab == PdfTab::Layout,
            ui::icons::glyph::Settings2,
            cx,
        ))
        .child(nav_item(
            theme,
            PdfTab::Florilegium,
            active_tab == PdfTab::Florilegium,
            ui::icons::glyph::Flower2,
            cx,
        ))
        .child(nav_item(
            theme,
            PdfTab::Watermark,
            active_tab == PdfTab::Watermark,
            ui::icons::glyph::Stamp,
            cx,
        ))
        .child(nav_item(
            theme,
            PdfTab::Security,
            active_tab == PdfTab::Security,
            ui::icons::glyph::Lock,
            cx,
        ))
        .child(nav_item(
            theme,
            PdfTab::Batch,
            active_tab == PdfTab::Batch,
            ui::icons::glyph::BookOpen,
            cx,
        ))
        .child(gpui::div().flex_1())
        .child(
            gpui::div()
                .w_full()
                .pt(px(theme::layout::space_12()))
                .border_t_1()
                .border_color(theme.border_faint)
                .child(status_block),
        )
        .child(actions);

    let tab_content = gpui::div()
        .id(SharedString::from(format!(
            "pdf-tab-content-{}",
            active_tab.index()
        )))
        .child(match active_tab {
            PdfTab::Style => style_tab.into_any_element(),
            PdfTab::Document => doc_tab.into_any_element(),
            PdfTab::Layout => layout_tab.into_any_element(),
            PdfTab::Florilegium => crate::pdf_florilegium::render_tab(st, theme, cx),
            PdfTab::Watermark => crate::pdf_watermark::render_tab(st, theme, cx),
            PdfTab::Security => crate::pdf_security::render_tab(st, theme, cx),
            PdfTab::Batch => crate::pdf_batch::render_batch_tab(app, theme, cx),
        })
        .with_animation(
            ElementId::Name(SharedString::from(format!(
                "pdf-tab-anim-{}",
                active_tab.index()
            ))),
            gpui::Animation::new(std::time::Duration::from_millis(160)),
            |el, delta| {
                let eased = 1.0 - (1.0 - delta) * (1.0 - delta);
                el.opacity(eased)
            },
        );

    let mut content = stack::column()
        .flex_1()
        .min_w_0()
        .h_full()
        .bg(theme.content_bg());
    content = content.child(modal::content_header(theme, tab_title, tab_desc));

    let body_col = stack::column()
        .p(px(theme::layout::space_28()))
        .gap(px(theme::layout::space_8()))
        .child(tab_content);
    content = content.child(
        scroll::pane("pdf-export-content", scroll::Axes::Vertical)
            .flex_1()
            .min_h_0()
            .child(body_col),
    );

    let close = modal::close_button(theme, app.painter(), "pdf-export-close", "Close (Esc)")
        .on_click(cx.listener(|this, _, _, cx| this.close_pdf_export(cx)));
    let card = modal::card(theme)
        .w(px(theme::layout::WIDTH_980))
        // Compact windows: never wider/taller than the window.
        .max_w_full()
        .max_h_full()
        .h(px(theme::layout::HEIGHT_700))
        .child(modal::topbar(theme, "Export PDF", close))
        .child(
            stack::row()
                .flex_1()
                .min_h_0()
                .gap(px(theme::layout::space_0()))
                .items_stretch()
                .child(nav)
                .child(content),
        );

    modal::backdrop(theme, "pdf-export-backdrop")
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|this, _, _, cx| this.close_pdf_export(cx)),
        )
        .on_scroll(cx.listener(|_, _, _, cx| {
            cx.stop_propagation();
        }))
        .child(
            gpui::div()
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(card),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdf_decorations_default_off_and_persisted_choice_respected() {
        use crate::pdf_watermark::*;
        // Fresh config: every decorative layer off, options carry none.
        assert!(!crate::pdf_florilegium::FlorilegiumSettings::default().enabled);
        assert!(!WatermarkSettings::default().enabled);
        assert_eq!(BackgroundSettings::default().preset, BackgroundPreset::None);
        assert!(!BackgroundSettings::default().enabled());
        assert!(!PageNumberSettings::default().enabled);
        let opts = PdfExportOptions::default();
        assert!(opts.florilegium.is_none());
        assert!(opts.watermark.is_none());
        assert!(opts.background.is_none());
        // Existing persisted user choice stays on after decode;
        // turning off only flips the switch, keeping their setup.
        let mut fl = crate::pdf_florilegium::FlorilegiumSettings::default();
        fl.enabled = true;
        fl.seed = 42;
        let decoded =
            crate::pdf_florilegium::FlorilegiumSettings::decode(&fl.encode()).expect("fl");
        assert!(decoded.enabled && decoded.seed == 42);
        let wm = WatermarkSettings {
            enabled: true,
            text: "KEEP".to_string(),
            ..Default::default()
        };
        let decoded = WatermarkSettings::decode(&wm.encode()).expect("wm");
        assert!(decoded.enabled && decoded.text == "KEEP");
        let bg = BackgroundSettings {
            preset: BackgroundPreset::Grid,
            ..Default::default()
        };
        let decoded = BackgroundSettings::decode(&bg.encode()).expect("bg");
        assert!(decoded.enabled() && decoded.preset == BackgroundPreset::Grid);
    }

    #[test]
    fn diagram_labels_survive_missing_fonts_and_page_number_band_is_safe() {
        // Named face that does not exist anywhere: labels must still draw
        // (bundled Geist fallback), never empty boxes.
        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"200\" height=\"60\">\
            <rect x=\"1\" y=\"1\" width=\"198\" height=\"58\" fill=\"#eeeeee\"/>\
            <text x=\"100\" y=\"35\" text-anchor=\"middle\" \
            style=\"font-family:No Such Face XYZ;font-size:16px\">Alpha</text></svg>";
        let (pdf, _, _) =
            convert_svg(svg, "No Such Face XYZ", "No Such Mono XYZ").expect("convert");
        assert!(pdf_has_text(&pdf), "diagram label text missing");
        assert_eq!(
            normalize_svg_fonts("font-family:Segoe UI;font-family=\"Consolas Mono\""),
            "font-family:Geist;font-family=\"Geist Mono\""
        );
        // Page numbers reserve their band against tiny user margins.
        let pn = crate::pdf_watermark::PageNumberSettings {
            enabled: true,
            ..Default::default()
        };
        assert_eq!(pn.safe_margins_mm(10.0, 8.0), (10.0, 20.0));
        assert_eq!(pn.safe_margins_mm(22.6, 22.6), (22.6, 22.6));
    }

    #[test]
    fn mermaid_exports_as_vector_and_code_losslessly() {
        let md = "# T\n\n```mermaid\nflowchart TD\n A[Alpha] --> B[Beta]\n```\n\n```rust\nfn main() {}\n```\n";
        let bytes = export_markdown_to_pdf(md, &PdfExportOptions::default()).expect("export");
        assert!(bytes.starts_with(b"%PDF"));
        // No JPEG anywhere (the pixelation bug).
        assert!(!bytes.windows(9).any(|w| w == b"DCTDecode"));
        let doc = lopdf::Document::load_mem(&bytes).expect("parse pdf");
        // Vector diagram form present.
        assert!(doc.objects.values().any(|obj| matches!(
            obj,
            lopdf::Object::Stream(s)
                if s.dict.get(b"Subtype").ok().and_then(|o| o.as_name().ok())
                    == Some(b"Form".as_slice())
        )));
        // Backend metadata defaults corrected (Info dict, not XMP).
        let info = doc
            .trailer
            .get(b"Info")
            .and_then(|o| o.as_reference())
            .and_then(|id| doc.get_dictionary(id))
            .expect("info dict");
        assert!(info.get(b"Title").is_err());
    }

    #[test]
    fn florilegium_export_draws_vector_garden() {
        let md = "# Garden\n\nFirst paragraph of the note, long enough to wrap a little on the page beside the margin garden.\n\n## Section\n\nMore text follows here.\n";
        let plain = export_markdown_to_pdf(md, &PdfExportOptions::default()).expect("plain");
        let mut opts = PdfExportOptions::default();
        let mut fl = crate::pdf_florilegium::FlorilegiumSettings::default();
        fl.enabled = true;
        fl.tracery = true;
        fl.decorated_initial = true;
        opts.florilegium = Some(fl);
        let bytes = export_markdown_to_pdf(&md, &opts).expect("florilegium export");
        assert!(bytes.starts_with(b"%PDF"));
        assert!(
            bytes.len() > plain.len() + 10_000,
            "garden should add vector content: {} vs {}",
            bytes.len(),
            plain.len()
        );
        let doc = lopdf::Document::load_mem(&bytes).expect("parse pdf");
        assert_eq!(doc.get_pages().len(), 1);
        // ExtGState alpha resources present (watercolor washes).
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("FlGS"), "alpha states missing");
    }

    #[test]
    fn indented_blank_lines_make_no_grey_bars() {
        // Copied notes often carry spaces/tabs on blank lines; an
        // indented blank parses as an empty code block and painted
        // a #E6E6E6 bar between every list item.
        assert_eq!(
            preprocess_text("- a\n\n    \n\n- b\n\n\t\n\n- c\n", None),
            "- a\n\n\n\n- b\n\n\n\n- c\n"
        );
        assert!(!fence_has_content("```\n\n```\n"));
        assert!(fence_has_content("```rust\nfn main() {}\n```\n"));

        use crate::pdf_watermark::*;
        let md =
            "# Notes\n\n- Alpha item.\n\n    \n\n- Beta item.\n\n\t\n\n> quoted\n\n```\n\n```\n";
        let mut opts = PdfExportOptions::default();
        opts.background = Some(BackgroundSettings {
            preset: BackgroundPreset::AgedParchment,
            ..Default::default()
        });
        opts.watermark = Some(WatermarkSettings {
            enabled: true,
            ..Default::default()
        });
        let bytes = export_markdown_to_pdf(md, &opts).expect("export");
        let doc = lopdf::Document::load_mem(&bytes).expect("parse pdf");
        let page = *doc.get_pages().values().next().expect("page");
        let content = String::from_utf8_lossy(&doc.get_page_content(page)).into_owned();
        // Code-block (#E6E6E6) and blockquote (#F5F5F5) fills gone.
        assert!(!content.contains("0.9019608"), "code bar remains");
        assert!(!content.contains("0.9607843"), "quote bar remains");
        assert!(content.contains("DRAFT"), "watermark missing");
    }

    #[test]
    fn watermark_background_and_page_numbers_layer() {
        use crate::pdf_watermark::*;
        let md = format!(
            "# Title\n\n{}",
            "Body text that keeps flowing. ".repeat(900)
        );
        let mut opts = PdfExportOptions::default();
        opts.background = Some(BackgroundSettings {
            preset: BackgroundPreset::DotGrid,
            ..Default::default()
        });
        opts.watermark = Some(WatermarkSettings {
            enabled: true,
            ..Default::default()
        });
        opts.page_numbers = Some(PageNumberSettings {
            enabled: true,
            format: PageNumFormat::NumberOfTotal,
            skip_first: true,
            ..Default::default()
        });
        let bytes = export_markdown_to_pdf(&md, &opts).expect("marked export");
        assert!(bytes.starts_with(b"%PDF"));
        let doc = lopdf::Document::load_mem(&bytes).expect("parse pdf");
        let pages: Vec<_> = doc.get_pages().into_values().collect();
        assert!(!pages.is_empty());
        // Background + watermark stream is first, page number last.
        let first = doc.get_page_content(pages[0]);
        let first_text = String::from_utf8_lossy(&first);
        assert!(first_text.contains("DRAFT"), "watermark text missing");
        // The prepended background+watermark stream precedes the
        // document content stream in the Contents array.
        let dict = doc.get_dictionary(pages[0]).expect("page dict");
        let contents = dict
            .get(b"Contents")
            .expect("contents")
            .as_array()
            .expect("array");
        assert!(contents.len() >= 2, "expected prepended stream");
        let first_id = contents[0].as_reference().expect("stream ref");
        let stream = doc.get_object(first_id).expect("stream");
        let lopdf::Object::Stream(stream) = stream else {
            panic!("first contents entry is not a stream");
        };
        let inflated = stream.decompressed_content().expect("inflate");
        let under = String::from_utf8_lossy(&inflated);
        assert!(under.contains("DRAFT"), "watermark not in first stream");
        let _ = &first_text;
        if pages.len() > 1 {
            let second = doc.get_page_content(pages[1]);
            let second_text = String::from_utf8_lossy(&second);
            assert!(
                second_text.contains("2 of"),
                "page number missing: {second_text:.200}"
            );
        }
        let raw = String::from_utf8_lossy(&bytes);
        assert!(
            raw.contains("WmGS") && raw.contains("BgGS"),
            "alpha states missing"
        );
    }

    #[test]
    fn table_inline_math_flattens_to_glyphs_for_row_height() {
        // MD 2026-12-25: $\sigma$/$\bowtie$ cells wrapped to 3 lines
        // but the row was measured as 2, overlapping the next row.
        let line = "| **Relational Algebra** | $\\sigma$ selects rows; $\\pi$ projects columns; $\\bowtie$ joins; $\\div$ handles queries. |";
        let out = table_math_to_unicode(line);
        assert_eq!(
            out,
            "| **Relational Algebra** | \u{03c3} selects rows; \u{03c0} projects columns; \u{22c8} joins; \u{00f7} handles queries. |"
        );
        // Code spans and prices stay literal.
        assert_eq!(
            table_math_to_unicode("| `a$b$c` | $5 and $6 |"),
            "| `a$b$c` | 5 and 6 |"
        );
        assert_eq!(table_math_to_unicode("| x | no math |"), "| x | no math |");
    }

    #[test]
    fn fence_open_accepts_nested_fences_only() {
        assert_eq!(fence_open("```rust"), Some((0, '`', 3, "rust")));
        assert_eq!(fence_open("   ```python"), Some((3, '`', 3, "python")));
        // Four spaces is an indented code block: the run is literal text.
        assert_eq!(fence_open("    ```python"), None);
        assert_eq!(fence_open("```"), Some((0, '`', 3, "")));
        assert_eq!(fence_open("``"), None);
        assert_eq!(fence_open("text ```"), None);
    }

    #[test]
    fn fence_close_requires_same_char_and_length() {
        assert!(fence_close("```", '`', 3));
        assert!(fence_close("````", '`', 3));
        assert!(fence_close("   ```", '`', 3));
        assert!(!fence_close("``", '`', 3));
        assert!(!fence_close("~~~", '`', 3));
        assert!(!fence_close("``` trailing", '`', 3));
    }

    #[test]
    fn wrapping_breaks_on_spaces_and_keeps_indentation() {
        let line = "    let value = compute(alpha, beta, gamma);";
        let rows = wrap_runs(vec![(line.to_string(), None)], 24, 4);
        assert!(rows.len() > 1);
        assert!(rows[0][0].0.starts_with("    let value"));
        for row in rows.iter().skip(1) {
            let text: String = row.iter().map(|(t, _)| t.as_str()).collect();
            assert!(
                text.starts_with("    "),
                "continuation should keep indent: {text:?}"
            );
            assert!(!text.starts_with("     "), "indent must not grow: {text:?}");
        }
    }

    #[test]
    fn split_blocks_separates_fences_from_text() {
        let md = "# Title\n\n```rust\nfn main() {}\n```\n\ntail\n";
        let blocks = split_blocks(md);
        assert_eq!(blocks.len(), 3);
        assert!(matches!(&blocks[0], Block::Text(text) if text == "# Title\n\n"));
        match &blocks[1] {
            Block::Fence {
                indent,
                lang,
                code,
                raw,
            } => {
                assert_eq!(*indent, 0);
                assert_eq!(lang, "rust");
                assert_eq!(code, "fn main() {}");
                assert_eq!(raw, "```rust\nfn main() {}\n```\n");
            }
            Block::Text(_) => panic!("expected a fence"),
        }
        assert!(matches!(&blocks[2], Block::Text(text) if text == "\ntail\n"));
    }

    #[test]
    fn unknown_language_is_left_as_text() {
        let theme = Theme::for_appearance(Appearance::Light);
        syntax::grammars::install();
        assert!(highlighted_code_pngs("x", "not-a-language", &theme, 11.0, 700.0, 500.0).is_none());
    }
    #[test]
    fn preprocess_strips_obsidian_comments_and_embeds() {
        let out = preprocess_text(
            "keep %% hidden %% this\n\n%%\nblock comment\n%%\n\n![[Embedded Note]] and [[Target|Alias]] and [[Note#Head]]\n\npara ^block-id\n",
            None,
        );
        assert!(!out.contains("hidden"), "{out}");
        assert!(!out.contains("block comment"), "{out}");
        assert!(out.contains("*[Embedded: Embedded Note]*"), "{out}");
        assert!(out.contains("Alias"), "{out}");
        assert!(out.contains("Note"), "{out}");
        assert!(!out.contains("block-id"), "{out}");
    }

    #[test]
    fn preprocess_normalises_callouts_tasks_html_emoji() {
        let out = preprocess_text(
            "> [!NOTE]- Folded title\n> body\n\n- [/] doing\n- [-] cancelled\n\n<kbd>Ctrl</kbd> :rocket: <small>x</small>\n\n# Head {#custom}\n\n*[HTML]: Hyper Text\n",
            None,
        );
        assert!(out.contains("> [!NOTE] Folded title"), "{out}");
        assert!(out.contains("- [ ] (in progress) doing"), "{out}");
        assert!(out.contains("(cancelled)"), "{out}");
        assert!(out.contains("`Ctrl`"), "{out}");
        assert!(out.contains("▲"), "{out}");
        assert!(!out.contains("<small>"), "{out}");
        assert!(out.contains("# Head"), "{out}");
        assert!(!out.contains("custom"), "{out}");
        assert!(!out.contains("Hyper Text"), "{out}");
    }

    #[test]
    fn preprocess_keeps_code_spans_literal() {
        let out = preprocess_text("`[[not a link]] %%keep%%` and [[Real]]\n", None);
        assert!(out.contains("`[[not a link]] %%keep%%`"), "{out}");
        assert!(out.contains("and Real"), "{out}");
    }

    #[test]
    fn frontmatter_title_author_extracted() {
        let (title, author, body) =
            split_frontmatter("---\ntitle: My Doc\nauthor: MD\n---\n\n# Hi\n");
        assert_eq!(title.as_deref(), Some("My Doc"));
        assert_eq!(author.as_deref(), Some("MD"));
        assert!(body.contains("# Hi"));
        let (t, a, b) = split_frontmatter("# No frontmatter\n");
        assert!(t.is_none() && a.is_none() && b.starts_with('#'));
    }

    #[test]
    fn export_small_doc_produces_pdf() {
        let md = "---\ntitle: T\nauthor: A\n---\n\n# Hi ✔\n\nText with [[Link]] and %%gone%%.\n\n| A | B |\n|---|---|\n| ==hl== | $x^2$ |\n\n```rust\nfn main() { println!(\"hi\"); }\n```\n\n```mermaid\nflowchart LR\n  A --> B\n```\n";
        let bytes = export_markdown_to_pdf(md, &PdfExportOptions::default())
            .expect("export should succeed");
        assert!(bytes.starts_with(b"%PDF"), "not a pdf");
        assert!(bytes.len() > 1000);
    }

    #[test]
    fn export_svg_every_form_is_vector_not_raw_code() {
        // Inline (with a style background), fence, file embed and
        // wikilink embed: none may print as raw <svg> code, and
        // each must land as a vector Form XObject replacement.
        let dir = std::env::temp_dir().join("mindvault-pdf-svg-test");
        let _ = std::fs::create_dir_all(&dir);
        let stick = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"400\" height=\"200\" viewBox=\"0 0 400 200\"><text x=\"10\" y=\"30\" font-size=\"20\" fill=\"#000\">VDD</text><line x1=\"80\" y1=\"25\" x2=\"390\" y2=\"25\" stroke=\"#2563eb\" stroke-width=\"4\"/><line x1=\"80\" y1=\"100\" x2=\"390\" y2=\"100\" stroke=\"#dc2626\" stroke-width=\"4\"/></svg>";
        std::fs::write(dir.join("stick.svg"), stick).expect("write svg");
        let md = format!(
            "# Stick\n\n<svg style=\"background:#ffffff\" xmlns=\"http://www.w3.org/2000/svg\" width=\"400\" height=\"200\" viewBox=\"0 0 400 200\">\n<text x=\"10\" y=\"30\" font-size=\"20\" fill=\"#000\">VDD inline</text>\n<line x1=\"80\" y1=\"25\" x2=\"390\" y2=\"25\" stroke=\"#2563eb\" stroke-width=\"4\"/>\n</svg>\n\n```svg\n{stick}\n```\n\n![stick](stick.svg)\n\n![[stick.svg]]\n"
        );
        let mut opts = PdfExportOptions::default();
        opts.base_dir = Some(dir);
        let bytes = export_markdown_to_pdf(&md, &opts).expect("export should succeed");
        assert!(bytes.starts_with(b"%PDF"));
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains("<svg"), "raw svg code leaked into PDF");
        let doc = lopdf::Document::load_mem(&bytes).expect("parse pdf");
        let forms = doc
            .objects
            .values()
            .filter(|obj| {
                matches!(
                    obj,
                    lopdf::Object::Stream(s)
                        if s.dict.get(b"Subtype").ok().and_then(|o| o.as_name().ok())
                            == Some(b"Form".as_slice())
                )
            })
            .count();
        assert!(forms >= 4, "expected >=4 vector form xobjects, got {forms}");
    }

    /// Full showcase regression: set MINDVAULT_SHOWCASE_MD to the
    /// 1460-line showcase file to run it.
    #[test]
    fn export_showcase_if_present() {
        let Ok(path) = std::env::var("MINDVAULT_SHOWCASE_MD") else {
            return;
        };
        let md = std::fs::read_to_string(&path).expect("read showcase");
        let mut opts = PdfExportOptions::default();
        opts.base_dir = std::path::Path::new(&path)
            .parent()
            .map(|p| p.to_path_buf());
        let bytes = export_markdown_to_pdf(&md, &opts).expect("showcase export");
        assert!(bytes.starts_with(b"%PDF"));
        assert!(bytes.len() > 100_000, "suspiciously small: {}", bytes.len());
    }
}
