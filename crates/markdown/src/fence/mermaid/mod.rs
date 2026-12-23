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
            max: 2.0,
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

/// The largest scale, up to 1, at which `natural` fits in `frame`.
fn fit(natural: (f32, f32), frame: Size<Pixels>) -> f32 {
    let ratio = (f32::from(frame.width) / natural.0).min(f32::from(frame.height) / natural.1);
    match ratio > 0.0 {
        true => ratio.min(1.0),
        false => 1.0,
    }
}

struct Installed(Zoom);

impl Global for Installed {}

/// `cx.set_mermaid_zoom(my_zoom)` — call once at boot.
pub(crate) fn set_zoom(cx: &mut App, zoom: Zoom) {
    cx.set_global(Installed(zoom));
}

/// The tallest the diagram stands on its own, whatever its height. A height
/// the fence states is the whole box's, band included, taken as it is.
const MAX_HEIGHT: f32 = 480.0;

/// A drawn diagram, or the error's text for source that did not draw, so a
/// fence being typed is not parsed again every frame.
type Drawing = Result<Entity<Diagram>, SharedString>;

type Waiters = HashMap<EntityId, WeakEntity<Fence>>;

#[derive(Default)]
struct Cache {
    completed: VecDeque<(u64, Drawing)>,
    pending: HashMap<u64, Waiters>,
}

impl Global for Cache {}

impl Cache {
    fn get(&mut self, key: u64) -> Option<Drawing> {
        let index = self.completed.iter().position(|(id, _)| *id == key)?;
        let entry = self.completed.remove(index)?;
        let drawing = entry.1.clone();
        self.completed.push_back(entry);
        Some(drawing)
    }

    fn finish(&mut self, key: u64, drawing: Drawing) -> Waiters {
        if self.completed.len() == CACHED {
            self.completed.pop_front();
        }
        self.completed.push_back((key, drawing));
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
        fontdb: fonts.fonts.clone(),
        ..usvg::Options::default()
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
    let tree = usvg::Tree::from_data(drawing.svg.as_bytes(), &parsing).ok()?;
    Some((drawing.svg, tree.size().width(), tree.size().height()))
}

pub fn png(code: &str, size: f32, theme: &Theme, scale: f32) -> Option<Vec<u8>> {
    let fonts = ui::fonts::database();
    let families = Families::resolve(&theme.font_sans, &theme.font_mono, &fonts);
    let parsing = usvg::Options {
        font_family: families.sans.clone(),
        fontdb: fonts.fonts.clone(),
        ..usvg::Options::default()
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
    let svg = usvg::Tree::from_data(drawing.svg.as_bytes(), &parsing).ok()?;
    // A bitmap this size is a few hundred megabytes at worst; keep the
    // longest side under the same ceiling the PDF renderer enforces.
    let longest = svg.size().width().max(svg.size().height());
    let scale = if longest > 4000.0 {
        (4000.0 / longest).min(scale)
    } else {
        scale
    };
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
    Some(out.into_inner())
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
        fontdb: fonts.fonts.clone(),
        ..usvg::Options::default()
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
        let svg = usvg::Tree::from_data(drawing.svg.as_bytes(), &parsing)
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
            let waiting = cx.default_global::<Cache>().finish(key, drawing.clone());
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
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, SharedString> {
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
    // The box keeps the unzoomed diagram's height, so zooming moves what is in
    // it rather than the page under it.
    let natural = diagram.read(cx).natural;
    let state = window.use_keyed_state(
        ElementId::from(SharedString::from(id.clone())),
        cx,
        |_, _| View::default(),
    );
    let view = *state.read(cx);
    let zoom = Zoom::of(cx);
    let fit = view.frame.map_or(1.0, |frame| fit(natural, frame));
    let floor = zoom.min.min(fit);
    // Until a press, a diagram larger than its box opens fitted to it.
    let scale = view.zoom.unwrap_or(fit).clamp(floor, zoom.max);
    let image = diagram
        .update(cx, |diagram, cx| {
            diagram.raster(scale * window.scale_factor(), window, cx)
        })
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
            None => el.h(px(natural.1.min(MAX_HEIGHT))),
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
                .left(view.pan.x)
                .top(view.pan.y)
                .child(
                    img(ImageSource::Render(image))
                        .w(px(natural.0 * scale))
                        .h(px(natural.1 * scale)),
                ),
        )
        .child(controls(&id, &state, view, scale, floor, zoom, &theme));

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
                            .h(px(160.0))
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
    let raster_scale = (MAX_SCALE_UP * window.scale_factor())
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
                .max_w(px(natural.0 * MAX_SCALE_UP))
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
            .top(px(3.0))
            .right(px(56.0))
            .h(px(20.0))
            .px(px(6.0))
            .rounded(px(5.0))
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
        .right(px(6.0))
        .bottom(px(6.0))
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
