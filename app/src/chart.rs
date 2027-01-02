//! Chart blocks: a ` ```chart ` fence holding YAML, painted natively.
//!
//! The YAML dialect is the Obsidian Charts plugin's, because that is
//! what vaults in the wild contain:
//!
//! ```yaml
//! type: bar
//! title: Quarterly sales
//! labels: [Q1, Q2, Q3, Q4]
//! series:
//!   - title: 2025
//!     data: [12, 19, 8, 15]
//!   - title: 2026
//!     data: [9, 14, 17, 21]
//! ```
//!
//! `datasets:`/`label:` (Chart.js spelling) is accepted as an alias,
//! as are `backgroundColor`/`borderColor`/`color` per series (one
//! colour, or a list for pie slices), a top-level `data:` shorthand
//! for a single series, and `height:`/`legend:`/`width:`. Types:
//! `bar`, `line`, `pie`, `doughnut`, `scatter` (scatter data is
//! `[x, y]` pairs or `{x: …, y: …}` maps).
//!
//! There is no YAML crate in the tree (frontmatter is preserved
//! verbatim, properties parse their own subset), so this module
//! carries a small indentation-based YAML-subset parser: maps, lists,
//! flow lists/maps, quoted and plain scalars, comments. Anything
//! outside the subset is an honest, line-numbered error painted in
//! the fence — never a silent blank or a guessed chart.
//!
//! Painting is one GPUI canvas in the graph pane's idiom (Bezel has
//! no chart component; see `visual.rs`). The geometry is computed
//! once as resolution-independent primitives, so the same chart
//! renders to SVG for HTML export and vector PDF export, and the
//! fence, the web page and the paper copy cannot drift apart.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use gpui::{AnyElement, App, SharedString, TextRun, Window, prelude::*, px};
use theme::Theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChartKind {
    Bar,
    Line,
    Pie,
    Doughnut,
    Scatter,
}

impl ChartKind {
    fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "bar" | "column" => Some(Self::Bar),
            "line" => Some(Self::Line),
            "pie" => Some(Self::Pie),
            "doughnut" | "donut" => Some(Self::Doughnut),
            "scatter" => Some(Self::Scatter),
            _ => None,
        }
    }

    fn is_pie(self) -> bool {
        matches!(self, Self::Pie | Self::Doughnut)
    }
}

/// An RGBA colour, channels 0..=1. The one colour form every painter
/// (GPUI canvas, SVG) converts from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Rgba {
    pub(crate) r: f32,
    pub(crate) g: f32,
    pub(crate) b: f32,
    pub(crate) a: f32,
}

impl Rgba {
    fn hex(self) -> String {
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        format!(
            "#{:02x}{:02x}{:02x}",
            byte(self.r),
            byte(self.g),
            byte(self.b)
        )
    }

    fn with_alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }

    pub(crate) fn to_hsla(self) -> gpui::Hsla {
        let (r, g, b) = (self.r, self.g, self.b);
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let l = (max + min) / 2.0;
        let d = max - min;
        let (h, s) = if d < f32::EPSILON {
            (0.0, 0.0)
        } else {
            let s = if l > 0.5 {
                d / (2.0 - max - min)
            } else {
                d / (max + min)
            };
            let h = if max == r {
                ((g - b) / d).rem_euclid(6.0)
            } else if max == g {
                (b - r) / d + 2.0
            } else {
                (r - g) / d + 4.0
            };
            (h / 6.0, s)
        };
        gpui::hsla(h, s, l, self.a)
    }
}

/// Parse a CSS-ish colour: `#rgb`, `#rrggbb`, `#rrggbbaa`,
/// `rgb(r, g, b)`, `rgba(r, g, b, a)`, or a common colour name.
pub(crate) fn parse_color(text: &str) -> Option<Rgba> {
    let text = text.trim().trim_matches(['"', '\'']);
    if let Some(hex) = text.strip_prefix('#') {
        let nibble = |c: u8| (c as char).to_digit(16).map(|v| v as f32 / 15.0);
        let byte = |s: &str| u8::from_str_radix(s, 16).ok().map(|v| v as f32 / 255.0);
        let bytes = hex.as_bytes();
        return match hex.len() {
            3 => Some(Rgba {
                r: nibble(*bytes.first()?)?,
                g: nibble(*bytes.get(1)?)?,
                b: nibble(*bytes.get(2)?)?,
                a: 1.0,
            }),
            6 => Some(Rgba {
                r: byte(hex.get(0..2)?)?,
                g: byte(hex.get(2..4)?)?,
                b: byte(hex.get(4..6)?)?,
                a: 1.0,
            }),
            8 => Some(Rgba {
                r: byte(hex.get(0..2)?)?,
                g: byte(hex.get(2..4)?)?,
                b: byte(hex.get(4..6)?)?,
                a: byte(hex.get(6..8)?)?,
            }),
            _ => None,
        };
    }
    if let Some(inner) = text
        .strip_prefix("rgba(")
        .or_else(|| text.strip_prefix("rgb("))
        .and_then(|s| s.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
        let channel = |s: &str| {
            s.parse::<f32>()
                .ok()
                .map(|v| if v > 1.0 { v / 255.0 } else { v })
        };
        return Some(Rgba {
            r: channel(parts.first()?)?,
            g: channel(parts.get(1)?)?,
            b: channel(parts.get(2)?)?,
            a: parts
                .get(3)
                .and_then(|s| s.parse::<f32>().ok())
                .unwrap_or(1.0),
        });
    }
    let named = match text.to_ascii_lowercase().as_str() {
        "red" => (0.90, 0.30, 0.30),
        "orange" => (0.95, 0.55, 0.20),
        "yellow" => (0.95, 0.80, 0.25),
        "green" => (0.30, 0.75, 0.45),
        "teal" => (0.15, 0.70, 0.65),
        "blue" => (0.30, 0.55, 0.95),
        "purple" | "violet" => (0.60, 0.40, 0.90),
        "pink" => (0.95, 0.50, 0.70),
        "gray" | "grey" => (0.55, 0.55, 0.58),
        "black" => (0.10, 0.10, 0.12),
        "white" => (0.98, 0.98, 0.98),
        _ => return None,
    };
    Some(Rgba {
        r: named.0,
        g: named.1,
        b: named.2,
        a: 1.0,
    })
}

/// The default series palette: distinct hues that read on both the
/// light and dark themes (and on paper).
const PALETTE: &[Rgba] = &[
    Rgba {
        r: 0.36,
        g: 0.55,
        b: 0.95,
        a: 1.0,
    },
    Rgba {
        r: 0.95,
        g: 0.55,
        b: 0.25,
        a: 1.0,
    },
    Rgba {
        r: 0.30,
        g: 0.75,
        b: 0.45,
        a: 1.0,
    },
    Rgba {
        r: 0.85,
        g: 0.35,
        b: 0.55,
        a: 1.0,
    },
    Rgba {
        r: 0.60,
        g: 0.45,
        b: 0.92,
        a: 1.0,
    },
    Rgba {
        r: 0.20,
        g: 0.72,
        b: 0.78,
        a: 1.0,
    },
    Rgba {
        r: 0.92,
        g: 0.78,
        b: 0.25,
        a: 1.0,
    },
    Rgba {
        r: 0.55,
        g: 0.58,
        b: 0.65,
        a: 1.0,
    },
];

fn palette(index: usize) -> Rgba {
    PALETTE
        .get(index % PALETTE.len())
        .copied()
        .unwrap_or(PALETTE[0])
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Series {
    pub(crate) title: String,
    /// Values in label order (bar/line/pie).
    pub(crate) data: Vec<f64>,
    /// `(x, y)` points (scatter).
    pub(crate) points: Vec<(f64, f64)>,
    /// Explicit colours: one for the series, or one per slice/point.
    pub(crate) colors: Vec<Rgba>,
}

impl Series {
    fn color(&self, series_index: usize, item_index: usize) -> Rgba {
        if self.colors.len() > 1 {
            if let Some(color) = self.colors.get(item_index % self.colors.len()) {
                return *color;
            }
        }
        if let Some(color) = self.colors.first() {
            return *color;
        }
        palette(series_index)
    }

    /// Pie slices colour by slice, not by series, unless the YAML
    /// gave explicit colours.
    fn slice_color(&self, item_index: usize) -> Rgba {
        if self.colors.is_empty() {
            palette(item_index)
        } else {
            self.color(0, item_index)
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ChartSpec {
    pub(crate) kind: ChartKind,
    pub(crate) title: Option<String>,
    pub(crate) labels: Vec<String>,
    pub(crate) series: Vec<Series>,
    pub(crate) legend: bool,
    /// Requested fence height in pixels, when the YAML asks for one.
    pub(crate) height: Option<f32>,
    /// Non-fatal problems (unknown keys, padded labels, …), shown
    /// under the chart rather than swallowed.
    pub(crate) warnings: Vec<String>,
}

// ---- the YAML subset -----------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum Value {
    Scalar(String),
    List(Vec<Value>),
    Map(Vec<(String, Value)>),
}

impl Value {
    fn as_map(&self) -> Option<&[(String, Value)]> {
        match self {
            Value::Map(entries) => Some(entries),
            Value::Scalar(_) | Value::List(_) => None,
        }
    }

    fn get<'a>(&'a self, keys: &[&str]) -> Option<&'a Value> {
        let entries = self.as_map()?;
        keys.iter().find_map(|key| {
            entries
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(key))
                .map(|(_, value)| value)
        })
    }

    fn as_scalar(&self) -> Option<&str> {
        match self {
            Value::Scalar(text) => Some(text),
            Value::List(_) | Value::Map(_) => None,
        }
    }

    fn as_list(&self) -> Option<&[Value]> {
        match self {
            Value::List(items) => Some(items),
            Value::Scalar(_) | Value::Map(_) => None,
        }
    }

    fn as_f64(&self) -> Option<f64> {
        self.as_scalar()?
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
    }

    fn as_bool(&self) -> Option<bool> {
        match self.as_scalar()?.trim().to_ascii_lowercase().as_str() {
            "true" | "yes" | "on" => Some(true),
            "false" | "no" | "off" => Some(false),
            _ => None,
        }
    }
}

struct Line {
    indent: usize,
    text: String,
    number: usize,
}

/// Strip a trailing `# comment` that is outside quotes and flow
/// collections (a `#` glued to a value, as in `#ff0000`, is data).
fn strip_comment(text: &str) -> &str {
    let mut quote: Option<char> = None;
    let mut depth = 0i32;
    let bytes: Vec<char> = text.chars().collect();
    for (i, ch) in bytes.iter().enumerate() {
        match quote {
            Some(q) => {
                if *ch == q {
                    quote = None;
                }
            }
            None => match ch {
                '"' | '\'' => quote = Some(*ch),
                '[' | '{' => depth += 1,
                ']' | '}' => depth -= 1,
                '#' if depth == 0 && (i == 0 || bytes[i - 1].is_whitespace()) => {
                    let byte_index: usize = bytes[..i].iter().map(|c| c.len_utf8()).sum();
                    return text[..byte_index].trim_end();
                }
                _ => {}
            },
        }
    }
    text.trim_end()
}

fn yaml_lines(source: &str) -> Result<Vec<Line>, String> {
    let mut lines = Vec::new();
    for (index, raw) in source.lines().enumerate() {
        if raw.contains('\t') {
            return Err(format!(
                "line {}: tabs cannot indent YAML — use spaces",
                index + 1
            ));
        }
        let indent = raw.len() - raw.trim_start_matches(' ').len();
        let text = strip_comment(raw.trim_start_matches(' '));
        if text.is_empty() || text == "---" || text == "..." {
            continue;
        }
        lines.push(Line {
            indent,
            text: text.to_string(),
            number: index + 1,
        });
    }
    Ok(lines)
}

/// Split `key: rest` at the first colon that ends a plain key. A
/// colon inside quotes or flow collections, or one glued to the next
/// word (`http://…`), is not a mapping colon.
fn split_key(text: &str) -> Option<(&str, &str)> {
    let mut quote: Option<char> = None;
    let mut depth = 0i32;
    for (i, ch) in text.char_indices() {
        match quote {
            Some(q) => {
                if ch == q {
                    quote = None;
                }
            }
            None => match ch {
                '"' | '\'' => quote = Some(ch),
                '[' | '{' => depth += 1,
                ']' | '}' => depth -= 1,
                ':' if depth == 0 => {
                    let rest = &text[i + 1..];
                    if rest.is_empty() || rest.starts_with(' ') {
                        let key = text[..i].trim().trim_matches(['"', '\'']);
                        if key.is_empty() {
                            return None;
                        }
                        return Some((key, rest.trim()));
                    }
                }
                _ => {}
            },
        }
    }
    None
}

/// Split a flow collection body on top-level commas.
fn split_flow(inner: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut quote: Option<char> = None;
    let mut depth = 0i32;
    let mut start = 0usize;
    for (i, ch) in inner.char_indices() {
        match quote {
            Some(q) => {
                if ch == q {
                    quote = None;
                }
            }
            None => match ch {
                '"' | '\'' => quote = Some(ch),
                '[' | '{' => depth += 1,
                ']' | '}' => depth -= 1,
                ',' if depth == 0 => {
                    parts.push(inner[start..i].trim().to_string());
                    start = i + 1;
                }
                _ => {}
            },
        }
    }
    let tail = inner[start..].trim();
    if !tail.is_empty() || !parts.is_empty() {
        parts.push(tail.to_string());
    }
    parts.into_iter().filter(|part| !part.is_empty()).collect()
}

fn parse_scalar(text: &str, number: usize) -> Result<Value, String> {
    let text = text.trim();
    if let Some(inner) = text.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        let mut items = Vec::new();
        for part in split_flow(inner) {
            items.push(parse_scalar(&part, number)?);
        }
        return Ok(Value::List(items));
    }
    if let Some(inner) = text.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
        let mut entries = Vec::new();
        for part in split_flow(inner) {
            let Some((key, rest)) = split_key(&part) else {
                return Err(format!("line {number}: expected `key: value` in flow map"));
            };
            entries.push((key.to_string(), parse_scalar(rest, number)?));
        }
        return Ok(Value::Map(entries));
    }
    if text.starts_with('[') || text.starts_with('{') {
        return Err(format!(
            "line {number}: unterminated flow collection (multi-line flow is not supported)"
        ));
    }
    if matches!(text, "|" | ">" | "|-" | ">-" | "|+" | ">+") {
        return Err(format!(
            "line {number}: block scalars (| and >) are not supported in chart YAML"
        ));
    }
    let unquoted = if text.len() >= 2
        && ((text.starts_with('"') && text.ends_with('"'))
            || (text.starts_with('\'') && text.ends_with('\'')))
    {
        &text[1..text.len() - 1]
    } else {
        text
    };
    Ok(Value::Scalar(unquoted.to_string()))
}

struct Parser {
    lines: Vec<Line>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Line> {
        self.lines.get(self.pos)
    }

    /// Parse the block starting at the current line, whose indent is
    /// at least `min_indent`.
    fn parse_block(&mut self, min_indent: usize) -> Result<Value, String> {
        let Some(line) = self.peek() else {
            return Ok(Value::Scalar(String::new()));
        };
        if line.indent < min_indent {
            return Ok(Value::Scalar(String::new()));
        }
        let indent = line.indent;
        if line.text == "-" || line.text.starts_with("- ") {
            self.parse_list(indent)
        } else if split_key(&line.text).is_some() {
            self.parse_map(indent)
        } else {
            let number = line.number;
            let text = line.text.clone();
            self.pos += 1;
            parse_scalar(&text, number)
        }
    }

    fn parse_map(&mut self, indent: usize) -> Result<Value, String> {
        let mut entries: Vec<(String, Value)> = Vec::new();
        while let Some(line) = self.peek() {
            if line.indent != indent {
                break;
            }
            let Some((key, rest)) = split_key(&line.text) else {
                break;
            };
            let (key, rest, number) = (key.to_string(), rest.to_string(), line.number);
            self.pos += 1;
            let value = if !rest.is_empty() {
                parse_scalar(&rest, number)?
            } else {
                match self.peek() {
                    // Nested block, deeper than the key.
                    Some(next) if next.indent > indent => self.parse_block(indent + 1)?,
                    // YAML also allows a sequence at the key's own indent.
                    Some(next)
                        if next.indent == indent
                            && (next.text == "-" || next.text.starts_with("- ")) =>
                    {
                        self.parse_list(indent)?
                    }
                    _ => Value::Scalar(String::new()),
                }
            };
            entries.push((key, value));
        }
        Ok(Value::Map(entries))
    }

    fn parse_list(&mut self, indent: usize) -> Result<Value, String> {
        let mut items = Vec::new();
        while let Some(line) = self.peek() {
            if line.indent != indent || !(line.text == "-" || line.text.starts_with("- ")) {
                break;
            }
            let rest = line.text[1..].trim_start().to_string();
            let number = line.number;
            if rest.is_empty() {
                self.pos += 1;
                items.push(self.parse_block(indent + 1)?);
            } else if split_key(&rest).is_some() {
                // `- title: Sales` with sibling keys indented under it:
                // rewrite the dash line as a map line at the sibling
                // indent and let parse_map consume the whole item.
                let sibling_indent = self
                    .lines
                    .get(self.pos + 1)
                    .map(|next| next.indent)
                    .filter(|next_indent| *next_indent > indent)
                    .unwrap_or(indent + 2);
                if let Some(current) = self.lines.get_mut(self.pos) {
                    current.indent = sibling_indent;
                    current.text = rest;
                }
                items.push(self.parse_map(sibling_indent)?);
            } else {
                self.pos += 1;
                items.push(parse_scalar(&rest, number)?);
            }
        }
        Ok(Value::List(items))
    }
}

fn parse_yaml(source: &str) -> Result<Value, String> {
    let lines = yaml_lines(source)?;
    if lines.is_empty() {
        return Err("the chart block is empty".to_string());
    }
    let mut parser = Parser { lines, pos: 0 };
    let value = parser.parse_block(0)?;
    if let Some(line) = parser.peek() {
        return Err(format!(
            "line {}: could not parse `{}` — check the indentation",
            line.number, line.text
        ));
    }
    Ok(value)
}

// ---- spec ----------------------------------------------------------------

const KNOWN_KEYS: &[&str] = &[
    "type",
    "kind",
    "title",
    "labels",
    "series",
    "datasets",
    "data",
    "colors",
    "colours",
    "backgroundColor",
    "legend",
    "height",
    "width",
    "beginAtZero",
    "stacked",
    "tension",
    "fill",
    "options",
];

fn scalar_list(value: &Value) -> Vec<String> {
    match value {
        Value::List(items) => items
            .iter()
            .filter_map(|item| item.as_scalar().map(str::to_string))
            .collect(),
        Value::Scalar(text) if !text.trim().is_empty() => {
            split_flow(text.trim().trim_start_matches('[').trim_end_matches(']'))
        }
        Value::Scalar(_) | Value::Map(_) => Vec::new(),
    }
}

fn number_list(value: &Value, what: &str) -> Result<Vec<f64>, String> {
    let Some(items) = value.as_list() else {
        return Err(format!(
            "{what} must be a list of numbers, e.g. `data: [1, 2, 3]`"
        ));
    };
    let mut numbers = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        match item.as_f64() {
            Some(number) => numbers.push(number),
            None => {
                return Err(format!(
                    "{what}[{index}] is not a number: `{}`",
                    item.as_scalar().unwrap_or("…")
                ));
            }
        }
    }
    Ok(numbers)
}

fn color_list(value: &Value, warnings: &mut Vec<String>, what: &str) -> Vec<Rgba> {
    let texts = scalar_list(value);
    let mut colors = Vec::new();
    for text in &texts {
        match parse_color(text) {
            Some(color) => colors.push(color),
            None => warnings.push(format!("{what}: `{text}` is not a colour I know")),
        }
    }
    colors
}

fn parse_series(
    value: &Value,
    kind: ChartKind,
    index: usize,
    warnings: &mut Vec<String>,
) -> Result<Series, String> {
    let fallback_title = format!("Series {}", index + 1);
    let Some(_) = value.as_map() else {
        // A bare list is one series' data: `series: [[1, 2], [3, 4]]`.
        if value.as_list().is_some() {
            return Ok(Series {
                title: fallback_title,
                data: number_list(value, "series data")?,
                points: Vec::new(),
                colors: Vec::new(),
            });
        }
        return Err(format!(
            "series {} must be a map with `title:` and `data:`",
            index + 1
        ));
    };
    let title = value
        .get(&["title", "label", "name"])
        .and_then(Value::as_scalar)
        .map(str::to_string)
        .unwrap_or(fallback_title);
    let Some(data_value) = value.get(&["data", "values"]) else {
        return Err(format!("series `{title}` has no `data:` list"));
    };
    let mut colors = Vec::new();
    for key in ["backgroundColor", "color", "colors", "colours"] {
        if let Some(color_value) = value.get(&[key]) {
            colors = color_list(color_value, warnings, &format!("series `{title}`"));
            break;
        }
    }
    if colors.is_empty()
        && let Some(border) = value.get(&["borderColor"])
    {
        colors = color_list(border, warnings, &format!("series `{title}`"));
    }

    if kind == ChartKind::Scatter {
        let Some(items) = data_value.as_list() else {
            return Err(format!(
                "series `{title}`: scatter data must be a list of [x, y] pairs"
            ));
        };
        let mut points = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            let point = if let Some(pair) = item.as_list() {
                match (
                    pair.first().and_then(Value::as_f64),
                    pair.get(1).and_then(Value::as_f64),
                ) {
                    (Some(x), Some(y)) => Some((x, y)),
                    _ => None,
                }
            } else if item.as_map().is_some() {
                match (
                    item.get(&["x"]).and_then(Value::as_f64),
                    item.get(&["y"]).and_then(Value::as_f64),
                ) {
                    (Some(x), Some(y)) => Some((x, y)),
                    _ => None,
                }
            } else {
                // A bare number plots against its index.
                item.as_f64().map(|y| (i as f64, y))
            };
            match point {
                Some(point) => points.push(point),
                None => {
                    return Err(format!("series `{title}` point {i} is not an [x, y] pair"));
                }
            }
        }
        return Ok(Series {
            title,
            data: Vec::new(),
            points,
            colors,
        });
    }

    let data = number_list(data_value, &format!("series `{title}` data"))?;
    Ok(Series {
        title,
        data,
        points: Vec::new(),
        colors,
    })
}

/// Parse a chart fence body. Errors are written for the person who
/// typed the YAML: what is wrong and what shape is expected.
pub(crate) fn parse_chart(source: &str) -> Result<ChartSpec, String> {
    let root = parse_yaml(source)?;
    let Some(entries) = root.as_map() else {
        return Err("a chart block is a YAML map: `type:`, `labels:` and `series:`".to_string());
    };
    let mut warnings = Vec::new();
    for (key, _) in entries {
        if !KNOWN_KEYS
            .iter()
            .any(|known| known.eq_ignore_ascii_case(key))
        {
            warnings.push(format!("unknown key `{key}` ignored"));
        }
    }
    let type_name = root
        .get(&["type", "kind"])
        .and_then(Value::as_scalar)
        .ok_or_else(|| "missing `type:` — one of bar, line, pie, doughnut, scatter".to_string())?;
    let kind = ChartKind::from_name(type_name).ok_or_else(|| {
        format!("unknown chart type `{type_name}` — one of bar, line, pie, doughnut, scatter")
    })?;
    let title = root
        .get(&["title"])
        .and_then(Value::as_scalar)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string);
    let mut labels = root.get(&["labels"]).map(scalar_list).unwrap_or_default();
    let legend = root
        .get(&["legend"])
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let height = root
        .get(&["height"])
        .and_then(Value::as_f64)
        .map(|h| (h as f32).clamp(140.0, 900.0));

    let mut series = Vec::new();
    if let Some(list) = root.get(&["series", "datasets"]) {
        let Some(items) = list.as_list() else {
            return Err("`series:` must be a list of `- title: …` entries".to_string());
        };
        for (index, item) in items.iter().enumerate() {
            series.push(parse_series(item, kind, index, &mut warnings)?);
        }
    } else if let Some(data) = root.get(&["data"]) {
        let wrapper = Value::Map(vec![("data".to_string(), data.clone())]);
        series.push(parse_series(&wrapper, kind, 0, &mut warnings)?);
    }
    if series.is_empty() {
        return Err(
            "no data: add `series:` with a `- title:` / `data:` entry, or a top-level `data:` list"
                .to_string(),
        );
    }
    if let Some(colors_value) = root.get(&["colors", "colours", "backgroundColor"])
        && let Some(first) = series.first_mut()
        && first.colors.is_empty()
    {
        first.colors = color_list(colors_value, &mut warnings, "chart colours");
    }

    if kind.is_pie() {
        if series.len() > 1 {
            warnings.push("pie charts draw the first series only".to_string());
            series.truncate(1);
        }
        let first = &series[0];
        if first.data.iter().any(|value| *value < 0.0) {
            return Err("pie values cannot be negative".to_string());
        }
        if first.data.iter().sum::<f64>() <= 0.0 {
            return Err("pie values add up to zero — nothing to draw".to_string());
        }
        while labels.len() < first.data.len() {
            labels.push(format!("Slice {}", labels.len() + 1));
        }
    } else if kind != ChartKind::Scatter {
        let widest = series.iter().map(|s| s.data.len()).max().unwrap_or(0);
        if widest == 0 {
            return Err("every series is empty — nothing to draw".to_string());
        }
        if labels.len() < widest {
            if !labels.is_empty() {
                warnings.push(format!(
                    "{} labels for {widest} values — the rest are numbered",
                    labels.len()
                ));
            }
            while labels.len() < widest {
                labels.push((labels.len() + 1).to_string());
            }
        }
    }
    Ok(ChartSpec {
        kind,
        title,
        labels,
        series,
        legend,
        height,
        warnings,
    })
}

// ---- geometry ------------------------------------------------------------

/// What a primitive is coloured as. Painters resolve these against
/// the live theme (fence) or the paper palette (SVG), so geometry
/// never carries a theme.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ink {
    Rgba(Rgba),
    Axis,
    Grid,
    Label,
    Title,
}

#[derive(Clone, Debug)]
enum Prim {
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        ink: Ink,
    },
    Line {
        points: Vec<(f32, f32)>,
        ink: Ink,
        width: f32,
    },
    Circle {
        cx: f32,
        cy: f32,
        r: f32,
        ink: Ink,
    },
    Polygon {
        points: Vec<(f32, f32)>,
        ink: Ink,
    },
    Text {
        x: f32,
        y: f32,
        text: String,
        size: f32,
        anchor: Anchor,
        ink: Ink,
        bold: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Anchor {
    Start,
    Middle,
    End,
}

/// A "nice" axis: tick step from {1, 2, 2.5, 5, 10} × 10ⁿ covering
/// `[min, max]` in about `target` steps.
fn nice_ticks(min: f64, max: f64, target: usize) -> Vec<f64> {
    if !min.is_finite() || !max.is_finite() || max <= min {
        return vec![min, max];
    }
    let span = max - min;
    let raw_step = span / target.max(1) as f64;
    let magnitude = 10f64.powf(raw_step.log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0]
        .into_iter()
        .map(|factor| factor * magnitude)
        .find(|candidate| *candidate >= raw_step)
        .unwrap_or(10.0 * magnitude);
    let first = (min / step).floor() * step;
    let mut ticks = Vec::new();
    let mut value = first;
    while value <= max + step * 0.5 && ticks.len() < 24 {
        ticks.push(value);
        value += step;
    }
    if ticks.len() < 2 {
        ticks.push(first + step);
    }
    ticks
}

fn format_number(value: f64) -> String {
    if value == value.trunc() && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        let text = format!("{value:.2}");
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

struct Plot {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

impl Plot {
    fn width(&self) -> f32 {
        (self.right - self.left).max(1.0)
    }
    fn height(&self) -> f32 {
        (self.bottom - self.top).max(1.0)
    }
}

/// Title + legend chrome shared by every kind. Returns the y the plot
/// area may start at, and appends the legend row at the bottom.
fn chrome(spec: &ChartSpec, width: f32, height: f32, prims: &mut Vec<Prim>) -> (f32, f32) {
    let mut top = 10.0;
    if let Some(title) = &spec.title {
        prims.push(Prim::Text {
            x: width / 2.0,
            y: top + 13.0,
            text: title.clone(),
            size: 14.0,
            anchor: Anchor::Middle,
            ink: Ink::Title,
            bold: true,
        });
        top += 26.0;
    }
    let mut bottom = height - 8.0;
    let legend_entries: Vec<(String, Rgba)> = if !spec.legend {
        Vec::new()
    } else if spec.kind.is_pie() {
        spec.labels
            .iter()
            .enumerate()
            .map(|(i, label)| {
                let color = spec
                    .series
                    .first()
                    .map(|s| s.slice_color(i))
                    .unwrap_or_else(|| palette(i));
                (label.clone(), color)
            })
            .collect()
    } else if spec.series.len() > 1
        || spec
            .series
            .first()
            .is_some_and(|s| !s.title.starts_with("Series "))
    {
        spec.series
            .iter()
            .enumerate()
            .map(|(i, s)| (s.title.clone(), s.color(i, 0)))
            .collect()
    } else {
        Vec::new()
    };
    if !legend_entries.is_empty() {
        bottom -= 22.0;
        // Centre the legend row; entries truncate rather than wrap.
        let entry_width = |label: &str| 18.0 + label.chars().count() as f32 * 6.4 + 14.0;
        let total: f32 = legend_entries
            .iter()
            .map(|(label, _)| entry_width(label))
            .sum();
        let mut x = ((width - total) / 2.0).max(8.0);
        let y = height - 24.0;
        for (label, color) in legend_entries {
            if x > width - 40.0 {
                break;
            }
            prims.push(Prim::Rect {
                x,
                y: y + 2.0,
                w: 10.0,
                h: 10.0,
                ink: Ink::Rgba(color),
            });
            prims.push(Prim::Text {
                x: x + 14.0,
                y: y + 11.0,
                text: label.clone(),
                size: 11.0,
                anchor: Anchor::Start,
                ink: Ink::Label,
                bold: false,
            });
            x += entry_width(&label);
        }
    }
    (top, bottom)
}

/// Y axis (gridlines + tick labels) for bar/line/scatter. Returns the
/// tick range actually drawn.
fn y_axis(plot: &Plot, min: f64, max: f64, prims: &mut Vec<Prim>) -> (f64, f64) {
    let ticks = nice_ticks(min, max, 5);
    let lo = *ticks.first().unwrap_or(&min);
    let hi = *ticks.last().unwrap_or(&max);
    for tick in &ticks {
        let y = value_y(plot, lo, hi, *tick);
        prims.push(Prim::Line {
            points: vec![(plot.left, y), (plot.right, y)],
            ink: Ink::Grid,
            width: 1.0,
        });
        prims.push(Prim::Text {
            x: plot.left - 6.0,
            y: y + 3.5,
            text: format_number(*tick),
            size: 10.5,
            anchor: Anchor::End,
            ink: Ink::Label,
            bold: false,
        });
    }
    prims.push(Prim::Line {
        points: vec![(plot.left, plot.top), (plot.left, plot.bottom)],
        ink: Ink::Axis,
        width: 1.0,
    });
    (lo, hi)
}

fn value_y(plot: &Plot, lo: f64, hi: f64, value: f64) -> f32 {
    let fraction = if hi > lo {
        ((value - lo) / (hi - lo)) as f32
    } else {
        0.5
    };
    plot.bottom - fraction.clamp(-0.05, 1.05) * plot.height()
}

fn category_labels(spec: &ChartSpec, plot: &Plot, prims: &mut Vec<Prim>) {
    let count = spec.labels.len().max(1);
    let slot = plot.width() / count as f32;
    // Thin labels out rather than painting an unreadable smear.
    let every = if slot < 34.0 {
        (34.0 / slot).ceil() as usize
    } else {
        1
    };
    for (i, label) in spec.labels.iter().enumerate() {
        if i % every != 0 {
            continue;
        }
        let text: String = label.chars().take(18).collect();
        prims.push(Prim::Text {
            x: plot.left + slot * (i as f32 + 0.5),
            y: plot.bottom + 15.0,
            text,
            size: 10.5,
            anchor: Anchor::Middle,
            ink: Ink::Label,
            bold: false,
        });
    }
    prims.push(Prim::Line {
        points: vec![(plot.left, plot.bottom), (plot.right, plot.bottom)],
        ink: Ink::Axis,
        width: 1.0,
    });
}

fn primitives(spec: &ChartSpec, width: f32, height: f32) -> Vec<Prim> {
    let mut prims = Vec::new();
    let (top, bottom) = chrome(spec, width, height, &mut prims);
    match spec.kind {
        ChartKind::Pie | ChartKind::Doughnut => pie_prims(spec, width, top, bottom, &mut prims),
        ChartKind::Scatter => scatter_prims(spec, width, top, bottom, &mut prims),
        ChartKind::Bar | ChartKind::Line => category_prims(spec, width, top, bottom, &mut prims),
    }
    prims
}

fn category_prims(spec: &ChartSpec, width: f32, top: f32, bottom: f32, prims: &mut Vec<Prim>) {
    let plot = Plot {
        left: 52.0,
        top: top + 6.0,
        right: width - 14.0,
        bottom: bottom - 20.0,
    };
    let mut min = 0.0f64;
    let mut max = 0.0f64;
    for series in &spec.series {
        for value in &series.data {
            min = min.min(*value);
            max = max.max(*value);
        }
    }
    if max <= min {
        max = min + 1.0;
    }
    let pad = (max - min) * 0.06;
    let (lo, hi) = y_axis(
        &plot,
        min - if min < 0.0 { pad } else { 0.0 },
        max + pad,
        prims,
    );
    category_labels(spec, &plot, prims);

    let count = spec.labels.len().max(1);
    let slot = plot.width() / count as f32;
    let zero_y = value_y(&plot, lo, hi, 0.0);
    match spec.kind {
        ChartKind::Bar => {
            let group_width = slot * 0.72;
            let bar_width = (group_width / spec.series.len().max(1) as f32).max(1.0);
            for (series_index, series) in spec.series.iter().enumerate() {
                for (i, value) in series.data.iter().enumerate() {
                    let x = plot.left
                        + slot * i as f32
                        + (slot - group_width) / 2.0
                        + bar_width * series_index as f32;
                    let y = value_y(&plot, lo, hi, *value);
                    prims.push(Prim::Rect {
                        x,
                        y: y.min(zero_y),
                        w: (bar_width - 1.5).max(1.0),
                        h: (y - zero_y).abs().max(1.0),
                        ink: Ink::Rgba(series.color(series_index, i)),
                    });
                }
            }
        }
        ChartKind::Line | ChartKind::Pie | ChartKind::Doughnut | ChartKind::Scatter => {
            for (series_index, series) in spec.series.iter().enumerate() {
                let color = series.color(series_index, 0);
                let points: Vec<(f32, f32)> = series
                    .data
                    .iter()
                    .enumerate()
                    .map(|(i, value)| {
                        (
                            plot.left + slot * (i as f32 + 0.5),
                            value_y(&plot, lo, hi, *value),
                        )
                    })
                    .collect();
                if points.len() > 1 {
                    prims.push(Prim::Line {
                        points: points.clone(),
                        ink: Ink::Rgba(color),
                        width: 2.2,
                    });
                }
                for (cx, cy) in points {
                    prims.push(Prim::Circle {
                        cx,
                        cy,
                        r: 3.2,
                        ink: Ink::Rgba(color),
                    });
                }
            }
        }
    }
    if min < 0.0 {
        prims.push(Prim::Line {
            points: vec![(plot.left, zero_y), (plot.right, zero_y)],
            ink: Ink::Axis,
            width: 1.0,
        });
    }
}

fn scatter_prims(spec: &ChartSpec, width: f32, top: f32, bottom: f32, prims: &mut Vec<Prim>) {
    let plot = Plot {
        left: 52.0,
        top: top + 6.0,
        right: width - 14.0,
        bottom: bottom - 20.0,
    };
    let (mut min_x, mut max_x) = (f64::MAX, f64::MIN);
    let (mut min_y, mut max_y) = (f64::MAX, f64::MIN);
    for series in &spec.series {
        for (x, y) in &series.points {
            min_x = min_x.min(*x);
            max_x = max_x.max(*x);
            min_y = min_y.min(*y);
            max_y = max_y.max(*y);
        }
    }
    if min_x > max_x {
        min_x = 0.0;
        max_x = 1.0;
        min_y = 0.0;
        max_y = 1.0;
    }
    if max_x <= min_x {
        max_x = min_x + 1.0;
    }
    if max_y <= min_y {
        max_y = min_y + 1.0;
    }
    let (lo_y, hi_y) = y_axis(&plot, min_y, max_y, prims);
    let x_ticks = nice_ticks(min_x, max_x, 6);
    let lo_x = *x_ticks.first().unwrap_or(&min_x);
    let hi_x = *x_ticks.last().unwrap_or(&max_x);
    for tick in &x_ticks {
        let x = plot.left + ((tick - lo_x) / (hi_x - lo_x)) as f32 * plot.width();
        prims.push(Prim::Text {
            x,
            y: plot.bottom + 15.0,
            text: format_number(*tick),
            size: 10.5,
            anchor: Anchor::Middle,
            ink: Ink::Label,
            bold: false,
        });
    }
    prims.push(Prim::Line {
        points: vec![(plot.left, plot.bottom), (plot.right, plot.bottom)],
        ink: Ink::Axis,
        width: 1.0,
    });
    for (series_index, series) in spec.series.iter().enumerate() {
        for (i, (x, y)) in series.points.iter().enumerate() {
            prims.push(Prim::Circle {
                cx: plot.left + ((x - lo_x) / (hi_x - lo_x)) as f32 * plot.width(),
                cy: value_y(&plot, lo_y, hi_y, *y),
                r: 4.0,
                ink: Ink::Rgba(series.color(series_index, i).with_alpha(0.82)),
            });
        }
    }
}

fn pie_prims(spec: &ChartSpec, width: f32, top: f32, bottom: f32, prims: &mut Vec<Prim>) {
    let Some(series) = spec.series.first() else {
        return;
    };
    let total: f64 = series.data.iter().sum();
    if total <= 0.0 {
        return;
    }
    let cx = width / 2.0;
    let cy = (top + bottom) / 2.0;
    let radius = ((bottom - top) / 2.0).min(width / 2.0 - 16.0).max(20.0);
    let inner = if spec.kind == ChartKind::Doughnut {
        radius * 0.55
    } else {
        0.0
    };
    let mut angle = -std::f32::consts::FRAC_PI_2;
    for (i, value) in series.data.iter().enumerate() {
        let sweep = (*value / total) as f32 * std::f32::consts::TAU;
        if sweep > 0.0 {
            let steps = ((sweep / 0.08).ceil() as usize).clamp(2, 96);
            let mut points = Vec::with_capacity(steps * 2 + 2);
            if inner <= 0.0 {
                points.push((cx, cy));
            }
            for step in 0..=steps {
                let a = angle + sweep * step as f32 / steps as f32;
                points.push((cx + radius * a.cos(), cy + radius * a.sin()));
            }
            if inner > 0.0 {
                for step in (0..=steps).rev() {
                    let a = angle + sweep * step as f32 / steps as f32;
                    points.push((cx + inner * a.cos(), cy + inner * a.sin()));
                }
            }
            prims.push(Prim::Polygon {
                points,
                ink: Ink::Rgba(series.slice_color(i)),
            });
            // Percentage label on slices big enough to hold one.
            let share = value / total;
            if share >= 0.045 {
                let mid = angle + sweep / 2.0;
                let label_radius = if inner > 0.0 {
                    (radius + inner) / 2.0
                } else {
                    radius * 0.66
                };
                prims.push(Prim::Text {
                    x: cx + label_radius * mid.cos(),
                    y: cy + label_radius * mid.sin() + 4.0,
                    text: format!("{}%", (share * 100.0).round() as i64),
                    size: 11.5,
                    anchor: Anchor::Middle,
                    ink: Ink::Rgba(Rgba {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 0.95,
                    }),
                    bold: true,
                });
            }
        }
        angle += sweep;
    }
}

// ---- SVG (HTML + PDF export) ----------------------------------------------

fn escape_xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

/// The chart as a standalone SVG on a paper palette (dark ink, light
/// grid) — what HTML export inlines and PDF export embeds as vector.
pub(crate) fn to_svg(spec: &ChartSpec, width: f32, height: f32) -> String {
    let ink_hex = |ink: Ink| -> (String, f32) {
        match ink {
            Ink::Rgba(color) => (color.hex(), color.a),
            Ink::Axis => ("#9aa0a6".to_string(), 1.0),
            Ink::Grid => ("#e3e6ea".to_string(), 1.0),
            Ink::Label => ("#5f6368".to_string(), 1.0),
            Ink::Title => ("#1a1a1a".to_string(), 1.0),
        }
    };
    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width:.0}\" height=\"{height:.0}\" \
         viewBox=\"0 0 {width:.0} {height:.0}\" font-family=\"sans-serif\" role=\"img\">"
    );
    if let Some(title) = &spec.title {
        svg.push_str(&format!("<title>{}</title>", escape_xml(title)));
    }
    for prim in primitives(spec, width, height) {
        match prim {
            Prim::Rect { x, y, w, h, ink } => {
                let (fill, alpha) = ink_hex(ink);
                svg.push_str(&format!(
                    "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"{h:.1}\" \
                     fill=\"{fill}\" fill-opacity=\"{alpha:.2}\"/>"
                ));
            }
            Prim::Line {
                points,
                ink,
                width: stroke,
            } => {
                let (color, alpha) = ink_hex(ink);
                let points: Vec<String> = points
                    .iter()
                    .map(|(x, y)| format!("{x:.1},{y:.1}"))
                    .collect();
                svg.push_str(&format!(
                    "<polyline points=\"{}\" fill=\"none\" stroke=\"{color}\" \
                     stroke-opacity=\"{alpha:.2}\" stroke-width=\"{stroke:.1}\" \
                     stroke-linejoin=\"round\" stroke-linecap=\"round\"/>",
                    points.join(" ")
                ));
            }
            Prim::Circle { cx, cy, r, ink } => {
                let (fill, alpha) = ink_hex(ink);
                svg.push_str(&format!(
                    "<circle cx=\"{cx:.1}\" cy=\"{cy:.1}\" r=\"{r:.1}\" fill=\"{fill}\" \
                     fill-opacity=\"{alpha:.2}\"/>"
                ));
            }
            Prim::Polygon { points, ink } => {
                let (fill, alpha) = ink_hex(ink);
                let points: Vec<String> = points
                    .iter()
                    .map(|(x, y)| format!("{x:.1},{y:.1}"))
                    .collect();
                svg.push_str(&format!(
                    "<polygon points=\"{}\" fill=\"{fill}\" fill-opacity=\"{alpha:.2}\"/>",
                    points.join(" ")
                ));
            }
            Prim::Text {
                x,
                y,
                text,
                size,
                anchor,
                ink,
                bold,
            } => {
                let (fill, _) = ink_hex(ink);
                let anchor = match anchor {
                    Anchor::Start => "start",
                    Anchor::Middle => "middle",
                    Anchor::End => "end",
                };
                let weight = if bold { " font-weight=\"600\"" } else { "" };
                svg.push_str(&format!(
                    "<text x=\"{x:.1}\" y=\"{y:.1}\" font-size=\"{size:.1}\" fill=\"{fill}\" \
                     text-anchor=\"{anchor}\"{weight}>{}</text>",
                    escape_xml(&text)
                ));
            }
        }
    }
    svg.push_str("</svg>");
    svg
}

/// SVG for a fence body, or `None` when the YAML does not parse (the
/// exporter then keeps the code block — an honest fallback).
pub(crate) fn svg_for_code(code: &str) -> Option<(String, f32, f32)> {
    let spec = parse_chart(code).ok()?;
    let height = spec.height.unwrap_or(340.0);
    Some((to_svg(&spec, 760.0, height), 760.0, height))
}

// ---- the fence -------------------------------------------------------------

thread_local! {
    /// Parsed specs by code hash: painting is per-frame, parsing is not.
    static CACHE: RefCell<HashMap<u64, Result<ChartSpec, String>>> =
        RefCell::new(HashMap::new());
}

fn parse_cached(code: &str) -> Result<ChartSpec, String> {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    code.hash(&mut hasher);
    let key = hasher.finish();
    if let Some(hit) = CACHE.with(|cache| cache.borrow().get(&key).cloned()) {
        return hit;
    }
    let parsed = parse_chart(code);
    CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() >= 64 {
            cache.clear();
        }
        cache.insert(key, parsed.clone());
    });
    parsed
}

/// Paint a ` ```chart ` fence. Always `Some`: a chart that does not
/// parse paints its error, with the expected shape, in place.
pub(crate) fn render_fence(
    fence: &markdown::Fence<'_>,
    _window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let theme = Theme::of(cx).clone();
    match parse_cached(fence.code) {
        Ok(spec) => Some(render_spec(&spec, fence.height, &theme)),
        Err(error) => Some(
            gpui::div()
                .flex()
                .flex_col()
                .gap(px(theme::layout::space_4()))
                .rounded(px(theme::corner::radius(8.0)))
                .border_1()
                .border_color(theme.danger.opacity(0.55))
                .bg(theme.surface_card)
                .px(px(theme::layout::space_12()))
                .py(px(theme::layout::space_10()))
                .child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.danger)
                        .child("Chart error"),
                )
                .child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .text_color(theme.text)
                        .child(error),
                )
                .child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_LABEL)
                        .text_color(theme.text_faint)
                        .child(
                            "Expected YAML like:  type: bar · labels: [Q1, Q2] · \
                             series: [{title: Sales, data: [3, 5]}]  — click to edit the block",
                        ),
                )
                .into_any_element(),
        ),
    }
}

fn render_spec(spec: &ChartSpec, fence_height: Option<u32>, theme: &Theme) -> AnyElement {
    let height = spec
        .height
        .or_else(|| fence_height.map(|h| h as f32))
        .unwrap_or(320.0)
        .clamp(140.0, 900.0);
    let warnings = spec.warnings.clone();
    let spec = spec.clone();
    let axis = theme.border_strong;
    let grid = theme.border_faint;
    let label = theme.text_muted;
    let title = theme.text;
    let font_family = theme.font_sans.clone();

    let canvas = gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let width = f32::from(bounds.size.width);
            let height = f32::from(bounds.size.height);
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);
            let ink = |ink: Ink| -> gpui::Hsla {
                match ink {
                    Ink::Rgba(color) => color.to_hsla(),
                    Ink::Axis => axis,
                    Ink::Grid => grid,
                    Ink::Label => label,
                    Ink::Title => title,
                }
            };
            let font = window.text_style().font();
            for prim in primitives(&spec, width, height) {
                match prim {
                    Prim::Rect {
                        x,
                        y,
                        w,
                        h,
                        ink: color,
                    } => {
                        window.paint_quad(gpui::quad(
                            gpui::Bounds {
                                origin: gpui::point(px(ox + x), px(oy + y)),
                                size: gpui::size(px(w), px(h)),
                            },
                            px(theme::layout::LENGTH_1_5),
                            ink(color),
                            px(theme::layout::LENGTH_0),
                            gpui::transparent_black(),
                            gpui::BorderStyle::default(),
                        ));
                    }
                    Prim::Line {
                        points,
                        ink: color,
                        width: stroke,
                    } => {
                        let mut path = gpui::PathBuilder::stroke(px(stroke));
                        for (index, (x, y)) in points.iter().enumerate() {
                            let point = gpui::point(px(ox + x), px(oy + y));
                            if index == 0 {
                                path.move_to(point);
                            } else {
                                path.line_to(point);
                            }
                        }
                        if let Ok(path) = path.build() {
                            window.paint_path(path, ink(color));
                        }
                    }
                    Prim::Circle {
                        cx: ccx,
                        cy,
                        r,
                        ink: color,
                    } => {
                        window.paint_quad(gpui::quad(
                            gpui::Bounds {
                                origin: gpui::point(px(ox + ccx - r), px(oy + cy - r)),
                                size: gpui::size(px(r * 2.0), px(r * 2.0)),
                            },
                            px(r),
                            ink(color),
                            px(theme::layout::LENGTH_0),
                            gpui::transparent_black(),
                            gpui::BorderStyle::default(),
                        ));
                    }
                    Prim::Polygon { points, ink: color } => {
                        let mut path = gpui::PathBuilder::fill();
                        for (index, (x, y)) in points.iter().enumerate() {
                            let point = gpui::point(px(ox + x), px(oy + y));
                            if index == 0 {
                                path.move_to(point);
                            } else {
                                path.line_to(point);
                            }
                        }
                        path.close();
                        if let Ok(path) = path.build() {
                            window.paint_path(path, ink(color));
                        }
                    }
                    Prim::Text {
                        x,
                        y,
                        text,
                        size,
                        anchor,
                        ink: color,
                        bold,
                    } => {
                        let mut run_font = font.clone();
                        if bold {
                            run_font.weight = gpui::FontWeight::SEMIBOLD;
                        }
                        let shared = SharedString::from(text);
                        let run = TextRun {
                            len: shared.len(),
                            font: run_font,
                            color: ink(color),
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        };
                        if let Ok(lines) =
                            window
                                .text_system()
                                .shape_text(shared, px(size), &[run], None, None)
                            && let Some(line) = lines.first()
                        {
                            let text_width = f32::from(line.width());
                            let start = match anchor {
                                Anchor::Start => x,
                                Anchor::Middle => x - text_width / 2.0,
                                Anchor::End => x - text_width,
                            };
                            let _ = line.paint(
                                gpui::point(px(ox + start), px(oy + y - size)),
                                px(size * 1.25),
                                gpui::TextAlign::Left,
                                None,
                                window,
                                cx,
                            );
                        }
                    }
                }
            }
        },
    )
    .w_full()
    .h(px(height));

    let mut card = gpui::div()
        .flex()
        .flex_col()
        .rounded(px(theme::corner::radius(8.0)))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface_card)
        .px(px(theme::layout::space_10()))
        .py(px(theme::layout::space_8()))
        .font_family(font_family)
        .child(canvas);
    for warning in &warnings {
        card = card.child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_faint)
                .child(format!("Chart: {warning}")),
        );
    }
    card.into_any_element()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn parses_obsidian_charts_yaml() {
        let spec = parse_chart(
            "type: bar\ntitle: Sales\nlabels: [Q1, Q2, Q3]\nseries:\n  - title: 2025\n    data: [12, 19, 8]\n  - title: 2026\n    data: [9, 14, 17]\n",
        )
        .unwrap();
        assert_eq!(spec.kind, ChartKind::Bar);
        assert_eq!(spec.title.as_deref(), Some("Sales"));
        assert_eq!(spec.labels, ["Q1", "Q2", "Q3"]);
        assert_eq!(spec.series.len(), 2);
        assert_eq!(spec.series[0].title, "2025");
        assert_eq!(spec.series[1].data, [9.0, 14.0, 17.0]);
    }

    #[test]
    fn parses_chartjs_aliases_and_block_lists() {
        let spec = parse_chart(
            "type: line\nlabels:\n  - Jan\n  - Feb\ndatasets:\n  - label: Hits\n    data:\n      - 3\n      - 5\n    backgroundColor: '#ff8800'\nlegend: false\nheight: 240\n",
        )
        .unwrap();
        assert_eq!(spec.kind, ChartKind::Line);
        assert_eq!(spec.labels, ["Jan", "Feb"]);
        assert_eq!(spec.series[0].title, "Hits");
        assert_eq!(spec.series[0].data, [3.0, 5.0]);
        assert_eq!(spec.series[0].colors.len(), 1);
        assert!(!spec.legend);
        assert_eq!(spec.height, Some(240.0));
    }

    #[test]
    fn parses_pie_scatter_and_shorthand() {
        let pie = parse_chart("type: pie\nlabels: [A, B]\ndata: [30, 70]\ncolors: [red, '#00f']\n")
            .unwrap();
        assert_eq!(pie.kind, ChartKind::Pie);
        assert_eq!(pie.series[0].colors.len(), 2);

        let scatter = parse_chart(
            "type: scatter\nseries:\n  - title: Pts\n    data: [[1, 2], {x: 3, y: 4}]\n",
        )
        .unwrap();
        assert_eq!(scatter.series[0].points, [(1.0, 2.0), (3.0, 4.0)]);
    }

    #[test]
    fn errors_are_honest_and_specific() {
        assert!(
            parse_chart("labels: [A]\ndata: [1]\n")
                .unwrap_err()
                .contains("missing `type:`")
        );
        assert!(
            parse_chart("type: radar\ndata: [1]\n")
                .unwrap_err()
                .contains("unknown chart type `radar`")
        );
        assert!(
            parse_chart("type: bar\nseries:\n  - title: X\n    data: [1, nope]\n")
                .unwrap_err()
                .contains("is not a number")
        );
        assert!(
            parse_chart("type: pie\ndata: [1, -2]\n")
                .unwrap_err()
                .contains("cannot be negative")
        );
        assert!(parse_chart("type: bar\n").unwrap_err().contains("no data"));
        assert!(
            parse_chart("type: bar\n\tdata: [1]\n")
                .unwrap_err()
                .contains("tabs")
        );
    }

    #[test]
    fn warnings_name_unknown_keys_and_short_labels() {
        let spec = parse_chart("type: bar\nlabels: [Only]\ndata: [1, 2, 3]\nwat: 1\n").unwrap();
        assert_eq!(spec.labels.len(), 3);
        assert!(
            spec.warnings
                .iter()
                .any(|w| w.contains("unknown key `wat`"))
        );
        assert!(
            spec.warnings
                .iter()
                .any(|w| w.contains("labels for 3 values"))
        );
    }

    #[test]
    fn svg_renders_every_kind() {
        for (kind, body) in [
            ("bar", "labels: [A, B]\ndata: [1, 2]\n"),
            ("line", "labels: [A, B]\ndata: [1, 2]\n"),
            ("pie", "labels: [A, B]\ndata: [1, 2]\n"),
            ("doughnut", "labels: [A, B]\ndata: [1, 2]\n"),
            (
                "scatter",
                "series:\n  - title: P\n    data: [[1, 2], [3, 4]]\n",
            ),
        ] {
            let (svg, _, _) = svg_for_code(&format!("type: {kind}\ntitle: T & <x>\n{body}"))
                .unwrap_or_else(|| panic!("{kind} svg"));
            assert!(svg.starts_with("<svg"), "{kind}");
            assert!(svg.contains("T &amp; &lt;x&gt;"), "{kind} escapes title");
            assert!(svg.ends_with("</svg>"), "{kind}");
        }
        assert!(svg_for_code("type: nope\ndata: [1]\n").is_none());
    }

    #[test]
    fn nice_ticks_cover_the_range() {
        let ticks = nice_ticks(0.0, 97.0, 5);
        assert!(ticks.first().copied().unwrap_or(1.0) <= 0.0);
        assert!(ticks.last().copied().unwrap_or(0.0) >= 97.0);
        assert_eq!(format_number(2.50), "2.5");
        assert_eq!(format_number(-3.0), "-3");
    }

    #[test]
    fn colors_parse() {
        assert_eq!(parse_color("#f80").map(|c| c.hex()), Some("#ff8800".into()));
        assert!(parse_color("rgba(255, 0, 0, 0.5)").is_some_and(|c| c.a == 0.5));
        assert!(parse_color("chartreuse-ish").is_none());
    }
}
