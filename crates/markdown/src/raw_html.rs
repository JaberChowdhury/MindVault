//! Raw HTML, read through a safe subset.
//!
//! A note may carry HTML markdown has no spelling for — `<details>`,
//! `<kbd>`, a `<div>` around markdown, a table pasted from a web page —
//! and Obsidian paints it. This module is the one place that decides
//! what of it paints: a closed set of presentational tags becomes marks
//! or blocks, everything else is preserved verbatim for the round trip
//! and painted inert. Nothing here executes, fetches, or follows an
//! event handler; a `<script>` is text the file keeps and the preview
//! refuses to show as anything but a placeholder.
//!
//! The functions are pure string work so the parser, the gpui renderer
//! and the HTML exporter all read the same subset the same way.

/// One HTML tag as written: `<a href="x">`, `</b>`, `<br/>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tag {
    /// The element name, lowercased.
    pub name: String,
    pub closing: bool,
    pub self_closing: bool,
    /// Attributes as written, names lowercased, values entity-decoded.
    /// A valueless attribute (`open`, `checked`) carries `None`.
    pub attrs: Vec<(String, Option<String>)>,
}

impl Tag {
    /// An attribute's value, when it was written with one.
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(at, _)| at == name)
            .and_then(|(_, value)| value.as_deref())
    }

    /// Whether the attribute was written at all, valued or not.
    pub fn has_attr(&self, name: &str) -> bool {
        self.attrs.iter().any(|(at, _)| at == name)
    }
}

/// Read `raw` as one tag. `None` for anything that is not a tag — an HTML
/// comment, a doctype, a processing instruction, or text with angles in
/// it — which the caller preserves as-is.
pub fn parse_tag(raw: &str) -> Option<Tag> {
    let raw = raw.trim();
    let inner = raw.strip_prefix('<')?.strip_suffix('>')?;
    if inner.starts_with(['!', '?']) {
        return None;
    }
    let (closing, inner) = match inner.strip_prefix('/') {
        Some(rest) => (true, rest),
        None => (false, inner),
    };
    let inner = inner.trim_start();
    let name_end = inner
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .unwrap_or(inner.len());
    let name = &inner[..name_end];
    if name.is_empty() || !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return None;
    }
    let mut rest = inner[name_end..].trim();
    let self_closing = rest.ends_with('/');
    if self_closing {
        rest = rest[..rest.len() - 1].trim_end();
    }
    let mut attrs = Vec::new();
    while !rest.is_empty() {
        let name_end = rest
            .find(|c: char| c.is_whitespace() || c == '=')
            .unwrap_or(rest.len());
        let attr = &rest[..name_end];
        if attr.is_empty() {
            break;
        }
        rest = rest[name_end..].trim_start();
        let value = if let Some(after) = rest.strip_prefix('=') {
            let after = after.trim_start();
            match after.chars().next() {
                Some(quote @ ('"' | '\'')) => {
                    let body = &after[quote.len_utf8()..];
                    let end = body.find(quote).unwrap_or(body.len());
                    rest = body[end..].strip_prefix(quote).unwrap_or("");
                    Some(decode_entities(&body[..end]))
                }
                _ => {
                    let end = after.find(char::is_whitespace).unwrap_or(after.len());
                    rest = &after[end..];
                    Some(decode_entities(&after[..end]))
                }
            }
        } else {
            None
        };
        attrs.push((attr.to_ascii_lowercase(), value));
        rest = rest.trim_start();
    }
    Some(Tag {
        name: name.to_ascii_lowercase(),
        closing,
        self_closing,
        attrs,
    })
}

/// Elements whose content is code, not prose: painted as a placeholder,
/// preserved whole, never run. `style` and `title` join the script
/// family because their text is not the note's text either.
pub fn is_opaque(name: &str) -> bool {
    matches!(
        name,
        "script"
            | "style"
            | "iframe"
            | "object"
            | "embed"
            | "form"
            | "title"
            | "noscript"
            | "template"
            | "svg"
            | "math"
            | "canvas"
            | "video"
            | "audio"
    )
}

/// Whether a URL may be followed or painted: web, mail, phone, a
/// fragment, or a relative path. `javascript:`, `data:text/html` and
/// friends are refused — a note is not a program.
pub fn safe_url(url: &str) -> bool {
    let url = url.trim();
    if url.is_empty() {
        return false;
    }
    // Control characters and spaces inside a scheme are how `java\tscript:`
    // slips past a prefix check; a URL carrying them is not one we follow.
    if url.chars().any(|c| c.is_ascii_control()) {
        return false;
    }
    match url.split_once(':') {
        // No colon before any path separator: relative, fragment or query.
        None => true,
        Some((scheme, _)) if scheme.contains(['/', '?', '#']) => true,
        Some((scheme, rest)) => {
            let scheme = scheme.trim().to_ascii_lowercase();
            match scheme.as_str() {
                "http" | "https" | "mailto" | "tel" | "obsidian" => !rest.is_empty(),
                "data" => [
                    "data:image/png",
                    "data:image/gif",
                    "data:image/jpeg",
                    "data:image/webp",
                ]
                .iter()
                .any(|image| url.to_ascii_lowercase().starts_with(image)),
                _ => false,
            }
        }
    }
}

/// Decode the entities HTML writes in text and attribute values: the
/// named five, `&nbsp;`, and numeric references. An unknown entity is
/// left as written rather than guessed at.
pub fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let Some(end) = tail.find(';').filter(|end| *end <= 12) else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let entity = &tail[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{00a0}'),
            _ => entity.strip_prefix('#').and_then(|digits| {
                let code = match digits.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok(),
                    None => digits.parse().ok(),
                }?;
                char::from_u32(code)
            }),
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &tail[end + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The text an HTML fragment shows: tags dropped, entities decoded,
/// opaque elements' contents dropped with them, block boundaries and
/// `<br>` as line breaks, runs of blank lines collapsed. This is what
/// an unknown element paints — its words, never its machinery.
pub fn text_of(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    let mut opaque: Option<String> = None;
    while !rest.is_empty() {
        if let Some(open) = rest.find('<') {
            if opaque.is_none() {
                out.push_str(&decode_entities(&rest[..open]));
            }
            let tail = &rest[open..];
            // An HTML comment shows nothing and ends at its own marker.
            if let Some(comment) = tail.strip_prefix("<!--") {
                let end = comment.find("-->").map_or(comment.len(), |at| at + 3);
                rest = &comment[end.min(comment.len())..];
                continue;
            }
            let Some(end) = tag_end(tail) else {
                if opaque.is_none() {
                    out.push_str(&decode_entities(tail));
                }
                break;
            };
            let raw = &tail[..end];
            rest = &tail[end..];
            let Some(tag) = parse_tag(raw) else {
                continue;
            };
            match &opaque {
                Some(name) if tag.closing && &tag.name == name => opaque = None,
                Some(_) => {}
                None if !tag.closing && is_opaque(&tag.name) && !tag.self_closing => {
                    opaque = Some(tag.name);
                }
                None => {
                    if matches!(
                        tag.name.as_str(),
                        "br" | "p"
                            | "div"
                            | "li"
                            | "tr"
                            | "h1"
                            | "h2"
                            | "h3"
                            | "h4"
                            | "h5"
                            | "h6"
                            | "blockquote"
                            | "pre"
                            | "hr"
                            | "details"
                            | "summary"
                            | "section"
                            | "article"
                            | "figure"
                            | "figcaption"
                            | "table"
                    ) && !out.ends_with('\n')
                        && !out.is_empty()
                    {
                        out.push('\n');
                    }
                    if tag.name == "li" && !tag.closing {
                        out.push_str("- ");
                    }
                    if matches!(tag.name.as_str(), "td" | "th")
                        && !tag.closing
                        && !out.is_empty()
                        && !out.ends_with(['\n', ' '])
                    {
                        out.push_str(" | ");
                    }
                    if tag.name == "img" && !tag.closing {
                        if let Some(alt) = tag.attr("alt").filter(|alt| !alt.is_empty()) {
                            out.push_str(alt);
                        }
                    }
                }
            }
        } else {
            if opaque.is_none() {
                out.push_str(&decode_entities(rest));
            }
            break;
        }
    }
    // Collapse the blank lines block boundaries leave behind.
    let mut lines: Vec<&str> = Vec::new();
    for line in out.lines() {
        let line = line.trim();
        if line.is_empty() && lines.last().is_some_and(|last: &&str| last.is_empty()) {
            continue;
        }
        lines.push(line);
    }
    while lines.first().is_some_and(|line| line.is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

/// The byte length of the tag `tail` opens with, quotes honoured, or
/// `None` where the `<` opens no tag at all.
pub fn tag_end(tail: &str) -> Option<usize> {
    let bytes = tail.as_bytes();
    if bytes.first() != Some(&b'<') {
        return None;
    }
    let mut quote: Option<u8> = None;
    for (ix, &byte) in bytes.iter().enumerate().skip(1) {
        match quote {
            Some(open) if byte == open => quote = None,
            Some(_) => {}
            None if byte == b'"' || byte == b'\'' => quote = Some(byte),
            None if byte == b'>' => return Some(ix + 1),
            None if byte == b'<' => return None,
            None => {}
        }
    }
    None
}

/// A `<details>` block taken apart: its summary (the fold's label), the
/// markdown or HTML inside it, and whether it was written open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Details {
    pub summary: String,
    pub body: String,
    pub open: bool,
}

/// Take a raw HTML block apart as `<details>`, when that is what it is.
pub fn details_of(raw: &str) -> Option<Details> {
    let trimmed = raw.trim();
    let end = tag_end(trimmed)?;
    let tag = parse_tag(&trimmed[..end])?;
    if tag.name != "details" || tag.closing {
        return None;
    }
    let mut body = trimmed[end..].trim();
    if let Some(close) = body.rfind("</details>") {
        body = body[..close].trim();
    }
    // The summary, wherever it sits at the body's head.
    let mut summary = String::from("Details");
    if let Some(at) = body.find("<summary") {
        let tail = &body[at..];
        if let Some(open_end) = tag_end(tail)
            && let Some(close) = tail[open_end..].find("</summary>")
        {
            let text = text_of(&tail[open_end..open_end + close]);
            if !text.is_empty() {
                summary = text;
            }
            let after = &tail[open_end + close + "</summary>".len()..];
            let before = &body[..at];
            let joined = format!("{}\n\n{}", before.trim(), after.trim());
            return Some(Details {
                summary,
                body: joined.trim().to_string(),
                open: tag.has_attr("open"),
            });
        }
    }
    Some(Details {
        summary,
        body: body.to_string(),
        open: tag.has_attr("open"),
    })
}

/// A container element (`<div>`, `<section>`, …) taken apart into the
/// markdown or HTML it wraps, when the whole block is that one element.
/// The wrapper's attributes — class, style, alignment — are the file's
/// to keep; only the inside is read here.
pub fn container_of(raw: &str) -> Option<(String, String)> {
    let trimmed = raw.trim();
    let end = tag_end(trimmed)?;
    let tag = parse_tag(&trimmed[..end])?;
    if tag.closing
        || tag.self_closing
        || !matches!(
            tag.name.as_str(),
            "div"
                | "section"
                | "article"
                | "aside"
                | "main"
                | "figure"
                | "blockquote"
                | "center"
                | "span"
                | "p"
                | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
                | "li"
                | "figcaption"
        )
    {
        return None;
    }
    let close = format!("</{}>", tag.name);
    let body = trimmed[end..].trim();
    let body = body.strip_suffix(&close).unwrap_or(body).trim();
    Some((tag.name, body.to_string()))
}

/// The first element a raw block opens with, when it opens with one:
/// what a placeholder names (`script`, `iframe`, a custom element).
pub fn first_element(raw: &str) -> Option<String> {
    let trimmed = raw.trim_start();
    let end = tag_end(trimmed)?;
    parse_tag(&trimmed[..end]).map(|tag| tag.name)
}

/// Whether a raw block is nothing but an HTML comment.
pub fn is_comment(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed.starts_with("<!--") && trimmed.ends_with("-->")
}

/// Sanitize a raw HTML block for HTML export: the safe subset written
/// back as HTML, opaque and unknown machinery dropped, event handlers
/// and unsafe URLs stripped from what remains. `inner` renders the
/// markdown inside a container or `<details>` — the exporter passes
/// its own renderer so nested markdown exports as it would anywhere.
pub fn sanitize_block(raw: &str, inner: &dyn Fn(&str) -> String) -> String {
    if is_comment(raw) {
        return String::new();
    }
    if let Some(details) = details_of(raw) {
        let open = if details.open { " open=\"\"" } else { "" };
        return format!(
            "<details{open}><summary>{}</summary>{}</details>",
            escape_text(&details.summary),
            inner(&details.body)
        );
    }
    if let Some((name, body)) = container_of(raw) {
        let rendered = inner(&body);
        return if name == "span" {
            rendered
        } else {
            format!("<{name}>{rendered}</{name}>")
        };
    }
    // Anything else: its words, escaped, as a paragraph — or nothing
    // where it held no words (a script, an iframe, a lone unknown tag).
    let text = text_of(raw);
    if text.is_empty() {
        String::new()
    } else {
        format!("<p>{}</p>", escape_text(&text).replace('\n', "<br>"))
    }
}

/// Escape text for HTML content.
pub fn escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}
