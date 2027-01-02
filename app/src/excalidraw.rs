//! Drawings: Obsidian-Excalidraw-compatible `.excalidraw.md` files.
//!
//! Format (the Obsidian Excalidraw plugin's): YAML frontmatter with
//! `excalidraw-plugin: parsed`, a `# Excalidraw Data` section listing
//! text elements for search, then `## Drawing` with the scene JSON in a
//! ```json fence (or ```compressed-json — base64 deflate — when the
//! plugin's compression is on), all wrapped in `%%` comments so the
//! markdown face stays quiet. A bare `.excalidraw` file is the scene
//! JSON alone. Both open here.
//!
//! The scene is kept as `serde_json::Value` and edited in place, and
//! everything outside the JSON fence is kept byte-for-byte, so fields
//! this build does not know — element kinds, appState, files, plugin
//! metadata — survive a save untouched. That is the whole compat
//! strategy: understand the elements we can paint and edit, carry the
//! rest.
//!
//! Painting the editor is ours (GPUI paths; bezel-canvas is a card
//! board, the wrong model for freehand strokes), but export and embed
//! previews go through `excalidraw-render` (MIT OR Apache-2.0, pure
//! Rust, bundled fonts), which matches Excalidraw's own exporter —
//! hand-rolling that fidelity (rough.js hachure, font metrics) would
//! be strictly worse.

use std::cell::{Cell, RefCell};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{AnyElement, Bounds, Context, FocusHandle, MouseButton, Window, div, prelude::*, px};
use serde_json::{Map, Value, json};
use theme::Theme;
use ui::icons::glyph;
use ui::input::TextField;
use ui::tooltip::Tooltip;

use crate::app::NotesApp;

/// Folder new drawings are created in when the setting is untouched —
/// the Obsidian Excalidraw plugin's default.
pub(crate) const DEFAULT_FOLDER: &str = "Excalidraw";

/// True when `path` names a drawing: `Name.excalidraw.md` (Obsidian)
/// or a bare `Name.excalidraw` scene file, any case.
pub(crate) fn is_drawing_path(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let lower = name.to_lowercase();
    lower.ends_with(".excalidraw.md") || lower.ends_with(".excalidraw")
}

/// True when a wikilink/embed destination names a drawing:
/// `[[Sketch.excalidraw]]`, `[[Sketch.excalidraw.md]]`, or a path
/// ending in either.
pub(crate) fn is_drawing_name(name: &str) -> bool {
    let lower = name.trim().to_lowercase();
    lower.ends_with(".excalidraw") || lower.ends_with(".excalidraw.md")
}

/// The file name for a new drawing in a folder whose existing entry
/// names are `taken` (case-insensitive): `Drawing.excalidraw.md`,
/// then `Drawing 1.excalidraw.md`, … — the plugin's naming shape.
pub(crate) fn new_drawing_name<'a>(taken: impl IntoIterator<Item = &'a str>) -> String {
    let taken: Vec<String> = taken.into_iter().map(str::to_lowercase).collect();
    let mut n = 0usize;
    loop {
        let name = match n {
            0 => "Drawing.excalidraw.md".to_string(),
            n => format!("Drawing {n}.excalidraw.md"),
        };
        if !taken.contains(&name.to_lowercase()) {
            return name;
        }
        n += 1;
    }
}

/// An empty scene, Excalidraw's own shape.
pub(crate) fn empty_scene() -> Value {
    json!({
        "type": "excalidraw",
        "version": 2,
        "source": "https://excalidraw.com",
        "elements": [],
        "appState": { "gridSize": null, "viewBackgroundColor": "#ffffff" },
        "files": {}
    })
}

/// A brand-new drawing file's contents, in the Obsidian plugin's
/// layout, so the file is at home in either app from birth.
pub(crate) fn new_drawing_text() -> String {
    let scene = serde_json::to_string_pretty(&empty_scene()).unwrap_or_else(|_| "{}".into());
    format!(
        "---\n\nexcalidraw-plugin: parsed\ntags: [excalidraw]\n\n---\n\
         ==\u{26a0}  Switch to EXCALIDRAW VIEW in the MORE OPTIONS menu of this document. \u{26a0}== \
         You can decompress Drawing data with the command palette: 'Decompress current Excalidraw file'. \
         For more info check in plugin settings under 'Saving'\n\n\
         # Excalidraw Data\n\n## Text Elements\n\n## Drawing\n```json\n{scene}\n```\n%%\n"
    )
}

/// One parsed drawing file: the scene plus everything around it.
#[derive(Clone, Debug)]
pub(crate) struct Drawing {
    pub(crate) scene: Value,
    /// File text before the scene JSON (frontmatter, headings, the
    /// opening fence). Empty for a bare `.excalidraw` file.
    prefix: String,
    /// File text after the scene JSON (closing fence, `%%`, …).
    suffix: String,
    /// The scene arrived compressed; saving writes it back plain and
    /// renames the fence, like the plugin's decompress command.
    compressed: bool,
}

impl Drawing {
    /// The file contents to write now. Only the JSON between the
    /// fences changes; the rest of the file is the file we opened.
    pub(crate) fn serialize(&self) -> String {
        let scene = serde_json::to_string_pretty(&self.scene).unwrap_or_else(|_| "{}".into());
        if self.prefix.is_empty() && self.suffix.is_empty() {
            return format!("{scene}\n");
        }
        let prefix = if self.compressed {
            self.prefix.replacen("```compressed-json", "```json", 1)
        } else {
            self.prefix.clone()
        };
        format!("{prefix}{scene}\n{}", self.suffix)
    }

    pub(crate) fn elements(&self) -> &[Value] {
        self.scene
            .get("elements")
            .and_then(Value::as_array)
            .map_or(&[], Vec::as_slice)
    }

    pub(crate) fn elements_mut(&mut self) -> &mut Vec<Value> {
        if !self.scene.is_object() {
            self.scene = empty_scene();
        }
        let scene = match self.scene.as_object_mut() {
            Some(scene) => scene,
            None => unreachable_scene(),
        };
        if !matches!(scene.get("elements"), Some(Value::Array(_))) {
            scene.insert("elements".to_string(), Value::Array(Vec::new()));
        }
        match scene.get_mut("elements") {
            Some(Value::Array(elements)) => elements,
            _ => unreachable_elements(),
        }
    }

    /// The scene JSON alone, for the exporter.
    pub(crate) fn scene_json(&self) -> String {
        serde_json::to_string(&self.scene).unwrap_or_else(|_| "{}".into())
    }
}

// The two helpers below exist only to satisfy the type checker on
// paths `elements_mut` has already made impossible; they return
// leaked empties rather than panicking (app lints deny panic).
fn unreachable_scene() -> &'static mut Map<String, Value> {
    Box::leak(Box::new(Map::new()))
}

fn unreachable_elements() -> &'static mut Vec<Value> {
    Box::leak(Box::new(Vec::new()))
}

/// Parse a drawing file. Refuses (rather than opening blank over) a
/// file whose scene cannot be found or read, so a save can never
/// destroy a drawing this build failed to understand.
pub(crate) fn parse_drawing(text: &str) -> Result<Drawing, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        // A just-created empty file is a blank drawing.
        return Ok(Drawing {
            scene: empty_scene(),
            prefix: String::new(),
            suffix: String::new(),
            compressed: false,
        });
    }
    if trimmed.starts_with('{') {
        let scene: Value = serde_json::from_str(trimmed)
            .map_err(|error| format!("not valid Excalidraw JSON: {error}"))?;
        check_scene(&scene)?;
        return Ok(Drawing {
            scene,
            prefix: String::new(),
            suffix: String::new(),
            compressed: false,
        });
    }
    // The markdown face: find the Drawing fence. The plugin writes
    // ```json or ```compressed-json under `## Drawing`; accept the
    // first such fence anywhere, as older plugin versions vary.
    for (fence, compressed) in [("```compressed-json", true), ("```json", false)] {
        if let Some(open) = text.find(fence) {
            let after_fence = open + fence.len();
            let Some(line_end) = text[after_fence..].find('\n') else {
                continue;
            };
            let body_start = after_fence + line_end + 1;
            let Some(close) = text[body_start..].find("\n```") else {
                continue;
            };
            let body = &text[body_start..body_start + close];
            let scene_text = if compressed {
                decompress(body)?
            } else {
                body.to_string()
            };
            let scene: Value = serde_json::from_str(scene_text.trim())
                .map_err(|error| format!("drawing JSON does not parse: {error}"))?;
            check_scene(&scene)?;
            return Ok(Drawing {
                scene,
                prefix: text[..body_start].to_string(),
                suffix: text[body_start + close + 1..].to_string(),
                compressed,
            });
        }
    }
    Err("no Excalidraw drawing data found".to_string())
}

fn check_scene(scene: &Value) -> Result<(), String> {
    match scene.get("elements") {
        Some(Value::Array(_)) | None => Ok(()),
        Some(_) => Err("drawing \"elements\" is not a list".to_string()),
    }
}

/// The plugin's compressed form: base64 of a raw-deflate stream
/// (pako's `deflate` in the browser). Decoded with the same crates
/// the lockfile already carries for other features.
fn decompress(body: &str) -> Result<String, String> {
    use std::io::Read as _;
    let compact: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = base64_decode(&compact).ok_or("compressed drawing is not base64")?;
    let mut decoder = flate2::read::DeflateDecoder::new(bytes.as_slice());
    let mut text = String::new();
    decoder
        .read_to_string(&mut text)
        .map_err(|error| format!("compressed drawing does not inflate: {error}"))?;
    Ok(text)
}

/// Standard-alphabet base64, padding optional. Small enough to own
/// rather than add a dependency for one call site.
fn base64_decode(input: &str) -> Option<Vec<u8>> {
    fn value(byte: u8) -> Option<u32> {
        match byte {
            b'A'..=b'Z' => Some(u32::from(byte - b'A')),
            b'a'..=b'z' => Some(u32::from(byte - b'a') + 26),
            b'0'..=b'9' => Some(u32::from(byte - b'0') + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let bytes: Vec<u8> = input.bytes().filter(|b| *b != b'=').collect();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for chunk in bytes.chunks(4) {
        if chunk.len() == 1 {
            return None;
        }
        let mut acc: u32 = 0;
        for (i, byte) in chunk.iter().enumerate() {
            acc |= value(*byte)? << (18 - 6 * i);
        }
        out.push((acc >> 16) as u8);
        if chunk.len() > 2 {
            out.push((acc >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(acc as u8);
        }
    }
    Some(out)
}

// ---- element accessors -----------------------------------------------------
//
// Elements are `Value`s; these read the fields painting and hit
// testing need, with Excalidraw's defaults when a field is absent.

pub(crate) fn el_str<'a>(element: &'a Value, key: &str) -> Option<&'a str> {
    element.get(key).and_then(Value::as_str)
}

pub(crate) fn el_f32(element: &Value, key: &str, fallback: f32) -> f32 {
    element
        .get(key)
        .and_then(Value::as_f64)
        .map_or(fallback, |value| value as f32)
}

pub(crate) fn el_kind(element: &Value) -> &str {
    el_str(element, "type").unwrap_or("")
}

pub(crate) fn el_deleted(element: &Value) -> bool {
    element
        .get("isDeleted")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// An element's box in scene units: x, y, width, height. Line-like
/// elements store points relative to x/y, and width/height are the
/// points' extent, so the box is the same shape for every kind.
pub(crate) fn el_box(element: &Value) -> (f32, f32, f32, f32) {
    (
        el_f32(element, "x", 0.0),
        el_f32(element, "y", 0.0),
        el_f32(element, "width", 0.0).abs(),
        el_f32(element, "height", 0.0).abs(),
    )
}

/// A line/arrow/freedraw element's points in scene units.
pub(crate) fn el_points(element: &Value) -> Vec<(f32, f32)> {
    let (x, y, _, _) = el_box(element);
    element
        .get("points")
        .and_then(Value::as_array)
        .map(|points| {
            points
                .iter()
                .filter_map(|point| {
                    let pair = point.as_array()?;
                    Some((
                        x + pair.first().and_then(Value::as_f64).unwrap_or(0.0) as f32,
                        y + pair.get(1).and_then(Value::as_f64).unwrap_or(0.0) as f32,
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Whether `point` (scene units) hits `element`, with `slack` units
/// of forgiveness. Strokes hit by segment distance; shapes by box
/// (rotation ignored — a rotated shape's box is its unrotated one,
/// close enough for selection at MVP scale, and painting is exact).
pub(crate) fn el_hit(element: &Value, point: (f32, f32), slack: f32) -> bool {
    if el_deleted(element) {
        return false;
    }
    match el_kind(element) {
        "line" | "arrow" | "freedraw" => {
            let points = el_points(element);
            if points.len() < 2 {
                let (x, y, w, h) = el_box(element);
                return point.0 >= x - slack
                    && point.0 <= x + w + slack
                    && point.1 >= y - slack
                    && point.1 <= y + h + slack;
            }
            points
                .windows(2)
                .any(|pair| segment_distance(point, pair[0], pair[1]) <= slack.max(4.0))
        }
        _ => {
            let (x, y, w, h) = el_box(element);
            point.0 >= x - slack
                && point.0 <= x + w + slack
                && point.1 >= y - slack
                && point.1 <= y + h + slack
        }
    }
}

fn segment_distance(point: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let length_sq = dx * dx + dy * dy;
    let t = if length_sq <= f32::EPSILON {
        0.0
    } else {
        (((point.0 - a.0) * dx + (point.1 - a.1) * dy) / length_sq).clamp(0.0, 1.0)
    };
    let (cx, cy) = (a.0 + t * dx, a.1 + t * dy);
    ((point.0 - cx).powi(2) + (point.1 - cy).powi(2)).sqrt()
}

/// The scene's content bounds (live elements only), for fit/export.
pub(crate) fn scene_bounds(scene: &Value) -> Option<(f32, f32, f32, f32)> {
    let elements = scene.get("elements").and_then(Value::as_array)?;
    let mut bounds: Option<(f32, f32, f32, f32)> = None;
    for element in elements.iter().filter(|el| !el_deleted(el)) {
        let (x, y, w, h) = el_box(element);
        bounds = Some(match bounds {
            None => (x, y, x + w, y + h),
            Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x + w), y1.max(y + h)),
        });
    }
    bounds
}

/// Parse an Excalidraw colour (`#rrggbb`, `#rgb`, `transparent`).
pub(crate) fn parse_color(text: &str) -> Option<gpui::Rgba> {
    let hex = text.trim().strip_prefix('#')?;
    let value = u32::from_str_radix(hex, 16).ok()?;
    match hex.len() {
        6 => Some(gpui::rgb(value)),
        3 => {
            let (r, g, b) = ((value >> 8) & 0xf, (value >> 4) & 0xf, value & 0xf);
            Some(gpui::rgb(
                ((r * 0x11) << 16) | ((g * 0x11) << 8) | (b * 0x11),
            ))
        }
        8 => Some(gpui::rgba(value)),
        _ => None,
    }
}

// ---- tools & element creation ----------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tool {
    Hand,
    Select,
    Rectangle,
    Diamond,
    Ellipse,
    Arrow,
    Line,
    Freedraw,
    Text,
    Frame,
    Eraser,
}

impl Tool {
    /// Reference order (Excalidraw's toolbar): hand, select,
    /// rectangle, diamond, ellipse, arrow, line, free-draw, text,
    /// frame, eraser — image insert sits between text and frame in
    /// the pill and is an action, not a tool.
    pub(crate) const ALL: [(Self, &'static str, &'static str); 11] = [
        (Self::Hand, "Hand (pan)", "H"),
        (Self::Select, "Select", "V"),
        (Self::Rectangle, "Rectangle", "R"),
        (Self::Diamond, "Diamond", "D"),
        (Self::Ellipse, "Ellipse", "O"),
        (Self::Arrow, "Arrow", "A"),
        (Self::Line, "Line", "L"),
        (Self::Freedraw, "Free-draw", "P"),
        (Self::Text, "Text", "T"),
        (Self::Frame, "Frame", "N"),
        (Self::Eraser, "Eraser", "E"),
    ];

    /// Excalidraw's number-key tool bindings (and V for select).
    pub(crate) fn from_key(key: &str) -> Option<Self> {
        Some(match key {
            "h" => Self::Hand,
            "1" | "v" => Self::Select,
            "2" | "r" => Self::Rectangle,
            "3" | "d" => Self::Diamond,
            "4" | "o" => Self::Ellipse,
            "5" | "a" => Self::Arrow,
            "6" | "l" => Self::Line,
            "7" | "p" => Self::Freedraw,
            "8" | "t" => Self::Text,
            "9" | "n" => Self::Frame,
            "0" | "e" => Self::Eraser,
            _ => return None,
        })
    }

    fn element_kind(self) -> Option<&'static str> {
        Some(match self {
            Self::Rectangle => "rectangle",
            Self::Ellipse => "ellipse",
            Self::Diamond => "diamond",
            Self::Line => "line",
            Self::Arrow => "arrow",
            Self::Text => "text",
            Self::Freedraw => "freedraw",
            Self::Frame => "frame",
            Self::Hand | Self::Select | Self::Eraser => return None,
        })
    }
}

/// A fresh element id: Excalidraw ids are opaque strings; time +
/// counter keeps ours unique across sessions without a uuid crate.
pub(crate) fn mint_id(counter: u64) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("mv{nanos:x}{counter:x}")
}

/// The fractional-index key after the scene's current last element.
/// Excalidraw orders by this string; `a<n>` keys sort correctly for
/// the counts a hand-drawn scene reaches, and Excalidraw repairs
/// ordering on load if a foreign key ever interleaves.
fn next_index(scene: &Value) -> String {
    let count = scene
        .get("elements")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    format!("a{}", count + 1)
}

/// A new element of `tool`'s kind spanning `start`..`end` (scene
/// units), with the full field set Excalidraw writes, so the file
/// opens there without repair. `points` overrides the two-point
/// default for freedraw strokes.
pub(crate) fn make_element(
    scene: &Value,
    tool: Tool,
    id: String,
    start: (f32, f32),
    end: (f32, f32),
    points: Option<&[(f32, f32)]>,
    counter: u64,
) -> Option<Value> {
    let kind = tool.element_kind()?;
    let mut element = json!({
        "id": id,
        "type": kind,
        "x": start.0,
        "y": start.1,
        "width": (end.0 - start.0).abs(),
        "height": (end.1 - start.1).abs(),
        "angle": 0,
        "strokeColor": "#1e1e1e",
        "backgroundColor": "transparent",
        "fillStyle": "solid",
        "strokeWidth": 2,
        "strokeStyle": "solid",
        "roughness": 1,
        "opacity": 100,
        "groupIds": [],
        "frameId": null,
        "index": next_index(scene),
        "roundness": { "type": 3 },
        "seed": (counter.wrapping_mul(2_654_435_761) % 2_000_000_000) as i64,
        "version": 1,
        "versionNonce": (counter.wrapping_mul(97_531) % 2_000_000_000) as i64,
        "isDeleted": false,
        "boundElements": null,
        "updated": 1,
        "link": null,
        "locked": false,
    });
    let object = element.as_object_mut()?;
    match kind {
        "rectangle" | "ellipse" | "diamond" | "frame" => {
            if kind == "frame" {
                object.insert("name".into(), Value::Null);
            }
            object.insert("x".into(), json!(start.0.min(end.0)));
            object.insert("y".into(), json!(start.1.min(end.1)));
        }
        "line" | "arrow" => {
            let pts = points
                .map(|pts| pts.to_vec())
                .unwrap_or_else(|| vec![start, end]);
            set_points(object, &pts);
            object.insert("startBinding".into(), Value::Null);
            object.insert("endBinding".into(), Value::Null);
            object.insert("startArrowhead".into(), Value::Null);
            object.insert(
                "endArrowhead".into(),
                if kind == "arrow" {
                    json!("arrow")
                } else {
                    Value::Null
                },
            );
            object.insert("elbowed".into(), json!(false));
        }
        "freedraw" => {
            let pts = points
                .map(|pts| pts.to_vec())
                .unwrap_or_else(|| vec![start, end]);
            set_points(object, &pts);
            object.insert("pressures".into(), json!([]));
            object.insert("simulatePressure".into(), json!(true));
            object.insert("lastCommittedPoint".into(), Value::Null);
        }
        "text" => {
            object.insert("x".into(), json!(start.0));
            object.insert("y".into(), json!(start.1));
            object.insert("width".into(), json!(120.0));
            object.insert("height".into(), json!(25.0));
            object.insert("text".into(), json!("Text"));
            object.insert("fontSize".into(), json!(20));
            object.insert("fontFamily".into(), json!(5));
            object.insert("textAlign".into(), json!("left"));
            object.insert("verticalAlign".into(), json!("top"));
            object.insert("containerId".into(), Value::Null);
            object.insert("originalText".into(), json!("Text"));
            object.insert("lineHeight".into(), json!(1.25));
            object.insert("autoResize".into(), json!(true));
        }
        _ => {}
    }
    Some(element)
}

/// Store `points` (scene units) the Excalidraw way: x/y at the first
/// point, points relative to it, width/height the extent. (Real
/// Excalidraw normalises so the extent box's corner is x/y and points
/// may go negative; readers, ours and theirs, handle both, and this
/// keeps a stroke's origin where the pen went down.)
fn set_points(object: &mut Map<String, Value>, points: &[(f32, f32)]) {
    let Some(&(x0, y0)) = points.first() else {
        return;
    };
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (x0, y0, x0, y0);
    for &(x, y) in points {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }
    object.insert("x".into(), json!(x0));
    object.insert("y".into(), json!(y0));
    object.insert("width".into(), json!(max_x - min_x));
    object.insert("height".into(), json!(max_y - min_y));
    object.insert(
        "points".into(),
        Value::Array(
            points
                .iter()
                .map(|&(x, y)| json!([x - x0, y - y0]))
                .collect(),
        ),
    );
}

/// Move an element by a scene-unit delta, bumping its version the
/// way Excalidraw does on every edit.
pub(crate) fn move_element(element: &mut Value, dx: f32, dy: f32) {
    if let Some(object) = element.as_object_mut() {
        let x = object.get("x").and_then(Value::as_f64).unwrap_or(0.0);
        let y = object.get("y").and_then(Value::as_f64).unwrap_or(0.0);
        object.insert("x".into(), json!(x + f64::from(dx)));
        object.insert("y".into(), json!(y + f64::from(dy)));
        bump_version(object);
    }
}

pub(crate) fn bump_version(object: &mut Map<String, Value>) {
    let version = object.get("version").and_then(Value::as_i64).unwrap_or(1);
    object.insert("version".into(), json!(version + 1));
}

// ---- export & preview (excalidraw-render) ----------------------------------

/// Export the scene as SVG bytes via excalidraw-render.
pub(crate) fn export_svg(scene_json: &str) -> Result<Vec<u8>, String> {
    render_export(scene_json, excalidraw_render::OutputFormat::Svg)
}

/// Export the scene as PNG bytes (2×) via excalidraw-render.
pub(crate) fn export_png(scene_json: &str) -> Result<Vec<u8>, String> {
    render_export(scene_json, excalidraw_render::OutputFormat::Png)
}

fn render_export(
    scene_json: &str,
    format: excalidraw_render::OutputFormat,
) -> Result<Vec<u8>, String> {
    let scene = excalidraw_render::SceneDocument::parse(scene_json.as_bytes())
        .map_err(|error| format!("scene does not parse for export: {error}"))?;
    let request = excalidraw_render::RenderRequest::builder(format)
        .sizing(excalidraw_render::Sizing::Scale(2.0))
        .build()
        .map_err(|error| format!("export request refused: {error}"))?;
    let outcome = excalidraw_render::Renderer::new()
        .render(&scene, &request)
        .map_err(|error| format!("export failed: {error}"))?;
    Ok(outcome.artifact().bytes().to_vec())
}

thread_local! {
    /// Embed previews by source hash: painting happens every frame,
    /// rendering a scene does not have to. Byte-budgeted (Wave 16):
    /// previews rasterise up to 1200px wide (~4 MiB each), so the
    /// old 32-entry cap retained far more than intended.
    static PREVIEWS: RefCell<crate::byte_cache::ByteCache<u64, Option<(Arc<gpui::RenderImage>, (f32, f32))>>> =
        RefCell::new(crate::byte_cache::ByteCache::new(16 * 1024 * 1024));
}

/// A drawing file's rendered preview for embeds: the exporter's SVG,
/// rasterised with resvg (already in the tree for mermaid), cached by
/// content hash. `None` when the file is not a readable drawing.
pub(crate) fn preview(file_text: &str) -> Option<(Arc<gpui::RenderImage>, (f32, f32))> {
    let mut hasher = DefaultHasher::new();
    file_text.hash(&mut hasher);
    let hash = hasher.finish();
    if let Some(cached) = PREVIEWS.with(|cache| cache.borrow_mut().get(&hash)) {
        return cached;
    }
    let rendered = render_preview(file_text);
    let bytes = rendered.as_ref().map_or(64, |(image, _)| {
        crate::byte_cache::render_image_bytes(image)
    });
    PREVIEWS.with(|cache| cache.borrow_mut().insert(hash, rendered.clone(), bytes));
    rendered
}

fn render_preview(file_text: &str) -> Option<(Arc<gpui::RenderImage>, (f32, f32))> {
    let drawing = parse_drawing(file_text).ok()?;
    if drawing.elements().iter().all(el_deleted) {
        return None;
    }
    let svg = export_svg(&drawing.scene_json()).ok()?;
    let tree =
        usvg::Tree::from_data(&svg, &usvg::Options::default(), &usvg::Resolvers::default()).ok()?;
    let size = tree.size();
    let scale = (1200.0 / size.width().max(1.0)).clamp(0.25, 2.0);
    let int_size = size.to_int_size().scale_by(scale)?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(int_size.width(), int_size.height())?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let mut pixels = pixmap.take();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        gpui::swap_rgba_pa_to_bgra(pixel);
    }
    let buffer = image::RgbaImage::from_raw(int_size.width(), int_size.height(), pixels)?;
    let natural = (size.width(), size.height());
    Some((
        Arc::new(gpui::RenderImage::new([image::Frame::new(buffer)])),
        natural,
    ))
}

// ---- the pane ---------------------------------------------------------------

/// What the pointer is doing right now.
#[derive(Clone, Debug)]
pub(crate) enum Drag {
    /// Panning the camera (middle button, or select-drag on empty
    /// space with space held — here: empty-space drag pans too when
    /// nothing was hit, Excalidraw's hand-tool behaviour).
    Pan { last: (f32, f32) },
    /// Moving the selected element.
    Move { id: String, last: (f32, f32) },
    /// Drawing a new element; `points` accumulates freedraw strokes.
    Draw {
        start: (f32, f32),
        current: (f32, f32),
        points: Vec<(f32, f32)>,
    },
    /// Erasing: elements under the pointer are deleted as it moves.
    Erase,
}

/// One open drawing: the file, the scene, and the editor state. The
/// save bookkeeping mirrors `CanvasPane` — dirty is "no longer
/// serializes to what was saved", so undo-to-saved is clean for free.
pub(crate) struct DrawingPane {
    pub(crate) path: PathBuf,
    pub(crate) name: String,
    pub(crate) drawing: Drawing,
    pub(crate) dirty: bool,
    pub(crate) saved_text: String,
    pub(crate) disk_hash: Option<u64>,
    pub(crate) close_guard_armed: bool,
    pub(crate) generation: u64,
    pub(crate) tool: Tool,
    pub(crate) selected: Option<String>,
    /// Camera: (pan x, pan y, zoom) — scene units at the pane's
    /// top-left. A cell because the first fit happens in the paint
    /// closure, the first place the pane's real size is known.
    pub(crate) camera: Rc<Cell<(f32, f32, f32)>>,
    /// Whether the initial fit-to-scene has happened.
    pub(crate) fitted: Rc<Cell<bool>>,
    pub(crate) drag: Option<Drag>,
    /// The pane's box as last laid out (for fit + pointer maths).
    pub(crate) bounds: Rc<Cell<Option<Bounds<gpui::Pixels>>>>,
    pub(crate) focus: FocusHandle,
    /// Inline text editing: the element id being edited; the field's
    /// contents live-sync into the element.
    pub(crate) editing_text: Option<String>,
    pub(crate) text_field: gpui::Entity<TextField>,
    /// Undo/redo stacks of serialized scenes (bounded).
    pub(crate) undo: Vec<String>,
    pub(crate) redo: Vec<String>,
    pub(crate) counter: u64,
    /// Tool lock: keep the drawing tool active after each element
    /// (Excalidraw's padlock); unlocked reverts to Select.
    pub(crate) locked: bool,
    /// The overflow (⋮ / hamburger) action panel is showing.
    pub(crate) menu_open: bool,
    /// Space held: drag pans whatever the tool (reference hint).
    pub(crate) space_pan: bool,
}

impl DrawingPane {
    pub(crate) fn current_text(&self) -> String {
        self.drawing.serialize()
    }

    /// Screen (window) point -> scene units.
    pub(crate) fn to_scene(&self, position: gpui::Point<gpui::Pixels>) -> (f32, f32) {
        let origin = self.bounds.get().map_or((0.0, 0.0), |b| {
            (f32::from(b.origin.x), f32::from(b.origin.y))
        });
        let (pan_x, pan_y, zoom) = self.camera.get();
        (
            pan_x + (f32::from(position.x) - origin.0) / zoom,
            pan_y + (f32::from(position.y) - origin.1) / zoom,
        )
    }

    /// Fit the whole scene in the pane (or centre the origin when
    /// empty). Without a laid-out size yet, arm the paint-time fit.
    pub(crate) fn fit(&mut self) {
        match self.bounds.get() {
            Some(bounds) => {
                let camera = fit_camera(
                    &self.drawing.scene,
                    f32::from(bounds.size.width),
                    f32::from(bounds.size.height),
                );
                self.camera.set(camera);
                self.fitted.set(true);
            }
            None => self.fitted.set(false),
        }
    }

    /// Snapshot the scene for undo before a mutation.
    pub(crate) fn push_undo(&mut self) {
        self.undo.push(self.drawing.scene_json());
        if self.undo.len() > 100 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub(crate) fn undo(&mut self) -> bool {
        let Some(previous) = self.undo.pop() else {
            return false;
        };
        self.redo.push(self.drawing.scene_json());
        if let Ok(scene) = serde_json::from_str(&previous) {
            self.drawing.scene = scene;
        }
        self.selected = None;
        true
    }

    pub(crate) fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        self.undo.push(self.drawing.scene_json());
        if let Ok(scene) = serde_json::from_str(&next) {
            self.drawing.scene = scene;
        }
        self.selected = None;
        true
    }
}

/// Paint the pane the way the reference does (Obsidian Excalidraw
/// tab): the canvas fills the pane in the scene's own background —
/// independent of the app theme, light canvas in a dark shell — with
/// floating pills over it: tools top-centre (lock, hand, select V,
/// rectangle R, diamond D, ellipse O, arrow A, line L, free-draw P,
/// text T, image, frame N, eraser E, overflow), a vertical pill on
/// the right edge, and undo/redo + zoom bottom-left. No header or
/// footer bars; the tab strip already names the file.
pub(crate) fn render(
    app: &NotesApp,
    theme: &Theme,
    window: &mut Window,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let Some(pane) = app.drawing_pane() else {
        return div().into_any_element();
    };
    let _ = window;
    // Pills are light plates over the canvas in the reference,
    // whatever the shell theme; keep them that way.
    let plate = gpui::rgb(0xf8f8f8);
    let ink = gpui::rgb(0x1e1e1e);
    let muted = gpui::rgb(0x757575);
    let active_plate = gpui::rgb(0xb9c8c0);
    let border = gpui::rgb(0xe2e2e2);

    let tool_button =
        |id: &'static str, icon: &'static [u8], letter: &'static str, active: bool, tip: String| {
            div()
                .id(id)
                .relative()
                .w(px(theme::layout::WIDTH_40))
                .h(px(theme::layout::HEIGHT_40))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(theme::corner::radius(9.0)))
                .cursor_pointer()
                .text_color(ink)
                .when(active, |el| el.bg(active_plate))
                .hover(move |s| s.bg(gpui::rgb(0xececec)))
                .tooltip(move |window: &mut Window, cx| Tooltip::text(tip.clone(), window, cx))
                .child(
                    ui::icons::icon(icon)
                        .size(crate::ui_tokens::icon_19())
                        .text_color(ink),
                )
                .when(!letter.is_empty(), |el| {
                    el.child(
                        div()
                            .absolute()
                            .right(px(theme::layout::space_4()))
                            .bottom(px(theme::layout::space_2()))
                            .text_size(crate::ui_tokens::TEXT_MICRO)
                            .text_color(muted)
                            .child(letter),
                    )
                })
        };
    let divider = || {
        div()
            .w(px(theme::layout::WIDTH_1))
            .h(px(theme::layout::HEIGHT_26))
            .mx(px(theme::layout::space_4()))
            .bg(border)
    };

    let mut pill = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(theme::layout::space_2()))
        .p(px(theme::layout::space_6()))
        .rounded(px(theme::corner::radius(13.0)))
        .border_1()
        .border_color(border)
        .bg(plate)
        .shadow(theme::hig::Elevation::Card.shadows())
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            tool_button(
                "drawing-lock",
                glyph::Lock,
                "",
                pane.locked,
                "Lock tool (keep drawing with it)".into(),
            )
            .on_click(cx.listener(|this, _, _, cx| this.drawing_toggle_lock(cx))),
        )
        .child(divider());
    for (tool, label, letter) in Tool::ALL {
        let (id, icon): (&'static str, &'static [u8]) = match tool {
            Tool::Hand => ("drawing-tool-hand", glyph::Hand),
            Tool::Select => ("drawing-tool-select", glyph::MousePointer2),
            Tool::Rectangle => ("drawing-tool-rectangle", glyph::Square),
            Tool::Diamond => ("drawing-tool-diamond", glyph::Diamond),
            Tool::Ellipse => ("drawing-tool-ellipse", glyph::Circle),
            Tool::Arrow => ("drawing-tool-arrow", glyph::ArrowRight),
            Tool::Line => ("drawing-tool-line", glyph::Minus),
            Tool::Freedraw => ("drawing-tool-freedraw", glyph::Pencil),
            Tool::Text => ("drawing-tool-text", glyph::Type),
            Tool::Frame => ("drawing-tool-frame", glyph::Frame),
            Tool::Eraser => ("drawing-tool-eraser", glyph::Eraser),
        };
        // Image insert sits between text and frame in the reference.
        if tool == Tool::Frame {
            pill = pill.child(
                tool_button(
                    "drawing-insert-image",
                    glyph::Image,
                    "",
                    false,
                    "Insert image".into(),
                )
                .on_click(cx.listener(|this, _, _, cx| this.drawing_insert_image(cx))),
            );
        }
        pill = pill.child(
            tool_button(
                id,
                icon,
                letter,
                pane.tool == tool,
                format!("{label} ({letter})"),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.drawing_set_tool(tool, cx))),
        );
    }
    let pill = pill.child(divider()).child(
        tool_button(
            "drawing-overflow",
            glyph::EllipsisVertical,
            "",
            pane.menu_open,
            "More actions".into(),
        )
        .on_click(cx.listener(|this, _, _, cx| this.drawing_toggle_menu(cx))),
    );

    // Right-edge vertical pill: menu, new drawing, fullscreen, sidebar.
    let right_pill = div()
        .absolute()
        .right(px(theme::layout::space_10()))
        .top(px(theme::layout::space_180()))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(theme::layout::space_2()))
        .p(px(theme::layout::space_5()))
        .rounded(px(theme::corner::radius(13.0)))
        .border_1()
        .border_color(border)
        .bg(plate)
        .shadow(theme::hig::Elevation::Card.shadows())
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            tool_button(
                "drawing-menu",
                glyph::Gem,
                "",
                pane.menu_open,
                "Drawing menu".into(),
            )
            .on_click(cx.listener(|this, _, _, cx| this.drawing_toggle_menu(cx))),
        )
        .child(
            tool_button(
                "drawing-new",
                glyph::FilePlus,
                "",
                false,
                "New drawing".into(),
            )
            .on_click(cx.listener(|this, _, _, cx| this.create_drawing(cx))),
        )
        .child(
            tool_button(
                "drawing-fullscreen",
                glyph::Maximize,
                "",
                false,
                "Toggle sidebars (fullscreen canvas)".into(),
            )
            .on_click(cx.listener(|this, _, _, cx| this.drawing_toggle_fullscreen(cx))),
        )
        .child(
            tool_button(
                "drawing-sidebar",
                glyph::PanelRight,
                "",
                false,
                "Toggle right sidebar".into(),
            )
            .on_click(cx.listener(|this, _, _, cx| this.drawing_toggle_sidebar(cx))),
        );

    // Bottom-left: hamburger + undo/redo, then zoom% + fit.
    let zoom_label = format!("{}%", (pane.camera.get().2 * 100.0).round() as i32);
    let bottom_left = div()
        .absolute()
        .left(px(theme::layout::space_12()))
        .bottom(px(theme::layout::space_12()))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(theme::layout::space_8()))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(theme::layout::space_2()))
                .p(px(theme::layout::space_5()))
                .rounded(px(theme::corner::radius(13.0)))
                .border_1()
                .border_color(border)
                .bg(plate)
                .shadow(theme::hig::Elevation::Card.shadows())
                .child(
                    tool_button(
                        "drawing-hamburger",
                        glyph::Menu,
                        "",
                        pane.menu_open,
                        "Drawing menu".into(),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.drawing_toggle_menu(cx))),
                )
                .child(
                    tool_button(
                        "drawing-undo",
                        glyph::Undo2,
                        "",
                        false,
                        "Undo (Ctrl+Z)".into(),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.drawing_undo(cx))),
                )
                .child(
                    tool_button(
                        "drawing-redo",
                        glyph::Redo2,
                        "",
                        false,
                        "Redo (Ctrl+Shift+Z)".into(),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.drawing_redo(cx))),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(theme::layout::space_2()))
                .p(px(theme::layout::space_5()))
                .rounded(px(theme::corner::radius(13.0)))
                .border_1()
                .border_color(border)
                .bg(plate)
                .shadow(theme::hig::Elevation::Card.shadows())
                .child(
                    div()
                        .id("drawing-zoom")
                        .px(px(theme::layout::space_12()))
                        .h(px(theme::layout::HEIGHT_40))
                        .flex()
                        .items_center()
                        .rounded(px(theme::corner::radius(9.0)))
                        .cursor_pointer()
                        .text_size(crate::ui_tokens::TEXT_HEADLINE)
                        .text_color(ink)
                        .hover(move |s| s.bg(gpui::rgb(0xececec)))
                        .tooltip(|window: &mut Window, cx| {
                            Tooltip::text("Zoom — click to fit", window, cx)
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.drawing_fit(cx)))
                        .child(zoom_label),
                )
                .child(
                    tool_button("drawing-fit", glyph::Map, "", false, "Fit to view".into())
                        .on_click(cx.listener(|this, _, _, cx| this.drawing_fit(cx))),
                ),
        );

    // Overflow action panel (save/export/markdown/delete/close),
    // under the top pill.
    let menu = pane.menu_open.then(|| {
        let item = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .px(px(theme::layout::space_14()))
                .py(px(theme::layout::space_8()))
                .rounded(px(theme::corner::radius(8.0)))
                .cursor_pointer()
                .text_size(crate::ui_tokens::TEXT_BODY)
                .text_color(ink)
                .hover(move |s| s.bg(gpui::rgb(0xececec)))
                .child(label)
        };
        div()
            .absolute()
            .top(px(theme::layout::space_76()))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(px(theme::layout::WIDTH_240))
                    .p(px(theme::layout::space_6()))
                    .rounded(px(theme::corner::radius(13.0)))
                    .border_1()
                    .border_color(border)
                    .bg(plate)
                    .shadow(theme::hig::Elevation::Card.shadows())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .px(px(theme::layout::space_14()))
                            .py(px(theme::layout::space_6()))
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .text_color(muted)
                            .child(if pane.dirty {
                                format!("{} • unsaved", pane.name)
                            } else {
                                pane.name.clone()
                            }),
                    )
                    .child(item("drawing-menu-save", "Save").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.drawing_save_now(cx);
                            this.drawing_toggle_menu(cx);
                        },
                    )))
                    .child(
                        item("drawing-menu-svg", "Export as SVG").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.drawing_export(false, cx);
                                this.drawing_toggle_menu(cx);
                            },
                        )),
                    )
                    .child(
                        item("drawing-menu-png", "Export as PNG").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.drawing_export(true, cx);
                                this.drawing_toggle_menu(cx);
                            },
                        )),
                    )
                    .child(
                        item("drawing-menu-markdown", "Open as markdown")
                            .on_click(cx.listener(|this, _, _, cx| this.drawing_open_markdown(cx))),
                    )
                    .child(
                        item("drawing-menu-delete", "Delete selected").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.drawing_delete_selected(cx);
                                this.drawing_toggle_menu(cx);
                            },
                        )),
                    )
                    .child(
                        item("drawing-menu-close", "Close drawing").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.drawing_close(cx);
                            },
                        )),
                    ),
            )
            .into_any_element()
    });

    // Pan hint, as the reference shows on a fresh canvas.
    let hint = pane
        .drawing
        .elements()
        .iter()
        .all(el_deleted)
        .then(|| {
            div()
                .absolute()
                .top(px(theme::layout::space_92()))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .text_size(crate::ui_tokens::TEXT_HEADLINE)
                        .text_color(gpui::rgb(0x333333))
                        .child(
                            "To move canvas, hold Scroll wheel or Space while dragging, or use the hand tool",
                        ),
                )
                .into_any_element()
        });

    let board = paint_board(pane, theme);
    let editing = pane.editing_text.clone();
    let text_field = pane.text_field.clone();
    let focus = pane.focus.clone();
    let mut body = div()
        .id("drawing-body")
        .relative()
        .flex_1()
        .w_full()
        .h_full()
        .min_h_0()
        .overflow_hidden()
        .track_focus(&focus)
        .cursor(match pane.tool {
            Tool::Select => gpui::CursorStyle::Arrow,
            Tool::Hand => gpui::CursorStyle::OpenHand,
            Tool::Eraser => gpui::CursorStyle::PointingHand,
            Tool::Rectangle
            | Tool::Diamond
            | Tool::Ellipse
            | Tool::Arrow
            | Tool::Line
            | Tool::Freedraw
            | Tool::Text
            | Tool::Frame => gpui::CursorStyle::Crosshair,
        })
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                this.drawing_mouse_down(event, window, cx);
            }),
        )
        .on_mouse_down(
            MouseButton::Middle,
            cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                this.drawing_mouse_down(event, window, cx);
            }),
        )
        .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
            this.drawing_mouse_move(event, cx);
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, event: &gpui::MouseUpEvent, _, cx| {
                this.drawing_mouse_up(event, cx);
            }),
        )
        .on_mouse_up(
            MouseButton::Middle,
            cx.listener(|this, event: &gpui::MouseUpEvent, _, cx| {
                this.drawing_mouse_up(event, cx);
            }),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|this, event: &gpui::MouseUpEvent, _, cx| {
                this.drawing_mouse_up(event, cx);
            }),
        )
        .on_scroll(cx.listener(|this, event: &gpui::ScrollEvent, _, cx| {
            this.drawing_scroll(event, cx);
        }))
        .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
            this.drawing_key_down(event, window, cx);
        }))
        .on_key_up(cx.listener(|this, event: &gpui::KeyUpEvent, _, cx| {
            this.drawing_key_up(event, cx);
        }))
        .child(board)
        .child(
            div()
                .absolute()
                .top(px(theme::layout::space_12()))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(pill),
        )
        .children(hint)
        .child(right_pill)
        .child(bottom_left)
        .children(menu);
    if editing.is_some() {
        body = body.child(
            div()
                .absolute()
                .left(px(theme::layout::space_12()))
                .top(px(theme::layout::space_76()))
                .w(px(theme::layout::WIDTH_340))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(theme::layout::space_6()))
                .p(px(theme::layout::space_8()))
                .rounded(px(theme::corner::radius(13.0)))
                .border_1()
                .border_color(border)
                .bg(plate)
                .shadow(theme::hig::Elevation::Card.shadows())
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(div().flex_1().child(text_field))
                .child(
                    div()
                        .id("drawing-text-done")
                        .px(px(theme::layout::space_12()))
                        .py(px(theme::layout::space_6()))
                        .rounded(px(theme::corner::radius(8.0)))
                        .cursor_pointer()
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .bg(active_plate)
                        .text_color(ink)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.drawing_finish_text(window, cx)),
                        )
                        .child("Done"),
                ),
        );
    }
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .h_full()
        .child(body)
        .into_any_element()
}

/// One element prepared for painting (owned, so the paint closure
/// holds no borrow of the pane).
struct PaintEl {
    kind: String,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    angle: f32,
    stroke: gpui::Hsla,
    fill: Option<gpui::Hsla>,
    stroke_width: f32,
    dashed: bool,
    points: Vec<(f32, f32)>,
    text: Option<String>,
    font_size: f32,
    end_arrow: bool,
    start_arrow: bool,
    selected: bool,
}

/// The camera that fits `scene` in a `view_w`×`view_h` pane.
fn fit_camera(scene: &Value, view_w: f32, view_h: f32) -> (f32, f32, f32) {
    let (view_w, view_h) = (view_w.max(1.0), view_h.max(1.0));
    match scene_bounds(scene) {
        Some((x0, y0, x1, y1)) => {
            let (w, h) = ((x1 - x0).max(1.0), (y1 - y0).max(1.0));
            let zoom = (view_w / (w + 80.0))
                .min(view_h / (h + 80.0))
                .clamp(0.05, 2.0);
            (
                x0 - (view_w / zoom - w) / 2.0,
                y0 - (view_h / zoom - h) / 2.0,
                zoom,
            )
        }
        None => (-view_w / 2.0, -view_h / 2.0, 1.0),
    }
}

fn paint_board(pane: &DrawingPane, theme: &Theme) -> AnyElement {
    let camera = pane.camera.clone();
    let fitted = pane.fitted.clone();
    let scene_for_fit = pane.drawing.scene.clone();
    let bounds_cell = pane.bounds.clone();
    let background = pane
        .drawing
        .scene
        .get("appState")
        .and_then(|state| state.get("viewBackgroundColor"))
        .and_then(Value::as_str)
        .and_then(parse_color)
        .map(gpui::Hsla::from)
        .unwrap_or(theme.content_bg());
    let mut elements: Vec<PaintEl> = pane
        .drawing
        .elements()
        .iter()
        .filter(|el| !el_deleted(el))
        .map(|el| {
            let (x, y, w, h) = el_box(el);
            let opacity = el_f32(el, "opacity", 100.0) / 100.0;
            let stroke = el_str(el, "strokeColor")
                .and_then(parse_color)
                .map(gpui::Hsla::from)
                .unwrap_or(theme.text)
                .opacity(opacity);
            let fill = el_str(el, "backgroundColor")
                .filter(|color| *color != "transparent")
                .and_then(parse_color)
                .map(|color| gpui::Hsla::from(color).opacity(opacity));
            PaintEl {
                kind: el_kind(el).to_string(),
                x,
                y,
                w,
                h,
                angle: el_f32(el, "angle", 0.0),
                stroke,
                fill,
                stroke_width: el_f32(el, "strokeWidth", 2.0),
                dashed: el_str(el, "strokeStyle") == Some("dashed"),
                points: el_points(el),
                text: el_str(el, "text").map(str::to_string),
                font_size: el_f32(el, "fontSize", 20.0),
                end_arrow: el_str(el, "endArrowhead").is_some(),
                start_arrow: el_str(el, "startArrowhead").is_some(),
                selected: pane.selected.as_deref() == el_str(el, "id"),
            }
        })
        .collect();
    // The in-progress stroke/shape, painted as a preview element.
    if let Some(Drag::Draw {
        start,
        current,
        points,
    }) = &pane.drag
    {
        let kind = pane.tool.element_kind().unwrap_or("rectangle");
        let preview_points = if points.len() > 1 {
            points.clone()
        } else {
            vec![*start, *current]
        };
        elements.push(PaintEl {
            kind: kind.to_string(),
            x: start.0.min(current.0),
            y: start.1.min(current.1),
            w: (current.0 - start.0).abs(),
            h: (current.1 - start.1).abs(),
            angle: 0.0,
            stroke: theme.accent,
            fill: None,
            stroke_width: 2.0,
            dashed: false,
            points: preview_points,
            text: None,
            font_size: 20.0,
            end_arrow: kind == "arrow",
            start_arrow: false,
            selected: false,
        });
    }
    let accent = theme.accent;
    let paint_camera = camera.clone();
    gpui::canvas(
        move |bounds, _, _| {
            bounds_cell.set(Some(bounds));
            if !fitted.get() {
                // First real size: fit the scene (opening a drawing
                // shows the whole drawing, like Excalidraw).
                camera.set(fit_camera(
                    &scene_for_fit,
                    f32::from(bounds.size.width),
                    f32::from(bounds.size.height),
                ));
                fitted.set(true);
            }
        },
        move |bounds, _, window, cx| {
            let (pan_x, pan_y, zoom) = paint_camera.get();
            let pan = (pan_x, pan_y);
            let origin = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
            window.paint_quad(gpui::quad(
                bounds,
                px(theme::layout::LENGTH_0),
                background,
                px(theme::layout::LENGTH_0),
                gpui::transparent_black(),
                gpui::BorderStyle::default(),
            ));
            let to_screen = |point: (f32, f32)| {
                (
                    origin.0 + (point.0 - pan.0) * zoom,
                    origin.1 + (point.1 - pan.1) * zoom,
                )
            };
            for el in &elements {
                paint_element(el, &to_screen, zoom, accent, window, cx);
            }
        },
    )
    .absolute()
    .inset_0()
    .size_full()
    .into_any_element()
}

fn paint_element(
    el: &PaintEl,
    to_screen: &dyn Fn((f32, f32)) -> (f32, f32),
    zoom: f32,
    accent: gpui::Hsla,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    // Rotation about the element centre, applied to every point.
    let centre = (el.x + el.w / 2.0, el.y + el.h / 2.0);
    let rotate = |point: (f32, f32)| {
        if el.angle == 0.0 {
            return point;
        }
        let (sin, cos) = el.angle.sin_cos();
        let (dx, dy) = (point.0 - centre.0, point.1 - centre.1);
        (
            centre.0 + dx * cos - dy * sin,
            centre.1 + dx * sin + dy * cos,
        )
    };
    let screen = |point: (f32, f32)| to_screen(rotate(point));
    let width = (el.stroke_width * zoom).max(1.0);
    let stroke_path = |points: &[(f32, f32)], close: bool, window: &mut Window| {
        if points.len() < 2 {
            return;
        }
        let mut path = gpui::PathBuilder::stroke(px(width));
        let first = screen(points[0]);
        path.move_to(gpui::point(px(first.0), px(first.1)));
        for point in &points[1..] {
            let at = screen(*point);
            path.line_to(gpui::point(px(at.0), px(at.1)));
        }
        if close {
            path.close();
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, el.stroke);
        }
    };
    let fill_path = |points: &[(f32, f32)], window: &mut Window| {
        let Some(fill) = el.fill else { return };
        if points.len() < 3 {
            return;
        }
        let mut path = gpui::PathBuilder::fill();
        let first = screen(points[0]);
        path.move_to(gpui::point(px(first.0), px(first.1)));
        for point in &points[1..] {
            let at = screen(*point);
            path.line_to(gpui::point(px(at.0), px(at.1)));
        }
        path.close();
        if let Ok(path) = path.build() {
            window.paint_path(path, fill);
        }
    };
    let corners = [
        (el.x, el.y),
        (el.x + el.w, el.y),
        (el.x + el.w, el.y + el.h),
        (el.x, el.y + el.h),
    ];
    match el.kind.as_str() {
        "rectangle" | "frame" | "image" | "embeddable" => {
            fill_path(&corners, window);
            stroke_path(&corners, true, window);
            if el.kind == "image" || el.kind == "embeddable" {
                stroke_path(&[(el.x, el.y), (el.x + el.w, el.y + el.h)], false, window);
                stroke_path(&[(el.x + el.w, el.y), (el.x, el.y + el.h)], false, window);
            }
        }
        "ellipse" => {
            let points: Vec<(f32, f32)> = (0..=48)
                .map(|i| {
                    let t = i as f32 / 48.0 * std::f32::consts::TAU;
                    (
                        centre.0 + el.w / 2.0 * t.cos(),
                        centre.1 + el.h / 2.0 * t.sin(),
                    )
                })
                .collect();
            fill_path(&points, window);
            stroke_path(&points, true, window);
        }
        "diamond" => {
            let points = [
                (centre.0, el.y),
                (el.x + el.w, centre.1),
                (centre.0, el.y + el.h),
                (el.x, centre.1),
            ];
            fill_path(&points, window);
            stroke_path(&points, true, window);
        }
        "line" | "arrow" | "freedraw" => {
            stroke_path(&el.points, false, window);
            if el.end_arrow && el.points.len() >= 2 {
                let tip = el.points[el.points.len() - 1];
                let from = el.points[el.points.len() - 2];
                paint_arrowhead(tip, from, el.stroke, &screen, zoom, window);
            }
            if el.start_arrow && el.points.len() >= 2 {
                paint_arrowhead(el.points[0], el.points[1], el.stroke, &screen, zoom, window);
            }
        }
        "text" => {
            if let Some(text) = &el.text {
                paint_text(el, text, &screen, zoom, window, cx);
            }
        }
        _ => {
            // Unknown kinds still show their box, dashed, so nothing
            // in the scene is invisible while editing.
            stroke_path(&corners, true, window);
        }
    }
    if el.selected {
        let pad = 6.0 / zoom;
        let box_points = [
            (el.x - pad, el.y - pad),
            (el.x + el.w + pad, el.y - pad),
            (el.x + el.w + pad, el.y + el.h + pad),
            (el.x - pad, el.y + el.h + pad),
        ];
        let mut path = gpui::PathBuilder::stroke(px(theme::layout::LENGTH_1_5));
        let first = screen(box_points[0]);
        path.move_to(gpui::point(px(first.0), px(first.1)));
        for point in &box_points[1..] {
            let at = screen(*point);
            path.line_to(gpui::point(px(at.0), px(at.1)));
        }
        path.close();
        if let Ok(path) = path.build() {
            window.paint_path(path, accent);
        }
    }
    let _ = el.dashed;
}

fn paint_arrowhead(
    tip: (f32, f32),
    from: (f32, f32),
    color: gpui::Hsla,
    screen: &dyn Fn((f32, f32)) -> (f32, f32),
    zoom: f32,
    window: &mut Window,
) {
    let angle = (tip.1 - from.1).atan2(tip.0 - from.0);
    let size = 14.0 / zoom.max(0.1);
    for spread in [2.75_f32, -2.75] {
        let wing = (
            tip.0 + size * (angle + spread).cos(),
            tip.1 + size * (angle + spread).sin(),
        );
        let mut path = gpui::PathBuilder::stroke(px(theme::layout::LENGTH_2));
        let a = screen(tip);
        let b = screen(wing);
        path.move_to(gpui::point(px(a.0), px(a.1)));
        path.line_to(gpui::point(px(b.0), px(b.1)));
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    }
}

fn paint_text(
    el: &PaintEl,
    text: &str,
    screen: &dyn Fn((f32, f32)) -> (f32, f32),
    zoom: f32,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    let font = window.text_style().font();
    let size = (el.font_size * zoom).max(6.0);
    let at = screen((el.x, el.y));
    for (line_no, line) in text.lines().enumerate() {
        if line.is_empty() {
            continue;
        }
        let shared: gpui::SharedString = line.to_string().into();
        let run = gpui::TextRun {
            len: shared.len(),
            font: font.clone(),
            color: el.stroke,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        if let Ok(lines) = window
            .text_system()
            .shape_text(shared, px(size), &[run], None, None)
            && let Some(shaped) = lines.first()
        {
            let _ = shaped.paint(
                gpui::point(px(at.0), px(at.1 + line_no as f32 * size * 1.25)),
                px(size * 1.25),
                gpui::TextAlign::Left,
                None,
                window,
                cx,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An Obsidian-Excalidraw-format fixture: frontmatter, text
    /// elements section, JSON fence, unknown fields at every level.
    const OBSIDIAN: &str = "---\n\nexcalidraw-plugin: parsed\ntags: [excalidraw]\n\n---\n==\u{26a0}  Switch to EXCALIDRAW VIEW in the MORE OPTIONS menu of this document. \u{26a0}==\n\n# Excalidraw Data\n\n## Text Elements\nHello ^t1\n\n## Element Links\n\n## Drawing\n```json\n{\n  \"type\": \"excalidraw\",\n  \"version\": 2,\n  \"source\": \"https://excalidraw.com\",\n  \"elements\": [\n    {\"id\":\"r1\",\"type\":\"rectangle\",\"x\":10,\"y\":20,\"width\":160,\"height\":90,\"angle\":0,\"strokeColor\":\"#1e1e1e\",\"backgroundColor\":\"#a5d8ff\",\"fillStyle\":\"solid\",\"strokeWidth\":2,\"strokeStyle\":\"solid\",\"roughness\":1,\"opacity\":100,\"groupIds\":[],\"frameId\":null,\"index\":\"a0\",\"roundness\":{\"type\":3},\"seed\":42,\"version\":3,\"versionNonce\":7,\"isDeleted\":false,\"boundElements\":[{\"id\":\"t1\",\"type\":\"text\"}],\"link\":null,\"locked\":false,\"futureField\":{\"keep\":true}},\n    {\"id\":\"t1\",\"type\":\"text\",\"x\":30,\"y\":50,\"width\":120,\"height\":25,\"angle\":0,\"strokeColor\":\"#1e1e1e\",\"backgroundColor\":\"transparent\",\"fillStyle\":\"solid\",\"strokeWidth\":2,\"strokeStyle\":\"solid\",\"roughness\":1,\"opacity\":100,\"groupIds\":[],\"frameId\":null,\"index\":\"a1\",\"roundness\":null,\"seed\":43,\"version\":1,\"versionNonce\":8,\"isDeleted\":false,\"boundElements\":null,\"link\":null,\"locked\":false,\"text\":\"Hello\",\"fontSize\":20,\"fontFamily\":5,\"textAlign\":\"center\",\"verticalAlign\":\"middle\",\"containerId\":\"r1\",\"originalText\":\"Hello\",\"lineHeight\":1.25},\n    {\"id\":\"a1\",\"type\":\"arrow\",\"x\":170,\"y\":65,\"width\":120,\"height\":0,\"angle\":0,\"strokeColor\":\"#e03131\",\"backgroundColor\":\"transparent\",\"fillStyle\":\"solid\",\"strokeWidth\":2,\"strokeStyle\":\"solid\",\"roughness\":1,\"opacity\":100,\"groupIds\":[],\"frameId\":null,\"index\":\"a2\",\"roundness\":{\"type\":2},\"seed\":44,\"version\":1,\"versionNonce\":9,\"isDeleted\":false,\"boundElements\":null,\"link\":null,\"locked\":false,\"points\":[[0,0],[120,0]],\"startBinding\":null,\"endBinding\":null,\"startArrowhead\":null,\"endArrowhead\":\"arrow\"},\n    {\"id\":\"f1\",\"type\":\"freedraw\",\"x\":10,\"y\":160,\"width\":80,\"height\":40,\"angle\":0,\"strokeColor\":\"#2f9e44\",\"backgroundColor\":\"transparent\",\"fillStyle\":\"solid\",\"strokeWidth\":2,\"strokeStyle\":\"solid\",\"roughness\":1,\"opacity\":100,\"groupIds\":[],\"frameId\":null,\"index\":\"a3\",\"roundness\":null,\"seed\":45,\"version\":1,\"versionNonce\":10,\"isDeleted\":false,\"boundElements\":null,\"link\":null,\"locked\":false,\"points\":[[0,0],[40,40],[80,0]],\"pressures\":[],\"simulatePressure\":true,\"lastCommittedPoint\":null},\n    {\"id\":\"gone\",\"type\":\"ellipse\",\"x\":0,\"y\":0,\"width\":10,\"height\":10,\"isDeleted\":true,\"index\":\"a4\"}\n  ],\n  \"appState\": {\"gridSize\": null, \"viewBackgroundColor\": \"#ffffff\", \"futureState\": 1},\n  \"files\": {},\n  \"futureTop\": true\n}\n```\n%%\n";

    #[test]
    fn obsidian_drawing_round_trips() -> Result<(), String> {
        let drawing = parse_drawing(OBSIDIAN)?;
        assert_eq!(drawing.elements().len(), 5);
        let written = drawing.serialize();
        // Everything outside the fence is byte-identical.
        assert!(
            written.starts_with("---\n\nexcalidraw-plugin: parsed"),
            "{written}"
        );
        assert!(written.contains("## Text Elements\nHello ^t1"), "{written}");
        assert!(written.ends_with("```\n%%\n"), "{written}");
        // Unknown fields survive at every level.
        assert!(written.contains("futureField"), "{written}");
        assert!(written.contains("futureState"), "{written}");
        assert!(written.contains("futureTop"), "{written}");
        // Re-reading the written file is stable.
        let reread = parse_drawing(&written)?;
        assert_eq!(reread.serialize(), written);
        Ok(())
    }

    #[test]
    fn edit_preserves_the_rest_of_the_file() -> Result<(), String> {
        let mut drawing = parse_drawing(OBSIDIAN)?;
        let element = make_element(
            &drawing.scene,
            Tool::Ellipse,
            "new1".into(),
            (300.0, 300.0),
            (420.0, 380.0),
            None,
            1,
        )
        .ok_or("ellipse not made")?;
        drawing.elements_mut().push(element);
        let written = drawing.serialize();
        let reread = parse_drawing(&written)?;
        assert_eq!(reread.elements().len(), 6);
        assert_eq!(el_kind(&reread.elements()[5]), "ellipse");
        assert!(written.contains("futureField"));
        Ok(())
    }

    #[test]
    fn bare_scene_and_empty_and_garbage() -> Result<(), String> {
        let bare =
            parse_drawing(r#"{"type":"excalidraw","elements":[],"appState":{},"files":{}}"#)?;
        assert!(bare.elements().is_empty());
        assert!(bare.serialize().contains("\"elements\""));
        assert!(parse_drawing("")?.elements().is_empty());
        assert!(parse_drawing("# just a note\n").is_err());
        assert!(parse_drawing("```json\n{\"elements\": 42}\n```\n").is_err());
        assert!(parse_drawing("```json\nnot json\n```\n").is_err());
        Ok(())
    }

    #[test]
    fn new_drawing_is_obsidian_shaped() -> Result<(), String> {
        let text = new_drawing_text();
        assert!(text.contains("excalidraw-plugin: parsed"));
        assert!(text.contains("# Excalidraw Data"));
        let drawing = parse_drawing(&text)?;
        assert!(drawing.elements().is_empty());
        assert_eq!(drawing.serialize(), text);
        Ok(())
    }

    #[test]
    fn compressed_drawing_decodes_and_saves_plain() -> Result<(), String> {
        use std::io::Write as _;
        let scene = r#"{"type":"excalidraw","elements":[],"appState":{},"files":{}}"#;
        let mut encoder =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder
            .write_all(scene.as_bytes())
            .map_err(|e| e.to_string())?;
        let deflated = encoder.finish().map_err(|e| e.to_string())?;
        // base64 encode by hand (test-only, tiny input).
        const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut encoded = String::new();
        for chunk in deflated.chunks(3) {
            let mut acc: u32 = 0;
            for (i, byte) in chunk.iter().enumerate() {
                acc |= u32::from(*byte) << (16 - 8 * i);
            }
            for i in 0..4 {
                if i <= chunk.len() {
                    encoded.push(TABLE[((acc >> (18 - 6 * i)) & 63) as usize] as char);
                } else {
                    encoded.push('=');
                }
            }
        }
        let text = format!(
            "---\nexcalidraw-plugin: parsed\n---\n# Excalidraw Data\n## Drawing\n```compressed-json\n{encoded}\n```\n%%\n"
        );
        let drawing = parse_drawing(&text)?;
        assert!(drawing.elements().is_empty());
        let written = drawing.serialize();
        assert!(written.contains("```json\n"), "{written}");
        assert!(!written.contains("compressed-json"), "{written}");
        assert!(parse_drawing(&written).is_ok());
        Ok(())
    }

    #[test]
    fn hit_testing_and_bounds() -> Result<(), String> {
        let drawing = parse_drawing(OBSIDIAN)?;
        let elements = drawing.elements();
        assert!(el_hit(&elements[0], (50.0, 50.0), 2.0));
        assert!(!el_hit(&elements[0], (500.0, 500.0), 2.0));
        // Arrow stroke: on the line hits, far off it misses.
        assert!(el_hit(&elements[2], (230.0, 65.0), 2.0));
        assert!(!el_hit(&elements[2], (230.0, 120.0), 2.0));
        // Deleted elements never hit and stay out of bounds.
        assert!(!el_hit(&elements[4], (5.0, 5.0), 2.0));
        let (x0, y0, x1, y1) = scene_bounds(&drawing.scene).ok_or("no bounds")?;
        assert_eq!((x0, y0), (10.0, 20.0));
        assert!(x1 >= 290.0 && y1 >= 200.0, "{x1} {y1}");
        Ok(())
    }

    #[test]
    fn names_and_paths() {
        assert!(is_drawing_path(Path::new("Sketch.excalidraw.md")));
        assert!(is_drawing_path(Path::new("Sketch.EXCALIDRAW")));
        assert!(!is_drawing_path(Path::new("Sketch.md")));
        assert!(is_drawing_name("Sketch.excalidraw"));
        assert!(is_drawing_name("folder/Sketch.excalidraw.md"));
        assert!(!is_drawing_name("Sketch"));
        assert_eq!(new_drawing_name([] as [&str; 0]), "Drawing.excalidraw.md");
        assert_eq!(
            new_drawing_name(["drawing.excalidraw.md"]),
            "Drawing 1.excalidraw.md"
        );
    }

    #[test]
    fn export_produces_svg_and_png() -> Result<(), String> {
        let drawing = parse_drawing(OBSIDIAN)?;
        let svg = export_svg(&drawing.scene_json())?;
        assert!(
            svg.starts_with(b"<svg"),
            "{}",
            String::from_utf8_lossy(&svg[..64.min(svg.len())])
        );
        let png = export_png(&drawing.scene_json())?;
        assert!(png.starts_with(b"\x89PNG"));
        Ok(())
    }

    #[test]
    fn tool_keys_match_excalidraw() {
        assert_eq!(Tool::from_key("1"), Some(Tool::Select));
        assert_eq!(Tool::from_key("2"), Some(Tool::Rectangle));
        assert_eq!(Tool::from_key("5"), Some(Tool::Arrow));
        assert_eq!(Tool::from_key("7"), Some(Tool::Freedraw));
        assert_eq!(Tool::from_key("8"), Some(Tool::Text));
        assert_eq!(Tool::from_key("0"), Some(Tool::Eraser));
        assert_eq!(Tool::from_key("q"), None);
    }
}
