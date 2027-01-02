//! Bases: Obsidian `.base` database views over note properties.
//!
//! A `.base` file is YAML: global `filters`, `formulas`, `properties`
//! (display names) and `views` (table / cards / list, each with its own
//! `order`, `sort`, `groupBy`, `limit` and `filters`). This module is
//! the whole feature: a small YAML subset parser/serializer, the
//! Bases expression language (filters and formulas share it), the
//! query over the vault index, and the pane that paints the result.
//!
//! Bezel-first: the table is `ui::table` — display-only columns shared
//! by header and rows, caller-owned sorting — which Wave 3 rejected
//! for *editor* tables (those need cell editing) and which is exactly
//! right here. Header clicks sort via `ui::table::next_sort` semantics
//! (same column flips, a new column starts ascending) and the sort is
//! written back into the view's YAML immediately, like every other
//! view edit in the toolbar (add/delete view, group-by, limit):
//! write-through, no dirty state, no save button to forget.
//!
//! YAML honesty: there is no YAML crate in the workspace, and the
//! frontmatter code deliberately avoids one. The parser below covers
//! the subset Obsidian writes (block maps/lists, flow lists/maps,
//! quoted and plain scalars, block scalars) and the serializer writes
//! canonical YAML back. Unknown keys — top level, per view, per
//! property — survive an edit round-trip with their values intact;
//! comments and original formatting do not. A file outside the subset
//! (anchors, aliases, tabs) opens with the parse error shown and is
//! never overwritten.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use chrono::NaiveDate;
use gpui::{AnyElement, Context, SharedString, Window, div, prelude::*, px};
use theme::{Selection, TextStyle, Theme};
use ui::icons::glyph;
use ui::scroll::{self, Axes};
use ui::stack;
use ui::table::{self, Align, Column, Width};
use ui::tooltip::Tooltip;

use crate::app::NotesApp;
use crate::properties::PropValue;
use crate::shell;

/// The extension (lowercase, no dot) of a base file.
pub(crate) const EXTENSION: &str = "base";

/// True when `path` names a base file (`.base`, any case).
pub(crate) fn is_base_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case(EXTENSION))
}

/// The file name for a new base in a folder whose existing entry names
/// are `taken`: `Untitled.base`, then `Untitled 1.base`, … — Obsidian's
/// naming, as for canvases.
pub(crate) fn new_base_name<'a>(taken: impl IntoIterator<Item = &'a str>) -> String {
    let taken: Vec<String> = taken.into_iter().map(str::to_lowercase).collect();
    let mut n = 0usize;
    loop {
        let name = match n {
            0 => "Untitled.base".to_string(),
            n => format!("Untitled {n}.base"),
        };
        if !taken.contains(&name.to_lowercase()) {
            return name;
        }
        n += 1;
    }
}

/// A fresh base: one table view over every note, name first. Written
/// through the same serializer edits use, so what is on disk is what
/// the parser reads back.
pub(crate) fn default_base_text() -> String {
    BaseFile {
        filters: None,
        formulas: Vec::new(),
        properties: Vec::new(),
        views: vec![View {
            kind: "table".to_string(),
            name: "Table".to_string(),
            order: vec!["file.name".to_string()],
            sort: Vec::new(),
            group_by: None,
            limit: None,
            filters: None,
            extra: Vec::new(),
        }],
        extra: Vec::new(),
    }
    .to_text()
}

// ---- the .base model ---------------------------------------------------

/// One parsed `.base` file. `extra` holds top-level keys this build
/// does not understand, in file order, so an edit never drops them.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct BaseFile {
    pub(crate) filters: Option<Filter>,
    /// `name -> expression`, in file order. Referenced as
    /// `formula.<name>` in `order`, `sort`, `groupBy` and expressions.
    pub(crate) formulas: Vec<(String, String)>,
    /// Property id -> display configuration, in file order.
    pub(crate) properties: Vec<(String, PropConfig)>,
    pub(crate) views: Vec<View>,
    pub(crate) extra: Vec<(String, Yaml)>,
}

/// Display configuration for one property (`properties:` in the file).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PropConfig {
    pub(crate) display_name: Option<String>,
    pub(crate) extra: Vec<(String, Yaml)>,
}

/// One view. `kind` is Obsidian's `type`: `table`, `cards` or `list`
/// render natively; anything else (kanban, map, …) keeps its YAML and
/// paints as a table with an honest note, never silently dropped.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct View {
    pub(crate) kind: String,
    pub(crate) name: String,
    /// Column property ids in display order; empty means "file name
    /// plus every property the matched notes carry".
    pub(crate) order: Vec<String>,
    pub(crate) sort: Vec<SortSpec>,
    pub(crate) group_by: Option<SortSpec>,
    pub(crate) limit: Option<usize>,
    pub(crate) filters: Option<Filter>,
    pub(crate) extra: Vec<(String, Yaml)>,
}

impl View {
    fn new(kind: &str, name: String, order: Vec<String>) -> Self {
        Self {
            kind: kind.to_string(),
            name,
            order,
            sort: Vec::new(),
            group_by: None,
            limit: None,
            filters: None,
            extra: Vec::new(),
        }
    }
}

/// A sort or group-by key: a property id and its direction.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SortSpec {
    pub(crate) property: String,
    pub(crate) ascending: bool,
    pub(crate) extra: Vec<(String, Yaml)>,
}

/// A filter tree. Leaves are expression strings in the Bases
/// expression language; `and`/`or`/`not` combine them, exactly as
/// Obsidian writes them.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Filter {
    Expr(String),
    And(Vec<Filter>),
    Or(Vec<Filter>),
    Not(Box<Filter>),
}

impl BaseFile {
    /// Parse `.base` YAML. An empty file is an empty base with one
    /// default table view (Obsidian creates the file before the first
    /// view lands). Anything unparseable is an error naming the line,
    /// so the app can show it instead of overwriting the file.
    pub(crate) fn parse(text: &str) -> Result<BaseFile, String> {
        if text.trim().is_empty() {
            return Ok(BaseFile {
                views: vec![View::new(
                    "table",
                    "Table".to_string(),
                    vec!["file.name".to_string()],
                )],
                ..BaseFile::default()
            });
        }
        let yaml = parse_yaml(text)?;
        let Yaml::Map(entries) = yaml else {
            return Err("a .base file must be a YAML mapping at the top level".to_string());
        };
        let mut base = BaseFile::default();
        for (key, value) in entries {
            match key.as_str() {
                "filters" => base.filters = Some(filter_from_yaml(&value)?),
                "formulas" => base.formulas = formulas_from_yaml(&value)?,
                "properties" => base.properties = properties_from_yaml(value)?,
                "views" => base.views = views_from_yaml(value)?,
                _ => base.extra.push((key, value)),
            }
        }
        if base.views.is_empty() {
            base.views.push(View::new(
                "table",
                "Table".to_string(),
                vec!["file.name".to_string()],
            ));
        }
        Ok(base)
    }

    /// The file contents to write: canonical YAML, known keys first in
    /// Obsidian's order, unknown keys after them in their file order.
    pub(crate) fn to_text(&self) -> String {
        let mut entries: Vec<(String, Yaml)> = Vec::new();
        if let Some(filters) = &self.filters {
            entries.push(("filters".to_string(), filter_to_yaml(filters)));
        }
        if !self.formulas.is_empty() {
            entries.push((
                "formulas".to_string(),
                Yaml::Map(
                    self.formulas
                        .iter()
                        .map(|(name, expr)| (name.clone(), Yaml::Str(expr.clone())))
                        .collect(),
                ),
            ));
        }
        if !self.properties.is_empty() {
            entries.push((
                "properties".to_string(),
                Yaml::Map(
                    self.properties
                        .iter()
                        .map(|(id, config)| {
                            let mut map: Vec<(String, Yaml)> = Vec::new();
                            if let Some(display) = &config.display_name {
                                map.push(("displayName".to_string(), Yaml::Str(display.clone())));
                            }
                            map.extend(config.extra.iter().cloned());
                            (id.clone(), Yaml::Map(map))
                        })
                        .collect(),
                ),
            ));
        }
        entries.push((
            "views".to_string(),
            Yaml::List(self.views.iter().map(view_to_yaml).collect()),
        ));
        entries.extend(self.extra.iter().cloned());
        let mut text = yaml_to_string(&Yaml::Map(entries));
        text.push('\n');
        text
    }

    /// The heading for a column: the configured `displayName`, else a
    /// prettified property id (`file.name` → `Name`,
    /// `formula.total` → `Total`, `due_date` → `Due date`).
    fn display_name(&self, column: &str) -> String {
        if let Some((_, config)) = self.properties.iter().find(|(id, _)| id == column)
            && let Some(display) = &config.display_name
        {
            return display.clone();
        }
        let bare = column
            .strip_prefix("file.")
            .or_else(|| column.strip_prefix("formula."))
            .or_else(|| column.strip_prefix("note."))
            .unwrap_or(column);
        let spaced = bare.replace(['_', '-'], " ");
        let mut chars = spaced.chars();
        match chars.next() {
            Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
            None => spaced,
        }
    }
}

fn filter_from_yaml(value: &Yaml) -> Result<Filter, String> {
    match value {
        Yaml::Str(expr) => Ok(Filter::Expr(expr.clone())),
        Yaml::List(items) => Ok(Filter::And(
            items
                .iter()
                .map(filter_from_yaml)
                .collect::<Result<_, _>>()?,
        )),
        Yaml::Map(entries) if entries.len() == 1 => {
            let (key, inner) = &entries[0];
            let children = |inner: &Yaml| -> Result<Vec<Filter>, String> {
                match inner {
                    Yaml::List(items) => {
                        items.iter().map(filter_from_yaml).collect::<Result<_, _>>()
                    }
                    other @ (Yaml::Null
                    | Yaml::Bool(_)
                    | Yaml::Num(_)
                    | Yaml::Str(_)
                    | Yaml::Map(_)) => Ok(vec![filter_from_yaml(other)?]),
                }
            };
            match key.as_str() {
                "and" => Ok(Filter::And(children(inner)?)),
                "or" => Ok(Filter::Or(children(inner)?)),
                "not" => {
                    let mut parts = children(inner)?;
                    match parts.len() {
                        1 => Ok(Filter::Not(Box::new(parts.remove(0)))),
                        // Obsidian writes one entry; several read as
                        // "not (a and b …)" rather than failing.
                        _ => Ok(Filter::Not(Box::new(Filter::And(parts)))),
                    }
                }
                other => Err(format!(
                    "unknown filter combinator '{other}' (expected and/or/not)"
                )),
            }
        }
        Yaml::Null | Yaml::Bool(_) | Yaml::Num(_) | Yaml::Map(_) => {
            Err("filters must be an expression or an and/or/not mapping".to_string())
        }
    }
}

fn filter_to_yaml(filter: &Filter) -> Yaml {
    match filter {
        Filter::Expr(expr) => Yaml::Str(expr.clone()),
        Filter::And(parts) => Yaml::Map(vec![(
            "and".to_string(),
            Yaml::List(parts.iter().map(filter_to_yaml).collect()),
        )]),
        Filter::Or(parts) => Yaml::Map(vec![(
            "or".to_string(),
            Yaml::List(parts.iter().map(filter_to_yaml).collect()),
        )]),
        Filter::Not(inner) => Yaml::Map(vec![(
            "not".to_string(),
            Yaml::List(vec![filter_to_yaml(inner)]),
        )]),
    }
}

fn formulas_from_yaml(value: &Yaml) -> Result<Vec<(String, String)>, String> {
    let Yaml::Map(entries) = value else {
        return Err("formulas must be a mapping of name to expression".to_string());
    };
    entries
        .iter()
        .map(|(name, expr)| match expr {
            Yaml::Str(expr) => Ok((name.clone(), expr.clone())),
            Yaml::Num(raw) => Ok((name.clone(), raw.clone())),
            Yaml::Null | Yaml::Bool(_) | Yaml::List(_) | Yaml::Map(_) => {
                Err(format!("formula '{name}' must be an expression string"))
            }
        })
        .collect()
}

fn properties_from_yaml(value: Yaml) -> Result<Vec<(String, PropConfig)>, String> {
    let Yaml::Map(entries) = value else {
        return Err("properties must be a mapping".to_string());
    };
    let mut out = Vec::new();
    for (id, config) in entries {
        let mut parsed = PropConfig::default();
        match config {
            Yaml::Map(fields) => {
                for (key, field) in fields {
                    if key == "displayName" {
                        parsed.display_name = field.as_str().map(str::to_string);
                    } else {
                        parsed.extra.push((key, field));
                    }
                }
            }
            Yaml::Null => {}
            other @ (Yaml::Bool(_) | Yaml::Num(_) | Yaml::Str(_) | Yaml::List(_)) => {
                parsed.extra.push(("value".to_string(), other))
            }
        }
        out.push((id, parsed));
    }
    Ok(out)
}

fn views_from_yaml(value: Yaml) -> Result<Vec<View>, String> {
    let Yaml::List(items) = value else {
        return Err("views must be a list".to_string());
    };
    let mut views = Vec::new();
    for item in items {
        let Yaml::Map(entries) = item else {
            return Err("each view must be a mapping".to_string());
        };
        let mut view = View::new("table", "Table".to_string(), Vec::new());
        for (key, field) in entries {
            match key.as_str() {
                "type" => {
                    if let Some(kind) = field.as_str() {
                        view.kind = kind.to_string();
                    }
                }
                "name" => {
                    if let Some(name) = field.as_str() {
                        view.name = name.to_string();
                    }
                }
                "order" => view.order = string_list(&field),
                "sort" => view.sort = sort_list(&field)?,
                "groupBy" => view.group_by = Some(sort_spec(&field)?),
                "limit" => view.limit = field.as_usize(),
                "filters" => view.filters = Some(filter_from_yaml(&field)?),
                _ => view.extra.push((key, field)),
            }
        }
        views.push(view);
    }
    Ok(views)
}

fn view_to_yaml(view: &View) -> Yaml {
    let mut entries: Vec<(String, Yaml)> = vec![
        ("type".to_string(), Yaml::Str(view.kind.clone())),
        ("name".to_string(), Yaml::Str(view.name.clone())),
    ];
    if let Some(filters) = &view.filters {
        entries.push(("filters".to_string(), filter_to_yaml(filters)));
    }
    if !view.order.is_empty() {
        entries.push((
            "order".to_string(),
            Yaml::List(view.order.iter().cloned().map(Yaml::Str).collect()),
        ));
    }
    if !view.sort.is_empty() {
        entries.push((
            "sort".to_string(),
            Yaml::List(view.sort.iter().map(sort_spec_to_yaml).collect()),
        ));
    }
    if let Some(group_by) = &view.group_by {
        entries.push(("groupBy".to_string(), sort_spec_to_yaml(group_by)));
    }
    if let Some(limit) = view.limit {
        entries.push(("limit".to_string(), Yaml::Num(limit.to_string())));
    }
    entries.extend(view.extra.iter().cloned());
    Yaml::Map(entries)
}

fn sort_spec_to_yaml(spec: &SortSpec) -> Yaml {
    let mut entries = vec![
        ("property".to_string(), Yaml::Str(spec.property.clone())),
        (
            "direction".to_string(),
            Yaml::Str(if spec.ascending { "ASC" } else { "DESC" }.to_string()),
        ),
    ];
    entries.extend(spec.extra.iter().cloned());
    Yaml::Map(entries)
}

fn string_list(value: &Yaml) -> Vec<String> {
    match value {
        Yaml::List(items) => items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_string))
            .collect(),
        Yaml::Str(single) => vec![single.clone()],
        Yaml::Null | Yaml::Bool(_) | Yaml::Num(_) | Yaml::Map(_) => Vec::new(),
    }
}

fn sort_list(value: &Yaml) -> Result<Vec<SortSpec>, String> {
    match value {
        Yaml::List(items) => items.iter().map(sort_spec).collect(),
        other @ (Yaml::Null | Yaml::Bool(_) | Yaml::Num(_) | Yaml::Str(_) | Yaml::Map(_)) => {
            Ok(vec![sort_spec(other)?])
        }
    }
}

fn sort_spec(value: &Yaml) -> Result<SortSpec, String> {
    match value {
        Yaml::Str(property) => Ok(SortSpec {
            property: property.clone(),
            ascending: true,
            extra: Vec::new(),
        }),
        Yaml::Map(entries) => {
            let mut spec = SortSpec {
                property: String::new(),
                ascending: true,
                extra: Vec::new(),
            };
            for (key, field) in entries {
                match key.as_str() {
                    "property" => {
                        spec.property = field.as_str().unwrap_or_default().to_string();
                    }
                    "direction" => {
                        spec.ascending = !field
                            .as_str()
                            .is_some_and(|d| d.eq_ignore_ascii_case("DESC"));
                    }
                    _ => spec.extra.push((key.clone(), field.clone())),
                }
            }
            if spec.property.is_empty() {
                return Err("a sort/groupBy entry needs a property".to_string());
            }
            Ok(spec)
        }
        Yaml::Null | Yaml::Bool(_) | Yaml::Num(_) | Yaml::List(_) => {
            Err("sort/groupBy entries must be mappings".to_string())
        }
    }
}

// ---- YAML subset --------------------------------------------------------
//
// Block maps/lists by indentation, flow lists/maps, plain / single- /
// double-quoted scalars, literal and folded block scalars, comments.
// No anchors, aliases, tags or multi-document files: those error with
// the line named rather than parsing wrong.

/// A YAML value. Numbers keep their source text so an untouched value
/// round-trips exactly; maps keep insertion order.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Yaml {
    Null,
    Bool(bool),
    Num(String),
    Str(String),
    List(Vec<Yaml>),
    Map(Vec<(String, Yaml)>),
}

impl Yaml {
    fn as_str(&self) -> Option<&str> {
        match self {
            Yaml::Str(text) | Yaml::Num(text) => Some(text),
            Yaml::Bool(value) => Some(if *value { "true" } else { "false" }),
            Yaml::Null | Yaml::List(_) | Yaml::Map(_) => None,
        }
    }

    fn as_usize(&self) -> Option<usize> {
        self.as_str()?.trim().parse::<f64>().ok().and_then(|n| {
            if n >= 0.0 && n.fract() == 0.0 {
                Some(n as usize)
            } else {
                None
            }
        })
    }
}

#[derive(Clone)]
struct Line {
    indent: usize,
    text: String,
    number: usize,
}

fn parse_yaml(source: &str) -> Result<Yaml, String> {
    let mut lines: Vec<Line> = Vec::new();
    for (index, raw) in source.lines().enumerate() {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        if raw.contains('\t') && raw.trim_start().starts_with('\t') {
            return Err(format!(
                "line {}: tab indentation is not supported in .base YAML",
                index + 1
            ));
        }
        let indent = raw.len() - raw.trim_start_matches(' ').len();
        let text = raw[indent..].trim_end().to_string();
        if text.is_empty() || text.starts_with('#') || text == "---" || text == "..." {
            continue;
        }
        lines.push(Line {
            indent,
            text,
            number: index + 1,
        });
    }
    if lines.is_empty() {
        return Ok(Yaml::Map(Vec::new()));
    }
    let mut parser = YamlParser { lines, at: 0 };
    let value = parser.block(0)?;
    if let Some(line) = parser.lines.get(parser.at) {
        return Err(format!(
            "line {}: unexpected content '{}'",
            line.number, line.text
        ));
    }
    Ok(value)
}

struct YamlParser {
    lines: Vec<Line>,
    at: usize,
}

impl YamlParser {
    fn peek(&self) -> Option<&Line> {
        self.lines.get(self.at)
    }

    /// Parse a block whose lines are indented at least `min_indent`.
    fn block(&mut self, min_indent: usize) -> Result<Yaml, String> {
        let Some(line) = self.peek() else {
            return Ok(Yaml::Null);
        };
        if line.indent < min_indent {
            return Ok(Yaml::Null);
        }
        let indent = line.indent;
        if is_list_item(&line.text) {
            self.list(indent)
        } else if split_key(&line.text).is_some() {
            self.map(indent)
        } else {
            // A plain scalar, possibly folded over more-indented lines.
            let first = line.text.clone();
            self.at += 1;
            let mut text = first;
            while let Some(next) = self.peek() {
                if next.indent <= indent || split_key(&next.text).is_some() {
                    break;
                }
                text.push(' ');
                text.push_str(next.text.trim());
                self.at += 1;
            }
            scalar(&text)
        }
    }

    fn map(&mut self, indent: usize) -> Result<Yaml, String> {
        let mut entries: Vec<(String, Yaml)> = Vec::new();
        while let Some(line) = self.peek() {
            if line.indent != indent {
                break;
            }
            let Some((key, rest)) = split_key(&line.text) else {
                break;
            };
            let number = line.number;
            self.at += 1;
            let value = self.value_after_key(rest.trim(), indent, number)?;
            entries.push((key, value));
        }
        Ok(Yaml::Map(entries))
    }

    /// The value after `key:` — inline, a block scalar, a nested block,
    /// or null when nothing follows at a deeper indent. A block list
    /// may sit at the *same* indent as its key (YAML allows it and
    /// Obsidian occasionally writes it).
    fn value_after_key(
        &mut self,
        rest: &str,
        indent: usize,
        number: usize,
    ) -> Result<Yaml, String> {
        if rest == "|"
            || rest == ">"
            || rest == "|-"
            || rest == ">-"
            || rest == "|+"
            || rest == ">+"
        {
            return Ok(Yaml::Str(self.block_scalar(indent, rest.starts_with('>'))));
        }
        if !rest.is_empty() {
            return scalar(rest).map_err(|error| format!("line {number}: {error}"));
        }
        match self.peek() {
            Some(next) if next.indent > indent => self.block(indent + 1),
            Some(next) if next.indent == indent && is_list_item(&next.text) => self.list(indent),
            _ => Ok(Yaml::Null),
        }
    }

    fn block_scalar(&mut self, indent: usize, folded: bool) -> String {
        let mut parts: Vec<String> = Vec::new();
        let mut block_indent: Option<usize> = None;
        while let Some(line) = self.peek() {
            if line.indent <= indent {
                break;
            }
            let base = *block_indent.get_or_insert(line.indent);
            let pad = " ".repeat(line.indent.saturating_sub(base));
            parts.push(format!("{pad}{}", line.text));
            self.at += 1;
        }
        if folded {
            parts.join(" ")
        } else {
            let mut text = parts.join("\n");
            if !text.is_empty() {
                text.push('\n');
            }
            text
        }
    }

    fn list(&mut self, indent: usize) -> Result<Yaml, String> {
        let mut items = Vec::new();
        while let Some(line) = self.peek() {
            if line.indent != indent || !is_list_item(&line.text) {
                break;
            }
            let rest = line.text[1..].trim_start().to_string();
            let number = line.number;
            if rest.is_empty() {
                self.at += 1;
                let value = match self.peek() {
                    Some(next) if next.indent > indent => self.block(indent + 1)?,
                    _ => Yaml::Null,
                };
                items.push(value);
            } else if split_key(&rest).is_some() || is_list_item(&rest) {
                // `- type: table` with the map's other keys indented
                // under it: rewrite the dash line as a virtual line at
                // the content indent and parse the block from there.
                let content_indent = indent + 2;
                self.lines[self.at] = Line {
                    indent: content_indent,
                    text: rest,
                    number,
                };
                items.push(self.block(content_indent)?);
            } else {
                self.at += 1;
                items.push(scalar(&rest).map_err(|error| format!("line {number}: {error}"))?);
            }
        }
        Ok(Yaml::List(items))
    }
}

fn is_list_item(text: &str) -> bool {
    text == "-" || text.starts_with("- ")
}

/// Split `key: rest` / `key:` at the first colon outside quotes and
/// flow brackets that is followed by a space or end of line. Keys with
/// expression punctuation are not keys, so a filter leaf like
/// `a ? b : c` stays a scalar.
fn split_key(text: &str) -> Option<(String, String)> {
    if let Some(quote) = text.chars().next().filter(|c| *c == '"' || *c == '\'') {
        let rest = &text[quote.len_utf8()..];
        let end = rest.find(quote)?;
        let after = rest[end + quote.len_utf8()..].strip_prefix(':')?;
        if after.is_empty() || after.starts_with(' ') {
            let key = unquote_yaml(&text[..end + 2 * quote.len_utf8()])?;
            return Some((key, after.trim_start().to_string()));
        }
        return None;
    }
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    for (index, ch) in text.char_indices() {
        match quote {
            Some(open) => {
                if ch == open {
                    quote = None;
                }
            }
            None => match ch {
                '"' | '\'' => quote = Some(ch),
                '[' | '{' | '(' => depth += 1,
                ']' | '}' | ')' => depth -= 1,
                ':' if depth == 0 => {
                    let after = &text[index + 1..];
                    if after.is_empty() || after.starts_with(' ') {
                        let key = text[..index].trim();
                        if key.is_empty()
                            || key.contains([
                                '?', '=', '<', '>', '(', ')', '!', '&', '*', '|', '%', '@', '`',
                                '#',
                            ])
                        {
                            return None;
                        }
                        return Some((key.to_string(), after.trim_start().to_string()));
                    }
                }
                _ => {}
            },
        }
    }
    None
}

/// One scalar or flow value: quoted, flow list/map, bool, null,
/// number, or plain string (trailing ` # comment` stripped).
fn scalar(text: &str) -> Result<Yaml, String> {
    let text = text.trim();
    if text.starts_with('&') || text.starts_with('*') || text.starts_with('!') {
        return Err("anchors, aliases and tags are not supported in .base YAML".to_string());
    }
    if text.starts_with('[') || text.starts_with('{') {
        return flow(text);
    }
    if text.starts_with('"') || text.starts_with('\'') {
        return unquote_yaml(text)
            .map(Yaml::Str)
            .ok_or_else(|| format!("unterminated quoted string: {text}"));
    }
    let plain = strip_comment(text).trim();
    Ok(match plain {
        "" | "~" | "null" | "Null" | "NULL" => Yaml::Null,
        "true" | "True" | "TRUE" => Yaml::Bool(true),
        "false" | "False" | "FALSE" => Yaml::Bool(false),
        _ if is_yaml_number(plain) => Yaml::Num(plain.to_string()),
        _ => Yaml::Str(plain.to_string()),
    })
}

fn strip_comment(text: &str) -> &str {
    let mut quote: Option<char> = None;
    for (index, ch) in text.char_indices() {
        match quote {
            Some(open) => {
                if ch == open {
                    quote = None;
                }
            }
            None => match ch {
                '"' | '\'' => quote = Some(ch),
                '#' if index == 0 || text[..index].ends_with(' ') => {
                    return text[..index].trim_end();
                }
                _ => {}
            },
        }
    }
    text
}

fn is_yaml_number(text: &str) -> bool {
    let body = text.strip_prefix(['-', '+']).unwrap_or(text);
    !body.is_empty()
        && body
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.' || c == 'e' || c == 'E' || c == '-' || c == '+')
        && body.chars().next().is_some_and(|c| c.is_ascii_digit())
        && text.parse::<f64>().is_ok()
}

fn unquote_yaml(text: &str) -> Option<String> {
    let text = strip_comment(text.trim()).trim();
    if let Some(inner) = text.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
        let mut out = String::new();
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.next()? {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    other => {
                        out.push('\\');
                        out.push(other);
                    }
                }
            } else {
                out.push(ch);
            }
        }
        return Some(out);
    }
    if let Some(inner) = text.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')) {
        return Some(inner.replace("''", "'"));
    }
    None
}

/// Flow values: `[a, b]`, `{k: v, …}`, nested, quoted items kept whole.
fn flow(text: &str) -> Result<Yaml, String> {
    let text = strip_comment(text.trim()).trim();
    if let Some(inner) = text.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
        let mut items = Vec::new();
        for part in split_flow(inner) {
            if !part.trim().is_empty() {
                items.push(scalar(part.trim())?);
            }
        }
        return Ok(Yaml::List(items));
    }
    if let Some(inner) = text.strip_prefix('{').and_then(|t| t.strip_suffix('}')) {
        let mut entries = Vec::new();
        for part in split_flow(inner) {
            if part.trim().is_empty() {
                continue;
            }
            let (key, rest) = split_key(part.trim())
                .ok_or_else(|| format!("bad flow mapping entry: {}", part.trim()))?;
            entries.push((key, scalar(rest.trim())?));
        }
        return Ok(Yaml::Map(entries));
    }
    Err(format!("unterminated flow value: {text}"))
}

fn split_flow(inner: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut chars = inner.chars().peekable();
    while let Some(ch) = chars.next() {
        match quote {
            Some(open) => {
                current.push(ch);
                if ch == open {
                    if open == '\'' && chars.peek() == Some(&'\'') {
                        current.push(chars.next().unwrap_or('\''));
                    } else {
                        quote = None;
                    }
                }
            }
            None => match ch {
                '"' | '\'' => {
                    quote = Some(ch);
                    current.push(ch);
                }
                '[' | '{' | '(' => {
                    depth += 1;
                    current.push(ch);
                }
                ']' | '}' | ')' => {
                    depth -= 1;
                    current.push(ch);
                }
                ',' if depth == 0 => {
                    parts.push(std::mem::take(&mut current));
                }
                _ => current.push(ch),
            },
        }
    }
    if !current.trim().is_empty() || !parts.is_empty() {
        parts.push(current);
    }
    parts
}

fn yaml_to_string(value: &Yaml) -> String {
    let mut out = String::new();
    write_yaml(&mut out, value, 0, true);
    out.trim_end().to_string()
}

fn write_yaml(out: &mut String, value: &Yaml, indent: usize, top: bool) {
    let pad = "  ".repeat(indent);
    match value {
        Yaml::Map(entries) => {
            if entries.is_empty() {
                out.push_str("{}\n");
                return;
            }
            for (key, field) in entries {
                out.push_str(&pad);
                out.push_str(&yaml_key(key));
                out.push(':');
                write_yaml_value(out, field, indent);
            }
        }
        Yaml::List(items) => {
            if items.is_empty() {
                out.push_str("[]\n");
                return;
            }
            for item in items {
                match item {
                    Yaml::Map(entries) if !entries.is_empty() => {
                        // `- key: value` with the rest aligned under it.
                        let mut first = true;
                        for (key, field) in entries {
                            if first {
                                out.push_str(&pad);
                                out.push_str("- ");
                                first = false;
                            } else {
                                out.push_str(&pad);
                                out.push_str("  ");
                            }
                            out.push_str(&yaml_key(key));
                            out.push(':');
                            write_yaml_value(out, field, indent + 1);
                        }
                    }
                    Yaml::List(_) => {
                        out.push_str(&pad);
                        out.push_str("-\n");
                        write_yaml(out, item, indent + 1, false);
                    }
                    Yaml::Null | Yaml::Bool(_) | Yaml::Num(_) | Yaml::Str(_) | Yaml::Map(_) => {
                        out.push_str(&pad);
                        out.push_str("- ");
                        out.push_str(&yaml_scalar(item));
                        out.push('\n');
                    }
                }
            }
        }
        Yaml::Null | Yaml::Bool(_) | Yaml::Num(_) | Yaml::Str(_) => {
            if !top {
                out.push_str(&pad);
            }
            out.push_str(&yaml_scalar(value));
            out.push('\n');
        }
    }
}

/// The part after `key:` — inline for scalars and empty collections, a
/// nested block otherwise.
fn write_yaml_value(out: &mut String, value: &Yaml, indent: usize) {
    match value {
        Yaml::Map(entries) if !entries.is_empty() => {
            out.push('\n');
            write_yaml(out, value, indent + 1, false);
        }
        Yaml::List(items) if !items.is_empty() => {
            out.push('\n');
            write_yaml(out, value, indent + 1, false);
        }
        Yaml::Null | Yaml::Bool(_) | Yaml::Num(_) | Yaml::Str(_) | Yaml::List(_) | Yaml::Map(_) => {
            out.push(' ');
            out.push_str(&yaml_scalar(value));
            out.push('\n');
        }
    }
}

fn yaml_scalar(value: &Yaml) -> String {
    match value {
        Yaml::Null => "null".to_string(),
        Yaml::Bool(flag) => flag.to_string(),
        Yaml::Num(raw) => raw.clone(),
        Yaml::Str(text) => yaml_string(text),
        Yaml::List(items) if items.is_empty() => "[]".to_string(),
        Yaml::Map(entries) if entries.is_empty() => "{}".to_string(),
        // Non-empty collections never reach here (write_yaml_value
        // blocks them out); keep a valid fallback regardless.
        Yaml::List(_) => "[]".to_string(),
        Yaml::Map(_) => "{}".to_string(),
    }
}

fn yaml_key(key: &str) -> String {
    if key.is_empty()
        || key.starts_with([
            '-', '?', ':', ',', '[', ']', '{', '}', '#', '&', '*', '!', '|', '>', '\'', '"', '%',
            '@', '`', ' ',
        ])
        || key.contains(": ")
        || key.ends_with(':')
        || key.contains(['\n', '\r', '\t'])
    {
        yaml_string(key)
    } else {
        key.to_string()
    }
}

/// A string as YAML: plain when it reads back as itself, double-quoted
/// otherwise. Filter expressions stay plain when they can (Obsidian
/// quotes them; both read the same), which keeps diffs readable.
fn yaml_string(text: &str) -> String {
    let needs_quotes = text.is_empty()
        || text.trim() != text
        || matches!(
            text,
            "true" | "false" | "null" | "~" | "True" | "False" | "Null"
        )
        || is_yaml_number(text)
        || text.starts_with([
            '-', '?', ':', ',', '[', ']', '{', '}', '#', '&', '*', '!', '|', '>', '\'', '"', '%',
            '@', '`',
        ])
        || text.contains(": ")
        || text.contains(" #")
        || text.ends_with(':')
        || text.contains(['\n', '\r', '\t']);
    if !needs_quotes {
        return text.to_string();
    }
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

// ---- values -------------------------------------------------------------

/// A cell / expression value. Dates are dates (frontmatter `date`
/// properties and `date(…)`), so sorting and subtraction behave.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Value {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Date(NaiveDate),
    List(Vec<Value>),
}

impl Value {
    /// What a cell shows. Numbers drop a trailing `.0`; lists join.
    pub(crate) fn display(&self) -> String {
        match self {
            Value::Null => String::new(),
            Value::Bool(flag) => flag.to_string(),
            Value::Num(number) => format_number(*number),
            Value::Str(text) => text.clone(),
            Value::Date(date) => date.format("%Y-%m-%d").to_string(),
            Value::List(items) => items
                .iter()
                .map(Value::display)
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join(", "),
        }
    }

    fn truthy(&self) -> bool {
        match self {
            Value::Null => false,
            Value::Bool(flag) => *flag,
            Value::Num(number) => *number != 0.0,
            Value::Str(text) => !text.is_empty(),
            Value::Date(_) => true,
            Value::List(items) => !items.is_empty(),
        }
    }

    fn as_number(&self) -> Option<f64> {
        match self {
            Value::Num(number) => Some(*number),
            Value::Str(text) => text.trim().parse().ok(),
            Value::Bool(flag) => Some(if *flag { 1.0 } else { 0.0 }),
            Value::Null | Value::Date(_) | Value::List(_) => None,
        }
    }

    fn as_date(&self) -> Option<NaiveDate> {
        match self {
            Value::Date(date) => Some(*date),
            Value::Str(text) => parse_date(text.trim()),
            Value::Null | Value::Bool(_) | Value::Num(_) | Value::List(_) => None,
        }
    }
}

fn format_number(number: f64) -> String {
    if number.fract() == 0.0 && number.abs() < 1e15 {
        format!("{}", number as i64)
    } else {
        let text = format!("{number:.4}");
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

fn parse_date(text: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .ok()
        .or_else(|| {
            chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S")
                .ok()
                .map(|dt| dt.date())
        })
        .or_else(|| {
            chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M")
                .ok()
                .map(|dt| dt.date())
        })
}

fn value_from_prop(value: &PropValue) -> Value {
    match value {
        PropValue::Text(text) | PropValue::Raw(text) => Value::Str(text.clone()),
        PropValue::Number(raw) => raw
            .trim()
            .parse::<f64>()
            .map(Value::Num)
            .unwrap_or_else(|_| Value::Str(raw.clone())),
        PropValue::Bool(flag) => Value::Bool(*flag),
        PropValue::Date(raw) => parse_date(raw.trim())
            .map(Value::Date)
            .unwrap_or_else(|| Value::Str(raw.clone())),
        PropValue::List(items) | PropValue::Tags(items) => {
            Value::List(items.iter().cloned().map(Value::Str).collect())
        }
        PropValue::Empty => Value::Null,
    }
}

/// Compare two values for sorting/grouping: nulls last, then numbers,
/// dates, booleans and case-insensitive strings in type order.
fn compare_values(a: &Value, b: &Value) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    fn rank(value: &Value) -> u8 {
        match value {
            Value::Num(_) => 0,
            Value::Date(_) => 1,
            Value::Bool(_) => 2,
            Value::Str(_) => 3,
            Value::List(_) => 4,
            Value::Null => 5,
        }
    }
    match (a, b) {
        (Value::Num(x), Value::Num(y)) => x.partial_cmp(y).unwrap_or(Ordering::Equal),
        (Value::Date(x), Value::Date(y)) => x.cmp(y),
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        _ => rank(a)
            .cmp(&rank(b))
            .then_with(|| a.display().to_lowercase().cmp(&b.display().to_lowercase())),
    }
}

/// Equality with the coercions Bases users expect: a date property
/// equals its `"2026-01-01"` string, a number equals its numeric
/// string, lists compare element-wise. Strings are exact.
fn values_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::List(xs), Value::List(ys)) => {
            xs.len() == ys.len() && xs.iter().zip(ys).all(|(x, y)| values_equal(x, y))
        }
        _ => {
            if let (Some(x), Some(y)) = (a.as_date(), b.as_date())
                && (matches!(a, Value::Date(_)) || matches!(b, Value::Date(_)))
            {
                return x == y;
            }
            if let (Some(x), Some(y)) = (a.as_number(), b.as_number())
                && (matches!(a, Value::Num(_)) || matches!(b, Value::Num(_)))
            {
                return x == y;
            }
            a == b
        }
    }
}

// ---- one note, as a row -------------------------------------------------

/// Everything a base can see about one note: identity, file facts,
/// tags/links from the index, and frontmatter properties.
#[derive(Clone, Debug)]
pub(crate) struct NoteRow {
    pub(crate) path: PathBuf,
    pub(crate) title: String,
    /// Vault-relative path with forward slashes (`Books/Dune.md`).
    pub(crate) rel_path: String,
    /// Vault-relative folder (`Books`, empty at the root).
    pub(crate) folder: String,
    pub(crate) tags: Vec<String>,
    pub(crate) links: Vec<String>,
    pub(crate) aliases: Vec<String>,
    pub(crate) props: Vec<(String, Value)>,
    pub(crate) size: Option<f64>,
    pub(crate) ctime: Option<NaiveDate>,
    pub(crate) mtime: Option<NaiveDate>,
}

impl NoteRow {
    fn prop(&self, name: &str) -> Value {
        self.props
            .iter()
            .find(|(key, _)| key == name)
            .or_else(|| {
                self.props
                    .iter()
                    .find(|(key, _)| key.eq_ignore_ascii_case(name))
            })
            .map(|(_, value)| value.clone())
            .unwrap_or(Value::Null)
    }

    fn has_prop(&self, name: &str) -> bool {
        self.props
            .iter()
            .any(|(key, _)| key.eq_ignore_ascii_case(name))
    }

    fn has_tag(&self, wanted: &str) -> bool {
        let wanted = wanted.trim_start_matches('#');
        self.tags.iter().any(|tag| {
            tag.eq_ignore_ascii_case(wanted)
                || tag
                    .to_lowercase()
                    .starts_with(&format!("{}/", wanted.to_lowercase()))
        })
    }

    fn in_folder(&self, wanted: &str) -> bool {
        let wanted = wanted.trim_matches('/');
        if wanted.is_empty() {
            return self.folder.is_empty();
        }
        self.folder == wanted
            || self
                .folder
                .to_lowercase()
                .starts_with(&format!("{}/", wanted.to_lowercase()))
            || self.folder.eq_ignore_ascii_case(wanted)
    }
}

// ---- expressions --------------------------------------------------------
//
// The Bases expression language, lite: literals, property / file.* /
// formula.* references, arithmetic, comparison, logic, ternary,
// method calls on file/strings/lists/dates, and the common global
// functions. Unknown names are errors the pane surfaces, never a
// silent blank that looks like data.

#[derive(Clone, Debug, PartialEq)]
enum Expr {
    Literal(Value),
    /// A dotted reference: `status`, `note.status`, `file.name`,
    /// `formula.total`.
    Ref(Vec<String>),
    Not(Box<Expr>),
    Neg(Box<Expr>),
    Binary(Box<Expr>, Op, Box<Expr>),
    Ternary(Box<Expr>, Box<Expr>, Box<Expr>),
    /// `receiver.method(args)`; the receiver is a reference chain or a
    /// parenthesised expression.
    Method(Box<Expr>, String, Vec<Expr>),
    /// `name(args)` — a global function.
    Call(String, Vec<Expr>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Eq,
    NotEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    And,
    Or,
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Num(f64),
    Str(String),
    Ident(String),
    Symbol(&'static str),
}

fn tokenize(source: &str) -> Result<Vec<Token>, String> {
    let chars: Vec<char> = source.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch.is_whitespace() {
            i += 1;
            continue;
        }
        if ch == '"' || ch == '\'' {
            let quote = ch;
            let mut text = String::new();
            i += 1;
            let mut closed = false;
            while i < chars.len() {
                let c = chars[i];
                if c == '\\' && i + 1 < chars.len() {
                    i += 1;
                    text.push(match chars[i] {
                        'n' => '\n',
                        't' => '\t',
                        other => other,
                    });
                    i += 1;
                } else if c == quote {
                    closed = true;
                    i += 1;
                    break;
                } else {
                    text.push(c);
                    i += 1;
                }
            }
            if !closed {
                return Err(format!("unterminated string in expression: {source}"));
            }
            tokens.push(Token::Str(text));
            continue;
        }
        if ch.is_ascii_digit()
            || (ch == '.' && chars.get(i + 1).is_some_and(|c| c.is_ascii_digit()))
        {
            let start = i;
            let mut seen_dot = false;
            while i < chars.len() && (chars[i].is_ascii_digit() || (chars[i] == '.' && !seen_dot)) {
                if chars[i] == '.' {
                    seen_dot = true;
                }
                i += 1;
            }
            let text: String = chars[start..i].iter().collect();
            let number = text
                .parse::<f64>()
                .map_err(|_| format!("bad number '{text}'"))?;
            tokens.push(Token::Num(number));
            continue;
        }
        if ch.is_alphabetic() || ch == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            tokens.push(Token::Ident(chars[start..i].iter().collect()));
            continue;
        }
        let two: String = chars[i..usize::min(i + 2, chars.len())].iter().collect();
        let symbol = match two.as_str() {
            "==" => Some("=="),
            "!=" => Some("!="),
            ">=" => Some(">="),
            "<=" => Some("<="),
            "&&" => Some("&&"),
            "||" => Some("||"),
            _ => match ch {
                '+' => Some("+"),
                '-' => Some("-"),
                '*' => Some("*"),
                '/' => Some("/"),
                '%' => Some("%"),
                '>' => Some(">"),
                '<' => Some("<"),
                '!' => Some("!"),
                '(' => Some("("),
                ')' => Some(")"),
                ',' => Some(","),
                '.' => Some("."),
                '?' => Some("?"),
                ':' => Some(":"),
                _ => None,
            },
        };
        match symbol {
            Some(symbol) => {
                i += symbol.len();
                tokens.push(Token::Symbol(symbol));
            }
            None => {
                return Err(format!(
                    "unexpected character '{ch}' in expression: {source}"
                ));
            }
        }
    }
    Ok(tokens)
}

struct ExprParser {
    tokens: Vec<Token>,
    at: usize,
    source: String,
}

fn parse_expr(source: &str) -> Result<Expr, String> {
    let mut parser = ExprParser {
        tokens: tokenize(source)?,
        at: 0,
        source: source.to_string(),
    };
    let expr = parser.ternary()?;
    if parser.at < parser.tokens.len() {
        return Err(format!("trailing input in expression: {source}"));
    }
    Ok(expr)
}

impl ExprParser {
    fn peek_symbol(&self, symbol: &str) -> bool {
        matches!(self.tokens.get(self.at), Some(Token::Symbol(s)) if *s == symbol)
    }

    fn eat_symbol(&mut self, symbol: &str) -> bool {
        if self.peek_symbol(symbol) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn expect_symbol(&mut self, symbol: &str) -> Result<(), String> {
        if self.eat_symbol(symbol) {
            Ok(())
        } else {
            Err(format!(
                "expected '{symbol}' in expression: {}",
                self.source
            ))
        }
    }

    fn ternary(&mut self) -> Result<Expr, String> {
        let condition = self.or()?;
        if self.eat_symbol("?") {
            let then = self.ternary()?;
            self.expect_symbol(":")?;
            let otherwise = self.ternary()?;
            return Ok(Expr::Ternary(
                Box::new(condition),
                Box::new(then),
                Box::new(otherwise),
            ));
        }
        Ok(condition)
    }

    fn or(&mut self) -> Result<Expr, String> {
        let mut left = self.and()?;
        while self.eat_symbol("||") {
            let right = self.and()?;
            left = Expr::Binary(Box::new(left), Op::Or, Box::new(right));
        }
        Ok(left)
    }

    fn and(&mut self) -> Result<Expr, String> {
        let mut left = self.comparison()?;
        while self.eat_symbol("&&") {
            let right = self.comparison()?;
            left = Expr::Binary(Box::new(left), Op::And, Box::new(right));
        }
        Ok(left)
    }

    fn comparison(&mut self) -> Result<Expr, String> {
        let left = self.additive()?;
        for (symbol, op) in [
            ("==", Op::Eq),
            ("!=", Op::NotEq),
            (">=", Op::GtEq),
            ("<=", Op::LtEq),
            (">", Op::Gt),
            ("<", Op::Lt),
        ] {
            if self.eat_symbol(symbol) {
                let right = self.additive()?;
                return Ok(Expr::Binary(Box::new(left), op, Box::new(right)));
            }
        }
        Ok(left)
    }

    fn additive(&mut self) -> Result<Expr, String> {
        let mut left = self.multiplicative()?;
        loop {
            let op = if self.eat_symbol("+") {
                Op::Add
            } else if self.eat_symbol("-") {
                Op::Sub
            } else {
                break;
            };
            let right = self.multiplicative()?;
            left = Expr::Binary(Box::new(left), op, Box::new(right));
        }
        Ok(left)
    }

    fn multiplicative(&mut self) -> Result<Expr, String> {
        let mut left = self.unary()?;
        loop {
            let op = if self.eat_symbol("*") {
                Op::Mul
            } else if self.eat_symbol("/") {
                Op::Div
            } else if self.eat_symbol("%") {
                Op::Mod
            } else {
                break;
            };
            let right = self.unary()?;
            left = Expr::Binary(Box::new(left), op, Box::new(right));
        }
        Ok(left)
    }

    fn unary(&mut self) -> Result<Expr, String> {
        if self.eat_symbol("!") {
            return Ok(Expr::Not(Box::new(self.unary()?)));
        }
        if self.eat_symbol("-") {
            return Ok(Expr::Neg(Box::new(self.unary()?)));
        }
        self.postfix()
    }

    /// Primary plus `.method(args)` chains. A dotted reference that is
    /// not a call stays a `Ref`; `file.hasTag("x")` becomes a Method
    /// whose receiver is `Ref(["file"])`.
    fn postfix(&mut self) -> Result<Expr, String> {
        let mut expr = self.primary()?;
        loop {
            if !self.peek_symbol(".") {
                break;
            }
            // Look ahead: `.name(` is a method call, `.name` extends a
            // reference (or is a property access on a value).
            let name = match self.tokens.get(self.at + 1) {
                Some(Token::Ident(name)) => name.clone(),
                _ => break,
            };
            let is_call = matches!(self.tokens.get(self.at + 2), Some(Token::Symbol("(")));
            self.at += 2;
            if is_call {
                let args = self.arguments()?;
                expr = Expr::Method(Box::new(expr), name, args);
            } else if let Expr::Ref(parts) = &mut expr {
                parts.push(name);
            } else {
                expr = Expr::Method(Box::new(expr), name, Vec::new());
            }
        }
        Ok(expr)
    }

    fn arguments(&mut self) -> Result<Vec<Expr>, String> {
        self.expect_symbol("(")?;
        let mut args = Vec::new();
        if self.eat_symbol(")") {
            return Ok(args);
        }
        loop {
            args.push(self.ternary()?);
            if self.eat_symbol(")") {
                break;
            }
            self.expect_symbol(",")?;
        }
        Ok(args)
    }

    fn primary(&mut self) -> Result<Expr, String> {
        match self.tokens.get(self.at).cloned() {
            Some(Token::Num(number)) => {
                self.at += 1;
                Ok(Expr::Literal(Value::Num(number)))
            }
            Some(Token::Str(text)) => {
                self.at += 1;
                Ok(Expr::Literal(Value::Str(text)))
            }
            Some(Token::Ident(name)) => {
                self.at += 1;
                match name.as_str() {
                    "true" => Ok(Expr::Literal(Value::Bool(true))),
                    "false" => Ok(Expr::Literal(Value::Bool(false))),
                    "null" => Ok(Expr::Literal(Value::Null)),
                    _ if self.peek_symbol("(") => {
                        let args = self.arguments()?;
                        Ok(Expr::Call(name, args))
                    }
                    _ => Ok(Expr::Ref(vec![name])),
                }
            }
            Some(Token::Symbol("(")) => {
                self.at += 1;
                let expr = self.ternary()?;
                self.expect_symbol(")")?;
                Ok(expr)
            }
            _ => Err(format!("unexpected end of expression: {}", self.source)),
        }
    }
}

/// Evaluation context: the note, the base's formulas (parsed once),
/// and a recursion depth so a formula cycle errors instead of hanging.
struct Eval<'a> {
    row: &'a NoteRow,
    formulas: &'a HashMap<String, Expr>,
    depth: usize,
}

fn eval(expr: &Expr, ctx: &Eval<'_>) -> Result<Value, String> {
    match expr {
        Expr::Literal(value) => Ok(value.clone()),
        Expr::Ref(parts) => eval_ref(parts, ctx),
        Expr::Not(inner) => Ok(Value::Bool(!eval(inner, ctx)?.truthy())),
        Expr::Neg(inner) => {
            let value = eval(inner, ctx)?;
            value
                .as_number()
                .map(|n| Value::Num(-n))
                .ok_or_else(|| format!("cannot negate {}", value.display()))
        }
        Expr::Ternary(condition, then, otherwise) => {
            if eval(condition, ctx)?.truthy() {
                eval(then, ctx)
            } else {
                eval(otherwise, ctx)
            }
        }
        Expr::Binary(left, op, right) => eval_binary(left, *op, right, ctx),
        Expr::Method(receiver, name, args) => eval_method(receiver, name, args, ctx),
        Expr::Call(name, args) => eval_call(name, args, ctx),
    }
}

fn eval_ref(parts: &[String], ctx: &Eval<'_>) -> Result<Value, String> {
    let row = ctx.row;
    match parts {
        [name] => Ok(row.prop(name)),
        [head, name] if head == "note" => Ok(row.prop(name)),
        [head, name] if head == "formula" => eval_formula(name, ctx),
        [head, name] if head == "file" => Ok(match name.as_str() {
            "name" => Value::Str(row.title.clone()),
            "path" => Value::Str(row.rel_path.clone()),
            "folder" => Value::Str(row.folder.clone()),
            "ext" => Value::Str(
                row.rel_path
                    .rsplit('.')
                    .next()
                    .filter(|ext| *ext != row.rel_path)
                    .unwrap_or_default()
                    .to_string(),
            ),
            "size" => row.size.map(Value::Num).unwrap_or(Value::Null),
            "ctime" => row.ctime.map(Value::Date).unwrap_or(Value::Null),
            "mtime" => row.mtime.map(Value::Date).unwrap_or(Value::Null),
            "tags" => Value::List(row.tags.iter().cloned().map(Value::Str).collect()),
            "links" => Value::List(row.links.iter().cloned().map(Value::Str).collect()),
            "aliases" => Value::List(row.aliases.iter().cloned().map(Value::Str).collect()),
            other => return Err(format!("unknown file property 'file.{other}'")),
        }),
        _ => Err(format!("unknown reference '{}'", parts.join("."))),
    }
}

fn eval_formula(name: &str, ctx: &Eval<'_>) -> Result<Value, String> {
    if ctx.depth >= 16 {
        return Err(format!("formula '{name}' recurses too deeply"));
    }
    let expr = ctx
        .formulas
        .get(name)
        .ok_or_else(|| format!("unknown formula 'formula.{name}'"))?;
    eval(
        expr,
        &Eval {
            row: ctx.row,
            formulas: ctx.formulas,
            depth: ctx.depth + 1,
        },
    )
}

fn eval_binary(left: &Expr, op: Op, right: &Expr, ctx: &Eval<'_>) -> Result<Value, String> {
    // Logic short-circuits so `status && status == "done"` is safe.
    match op {
        Op::And => {
            return Ok(Value::Bool(
                eval(left, ctx)?.truthy() && eval(right, ctx)?.truthy(),
            ));
        }
        Op::Or => {
            return Ok(Value::Bool(
                eval(left, ctx)?.truthy() || eval(right, ctx)?.truthy(),
            ));
        }
        Op::Add
        | Op::Sub
        | Op::Mul
        | Op::Div
        | Op::Mod
        | Op::Eq
        | Op::NotEq
        | Op::Lt
        | Op::LtEq
        | Op::Gt
        | Op::GtEq => {}
    }
    let a = eval(left, ctx)?;
    let b = eval(right, ctx)?;
    match op {
        Op::Eq => Ok(Value::Bool(values_equal(&a, &b))),
        Op::NotEq => Ok(Value::Bool(!values_equal(&a, &b))),
        Op::Lt | Op::LtEq | Op::Gt | Op::GtEq => {
            if a == Value::Null || b == Value::Null {
                return Ok(Value::Bool(false));
            }
            let ordering = compare_values(&a, &b);
            use std::cmp::Ordering;
            Ok(Value::Bool(match op {
                Op::Lt => ordering == Ordering::Less,
                Op::LtEq => ordering != Ordering::Greater,
                Op::Gt => ordering == Ordering::Greater,
                Op::GtEq => ordering != Ordering::Less,
                Op::Add
                | Op::Sub
                | Op::Mul
                | Op::Div
                | Op::Mod
                | Op::Eq
                | Op::NotEq
                | Op::And
                | Op::Or => false,
            }))
        }
        Op::Add => add_values(&a, &b),
        Op::Sub => {
            if let (Some(x), Some(y)) = (a.as_date(), b.as_date())
                && matches!(a, Value::Date(_))
                && matches!(b, Value::Date(_))
            {
                // Date difference, in days.
                return Ok(Value::Num((x - y).num_days() as f64));
            }
            if let (Some(date), Some(days)) = (a.as_date(), b.as_number())
                && matches!(a, Value::Date(_))
            {
                return Ok(date
                    .checked_sub_days(chrono::Days::new(days.unsigned_abs()))
                    .map(|d| {
                        if days < 0.0 {
                            date.checked_add_days(chrono::Days::new(days.unsigned_abs()))
                                .unwrap_or(d)
                        } else {
                            d
                        }
                    })
                    .map(Value::Date)
                    .unwrap_or(Value::Null));
            }
            numeric(&a, &b, |x, y| x - y)
        }
        Op::Mul => numeric(&a, &b, |x, y| x * y),
        Op::Div => {
            let divisor = b.as_number().unwrap_or(0.0);
            if divisor == 0.0 {
                return Err("division by zero".to_string());
            }
            numeric(&a, &b, |x, y| x / y)
        }
        Op::Mod => numeric(&a, &b, |x, y| x % y),
        Op::And | Op::Or => Err("unreachable logic operator".to_string()),
    }
}

trait UnsignedAbs {
    fn unsigned_abs(self) -> u64;
}

impl UnsignedAbs for f64 {
    fn unsigned_abs(self) -> u64 {
        self.abs().round() as u64
    }
}

fn add_values(a: &Value, b: &Value) -> Result<Value, String> {
    if let (Some(date), Some(days)) = (a.as_date(), b.as_number())
        && matches!(a, Value::Date(_))
    {
        let shifted = if days >= 0.0 {
            date.checked_add_days(chrono::Days::new(days.unsigned_abs()))
        } else {
            date.checked_sub_days(chrono::Days::new(days.unsigned_abs()))
        };
        return Ok(shifted.map(Value::Date).unwrap_or(Value::Null));
    }
    if matches!(a, Value::Str(_)) || matches!(b, Value::Str(_)) {
        return Ok(Value::Str(format!("{}{}", a.display(), b.display())));
    }
    if let (Value::List(xs), Value::List(ys)) = (a, b) {
        let mut joined = xs.clone();
        joined.extend(ys.iter().cloned());
        return Ok(Value::List(joined));
    }
    numeric(a, b, |x, y| x + y)
}

fn numeric(a: &Value, b: &Value, f: impl Fn(f64, f64) -> f64) -> Result<Value, String> {
    match (a.as_number(), b.as_number()) {
        (Some(x), Some(y)) => Ok(Value::Num(f(x, y))),
        _ => Err(format!(
            "expected numbers, got '{}' and '{}'",
            a.display(),
            b.display()
        )),
    }
}

fn eval_method(
    receiver: &Expr,
    name: &str,
    args: &[Expr],
    ctx: &Eval<'_>,
) -> Result<Value, String> {
    // file.* methods read the row, not a value.
    if let Expr::Ref(parts) = receiver
        && parts.len() == 1
        && parts[0] == "file"
    {
        let arg = |index: usize| -> Result<String, String> {
            match args.get(index) {
                Some(expr) => Ok(eval(expr, ctx)?.display()),
                None => Err(format!("file.{name}() needs an argument")),
            }
        };
        return match name {
            "hasTag" => Ok(Value::Bool(ctx.row.has_tag(&arg(0)?))),
            "inFolder" => Ok(Value::Bool(ctx.row.in_folder(&arg(0)?))),
            "hasLink" => {
                let wanted = arg(0)?;
                Ok(Value::Bool(ctx.row.links.iter().any(|link| {
                    link.eq_ignore_ascii_case(&wanted)
                        || link
                            .rsplit('/')
                            .next()
                            .is_some_and(|base| base.eq_ignore_ascii_case(&wanted))
                })))
            }
            "hasProperty" => Ok(Value::Bool(ctx.row.has_prop(&arg(0)?))),
            other => Err(format!("unknown file method 'file.{other}()'")),
        };
    }
    let value = eval(receiver, ctx)?;
    let arg = |index: usize| -> Result<Value, String> {
        match args.get(index) {
            Some(expr) => eval(expr, ctx),
            None => Err(format!("{name}() needs an argument")),
        }
    };
    match (&value, name) {
        (Value::Str(text), "contains") => Ok(Value::Bool(
            text.to_lowercase()
                .contains(&arg(0)?.display().to_lowercase()),
        )),
        (Value::Str(text), "startsWith") => Ok(Value::Bool(
            text.to_lowercase()
                .starts_with(&arg(0)?.display().to_lowercase()),
        )),
        (Value::Str(text), "endsWith") => Ok(Value::Bool(
            text.to_lowercase()
                .ends_with(&arg(0)?.display().to_lowercase()),
        )),
        (Value::Str(text), "lower") => Ok(Value::Str(text.to_lowercase())),
        (Value::Str(text), "upper") => Ok(Value::Str(text.to_uppercase())),
        (Value::Str(text), "trim") => Ok(Value::Str(text.trim().to_string())),
        (Value::Str(text), "length") => Ok(Value::Num(text.chars().count() as f64)),
        (Value::Str(text), "isEmpty") => Ok(Value::Bool(text.trim().is_empty())),
        (Value::List(items), "contains") => {
            let wanted = arg(0)?;
            Ok(Value::Bool(
                items.iter().any(|item| values_equal(item, &wanted)),
            ))
        }
        (Value::List(items), "length") => Ok(Value::Num(items.len() as f64)),
        (Value::List(items), "isEmpty") => Ok(Value::Bool(items.is_empty())),
        (Value::List(items), "join") => {
            let separator = if args.is_empty() {
                ", ".to_string()
            } else {
                arg(0)?.display()
            };
            Ok(Value::Str(
                items
                    .iter()
                    .map(Value::display)
                    .collect::<Vec<_>>()
                    .join(&separator),
            ))
        }
        (Value::Null, "isEmpty") => Ok(Value::Bool(true)),
        (Value::Date(date), "format") => {
            let pattern = if args.is_empty() {
                "%Y-%m-%d".to_string()
            } else {
                arg(0)?
                    .display()
                    .replace("YYYY", "%Y")
                    .replace("MM", "%m")
                    .replace("DD", "%d")
            };
            Ok(Value::Str(date.format(&pattern).to_string()))
        }
        (Value::Num(number), "round") => {
            let places = if args.is_empty() {
                0.0
            } else {
                arg(0)?.as_number().unwrap_or(0.0)
            };
            let factor = 10f64.powf(places);
            Ok(Value::Num((number * factor).round() / factor))
        }
        _ => Err(format!("unknown method '{name}()' on {}", value.display())),
    }
}

fn eval_call(name: &str, args: &[Expr], ctx: &Eval<'_>) -> Result<Value, String> {
    let arg = |index: usize| -> Result<Value, String> {
        match args.get(index) {
            Some(expr) => eval(expr, ctx),
            None => Err(format!("{name}() needs more arguments")),
        }
    };
    match name {
        "if" => {
            if arg(0)?.truthy() {
                arg(1)
            } else if args.len() > 2 {
                arg(2)
            } else {
                Ok(Value::Null)
            }
        }
        "concat" => {
            let mut text = String::new();
            for expr in args {
                text.push_str(&eval(expr, ctx)?.display());
            }
            Ok(Value::Str(text))
        }
        "date" => {
            let value = arg(0)?;
            value
                .as_date()
                .map(Value::Date)
                .ok_or_else(|| format!("date() cannot parse '{}'", value.display()))
        }
        "today" | "now" => Ok(Value::Date(chrono::Local::now().date_naive())),
        "number" => Ok(arg(0)?.as_number().map(Value::Num).unwrap_or(Value::Null)),
        "string" => Ok(Value::Str(arg(0)?.display())),
        "list" => Ok(Value::List(
            args.iter()
                .map(|expr| eval(expr, ctx))
                .collect::<Result<_, _>>()?,
        )),
        "min" | "max" => {
            let mut best: Option<f64> = None;
            for expr in args {
                if let Some(number) = eval(expr, ctx)?.as_number() {
                    best = Some(match best {
                        None => number,
                        Some(current) => {
                            if name == "min" {
                                current.min(number)
                            } else {
                                current.max(number)
                            }
                        }
                    });
                }
            }
            Ok(best.map(Value::Num).unwrap_or(Value::Null))
        }
        "round" => {
            let number = arg(0)?.as_number().unwrap_or(0.0);
            let places = if args.len() > 1 {
                arg(1)?.as_number().unwrap_or(0.0)
            } else {
                0.0
            };
            let factor = 10f64.powf(places);
            Ok(Value::Num((number * factor).round() / factor))
        }
        "abs" => Ok(Value::Num(arg(0)?.as_number().unwrap_or(0.0).abs())),
        "length" => match arg(0)? {
            Value::Str(text) => Ok(Value::Num(text.chars().count() as f64)),
            Value::List(items) => Ok(Value::Num(items.len() as f64)),
            Value::Null => Ok(Value::Num(0.0)),
            other @ (Value::Bool(_) | Value::Num(_) | Value::Date(_)) => {
                Err(format!("length() of {}", other.display()))
            }
        },
        "daysBetween" => {
            let (a, b) = (arg(0)?, arg(1)?);
            match (a.as_date(), b.as_date()) {
                (Some(x), Some(y)) => Ok(Value::Num((y - x).num_days() as f64)),
                _ => Err("daysBetween() needs two dates".to_string()),
            }
        }
        other => Err(format!("unknown function '{other}()'")),
    }
}

// ---- query --------------------------------------------------------------

/// One result row: the note to open on click and its cell values,
/// aligned with [`QueryResult::columns`].
#[derive(Clone, Debug)]
pub(crate) struct RowOut {
    pub(crate) path: PathBuf,
    pub(crate) title: String,
    pub(crate) cells: Vec<Value>,
}

/// A view run over the vault: columns, grouped rows, and every
/// expression problem met on the way (deduplicated, for the footer).
#[derive(Clone, Debug)]
pub(crate) struct QueryResult {
    pub(crate) columns: Vec<String>,
    /// `(group label, rows)`; one `None` group when ungrouped.
    pub(crate) groups: Vec<(Option<String>, Vec<RowOut>)>,
    /// Matches before `limit`.
    pub(crate) total: usize,
    /// Rows actually shown, after `limit`.
    pub(crate) shown: usize,
    pub(crate) warnings: Vec<String>,
}

fn parse_formulas(base: &BaseFile, warnings: &mut Vec<String>) -> HashMap<String, Expr> {
    let mut parsed = HashMap::new();
    for (name, source) in &base.formulas {
        match parse_expr(source) {
            Ok(expr) => {
                parsed.insert(name.clone(), expr);
            }
            Err(error) => warnings.push(format!("formula '{name}': {error}")),
        }
    }
    parsed
}

fn warn_once(warnings: &mut Vec<String>, message: String) {
    if !warnings.contains(&message) && warnings.len() < 6 {
        warnings.push(message);
    }
}

/// Does `row` pass `filter`? Expression errors exclude the row and
/// warn once — a broken filter must not silently match everything.
fn passes(
    filter: &Filter,
    row: &NoteRow,
    formulas: &HashMap<String, Expr>,
    warnings: &mut Vec<String>,
) -> bool {
    match filter {
        Filter::Expr(source) => match parse_expr(source) {
            Ok(expr) => {
                let ctx = Eval {
                    row,
                    formulas,
                    depth: 0,
                };
                match eval(&expr, &ctx) {
                    Ok(value) => value.truthy(),
                    Err(error) => {
                        warn_once(warnings, format!("filter '{source}': {error}"));
                        false
                    }
                }
            }
            Err(error) => {
                warn_once(warnings, format!("filter '{source}': {error}"));
                false
            }
        },
        Filter::And(parts) => parts
            .iter()
            .all(|part| passes(part, row, formulas, warnings)),
        Filter::Or(parts) => parts
            .iter()
            .any(|part| passes(part, row, formulas, warnings)),
        Filter::Not(inner) => !passes(inner, row, formulas, warnings),
    }
}

/// The value of one column id for one row.
fn column_value(
    column: &str,
    row: &NoteRow,
    formulas: &HashMap<String, Expr>,
    warnings: &mut Vec<String>,
) -> Value {
    let parts: Vec<String> = column.split('.').map(str::to_string).collect();
    let ctx = Eval {
        row,
        formulas,
        depth: 0,
    };
    match eval_ref(&parts, &ctx) {
        Ok(value) => value,
        Err(error) => {
            // A bare name with a dot in it is a property, not a path.
            if parts.len() > 1 && parts[0] != "file" && parts[0] != "formula" && parts[0] != "note"
            {
                return row.prop(column);
            }
            warn_once(warnings, error);
            Value::Null
        }
    }
}

/// Run `view` of `base` over `rows`: global and view filters, columns
/// from `order` (or name + every property present), group-then-sort,
/// then `limit`.
pub(crate) fn run_query(base: &BaseFile, view: &View, rows: &[NoteRow]) -> QueryResult {
    let mut warnings = Vec::new();
    let formulas = parse_formulas(base, &mut warnings);
    let matched: Vec<&NoteRow> = rows
        .iter()
        .filter(|row| {
            base.filters
                .as_ref()
                .is_none_or(|filter| passes(filter, row, &formulas, &mut warnings))
                && view
                    .filters
                    .as_ref()
                    .is_none_or(|filter| passes(filter, row, &formulas, &mut warnings))
        })
        .collect();
    let total = matched.len();

    let columns = if view.order.is_empty() {
        let mut columns = vec!["file.name".to_string()];
        let mut seen: Vec<String> = Vec::new();
        for row in &matched {
            for (key, _) in &row.props {
                if !seen.iter().any(|known| known.eq_ignore_ascii_case(key)) {
                    seen.push(key.clone());
                }
            }
        }
        seen.sort_by_key(|key| key.to_lowercase());
        columns.extend(seen);
        columns
    } else {
        view.order.clone()
    };

    // Sort keys are evaluated once per row, group first.
    let mut keyed: Vec<(Vec<Value>, &NoteRow)> = matched
        .iter()
        .map(|row| {
            let mut keys = Vec::new();
            if let Some(group_by) = &view.group_by {
                keys.push(column_value(
                    &group_by.property,
                    row,
                    &formulas,
                    &mut warnings,
                ));
            }
            for spec in &view.sort {
                keys.push(column_value(&spec.property, row, &formulas, &mut warnings));
            }
            (keys, *row)
        })
        .collect();
    let directions: Vec<bool> = view
        .group_by
        .iter()
        .map(|spec| spec.ascending)
        .chain(view.sort.iter().map(|spec| spec.ascending))
        .collect();
    keyed.sort_by(|(a_keys, a_row), (b_keys, b_row)| {
        for ((a, b), ascending) in a_keys.iter().zip(b_keys).zip(&directions) {
            // Nulls stay last in both directions.
            let ordering = match (a, b) {
                (Value::Null, Value::Null) => std::cmp::Ordering::Equal,
                (Value::Null, _) => std::cmp::Ordering::Greater,
                (_, Value::Null) => std::cmp::Ordering::Less,
                _ => {
                    let ordering = compare_values(a, b);
                    if *ascending {
                        ordering
                    } else {
                        ordering.reverse()
                    }
                }
            };
            if ordering != std::cmp::Ordering::Equal {
                return ordering;
            }
        }
        a_row.title.to_lowercase().cmp(&b_row.title.to_lowercase())
    });

    let limit = view.limit.unwrap_or(usize::MAX);
    let mut groups: Vec<(Option<String>, Vec<RowOut>)> = Vec::new();
    let mut shown = 0usize;
    for (keys, row) in keyed {
        if shown >= limit {
            break;
        }
        shown += 1;
        let label = view.group_by.as_ref().map(|_| {
            let value = keys.first().cloned().unwrap_or(Value::Null);
            let text = value.display();
            if text.is_empty() {
                "(empty)".to_string()
            } else {
                text
            }
        });
        let out = RowOut {
            path: row.path.clone(),
            title: row.title.clone(),
            cells: columns
                .iter()
                .map(|column| column_value(column, row, &formulas, &mut warnings))
                .collect(),
        };
        match groups.last_mut() {
            Some((existing, rows)) if *existing == label => rows.push(out),
            _ => groups.push((label, vec![out])),
        }
    }

    QueryResult {
        columns,
        groups,
        total,
        shown,
        warnings,
    }
}

// ---- the pane -----------------------------------------------------------

/// One open `.base` file. View edits write through to disk at once
/// (the app owns the write), so the pane holds no dirty state; a file
/// that failed to parse holds the error instead and refuses edits.
pub(crate) struct BasePane {
    pub(crate) path: PathBuf,
    pub(crate) name: String,
    pub(crate) base: BaseFile,
    pub(crate) parse_error: Option<String>,
    pub(crate) active_view: usize,
    /// Hash of the file as last loaded or written; a save refuses when
    /// the disk no longer matches it (external edit), as for canvases.
    pub(crate) disk_hash: Option<u64>,
    /// Bumped on every edit, so the cached query result goes stale.
    pub(crate) version: u64,
    cache: RefCell<Option<CachedQuery>>,
}

struct CachedQuery {
    key: (u64, usize, usize, u64),
    result: QueryResult,
}

impl BasePane {
    pub(crate) fn new(path: PathBuf, name: String, text: &str) -> Self {
        let (base, parse_error) = match BaseFile::parse(text) {
            Ok(base) => (base, None),
            Err(error) => (BaseFile::default(), Some(error)),
        };
        Self {
            disk_hash: crate::watcher::disk_hash(&path),
            path,
            name,
            base,
            parse_error,
            active_view: 0,
            version: 0,
            cache: RefCell::new(None),
        }
    }

    pub(crate) fn view(&self) -> Option<&View> {
        self.base.views.get(self.active_view)
    }

    /// The active view's result, recomputed only when the index, the
    /// view or the base itself changed. Painting takes `&self`, hence
    /// the interior cache (the Links pane's pattern).
    fn result(&self, app: &NotesApp) -> QueryResult {
        let key = (
            app.index.revision(),
            app.index.len(),
            self.active_view,
            self.version,
        );
        if let Some(cached) = self.cache.borrow().as_ref()
            && cached.key == key
        {
            return cached.result.clone();
        }
        let rows = note_rows(app);
        let result = match self.view() {
            Some(view) => run_query(&self.base, view, &rows),
            None => QueryResult {
                columns: Vec::new(),
                groups: Vec::new(),
                total: 0,
                shown: 0,
                warnings: Vec::new(),
            },
        };
        *self.cache.borrow_mut() = Some(CachedQuery {
            key,
            result: result.clone(),
        });
        result
    }
}

/// Every indexed note as a base row. Open notes with loaded
/// frontmatter overlay the index entry, so unsaved property edits
/// show before the next save re-indexes them.
fn note_rows(app: &NotesApp) -> Vec<NoteRow> {
    let vault = app.vault_path.clone().unwrap_or_default();
    let live: HashMap<PathBuf, Option<String>> = app
        .notes
        .iter()
        .filter_map(|note| {
            note.path
                .clone()
                .map(|path| (path, note.frontmatter.clone()))
        })
        .collect();
    let mut rows: Vec<NoteRow> = app
        .index
        .entries()
        .map(|entry| {
            let rel = entry
                .path
                .strip_prefix(&vault)
                .unwrap_or(&entry.path)
                .components()
                .filter_map(|part| part.as_os_str().to_str())
                .collect::<Vec<_>>()
                .join("/");
            let folder = rel
                .rsplit_once('/')
                .map(|(folder, _)| folder.to_string())
                .unwrap_or_default();
            let frontmatter = match live.get(&entry.path) {
                Some(Some(block)) => Some(block.clone()),
                _ => entry.frontmatter.clone(),
            };
            let props = crate::properties::parse(frontmatter.as_deref())
                .into_iter()
                .map(|property| (property.key, value_from_prop(&property.value)))
                .collect();
            let metadata = std::fs::metadata(&entry.path).ok();
            let date_of = |time: Option<std::time::SystemTime>| {
                time.map(|time| chrono::DateTime::<chrono::Local>::from(time).date_naive())
            };
            NoteRow {
                path: entry.path.clone(),
                title: entry.title.clone(),
                rel_path: rel,
                folder,
                tags: entry.tags.clone(),
                links: entry.links.iter().map(|link| link.target.clone()).collect(),
                aliases: entry.aliases.clone(),
                props,
                size: metadata.as_ref().map(|meta| meta.len() as f64),
                ctime: metadata
                    .as_ref()
                    .and_then(|meta| date_of(meta.created().ok())),
                mtime: metadata
                    .as_ref()
                    .and_then(|meta| date_of(meta.modified().ok())),
            }
        })
        .collect();
    rows.sort_by_key(|row| row.rel_path.to_lowercase());
    rows
}

// ---- rendering ----------------------------------------------------------

fn chip(
    theme: &Theme,
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    active: bool,
) -> gpui::Stateful<gpui::Div> {
    let bg = if active {
        theme.accent_strong
    } else {
        theme.surface_raised
    };
    let fg = if active {
        theme.on_accent
    } else {
        theme.text_muted
    };
    let hover_bg = if active {
        theme.accent_strong
    } else {
        theme.element_hover
    };
    div()
        .id(id)
        .px(px(theme::layout::space_10()))
        .py(px(theme::layout::space_5()))
        .rounded(px(theme::corner::radius(6.0)))
        .text_size(crate::ui_tokens::TEXT_LABEL)
        .cursor_pointer()
        .bg(bg)
        .text_color(fg)
        .hover(move |s| s.bg(hover_bg))
        .child(label.into())
}

/// Paint the pane: header (name, view switcher, view-edit chips,
/// close), the active view, and a footer with counts and warnings.
pub(crate) fn render(
    app: &NotesApp,
    theme: &Theme,
    _window: &mut Window,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let Some(pane) = app.base_pane() else {
        return div().into_any_element();
    };
    let painter = app.painter();
    let editable = pane.parse_error.is_none();

    let mut header = stack::row()
        .flex_none()
        .flex_wrap()
        .items_center()
        .gap(px(theme::layout::space_6()))
        .px(px(theme::layout::space_12()))
        .py(px(theme::layout::space_8()))
        .border_b_1()
        .border_color(theme.border_faint)
        .child(
            div()
                .text_size(crate::ui_tokens::TEXT_BODY)
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text)
                .child(pane.name.clone()),
        );
    for (index, view) in pane.base.views.iter().enumerate() {
        header = header.child(
            chip(
                theme,
                SharedString::from(format!("base-view-{index}")),
                view.name.clone(),
                index == pane.active_view,
            )
            .on_click(cx.listener(move |this, _, _, cx| this.base_switch_view(index, cx))),
        );
    }
    if editable {
        header = header
            .child(
                chip(theme, "base-add-table", "+ Table", false)
                    .on_click(cx.listener(|this, _, _, cx| this.base_add_view("table", cx))),
            )
            .child(
                chip(theme, "base-add-cards", "+ Cards", false)
                    .on_click(cx.listener(|this, _, _, cx| this.base_add_view("cards", cx))),
            );
        if let Some(view) = pane.view() {
            let group_label = match &view.group_by {
                Some(spec) => format!("Group: {}", pane.base.display_name(&spec.property)),
                None => "Group: none".to_string(),
            };
            let limit_label = match view.limit {
                Some(limit) => format!("Limit: {limit}"),
                None => "Limit: none".to_string(),
            };
            header = header
                .child(
                    chip(theme, "base-group", group_label, view.group_by.is_some())
                        .on_click(cx.listener(|this, _, _, cx| this.base_cycle_group(cx))),
                )
                .child(
                    chip(theme, "base-limit", limit_label, view.limit.is_some())
                        .on_click(cx.listener(|this, _, _, cx| this.base_cycle_limit(cx))),
                );
            if pane.base.views.len() > 1 {
                header = header.child(
                    chip(theme, "base-delete-view", "Delete view", false)
                        .on_click(cx.listener(|this, _, _, cx| this.base_delete_view(cx))),
                );
            }
        }
    }
    let header = header.child(shell::spacer()).child(
        shell::icon(theme, painter, "base-close", glyph::X, false)
            .id("base-close")
            .tooltip(|window, cx| Tooltip::text("Close base", window, cx))
            .on_click(cx.listener(|this, _, _, cx| this.base_close(cx))),
    );

    if let Some(error) = &pane.parse_error {
        let body = stack::column()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(theme::layout::space_8()))
            .p(px(theme::layout::space_24()))
            .child(shell::text(
                TextStyle::Callout,
                theme.text,
                format!("{} could not be parsed", pane.name),
            ))
            .child(shell::text(TextStyle::Callout, theme.text_muted, error.clone()))
            .child(shell::text(
                TextStyle::Callout,
                theme.text_faint,
                "Fix the YAML in another editor and reopen it — MindVault will not overwrite a file it cannot read.",
            ));
        return shell::page(theme)
            .child(header)
            .child(body)
            .into_any_element();
    }

    let result = pane.result(app);
    let view_kind = pane
        .view()
        .map(|view| view.kind.clone())
        .unwrap_or_else(|| "table".to_string());
    let body = match view_kind.as_str() {
        "cards" => render_cards(app, theme, pane, &result, cx),
        "list" => render_list(app, theme, pane, &result, cx),
        _ => render_table(app, theme, pane, &result, cx),
    };

    let mut footer_parts: Vec<String> = Vec::new();
    if app.is_index_building() {
        footer_parts.push("Indexing vault…".to_string());
    }
    if result.shown == result.total {
        footer_parts.push(format!(
            "{} {}",
            result.total,
            if result.total == 1 {
                "result"
            } else {
                "results"
            }
        ));
    } else {
        footer_parts.push(format!("{} of {} results", result.shown, result.total));
    }
    if !matches!(view_kind.as_str(), "table" | "cards" | "list") {
        footer_parts.push(format!(
            "'{view_kind}' views are not rendered yet — showing a table; the view's YAML is preserved"
        ));
    }
    footer_parts.push(
        "Click a row to open the note · click a heading to sort (saved to the .base file)"
            .to_string(),
    );
    for warning in &result.warnings {
        footer_parts.push(format!("⚠ {warning}"));
    }
    let footer = div()
        .flex_none()
        .px(px(theme::layout::space_12()))
        .py(px(theme::layout::space_6()))
        .border_t_1()
        .border_color(theme.border_faint)
        .child(shell::text(
            TextStyle::Callout,
            theme.text_muted,
            footer_parts.join("  ·  "),
        ));

    shell::page(theme)
        .child(header)
        .child(body)
        .child(footer)
        .into_any_element()
}

fn empty_body(theme: &Theme, result: &QueryResult) -> Option<AnyElement> {
    if result.total > 0 {
        return None;
    }
    Some(
        stack::column()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(theme::layout::space_6()))
            .p(px(theme::layout::space_24()))
            .child(shell::text(
                TextStyle::Callout,
                theme.text_muted,
                "No notes match this view's filters.",
            ))
            .child(shell::text(
                TextStyle::Callout,
                theme.text_faint,
                "Edit the filters in the .base file, or check the warnings below.",
            ))
            .into_any_element(),
    )
}

fn group_header(theme: &Theme, label: &str, count: usize) -> AnyElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(theme::layout::space_8()))
        .px(px(theme::layout::space_12()))
        .py(px(theme::layout::space_8()))
        .child(
            div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child(label.to_string()),
        )
        .child(
            div()
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_faint)
                .child(count.to_string()),
        )
        .into_any_element()
}

fn render_table(
    _app: &NotesApp,
    theme: &Theme,
    pane: &BasePane,
    result: &QueryResult,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    if let Some(empty) = empty_body(theme, result) {
        return empty;
    }
    let view = pane.view();
    let columns: Vec<Column> = result
        .columns
        .iter()
        .enumerate()
        .map(|(index, column)| {
            let numeric = result
                .groups
                .iter()
                .flat_map(|(_, rows)| rows)
                .any(|row| matches!(row.cells.get(index), Some(Value::Num(_))))
                && result.groups.iter().flat_map(|(_, rows)| rows).all(|row| {
                    matches!(
                        row.cells.get(index),
                        Some(Value::Num(_)) | Some(Value::Null) | None
                    )
                });
            let width = if index == 0 {
                Width::Flex(2.0)
            } else {
                Width::Flex(1.0)
            };
            let mut built = Column::new(pane.base.display_name(column), width);
            if numeric {
                built.align = Align::End;
            }
            built
        })
        .collect();

    let build_header = |cx: &mut Context<NotesApp>| {
        let mut header = table::header(theme);
        for (index, column) in result.columns.iter().enumerate() {
            let sorted = view.and_then(|view| {
                view.sort
                    .first()
                    .filter(|spec| &spec.property == column)
                    .map(|spec| spec.ascending)
            });
            let column_id = column.clone();
            header = header.child(
                table::header_cell(theme, &columns[index], sorted)
                    .id(SharedString::from(format!("base-col-{index}")))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.base_toggle_sort(column_id.clone(), cx)
                    })),
            );
        }
        header
    };

    let mut body = stack::column()
        .w_full()
        .gap(px(theme::layout::space_16()))
        .p(px(theme::layout::space_16()));
    for (group_index, (label, rows)) in result.groups.iter().enumerate() {
        let mut section = stack::column().w_full();
        if let Some(label) = label {
            section = section.child(group_header(theme, label, rows.len()));
        }
        let mut grid = table::table(theme).child(build_header(cx));
        for (row_index, row) in rows.iter().enumerate() {
            let cells: Vec<AnyElement> = row
                .cells
                .iter()
                .enumerate()
                .map(|(index, value)| {
                    let text = value.display();
                    if index == 0 {
                        div()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text)
                            .child(text)
                            .into_any_element()
                    } else if text.is_empty() {
                        div()
                            .text_color(theme.text_faint)
                            .child("—")
                            .into_any_element()
                    } else {
                        div()
                            .text_color(theme.text_muted)
                            .child(text)
                            .into_any_element()
                    }
                })
                .collect();
            let path = row.path.clone();
            grid = grid.child(
                table::row(theme, &columns, row_index == 0, Selection::None, cells)
                    .id(SharedString::from(format!(
                        "base-row-{group_index}-{row_index}"
                    )))
                    .cursor_pointer()
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.base_open_note(path.clone(), cx)),
                    ),
            );
        }
        section = section.child(grid);
        body = body.child(section);
    }
    scroll::pane("base-table-scroll", Axes::Vertical)
        .flex_1()
        .min_h_0()
        .child(body)
        .into_any_element()
}

fn render_cards(
    _app: &NotesApp,
    theme: &Theme,
    pane: &BasePane,
    result: &QueryResult,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    if let Some(empty) = empty_body(theme, result) {
        return empty;
    }
    let mut body = stack::column()
        .w_full()
        .gap(px(theme::layout::space_16()))
        .p(px(theme::layout::space_16()));
    for (group_index, (label, rows)) in result.groups.iter().enumerate() {
        let mut section = stack::column().w_full().gap(px(theme::layout::space_10()));
        if let Some(label) = label {
            section = section.child(group_header(theme, label, rows.len()));
        }
        let mut grid = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(theme::layout::space_12()))
            .w_full();
        for (row_index, row) in rows.iter().enumerate() {
            let mut card = stack::column()
                .w(px(theme::layout::WIDTH_260))
                .gap(px(theme::layout::space_4()))
                .p(px(theme::layout::space_14()))
                .rounded(px(theme::corner::radius(10.0)))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface_raised)
                .cursor_pointer()
                .child(
                    div()
                        .text_size(crate::ui_tokens::TEXT_BODY)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(row.title.clone()),
                );
            for (index, column) in result.columns.iter().enumerate() {
                if column == "file.name" {
                    continue;
                }
                let text = row.cells.get(index).map(Value::display).unwrap_or_default();
                if text.is_empty() {
                    continue;
                }
                card = card.child(
                    stack::row()
                        .gap(px(theme::layout::space_8()))
                        .child(
                            div()
                                .flex_none()
                                .text_size(crate::ui_tokens::TEXT_LABEL)
                                .text_color(theme.text_faint)
                                .child(pane.base.display_name(column)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(crate::ui_tokens::TEXT_SMALL)
                                .text_color(theme.text_muted)
                                .child(text),
                        ),
                );
            }
            let path = row.path.clone();
            let hover_bg = theme.element_hover;
            grid = grid.child(
                card.id(SharedString::from(format!(
                    "base-card-{group_index}-{row_index}"
                )))
                .hover(move |s| s.bg(hover_bg))
                .on_click(cx.listener(move |this, _, _, cx| this.base_open_note(path.clone(), cx))),
            );
        }
        section = section.child(grid);
        body = body.child(section);
    }
    scroll::pane("base-cards-scroll", Axes::Vertical)
        .flex_1()
        .min_h_0()
        .child(body)
        .into_any_element()
}

fn render_list(
    _app: &NotesApp,
    theme: &Theme,
    pane: &BasePane,
    result: &QueryResult,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    if let Some(empty) = empty_body(theme, result) {
        return empty;
    }
    let mut body = stack::column()
        .w_full()
        .gap(px(theme::layout::space_16()))
        .p(px(theme::layout::space_16()));
    for (group_index, (label, rows)) in result.groups.iter().enumerate() {
        let mut section = stack::column().w_full();
        if let Some(label) = label {
            section = section.child(group_header(theme, label, rows.len()));
        }
        for (row_index, row) in rows.iter().enumerate() {
            let details: Vec<String> = result
                .columns
                .iter()
                .enumerate()
                .filter(|(_, column)| *column != "file.name")
                .filter_map(|(index, column)| {
                    let text = row.cells.get(index).map(Value::display).unwrap_or_default();
                    if text.is_empty() {
                        None
                    } else {
                        Some(format!("{}: {text}", pane.base.display_name(column)))
                    }
                })
                .collect();
            let path = row.path.clone();
            let hover_bg = theme.element_hover;
            section = section.child(
                stack::row()
                    .id(SharedString::from(format!(
                        "base-list-{group_index}-{row_index}"
                    )))
                    .items_center()
                    .gap(px(theme::layout::space_10()))
                    .px(px(theme::layout::space_12()))
                    .py(px(theme::layout::space_7()))
                    .rounded(px(theme::corner::radius(6.0)))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .child(
                        div()
                            .flex_none()
                            .text_size(crate::ui_tokens::TEXT_BODY)
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text)
                            .child(row.title.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .text_color(theme.text_muted)
                            .child(details.join("  ·  ")),
                    )
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.base_open_note(path.clone(), cx)),
                    ),
            );
        }
        body = body.child(section);
    }
    scroll::pane("base-list-scroll", Axes::Vertical)
        .flex_1()
        .min_h_0()
        .child(body)
        .into_any_element()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const OBSIDIAN: &str = r#"filters:
  and:
    - file.hasTag("book")
    - status != "done"
formulas:
  total: price * qty
  label: if(done, "Yes", "No")
properties:
  status:
    displayName: Status
  formula.total:
    displayName: Total
views:
  - type: table
    name: Books
    order:
      - file.name
      - status
      - formula.total
    sort:
      - property: status
        direction: ASC
    groupBy:
      property: status
      direction: ASC
    limit: 50
  - type: cards
    name: Cards
    order: [file.name, author]
"#;

    fn row(title: &str, folder: &str, tags: &[&str], props: &[(&str, Value)]) -> NoteRow {
        NoteRow {
            path: PathBuf::from(format!("/vault/{folder}/{title}.md")),
            title: title.to_string(),
            rel_path: if folder.is_empty() {
                format!("{title}.md")
            } else {
                format!("{folder}/{title}.md")
            },
            folder: folder.to_string(),
            tags: tags.iter().map(|tag| tag.to_string()).collect(),
            links: vec!["Hub".to_string()],
            aliases: Vec::new(),
            props: props
                .iter()
                .map(|(key, value)| (key.to_string(), value.clone()))
                .collect(),
            size: Some(1024.0),
            ctime: parse_date("2026-01-01"),
            mtime: parse_date("2026-12-01"),
        }
    }

    fn books() -> Vec<NoteRow> {
        vec![
            row(
                "Dune",
                "Books",
                &["book", "sci-fi"],
                &[
                    ("status", Value::Str("reading".into())),
                    ("author", Value::Str("Herbert".into())),
                    ("price", Value::Num(10.0)),
                    ("qty", Value::Num(3.0)),
                    ("done", Value::Bool(false)),
                    ("due", Value::Date(parse_date("2026-12-31").unwrap())),
                ],
            ),
            row(
                "Emma",
                "Books",
                &["book"],
                &[
                    ("status", Value::Str("done".into())),
                    ("author", Value::Str("Austen".into())),
                    ("price", Value::Num(5.0)),
                    ("qty", Value::Num(2.0)),
                    ("done", Value::Bool(true)),
                ],
            ),
            row(
                "Notes",
                "",
                &["misc"],
                &[("status", Value::Str("reading".into()))],
            ),
        ]
    }

    #[test]
    fn parses_obsidian_base() {
        let base = BaseFile::parse(OBSIDIAN).unwrap();
        assert_eq!(base.formulas.len(), 2);
        assert_eq!(
            base.formulas[0],
            ("total".to_string(), "price * qty".to_string())
        );
        assert_eq!(base.display_name("status"), "Status");
        assert_eq!(base.display_name("formula.total"), "Total");
        assert_eq!(base.display_name("file.name"), "Name");
        assert_eq!(base.views.len(), 2);
        let view = &base.views[0];
        assert_eq!(view.kind, "table");
        assert_eq!(view.order, vec!["file.name", "status", "formula.total"]);
        assert_eq!(view.sort[0].property, "status");
        assert!(view.sort[0].ascending);
        assert_eq!(view.group_by.as_ref().unwrap().property, "status");
        assert_eq!(view.limit, Some(50));
        assert_eq!(base.views[1].kind, "cards");
        assert_eq!(base.views[1].order, vec!["file.name", "author"]);
    }

    #[test]
    fn round_trip_preserves_unknown_keys() {
        let text = format!("{OBSIDIAN}futureTop:\n  nested: true\n  count: 3\n");
        let mut base = BaseFile::parse(&text).unwrap();
        // Simulate a view edit: re-sort descending, then write.
        base.views[0].sort = vec![SortSpec {
            property: "formula.total".to_string(),
            ascending: false,
            extra: Vec::new(),
        }];
        base.views[0].extra.push((
            "columnSize".to_string(),
            Yaml::Map(vec![(
                "file.name".to_string(),
                Yaml::Num("240".to_string()),
            )]),
        ));
        let written = base.to_text();
        assert!(written.contains("futureTop"), "{written}");
        assert!(written.contains("columnSize"), "{written}");
        let reread = BaseFile::parse(&written).unwrap();
        assert_eq!(reread.extra.len(), 1);
        assert_eq!(reread.views[0].sort[0].property, "formula.total");
        assert!(!reread.views[0].sort[0].ascending);
        assert_eq!(reread.views[0].extra.len(), 1);
        assert_eq!(reread.formulas, base.formulas);
        // Serializing the re-read file is stable.
        assert_eq!(reread.to_text(), written);
    }

    #[test]
    fn empty_and_bad_files() {
        let base = BaseFile::parse("").unwrap();
        assert_eq!(base.views.len(), 1);
        assert_eq!(base.views[0].kind, "table");
        assert!(BaseFile::parse("views: [unclosed").is_err());
        assert!(BaseFile::parse("- just\n- a\n- list\n").is_err());
        assert!(is_base_path(Path::new("/v/Books.base")));
        assert!(is_base_path(Path::new("/v/Books.BASE")));
        assert!(!is_base_path(Path::new("/v/Books.md")));
        assert_eq!(new_base_name(["Untitled.base"]), "Untitled 1.base");
        assert_eq!(new_base_name(Vec::<&str>::new()), "Untitled.base");
        // The default file parses back.
        let default = BaseFile::parse(&default_base_text()).unwrap();
        assert_eq!(default.views[0].order, vec!["file.name"]);
    }

    #[test]
    fn query_filters_groups_and_formulas() {
        let base = BaseFile::parse(OBSIDIAN).unwrap();
        let result = run_query(&base, &base.views[0], &books());
        // Only Dune: Emma is done, Notes lacks the book tag.
        assert_eq!(result.total, 1);
        assert_eq!(result.groups.len(), 1);
        assert_eq!(result.groups[0].0.as_deref(), Some("reading"));
        let cells = &result.groups[0].1[0].cells;
        assert_eq!(cells[0], Value::Str("Dune".into()));
        assert_eq!(cells[2], Value::Num(30.0));
        assert!(result.warnings.is_empty(), "{:?}", result.warnings);
    }

    #[test]
    fn query_sort_limit_and_default_columns() {
        let base = BaseFile::parse(
            "views:\n  - type: table\n    name: All\n    sort:\n      - property: price\n        direction: DESC\n    limit: 2\n",
        )
        .unwrap();
        let result = run_query(&base, &base.views[0], &books());
        assert_eq!(result.total, 3);
        assert_eq!(result.shown, 2);
        assert_eq!(result.columns[0], "file.name");
        assert!(result.columns.contains(&"status".to_string()));
        let titles: Vec<&str> = result.groups[0]
            .1
            .iter()
            .map(|row| row.title.as_str())
            .collect();
        // Price descending, the priceless note last (and limited out).
        assert_eq!(titles, vec!["Dune", "Emma"]);
    }

    fn eval_str(source: &str, row: &NoteRow) -> Result<Value, String> {
        let formulas: HashMap<String, Expr> = HashMap::new();
        eval(
            &parse_expr(source)?,
            &Eval {
                row,
                formulas: &formulas,
                depth: 0,
            },
        )
    }

    #[test]
    fn filter_expressions() {
        let rows = books();
        let dune = &rows[0];
        for (source, expected) in [
            (r#"file.hasTag("book")"#, true),
            (r#"file.hasTag("sci")"#, false),
            (r#"file.inFolder("Books")"#, true),
            (r#"file.inFolder("books")"#, true),
            (r#"file.inFolder("")"#, false),
            (r#"file.hasLink("Hub")"#, true),
            (r#"file.hasProperty("price")"#, true),
            (r#"file.hasProperty("isbn")"#, false),
            (r#"status == "reading""#, true),
            (r#"status != "done" && price >= 10"#, true),
            (r#"status == "done" || price > 100"#, false),
            (r#"!(status == "done")"#, true),
            (r#"note.status == "reading""#, true),
            (r#"file.name == "Dune""#, true),
            (r#"file.folder == "Books""#, true),
            (r#"missing == null"#, true),
            (r#"missing != null"#, false),
            (r#"due > date("2026-06-01")"#, true),
            (r#"due == "2026-12-31""#, true),
            (r#"author.contains("herb")"#, true),
            (r#"file.tags.contains("sci-fi")"#, true),
        ] {
            assert_eq!(
                eval_str(source, dune).unwrap(),
                Value::Bool(expected),
                "{source}"
            );
        }
        assert!(eval_str("file.nope == 1", dune).is_err());
        assert!(eval_str("status ==", dune).is_err());
    }

    #[test]
    fn formula_expressions() {
        let rows = books();
        let dune = &rows[0];
        assert_eq!(eval_str("price * qty + 2", dune).unwrap(), Value::Num(32.0));
        assert_eq!(
            eval_str("(price + qty) / 2", dune).unwrap(),
            Value::Num(6.5)
        );
        assert_eq!(
            eval_str(r#"if(done, "Yes", "No")"#, dune).unwrap(),
            Value::Str("No".into())
        );
        assert_eq!(
            eval_str(r#"done ? "Yes" : "No""#, dune).unwrap(),
            Value::Str("No".into())
        );
        assert_eq!(
            eval_str(r#"concat(author, " — ", file.name)"#, dune).unwrap(),
            Value::Str("Herbert — Dune".into())
        );
        assert_eq!(
            eval_str("author + \"!\"", dune).unwrap(),
            Value::Str("Herbert!".into())
        );
        // Date difference in days, and date arithmetic.
        assert_eq!(
            eval_str(r#"due - date("2026-12-01")"#, dune).unwrap(),
            Value::Num(30.0)
        );
        assert_eq!(
            eval_str("daysBetween(file.mtime, due)", dune).unwrap(),
            Value::Num(30.0)
        );
        assert_eq!(
            eval_str("due + 1", dune).unwrap(),
            Value::Date(parse_date("2027-01-01").unwrap())
        );
        assert_eq!(
            eval_str("round(price / 3, 2)", dune).unwrap(),
            Value::Num(3.33)
        );
        assert_eq!(eval_str("max(price, qty)", dune).unwrap(), Value::Num(10.0));
        assert!(eval_str("price / 0", dune).is_err());
        assert!(eval_str("nosuchfn(1)", dune).is_err());
    }

    #[test]
    fn or_not_filters_and_view_filters() {
        let base = BaseFile::parse(
            r#"filters:
  or:
    - file.inFolder("Books")
    - file.hasTag("misc")
views:
  - type: list
    name: List
    filters:
      not:
        - status == "done"
    order: [file.name]
"#,
        )
        .unwrap();
        let result = run_query(&base, &base.views[0], &books());
        assert_eq!(result.total, 2);
        let titles: Vec<&str> = result.groups[0]
            .1
            .iter()
            .map(|row| row.title.as_str())
            .collect();
        assert_eq!(titles, vec!["Dune", "Notes"]);
        // And the written form re-reads identically.
        let reread = BaseFile::parse(&base.to_text()).unwrap();
        assert_eq!(reread, base);
    }

    #[test]
    fn yaml_subset_details() {
        let yaml = parse_yaml(
            "a: 'it''s'\nb: \"x: y\"\nc: [1, two, true]\nd:\n  e: |\n    line one\n    line two\nf: plain # comment\ng:\n- same-indent\n- list\n",
        )
        .unwrap();
        let Yaml::Map(entries) = yaml else {
            panic!("expected map");
        };
        let get = |key: &str| {
            entries
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.clone())
                .unwrap()
        };
        assert_eq!(get("a"), Yaml::Str("it's".into()));
        assert_eq!(get("b"), Yaml::Str("x: y".into()));
        assert_eq!(
            get("c"),
            Yaml::List(vec![
                Yaml::Num("1".into()),
                Yaml::Str("two".into()),
                Yaml::Bool(true)
            ])
        );
        assert_eq!(
            get("d"),
            Yaml::Map(vec![(
                "e".to_string(),
                Yaml::Str("line one\nline two\n".into())
            )])
        );
        assert_eq!(get("f"), Yaml::Str("plain".into()));
        assert_eq!(
            get("g"),
            Yaml::List(vec![
                Yaml::Str("same-indent".into()),
                Yaml::Str("list".into())
            ])
        );
        // Strings that would re-read as another type get quoted.
        assert_eq!(yaml_string("true"), "\"true\"");
        assert_eq!(yaml_string("a: b"), "\"a: b\"");
        assert_eq!(yaml_string("plain"), "plain");
    }
}
