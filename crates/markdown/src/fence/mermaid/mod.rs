//! ` ```mermaid ` — the diagram [`::mermaid`] draws, painted from its SVG
//! in a fence's box.
//!
//! Drawing and parsing the SVG cost milliseconds and paint runs every frame,
//! so each source is drawn once per text size, theme and font and kept, and
//! rasterized again only when its scale on screen changes. Drawing and
//! parsing run on gpui's background executor, each fence's on its own; until
//! they finish the fence shows the diagram it last drew, or stands empty at
//! its stated height. The SVG names the theme's colours, and its labels are
//! measured and drawn in [`ui::fonts`] ([`fonts`]). Source that does not draw
//! shows as code, with the error under it.
//!
//! A press on the diagram pans it and does not reach the editor; the band
//! above it does, which is how the source is reached for editing.

use crate::fence::{
    copy_button, fence_band, fence_panel,
    mermaid::fonts::{Families, Shaper},
};
use ::mermaid::{Colors, Options, Rgba};
use gpui::{
    AnyElement, App, AsyncApp, ElementId, Entity, EntityId, Global, Hsla, ImageSource, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, Point, RenderImage, Rgba as GpuiRgba, SharedString,
    Size, WeakEntity, Window, div, img, prelude::*, px,
};
use std::rc::Rc;
use std::{
    collections::{HashMap, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};
use theme::{TextStyle, Theme, Typeset};
use ui::{
    icons::glyph,
    tooltip::{Tooltip, TooltipExt as _},
    widgets::{ButtonStyle, Buttons as _},
};

mod fonts;

pub const LANGUAGE: &str = "mermaid";

/// The debug selector on the drawn diagram, inside the box [`LANGUAGE`]
/// selects.
pub const DIAGRAM_SELECTOR: &str = "mermaid-diagram";

/// Opens a mermaid source in the host's fullscreen diagram viewer.
pub type Viewer = Rc<dyn Fn(String, &mut Window, &mut App)>;

struct ViewerInstalled(Viewer);

impl Global for ViewerInstalled {}

/// `cx.set_mermaid_viewer(my_viewer)` — call once at boot. The callback
/// receives the fence's mermaid source and should open it in a larger view.
pub fn set_viewer(cx: &mut App, open: impl Fn(String, &mut Window, &mut App) + 'static) {
    cx.set_global(ViewerInstalled(Rc::new(open)));
}

fn viewer(cx: &App) -> Option<Viewer> {
    cx.try_global::<ViewerInstalled>()
        .map(|installed| installed.0.clone())
}

/// Completed drawings retained beyond the fences displaying them.
const CACHED: usize = 64;

/// Byte budget for retained drawings (Wave 16), estimated as
/// natural width × height × 16 (RGBA at a 2× device scale; the
/// painted raster is fit-to-frame, so this overestimates wide
/// diagrams and is the right order for typical ones). The count
/// cap alone let 64 large rasters — several MiB each — accumulate.
const CACHED_BYTES: usize = 64 * 1024 * 1024;

/// How far the corner buttons zoom a diagram. `cx.set_mermaid_zoom(zoom)`
/// installs it for the app; [`Zoom::default`] stands before that. A diagram
/// larger than its box zooms out past [`Self::min`] to the scale at which it
/// fits, and opens there.
///
/// `min <= 1.0 <= max` and `step > 1.0`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zoom {
    /// The farthest out, as a scale of the diagram's own size.
    pub min: f32,
    /// The closest in.
    pub max: f32,
    /// One button press's zoom.
    pub step: f32,
}

impl Default for Zoom {
    fn default() -> Self {
        Self {
            min: 0.5,
            // 500% inline too, on top of document zoom.
            max: 5.0,
            step: 1.25,
        }
    }
}

impl Zoom {
    pub(crate) fn of(cx: &App) -> Self {
        cx.try_global::<Installed>()
            .map_or_else(Self::default, |installed| installed.0)
    }

    /// One press from `scale`, in or out, between `floor` and [`Self::max`].
    /// A press across 100% stops there.
    fn press(&self, scale: f32, inward: bool, floor: f32) -> f32 {
        let next = match inward {
            true => scale * self.step,
            false => scale / self.step,
        };
        let next = match (scale < 1.0) != (next < 1.0) && scale != 1.0 {
            true => 1.0,
            false => next,
        };
        next.clamp(floor, self.max)
    }
}

/// The smallest default scale: below this a diagram's labels stop being
/// readable, so a very wide diagram opens at this scale and pans instead
/// of shrinking to fit.
const MIN_READABLE: f32 = 0.75;
/// The largest default scale: a small diagram scales up to fill the width
/// (so its labels are as readable as a wide one's), but not past this.
const MAX_DEFAULT: f32 = 1.6;

/// The scale a diagram opens at in a box `frame_width` wide: fill the
/// width, scaling small diagrams up and wide ones down, within the
/// readable band. Height never enters into it — the box stands as tall
/// as the scaled diagram, so nothing is clipped vertically.
fn fit(natural: (f32, f32), frame_width: f32) -> f32 {
    if natural.0 <= 0.0 || frame_width <= 0.0 {
        return 1.0;
    }
    (frame_width / natural.0).clamp(MIN_READABLE, MAX_DEFAULT)
}

/// `pan` kept so the scaled diagram cannot be dragged away from the box:
/// an axis where it fits stays at 0, a larger axis pans between its edges.
fn clamp_pan(pan: Point<Pixels>, scaled: (f32, f32), frame: Size<Pixels>) -> Point<Pixels> {
    let clamp = |value: Pixels, size: f32, frame: Pixels| {
        let frame = f32::from(frame);
        if size <= frame {
            px(theme::layout::LENGTH_0)
        } else {
            px(f32::from(value).clamp(frame - size, 0.0))
        }
    };
    Point {
        x: clamp(pan.x, scaled.0, frame.width),
        y: clamp(pan.y, scaled.1, frame.height),
    }
}

struct Installed(Zoom);

impl Global for Installed {}

/// `cx.set_mermaid_zoom(my_zoom)` — call once at boot.
pub(crate) fn set_zoom(cx: &mut App, zoom: Zoom) {
    cx.set_global(Installed(zoom));
}

/// A drawn diagram, or the error's text for source that did not draw, so a
/// fence being typed is not parsed again every frame.
type Drawing = Result<Entity<Diagram>, SharedString>;

type Waiters = HashMap<EntityId, WeakEntity<Fence>>;

#[derive(Default)]
struct Cache {
    /// (key, drawing, estimated retained bytes), oldest first.
    completed: VecDeque<(u64, Drawing, usize)>,
    bytes: usize,
    pending: HashMap<u64, Waiters>,
}

impl Global for Cache {}

impl Cache {
    fn get(&mut self, key: u64) -> Option<Drawing> {
        let index = self.completed.iter().position(|(id, _, _)| *id == key)?;
        let entry = self.completed.remove(index)?;
        let drawing = entry.1.clone();
        self.completed.push_back(entry);
        Some(drawing)
    }

    fn finish(&mut self, key: u64, drawing: Drawing, est_bytes: usize) -> Waiters {
        // A drawing bigger than the whole budget is shown by its
        // fence but not retained for other fences.
        if est_bytes <= CACHED_BYTES {
            while self.completed.len() >= CACHED || self.bytes + est_bytes > CACHED_BYTES {
                match self.completed.pop_front() {
                    Some((_, _, bytes)) => self.bytes -= bytes,
                    None => break,
                }
            }
            self.bytes += est_bytes;
            self.completed.push_back((key, drawing, est_bytes));
        }
        self.pending.remove(&key).unwrap_or_default()
    }
}

#[derive(Default)]
struct Fence {
    key: Option<u64>,
    drawing: Option<Drawing>,
    last: Option<Shown>,
}

#[derive(Clone)]
struct Shown {
    key: u64,
    id: String,
    diagram: Entity<Diagram>,
}

/// A drawn diagram: its SVG parsed, its size, and its last rasters with
/// the device scales they were made at. A few scales are kept, not one:
/// the same diagram can stand in a block fence and in live preview at
/// once (a split view), each at its own scale, and a single slot would
/// re-rasterize on every frame the two alternate.
struct Diagram {
    svg: usvg::Tree,
    natural: (f32, f32),
    rasters: Vec<(f32, Arc<RenderImage>)>,
}

/// Rasters kept per diagram, most recently used last.
const RASTERS: usize = 3;

impl Diagram {
    /// The diagram at `scale` device pixels to its own, made again only
    /// when that scale has not been made lately.
    fn raster(
        &mut self,
        scale: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Arc<RenderImage>> {
        if let Some(index) = self.rasters.iter().position(|(at, _)| *at == scale) {
            let entry = self.rasters.remove(index);
            let image = entry.1.clone();
            self.rasters.push(entry);
            return Some(image);
        }
        let image = rasterize(&self.svg, scale)?;
        self.rasters.push((scale, image.clone()));
        while self.rasters.len() > RASTERS {
            let (_, old) = self.rasters.remove(0);
            cx.drop_image(old, Some(window));
        }
        Some(image)
    }
}

/// `svg` at `scale` device pixels to its own, as gpui takes an image: BGRA,
/// not premultiplied.
fn rasterize(svg: &usvg::Tree, scale: f32) -> Option<Arc<RenderImage>> {
    let size = svg.size().to_int_size().scale_by(scale)?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size.width(), size.height())?;
    resvg::render(
        svg,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let mut pixels = pixmap.take();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        gpui::swap_rgba_pa_to_bgra(pixel);
    }
    let buffer = image::RgbaImage::from_raw(size.width(), size.height(), pixels)?;
    Some(Arc::new(RenderImage::new([image::Frame::new(buffer)])))
}

/// One diagram's view: its scale, `None` until a zoom button is pressed; how
/// far it is panned; the press a pan is following — where the pointer and the
/// pan were when it went down; and the box's size as last frame laid it out.
#[derive(Clone, Copy, Default)]
struct View {
    zoom: Option<f32>,
    pan: Point<Pixels>,
    held: Option<(Point<Pixels>, Point<Pixels>)>,
    frame: Option<Size<Pixels>>,
}

fn rgba(color: Hsla) -> Rgba {
    let GpuiRgba { r, g, b, a } = color.into();
    [r, g, b, a].map(|channel| (channel.clamp(0.0, 1.0) * 255.0).round() as u8)
}

fn blend_over(bottom: Rgba, top: Hsla) -> Rgba {
    let [r, g, b, a] = bottom;
    let bottom = GpuiRgba {
        r: f32::from(r) / 255.0,
        g: f32::from(g) / 255.0,
        b: f32::from(b) / 255.0,
        a: f32::from(a) / 255.0,
    };
    let top: GpuiRgba = top.into();
    let top_a = top.a.clamp(0.0, 1.0);
    let bottom_a = bottom.a.clamp(0.0, 1.0);
    let out_a = top_a + bottom_a * (1.0 - top_a);
    let channel = |t: f32, b: f32| {
        if out_a <= 0.0 {
            0.0
        } else {
            (t * top_a + b * bottom_a * (1.0 - top_a)) / out_a
        }
    };
    [
        channel(top.r, bottom.r),
        channel(top.g, bottom.g),
        channel(top.b, bottom.b),
        out_a,
    ]
    .map(|channel| (channel.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// The theme's colours for the `--bezel-*` tokens.
///
/// For a renderer without CSS custom properties: the fence bakes them into
/// its SVG, and a document with no stylesheet of its own (a PDF export) does
/// the same rather than leaving `var(…)` for the rasterizer to drop.
pub fn colors(theme: &Theme) -> Colors {
    // Match the fence panel (`bg(theme.ink(0.035))`) so edge-label backplates
    // and color-mixed fills blend into the same surface the diagram sits on.
    let base = rgba(theme.bg);
    let panel_bg = blend_over(base, theme.ink(0.035));
    // Derive solid fills/strokes from the panel background. This keeps contrast
    // stable in both appearances (dark theme.surface can be nearly the same as
    // the panel, and translucent border tokens can be too faint there).
    let surface = blend_over(base, theme.ink(0.07));
    let surface_alt = blend_over(base, theme.ink(0.13));
    let line = blend_over(base, theme.ink(0.42));
    let border = blend_over(base, theme.ink(0.24));
    Colors {
        bg: panel_bg,
        // The theme's text tokens are translucent; baked into an SVG they would
        // blend with whatever is behind the diagram (fainter still over a fill),
        // so flatten them onto the panel first.
        fg: blend_over(panel_bg, theme.text),
        muted: blend_over(panel_bg, theme.text_muted),
        line,
        surface,
        surface_alt,
        border,
        accent: rgba(theme.accent),
        critical: rgba(theme.danger),
        series: std::array::from_fn(|index| rgba(theme.categorical(index))),
    }
}

/// What a diagram sits on. `Theme` (the default everywhere) follows the app
/// theme; the expanded viewer lets the user pick the others. The palette is
/// chosen for the background, so label text always contrasts with what is
/// behind it — the old expanded view flattened a dark-theme palette onto
/// white, which made every message label faint grey on white.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DiagramBackground {
    #[default]
    Theme,
    Transparent,
    White,
    Dark,
}

impl DiagramBackground {
    pub const ALL: [Self; 4] = [Self::Theme, Self::Transparent, Self::White, Self::Dark];

    pub fn label(self) -> &'static str {
        match self {
            Self::Theme => "Theme",
            Self::Transparent => "Transparent",
            Self::White => "White",
            Self::Dark => "Dark",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Theme => "theme",
            Self::Transparent => "transparent",
            Self::White => "white",
            Self::Dark => "dark",
        }
    }

    pub fn from_str(value: &str) -> Self {
        match value {
            "transparent" => Self::Transparent,
            "white" => Self::White,
            "dark" => Self::Dark,
            _ => Self::Theme,
        }
    }

    /// The solid colour painted behind the diagram, `None` for transparent
    /// (the viewer paints a checkerboard there).
    pub fn backdrop(self, theme: &Theme) -> Option<Rgba> {
        match self {
            Self::Theme => Some(colors(theme).bg),
            Self::Transparent => None,
            Self::White => Some([255, 255, 255, 255]),
            Self::Dark => Some([30, 30, 30, 255]),
        }
    }

    /// Whether the palette for this background is a dark one (light text).
    pub fn is_dark(self, theme: &Theme) -> bool {
        match self {
            Self::White => false,
            Self::Dark => true,
            Self::Theme | Self::Transparent => luminance(rgba(theme.bg)) < 0.5,
        }
    }
}

/// Relative luminance of an sRGB colour, 0 (black) to 1 (white).
fn luminance([r, g, b, _]: Rgba) -> f32 {
    let channel = |value: u8| {
        let value = f32::from(value) / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
}

/// WCAG contrast ratio between two colours, 1 to 21.
#[cfg(test)]
fn contrast(a: Rgba, b: Rgba) -> f32 {
    let (hi, lo) = {
        let (a, b) = (luminance(a), luminance(b));
        if a >= b { (a, b) } else { (b, a) }
    };
    (hi + 0.05) / (lo + 0.05)
}

/// The palette for `background`: the theme's own for `Theme`/`Transparent`,
/// a fixed readable light or dark set for `White`/`Dark`. `muted` (message
/// labels in sequence diagrams) is kept at readable contrast, not the faint
/// grey the white-flattened export produced.
pub fn palette(theme: &Theme, background: DiagramBackground) -> Colors {
    let themed = colors(theme);
    match background {
        DiagramBackground::Theme => themed,
        DiagramBackground::Transparent => Colors {
            bg: [0, 0, 0, 0],
            ..themed
        },
        DiagramBackground::White => Colors {
            bg: [255, 255, 255, 255],
            fg: [26, 26, 26, 255],
            muted: [64, 64, 64, 255],
            line: [89, 89, 89, 255],
            surface: [242, 242, 242, 255],
            surface_alt: [230, 230, 230, 255],
            border: [140, 140, 140, 255],
            ..themed
        },
        DiagramBackground::Dark => Colors {
            bg: [30, 30, 30, 255],
            fg: [238, 238, 238, 255],
            muted: [196, 196, 196, 255],
            line: [170, 170, 170, 255],
            surface: [42, 42, 42, 255],
            surface_alt: [54, 54, 54, 255],
            border: [110, 110, 110, 255],
            ..themed
        },
    }
}

/// Supersampling over the displayed device pixels. Rasterizing at exactly
/// the displayed size leaves text at the mercy of the GPU's image filter;
/// twice the pixels, downscaled, is razor sharp at any zoom.
const SUPERSAMPLE: f32 = 2.0;

/// Raster ceilings: longest side and total pixels (16M px RGBA = 64 MiB).
/// A pixel budget, not just a side cap, so a tall narrow diagram can
/// still supersample at 300% zoom on a 2x display.
const MAX_RASTER_SIDE: f32 = 8192.0;
const MAX_RASTER_PIXELS: f32 = 16_777_216.0;

/// Largest raster scale for `natural` within the ceilings above.
fn raster_cap(natural: (f32, f32)) -> f32 {
    let longest = natural.0.max(natural.1).max(1.0);
    let area = (natural.0.max(1.0) * natural.1.max(1.0)).sqrt();
    (MAX_RASTER_SIDE / longest).min(MAX_RASTER_PIXELS.sqrt() / area)
}

/// The raster scale (raster pixels per SVG unit) for a diagram displayed at
/// `display_scale` logical pixels per SVG unit on a `device_scale` display:
/// supersampled, quantized up to half-steps so continuous zoom does not
/// re-rasterize every tick, and capped so the longest side stays bounded.
pub fn raster_scale(display_scale: f32, device_scale: f32, natural: (f32, f32)) -> f32 {
    let needed = (display_scale.max(0.01) * device_scale.max(0.5) * SUPERSAMPLE).max(0.25);
    let quantized = (needed * 2.0).ceil() / 2.0;
    quantized.min(raster_cap(natural)).max(0.05)
}

/// A diagram drawn once (the same renderer the markdown fence uses), ready
/// to rasterize crisply at any zoom. The expanded viewer holds one of these
/// instead of re-rendering a fixed-size PNG every frame.
pub struct PreparedDiagram {
    svg: usvg::Tree,
    svg_text: String,
    natural: (f32, f32),
    background: DiagramBackground,
    backdrop: Option<Rgba>,
}

/// Draw `code` with `theme`'s fonts and the palette for `background`.
/// `size` is the label size in SVG units.
pub fn prepare(
    code: &str,
    size: f32,
    theme: &Theme,
    background: DiagramBackground,
) -> Option<PreparedDiagram> {
    let fonts = ui::fonts::database();
    let families = Families::resolve(&theme.font_sans, &theme.font_mono, &fonts);
    let parsing = usvg::Options {
        font_family: families.sans.clone(),
        ..usvg::Options::default()
    };
    let font_resolver = {
        let db = fonts.fonts.clone();
        usvg::FontdbResolver::new(move || db)
    };
    let resolvers = usvg::Resolvers {
        font: &font_resolver,
        ..usvg::Resolvers::default()
    };
    let options = Options {
        font_family: Some(families.sans.clone()),
        font_family_mono: Some(families.mono.clone()),
        font_size: f64::from(size),
        colors: Some(palette(theme, background)),
        ..Options::default()
    };
    let shaper = Shaper { families, fonts };
    let drawing = ::mermaid::render(code, &options, &shaper).ok()?;
    let svg = usvg::Tree::from_data(drawing.svg.as_bytes(), &parsing, &resolvers).ok()?;
    Some(PreparedDiagram {
        natural: (svg.size().width(), svg.size().height()),
        svg,
        svg_text: drawing.svg,
        background,
        backdrop: background.backdrop(theme),
    })
}

/// One raster of a [`PreparedDiagram`], with the numbers that prove it is
/// not being upscaled.
pub struct DiagramRaster {
    pub image: Arc<RenderImage>,
    /// Raster scale used (raster pixels per SVG unit).
    pub scale: f32,
    /// Raster size in pixels.
    pub pixels: (u32, u32),
}

impl PreparedDiagram {
    /// The diagram's own size in SVG units.
    pub fn natural(&self) -> (f32, f32) {
        self.natural
    }

    pub fn background(&self) -> DiagramBackground {
        self.background
    }

    /// Rasterize for display at `display_scale` × `device_scale`, supersampled
    /// (see [`raster_scale`]). Callers cache by the returned `scale`: while
    /// zoom stays within the same quantized bucket, reuse the raster.
    pub fn raster(&self, display_scale: f32, device_scale: f32) -> Option<DiagramRaster> {
        let scale = raster_scale(display_scale, device_scale, self.natural);
        let image = rasterize(&self.svg, scale)?;
        let pixels = (
            (self.natural.0 * scale).ceil() as u32,
            (self.natural.1 * scale).ceil() as u32,
        );
        Some(DiagramRaster {
            image,
            scale,
            pixels,
        })
    }

    /// The SVG text, with a background rect baked in unless transparent.
    pub fn svg_text(&self) -> String {
        let Some([r, g, b, _]) = self.backdrop else {
            return self.svg_text.clone();
        };
        let rect =
            format!("<rect width=\"100%\" height=\"100%\" fill=\"#{r:02x}{g:02x}{b:02x}\"/>");
        match self.svg_text.find('>') {
            Some(end) => {
                let mut out = String::with_capacity(self.svg_text.len() + rect.len());
                out.push_str(&self.svg_text[..=end]);
                out.push_str(&rect);
                out.push_str(&self.svg_text[end + 1..]);
                out
            }
            None => self.svg_text.clone(),
        }
    }

    /// PNG bytes at `scale` raster pixels per SVG unit, flattened onto the
    /// chosen background (alpha kept for transparent).
    pub fn png(&self, scale: f32) -> Option<Vec<u8>> {
        let scale = scale.min(raster_cap(self.natural)).max(0.05);
        let size = self.svg.size().to_int_size().scale_by(scale)?;
        let mut pixmap = resvg::tiny_skia::Pixmap::new(size.width(), size.height())?;
        resvg::render(
            &self.svg,
            resvg::tiny_skia::Transform::from_scale(scale, scale),
            &mut pixmap.as_mut(),
        );
        // tiny-skia is premultiplied. Flatten onto the backdrop
        // (C + bg·(1−a)); for transparent, un-premultiply and keep alpha.
        let mut pixels = pixmap.take();
        match self.backdrop {
            Some([br, bg, bb, _]) => {
                for pixel in pixels.chunks_exact_mut(4) {
                    let alpha = u16::from(pixel[3]);
                    for (channel, back) in pixel[..3].iter_mut().zip([br, bg, bb]) {
                        *channel = (u16::from(*channel) + u16::from(back) * (255 - alpha) / 255)
                            .min(255) as u8;
                    }
                    pixel[3] = 255;
                }
            }
            None => {
                for pixel in pixels.chunks_exact_mut(4) {
                    let alpha = u16::from(pixel[3]);
                    if alpha > 0 && alpha < 255 {
                        for channel in &mut pixel[..3] {
                            *channel = (u16::from(*channel) * 255 / alpha).min(255) as u8;
                        }
                    }
                }
            }
        }
        let buffer = image::RgbaImage::from_raw(size.width(), size.height(), pixels)?;
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(buffer)
            .write_to(&mut out, image::ImageFormat::Png)
            .ok()?;
        Some(out.into_inner())
    }
}

/// The diagram `code` describes, drawn with the app's fonts and rasterized to
/// PNG bytes.
///
/// For a consumer that rasterizes the SVG itself but has no font database of
/// its own — a PDF export — the SVG cannot be used as it is: usvg lays text
/// out from the database it is given, and its default one is empty, so every
/// label would be dropped. `size` is the label size in SVG pixels, and
/// `scale` the raster pixels per SVG unit. The result is flattened onto
/// white: it is meant for a page, not for compositing over app chrome.
/// The diagram as SVG text plus its size in SVG units (96 dpi pixels), for
/// consumers that embed vector graphics (PDF export). Text stays as `<text>`
/// naming `theme`'s fonts; the consumer must supply those fonts.
pub fn svg(code: &str, size: f32, theme: &Theme) -> Option<(String, f32, f32)> {
    let fonts = ui::fonts::database();
    let families = Families::resolve(&theme.font_sans, &theme.font_mono, &fonts);
    let parsing = usvg::Options {
        font_family: families.sans.clone(),
        ..usvg::Options::default()
    };
    let font_resolver = {
        let db = fonts.fonts.clone();
        usvg::FontdbResolver::new(move || db)
    };
    let resolvers = usvg::Resolvers {
        font: &font_resolver,
        ..usvg::Resolvers::default()
    };
    let options = Options {
        font_family: Some(families.sans.clone()),
        font_family_mono: Some(families.mono.clone()),
        font_size: f64::from(size),
        colors: Some(colors(theme)),
        ..Options::default()
    };
    let shaper = Shaper { families, fonts };
    let drawing = ::mermaid::render(code, &options, &shaper).ok()?;
    let tree = usvg::Tree::from_data(drawing.svg.as_bytes(), &parsing, &resolvers).ok()?;
    Some((drawing.svg, tree.size().width(), tree.size().height()))
}

pub fn png(code: &str, size: f32, theme: &Theme, scale: f32) -> Option<Vec<u8>> {
    png_scaled(code, size, theme, scale).map(|(bytes, _)| bytes)
}

/// [`png`] plus the raster scale actually used after the memory
/// caps, so a viewer displaying at a zoom can size the image by
/// the real pixels it got.
pub fn png_scaled(code: &str, size: f32, theme: &Theme, scale: f32) -> Option<(Vec<u8>, f32)> {
    let fonts = ui::fonts::database();
    let families = Families::resolve(&theme.font_sans, &theme.font_mono, &fonts);
    let parsing = usvg::Options {
        font_family: families.sans.clone(),
        ..usvg::Options::default()
    };
    let font_resolver = {
        let db = fonts.fonts.clone();
        usvg::FontdbResolver::new(move || db)
    };
    let resolvers = usvg::Resolvers {
        font: &font_resolver,
        ..usvg::Resolvers::default()
    };
    let options = Options {
        font_family: Some(families.sans.clone()),
        font_family_mono: Some(families.mono.clone()),
        font_size: f64::from(size),
        colors: Some(colors(theme)),
        ..Options::default()
    };
    let shaper = Shaper { families, fonts };
    let drawing = ::mermaid::render(code, &options, &shaper).ok()?;
    let svg = usvg::Tree::from_data(drawing.svg.as_bytes(), &parsing, &resolvers).ok()?;
    // Memory-safe caps (see `raster_cap`): side + total pixels, so a
    // 500%-zoom raster request cannot allocate an unbounded bitmap.
    // The requested scale already carries any supersampling wanted.
    let natural = (svg.size().width(), svg.size().height());
    let scale = scale.min(raster_cap(natural)).max(0.05);
    let size = svg.size().to_int_size().scale_by(scale)?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size.width(), size.height())?;
    resvg::render(
        &svg,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    // tiny-skia's pixmap is premultiplied, and a PDF page is white: flattening
    // onto white both un-premultiplies and keeps printpdf from having to
    // composite alpha (C·a + 255·(1−a) is `channel + 255 − alpha` here).
    let mut pixels = pixmap.take();
    for pixel in pixels.chunks_exact_mut(4) {
        let alpha = pixel[3];
        for channel in &mut pixel[..3] {
            *channel = (u16::from(*channel) + 255 - u16::from(alpha)).min(255) as u8;
        }
        pixel[3] = 255;
    }
    let buffer = image::RgbaImage::from_raw(size.width(), size.height(), pixels)?;
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(buffer)
        .write_to(&mut out, image::ImageFormat::Png)
        .ok()?;
    Some((out.into_inner(), scale))
}

fn drawn(
    code: &str,
    size: f32,
    theme: &Theme,
    fence: &Entity<Fence>,
    cx: &mut App,
) -> (u64, Option<Drawing>) {
    let fonts = ui::fonts::database();
    let families = Families::resolve(&theme.font_sans, &theme.font_mono, &fonts);
    let colors = colors(theme);
    let mut hasher = DefaultHasher::new();
    (code, size.to_bits(), &colors, &families, fonts.generation).hash(&mut hasher);
    let key = hasher.finish();
    let current = fence.read(cx);
    if current.key == Some(key) {
        return (key, current.drawing.clone());
    }
    let retained = current
        .last
        .as_ref()
        .filter(|last| last.key == key)
        .map(|last| Ok(last.diagram.clone()));
    let drawing = retained.or_else(|| cx.default_global::<Cache>().get(key));
    fence.update(cx, |fence, _| {
        fence.key = Some(key);
        fence.drawing = drawing.clone();
    });
    if drawing.is_some() {
        return (key, drawing);
    }
    let waiting = cx.default_global::<Cache>().pending.entry(key).or_default();
    let start = waiting.is_empty();
    waiting.insert(fence.entity_id(), fence.downgrade());
    if !start {
        return (key, None);
    }
    let parsing = usvg::Options {
        font_family: families.sans.clone(),
        ..usvg::Options::default()
    };
    let font_resolver = {
        let db = fonts.fonts.clone();
        usvg::FontdbResolver::new(move || db)
    };
    let options = Options {
        font_family: Some(families.sans.clone()),
        font_family_mono: Some(families.mono.clone()),
        font_size: f64::from(size),
        colors: Some(colors),
        ..Options::default()
    };
    let shaper = Shaper { families, fonts };
    let code = code.to_string();
    let job = cx.background_executor().spawn(async move {
        let drawing = ::mermaid::render(&code, &options, &shaper).map_err(|error| note(&error))?;
        let resolvers = usvg::Resolvers {
            font: &font_resolver,
            ..usvg::Resolvers::default()
        };
        let svg = usvg::Tree::from_data(drawing.svg.as_bytes(), &parsing, &resolvers)
            .map_err(|error| SharedString::from(error.to_string()))?;
        Ok((svg, (drawing.width as f32, drawing.height as f32)))
    });
    cx.spawn(async move |cx: &mut AsyncApp| {
        let result: Result<(usvg::Tree, (f32, f32)), SharedString> = job.await;
        cx.update(|cx| {
            let drawing = result.map(|(svg, natural)| {
                cx.new(|cx| {
                    cx.on_release(|diagram: &mut Diagram, cx| {
                        for (_, image) in diagram.rasters.drain(..) {
                            cx.drop_image(image, None);
                        }
                    })
                    .detach();
                    Diagram {
                        svg,
                        natural,
                        rasters: Vec::new(),
                    }
                })
            });
            let est_bytes = match &drawing {
                Ok(diagram) => {
                    let (width, height) = diagram.read(cx).natural;
                    (width.max(0.0) as usize)
                        .saturating_mul(height.max(0.0) as usize)
                        .saturating_mul(16)
                }
                Err(_) => 256,
            };
            let waiting = cx
                .default_global::<Cache>()
                .finish(key, drawing.clone(), est_bytes);
            for fence in waiting.into_values() {
                let _ = fence.update(cx, |fence, cx| {
                    if fence.key == Some(key) {
                        fence.drawing = Some(drawing.clone());
                        cx.notify();
                    }
                });
            }
        });
    })
    .detach();
    (key, None)
}

/// What a fence shows under source that did not draw: the error's message,
/// and the line it points at where the message does not show it.
fn note(error: &::mermaid::Error) -> SharedString {
    let mut text = error.message.clone();
    if !error.snippet.is_empty() && !text.contains(&error.snippet) {
        text.push('\n');
        text.push_str(&error.snippet);
    }
    text.into()
}

/// The diagram `code` describes, or the note its source is shown with. `block`
/// is the fence's place in its document.
pub(crate) fn render(
    code: &str,
    height: Option<u32>,
    block: usize,
    doc_scale: f32,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, SharedString> {
    // Document zoom (Ctrl/Cmd +/-): the whole box — viewport
    // height, diagram, stated fence height — scales with the
    // text around it, panning when wider than the column.
    let doc = if doc_scale.is_finite() {
        doc_scale.clamp(0.1, 10.0)
    } else {
        1.0
    };
    let height = height.map(|height| (height as f32 * doc).round() as u32);
    let size = TextStyle::Callout.painted();
    let theme = Theme::of(cx).clone();
    let fence = window.use_keyed_state(
        ElementId::named_usize("mermaid-fence", block),
        cx,
        |_, _| Fence::default(),
    );
    let (key, drawing) = drawn(code, size, &theme, &fence, cx);
    let shown = match drawing {
        Some(drawing) => {
            let diagram = drawing?;
            if let Some(last) = fence.read(cx).last.as_ref().filter(|last| last.key == key) {
                last.clone()
            } else {
                let mut hasher = DefaultHasher::new();
                (code, size.to_bits()).hash(&mut hasher);
                let shown = Shown {
                    key,
                    id: format!("mermaid-{:x}", hasher.finish()),
                    diagram,
                };
                fence.update(cx, |fence, _| fence.last = Some(shown.clone()));
                shown
            }
        }
        None => match fence.read(cx).last.clone() {
            Some(shown) => shown,
            None => {
                return Ok(fence_panel(&theme)
                    .when_some(height, |el, height| el.h(px(height as f32)))
                    .child(
                        fence_band(&theme)
                            .flex_none()
                            .text_color(theme.text_muted)
                            .child(LANGUAGE),
                    )
                    .into_any_element());
            }
        },
    };
    let Shown { id, diagram, .. } = shown;
    // The box stands as tall as the diagram at its opening scale, so the
    // whole drawing shows without clipping; zooming in pans inside it
    // rather than moving the page under it.
    let natural = diagram.read(cx).natural;
    let state = window.use_keyed_state(
        ElementId::from(SharedString::from(id.clone())),
        cx,
        |_, _| View::default(),
    );
    let view = *state.read(cx);
    let zoom = Zoom::of(cx);
    // Fit is measured against the unzoomed box, then the document
    // zoom multiplies it: at 500% the diagram is 5x its fitted
    // size and pans inside the column instead of shrinking back.
    let fit = view
        .frame
        .map_or(1.0, |frame| fit(natural, f32::from(frame.width)));
    let floor = zoom.min.min(fit);
    // Until a press, a diagram opens filling the width at a readable
    // scale: small ones scale up, wide ones down to the readable floor.
    // `view.zoom` is relative to the document zoom, so Ctrl/Cmd +/-
    // rescales an already-zoomed diagram proportionally.
    let relative = view.zoom.unwrap_or(fit).clamp(floor, zoom.max);
    let scale = relative * doc;
    let pan = view.frame.map_or(view.pan, |frame| {
        clamp_pan(view.pan, (natural.0 * scale, natural.1 * scale), frame)
    });
    // Supersampled + quantized, same as the expanded viewer: exact-size
    // rasters left label text soft under the GPU image filter, and every
    // zoom tick re-rasterized.
    let raster_at = raster_scale(scale, window.scale_factor(), natural);
    let image = diagram
        .update(cx, |diagram, cx| diagram.raster(raster_at, window, cx))
        .ok_or_else(|| SharedString::from("The diagram could not be drawn."))?;

    let (press, follow, release, release_out, measure) = (
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
    );
    let viewport = div()
        .id(SharedString::from(format!("{id}-view")))
        .debug_selector(|| LANGUAGE.into())
        .relative()
        .w_full()
        .map(|el| match height {
            Some(_) => el.flex_1().min_h_0(),
            None => el.h(px(natural.1 * fit * doc)),
        })
        .overflow_hidden()
        .map(|el| match view.held {
            Some(_) => el.cursor_grabbing(),
            None => el.cursor_grab(),
        })
        .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            press.update(cx, |view, cx| {
                view.held = Some((event.position, view.pan));
                cx.notify();
            });
        })
        .on_mouse_move(move |event: &MouseMoveEvent, _, cx| {
            let Some((from, pan)) = follow.read(cx).held else {
                return;
            };
            if !event.dragging() {
                return;
            }
            follow.update(cx, |view, cx| {
                view.pan = pan + (event.position - from);
                cx.notify();
            });
        })
        .on_mouse_up(MouseButton::Left, move |_, _, cx| end_pan(&release, cx))
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| end_pan(&release_out, cx))
        .child(
            gpui::canvas(
                move |bounds, _, cx| {
                    measure.update(cx, |view, cx| {
                        if view.frame != Some(bounds.size) {
                            view.frame = Some(bounds.size);
                            cx.notify();
                        }
                    })
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .child(
            div()
                .debug_selector(|| DIAGRAM_SELECTOR.into())
                .absolute()
                .left(pan.x)
                .top(pan.y)
                .child(
                    img(ImageSource::Render(image))
                        .w(px(natural.0 * scale))
                        .h(px(natural.1 * scale)),
                ),
        )
        .child(controls(&id, &state, view, relative, floor, zoom, &theme));

    let expand = expand_button(code, key as usize, &theme, window, cx);
    Ok(fence_panel(&theme)
        .when_some(height, |el, height| {
            el.h(px(height as f32)).flex().flex_col()
        })
        .child(
            fence_band(&theme)
                .flex_none()
                .text_color(theme.text_muted)
                .child(LANGUAGE),
        )
        .child(viewport)
        .children(expand)
        .child(copy_button(code, key as usize, &theme, window, cx))
        .into_any_element())
}

/// The largest scale a live-preview diagram opens at: a small diagram
/// scales up to fill the column, but not past this. The block fence's
/// readable band caps its opening scale the same way.
const MAX_SCALE_UP: f32 = 1.6;

/// The natural size of `code`'s diagram when it has already been drawn —
/// what a caller guessing the fence's height before building it (live
/// preview's column) can stand it at. `None` while it is still drawing,
/// or when it did not draw.
pub(crate) fn cached_natural(code: &str, cx: &mut App) -> Option<(f32, f32)> {
    let size = TextStyle::Callout.painted();
    let theme = Theme::of(cx).clone();
    let fonts = ui::fonts::database();
    let families = Families::resolve(&theme.font_sans, &theme.font_mono, &fonts);
    let colors = colors(&theme);
    let mut hasher = DefaultHasher::new();
    (code, size.to_bits(), &colors, &families, fonts.generation).hash(&mut hasher);
    let key = hasher.finish();
    let drawing = cx.default_global::<Cache>().get(key)?;
    match drawing {
        Ok(diagram) => Some(diagram.read(cx).natural),
        Err(_) => None,
    }
}

/// The diagram `code` describes at its full height, for live preview:
/// scaled to the column's width (small diagrams up to [`MAX_SCALE_UP`]),
/// the box exactly as tall as the scaled diagram, nothing clipped and
/// nothing to pan — a press on it belongs to the editor, which reveals
/// the source. A stated `height` is the whole box's, band included, and
/// the diagram fits inside it. `line` is the fence's place in its
/// document, keying its drawing state apart from a block fence's.
/// Source that does not draw answers the note, as [`render`] does.
pub(crate) fn render_full(
    code: &str,
    height: Option<u32>,
    line: usize,
    doc_scale: f32,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, SharedString> {
    let size = TextStyle::Callout.painted();
    let theme = Theme::of(cx).clone();
    let fence = window.use_keyed_state(ElementId::named_usize("mermaid-live", line), cx, |_, _| {
        Fence::default()
    });
    let (key, drawing) = drawn(code, size, &theme, &fence, cx);
    let diagram = match drawing {
        Some(drawing) => drawing?,
        None => match fence.read(cx).last.clone() {
            Some(shown) => shown.diagram,
            None => {
                return Ok(fence_panel(&theme)
                    .w_full()
                    .when_some(height, |el, height| el.h(px(height as f32)))
                    .child(
                        fence_band(&theme)
                            .flex_none()
                            .text_color(theme.text_muted)
                            .child(LANGUAGE),
                    )
                    .child(
                        div()
                            .h(px(theme::layout::HEIGHT_160))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(theme.text_muted)
                            .child("Drawing diagram…"),
                    )
                    .into_any_element());
            }
        },
    };
    let natural = diagram.read(cx).natural;
    // Rasterized once at the largest scale it can stand at on this
    // display, longest side capped so a huge diagram's raster stays a
    // sane bitmap; the element scales it down to the column.
    let longest = natural.0.max(natural.1).max(1.0);
    let doc = if doc_scale.is_finite() {
        doc_scale.clamp(0.1, 10.0)
    } else {
        1.0
    };
    let raster_scale = (MAX_SCALE_UP * doc * window.scale_factor())
        .min(4096.0 / longest)
        .max(0.05);
    let image = diagram
        .update(cx, |diagram, cx| diagram.raster(raster_scale, window, cx))
        .ok_or_else(|| SharedString::from("The diagram could not be drawn."))?;
    let picture = img(ImageSource::Render(image));
    let viewport = div()
        .debug_selector(|| LANGUAGE.into())
        .relative()
        .flex()
        .flex_col()
        .items_center()
        .w_full()
        .min_w_0()
        .when(height.is_some(), |el| el.h_full())
        .child(match height {
            Some(_) => div()
                .debug_selector(|| DIAGRAM_SELECTOR.into())
                .flex()
                .items_center()
                .justify_center()
                .size_full()
                .child(picture.max_w_full().max_h_full())
                .into_any_element(),
            None => div()
                .debug_selector(|| DIAGRAM_SELECTOR.into())
                .mx_auto()
                .w_full()
                .max_w(px(natural.0 * MAX_SCALE_UP * doc))
                .aspect_ratio((natural.0 / natural.1.max(1.0)).max(0.01))
                .child(picture.size_full().object_fit(gpui::ObjectFit::Contain))
                .into_any_element(),
        });
    let expand = expand_button(code, key as usize, &theme, window, cx);
    Ok(fence_panel(&theme)
        .w_full()
        .when_some(height, |el, height| {
            el.h(px(height as f32)).flex().flex_col()
        })
        .child(
            fence_band(&theme)
                .flex_none()
                .text_color(theme.text_muted)
                .child(LANGUAGE),
        )
        .child(match height {
            Some(_) => div().flex_1().min_h_0().child(viewport).into_any_element(),
            None => viewport.into_any_element(),
        })
        .children(expand)
        .child(copy_button(code, key as usize, &theme, window, cx))
        .into_any_element())
}

fn expand_button(
    code: &str,
    ix: usize,
    theme: &Theme,
    _window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let open = viewer(cx)?;
    let text: SharedString = code.to_string().into();
    Some(
        div()
            .id(ElementId::named_usize("md-expand-mermaid", ix))
            .absolute()
            .top(px(theme::layout::SPACE_3))
            .right(px(theme::layout::SPACE_56))
            .h(px(theme::layout::HEIGHT_20))
            .px(px(theme::layout::SPACE_6))
            .rounded(px(theme::layout::RADIUS_5))
            .flex()
            .items_center()
            .cursor_pointer()
            .text_style(TextStyle::Caption)
            .text_color(theme.text_muted)
            .hover(|el| el.bg(theme.element_hover))
            .child("Expand")
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                open(text.to_string(), window, cx);
            })
            .into_any_element(),
    )
}

fn end_pan(state: &Entity<View>, cx: &mut App) {
    state.update(cx, |view, cx| {
        if view.held.take().is_some() {
            cx.notify();
        }
    });
}

/// Zoom out, zoom in and reset, in the box's bottom-right corner. `floor` is
/// the farthest out `scale` may go.
fn controls(
    id: &str,
    state: &Entity<View>,
    view: View,
    scale: f32,
    floor: f32,
    zoom: Zoom,
    theme: &Theme,
) -> AnyElement {
    let button = |name: &str,
                  icon: &'static [u8],
                  tip: &'static str,
                  enabled: bool,
                  act: Box<dyn Fn(&mut View)>| {
        let state = state.clone();
        theme
            .icon_button(icon, ButtonStyle::Ghost, None)
            .id(SharedString::from(format!("{id}-{name}")))
            .when(!enabled, |el| el.opacity(0.4))
            .with_tooltip(move |window, cx| Tooltip::text(tip, window, cx))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                if enabled {
                    state.update(cx, |view, cx| {
                        act(view);
                        cx.notify();
                    });
                }
            })
    };
    theme
        .control_group()
        .absolute()
        .right(px(theme::layout::SPACE_6))
        .bottom(px(theme::layout::SPACE_6))
        .cursor_default()
        .child(button(
            "zoom-out",
            glyph::ZoomOut,
            "Zoom out",
            scale > floor,
            Box::new(move |view| view.zoom = Some(zoom.press(scale, false, floor))),
        ))
        .child(button(
            "zoom-in",
            glyph::ZoomIn,
            "Zoom in",
            scale < zoom.max,
            Box::new(move |view| view.zoom = Some(zoom.press(scale, true, floor))),
        ))
        .child(button(
            "reset",
            glyph::RotateCcw,
            "Reset view",
            view.zoom.is_some() || view.pan != Point::default(),
            Box::new(|view| {
                view.zoom = None;
                view.pan = Point::default();
            }),
        ))
        .into_any_element()
}

#[cfg(test)]
#[path = "../../../tests/unit/mermaid_cache.rs"]
mod tests;
