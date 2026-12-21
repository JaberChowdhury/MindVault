//! Rich-text paste: HTML in, sanitized markdown out.
//!
//! Copying from a browser or a word processor puts an HTML flavour on
//! the clipboard beside the plain text, and Obsidian turns that flavour
//! into markdown — headings stay headings, a list stays a list, a table
//! stays a table. gpui's clipboard carries no HTML flavour yet (its
//! platform layer accepts only `text/plain`, images and file paths), so
//! today this converter sees the fragments that arrive as text: HTML
//! copied out of an editor, a "copy as HTML" command, a web page's
//! source. It is deliberately the whole conversion in one pure function,
//! so the day gpui grows an HTML clipboard entry the editor only has to
//! hand the flavour to [`html_to_markdown`] instead of the text.
//!
//! Sanitizing is by construction, not by filtering: the renderer reads
//! a closed set of elements and, of their attributes, only `href`,
//! `src`, `alt`, `title`, `start`, `align` and a code block's language
//! class. Event handlers, `style`, `class` and everything else are
//! never read, so they cannot survive. Opaque elements (script, style,
//! iframe, … — [`raw_html::is_opaque`]) are dropped with their contents,
//! and a link or image whose URL [`raw_html::safe_url`] refuses keeps
//! only its words. Nothing here fetches, runs or follows anything.

use crate::raw_html::{Tag, decode_entities, is_opaque, parse_tag, safe_url, tag_end};

/// Whether `text` is an HTML fragment rather than markdown that merely
/// mentions a tag. The fragment must *open* with markup — a browser's
/// `<!--StartFragment-->` marker counts — and its first element must be
/// one this converter knows, so `<https://example.com>`, an email in
/// angles and a paragraph that starts with a word and later says `<b>`
/// all stay markdown. A note whose first block is raw HTML the author
/// meant verbatim is the one casualty; paste-as-plain is its way in.
pub fn looks_like_html(text: &str) -> bool {
    let mut rest = text.trim_start_matches('\u{feff}').trim_start();
    // Browsers bracket the copied fragment with these comments; some
    // put a <meta> or a <style> for the fragment's classes first, and
    // Word opens with conditional comments. Skip that machinery and
    // judge the first element that carries content.
    loop {
        if let Some(comment) = rest.strip_prefix("<!--") {
            let Some(end) = comment.find("-->") else {
                return false;
            };
            rest = comment[end + 3..].trim_start();
            continue;
        }
        if !rest.starts_with('<') || !opens_markup(rest) {
            return false;
        }
        let Some(end) = tag_end(rest) else {
            return false;
        };
        let Some(tag) = parse_tag(&rest[..end]) else {
            // A doctype or processing instruction: skip and keep looking.
            if rest.starts_with("<!") || rest.starts_with("<?") {
                rest = rest[end..].trim_start();
                continue;
            }
            return false;
        };
        if tag.closing {
            return false;
        }
        if matches!(tag.name.as_str(), "meta" | "link" | "base") {
            rest = rest[end..].trim_start();
            continue;
        }
        if is_opaque(&tag.name) {
            // A fragment that opens with its stylesheet still has a body.
            let Some(after) = skip_opaque(rest, &tag.name) else {
                return false;
            };
            rest = after.trim_start();
            continue;
        }
        return KNOWN.contains(&tag.name.as_str());
    }
}

/// The elements the converter gives a meaning to. Anything else is
/// transparent — its children render in its place — but only a fragment
/// opening with one of these is claimed as HTML at all.
const KNOWN: &[&str] = &[
    "a",
    "abbr",
    "address",
    "article",
    "aside",
    "b",
    "blockquote",
    "body",
    "br",
    "caption",
    "cite",
    "code",
    "dd",
    "del",
    "details",
    "div",
    "dl",
    "dt",
    "em",
    "figcaption",
    "figure",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "html",
    "i",
    "img",
    "input",
    "kbd",
    "label",
    "li",
    "main",
    "mark",
    "nav",
    "ol",
    "p",
    "pre",
    "q",
    "s",
    "section",
    "small",
    "span",
    "strike",
    "strong",
    "sub",
    "summary",
    "sup",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "u",
    "ul",
];

/// Convert an HTML fragment to sanitized markdown: blocks separated by
/// a blank line, no trailing newline. A fragment with nothing but
/// machinery in it converts to the empty string.
pub fn html_to_markdown(html: &str) -> String {
    let root = parse(html);
    blocks(&root.children).join("\n\n")
}

// ---- parsing ---------------------------------------------------------------

#[derive(Debug)]
enum Node {
    Text(String),
    Element(Element),
}

#[derive(Debug)]
struct Element {
    name: String,
    attrs: Vec<(String, Option<String>)>,
    children: Vec<Node>,
}

impl Element {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(at, _)| at == name)
            .and_then(|(_, value)| value.as_deref())
    }

    fn has_attr(&self, name: &str) -> bool {
        self.attrs.iter().any(|(at, _)| at == name)
    }
}

/// Elements with no closing tag and no children.
const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

/// Read `html` into a forgiving little DOM. Malformed markup is the
/// norm in a clipboard fragment — unclosed `<li>`, a `<p>` the next
/// block implicitly ends, Word's namespaced tags — so the parser
/// auto-closes the elements HTML auto-closes and drops closing tags
/// that match nothing open, rather than failing the whole paste.
fn parse(html: &str) -> Element {
    let mut stack: Vec<Element> = vec![Element {
        name: String::new(),
        attrs: Vec::new(),
        children: Vec::new(),
    }];
    let mut rest = html;
    while !rest.is_empty() {
        let Some(open) = rest.find('<') else {
            push_text(&mut stack, rest);
            break;
        };
        if open > 0 {
            push_text(&mut stack, &rest[..open]);
            rest = &rest[open..];
        }
        // Comments — including Word's conditional ones — show nothing.
        if let Some(comment) = rest.strip_prefix("<!--") {
            let end = comment.find("-->").map_or(comment.len(), |at| at + 3);
            rest = &comment[end.min(comment.len())..];
            continue;
        }
        let Some(end) = tag_end(rest).filter(|_| opens_markup(rest)) else {
            // A `<` that opens no tag is a literal less-than: `a < b`
            // is arithmetic, not a bold element with attributes.
            push_text(&mut stack, "<");
            rest = &rest[1..];
            continue;
        };
        let raw = &rest[..end];
        let Some(tag) = parse_tag(raw) else {
            // Doctype, processing instruction, `<![CDATA[` opener: the
            // tag itself is machinery; what follows is judged afresh.
            rest = &rest[end..];
            continue;
        };
        rest = &rest[end..];
        if tag.closing {
            close(&mut stack, &tag.name);
            continue;
        }
        if is_opaque(&tag.name) && !tag.self_closing {
            // Dropped whole, contents included: a script's text is not
            // the note's text, and scanning it as markup would let a
            // stray `</p>` inside a string close real elements.
            rest = skip_opaque_body(rest, &tag.name);
            continue;
        }
        auto_close(&mut stack, &tag.name);
        let element = Element {
            name: tag.name.clone(),
            attrs: tag.attrs,
            children: Vec::new(),
        };
        if tag.self_closing || VOID.contains(&tag.name.as_str()) {
            push_node(&mut stack, Node::Element(element));
        } else {
            stack.push(element);
        }
    }
    while stack.len() > 1 {
        close_top(&mut stack);
    }
    match stack.pop() {
        Some(root) => root,
        None => Element {
            name: String::new(),
            attrs: Vec::new(),
            children: Vec::new(),
        },
    }
}

/// Whether the `<` at the head of `rest` can open markup at all: a
/// letter, a closing slash, a comment/doctype bang or a processing
/// instruction's question mark. Anything else is a literal less-than.
fn opens_markup(rest: &str) -> bool {
    rest[1..]
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?'))
}

fn push_node(stack: &mut [Element], node: Node) {
    if let Some(parent) = stack.last_mut() {
        parent.children.push(node);
    }
}

fn push_text(stack: &mut [Element], text: &str) {
    if !text.is_empty() {
        push_node(stack, Node::Text(decode_entities(text)));
    }
}

/// Close the innermost open element, attaching it to its parent.
fn close_top(stack: &mut Vec<Element>) {
    if stack.len() > 1
        && let Some(done) = stack.pop()
    {
        push_node(stack, Node::Element(done));
    }
}

/// A closing tag closes its element and anything left open inside it;
/// one that matches nothing open is ignored.
fn close(stack: &mut Vec<Element>, name: &str) {
    if let Some(at) = stack.iter().rposition(|open| open.name == name)
        && at > 0
    {
        while stack.len() > at {
            close_top(stack);
        }
    }
}

/// The elements a start tag implicitly ends: a new `<li>` ends the last
/// one, a block ends an open `<p>`, a cell ends the cell before it.
/// Only the innermost element is considered — a `<p>` inside an `<li>`
/// is ended by the next `<li>` through the list item's own close.
fn auto_close(stack: &mut Vec<Element>, opening: &str) {
    loop {
        let Some(top) = stack.last() else { return };
        let closes = match top.name.as_str() {
            "li" => opening == "li",
            "dt" | "dd" => matches!(opening, "dt" | "dd"),
            "td" | "th" => matches!(opening, "td" | "th" | "tr"),
            "tr" => opening == "tr",
            "option" => matches!(opening, "option" | "optgroup"),
            "p" => is_block(opening),
            _ => false,
        };
        if !closes || stack.len() <= 1 {
            return;
        }
        close_top(stack);
    }
}

/// `rest` begins just after an opaque element's opening tag; answer
/// what follows its closing tag, or the empty string when it never
/// closes. The body is scanned as raw text, never as markup.
fn skip_opaque_body<'a>(rest: &'a str, name: &str) -> &'a str {
    let lower = rest.to_ascii_lowercase();
    let closer = format!("</{name}");
    match lower.find(&closer) {
        Some(at) => match rest[at..].find('>') {
            Some(end) => &rest[at + end + 1..],
            None => "",
        },
        None => "",
    }
}

/// `rest` begins at an opaque element's opening tag; answer what
/// follows the whole element, for [`looks_like_html`]'s walk past a
/// fragment's leading stylesheet.
fn skip_opaque<'a>(rest: &'a str, name: &str) -> Option<&'a str> {
    let end = tag_end(rest)?;
    let tag: Tag = parse_tag(&rest[..end])?;
    if tag.self_closing {
        return Some(&rest[end..]);
    }
    Some(skip_opaque_body(&rest[end..], name))
}

// ---- rendering -------------------------------------------------------------

/// Elements that break the flow into blocks of their own.
fn is_block(name: &str) -> bool {
    matches!(
        name,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "body"
            | "caption"
            | "dd"
            | "details"
            | "div"
            | "dl"
            | "dt"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hr"
            | "html"
            | "li"
            | "main"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "summary"
            | "table"
            | "ul"
    )
}

/// Elements dropped with their contents at render time. The opaque
/// family never reaches the DOM; these are the rest of the machinery —
/// a document's head, form controls, embedded media with no markdown
/// spelling.
fn dropped(name: &str) -> bool {
    matches!(
        name,
        "head"
            | "button"
            | "select"
            | "textarea"
            | "audio"
            | "video"
            | "picture"
            | "source"
            | "track"
            | "map"
            | "area"
            | "xml"
            | "title"
    ) || name.contains(':')
}

/// Render a run of sibling nodes as markdown blocks. Inline content
/// between blocks gathers into a paragraph of its own; block elements
/// render as themselves; transparent containers (a `div`, a `section`)
/// render their children in place.
fn blocks(nodes: &[Node]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut inline = String::new();
    for node in nodes {
        match node {
            Node::Text(_) => inline.push_str(&inline_of(std::slice::from_ref(node))),
            Node::Element(element) if dropped(&element.name) => {}
            Node::Element(element) if is_block(&element.name) => {
                flush(&mut out, &mut inline);
                out.extend(block(element));
            }
            Node::Element(element) if has_block_child(element) => {
                flush(&mut out, &mut inline);
                out.extend(blocks(&element.children));
            }
            Node::Element(_) => inline.push_str(&inline_of(std::slice::from_ref(node))),
        }
    }
    flush(&mut out, &mut inline);
    out
}

fn flush(out: &mut Vec<String>, inline: &mut String) {
    let paragraph = paragraph(inline);
    if !paragraph.is_empty() {
        out.push(paragraph);
    }
    inline.clear();
}

/// A gathered inline run as a paragraph: whitespace settled, and a
/// leading character markdown would read as block syntax escaped, so a
/// copied "#hashtag" or "-5 degrees" stays the words it was.
fn paragraph(inline: &str) -> String {
    let text = settle(inline);
    let mut chars = text.chars();
    match chars.next() {
        Some(first @ ('#' | '-' | '+' | '>' | '=' | '~')) => format!("\\{first}{}", chars.as_str()),
        Some(first) if first.is_ascii_digit() => {
            // `1. ` or `1) ` at a paragraph's head is a list, not a number.
            let rest = chars.as_str();
            let digits = rest.chars().take_while(char::is_ascii_digit).count();
            match rest[digits..].chars().next() {
                Some(mark @ ('.' | ')')) if rest[digits + mark.len_utf8()..].starts_with(' ') => {
                    format!(
                        "{first}{}\\{mark}{}",
                        &rest[..digits],
                        &rest[digits + mark.len_utf8()..]
                    )
                }
                _ => text,
            }
        }
        _ => text,
    }
}

fn has_block_child(element: &Element) -> bool {
    element.children.iter().any(|node| match node {
        Node::Element(child) => is_block(&child.name) || has_block_child(child),
        Node::Text(_) => false,
    })
}

/// One block element as zero or more markdown blocks.
fn block(element: &Element) -> Vec<String> {
    match element.name.as_str() {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            let level = element.name[1..].parse::<usize>().unwrap_or(1);
            let text = settle(&inline_of(&element.children));
            if text.is_empty() {
                Vec::new()
            } else {
                vec![format!("{} {text}", "#".repeat(level))]
            }
        }
        "hr" => vec!["---".to_string()],
        "pre" => vec![pre(element)],
        "blockquote" => {
            let inner = blocks(&element.children).join("\n\n");
            if inner.is_empty() {
                Vec::new()
            } else {
                vec![
                    inner
                        .lines()
                        .map(|line| {
                            if line.is_empty() {
                                ">".to_string()
                            } else {
                                format!("> {line}")
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("\n"),
                ]
            }
        }
        "ul" | "ol" => {
            let list = list(element, 0);
            if list.is_empty() {
                Vec::new()
            } else {
                vec![list]
            }
        }
        "table" => table(element).into_iter().collect(),
        "summary" => {
            let text = settle(&inline_of(&element.children));
            if text.is_empty() {
                Vec::new()
            } else {
                vec![format!("**{text}**")]
            }
        }
        "dt" => {
            let text = settle(&inline_of(&element.children));
            if text.is_empty() {
                Vec::new()
            } else {
                vec![format!("**{text}**")]
            }
        }
        "figcaption" => {
            let text = settle(&inline_of(&element.children));
            if text.is_empty() {
                Vec::new()
            } else {
                vec![format!("*{text}*")]
            }
        }
        // p, div, section, article, body, html, figure, details, li
        // outside a list, dd, caption, address, …: their children, in
        // place. A paragraph whose content is only an image is how a
        // copied picture arrives, and it falls out of this naturally.
        _ => blocks(&element.children),
    }
}

/// A `<pre>` as a fenced block. The language is the one attribute read
/// off `class` — `language-rust` on the `pre` or its `code` child —
/// and only when it is spelled like a language, not like markup.
fn pre(element: &Element) -> String {
    let language = language_of(element).or_else(|| {
        element.children.iter().find_map(|node| match node {
            Node::Element(child) if child.name == "code" => language_of(child),
            _ => None,
        })
    });
    let body = text_of(&element.children);
    let body = body.trim_end_matches('\n');
    let longest = body.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    match language {
        Some(language) => format!("{fence}{language}\n{body}\n{fence}"),
        None => format!("{fence}\n{body}\n{fence}"),
    }
}

fn language_of(element: &Element) -> Option<String> {
    let class = element.attr("class")?;
    class.split_whitespace().find_map(|word| {
        let language = word
            .strip_prefix("language-")
            .or_else(|| word.strip_prefix("lang-"))?;
        (!language.is_empty()
            && language
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '#' | '-' | '_')))
        .then(|| language.to_string())
    })
}

/// The raw text under a node, entities already decoded at parse time,
/// markup flattened away. What a `<pre>` and an inline `<code>` hold.
fn text_of(nodes: &[Node]) -> String {
    let mut out = String::new();
    for node in nodes {
        match node {
            Node::Text(text) => out.push_str(text),
            Node::Element(element) if dropped(&element.name) => {}
            Node::Element(element) if element.name == "br" => out.push('\n'),
            Node::Element(element) => out.push_str(&text_of(&element.children)),
        }
    }
    out
}

/// A list as markdown lines, nested lists indented under their item.
/// An ordered list keeps its `start`; a checkbox input makes its item
/// a task, checked as the page had it.
fn list(element: &Element, depth: usize) -> String {
    let ordered = element.name == "ol";
    let mut number = element
        .attr("start")
        .and_then(|start| start.trim().parse::<usize>().ok())
        .unwrap_or(1);
    let indent = "  ".repeat(depth);
    let mut lines: Vec<String> = Vec::new();
    for node in &element.children {
        let Node::Element(item) = node else { continue };
        if item.name != "li" {
            continue;
        }
        let marker = if ordered {
            let marker = format!("{number}.");
            number += 1;
            marker
        } else {
            "-".to_string()
        };
        let task = checkbox(item);
        let head = match task {
            Some(true) => format!("{marker} [x] "),
            Some(false) => format!("{marker} [ ] "),
            None => format!("{marker} "),
        };
        let (first, rest) = item_content(item);
        lines.push(format!("{indent}{head}{first}").trim_end().to_string());
        // Continuation blocks and nested lists sit under the marker.
        let pad = " ".repeat(head.len());
        for line in rest {
            if line.is_empty() {
                lines.push(String::new());
            } else {
                lines.push(format!("{indent}{pad}{line}"));
            }
        }
    }
    lines.join("\n")
}

/// Whether an item carries a checkbox, and whether it was checked.
/// Only a direct child counts; a checkbox in a nested item is that
/// item's.
fn checkbox(item: &Element) -> Option<bool> {
    item.children.iter().find_map(|node| match node {
        Node::Element(child)
            if child.name == "input"
                && child
                    .attr("type")
                    .is_some_and(|kind| kind.eq_ignore_ascii_case("checkbox")) =>
        {
            Some(child.has_attr("checked"))
        }
        _ => None,
    })
}

/// A list item split into the line its marker carries and the lines
/// that follow it: nested lists, further paragraphs, a quote.
fn item_content(item: &Element) -> (String, Vec<String>) {
    let mut first = String::new();
    let mut rest: Vec<String> = Vec::new();
    let mut inline = String::new();
    let mut started = false;
    for node in &item.children {
        match node {
            Node::Element(element) if dropped(&element.name) => {}
            Node::Element(element) if element.name == "input" => {}
            Node::Element(element) if matches!(element.name.as_str(), "ul" | "ol") => {
                settle_into(&mut first, &mut rest, &mut inline, &mut started);
                for line in list(element, 0).lines() {
                    rest.push(line.to_string());
                }
            }
            Node::Element(element) if is_block(&element.name) => {
                settle_into(&mut first, &mut rest, &mut inline, &mut started);
                for block in block(element) {
                    if started && !rest.is_empty() {
                        rest.push(String::new());
                    }
                    rest.extend(block.lines().map(str::to_string));
                }
            }
            _ => inline.push_str(&inline_of(std::slice::from_ref(node))),
        }
    }
    settle_into(&mut first, &mut rest, &mut inline, &mut started);
    (first, rest)
}

fn settle_into(
    first: &mut String,
    rest: &mut Vec<String>,
    inline: &mut String,
    started: &mut bool,
) {
    let text = settle(inline);
    inline.clear();
    if text.is_empty() {
        return;
    }
    if *started {
        if !rest.is_empty() {
            rest.push(String::new());
        }
        rest.extend(text.lines().map(str::to_string));
    } else {
        *first = text;
        *started = true;
    }
}

/// A table as a GFM pipe table. The first row is the header — a copied
/// table's own header when it has one, its first row promoted when it
/// does not, because a pipe table without a header is not a table.
/// Ragged rows are padded; a cell's pipes are escaped; alignment comes
/// from the header cells' `align` or `text-align`.
fn table(element: &Element) -> Option<String> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut aligns: Vec<Option<&str>> = Vec::new();
    collect_rows(element, &mut rows, &mut aligns);
    let width = rows.iter().map(Vec::len).max()?;
    if width == 0 || rows.is_empty() {
        return None;
    }
    let header = rows.remove(0);
    let mut lines = vec![row_line(&header, width)];
    let separator: Vec<&str> = (0..width)
        .map(|ix| match aligns.get(ix).copied().flatten() {
            Some("center") => ":---:",
            Some("right") => "---:",
            Some("left") => ":---",
            _ => "---",
        })
        .collect();
    lines.push(format!("| {} |", separator.join(" | ")));
    for row in &rows {
        lines.push(row_line(row, width));
    }
    Some(lines.join("\n"))
}

fn row_line(cells: &[String], width: usize) -> String {
    let mut padded: Vec<&str> = cells.iter().map(String::as_str).collect();
    padded.resize(width, "");
    format!("| {} |", padded.join(" | "))
}

fn collect_rows<'a>(
    element: &'a Element,
    rows: &mut Vec<Vec<String>>,
    aligns: &mut Vec<Option<&'a str>>,
) {
    for node in &element.children {
        let Node::Element(child) = node else { continue };
        match child.name.as_str() {
            "tr" => {
                let mut cells = Vec::new();
                for cell in &child.children {
                    let Node::Element(cell) = cell else { continue };
                    if !matches!(cell.name.as_str(), "td" | "th") {
                        continue;
                    }
                    if rows.is_empty() {
                        aligns.push(alignment(cell));
                    }
                    // A cell holding blocks flattens to its words; a
                    // pipe table has nowhere to put a second paragraph.
                    let text = blocks(&cell.children).join(" ");
                    cells.push(settle(&text.replace('\n', " ")));
                }
                if !cells.is_empty() {
                    rows.push(cells);
                }
            }
            // A nested table is its own paste problem; its rows are not
            // this table's.
            "table" => {}
            _ => collect_rows(child, rows, aligns),
        }
    }
}

fn alignment(cell: &Element) -> Option<&str> {
    if let Some(align) = cell.attr("align") {
        return match align.trim().to_ascii_lowercase().as_str() {
            "center" => Some("center"),
            "right" => Some("right"),
            "left" => Some("left"),
            _ => None,
        };
    }
    let style = cell.attr("style")?.to_ascii_lowercase();
    let at = style.find("text-align")?;
    let value = style[at + "text-align".len()..].trim_start_matches([' ', ':']);
    if value.starts_with("center") {
        Some("center")
    } else if value.starts_with("right") {
        Some("right")
    } else if value.starts_with("left") {
        Some("left")
    } else {
        None
    }
}

// ---- inline ----------------------------------------------------------------

/// Inline content as markdown, marks and all. Whitespace is left for
/// [`settle`] to collapse once the whole run is gathered, because a
/// space at a mark's edge belongs outside the mark.
fn inline_of(nodes: &[Node]) -> String {
    let mut out = String::new();
    for node in nodes {
        match node {
            Node::Text(text) => out.push_str(&escape(text)),
            Node::Element(element) => out.push_str(&inline_element(element)),
        }
    }
    out
}

fn inline_element(element: &Element) -> String {
    if dropped(&element.name) {
        return String::new();
    }
    match element.name.as_str() {
        "br" => "  \n".to_string(),
        "strong" | "b" => marked("**", &element.children),
        "em" | "i" => marked("*", &element.children),
        "s" | "del" | "strike" => marked("~~", &element.children),
        "mark" => marked("==", &element.children),
        "code" => {
            let text = text_of(&element.children);
            let text = text.replace('\n', " ");
            let text = text.trim();
            if text.is_empty() {
                String::new()
            } else {
                let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
                let fence = "`".repeat(longest + 1);
                if text.starts_with('`') || text.ends_with('`') {
                    format!("{fence} {text} {fence}")
                } else {
                    format!("{fence}{text}{fence}")
                }
            }
        }
        "a" => link(element),
        "img" => image(element),
        "input" => String::new(),
        "q" => {
            let inner = settle(&inline_of(&element.children));
            if inner.is_empty() {
                inner
            } else {
                format!("\u{201c}{inner}\u{201d}")
            }
        }
        // span, font, u, sub, sup, small, abbr, cite, kbd, label and
        // every unknown element: markdown has no spelling for them, so
        // their words travel without the tag. A block that turns up
        // inline (a div inside a link) flattens the same way.
        _ => inline_of(&element.children),
    }
}

/// Wrap inline content in a mark, keeping edge whitespace outside it —
/// `** bold **` is not bold, `**bold** ` is. Empty content, and
/// content that is only whitespace, carries no mark at all.
fn marked(mark: &str, children: &[Node]) -> String {
    let inner = inline_of(children);
    let trimmed = inner.trim();
    if trimmed.is_empty() {
        return inner;
    }
    let lead = &inner[..inner.len() - inner.trim_start().len()];
    let trail = &inner[inner.trim_end().len()..];
    format!("{lead}{mark}{trimmed}{mark}{trail}")
}

/// A link, when its target may be followed; its words alone when not —
/// a `javascript:` href is dropped, never spelled into the note.
fn link(element: &Element) -> String {
    let text = settle(&inline_of(&element.children));
    let Some(href) = element
        .attr("href")
        .map(str::trim)
        .filter(|href| safe_url(href))
    else {
        return text;
    };
    if text.is_empty() {
        return format!("[{}]({})", escape(href), destination(href));
    }
    // A link whose words are its own address is the bare URL, which is
    // how the editor spells it anyway.
    if text == href || text == href.trim_start_matches("mailto:") {
        return href.to_string();
    }
    match element
        .attr("title")
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        Some(title) => format!(
            "[{text}]({} \"{}\")",
            destination(href),
            title.replace('\\', "\\\\").replace('"', "\\\"")
        ),
        None => format!("[{text}]({})", destination(href)),
    }
}

/// An image as `![alt](src)`; alt text alone when the source may not
/// be followed or is missing, so the words a screen reader would have
/// read are not lost with the picture.
fn image(element: &Element) -> String {
    let alt = element.attr("alt").map(str::trim).unwrap_or_default();
    match element
        .attr("src")
        .map(str::trim)
        .filter(|src| safe_url(src))
    {
        Some(src) => format!("![{}]({})", escape(alt), destination(src)),
        None => escape(alt),
    }
}

/// A link destination with the characters that would break its
/// parentheses percent-encoded.
fn destination(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for c in url.chars() {
        match c {
            ' ' => out.push_str("%20"),
            '(' => out.push_str("%28"),
            ')' => out.push_str("%29"),
            '<' => out.push_str("%3C"),
            '>' => out.push_str("%3E"),
            _ => out.push(c),
        }
    }
    out
}

/// Escape the characters markdown reads as markup, so copied words
/// stay words: a literal `*` or `[` in the page must not open a mark
/// or a link in the note.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' | '`' | '*' | '_' | '[' | ']' | '|' => {
                out.push('\\');
                out.push(c);
            }
            // `<` only opens markup before a letter, `/` or `!`; a
            // copied "a < b" needs no escape and reads better without.
            '<' if chars
                .peek()
                .is_some_and(|next| next.is_ascii_alphabetic() || matches!(next, '/' | '!')) =>
            {
                out.push_str("\\<");
            }
            '~' if chars.peek() == Some(&'~') => out.push_str("\\~"),
            _ => out.push(c),
        }
    }
    out
}

/// Collapse an inline run's whitespace the way HTML rendering does —
/// every run of spaces, tabs and newlines to one space — while keeping
/// the hard breaks `<br>` spelled, and trim the edges.
fn settle(inline: &str) -> String {
    let mut out = String::with_capacity(inline.len());
    for line in inline.split("  \n") {
        if !out.is_empty() {
            out.push_str("  \n");
        }
        for word in line.split_whitespace() {
            if !out.is_empty() && !out.ends_with('\n') {
                out.push(' ');
            }
            out.push_str(word);
        }
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headings_paragraphs_and_marks() {
        let html = "<h1>Title</h1><p>Some <strong>bold</strong>, <em>italic</em>, \
                    <s>gone</s>, <mark>lit</mark> and <code>x = 1</code>.</p><h3>Deep</h3>";
        assert_eq!(
            html_to_markdown(html),
            "# Title\n\nSome **bold**, *italic*, ~~gone~~, ==lit== and `x = 1`.\n\n### Deep"
        );
    }

    #[test]
    fn links_and_images_keep_only_safe_targets() {
        let html = "<p>See <a href=\"https://example.com/a_(b)\" title=\"Ex\">the site</a>, \
                    <a href=\"javascript:alert(1)\" onclick=\"steal()\">this</a> and \
                    <a href=\"https://example.com\">https://example.com</a>.</p>\
                    <p><img src=\"https://example.com/cat.png\" alt=\"A [cat]\"> \
                    <img src=\"data:text/html;base64,x\" alt=\"dropped source\"></p>";
        assert_eq!(
            html_to_markdown(html),
            "See [the site](https://example.com/a_%28b%29 \"Ex\"), this and \
             https://example.com.\n\n![A \\[cat\\]](https://example.com/cat.png) dropped source"
        );
    }

    #[test]
    fn scripts_handlers_and_styles_are_stripped() {
        let html = "<style>.x { color: red }</style><p onclick=\"evil()\" style=\"color:red\">\
                    Hi<script>alert('</p>')</script> there</p>\
                    <iframe src=\"https://evil.example\"></iframe><!-- note -->";
        assert_eq!(html_to_markdown(html), "Hi there");
    }

    #[test]
    fn lists_nest_and_tasks_keep_their_boxes() {
        let html = "<ul><li>One</li><li>Two<ul><li>Nested</li></ul></li>\
                    <li><input type=\"checkbox\" checked> Done</li>\
                    <li><input type=\"checkbox\"> Todo</li></ul>\
                    <ol start=\"3\"><li>Third</li><li>Fourth</li></ol>";
        assert_eq!(
            html_to_markdown(html),
            "- One\n- Two\n  - Nested\n- [x] Done\n- [ ] Todo\n\n3. Third\n4. Fourth"
        );
    }

    #[test]
    fn tables_become_pipe_tables() {
        let html = "<table><thead><tr><th align=\"left\">Name</th><th align=\"right\">Qty</th></tr></thead>\
                    <tbody><tr><td>a | b</td><td>2</td></tr><tr><td>short</td></tr></tbody></table>";
        assert_eq!(
            html_to_markdown(html),
            "| Name | Qty |\n| :--- | ---: |\n| a \\| b | 2 |\n| short |  |"
        );
    }

    #[test]
    fn quote_code_and_rule() {
        let html = "<blockquote><p>Quoted</p><p>Twice</p></blockquote>\
                    <pre><code class=\"language-rust\">fn main() {\n    let s = \"```\";\n}</code></pre><hr><p>After</p>";
        assert_eq!(
            html_to_markdown(html),
            "> Quoted\n>\n> Twice\n\n````rust\nfn main() {\n    let s = \"```\";\n}\n````\n\n---\n\nAfter"
        );
    }

    #[test]
    fn browser_and_word_fragments() {
        let browser = "<meta charset='utf-8'><!--StartFragment--><p class=\"x\">From \
                       <b>the&nbsp;web</b></p><!--EndFragment-->";
        assert!(looks_like_html(browser));
        assert_eq!(html_to_markdown(browser), "From **the web**");
        let word = "<p class=MsoNormal><span style='mso-bidi-font-weight:bold'>Word</span>\
                    <o:p></o:p></p><p class=MsoNormal>&nbsp;</p>";
        assert!(looks_like_html(word));
        assert_eq!(html_to_markdown(word), "Word");
    }

    #[test]
    fn entities_and_escapes() {
        let html = "<p>Fish &amp; chips &lt;tag&gt; 5 * 3 [sic] a_b</p><p>#notatag</p><p>1. not a list</p>";
        assert_eq!(
            html_to_markdown(html),
            "Fish & chips \\<tag> 5 \\* 3 \\[sic\\] a\\_b\n\n\\#notatag\n\n1\\. not a list"
        );
    }

    #[test]
    fn malformed_markup_still_pastes() {
        assert_eq!(
            html_to_markdown("<ul><li>one<li>two</ul><p>para<div>block</div>"),
            "- one\n- two\n\npara\n\nblock"
        );
        assert_eq!(
            html_to_markdown("<p>a < b and c > d</p>"),
            "a < b and c > d"
        );
        assert_eq!(html_to_markdown("<script>only machinery</script>"), "");
    }

    #[test]
    fn only_html_openings_are_claimed() {
        assert!(looks_like_html("<p>hi</p>"));
        assert!(looks_like_html("  <div><p>hi</p></div>"));
        assert!(looks_like_html("<style>.a{}</style><p>hi</p>"));
        assert!(!looks_like_html("# Heading\n\n<p>raw later</p>"));
        assert!(!looks_like_html("words first <b>bold</b>"));
        assert!(!looks_like_html("<https://example.com>"));
        assert!(!looks_like_html("<user@example.com>"));
        assert!(!looks_like_html("<custom-element>hi</custom-element>"));
        assert!(!looks_like_html(""));
    }

    #[test]
    fn converted_markdown_round_trips_through_the_parser() {
        let html = "<h2>Head</h2><p>A <strong>bold</strong> <a href=\"https://example.com\">link</a></p>\
                    <ul><li>one</li><li>two</li></ul>";
        let markdown = html_to_markdown(html);
        let doc = crate::parse(&markdown);
        assert_eq!(crate::serialize(&doc), markdown);
    }
}
