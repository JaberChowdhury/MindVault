//! Markdown rendering core for the web version, compiled to
//! `wasm32-unknown-unknown` (see `../../context/web.md` for why the
//! full GPUI app is not the web build, and what this proves).
//!
//! The ABI is deliberately raw — no wasm-bindgen — so the artifact
//! is a single `.wasm` the shell in `../index.html` instantiates
//! with `WebAssembly.instantiateStreaming`:
//!
//! * `mv_alloc(len) -> ptr` / `mv_free(ptr, len)` — scratch buffers.
//! * `mv_render(ptr, len) -> ptr` — render UTF-8 markdown at
//!   `ptr..ptr+len` to HTML; the result lives in a leaked buffer
//!   whose length `mv_result_len()` reports and `mv_free` releases.
//!
//! Raw HTML in the source is escaped, never passed through: the
//! preview pane assigns the result with `innerHTML`, so a note must
//! not be able to script the page that hosts every other note.

use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

fn escape_html(text: &str) -> String {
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

/// Only schemes a note may link/embed to; anything else
/// (`javascript:`, `file:`) renders as a dead `#` link.
fn safe_url(url: &str) -> &str {
    let lower = url.trim_start().to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:")
        || lower.starts_with("data:image/")
        || url.starts_with('#')
        || !url.contains(':')
    {
        url
    } else {
        "#"
    }
}

/// Render markdown to sanitized HTML (raw HTML escaped). Hand-rolled
/// over pulldown-cmark events — the same shape as the desktop
/// export renderer, minus mermaid/math/heading anchors — so the
/// crate needs no dependency the desktop lockfile does not carry.
pub fn render_markdown(source: &str) -> String {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM;
    let mut out = String::with_capacity(source.len());
    let mut in_table_head = false;
    let mut image: Option<(String, String)> = None; // (src, alt)
    let mut code_block = false;
    for event in Parser::new_ext(source, options) {
        if code_block {
            match event {
                Event::Text(text) => out.push_str(&escape_html(&text)),
                Event::End(TagEnd::CodeBlock) => {
                    code_block = false;
                    out.push_str("</code></pre>\n");
                }
                _ => {}
            }
            continue;
        }
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => out.push_str("<p>"),
                Tag::Heading { level, .. } => out.push_str(&format!("<{level}>")),
                Tag::BlockQuote(_) => out.push_str("<blockquote>"),
                Tag::CodeBlock(kind) => {
                    code_block = true;
                    match kind {
                        CodeBlockKind::Fenced(lang) if !lang.is_empty() => {
                            let lang = lang.split_whitespace().next().unwrap_or_default();
                            out.push_str(&format!(
                                "<pre><code class=\"language-{}\">",
                                escape_html(lang)
                            ));
                        }
                        _ => out.push_str("<pre><code>"),
                    }
                }
                Tag::List(Some(start)) if start != 1 => {
                    out.push_str(&format!("<ol start=\"{start}\">"))
                }
                Tag::List(Some(_)) => out.push_str("<ol>"),
                Tag::List(None) => out.push_str("<ul>"),
                Tag::Item => out.push_str("<li>"),
                Tag::FootnoteDefinition(label) => out.push_str(&format!(
                    "<div class=\"footnote\" id=\"fn-{}\">",
                    escape_html(&label)
                )),
                Tag::Table(_) => out.push_str("<table>"),
                Tag::TableHead => {
                    in_table_head = true;
                    out.push_str("<thead><tr>");
                }
                Tag::TableRow => out.push_str("<tr>"),
                Tag::TableCell => out.push_str(if in_table_head { "<th>" } else { "<td>" }),
                Tag::Emphasis => out.push_str("<em>"),
                Tag::Strong => out.push_str("<strong>"),
                Tag::Strikethrough => out.push_str("<del>"),
                Tag::Link { dest_url, .. } => out.push_str(&format!(
                    "<a href=\"{}\">",
                    escape_html(safe_url(&dest_url))
                )),
                Tag::Image { dest_url, .. } => {
                    image = Some((safe_url(&dest_url).to_string(), String::new()))
                }
                _ => {}
            },
            Event::End(end) => match end {
                TagEnd::Paragraph => out.push_str("</p>\n"),
                TagEnd::Heading(level) => out.push_str(&format!("</{level}>\n")),
                TagEnd::BlockQuote(_) => out.push_str("</blockquote>\n"),
                TagEnd::List(true) => out.push_str("</ol>\n"),
                TagEnd::List(false) => out.push_str("</ul>\n"),
                TagEnd::Item => out.push_str("</li>\n"),
                TagEnd::FootnoteDefinition => out.push_str("</div>\n"),
                TagEnd::Table => out.push_str("</tbody></table>\n"),
                TagEnd::TableHead => {
                    in_table_head = false;
                    out.push_str("</tr></thead><tbody>");
                }
                TagEnd::TableRow => out.push_str("</tr>\n"),
                TagEnd::TableCell => out.push_str(if in_table_head { "</th>" } else { "</td>" }),
                TagEnd::Emphasis => out.push_str("</em>"),
                TagEnd::Strong => out.push_str("</strong>"),
                TagEnd::Strikethrough => out.push_str("</del>"),
                TagEnd::Link => out.push_str("</a>"),
                TagEnd::Image => {
                    if let Some((src, alt)) = image.take() {
                        out.push_str(&format!(
                            "<img src=\"{}\" alt=\"{}\">",
                            escape_html(&src),
                            escape_html(&alt)
                        ));
                    }
                }
                _ => {}
            },
            Event::Text(text) => match &mut image {
                Some((_, alt)) => alt.push_str(&text),
                None => out.push_str(&escape_html(&text)),
            },
            Event::Code(text) => match &mut image {
                Some((_, alt)) => alt.push_str(&text),
                None => out.push_str(&format!("<code>{}</code>", escape_html(&text))),
            },
            // Raw HTML is escaped, never emitted (see module docs).
            Event::Html(raw) | Event::InlineHtml(raw) => out.push_str(&escape_html(&raw)),
            Event::FootnoteReference(label) => out.push_str(&format!(
                "<sup><a href=\"#fn-{0}\">{0}</a></sup>",
                escape_html(&label)
            )),
            Event::SoftBreak => out.push('\n'),
            Event::HardBreak => out.push_str("<br>\n"),
            Event::Rule => out.push_str("<hr>\n"),
            Event::TaskListMarker(checked) => out.push_str(if checked {
                "<input type=\"checkbox\" disabled checked> "
            } else {
                "<input type=\"checkbox\" disabled> "
            }),
            Event::InlineMath(text) | Event::DisplayMath(text) => out.push_str(&escape_html(&text)),
        }
    }
    out
}

static mut RESULT_LEN: usize = 0;

/// Allocate `len` bytes the host may write into. Pair with `mv_free`.
///
/// # Safety
/// The returned pointer is valid for `len` bytes until `mv_free`.
#[no_mangle]
pub extern "C" fn mv_alloc(len: usize) -> *mut u8 {
    // Boxed slice: capacity == len exactly, so mv_free's
    // Vec::from_raw_parts(ptr, len, len) deallocates correctly.
    Box::leak(vec![0u8; len].into_boxed_slice()).as_mut_ptr()
}

/// Release a buffer from `mv_alloc`/`mv_render`.
///
/// # Safety
/// `ptr`/`len` must be a pair previously returned by this module.
#[no_mangle]
pub unsafe extern "C" fn mv_free(ptr: *mut u8, len: usize) {
    if !ptr.is_null() && len > 0 {
        // SAFETY: caller contract above; capacity == len for both
        // alloc (with_capacity) and render (boxed slice below).
        drop(unsafe { Vec::from_raw_parts(ptr, len, len) });
    }
}

/// Render the UTF-8 markdown at `ptr..ptr+len`; returns a buffer of
/// `mv_result_len()` bytes of HTML, released with `mv_free`.
///
/// # Safety
/// `ptr..ptr+len` must be readable and valid UTF-8 (invalid UTF-8
/// renders as an empty document rather than trapping).
#[no_mangle]
pub unsafe extern "C" fn mv_render(ptr: *const u8, len: usize) -> *mut u8 {
    let source = if ptr.is_null() {
        ""
    } else {
        // SAFETY: caller contract above.
        let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
        std::str::from_utf8(bytes).unwrap_or("")
    };
    let rendered = render_markdown(source).into_boxed_str();
    let bytes = rendered.into_boxed_bytes();
    let len = bytes.len();
    let ptr = Box::leak(bytes).as_mut_ptr();
    // SAFETY: single-threaded wasm host; native tests do not call
    // the ABI concurrently.
    unsafe { RESULT_LEN = len };
    ptr
}

/// Length of the buffer `mv_render` most recently returned.
#[no_mangle]
pub extern "C" fn mv_result_len() -> usize {
    // SAFETY: see mv_render.
    unsafe { RESULT_LEN }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_markdown_structure() {
        let html = render_markdown(
            "# Hi\n\nSome **bold** and a [link](https://example.com).\n\n- [x] done\n",
        );
        assert!(html.contains("<h1>Hi</h1>"), "{html}");
        assert!(html.contains("<strong>bold</strong>"), "{html}");
        assert!(html.contains("href=\"https://example.com\""), "{html}");
        assert!(html.contains("checked"), "{html}");
    }

    #[test]
    fn raw_html_is_escaped_not_executed() {
        let html = render_markdown("Before <script>alert(1)</script> after\n");
        assert!(!html.contains("<script>"), "{html}");
        assert!(html.contains("&lt;script&gt;"), "{html}");
    }

    #[test]
    fn dangerous_link_schemes_are_neutralized() {
        let html = render_markdown("[x](javascript:alert(1)) and [y](file:///etc/passwd)\n");
        assert!(!html.contains("javascript:"), "{html}");
        assert!(!html.contains("file:"), "{html}");
        assert!(html.contains("href=\"#\""), "{html}");
    }

    #[test]
    fn abi_round_trip() {
        let source = b"# Title\n";
        // SAFETY: buffers sized and freed exactly as the host does.
        unsafe {
            let input = mv_alloc(source.len());
            std::ptr::copy_nonoverlapping(source.as_ptr(), input, source.len());
            let output = mv_render(input, source.len());
            let len = mv_result_len();
            let html =
                String::from_utf8_lossy(std::slice::from_raw_parts(output, len)).into_owned();
            assert!(html.contains("<h1>Title</h1>"), "{html}");
            mv_free(output, len);
            mv_free(input, source.len());
        }
    }
}
