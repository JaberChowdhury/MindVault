//! Frontmatter properties: parse, edit, add and remove individual YAML
//! properties without rewriting the rest of the block.
//!
//! [`crate::frontmatter`] keeps the whole block verbatim so saving a note
//! can never delete its properties. This module is the one place allowed
//! to change the block, and it does so surgically: the block is split
//! into segments — one per top-level key, plus raw segments for comments,
//! blank lines and anything unrecognized — and an edit replaces only the
//! edited key's lines. Every other segment, the fences (including a BOM
//! or a `...` closing fence) and the line-ending style come through
//! byte-for-byte. Unknown keys are never dropped; values this module
//! cannot faithfully re-serialize (nested maps, block scalars, anchors,
//! flow maps, multiline plain scalars) parse as [`PropValue::Raw`] and
//! are read-only in the editor rather than guessed at.
//!
//! Typed values follow Obsidian's property types where a line-based
//! subset allows: text, number, checkbox, date, list and tags.

/// The editable property types, for the add-property form's type picker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PropKind {
    Text,
    Number,
    Checkbox,
    Date,
    List,
    Tags,
}

impl PropKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            PropKind::Text => "Text",
            PropKind::Number => "Number",
            PropKind::Checkbox => "Checkbox",
            PropKind::Date => "Date",
            PropKind::List => "List",
            PropKind::Tags => "Tags",
        }
    }

    pub(crate) const ALL: [PropKind; 6] = [
        PropKind::Text,
        PropKind::Number,
        PropKind::Checkbox,
        PropKind::Date,
        PropKind::List,
        PropKind::Tags,
    ];

    pub(crate) fn from_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.label() == label)
    }

    /// Plain-language explanation shown under the type picker.
    pub(crate) fn hint(self) -> &'static str {
        match self {
            PropKind::Text => "A short piece of text, like a course or status.",
            PropKind::Number => "A number you can sort and compare, like marks.",
            PropKind::Checkbox => "Yes or no, like done or pinned.",
            PropKind::Date => "A calendar date, like an exam day.",
            PropKind::List => "Several values, separated by commas.",
            PropKind::Tags => "Labels for finding related notes, like #exam.",
        }
    }

    pub(crate) fn example(self) -> &'static str {
        match self {
            PropKind::Text => "e.g. CSE 301",
            PropKind::Number => "e.g. 85",
            PropKind::Checkbox => "Yes / No",
            PropKind::Date => "e.g. 2026-12-25",
            PropKind::List => "e.g. Ali, Sara",
            PropKind::Tags => "e.g. exam, chapter-3",
        }
    }
}

/// A property value. `Number` and `Date` keep their source text so an
/// untouched value round-trips exactly; validation happens on edit.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PropValue {
    Text(String),
    Number(String),
    Bool(bool),
    Date(String),
    List(Vec<String>),
    Tags(Vec<String>),
    /// `key:` with nothing after it (YAML null).
    Empty,
    /// A value outside the editable subset, kept verbatim and read-only.
    Raw(String),
}

impl PropValue {
    pub(crate) fn kind(&self) -> Option<PropKind> {
        match self {
            PropValue::Text(_) | PropValue::Empty => Some(PropKind::Text),
            PropValue::Number(_) => Some(PropKind::Number),
            PropValue::Bool(_) => Some(PropKind::Checkbox),
            PropValue::Date(_) => Some(PropKind::Date),
            PropValue::List(_) => Some(PropKind::List),
            PropValue::Tags(_) => Some(PropKind::Tags),
            PropValue::Raw(_) => None,
        }
    }

    /// What the properties pane shows for this value.
    pub(crate) fn display(&self) -> String {
        match self {
            PropValue::Text(text) | PropValue::Number(text) | PropValue::Date(text) => text.clone(),
            PropValue::Bool(value) => value.to_string(),
            PropValue::List(items) => items.join(", "),
            PropValue::Tags(tags) => tags
                .iter()
                .map(|tag| format!("#{tag}"))
                .collect::<Vec<_>>()
                .join(" "),
            PropValue::Empty => String::new(),
            PropValue::Raw(raw) => raw.clone(),
        }
    }

    /// The text an edit field starts with (lists edit comma-separated).
    pub(crate) fn edit_text(&self) -> String {
        match self {
            PropValue::List(items) | PropValue::Tags(items) => items.join(", "),
            PropValue::Text(_)
            | PropValue::Number(_)
            | PropValue::Bool(_)
            | PropValue::Date(_)
            | PropValue::Empty
            | PropValue::Raw(_) => self.display(),
        }
    }

    /// Build a value of `kind` from edit-field text, validating numbers,
    /// dates and checkboxes so a typo is refused instead of written.
    pub(crate) fn from_edit(kind: PropKind, text: &str) -> Result<PropValue, String> {
        let text = text.trim();
        match kind {
            PropKind::Text => Ok(PropValue::Text(text.to_string())),
            PropKind::Number => {
                if is_number(text) {
                    Ok(PropValue::Number(text.to_string()))
                } else {
                    Err(format!("'{text}' is not a number"))
                }
            }
            PropKind::Checkbox => match text.to_lowercase().as_str() {
                "true" | "yes" | "on" => Ok(PropValue::Bool(true)),
                "false" | "no" | "off" => Ok(PropValue::Bool(false)),
                _ => Err(format!("'{text}' is not true or false")),
            },
            PropKind::Date => {
                if is_date(text) {
                    Ok(PropValue::Date(text.to_string()))
                } else {
                    Err(format!("'{text}' is not a date (YYYY-MM-DD)"))
                }
            }
            PropKind::List => Ok(PropValue::List(split_list(text, false))),
            PropKind::Tags => Ok(PropValue::Tags(split_list(text, true))),
        }
    }
}

fn split_list(text: &str, tags: bool) -> Vec<String> {
    text.split(',')
        .map(|item| {
            let item = item.trim();
            if tags {
                item.trim_start_matches('#').trim().to_string()
            } else {
                item.to_string()
            }
        })
        .filter(|item| !item.is_empty())
        .collect()
}

/// One top-level property of a note.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Property {
    pub(crate) key: String,
    pub(crate) value: PropValue,
}

/// The properties of a frontmatter block (fences included, as
/// [`crate::frontmatter::split`] returns it), in file order. A note with
/// no frontmatter has no properties.
pub(crate) fn parse(block: Option<&str>) -> Vec<Property> {
    let Some(block) = block else {
        return Vec::new();
    };
    let Some(parsed) = Block::parse(block) else {
        return Vec::new();
    };
    parsed
        .segments
        .iter()
        .filter_map(|segment| match segment {
            Segment::Entry { key, lines } => Some(Property {
                key: key.clone(),
                value: parse_value(key, lines),
            }),
            Segment::Raw(_) => None,
        })
        .collect()
}

/// Replace the value of the property at `index` (position in [`parse`]'s
/// output, so duplicate keys stay addressable). Only that key's lines
/// change. Returns the new block.
pub(crate) fn set_at(
    block: Option<&str>,
    index: usize,
    value: &PropValue,
) -> Result<Option<String>, String> {
    let mut parsed = editable_block(block)?;
    let mut seen = 0;
    for segment in &mut parsed.segments {
        if let Segment::Entry { key, lines } = segment {
            if seen == index {
                *lines = serialize_entry(key, value);
                return Ok(Some(parsed.render()));
            }
            seen += 1;
        }
    }
    Err("That property no longer exists".to_string())
}

/// Remove the property at `index`. When it was the only thing in the
/// block the whole block goes (`None`); comments or other keys keep the
/// block alive.
pub(crate) fn remove_at(block: Option<&str>, index: usize) -> Result<Option<String>, String> {
    let mut parsed = editable_block(block)?;
    let mut seen = 0;
    let mut target = None;
    for (position, segment) in parsed.segments.iter().enumerate() {
        if matches!(segment, Segment::Entry { .. }) {
            if seen == index {
                target = Some(position);
                break;
            }
            seen += 1;
        }
    }
    let Some(position) = target else {
        return Err("That property no longer exists".to_string());
    };
    parsed.segments.remove(position);
    let only_blank = parsed.segments.iter().all(|segment| match segment {
        Segment::Raw(lines) => lines.iter().all(|line| line.trim().is_empty()),
        Segment::Entry { .. } => false,
    });
    if only_blank {
        Ok(None)
    } else {
        Ok(Some(parsed.render()))
    }
}

/// Rename the property at `index`, preserving its value lines (and any
/// trailing comment) byte-for-byte: only the key token on the first
/// line changes. Refuses a name another property already uses.
pub(crate) fn rename_at(
    block: Option<&str>,
    index: usize,
    new_key: &str,
) -> Result<Option<String>, String> {
    let new_key = validate_key(new_key)?;
    let mut parsed = editable_block(block)?;
    let mut seen = 0;
    let mut target = None;
    for (position, segment) in parsed.segments.iter().enumerate() {
        if let Segment::Entry { key, .. } = segment {
            if seen == index {
                target = Some(position);
            } else if key.eq_ignore_ascii_case(&new_key) {
                return Err(format!("'{new_key}' already exists on this note"));
            }
            seen += 1;
        }
    }
    let Some(position) = target else {
        return Err("That property no longer exists".to_string());
    };
    if let Segment::Entry { key, lines } = &mut parsed.segments[position] {
        if let Some(first) = lines.first_mut() {
            // Keep everything from the colon onward exactly as written.
            let colon = if first.starts_with(['"', '\'']) {
                let quote = first.chars().next().unwrap_or('"');
                first[quote.len_utf8()..]
                    .find(quote)
                    .map(|end| end + quote.len_utf8() + 1)
            } else {
                first.find(':')
            };
            if let Some(colon) = colon {
                *first = format!("{}{}", serialize_key(&new_key), &first[colon..]);
            }
        }
        *key = new_key;
    }
    Ok(Some(parsed.render()))
}

/// Add a new property, creating the frontmatter block when the note has
/// none. Refuses a key that already exists (edit it instead) so adding
/// can never shadow a property.
pub(crate) fn add(
    block: Option<&str>,
    key: &str,
    value: &PropValue,
) -> Result<Option<String>, String> {
    let key = validate_key(key)?;
    let mut parsed = match block {
        Some(block) => editable_block(Some(block))?,
        None => Block {
            opening: "---".to_string(),
            closing: "---".to_string(),
            newline: "\n".to_string(),
            trailing_newline: true,
            segments: Vec::new(),
        },
    };
    if parsed.segments.iter().any(|segment| match segment {
        Segment::Entry { key: existing, .. } => existing == &key,
        Segment::Raw(_) => false,
    }) {
        return Err(format!("'{key}' already exists — edit it instead"));
    }
    parsed.segments.push(Segment::Entry {
        lines: serialize_entry(&key, value),
        key,
    });
    Ok(Some(parsed.render()))
}

/// A usable property name: non-empty, no YAML structure characters.
/// Spaces are fine (Obsidian allows them).
pub(crate) fn validate_key(key: &str) -> Result<String, String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("Property name cannot be empty".to_string());
    }
    if key.contains([':', '#', '\n', '\r', '[', ']', '{', '}', ',']) {
        return Err(format!("'{key}' is not a valid property name"));
    }
    if key.starts_with(['-', '?', '!', '&', '*', '|', '>', '%', '@', '`', '"', '\'']) {
        return Err(format!("'{key}' is not a valid property name"));
    }
    Ok(key.to_string())
}

fn editable_block(block: Option<&str>) -> Result<Block, String> {
    let Some(block) = block else {
        return Err("This note has no frontmatter".to_string());
    };
    Block::parse(block)
        .ok_or_else(|| "Frontmatter is malformed; refusing to rewrite it".to_string())
}

// ---- block segmentation -------------------------------------------------

enum Segment {
    /// Comments, blank lines and anything not understood: preserved.
    Raw(Vec<String>),
    /// One top-level key and every line that belongs to it.
    Entry { key: String, lines: Vec<String> },
}

struct Block {
    /// Opening fence line verbatim (BOM included when present).
    opening: String,
    /// Closing fence line verbatim (`---` or `...`).
    closing: String,
    newline: String,
    trailing_newline: bool,
    segments: Vec<Segment>,
}

impl Block {
    fn parse(block: &str) -> Option<Block> {
        let newline = if block.contains("\r\n") { "\r\n" } else { "\n" };
        let trailing_newline = block.ends_with('\n') || block.ends_with('\r');
        let mut lines: Vec<String> = block
            .split('\n')
            .map(|line| line.strip_suffix('\r').unwrap_or(line).to_string())
            .collect();
        if trailing_newline {
            lines.pop();
        }
        if lines.len() < 2 {
            return None;
        }
        let opening = lines.first()?.clone();
        let closing = lines.last()?.clone();
        if !is_fence(&opening, false) || !is_fence(&closing, true) {
            return None;
        }
        let inner = &lines[1..lines.len() - 1];

        let mut segments: Vec<Segment> = Vec::new();
        // The entry continuation lines (indented, block-sequence items)
        // belong to, even across interleaved comment/blank lines.
        let mut current: Option<usize> = None;
        for line in inner {
            if let Some(key) = top_level_key(line) {
                segments.push(Segment::Entry {
                    key,
                    lines: vec![line.clone()],
                });
                current = Some(segments.len() - 1);
            } else if is_continuation(line) {
                match current.and_then(|index| segments.get_mut(index)) {
                    Some(Segment::Entry { lines, .. }) => lines.push(line.clone()),
                    _ => push_raw(&mut segments, line),
                }
            } else {
                push_raw(&mut segments, line);
            }
        }
        Some(Block {
            opening,
            closing,
            newline: newline.to_string(),
            trailing_newline,
            segments,
        })
    }

    fn render(&self) -> String {
        let mut lines: Vec<&str> = vec![&self.opening];
        for segment in &self.segments {
            match segment {
                Segment::Raw(raw) => lines.extend(raw.iter().map(String::as_str)),
                Segment::Entry { lines: entry, .. } => {
                    lines.extend(entry.iter().map(String::as_str))
                }
            }
        }
        lines.push(&self.closing);
        let mut out = lines.join(&self.newline);
        if self.trailing_newline {
            out.push_str(&self.newline);
        }
        out
    }
}

fn push_raw(segments: &mut Vec<Segment>, line: &str) {
    match segments.last_mut() {
        Some(Segment::Raw(lines)) => lines.push(line.to_string()),
        _ => segments.push(Segment::Raw(vec![line.to_string()])),
    }
}

fn is_fence(line: &str, closing: bool) -> bool {
    let line = line.strip_prefix('\u{feff}').unwrap_or(line);
    let line = line.trim_end_matches([' ', '\t']);
    line == "---" || (closing && line == "...")
}

/// The key of a top-level `key:` line, or `None` when the line is not
/// one. `key:value` (no space) is a plain scalar in YAML, not a mapping,
/// so it is not a key; quoted keys are unquoted.
fn top_level_key(line: &str) -> Option<String> {
    if line.starts_with([' ', '\t', '-', '#']) || line.trim().is_empty() {
        return None;
    }
    if line.starts_with(['"', '\'']) {
        let quote = line.chars().next()?;
        let rest = &line[quote.len_utf8()..];
        let end = rest.find(quote)?;
        let after = rest[end + 1..].strip_prefix(':')?;
        if after.is_empty() || after.starts_with([' ', '\t']) {
            return unquote(&line[..end + 2]);
        }
        return None;
    }
    let colon = line.find(':')?;
    let key = line[..colon].trim_end();
    if key.is_empty() || key.contains(['[', ']', '{', '}', ',']) {
        return None;
    }
    let after = &line[colon + 1..];
    if after.is_empty() || after.starts_with([' ', '\t']) {
        Some(key.to_string())
    } else {
        None
    }
}

/// Lines that belong to the preceding entry: indented lines and
/// block-sequence items (which YAML allows at the parent's indent).
fn is_continuation(line: &str) -> bool {
    line.starts_with([' ', '\t']) && !line.trim().is_empty()
        || line == "-"
        || line.starts_with("- ")
}

// ---- value parsing ------------------------------------------------------

fn parse_value(key: &str, lines: &[String]) -> PropValue {
    let Some(first) = lines.first() else {
        return PropValue::Raw(String::new());
    };
    let Some(rest) = value_rest(first) else {
        return PropValue::Raw(first.clone());
    };
    let continuation = &lines[1..];
    let is_tags = key.eq_ignore_ascii_case("tags") || key.eq_ignore_ascii_case("tag");

    if rest.is_empty() || rest.starts_with('#') {
        if continuation.is_empty() {
            return if is_tags {
                PropValue::Tags(Vec::new())
            } else {
                PropValue::Empty
            };
        }
        if let Some(items) = block_list(continuation) {
            return if is_tags {
                PropValue::Tags(items)
            } else {
                PropValue::List(items)
            };
        }
        return PropValue::Raw(continuation.join("\n"));
    }

    // Anything with continuation lines beyond a block list is a shape
    // this subset does not re-serialize: block scalars, nested maps,
    // multiline plain/flow values.
    if !continuation.is_empty() {
        return PropValue::Raw(format!("{rest}\n{}", continuation.join("\n")));
    }

    if let Some(items) = inline_list(rest) {
        return if is_tags {
            PropValue::Tags(items)
        } else {
            PropValue::List(items)
        };
    }
    if rest.starts_with(['{', '|', '>', '&', '*', '!']) {
        return PropValue::Raw(rest.to_string());
    }
    if rest.starts_with(['"', '\'']) {
        return match unquote_with_comment(rest) {
            Some(text) => text_or_tags(text, is_tags),
            None => PropValue::Raw(rest.to_string()),
        };
    }
    let plain = strip_comment(rest);
    match plain.to_lowercase().as_str() {
        "true" => return PropValue::Bool(true),
        "false" => return PropValue::Bool(false),
        "null" | "~" => return PropValue::Empty,
        _ => {}
    }
    if is_number(plain) {
        return PropValue::Number(plain.to_string());
    }
    if is_date(plain) {
        return PropValue::Date(plain.to_string());
    }
    text_or_tags(plain.to_string(), is_tags)
}

/// The value text after `key:` on an entry's first line.
fn value_rest(line: &str) -> Option<&str> {
    if line.starts_with(['"', '\'']) {
        let quote = line.chars().next()?;
        let rest = &line[quote.len_utf8()..];
        let end = rest.find(quote)?;
        let after = rest[end + 1..].strip_prefix(':')?;
        return Some(after.trim());
    }
    line.split_once(':').map(|(_, rest)| rest.trim())
}

fn text_or_tags(text: String, is_tags: bool) -> PropValue {
    if is_tags {
        if text.is_empty() {
            PropValue::Tags(Vec::new())
        } else {
            PropValue::Tags(vec![text.trim_start_matches('#').to_string()])
        }
    } else {
        PropValue::Text(text)
    }
}

/// Block-sequence items (`- item`) when every continuation line is one
/// with a scalar item; `None` for nested maps and other shapes.
fn block_list(lines: &[String]) -> Option<Vec<String>> {
    let mut items = Vec::new();
    for line in lines {
        let item = line.trim_start().strip_prefix('-')?;
        if !item.is_empty() && !item.starts_with([' ', '\t']) {
            return None;
        }
        let item = item.trim();
        if item.is_empty() || item.starts_with(['{', '[', '|', '>', '&', '*', '!']) {
            return None;
        }
        // `- key: value` is a list of maps, not scalars.
        if top_level_key(item).is_some() {
            return None;
        }
        let value = if item.starts_with(['"', '\'']) {
            unquote_with_comment(item)?
        } else {
            strip_comment(item).to_string()
        };
        items.push(value);
    }
    Some(items)
}

/// `[a, "b, c"]` flow list of scalars.
fn inline_list(rest: &str) -> Option<Vec<String>> {
    let inner = rest.strip_prefix('[')?;
    let inner = match inner.strip_suffix(']') {
        Some(inner) => inner,
        None => {
            // Trailing comment after the closing bracket.
            let end = inner.rfind(']')?;
            let tail = inner[end + 1..].trim();
            if !tail.starts_with('#') {
                return None;
            }
            &inner[..end]
        }
    };
    if inner.trim().is_empty() {
        return Some(Vec::new());
    }
    let mut items = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut chars = inner.chars().peekable();
    while let Some(ch) = chars.next() {
        match quote {
            Some('"') => {
                current.push(ch);
                if ch == '\\' {
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                } else if ch == '"' {
                    quote = None;
                }
            }
            Some('\'') => {
                current.push(ch);
                if ch == '\'' {
                    if chars.peek() == Some(&'\'') {
                        current.push(chars.next()?);
                    } else {
                        quote = None;
                    }
                }
            }
            _ => match ch {
                '"' | '\'' => {
                    quote = Some(ch);
                    current.push(ch);
                }
                ',' => {
                    items.push(inline_item(&current)?);
                    current.clear();
                }
                '[' | ']' | '{' | '}' => return None,
                _ => current.push(ch),
            },
        }
    }
    if quote.is_some() {
        return None;
    }
    items.push(inline_item(&current)?);
    Some(items)
}

fn inline_item(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Some(String::new());
    }
    if raw.starts_with(['"', '\'']) {
        unquote(raw)
    } else {
        Some(raw.to_string())
    }
}

/// A plain scalar without its trailing ` # comment`.
fn strip_comment(text: &str) -> &str {
    match text.find(" #") {
        Some(index) => text[..index].trim_end(),
        None => text,
    }
}

fn unquote_with_comment(text: &str) -> Option<String> {
    let quote = text.chars().next()?;
    // Find the closing quote, then allow only a comment after it.
    let mut index = quote.len_utf8();
    let bytes = text.as_bytes();
    while index < bytes.len() {
        match bytes[index] {
            b'\\' if quote == '"' => index += 2,
            byte if byte == quote as u8 => {
                if quote == '\'' && bytes.get(index + 1) == Some(&b'\'') {
                    index += 2;
                    continue;
                }
                let tail = text[index + 1..].trim();
                if tail.is_empty() || tail.starts_with('#') {
                    return unquote(&text[..index + 1]);
                }
                return None;
            }
            _ => index += 1,
        }
    }
    None
}

fn unquote(text: &str) -> Option<String> {
    if text.len() < 2 {
        return None;
    }
    if let Some(inner) = text.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')) {
        return Some(inner.replace("''", "'"));
    }
    let inner = text.strip_prefix('"').and_then(|t| t.strip_suffix('"'))?;
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next()? {
            'n' => out.push('\n'),
            't' => out.push('\t'),
            'r' => out.push('\r'),
            '0' => out.push('\0'),
            '"' => out.push('"'),
            '\\' => out.push('\\'),
            '/' => out.push('/'),
            'u' => {
                let hex: String = chars.by_ref().take(4).collect();
                let code = u32::from_str_radix(&hex, 16).ok()?;
                out.push(char::from_u32(code)?);
            }
            _ => return None,
        }
    }
    Some(out)
}

// ---- serialization ------------------------------------------------------

fn serialize_entry(key: &str, value: &PropValue) -> Vec<String> {
    let key = serialize_key(key);
    match value {
        PropValue::Text(text) => vec![format!("{key}: {}", serialize_scalar(text))],
        PropValue::Number(number) => vec![format!("{key}: {number}")],
        PropValue::Bool(value) => vec![format!("{key}: {value}")],
        PropValue::Date(date) => vec![format!("{key}: {date}")],
        PropValue::Empty => vec![format!("{key}:")],
        PropValue::List(items) | PropValue::Tags(items) => {
            if items.is_empty() {
                vec![format!("{key}: []")]
            } else {
                let mut lines = vec![format!("{key}:")];
                lines.extend(
                    items
                        .iter()
                        .map(|item| format!("  - {}", serialize_scalar(item))),
                );
                lines
            }
        }
        // Raw values are never written back (the UI offers no edit), but
        // if one reaches here it goes out as-is rather than vanishing.
        PropValue::Raw(raw) => vec![format!("{key}: {raw}")],
    }
}

fn serialize_key(key: &str) -> String {
    if validate_key(key).is_ok() && !key.contains(" #") {
        key.to_string()
    } else {
        quote(key)
    }
}

/// A scalar, double-quoted when plain YAML would read it back as
/// something else (a bool, a number, a comment, structure…).
fn serialize_scalar(text: &str) -> String {
    if needs_quote(text) {
        quote(text)
    } else {
        text.to_string()
    }
}

fn needs_quote(text: &str) -> bool {
    if text.is_empty() || text.trim() != text {
        return true;
    }
    if text.contains(['\n', '\r', '\t']) || text.contains(": ") || text.ends_with(':') {
        return true;
    }
    if text.contains(" #") || text.starts_with('#') {
        return true;
    }
    if text.starts_with([
        '!', '&', '*', '[', ']', '{', '}', ',', '|', '>', '@', '`', '%', '"', '\'',
    ]) {
        return true;
    }
    if matches!(text, "-" | "?" | ":") || ["- ", "? ", ": "].iter().any(|p| text.starts_with(p)) {
        return true;
    }
    let lower = text.to_lowercase();
    if matches!(
        lower.as_str(),
        "true" | "false" | "yes" | "no" | "on" | "off" | "y" | "n" | "null" | "~"
    ) {
        return true;
    }
    is_number(text) || is_date(text)
}

fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

// ---- scalar classification ----------------------------------------------

/// YAML-core-style number: optional sign, digits with an optional
/// fraction and exponent (underscores between digits allowed), plus the
/// `.inf`/`.nan` spellings.
pub(crate) fn is_number(text: &str) -> bool {
    let text = text.trim();
    let lower = text.to_lowercase();
    if matches!(lower.as_str(), ".inf" | "-.inf" | "+.inf" | ".nan") {
        return true;
    }
    let body = text
        .strip_prefix(['-', '+'])
        .unwrap_or(text)
        .replace('_', "");
    if body.is_empty() {
        return false;
    }
    let (mantissa, exponent) = match body.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, Some(exponent)),
        None => (body.as_str(), None),
    };
    if let Some(exponent) = exponent {
        let exponent = exponent.strip_prefix(['-', '+']).unwrap_or(exponent);
        if exponent.is_empty() || !exponent.chars().all(|c| c.is_ascii_digit()) {
            return false;
        }
    }
    let mut parts = mantissa.splitn(2, '.');
    let whole = parts.next().unwrap_or_default();
    let fraction = parts.next();
    let whole_ok = !whole.is_empty() && whole.chars().all(|c| c.is_ascii_digit());
    match fraction {
        None => whole_ok,
        Some(fraction) => {
            let fraction_ok = !fraction.is_empty() && fraction.chars().all(|c| c.is_ascii_digit());
            (whole_ok || whole.is_empty()) && fraction_ok
        }
    }
}

/// `YYYY-MM-DD`, optionally followed by a time (`T` or space separated).
/// The date part must be a real calendar date.
pub(crate) fn is_date(text: &str) -> bool {
    let text = text.trim();
    let bytes = text.as_bytes();
    if bytes.len() < 10
        || !bytes[..4].iter().all(u8::is_ascii_digit)
        || bytes[4] != b'-'
        || !bytes[5..7].iter().all(u8::is_ascii_digit)
        || bytes[7] != b'-'
        || !bytes[8..10].iter().all(u8::is_ascii_digit)
    {
        return false;
    }
    if bytes.len() > 10 && !matches!(bytes[10], b'T' | b't' | b' ') {
        return false;
    }
    let number = |range: std::ops::Range<usize>| {
        text.get(range)
            .and_then(|part| part.parse::<u32>().ok())
            .unwrap_or(0)
    };
    let (year, month, day) = (number(0..4), number(5..7), number(8..10));
    if !(1..=12).contains(&month) || day == 0 {
        return false;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            if leap {
                29
            } else {
                28
            }
        }
    };
    day <= days
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOCK: &str = "---\n# a comment\ntitle: Hello\ncount: 42\nratio: 1.5\ndone: true\ndue: 2026-12-25\ntags: [alpha, beta]\naliases:\n  - First\n  - Second\nempty:\ncustom: keep me\n---\n";

    #[test]
    fn parses_typed_properties() {
        let props = parse(Some(BLOCK));
        let by_key = |key: &str| {
            props
                .iter()
                .find(|prop| prop.key == key)
                .map(|prop| prop.value.clone())
        };
        assert_eq!(by_key("title"), Some(PropValue::Text("Hello".into())));
        assert_eq!(by_key("count"), Some(PropValue::Number("42".into())));
        assert_eq!(by_key("ratio"), Some(PropValue::Number("1.5".into())));
        assert_eq!(by_key("done"), Some(PropValue::Bool(true)));
        assert_eq!(by_key("due"), Some(PropValue::Date("2026-12-25".into())));
        assert_eq!(
            by_key("tags"),
            Some(PropValue::Tags(vec!["alpha".into(), "beta".into()]))
        );
        assert_eq!(
            by_key("aliases"),
            Some(PropValue::List(vec!["First".into(), "Second".into()]))
        );
        assert_eq!(by_key("empty"), Some(PropValue::Empty));
        assert_eq!(parse(None), Vec::new());
    }

    #[test]
    fn complex_values_are_raw_and_read_only() {
        let block = "---\nnested:\n  sub: 1\nblock: |\n  multi\n  line\nflow: {a: 1}\nanchor: &x 1\nplain: one\n---\n";
        let props = parse(Some(block));
        for key in ["nested", "block", "flow", "anchor"] {
            let prop = props.iter().find(|prop| prop.key == key);
            assert!(
                matches!(prop.map(|p| &p.value), Some(PropValue::Raw(_))),
                "{key} should be raw, got {prop:?}"
            );
        }
        // Editing another key leaves every raw segment byte-identical.
        let index = props.iter().position(|prop| prop.key == "plain");
        let edited = set_at(
            Some(block),
            index.unwrap_or(0),
            &PropValue::Text("two".into()),
        );
        assert_eq!(
            edited.ok().flatten().as_deref(),
            Some(
                "---\nnested:\n  sub: 1\nblock: |\n  multi\n  line\nflow: {a: 1}\nanchor: &x 1\nplain: two\n---\n"
            )
        );
    }

    #[test]
    fn edit_preserves_comments_unknown_keys_and_order() {
        let props = parse(Some(BLOCK));
        let index = props
            .iter()
            .position(|prop| prop.key == "count")
            .unwrap_or(0);
        let edited = set_at(Some(BLOCK), index, &PropValue::Number("43".into()));
        let expected = BLOCK.replace("count: 42", "count: 43");
        assert_eq!(edited.ok().flatten().as_deref(), Some(expected.as_str()));
    }

    #[test]
    fn add_creates_block_and_appends_to_existing() {
        let created = add(None, "status", &PropValue::Text("draft".into()));
        assert_eq!(
            created.ok().flatten().as_deref(),
            Some("---\nstatus: draft\n---\n")
        );

        let appended = add(Some(BLOCK), "status", &PropValue::Text("draft".into()));
        let expected = BLOCK.replace("custom: keep me\n", "custom: keep me\nstatus: draft\n");
        assert_eq!(appended.ok().flatten().as_deref(), Some(expected.as_str()));

        // Empty existing block gains the property inside its fences.
        let filled = add(Some("---\n---\n"), "a", &PropValue::Bool(true));
        assert_eq!(
            filled.ok().flatten().as_deref(),
            Some("---\na: true\n---\n")
        );
    }

    #[test]
    fn add_refuses_duplicate_and_invalid_keys() {
        assert!(add(Some(BLOCK), "title", &PropValue::Text("x".into())).is_err());
        assert!(add(None, "", &PropValue::Text("x".into())).is_err());
        assert!(add(None, "a: b", &PropValue::Text("x".into())).is_err());
        assert!(add(None, "#nope", &PropValue::Text("x".into())).is_err());
    }

    #[test]
    fn remove_drops_only_that_key() {
        let props = parse(Some(BLOCK));
        let index = props
            .iter()
            .position(|prop| prop.key == "aliases")
            .unwrap_or(0);
        let removed = remove_at(Some(BLOCK), index);
        let expected = BLOCK.replace("aliases:\n  - First\n  - Second\n", "");
        assert_eq!(removed.ok().flatten().as_deref(), Some(expected.as_str()));
    }

    #[test]
    fn removing_last_property_drops_block_unless_comments_remain() {
        let removed = remove_at(Some("---\nonly: 1\n---\n"), 0);
        assert_eq!(removed.ok().flatten(), None);

        let kept = remove_at(Some("---\n# keep me\nonly: 1\n---\n"), 0);
        assert_eq!(
            kept.ok().flatten().as_deref(),
            Some("---\n# keep me\n---\n")
        );
    }

    #[test]
    fn duplicate_keys_are_addressed_by_index() {
        let block = "---\na: 1\na: 2\n---\n";
        let edited = set_at(Some(block), 1, &PropValue::Number("3".into()));
        assert_eq!(
            edited.ok().flatten().as_deref(),
            Some("---\na: 1\na: 3\n---\n")
        );
    }

    #[test]
    fn lists_and_tags_round_trip_through_block_style() {
        let block = "---\ntags: [alpha, beta]\n---\n";
        let edited = set_at(
            Some(block),
            0,
            &PropValue::Tags(vec!["alpha".into(), "project/gamma".into()]),
        );
        let edited = edited.ok().flatten().unwrap_or_default();
        assert_eq!(edited, "---\ntags:\n  - alpha\n  - project/gamma\n---\n");
        assert_eq!(
            parse(Some(&edited))[0].value,
            PropValue::Tags(vec!["alpha".into(), "project/gamma".into()])
        );

        let emptied = set_at(Some(&edited), 0, &PropValue::Tags(Vec::new()));
        assert_eq!(
            emptied.ok().flatten().as_deref(),
            Some("---\ntags: []\n---\n")
        );
    }

    #[test]
    fn text_that_looks_like_other_types_is_quoted() {
        for text in ["true", "42", "2026-01-01", "a: b", "#tag", "yes", ""] {
            let block = add(None, "k", &PropValue::Text(text.into()))
                .ok()
                .flatten()
                .unwrap_or_default();
            assert_eq!(
                parse(Some(&block))[0].value,
                PropValue::Text(text.into()),
                "round-trip of {text:?} via {block:?}"
            );
        }
    }

    #[test]
    fn quoted_scalars_and_comments_parse() {
        let block = "---\na: \"hi: there\" # note\nb: 'it''s'\nc: plain # comment\nd: http://example.com\n---\n";
        let props = parse(Some(block));
        assert_eq!(props[0].value, PropValue::Text("hi: there".into()));
        assert_eq!(props[1].value, PropValue::Text("it's".into()));
        assert_eq!(props[2].value, PropValue::Text("plain".into()));
        assert_eq!(props[3].value, PropValue::Text("http://example.com".into()));
    }

    #[test]
    fn crlf_bom_and_document_end_fence_survive_edits() {
        let block = "\u{feff}---\r\ntitle: Hi\r\nother: 1\r\n...\r\n";
        let edited = set_at(Some(block), 0, &PropValue::Text("Yo".into()));
        assert_eq!(
            edited.ok().flatten().as_deref(),
            Some("\u{feff}---\r\ntitle: Yo\r\nother: 1\r\n...\r\n")
        );
    }

    #[test]
    fn scalar_tags_and_empty_tags() {
        let props = parse(Some("---\ntags: solo\n---\n"));
        assert_eq!(props[0].value, PropValue::Tags(vec!["solo".into()]));
        let props = parse(Some("---\ntags:\n---\n"));
        assert_eq!(props[0].value, PropValue::Tags(Vec::new()));
    }

    #[test]
    fn from_edit_validates_types() {
        assert!(PropValue::from_edit(PropKind::Number, "abc").is_err());
        assert!(PropValue::from_edit(PropKind::Number, "-3.5e2").is_ok());
        assert!(PropValue::from_edit(PropKind::Date, "2026-02-30").is_err());
        assert!(PropValue::from_edit(PropKind::Date, "2024-02-29").is_ok());
        assert!(PropValue::from_edit(PropKind::Date, "2026-13-01").is_err());
        assert_eq!(
            PropValue::from_edit(PropKind::Checkbox, "yes").ok(),
            Some(PropValue::Bool(true))
        );
        assert_eq!(
            PropValue::from_edit(PropKind::Tags, "#a, b/c, ,").ok(),
            Some(PropValue::Tags(vec!["a".into(), "b/c".into()]))
        );
    }

    #[test]
    fn rename_preserves_value_comment_and_other_keys() {
        let block = "---\n# keep\ncourse: CSE 301 # main\ntags: [a]\n---\n";
        let renamed = rename_at(Some(block), 0, "subject");
        assert_eq!(
            renamed.ok().flatten().as_deref(),
            Some("---\n# keep\nsubject: CSE 301 # main\ntags: [a]\n---\n")
        );
        assert!(rename_at(Some(block), 0, "tags").is_err());
        assert!(rename_at(Some(block), 9, "x").is_err());
        assert_eq!(PropKind::from_label("Date"), Some(PropKind::Date));
        assert_eq!(PropKind::from_label("Nope"), None);
    }

    #[test]
    fn malformed_block_is_never_rewritten() {
        assert!(set_at(Some("not frontmatter"), 0, &PropValue::Bool(true)).is_err());
        assert!(remove_at(Some("---\nonly one fence"), 0).is_err());
        assert_eq!(parse(Some("garbage")), Vec::new());
    }
}
