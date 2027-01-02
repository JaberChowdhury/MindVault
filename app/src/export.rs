//! Print + export formats (Wave 10): HTML single file, whole-vault
//! static site, DOCX/ODT via pandoc, plain text, copy-as, and print.
//!
//! The pure core (markdown -> HTML/text, site writer, pandoc/print
//! program detection) is separated from the GPUI dialog at the bottom
//! so fixtures can test generation without a window. HTML rendering
//! reuses pulldown-cmark (already a dependency for the CLI export in
//! `cli.rs`); this module is the richer sibling — embedded images,
//! inline mermaid SVG, heading anchors, wikilink resolution — and the
//! CLI keeps its simpler renderer. Bezel-first for the dialog: the
//! same scrim/card/stack primitives the PDF export dialog uses.
//!
//! Honesty rules: pandoc and `lp` are external programs. When they are
//! absent the UI says so (with an install hint for pandoc) instead of
//! pretending; print falls back to opening the generated PDF in the
//! system viewer, whose own print dialog then applies. GPUI's
//! clipboard carries plain text (and images) only, so "Copy as HTML"
//! copies the HTML source — the notice says exactly that.

use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use gpui::{AnyElement, Context, SharedString, Window, prelude::*, px};
use theme::Theme;

use crate::modal;
use ui::scroll;
use ui::stack;

use crate::app::NotesApp;

// ---- options ---------------------------------------------------------------

/// How a note is rendered to HTML/text. The two booleans are the
/// write-through Settings -> General -> Export toggles.
#[derive(Clone, Debug)]
pub struct HtmlOptions {
    /// Inline local images as `data:` URIs (single-file HTML; also the
    /// site export when on — off copies the image files instead).
    pub embed_images: bool,
    /// Emit the note title as an `<h1>` when the body has no heading
    /// of its own at the top.
    pub include_title: bool,
    /// The note's folder, for resolving relative image paths.
    pub base_dir: Option<PathBuf>,
    /// The vault root, the fallback for vault-relative image paths
    /// (Obsidian embeds are often vault-relative).
    pub vault_root: Option<PathBuf>,
    /// Rewrite relative `.md` markdown links to `.html` (site export).
    pub md_links_to_html: bool,
}

impl Default for HtmlOptions {
    fn default() -> Self {
        Self {
            embed_images: true,
            include_title: true,
            base_dir: None,
            vault_root: None,
            md_links_to_html: false,
        }
    }
}

/// Resolves a wikilink target (note name/path, optional heading
/// fragment) to an href, or `None` when it does not resolve — the
/// display text is then emitted unlinked rather than as a dead link.
pub(crate) type LinkResolver<'a> = dyn Fn(&str, Option<&str>) -> Option<String> + 'a;

/// Rewrites a resolved local image file to the src the exported page
/// should use (site export copies the file and returns its relative
/// path). Only consulted when images are not embedded.
pub(crate) type ImageRewriter<'a> = dyn Fn(&Path) -> Option<String> + 'a;

// ---- small helpers ---------------------------------------------------------

pub(crate) fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

pub(crate) fn escape_attr(text: &str) -> String {
    escape_html(text).replace('"', "&quot;")
}

/// Heading-anchor slug: lowercase alphanumerics and `-`, Obsidian-ish.
pub(crate) fn slugify(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_dash = false;
    for ch in text.chars() {
        if ch.is_alphanumeric() || ch == '_' {
            out.extend(ch.to_lowercase());
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    out.trim_end_matches('-').to_string()
}

/// Standard base64 (RFC 4648, padded). Hand-rolled: the `base64`
/// crate is only a transitive dependency, and this is 20 lines.
pub(crate) fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        out.push(TABLE[(b[0] >> 2) as usize] as char);
        out.push(TABLE[(((b[0] & 0x03) << 4) | (b[1] >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(((b[1] & 0x0f) << 2) | (b[2] >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(b[2] & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn mime_for_path(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_lowercase();
    Some(match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        _ => return None,
    })
}

pub(crate) fn is_image_path(path: &str) -> bool {
    mime_for_path(Path::new(path)).is_some()
}

/// A filesystem-safe file stem for export defaults / temp files.
pub(crate) fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|ch| match ch {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0' => '-',
            ch if ch.is_control() => '-',
            ch => ch,
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.').trim();
    if trimmed.is_empty() {
        "note".to_string()
    } else {
        trimmed.to_string()
    }
}

fn strip_md(name: &str) -> &str {
    name.strip_suffix(".md")
        .or_else(|| name.strip_suffix(".markdown"))
        .unwrap_or(name)
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            )
        {
            out.push((hi * 16 + lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn encode_dest(dest: &str) -> String {
    let mut out = String::with_capacity(dest.len());
    for ch in dest.chars() {
        match ch {
            ' ' => out.push_str("%20"),
            '(' => out.push_str("%28"),
            ')' => out.push_str("%29"),
            _ => out.push(ch),
        }
    }
    out
}

fn escape_link_text(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]")
}

// ---- wikilink rewriting ----------------------------------------------------

/// Rewrite wikilinks/embeds outside fenced code and inline code spans
/// into markdown links (via `resolver`), plain display text (when the
/// resolver declines, or `resolver` is `None`), or image embeds.
/// Note embeds (`![[Note]]`) become links: transclusion is not
/// performed by export, and a link is the honest degradation.
pub(crate) fn rewrite_wikilinks(source: &str, resolver: Option<&LinkResolver<'_>>) -> String {
    let mut out = String::with_capacity(source.len());
    let mut fence: Option<(char, usize)> = None;
    for line in source.split_inclusive('\n') {
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        let mut is_fence_line = false;
        if indent <= 3 {
            for marker in ['`', '~'] {
                let run = trimmed.chars().take_while(|c| *c == marker).count();
                if run >= 3 {
                    fence = match fence {
                        Some((open, len)) if open == marker && run >= len => None,
                        Some(open) => Some(open),
                        None => Some((marker, run)),
                    };
                    is_fence_line = true;
                    break;
                }
            }
        }
        if fence.is_some() || is_fence_line {
            out.push_str(line);
        } else {
            out.push_str(&rewrite_wikilinks_in_line(line, resolver));
        }
    }
    out
}

fn rewrite_wikilinks_in_line(line: &str, resolver: Option<&LinkResolver<'_>>) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    loop {
        let code_at = rest.find('`');
        let link_at = rest.find("[[");
        match (code_at, link_at) {
            (Some(code), Some(link)) if code < link => {
                let run = rest[code..].chars().take_while(|c| *c == '`').count();
                let ticks = "`".repeat(run);
                match rest[code + run..].find(&ticks) {
                    Some(close) => {
                        let end = code + run + close + run;
                        out.push_str(&rest[..end]);
                        rest = &rest[end..];
                    }
                    None => {
                        out.push_str(rest);
                        return out;
                    }
                }
            }
            (_, Some(link)) => {
                let embed = link > 0 && rest.as_bytes()[link - 1] == b'!';
                let start = if embed { link - 1 } else { link };
                let Some(close) = rest[link + 2..].find("]]") else {
                    out.push_str(rest);
                    return out;
                };
                let inner = &rest[link + 2..link + 2 + close];
                out.push_str(&rest[..start]);
                out.push_str(&render_wikilink(inner, embed, resolver));
                rest = &rest[link + 2 + close + 2..];
            }
            _ => {
                out.push_str(rest);
                return out;
            }
        }
    }
}

fn render_wikilink(inner: &str, embed: bool, resolver: Option<&LinkResolver<'_>>) -> String {
    let (target, alias) = match inner.split_once('|') {
        Some((target, alias)) => (target.trim(), Some(alias.trim())),
        None => (inner.trim(), None),
    };
    let (note, fragment) = match target.split_once('#') {
        Some((note, fragment)) => (note.trim(), Some(fragment.trim())),
        None => (target, None),
    };
    let display = alias
        .filter(|alias| !alias.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| match (note.is_empty(), fragment) {
            (true, Some(fragment)) => fragment.trim_start_matches('^').to_string(),
            _ => strip_md(note)
                .rsplit('/')
                .next()
                .unwrap_or(note)
                .to_string(),
        });
    if embed && is_image_path(note) {
        // `![[img.png|300]]` — the alias is a width in Obsidian, not
        // alt text; keep the file name as alt.
        let alt = Path::new(note)
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("image");
        return format!("![{}]({})", escape_link_text(alt), encode_dest(note));
    }
    if note.is_empty() {
        // Same-note heading/block link.
        return match fragment.filter(|f| !f.is_empty()) {
            Some(fragment) => format!(
                "[{}](#{})",
                escape_link_text(&display),
                slugify(fragment.trim_start_matches('^'))
            ),
            None => escape_link_text(&display),
        };
    }
    match resolver.and_then(|resolve| resolve(note, fragment)) {
        Some(href) => format!("[{}]({})", escape_link_text(&display), encode_dest(&href)),
        None => escape_link_text(&display),
    }
}

// ---- HTML rendering --------------------------------------------------------

const HTML_STYLE: &str = "\
body { font-family: system-ui, -apple-system, 'Segoe UI', sans-serif; line-height: 1.65; \
margin: 2rem auto; max-width: 46rem; padding: 0 1rem; color: #1c1c1e; background: #fff; }\n\
a { color: #6d4fc2; }\n\
pre { background: #f4f4f5; padding: 1rem; overflow-x: auto; border-radius: 8px; }\n\
code { background: #f4f4f5; padding: 0.1em 0.3em; border-radius: 4px; \
font-family: ui-monospace, 'SF Mono', Menlo, Consolas, monospace; font-size: 0.92em; }\n\
pre code { background: none; padding: 0; }\n\
blockquote { border-left: 3px solid #d4d4d8; margin-left: 0; padding-left: 1rem; color: #52525b; }\n\
table { border-collapse: collapse; }\n\
th, td { border: 1px solid #d4d4d8; padding: 0.3rem 0.6rem; }\n\
img, svg { max-width: 100%; height: auto; }\n\
figure.mermaid { margin: 1rem 0; text-align: center; }\n\
nav.site-nav { border-bottom: 1px solid #e4e4e7; padding-bottom: 0.75rem; margin-bottom: 1.5rem; }\n\
nav.site-nav ul { list-style: none; padding-left: 1rem; }\n\
nav.site-nav > ul { padding-left: 0; }\n\
@media (prefers-color-scheme: dark) { body { color: #e4e4e7; background: #18181b; } \
pre, code { background: #27272a; } blockquote { border-color: #3f3f46; color: #a1a1aa; } \
th, td { border-color: #3f3f46; } nav.site-nav { border-color: #27272a; } }\n";

/// A complete self-contained HTML document for one note: inline CSS,
/// embedded images (per options), inline mermaid SVG, no external
/// references. Frontmatter is metadata and is not rendered.
pub fn note_to_html_document(
    title: &str,
    source: &str,
    opts: &HtmlOptions,
    resolver: Option<&LinkResolver<'_>>,
) -> String {
    let body = markdown_to_html_body(title, source, opts, resolver, None);
    let mut html = String::with_capacity(body.len() + HTML_STYLE.len() + 256);
    html.push_str("<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n");
    html.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    html.push_str(&format!("<title>{}</title>\n", escape_html(title)));
    html.push_str("<style>\n");
    html.push_str(HTML_STYLE);
    html.push_str("</style>\n</head>\n<body>\n<main>\n");
    html.push_str(&body);
    html.push_str("</main>\n</body>\n</html>\n");
    html
}

/// The HTML fragment for a note body (Copy as HTML; site pages wrap
/// this with their own chrome).
pub fn markdown_to_html_body(
    title: &str,
    source: &str,
    opts: &HtmlOptions,
    resolver: Option<&LinkResolver<'_>>,
    image_rewriter: Option<&ImageRewriter<'_>>,
) -> String {
    let (_, body) = crate::frontmatter::split(source);
    let body = rewrite_wikilinks(&body, resolver);
    let mut out = String::with_capacity(body.len() + 512);
    if opts.include_title && !title.trim().is_empty() && !starts_with_heading(&body) {
        out.push_str(&format!("<h1>{}</h1>\n", escape_html(title.trim())));
    }
    out.push_str(&render_events(&body, opts, image_rewriter));
    out
}

fn starts_with_heading(body: &str) -> bool {
    body.lines()
        .find(|line| !line.trim().is_empty())
        .is_some_and(|line| {
            let line = line.trim_start();
            line.starts_with("# ") || line == "#"
        })
}

/// Resolve a markdown image src to a file on disk: as-is (absolute),
/// relative to the note folder, then relative to the vault root.
fn resolve_image_file(src: &str, opts: &HtmlOptions) -> Option<PathBuf> {
    if src.contains("://") || src.starts_with("data:") {
        return None;
    }
    let decoded = percent_decode(src.split(['#', '?']).next().unwrap_or(src));
    let path = Path::new(&decoded);
    if path.is_absolute() {
        return path.is_file().then(|| path.to_path_buf());
    }
    for base in [opts.base_dir.as_deref(), opts.vault_root.as_deref()]
        .into_iter()
        .flatten()
    {
        let candidate = base.join(path);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// The src an exported `<img>` should carry: a `data:` URI when
/// embedding (and the file resolves and is not absurdly large), the
/// rewriter's path for site copies, otherwise the original src.
fn image_src(src: &str, opts: &HtmlOptions, rewriter: Option<&ImageRewriter<'_>>) -> String {
    const MAX_EMBED_BYTES: u64 = 20 * 1024 * 1024;
    let Some(file) = resolve_image_file(src, opts) else {
        return src.to_string();
    };
    if opts.embed_images {
        if let Some(mime) = mime_for_path(&file)
            && std::fs::metadata(&file).is_ok_and(|meta| meta.len() <= MAX_EMBED_BYTES)
            && let Ok(bytes) = std::fs::read(&file)
        {
            return format!("data:{mime};base64,{}", base64_encode(&bytes));
        }
        return src.to_string();
    }
    rewriter
        .and_then(|rewrite| rewrite(&file))
        .unwrap_or_else(|| src.to_string())
}

fn html_dest(dest: &str, md_links_to_html: bool) -> String {
    if !md_links_to_html {
        return dest.to_string();
    }
    let (path, fragment) = match dest.split_once('#') {
        Some((path, fragment)) => (path, Some(fragment)),
        None => (dest, None),
    };
    if path.to_lowercase().ends_with(".md") && !path.contains("://") && !path.starts_with("mailto:")
    {
        let mut out = format!("{}.html", &path[..path.len() - 3]);
        if let Some(fragment) = fragment {
            out.push('#');
            out.push_str(&slugify(fragment));
        }
        out
    } else {
        dest.to_string()
    }
}

#[allow(clippy::wildcard_enum_match_arm)] // pulldown Tag/Event are wide; unhandled kinds render as their contents
fn render_events(
    markdown: &str,
    opts: &HtmlOptions,
    image_rewriter: Option<&ImageRewriter<'_>>,
) -> String {
    use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

    let options = Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_MATH
        | Options::ENABLE_GFM;
    let mut out = String::with_capacity(markdown.len());
    let mut table_alignments: Vec<Alignment> = Vec::new();
    let mut table_cell = 0usize;
    let mut in_table_head = false;
    let mut image: Option<(String, String, String)> = None; // (src, title, alt)
    // Heading text is collected so the anchor id can be emitted.
    let mut heading: Option<(u8, String, String)> = None; // (level, id-or-empty, inner html)
    // Fenced code: (language, collected text). Mermaid renders to
    // inline SVG; everything else is an escaped <pre>.
    let mut code_block: Option<(String, String)> = None;

    for event in Parser::new_ext(markdown, options) {
        // Inside a fenced block every text event is code.
        if let Some((_, code)) = &mut code_block {
            match event {
                Event::Text(text) => {
                    code.push_str(&text);
                    continue;
                }
                Event::End(TagEnd::CodeBlock) => {
                    let (lang, code) = code_block.take().unwrap_or_default();
                    push_code_block(&mut out, &lang, &code);
                    continue;
                }
                _ => continue,
            }
        }
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => push_html(&mut out, &mut heading, "<p>"),
                Tag::Heading { level, .. } => {
                    // Always slugify ourselves: wikilink fragments are
                    // slugified the same way, so anchors must match
                    // our slug, not pulldown's.
                    heading = Some((level as u8, String::new(), String::new()));
                }
                Tag::BlockQuote(kind) => match kind {
                    Some(kind) => push_html(
                        &mut out,
                        &mut heading,
                        &format!(
                            "<blockquote class=\"callout-{}\">",
                            format!("{kind:?}").to_lowercase()
                        ),
                    ),
                    None => push_html(&mut out, &mut heading, "<blockquote>"),
                },
                Tag::CodeBlock(kind) => {
                    let lang = match kind {
                        CodeBlockKind::Fenced(lang) => lang
                            .split_whitespace()
                            .next()
                            .unwrap_or_default()
                            .to_string(),
                        CodeBlockKind::Indented => String::new(),
                    };
                    code_block = Some((lang, String::new()));
                }
                Tag::List(Some(start)) => {
                    if start == 1 {
                        push_html(&mut out, &mut heading, "<ol>");
                    } else {
                        push_html(&mut out, &mut heading, &format!("<ol start=\"{start}\">"));
                    }
                }
                Tag::List(None) => push_html(&mut out, &mut heading, "<ul>"),
                Tag::Item => push_html(&mut out, &mut heading, "<li>"),
                Tag::FootnoteDefinition(label) => push_html(
                    &mut out,
                    &mut heading,
                    &format!(
                        "<div class=\"footnote\" id=\"fn-{}\">",
                        escape_attr(&slugify(&label))
                    ),
                ),
                Tag::Table(alignments) => {
                    table_alignments = alignments;
                    push_html(&mut out, &mut heading, "<table>");
                }
                Tag::TableHead => {
                    in_table_head = true;
                    table_cell = 0;
                    push_html(&mut out, &mut heading, "<thead><tr>");
                }
                Tag::TableRow => {
                    table_cell = 0;
                    push_html(&mut out, &mut heading, "<tr>");
                }
                Tag::TableCell => {
                    let tag = if in_table_head { "th" } else { "td" };
                    let style = match table_alignments.get(table_cell) {
                        Some(Alignment::Left) => " style=\"text-align:left\"",
                        Some(Alignment::Center) => " style=\"text-align:center\"",
                        Some(Alignment::Right) => " style=\"text-align:right\"",
                        _ => "",
                    };
                    push_html(&mut out, &mut heading, &format!("<{tag}{style}>"));
                    table_cell += 1;
                }
                Tag::Emphasis => push_html(&mut out, &mut heading, "<em>"),
                Tag::Strong => push_html(&mut out, &mut heading, "<strong>"),
                Tag::Strikethrough => push_html(&mut out, &mut heading, "<del>"),
                Tag::Link {
                    dest_url, title, ..
                } => {
                    let mut tag = format!(
                        "<a href=\"{}\"",
                        escape_attr(&html_dest(&dest_url, opts.md_links_to_html))
                    );
                    if !title.is_empty() {
                        tag.push_str(&format!(" title=\"{}\"", escape_attr(&title)));
                    }
                    tag.push('>');
                    push_html(&mut out, &mut heading, &tag);
                }
                Tag::Image {
                    dest_url, title, ..
                } => {
                    image = Some((dest_url.to_string(), title.to_string(), String::new()));
                }
                _ => {}
            },
            Event::End(end) => match end {
                TagEnd::Paragraph => push_html(&mut out, &mut heading, "</p>\n"),
                TagEnd::Heading(level) => {
                    if let Some((_, id, inner)) = heading.take() {
                        let id = if id.is_empty() {
                            slugify(&strip_tags(&inner))
                        } else {
                            id
                        };
                        if id.is_empty() {
                            out.push_str(&format!("<{level}>{inner}</{level}>\n"));
                        } else {
                            out.push_str(&format!(
                                "<{level} id=\"{}\">{inner}</{level}>\n",
                                escape_attr(&id)
                            ));
                        }
                    }
                }
                TagEnd::BlockQuote(_) => push_html(&mut out, &mut heading, "</blockquote>\n"),
                TagEnd::List(true) => push_html(&mut out, &mut heading, "</ol>\n"),
                TagEnd::List(false) => push_html(&mut out, &mut heading, "</ul>\n"),
                TagEnd::Item => push_html(&mut out, &mut heading, "</li>\n"),
                TagEnd::FootnoteDefinition => push_html(&mut out, &mut heading, "</div>\n"),
                TagEnd::Table => push_html(&mut out, &mut heading, "</tbody></table>\n"),
                TagEnd::TableHead => {
                    in_table_head = false;
                    push_html(&mut out, &mut heading, "</tr></thead><tbody>");
                }
                TagEnd::TableRow => push_html(&mut out, &mut heading, "</tr>\n"),
                TagEnd::TableCell => {
                    push_html(
                        &mut out,
                        &mut heading,
                        if in_table_head { "</th>" } else { "</td>" },
                    );
                }
                TagEnd::Emphasis => push_html(&mut out, &mut heading, "</em>"),
                TagEnd::Strong => push_html(&mut out, &mut heading, "</strong>"),
                TagEnd::Strikethrough => push_html(&mut out, &mut heading, "</del>"),
                TagEnd::Link => push_html(&mut out, &mut heading, "</a>"),
                TagEnd::Image => {
                    if let Some((src, title, alt)) = image.take() {
                        let mut tag = format!(
                            "<img src=\"{}\" alt=\"{}\"",
                            escape_attr(&image_src(&src, opts, image_rewriter)),
                            escape_attr(&alt)
                        );
                        if !title.is_empty() {
                            tag.push_str(&format!(" title=\"{}\"", escape_attr(&title)));
                        }
                        tag.push('>');
                        push_html(&mut out, &mut heading, &tag);
                    }
                }
                _ => {}
            },
            Event::Text(text) => match &mut image {
                Some((_, _, alt)) => alt.push_str(&text),
                None => push_html(&mut out, &mut heading, &escape_html(&text)),
            },
            Event::Code(text) => match &mut image {
                Some((_, _, alt)) => alt.push_str(&text),
                None => push_html(
                    &mut out,
                    &mut heading,
                    &format!("<code>{}</code>", escape_html(&text)),
                ),
            },
            Event::InlineMath(text) => push_html(
                &mut out,
                &mut heading,
                &format!("<span class=\"math\">\\({}\\)</span>", escape_html(&text)),
            ),
            Event::DisplayMath(text) => push_html(
                &mut out,
                &mut heading,
                &format!("<div class=\"math\">\\[{}\\]</div>", escape_html(&text)),
            ),
            // Raw HTML in a note passes through, as in Obsidian's
            // reading view — it is the vault owner's own markup.
            Event::Html(html) | Event::InlineHtml(html) => {
                // Inline SVG is sanitised before it reaches a browser.
                // Inline SVG arrives as per-tag fragments, so
                // sanitise any fragment that could carry a handler.
                let lower = html.to_ascii_lowercase();
                let html =
                    if lower.contains("<svg") || lower.contains("<script") || lower.contains(" on")
                    {
                        markdown::render::svg::sanitize(&html)
                    } else {
                        html.to_string()
                    };
                push_html(&mut out, &mut heading, &html)
            }
            Event::FootnoteReference(label) => push_html(
                &mut out,
                &mut heading,
                &format!(
                    "<sup><a href=\"#fn-{}\">{}</a></sup>",
                    escape_attr(&slugify(&label)),
                    escape_html(&label)
                ),
            ),
            Event::SoftBreak => push_html(&mut out, &mut heading, "\n"),
            Event::HardBreak => push_html(&mut out, &mut heading, "<br>\n"),
            Event::Rule => push_html(&mut out, &mut heading, "<hr>\n"),
            Event::TaskListMarker(checked) => push_html(
                &mut out,
                &mut heading,
                if checked {
                    "<input type=\"checkbox\" disabled checked> "
                } else {
                    "<input type=\"checkbox\" disabled> "
                },
            ),
        }
    }
    out
}

fn push_html(out: &mut String, heading: &mut Option<(u8, String, String)>, html: &str) {
    match heading {
        Some((_, _, inner)) => inner.push_str(html),
        None => out.push_str(html),
    }
}

fn strip_tags(html: &str) -> String {
    // Entities were escaped on the way in; undo them so anchor slugs
    // read "hello-world-friends", not "hello-world-amp-friends".
    let html = &html
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"");
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

fn push_code_block(out: &mut String, lang: &str, code: &str) {
    if lang.eq_ignore_ascii_case("mermaid") {
        // Inline vector diagram, rendered by the same engine the
        // editor and PDF export use; a diagram that fails to parse
        // degrades to its source, never to nothing.
        let theme = Theme::for_appearance(theme::Appearance::Light);
        if let Some((svg, _, _)) = markdown::fence::mermaid::svg(code, 14.0, &theme) {
            out.push_str("<figure class=\"mermaid\">\n");
            out.push_str(svg.trim());
            out.push_str("\n</figure>\n");
            return;
        }
    }
    if lang.eq_ignore_ascii_case("svg") {
        // Sanitised inline vector, same as the editor paints.
        out.push_str("<figure class=\"svg\">\n");
        out.push_str(markdown::render::svg::sanitize(code).trim());
        out.push_str("\n</figure>\n");
        return;
    }
    if lang.is_empty() {
        out.push_str("<pre><code>");
    } else {
        out.push_str(&format!(
            "<pre><code class=\"language-{}\">",
            escape_attr(lang)
        ));
    }
    out.push_str(&escape_html(code));
    out.push_str("</code></pre>\n");
}

// ---- plain text ------------------------------------------------------------

/// The note as plain text: markup stripped, structure kept readable
/// (headings, list bullets, task boxes, table rows, link targets when
/// they differ from the display text). Frontmatter is dropped.
pub fn markdown_to_plain_text(title: &str, source: &str, include_title: bool) -> String {
    use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

    let (_, body) = crate::frontmatter::split(source);
    let body = rewrite_wikilinks(&body, None);
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_MATH
        | Options::ENABLE_GFM;
    let mut out = String::with_capacity(body.len());
    if include_title && !title.trim().is_empty() && !starts_with_heading(&body) {
        out.push_str(title.trim());
        out.push_str("\n\n");
    }
    let mut list_stack: Vec<Option<u64>> = Vec::new();
    let mut link: Option<(String, String)> = None; // (dest, display)
    let mut in_table_cell = false;
    let mut first_cell = true;

    let push = |out: &mut String, link: &mut Option<(String, String)>, text: &str| match link {
        Some((_, display)) => display.push_str(text),
        None => out.push_str(text),
    };

    for event in Parser::new_ext(&body, options) {
        match event {
            Event::Start(tag) => match tag {
                Tag::List(start) => list_stack.push(start),
                Tag::Item => {
                    let indent = "  ".repeat(list_stack.len().saturating_sub(1));
                    match list_stack.last_mut() {
                        Some(Some(n)) => {
                            out.push_str(&format!("{indent}{n}. "));
                            *n += 1;
                        }
                        _ => out.push_str(&format!("{indent}- ")),
                    }
                }
                Tag::Link { dest_url, .. } => link = Some((dest_url.to_string(), String::new())),
                Tag::TableCell => {
                    if !first_cell {
                        out.push_str(" | ");
                    }
                    first_cell = false;
                    in_table_cell = true;
                }
                Tag::TableRow | Tag::TableHead => {
                    first_cell = true;
                }
                Tag::BlockQuote(_) => out.push_str("> "),
                Tag::Paragraph
                | Tag::Heading { .. }
                | Tag::CodeBlock(_)
                | Tag::HtmlBlock
                | Tag::FootnoteDefinition(_)
                | Tag::DefinitionList
                | Tag::DefinitionListTitle
                | Tag::DefinitionListDefinition
                | Tag::Table(_)
                | Tag::Emphasis
                | Tag::Strong
                | Tag::Strikethrough
                | Tag::Superscript
                | Tag::Subscript
                | Tag::Image { .. }
                | Tag::MetadataBlock(_) => {}
            },
            Event::End(end) => match end {
                TagEnd::Paragraph | TagEnd::Heading(_) => out.push_str("\n\n"),
                TagEnd::Item => out.push('\n'),
                TagEnd::List(_) => {
                    list_stack.pop();
                    if list_stack.is_empty() {
                        out.push('\n');
                    }
                }
                TagEnd::Link => {
                    if let Some((dest, display)) = link.take() {
                        out.push_str(&display);
                        if !dest.is_empty()
                            && !dest.starts_with('#')
                            && display.trim() != dest.trim()
                        {
                            out.push_str(&format!(" ({dest})"));
                        }
                    }
                }
                TagEnd::TableCell => in_table_cell = false,
                TagEnd::TableRow | TagEnd::TableHead => out.push('\n'),
                TagEnd::Table => out.push('\n'),
                TagEnd::CodeBlock => out.push('\n'),
                TagEnd::BlockQuote(_) => out.push('\n'),
                TagEnd::HtmlBlock
                | TagEnd::FootnoteDefinition
                | TagEnd::DefinitionList
                | TagEnd::DefinitionListTitle
                | TagEnd::DefinitionListDefinition
                | TagEnd::Emphasis
                | TagEnd::Strong
                | TagEnd::Strikethrough
                | TagEnd::Superscript
                | TagEnd::Subscript
                | TagEnd::Image
                | TagEnd::MetadataBlock(_) => {}
            },
            Event::Text(text) | Event::Code(text) => push(&mut out, &mut link, &text),
            Event::InlineMath(text) => push(&mut out, &mut link, &text),
            Event::DisplayMath(text) => {
                out.push_str(&text);
                out.push_str("\n\n");
            }
            Event::SoftBreak => push(&mut out, &mut link, if in_table_cell { " " } else { "\n" }),
            Event::HardBreak => push(&mut out, &mut link, "\n"),
            Event::Rule => out.push_str("---\n\n"),
            Event::TaskListMarker(checked) => {
                out.push_str(if checked { "[x] " } else { "[ ] " });
            }
            Event::FootnoteReference(label) => push(&mut out, &mut link, &format!("[{label}]")),
            Event::Html(_) | Event::InlineHtml(_) => {}
        }
    }
    // Collapse 3+ blank lines; end with exactly one newline.
    let mut cleaned = String::with_capacity(out.len());
    let mut blank_run = 0usize;
    for line in out.lines() {
        if line.trim().is_empty() {
            blank_run += 1;
            if blank_run > 1 {
                continue;
            }
            cleaned.push('\n');
        } else {
            blank_run = 0;
            cleaned.push_str(line.trim_end());
            cleaned.push('\n');
        }
    }
    let cleaned = cleaned.trim_start_matches('\n').to_string();
    if cleaned.is_empty() {
        cleaned
    } else {
        format!("{}\n", cleaned.trim_end())
    }
}

/// Headings of a note (level, text), for the site search index.
pub(crate) fn note_headings(source: &str) -> Vec<(u8, String)> {
    use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
    let (_, body) = crate::frontmatter::split(source);
    let mut headings = Vec::new();
    let mut current: Option<(u8, String)> = None;
    for event in Parser::new_ext(&body, Options::ENABLE_GFM) {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                current = Some((level as u8, String::new()));
            }
            Event::Text(text) | Event::Code(text) => {
                if let Some((_, acc)) = &mut current {
                    acc.push_str(&text);
                }
            }
            Event::End(TagEnd::Heading(_)) => {
                if let Some((level, text)) = current.take()
                    && !text.trim().is_empty()
                {
                    headings.push((level, text.trim().to_string()));
                }
            }
            Event::Start(_)
            | Event::End(_)
            | Event::InlineMath(_)
            | Event::DisplayMath(_)
            | Event::Html(_)
            | Event::InlineHtml(_)
            | Event::FootnoteReference(_)
            | Event::SoftBreak
            | Event::HardBreak
            | Event::Rule
            | Event::TaskListMarker(_) => {}
        }
    }
    headings
}

// ---- whole-vault static site ----------------------------------------------

/// One note headed for the site: vault-relative path with `/`
/// separators (`Projects/Plan.md`), display title, full source.
pub struct SiteNote {
    pub rel_path: String,
    pub title: String,
    pub source: String,
}

#[derive(Debug, Default)]
pub struct SiteReport {
    pub pages: usize,
    pub assets_copied: usize,
    pub unresolved_links: usize,
    /// Resolved note-to-note edges (graph page + backlinks).
    pub edges: usize,
    /// Notes skipped by publish selection (`publish: false` etc.);
    /// filled by the publish layer, not the site writer.
    pub skipped: usize,
}

/// Published-site colour scheme. `Auto` follows the reader's
/// `prefers-color-scheme`; every page also carries a toggle that
/// stores the reader's choice in `localStorage`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SiteTheme {
    #[default]
    Auto,
    Light,
    Dark,
}

impl SiteTheme {
    pub fn id(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
    pub fn from_id(id: &str) -> Self {
        match id.trim().to_ascii_lowercase().as_str() {
            "light" => Self::Light,
            "dark" => Self::Dark,
            _ => Self::Auto,
        }
    }
    pub fn next(self) -> Self {
        match self {
            Self::Auto => Self::Light,
            Self::Light => Self::Dark,
            Self::Dark => Self::Auto,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto (reader preference)",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }
}

/// Publish extras on top of the plain site export (Wave 12).
#[derive(Clone, Copy, Debug)]
pub struct SiteOptions {
    pub theme: SiteTheme,
    pub backlinks: bool,
    pub graph: bool,
    pub search: bool,
}

impl Default for SiteOptions {
    fn default() -> Self {
        Self {
            theme: SiteTheme::Auto,
            backlinks: true,
            graph: true,
            search: true,
        }
    }
}

/// Relative href from the page at `from_rel` (site-relative, `.html`)
/// to `to_rel` (site-relative). Both use `/` separators.
pub(crate) fn relative_href(from_rel: &str, to_rel: &str) -> String {
    let from_dir: Vec<&str> = from_rel
        .rsplit_once('/')
        .map(|(dir, _)| dir.split('/').collect())
        .unwrap_or_default();
    let to_parts: Vec<&str> = to_rel.split('/').collect();
    let mut common = 0;
    while common < from_dir.len()
        && common + 1 < to_parts.len()
        && from_dir[common] == to_parts[common]
    {
        common += 1;
    }
    let mut href = String::new();
    for _ in common..from_dir.len() {
        href.push_str("../");
    }
    href.push_str(&to_parts[common..].join("/"));
    href
}

fn site_page_rel(rel_path: &str) -> String {
    format!("{}.html", strip_md(rel_path))
}

/// Export every note as a static site under `out_dir`: one HTML page
/// per note (folder structure preserved), an `index.html` with the
/// full navigation tree and a client-side search box, and
/// `search-index.json` (title, path, headings, plain text per note).
/// Wikilinks resolve by vault-relative path, then by unique file
/// stem, then by title — unresolved ones render as plain text and are
/// counted in the report. Images embed as data URIs when
/// `opts.embed_images`, otherwise referenced files are copied into
/// the site mirroring their vault-relative path.
pub fn export_site(
    notes: &[SiteNote],
    vault_name: &str,
    out_dir: &Path,
    opts: &HtmlOptions,
) -> Result<SiteReport, String> {
    export_site_with_options(notes, vault_name, out_dir, opts, &SiteOptions::default())
}

/// As [`export_site`], with publish options (theme, backlinks,
/// graph page, client search). Writes, beside the note pages and
/// `index.html`: `style.css`, `search.js`, `theme.js`,
/// `search-index.json`, `graph.html` + `graph.json` (when enabled),
/// `404.html` and `sitemap.xml` — a folder any static host serves.
pub fn export_site_with_options(
    notes: &[SiteNote],
    vault_name: &str,
    out_dir: &Path,
    opts: &HtmlOptions,
    site: &SiteOptions,
) -> Result<SiteReport, String> {
    if notes.is_empty() {
        return Err("the vault has no notes to export".to_string());
    }
    std::fs::create_dir_all(out_dir)
        .map_err(|error| format!("could not create {}: {error}", out_dir.display()))?;

    // Resolution maps: full rel path (no ext), stem, title — all
    // lowercased. A stem/title shared by several notes is ambiguous
    // and drops out, so links never silently pick the wrong note.
    let mut by_path: HashMap<String, String> = HashMap::new();
    let mut by_stem: HashMap<String, Option<String>> = HashMap::new();
    let mut by_title: HashMap<String, Option<String>> = HashMap::new();
    for note in notes {
        let page = site_page_rel(&note.rel_path);
        by_path.insert(strip_md(&note.rel_path).to_lowercase(), page.clone());
        let stem = strip_md(&note.rel_path)
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .to_lowercase();
        match by_stem.get(&stem) {
            None => {
                by_stem.insert(stem, Some(page.clone()));
            }
            Some(Some(existing)) if *existing != page => {
                by_stem.insert(stem, None);
            }
            _ => {}
        }
        let title = note.title.trim().to_lowercase();
        if !title.is_empty() {
            match by_title.get(&title) {
                None => {
                    by_title.insert(title, Some(page));
                }
                Some(Some(existing)) if *existing != page => {
                    by_title.insert(title, None);
                }
                _ => {}
            }
        }
    }
    let resolve_page = |target: &str| -> Option<String> {
        let key = strip_md(target.trim().trim_start_matches('/')).to_lowercase();
        by_path
            .get(&key)
            .cloned()
            .or_else(|| by_stem.get(&key).cloned().flatten())
            .or_else(|| {
                by_stem
                    .get(key.rsplit('/').next().unwrap_or(&key))
                    .cloned()
                    .flatten()
            })
            .or_else(|| by_title.get(&key).cloned().flatten())
    };

    let mut report = SiteReport::default();
    let unresolved = std::cell::Cell::new(0usize);
    let copied = std::cell::RefCell::new(Vec::<(PathBuf, String)>::new());
    let mut search_index = Vec::with_capacity(notes.len());

    // Sorted for a stable nav and index.
    let mut sorted: Vec<&SiteNote> = notes.iter().collect();
    sorted.sort_by_key(|a| a.rel_path.to_lowercase());

    // Note-to-note edges from the vault index's own link parser
    // (wikilinks + markdown links, code spans excluded), resolved
    // against the published set only: a link to an unpublished note
    // is not an edge and renders as text, exactly like a missing one.
    let title_by_page: HashMap<String, String> = sorted
        .iter()
        .map(|note| (site_page_rel(&note.rel_path), note.title.clone()))
        .collect();
    let mut edge_set = std::collections::BTreeSet::new();
    for note in &sorted {
        let from_page = site_page_rel(&note.rel_path);
        let indexed = crate::vault_index::IndexedNote::parse(
            PathBuf::from(&note.rel_path),
            note.title.clone(),
            &note.source,
        );
        for link in &indexed.links {
            if link.target.contains("://") || is_image_path(&link.target) {
                continue;
            }
            let resolved = if link.wikilink {
                resolve_page(&link.target)
            } else {
                // Markdown link: resolve relative to the note folder.
                let dir = note
                    .rel_path
                    .rsplit_once('/')
                    .map(|(dir, _)| dir.to_string())
                    .unwrap_or_default();
                let joined = if dir.is_empty() {
                    link.target.clone()
                } else {
                    format!("{dir}/{}", link.target)
                };
                resolve_page(&normalize_rel(&joined)).or_else(|| resolve_page(&link.target))
            };
            if let Some(to_page) = resolved
                && to_page != from_page
            {
                edge_set.insert((from_page.clone(), to_page));
            }
        }
    }
    let edges: Vec<(String, String)> = edge_set.into_iter().collect();
    report.edges = edges.len();
    let mut backlinks: HashMap<String, Vec<(String, String)>> = HashMap::new();
    for (from, to) in &edges {
        if let Some(title) = title_by_page.get(from) {
            backlinks
                .entry(to.clone())
                .or_default()
                .push((title.clone(), from.clone()));
        }
    }

    for note in &sorted {
        let page_rel = site_page_rel(&note.rel_path);
        let resolver = |target: &str, fragment: Option<&str>| -> Option<String> {
            match resolve_page(target) {
                Some(page) => {
                    let mut href = relative_href(&page_rel, &page);
                    if let Some(fragment) = fragment.filter(|f| !f.is_empty()) {
                        href.push('#');
                        href.push_str(&slugify(fragment.trim_start_matches('^')));
                    }
                    Some(href)
                }
                None => {
                    unresolved.set(unresolved.get() + 1);
                    None
                }
            }
        };
        let note_dir = note
            .rel_path
            .rsplit_once('/')
            .map(|(dir, _)| dir.to_string())
            .unwrap_or_default();
        let vault_root = opts.vault_root.clone();
        let page_for_assets = page_rel.clone();
        let image_rewriter = |file: &Path| -> Option<String> {
            // Mirror the vault-relative path inside the site; files
            // outside the vault land under assets/.
            let rel = vault_root
                .as_deref()
                .and_then(|root| file.strip_prefix(root).ok())
                .map(|rel| rel.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|| {
                    format!(
                        "assets/{}",
                        file.file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "image".to_string())
                    )
                });
            copied.borrow_mut().push((file.to_path_buf(), rel.clone()));
            Some(relative_href(&page_for_assets, &rel))
        };
        let mut page_opts = opts.clone();
        page_opts.md_links_to_html = true;
        page_opts.base_dir = opts
            .vault_root
            .as_ref()
            .map(|root| root.join(&note_dir))
            .or_else(|| opts.base_dir.clone());
        let body = markdown_to_html_body(
            &note.title,
            &note.source,
            &page_opts,
            Some(&resolver),
            Some(&image_rewriter),
        );
        let mut body = body;
        if site.backlinks
            && let Some(links) = backlinks.get(&page_rel)
            && !links.is_empty()
        {
            body.push_str("<section class=\"backlinks\">\n<h2>Backlinks</h2>\n<ul>\n");
            for (title, from) in links {
                body.push_str(&format!(
                    "<li><a href=\"{}\">{}</a></li>\n",
                    escape_attr(&relative_href(&page_rel, from)),
                    escape_html(title)
                ));
            }
            body.push_str("</ul>\n</section>\n");
        }
        let nav = site_nav(&sorted, &page_rel, vault_name, site);
        let html = site_page(&note.title, vault_name, &nav, &body, &page_rel, site);
        let out_path = out_dir.join(&page_rel);
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("could not create {}: {error}", parent.display()))?;
        }
        crate::save::atomic_write(&out_path, &html)
            .map_err(|error| format!("could not write {}: {error}", out_path.display()))?;
        report.pages += 1;
        search_index.push(serde_json::json!({
            "title": note.title,
            "path": page_rel,
            "headings": note_headings(&note.source)
                .iter()
                .map(|(_, text)| text.clone())
                .collect::<Vec<_>>(),
            "text": markdown_to_plain_text(&note.title, &note.source, false),
        }));
    }

    // Copied image assets (deduped by destination).
    let mut seen = std::collections::HashSet::new();
    for (from, rel) in copied.into_inner() {
        if !seen.insert(rel.clone()) {
            continue;
        }
        let dest = out_dir.join(&rel);
        if let Some(parent) = dest.parent()
            && let Err(error) = std::fs::create_dir_all(parent)
        {
            crate::diagnostics::warn(
                &format!("creating exported-asset folder {}", parent.display()),
                &error,
            );
        }
        match std::fs::copy(&from, &dest) {
            Ok(_) => report.assets_copied += 1,
            // A missing asset in the export must not be silent: the
            // published page would show a broken image.
            Err(error) => crate::diagnostics::error(
                &format!(
                    "copying exported asset {} to {}",
                    from.display(),
                    dest.display()
                ),
                &error,
            ),
        }
    }

    let index_body = format!(
        "<h1>{}</h1>\n<p>{} published notes.</p>\n{}",
        escape_html(vault_name),
        sorted.len(),
        if site.graph {
            "<p><a href=\"graph.html\">Graph view</a></p>\n"
        } else {
            ""
        }
    );
    let index = site_page(
        vault_name,
        vault_name,
        &site_nav(&sorted, "index.html", vault_name, site),
        &index_body,
        "index.html",
        site,
    );
    crate::save::atomic_write(&out_dir.join("index.html"), &index)
        .map_err(|error| format!("could not write index.html: {error}"))?;
    let index_json = serde_json::to_string_pretty(&search_index)
        .map_err(|error| format!("could not build search index: {error}"))?;
    crate::save::atomic_write(&out_dir.join("search-index.json"), &index_json)
        .map_err(|error| format!("could not write search-index.json: {error}"))?;
    // Shared assets: stylesheet + the two client scripts. Search
    // reads search-index.json relative to search.js itself, so it
    // works from nested pages and under a sub-path deployment.
    for (name, contents) in [
        ("style.css", SITE_CSS),
        ("theme.js", SITE_THEME_SCRIPT),
        ("search.js", SITE_SEARCH_JS),
    ] {
        crate::save::atomic_write(&out_dir.join(name), contents)
            .map_err(|error| format!("could not write {name}: {error}"))?;
    }
    if site.graph {
        let graph_body = graph_page_body(&sorted, &edges, &title_by_page);
        let graph = site_page(
            "Graph",
            vault_name,
            &site_nav(&sorted, "graph.html", vault_name, site),
            &graph_body,
            "graph.html",
            site,
        );
        crate::save::atomic_write(&out_dir.join("graph.html"), &graph)
            .map_err(|error| format!("could not write graph.html: {error}"))?;
        let graph_json = serde_json::json!({
            "nodes": sorted.iter().map(|note| serde_json::json!({
                "title": note.title,
                "path": site_page_rel(&note.rel_path),
            })).collect::<Vec<_>>(),
            "edges": edges.iter().map(|(from, to)| serde_json::json!({
                "from": from, "to": to,
            })).collect::<Vec<_>>(),
        });
        let graph_json = serde_json::to_string_pretty(&graph_json)
            .map_err(|error| format!("could not build graph data: {error}"))?;
        crate::save::atomic_write(&out_dir.join("graph.json"), &graph_json)
            .map_err(|error| format!("could not write graph.json: {error}"))?;
    }
    let not_found = site_page(
        "Not found",
        vault_name,
        &site_nav(&sorted, "404.html", vault_name, site),
        "<h1>Not found</h1>\n<p>That page is not part of this published vault.</p>\n",
        "404.html",
        site,
    );
    crate::save::atomic_write(&out_dir.join("404.html"), &not_found)
        .map_err(|error| format!("could not write 404.html: {error}"))?;
    let mut sitemap = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n",
    );
    for note in &sorted {
        sitemap.push_str(&format!(
            "<url><loc>{}</loc></url>\n",
            escape_html(&site_page_rel(&note.rel_path))
        ));
    }
    sitemap.push_str("</urlset>\n");
    crate::save::atomic_write(&out_dir.join("sitemap.xml"), &sitemap)
        .map_err(|error| format!("could not write sitemap.xml: {error}"))?;
    report.unresolved_links = unresolved.get();
    Ok(report)
}

/// Normalise a `/`-relative path (`a/../b` -> `b`), for resolving
/// markdown links against the linking note's folder.
fn normalize_rel(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    parts.join("/")
}

const SITE_CSS: &str = "\
:root { color-scheme: light; --bg:#fff; --fg:#1c1c1e; --muted:#52525b; --line:#e4e4e7; \
--code:#f4f4f5; --accent:#6d4fc2; }\n\
:root[data-theme=\"dark\"] { color-scheme: dark; --bg:#18181b; --fg:#e4e4e7; --muted:#a1a1aa; \
--line:#27272a; --code:#27272a; --accent:#b79ced; }\n\
@media (prefers-color-scheme: dark) { :root[data-theme=\"auto\"] { color-scheme: dark; \
--bg:#18181b; --fg:#e4e4e7; --muted:#a1a1aa; --line:#27272a; --code:#27272a; --accent:#b79ced; } }\n\
body { font-family: system-ui, -apple-system, 'Segoe UI', sans-serif; line-height: 1.65; \
margin: 2rem auto; max-width: 46rem; padding: 0 1rem; color: var(--fg); background: var(--bg); }\n\
a { color: var(--accent); }\n\
pre { background: var(--code); padding: 1rem; overflow-x: auto; border-radius: 8px; }\n\
code { background: var(--code); padding: 0.1em 0.3em; border-radius: 4px; \
font-family: ui-monospace, 'SF Mono', Menlo, Consolas, monospace; font-size: 0.92em; }\n\
pre code { background: none; padding: 0; }\n\
blockquote { border-left: 3px solid var(--line); margin-left: 0; padding-left: 1rem; color: var(--muted); }\n\
table { border-collapse: collapse; }\n\
th, td { border: 1px solid var(--line); padding: 0.3rem 0.6rem; }\n\
img, svg { max-width: 100%; height: auto; }\n\
figure.mermaid { margin: 1rem 0; text-align: center; }\n\
nav.site-nav { border-bottom: 1px solid var(--line); padding-bottom: 0.75rem; margin-bottom: 1.5rem; }\n\
nav.site-nav ul { list-style: none; padding-left: 1rem; }\n\
nav.site-nav > ul { padding-left: 0; }\n\
.site-tools { display: flex; gap: 0.5rem; align-items: center; flex-wrap: wrap; }\n\
#site-search { flex: 1; min-width: 10rem; padding: 0.35rem 0.6rem; border: 1px solid var(--line); \
border-radius: 8px; background: var(--bg); color: var(--fg); }\n\
#theme-toggle { padding: 0.35rem 0.6rem; border: 1px solid var(--line); border-radius: 8px; \
background: var(--bg); color: var(--fg); cursor: pointer; }\n\
#site-results { list-style: none; padding-left: 0; }\n\
section.backlinks { border-top: 1px solid var(--line); margin-top: 2rem; }\n\
svg.graph text { fill: var(--fg); font-size: 11px; }\n\
svg.graph line { stroke: var(--muted); stroke-opacity: 0.5; }\n\
svg.graph circle { fill: var(--accent); }\n";

/// Runs in <head>: applies the reader's stored theme choice before
/// first paint (the published default is the html data-theme attr).
const SITE_THEME_SCRIPT: &str = "\
(function(){try{var t=localStorage.getItem('mindvault-theme');\
if(t==='light'||t==='dark'||t==='auto')document.documentElement.dataset.theme=t;}catch(e){}})();\n";

/// Client search over search-index.json + the theme toggle. The
/// index URL is resolved against this script's own URL, so nested
/// pages and sub-path deployments both work.
const SITE_SEARCH_JS: &str = "\
(function(){\n\
var base=new URL('.',document.currentScript.src);\n\
var toggle=document.getElementById('theme-toggle');\n\
if(toggle){toggle.addEventListener('click',function(){\n\
var root=document.documentElement;\n\
var dark=root.dataset.theme==='dark'||(root.dataset.theme==='auto'&&matchMedia('(prefers-color-scheme: dark)').matches);\n\
root.dataset.theme=dark?'light':'dark';\n\
try{localStorage.setItem('mindvault-theme',root.dataset.theme);}catch(e){}});}\n\
var box=document.getElementById('site-search');\n\
var list=document.getElementById('site-results');\n\
if(!box||!list)return;\n\
var index=[];\n\
fetch(new URL('search-index.json',base)).then(function(r){return r.json();})\
.then(function(data){index=data;}).catch(function(){});\n\
box.addEventListener('input',function(){\n\
var q=box.value.trim().toLowerCase();list.innerHTML='';if(!q)return;\n\
var shown=0;\n\
for(var i=0;i<index.length&&shown<50;i++){\n\
var note=index[i];\n\
var hay=(note.title+' '+note.headings.join(' ')+' '+note.text).toLowerCase();\n\
if(hay.indexOf(q)!==-1){\n\
var li=document.createElement('li');var a=document.createElement('a');\n\
a.href=new URL(note.path,base).href;a.textContent=note.title;\n\
li.appendChild(a);list.appendChild(li);shown++;}}});\n\
})();\n";

/// The graph page body: a deterministic circular-layout SVG (no JS
/// needed to read it) plus the edge list as plain links.
fn graph_page_body(
    notes: &[&SiteNote],
    edges: &[(String, String)],
    title_by_page: &HashMap<String, String>,
) -> String {
    let mut out = String::from("<h1>Graph</h1>\n");
    let count = notes.len().max(1) as f64;
    let (cx, cy, radius) = (320.0_f64, 240.0_f64, 190.0_f64);
    let pos = |index: usize| -> (f64, f64) {
        if notes.len() == 1 {
            return (cx, cy);
        }
        let angle = std::f64::consts::TAU * index as f64 / count - std::f64::consts::FRAC_PI_2;
        (cx + radius * angle.cos(), cy + radius * angle.sin())
    };
    let index_of: HashMap<String, usize> = notes
        .iter()
        .enumerate()
        .map(|(index, note)| (site_page_rel(&note.rel_path), index))
        .collect();
    out.push_str(
        "<svg class=\"graph\" viewBox=\"0 0 640 480\" role=\"img\" aria-label=\"Note graph\">\n",
    );
    for (from, to) in edges {
        if let (Some(&a), Some(&b)) = (index_of.get(from), index_of.get(to)) {
            let (x1, y1) = pos(a);
            let (x2, y2) = pos(b);
            out.push_str(&format!(
                "<line x1=\"{x1:.1}\" y1=\"{y1:.1}\" x2=\"{x2:.1}\" y2=\"{y2:.1}\"/>\n"
            ));
        }
    }
    for (index, note) in notes.iter().enumerate() {
        let (x, y) = pos(index);
        out.push_str(&format!(
            "<a href=\"{}\"><circle cx=\"{x:.1}\" cy=\"{y:.1}\" r=\"5\"/>\
             <text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\">{}</text></a>\n",
            escape_attr(&site_page_rel(&note.rel_path)),
            x,
            y - 10.0,
            escape_html(&note.title)
        ));
    }
    out.push_str("</svg>\n<h2>Links</h2>\n<ul>\n");
    for (from, to) in edges {
        let from_title = title_by_page.get(from).map(String::as_str).unwrap_or(from);
        let to_title = title_by_page.get(to).map(String::as_str).unwrap_or(to);
        out.push_str(&format!(
            "<li><a href=\"{}\">{}</a> → <a href=\"{}\">{}</a></li>\n",
            escape_attr(from),
            escape_html(from_title),
            escape_attr(to),
            escape_html(to_title)
        ));
    }
    out.push_str("</ul>\n");
    out
}

fn site_page(
    title: &str,
    vault_name: &str,
    nav: &str,
    body: &str,
    page_rel: &str,
    site: &SiteOptions,
) -> String {
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\" data-theme=\"{}\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <title>{} — {}</title>\n<link rel=\"stylesheet\" href=\"{}\">\n\
         <script src=\"{}\"></script>\n</head>\n<body>\n{}\n<main>\n{}\n</main>\n\
         <script src=\"{}\" defer></script>\n</body>\n</html>\n",
        site.theme.id(),
        escape_html(title),
        escape_html(vault_name),
        escape_attr(&relative_href(page_rel, "style.css")),
        escape_attr(&relative_href(page_rel, "theme.js")),
        nav,
        body,
        escape_attr(&relative_href(page_rel, "search.js")),
    )
}

/// Navigation tree: folders as nested lists, notes as links relative
/// to the page being written. The current page is marked.
fn site_nav(
    notes: &[&SiteNote],
    current_page: &str,
    vault_name: &str,
    site: &SiteOptions,
) -> String {
    #[derive(Default)]
    struct Node {
        folders: Vec<(String, Node)>,
        pages: Vec<(String, String)>, // (title, page rel)
    }
    fn insert(node: &mut Node, parts: &[&str], title: &str, page: &str) {
        if parts.len() <= 1 {
            node.pages.push((title.to_string(), page.to_string()));
            return;
        }
        let folder = parts[0].to_string();
        let index = match node.folders.iter().position(|(name, _)| *name == folder) {
            Some(index) => index,
            None => {
                node.folders.push((folder, Node::default()));
                node.folders.len() - 1
            }
        };
        insert(&mut node.folders[index].1, &parts[1..], title, page);
    }
    fn render(node: &Node, current_page: &str, out: &mut String) {
        out.push_str("<ul>\n");
        for (name, child) in &node.folders {
            out.push_str(&format!("<li><span>{}</span>\n", escape_html(name)));
            render(child, current_page, out);
            out.push_str("</li>\n");
        }
        for (title, page) in &node.pages {
            let current = if page == current_page {
                " aria-current=\"page\""
            } else {
                ""
            };
            out.push_str(&format!(
                "<li><a href=\"{}\"{}>{}</a></li>\n",
                escape_attr(&relative_href(current_page, page)),
                current,
                escape_html(title)
            ));
        }
        out.push_str("</ul>\n");
    }
    let mut root = Node::default();
    for note in notes {
        let page = site_page_rel(&note.rel_path);
        let parts: Vec<&str> = note.rel_path.split('/').collect();
        insert(&mut root, &parts, &note.title, &page);
    }
    let mut out = String::from("<nav class=\"site-nav\">\n");
    out.push_str(&format!(
        "<p><a href=\"{}\"><strong>{}</strong></a></p>\n",
        escape_attr(&relative_href(current_page, "index.html")),
        escape_html(vault_name)
    ));
    render(&root, current_page, &mut out);
    out.push_str("<div class=\"site-tools\">\n");
    if site.search {
        out.push_str(
            "<input id=\"site-search\" type=\"search\" placeholder=\"Search notes…\" \
             aria-label=\"Search notes\">\n",
        );
    }
    if site.graph {
        out.push_str(&format!(
            "<a href=\"{}\">Graph</a>\n",
            escape_attr(&relative_href(current_page, "graph.html"))
        ));
    }
    out.push_str(
        "<button id=\"theme-toggle\" type=\"button\" aria-label=\"Toggle colour theme\">Theme</button>\n</div>\n",
    );
    if site.search {
        out.push_str("<ul id=\"site-results\"></ul>\n");
    }
    out.push_str("</nav>");
    out
}

// ---- external programs: pandoc + print ------------------------------------

/// Find an executable by name in a PATH-style string. Pure, so tests
/// can point it at a fixture directory.
pub(crate) fn find_program_in(name: &str, path_var: &str) -> Option<PathBuf> {
    for dir in std::env::split_paths(path_var) {
        for candidate_name in crate::platform::exe_candidates(crate::platform::current_os(), name) {
            let candidate = dir.join(candidate_name);
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::metadata(path)
            .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// Find a program on the real PATH plus the usual install locations
/// a GUI app's PATH often misses (Homebrew, ~/.local/bin).
pub(crate) fn find_program(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var("PATH").unwrap_or_default();
    if let Some(found) = find_program_in(name, &path_var) {
        return Some(found);
    }
    let mut extra = vec![
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/bin"),
        PathBuf::from("/bin"),
    ];
    if let Some(home) = crate::platform::home_dir() {
        extra.push(home.join(".local/bin"));
    }
    let names = crate::platform::exe_candidates(crate::platform::current_os(), name);
    extra.into_iter().find_map(|dir| {
        names
            .iter()
            .map(|candidate_name| dir.join(candidate_name))
            .find(|candidate| is_executable(candidate))
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PandocFormat {
    Docx,
    Odt,
}

impl PandocFormat {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Docx => "DOCX",
            Self::Odt => "ODT",
        }
    }
    pub(crate) fn extension(self) -> &'static str {
        match self {
            Self::Docx => "docx",
            Self::Odt => "odt",
        }
    }
}

/// The honest notice shown when pandoc is missing, install hint
/// included. One string, used by the dialog and the command alike.
pub(crate) fn pandoc_missing_notice() -> String {
    "DOCX/ODT export needs pandoc, which was not found on this system. \
     Install it (e.g. `sudo apt install pandoc`, `sudo pacman -S pandoc`, \
     `brew install pandoc`, or `winget install pandoc` on Windows) and try \
     again — HTML, PDF and plain-text export work without it."
        .to_string()
}

/// `pandoc --version` first line, for the dialog's status row.
pub(crate) fn pandoc_version(pandoc: &Path) -> Option<String> {
    let output = crate::platform::hidden_command(pandoc)
        .arg("--version")
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines().next().map(|line| line.trim().to_string())
}

/// Convert a note to DOCX/ODT with pandoc: markdown on stdin,
/// wikilinks flattened to display text, images resolved against the
/// note folder / vault root via `--resource-path`.
pub(crate) fn run_pandoc(
    pandoc: &Path,
    format: PandocFormat,
    title: &str,
    source: &str,
    out_path: &Path,
    opts: &HtmlOptions,
) -> Result<(), String> {
    let (_, body) = crate::frontmatter::split(source);
    let body = rewrite_wikilinks(&body, None);
    let mut command = crate::platform::hidden_command(pandoc);
    command
        .arg("--from")
        .arg("markdown")
        .arg("--to")
        .arg(format.extension())
        .arg("--output")
        .arg(out_path)
        .arg("--metadata")
        .arg(format!("title={title}"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let resource_paths: Vec<String> = [opts.base_dir.as_deref(), opts.vault_root.as_deref()]
        .into_iter()
        .flatten()
        .map(|dir| dir.to_string_lossy().into_owned())
        .collect();
    if !resource_paths.is_empty() {
        command.arg("--resource-path").arg(resource_paths.join(
            crate::platform::path_list_separator(crate::platform::current_os()),
        ));
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("could not run pandoc: {error}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        // A pandoc that died early closes stdin; its exit status
        // below is the real error, this is just the trace.
        crate::diagnostics::warn_on_err(
            "feeding pandoc on stdin",
            stdin.write_all(body.as_bytes()),
        );
    }
    let output = child
        .wait_with_output()
        .map_err(|error| format!("pandoc failed: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.lines().next().unwrap_or("unknown error");
        Err(format!("pandoc {} export failed: {detail}", format.label()))
    }
}

/// What printing actually did, so the notice can say it plainly.
#[derive(Debug)]
pub(crate) enum PrintOutcome {
    /// Sent to the printer queue with `lp`.
    Queued { program: PathBuf, detail: String },
    /// No `lp` (or it failed): the PDF was opened in the system
    /// viewer, whose print dialog takes it from there.
    OpenedInViewer { pdf: PathBuf, why: String },
    /// Neither route worked; the PDF path is in the message.
    Failed(String),
}

/// Print PDF bytes: write a temp PDF, send it with `lp` when present,
/// otherwise open it in the system PDF viewer (`xdg-open` / `open`)
/// as the honest fallback. `path_var` is injectable for tests.
pub(crate) fn print_pdf_bytes(title: &str, bytes: &[u8], path_var: &str) -> PrintOutcome {
    print_pdf_bytes_with(title, bytes, path_var, &|lp, title, pdf| {
        crate::platform::hidden_command(lp)
            .arg("-t")
            .arg(title)
            .arg(pdf)
            .output()
            .map(|output| LpRun {
                success: output.status.success(),
                stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            })
            .map_err(|error| error.to_string())
    })
}

/// One `lp` invocation's result, split from the process so the
/// queueing logic is testable without executing anything: a fake
/// `lp` script in a temp dir fails on hosts whose temp mount is
/// `noexec` (MD's laptop, 2026-12-24) even though the real `lp`
/// route is fine.
struct LpRun {
    success: bool,
    stdout: String,
    stderr: String,
}

fn print_pdf_bytes_with(
    title: &str,
    bytes: &[u8],
    path_var: &str,
    run_lp: &dyn Fn(&Path, &str, &Path) -> Result<LpRun, String>,
) -> PrintOutcome {
    let pdf =
        std::env::temp_dir().join(format!("mindvault-print-{}.pdf", sanitize_filename(title)));
    if let Err(error) = crate::save::atomic_write_bytes(&pdf, bytes) {
        return PrintOutcome::Failed(format!(
            "could not write the print PDF to {}: {error}",
            pdf.display()
        ));
    }
    if let Some(lp) = find_program_in("lp", path_var) {
        match run_lp(&lp, title, &pdf) {
            Ok(run) if run.success => {
                let detail = run
                    .stdout
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                return PrintOutcome::Queued {
                    program: lp,
                    detail,
                };
            }
            Ok(run) => {
                let why = run.stderr.lines().next().unwrap_or("lp failed").trim();
                return open_in_viewer(pdf, path_var, format!("lp could not print ({why})"));
            }
            Err(error) => {
                return open_in_viewer(pdf, path_var, format!("lp could not run ({error})"));
            }
        }
    }
    open_in_viewer(pdf, path_var, "no `lp` print command was found".to_string())
}

fn open_in_viewer(pdf: PathBuf, path_var: &str, why: String) -> PrintOutcome {
    // Windows has neither `lp` nor xdg-open/open: `cmd /C start`
    // hands the PDF to its registered viewer, whose print dialog
    // is the fallback (same honesty rule as the Unix route).
    #[cfg(windows)]
    {
        let spawned = crate::platform::hidden_command("cmd")
            .args(["/C", "start", ""])
            .arg(&pdf)
            .spawn();
        if spawned.is_ok() {
            return PrintOutcome::OpenedInViewer { pdf, why };
        }
    }
    for opener in ["xdg-open", "open"] {
        if let Some(program) = find_program_in(opener, path_var) {
            match crate::platform::hidden_command(&program).arg(&pdf).spawn() {
                Ok(_) => return PrintOutcome::OpenedInViewer { pdf, why },
                Err(_) => continue,
            }
        }
    }
    PrintOutcome::Failed(format!(
        "{why}, and no system viewer (xdg-open/open) was found either. \
         The print PDF is at {} — open it and print from there.",
        pdf.display()
    ))
}

// ---- dialog ----------------------------------------------------------------

/// One export action, shared by the dialog rows, the palette commands
/// and the editor/explorer menus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExportFormat {
    Print,
    Pdf,
    Html,
    Site,
    WebApp,
    Docx,
    Odt,
    Text,
    CopyHtml,
    CopyPlain,
}

impl ExportFormat {
    pub(crate) const ALL: [Self; 10] = [
        Self::Print,
        Self::Pdf,
        Self::Html,
        Self::Site,
        Self::WebApp,
        Self::Docx,
        Self::Odt,
        Self::Text,
        Self::CopyHtml,
        Self::CopyPlain,
    ];

    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Print => "Print note",
            Self::Pdf => "Export to PDF…",
            Self::Html => "Export to HTML (single file)",
            Self::Site => "Export vault as static site…",
            Self::WebApp => "Export vault as web app (single file)…",
            Self::Docx => "Export to DOCX (pandoc)",
            Self::Odt => "Export to ODT (pandoc)",
            Self::Text => "Export as plain text",
            Self::CopyHtml => "Copy as HTML",
            Self::CopyPlain => "Copy as plain text",
        }
    }

    pub(crate) fn description(self) -> &'static str {
        match self {
            Self::Print => {
                "Render the note to PDF and send it to the printer (lp), \
                 or open it in the system viewer to print from there"
            }
            Self::Pdf => "The full PDF dialog: page size, fonts, margins, theme",
            Self::Html => {
                "One self-contained .html file — images embedded, \
                 mermaid diagrams as inline SVG"
            }
            Self::Site => {
                "Every note as a linked HTML page, with navigation, \
                 an index and a search index"
            }
            Self::WebApp => {
                "One HTML file that is a working MindVault in the browser: \
                 search, edit, preview; edits persist in localStorage"
            }
            Self::Docx => "Word document, converted by the pandoc program",
            Self::Odt => "OpenDocument text, converted by the pandoc program",
            Self::Text => "Markup stripped, structure kept, as a .txt file",
            Self::CopyHtml => "Copy the note's HTML source to the clipboard",
            Self::CopyPlain => "Copy the note as plain text to the clipboard",
        }
    }
}

#[derive(Default)]
pub(crate) struct ExportDialogState {
    pub open: bool,
    pub status: Option<String>,
    pub error: Option<String>,
    /// Detection results refreshed each time the dialog opens, so the
    /// rows can say what will actually happen before the click.
    pub pandoc: Option<String>,
    pub printer: Option<PathBuf>,
}

impl ExportDialogState {
    pub(crate) fn refresh_detection(&mut self) {
        self.pandoc = find_program("pandoc")
            .and_then(|path| pandoc_version(&path).or_else(|| Some(path.display().to_string())));
        self.printer = find_program("lp");
    }
}

pub(crate) fn render(
    app: &NotesApp,
    theme: &Theme,
    _window: &mut Window,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let state = app.export_state();
    let settings = app.settings();

    let mut rows = stack::column().gap(px(theme::layout::space_4()));
    for format in ExportFormat::ALL {
        let unavailable =
            matches!(format, ExportFormat::Docx | ExportFormat::Odt) && state.pandoc.is_none();
        let note = match format {
            ExportFormat::Print => Some(match &state.printer {
                Some(lp) => format!("via {}", lp.display()),
                None => "no lp found — opens the PDF in your viewer".to_string(),
            }),
            ExportFormat::Docx | ExportFormat::Odt => Some(match &state.pandoc {
                Some(version) => version.clone(),
                None => "pandoc not found — click for install hint".to_string(),
            }),
            ExportFormat::Pdf
            | ExportFormat::Html
            | ExportFormat::Site
            | ExportFormat::WebApp
            | ExportFormat::Text
            | ExportFormat::CopyHtml
            | ExportFormat::CopyPlain => None,
        };
        let mut text_col = stack::column()
            .flex_1()
            .min_w_0()
            .gap(px(theme::layout::space_2()))
            .child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_SUBHEAD)
                    .text_color(if unavailable {
                        theme.text_faint
                    } else {
                        theme.text
                    })
                    .child(format.title()),
            )
            .child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(theme.text_muted)
                    .child(format.description()),
            );
        if let Some(note) = note {
            text_col = text_col.child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .text_color(theme.text_faint)
                    .child(note),
            );
        }
        rows = rows.child(
            stack::row()
                .id(SharedString::from(format!("export-row-{:?}", format)))
                .w_full()
                .items_center()
                .gap(px(theme::layout::space_12()))
                .px(px(theme::layout::space_14()))
                .py(px(theme::layout::space_10()))
                .rounded(px(theme::corner::radius(10.0)))
                .border_1()
                .border_color(theme.border_faint)
                .bg(theme.surface_raised)
                .cursor_pointer()
                .hover(|style| style.bg(theme.element_hover))
                .child(text_col)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.run_export(format, cx);
                })),
        );
    }

    let toggle = |label: &'static str,
                  description: &'static str,
                  on: bool,
                  id: &'static str,
                  listener: fn(&mut NotesApp, &mut Context<NotesApp>)| {
        stack::row()
            .w_full()
            .items_center()
            .gap(px(theme::layout::space_12()))
            .px(px(theme::layout::space_14()))
            .py(px(theme::layout::space_8()))
            .child(
                stack::column()
                    .flex_1()
                    .min_w_0()
                    .gap(px(theme::layout::space_2()))
                    .child(
                        gpui::div()
                            .text_size(crate::ui_tokens::TEXT_BODY)
                            .text_color(theme.text)
                            .child(label),
                    )
                    .child(
                        gpui::div()
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .text_color(theme.text_muted)
                            .child(description),
                    ),
            )
            .child(
                gpui::div()
                    .id(id)
                    .px(px(theme::layout::space_10()))
                    .py(px(theme::layout::space_4()))
                    .rounded(px(theme::corner::radius(999.0)))
                    .border_1()
                    .border_color(theme.border)
                    .bg(if on {
                        theme.element_hover
                    } else {
                        theme.surface_raised
                    })
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(theme.text)
                    .cursor_pointer()
                    .child(if on { "On" } else { "Off" })
                    .on_click(cx.listener(move |this, _, _, cx| listener(this, cx))),
            )
    };

    let mut body = stack::column()
        .p(px(theme::layout::space_24()))
        .gap(px(theme::layout::space_14()))
        .child(rows)
        .child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_faint)
                .child("OPTIONS — SAVED IMMEDIATELY (SETTINGS → GENERAL → EXPORT)"),
        )
        .child(toggle(
            "Embed images",
            "Inline local images as data URIs so exported HTML is self-contained. \
             Off: site export copies image files; single-file HTML keeps relative paths.",
            settings.export_embed_images,
            "export-embed-images",
            NotesApp::toggle_export_embed_images,
        ))
        .child(toggle(
            "Include note title",
            "Add the note title as a heading when the note does not start with one.",
            settings.export_include_title,
            "export-include-title",
            NotesApp::toggle_export_include_title,
        ))
        .child(toggle(
            "Open exported site",
            "Open the site index in the default browser after a site export.",
            settings.export_open_site,
            "export-open-site",
            NotesApp::toggle_export_open_site,
        ));
    if let Some(status) = &state.status {
        body = body.child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(status.clone()),
        );
    }
    if let Some(error) = &state.error {
        body = body.child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text)
                .child(error.clone()),
        );
    }

    let close = modal::close_button(theme, app.painter(), "export-close", "Close (Esc)")
        .on_click(cx.listener(|this, _, _, cx| this.close_export_dialog(cx)));
    let card = modal::card(theme)
        .w(px(theme::layout::WIDTH_640))
        // Compact windows: never wider/taller than the window.
        .max_w_full()
        .max_h_full()
        .child(modal::topbar(theme, "Print & export", close))
        .child(
            scroll::pane("export-dialog-content", scroll::Axes::Vertical)
                .flex_1()
                .min_h_0()
                .child(body),
        );

    modal::backdrop(theme, "export-backdrop")
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|this, _, _, cx| this.close_export_dialog(cx)),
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

// ---- tests -----------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mindvault-export-test-{}-{}",
            std::process::id(),
            tag
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[test]
    fn base64_matches_rfc4648_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64_encode(&[0xff, 0x00, 0xfe]), "/wD+");
    }

    #[test]
    fn html_fixture_renders_structure_and_escapes() {
        let md = "---\ntitle: Hidden\n---\n# Hello World & Friends\n\nSome **bold** and `code & <x>`.\n\n\
                  - [x] done\n- [ ] todo\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n\
                  ```rust\nfn main() { println!(\"<hi>\"); }\n```\n";
        let html = note_to_html_document("My Note", md, &HtmlOptions::default(), None);
        assert!(html.starts_with("<!DOCTYPE html>"));
        assert!(html.contains("<title>My Note</title>"));
        assert!(
            html.contains("<h1 id=\"hello-world-friends\">Hello World &amp; Friends</h1>"),
            "{html}"
        );
        assert!(!html.contains("Hidden"), "frontmatter leaked: {html}");
        assert!(html.contains("<strong>bold</strong>"));
        assert!(html.contains("<code>code &amp; &lt;x&gt;</code>"));
        assert!(html.contains("type=\"checkbox\" disabled checked"));
        assert!(html.contains("<th>A</th>") && html.contains("<td>2</td>"));
        assert!(html.contains("language-rust"));
        assert!(html.contains("&lt;hi&gt;"));
        // The note starts with its own heading: no duplicate title h1.
        assert_eq!(html.matches("<h1").count(), 1);
    }

    #[test]
    fn html_title_heading_added_only_when_missing() {
        let opts = HtmlOptions::default();
        let html = markdown_to_html_body("Titled", "body text\n", &opts, None, None);
        assert!(html.contains("<h1>Titled</h1>"), "{html}");
        let opts = HtmlOptions {
            include_title: false,
            ..HtmlOptions::default()
        };
        let html = markdown_to_html_body("Titled", "body text\n", &opts, None, None);
        assert!(!html.contains("<h1>"), "{html}");
    }

    #[test]
    fn wikilinks_resolve_or_degrade_to_text() {
        let resolver = |target: &str, fragment: Option<&str>| -> Option<String> {
            match target {
                "Other Note" => Some(match fragment {
                    Some(fragment) => format!("other.html#{}", slugify(fragment)),
                    None => "other.html".to_string(),
                }),
                _ => None,
            }
        };
        let md = "See [[Other Note|the other]] and [[Other Note#Deep Dive]] and [[Missing]] \
                  and `[[Other Note]]` in code.\n\n```\n[[Other Note]]\n```\n";
        let html = markdown_to_html_body("T", md, &HtmlOptions::default(), Some(&resolver), None);
        assert!(
            html.contains("<a href=\"other.html\">the other</a>"),
            "{html}"
        );
        assert!(
            html.contains("<a href=\"other.html#deep-dive\">Other Note</a>"),
            "{html}"
        );
        assert!(html.contains("and Missing and"), "{html}");
        assert!(!html.contains("Missing.html"), "{html}");
        // Code spans and fences keep the literal syntax.
        assert!(html.contains("<code>[[Other Note]]</code>"), "{html}");
        assert!(html.contains("[[Other Note]]\n</code>"), "{html}");
    }

    #[test]
    fn html_embeds_local_images_as_data_uris() {
        let dir = temp_dir("embed");
        // 1x1 transparent PNG.
        let png: &[u8] = &[
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ];
        std::fs::write(dir.join("pic.png"), png).expect("write png");
        let opts = HtmlOptions {
            base_dir: Some(dir.clone()),
            ..HtmlOptions::default()
        };
        let html =
            markdown_to_html_body("T", "![[pic.png]]\n\n![alt](pic.png)\n", &opts, None, None);
        assert!(html.contains("src=\"data:image/png;base64,iVBOR"), "{html}");
        assert_eq!(html.matches("data:image/png;base64,").count(), 2);
        // Embedding off keeps the relative path.
        let opts = HtmlOptions {
            embed_images: false,
            base_dir: Some(dir.clone()),
            ..HtmlOptions::default()
        };
        let html = markdown_to_html_body("T", "![alt](pic.png)\n", &opts, None, None);
        assert!(html.contains("src=\"pic.png\""), "{html}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mermaid_fence_becomes_inline_svg() {
        let md = "# T\n\n```mermaid\nflowchart TD\n  A[Alpha] --> B[Beta]\n```\n";
        let html = markdown_to_html_body("T", md, &HtmlOptions::default(), None, None);
        assert!(html.contains("<figure class=\"mermaid\">"), "{html}");
        assert!(html.contains("<svg"), "{html}");
        assert!(!html.contains("flowchart TD"), "{html}");
    }

    #[test]
    fn svg_fence_and_inline_svg_are_sanitised_inline() {
        let md = "```svg\n<svg onload=\"x()\"><script>alert(1)</script><rect width=\"9\"/></svg>\n```\n\n<svg><circle r=\"3\" onclick=\"y()\"/></svg>\n";
        let html = markdown_to_html_body("T", md, &HtmlOptions::default(), None, None);
        assert!(html.contains("<figure class=\"svg\">"), "{html}");
        assert!(html.contains("<rect"), "{html}");
        assert!(html.contains("<circle"), "{html}");
        assert!(!html.contains("script"), "{html}");
        assert!(!html.contains("onload"), "{html}");
        assert!(!html.contains("onclick"), "{html}");
    }

    #[test]
    fn plain_text_strips_markup_keeps_structure() {
        let md = "# Title\n\nHello **world**, see [[Other|the other]] and \
                  [site](https://example.com).\n\n- one\n- [x] done\n\n\
                  | A | B |\n|---|---|\n| 1 | 2 |\n";
        let text = markdown_to_plain_text("Title", md, true);
        assert!(text.starts_with("Title\n"), "{text}");
        assert!(
            text.contains("Hello world, see the other and site (https://example.com)."),
            "{text}"
        );
        assert!(text.contains("- one\n"), "{text}");
        assert!(text.contains("- [x] done\n"), "{text}");
        assert!(text.contains("A | B\n"), "{text}");
        assert!(text.contains("1 | 2\n"), "{text}");
        assert!(!text.contains("**"), "{text}");
    }

    #[test]
    fn relative_href_walks_up_and_down() {
        assert_eq!(relative_href("index.html", "a/b.html"), "a/b.html");
        assert_eq!(relative_href("a/b.html", "index.html"), "../index.html");
        assert_eq!(relative_href("a/b/c.html", "a/d.html"), "../d.html");
        assert_eq!(relative_href("a/b.html", "a/c.html"), "c.html");
        assert_eq!(relative_href("a/b/c.html", "x/y.html"), "../../x/y.html");
    }

    #[test]
    fn site_export_writes_pages_nav_index_and_search() {
        let dir = temp_dir("site");
        let out = dir.join("site");
        let notes = vec![
            SiteNote {
                rel_path: "Home.md".to_string(),
                title: "Home".to_string(),
                source: "# Home\n\nGo to [[Projects/Plan]] and [[Missing]].\n".to_string(),
            },
            SiteNote {
                rel_path: "Projects/Plan.md".to_string(),
                title: "Plan".to_string(),
                source: "# Plan\n\nBack [[Home#Home]]. Also [sibling](Other.md).\n".to_string(),
            },
            SiteNote {
                rel_path: "Projects/Other.md".to_string(),
                title: "Other".to_string(),
                source: "plain body\n".to_string(),
            },
        ];
        let opts = HtmlOptions {
            vault_root: Some(dir.clone()),
            ..HtmlOptions::default()
        };
        let report = export_site(&notes, "My Vault", &out, &opts).expect("site export");
        assert_eq!(report.pages, 3);
        assert_eq!(report.unresolved_links, 1);

        let home = std::fs::read_to_string(out.join("Home.html")).expect("home page");
        assert!(home.contains("href=\"Projects/Plan.html\""), "{home}");
        assert!(home.contains("and Missing."), "{home}");
        assert!(home.contains("site-nav"), "{home}");
        assert!(home.contains("href=\"index.html\""), "{home}");

        let plan = std::fs::read_to_string(out.join("Projects/Plan.html")).expect("plan page");
        assert!(plan.contains("href=\"../Home.html#home\""), "{plan}");
        // Relative .md markdown links become .html too.
        assert!(plan.contains("href=\"Other.html\""), "{plan}");
        assert!(plan.contains("href=\"../index.html\""), "{plan}");
        assert!(plan.contains("aria-current=\"page\""), "{plan}");

        let index = std::fs::read_to_string(out.join("index.html")).expect("index");
        assert!(index.contains("My Vault"), "{index}");
        assert!(index.contains("id=\"site-search\""), "{index}");
        assert!(index.contains("href=\"Projects/Plan.html\""), "{index}");

        let search = std::fs::read_to_string(out.join("search-index.json")).expect("search");
        let parsed: serde_json::Value = serde_json::from_str(&search).expect("json");
        let entries = parsed.as_array().expect("array");
        assert_eq!(entries.len(), 3);
        let plan_entry = entries
            .iter()
            .find(|entry| entry["path"] == "Projects/Plan.html")
            .expect("plan entry");
        assert_eq!(plan_entry["title"], "Plan");
        assert_eq!(plan_entry["headings"][0], "Plan");
        assert!(
            plan_entry["text"]
                .as_str()
                .unwrap_or_default()
                .contains("Back Home")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn publish_site_has_backlinks_graph_search_js_and_themes() {
        let dir = temp_dir("publish");
        let out = dir.join("site");
        let notes = vec![
            SiteNote {
                rel_path: "Home.md".to_string(),
                title: "Home".to_string(),
                source: "# Home\n\nSee [[Plan]].\n".to_string(),
            },
            SiteNote {
                rel_path: "Projects/Plan.md".to_string(),
                title: "Plan".to_string(),
                source: "# Plan\n\nBack to [[Home]].\n".to_string(),
            },
        ];
        let site = SiteOptions {
            theme: SiteTheme::Dark,
            ..SiteOptions::default()
        };
        let report =
            export_site_with_options(&notes, "Vault", &out, &HtmlOptions::default(), &site)
                .expect("publish");
        assert_eq!(report.edges, 2);
        let plan = std::fs::read_to_string(out.join("Projects/Plan.html")).expect("plan");
        assert!(plan.contains("data-theme=\"dark\""), "{plan}");
        assert!(plan.contains("class=\"backlinks\""), "{plan}");
        assert!(plan.contains("href=\"../Home.html\">Home</a>"), "{plan}");
        assert!(plan.contains("href=\"../style.css\""), "{plan}");
        assert!(plan.contains("src=\"../search.js\""), "{plan}");
        assert!(plan.contains("id=\"theme-toggle\""), "{plan}");
        for name in [
            "style.css",
            "search.js",
            "theme.js",
            "graph.html",
            "graph.json",
            "404.html",
            "sitemap.xml",
        ] {
            assert!(out.join(name).is_file(), "missing {name}");
        }
        let graph = std::fs::read_to_string(out.join("graph.html")).expect("graph");
        assert!(graph.contains("<svg class=\"graph\""), "{graph}");
        assert!(graph.contains("Projects/Plan.html"), "{graph}");
        let css = std::fs::read_to_string(out.join("style.css")).expect("css");
        assert!(css.contains("[data-theme=\"dark\"]") && css.contains("prefers-color-scheme"));
        let js = std::fs::read_to_string(out.join("search.js")).expect("js");
        assert!(js.contains("search-index.json") && js.contains("mindvault-theme"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn site_export_copies_images_when_not_embedding() {
        let dir = temp_dir("site-assets");
        std::fs::create_dir_all(dir.join("assets")).expect("assets");
        std::fs::write(dir.join("assets/pic.png"), b"not-really-a-png").expect("pic");
        let notes = vec![SiteNote {
            rel_path: "Note.md".to_string(),
            title: "Note".to_string(),
            source: "![[assets/pic.png]]\n".to_string(),
        }];
        let opts = HtmlOptions {
            embed_images: false,
            vault_root: Some(dir.clone()),
            ..HtmlOptions::default()
        };
        let out = dir.join("site");
        let report = export_site(&notes, "V", &out, &opts).expect("site");
        assert_eq!(report.assets_copied, 1);
        assert!(out.join("assets/pic.png").is_file());
        let page = std::fs::read_to_string(out.join("Note.html")).expect("page");
        assert!(page.contains("src=\"assets/pic.png\""), "{page}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn program_detection_finds_executables_only() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = temp_dir("programs");
        let fake = dir.join("pandoc");
        std::fs::write(&fake, "#!/bin/sh\necho 'pandoc 3.0'\n").expect("fake pandoc");
        // Not executable yet: detection must not claim it.
        assert!(find_program_in("pandoc", &dir.to_string_lossy()).is_none());
        let mut perms = std::fs::metadata(&fake).expect("meta").permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&fake, perms).expect("chmod");
        assert_eq!(
            find_program_in("pandoc", &dir.to_string_lossy()),
            Some(fake.clone())
        );
        assert_eq!(pandoc_version(&fake).as_deref(), Some("pandoc 3.0"));
        assert!(find_program_in("definitely-not-a-program", &dir.to_string_lossy()).is_none());
        assert!(pandoc_missing_notice().contains("install"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn print_without_lp_or_viewer_fails_honestly_with_path() {
        let dir = temp_dir("print-none");
        let outcome = print_pdf_bytes("My Note", b"%PDF-fake", &dir.to_string_lossy());
        match outcome {
            PrintOutcome::Failed(message) => {
                assert!(message.contains("no `lp`"), "{message}");
                assert!(message.contains("mindvault-print-My Note.pdf"), "{message}");
            }
            other @ (PrintOutcome::Queued { .. } | PrintOutcome::OpenedInViewer { .. }) => {
                panic!("expected honest failure, got {other:?}")
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn print_queues_via_lp_when_present() {
        // Hermetic: the `lp` runner is injected, so nothing is
        // executed — a fake script in a temp dir cannot run on
        // a `noexec` temp mount (the laptop failure this
        // replaces), and a real `lp` on the host is never
        // reached because `path_var` names only the temp dir.
        use std::os::unix::fs::PermissionsExt as _;
        let dir = temp_dir("print-lp");
        let lp = dir.join("lp");
        std::fs::write(&lp, "not executed").expect("fake lp");
        let mut perms = std::fs::metadata(&lp).expect("meta").permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&lp, perms).expect("chmod");
        let seen = std::cell::RefCell::new(None);
        let outcome = print_pdf_bytes_with(
            "Queued Note",
            b"%PDF-fake",
            &dir.to_string_lossy(),
            &|program, title, pdf| {
                *seen.borrow_mut() =
                    Some((program.to_path_buf(), title.to_string(), pdf.to_path_buf()));
                Ok(LpRun {
                    success: true,
                    stdout: "request id is fake-1\n".to_string(),
                    stderr: String::new(),
                })
            },
        );
        match outcome {
            PrintOutcome::Queued { program, detail } => {
                assert_eq!(program, lp);
                assert!(detail.contains("request id is fake-1"), "{detail}");
            }
            other @ (PrintOutcome::OpenedInViewer { .. } | PrintOutcome::Failed(_)) => {
                panic!("expected queued, got {other:?}")
            }
        }
        let (program, title, pdf) = seen.into_inner().expect("lp runner called");
        assert_eq!(program, lp);
        assert_eq!(title, "Queued Note");
        assert!(pdf.ends_with("mindvault-print-Queued Note.pdf"), "{pdf:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
