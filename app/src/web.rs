//! Web viewer (reader mode) + link preview cards — the pure half.
//!
//! Bezel's browser crate is Linux-disabled upstream and not vendored
//! (see `context/bezel-sync-notes.md`), so there is no embedded real
//! browser to host. Instead this module fetches a page, extracts the
//! readable article, and hands the pane in `app/web_pane.rs` blocks to
//! paint as a markdown-ish page; the same fetch supplies the Open
//! Graph metadata bezel-markdown's bookmark/hover cards paint through
//! `Links::preview`. The decision and its gaps are recorded in
//! `context/web-viewer-decision.md`.
//!
//! Fetching shells out to the system `curl`: `Cargo.lock` carries no
//! HTTP client, and adding one is a dependency decision, not a worker
//! one — the same pattern as `git.rs` shelling out to `git`. Nothing
//! fetched is ever executed; extraction is the hand-rolled HTML walk
//! below (no JS, script/style/nav subtrees dropped whole).
//!
//! Cache: `<vault>/.mindvault/cache/web/<fnv1a64(url)>.json`, one file
//! per URL holding preview metadata and, once read, the article.
//! Cards and the reader paint from cache before any network
//! (offline-first); previews go stale after [`PREVIEW_STALE_SECS`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// A fetched page body larger than this is refused (curl `--max-filesize`
/// plus a post-check, since a lying Content-Length must not matter).
pub(crate) const MAX_PAGE_BYTES: usize = 5 * 1024 * 1024;
/// Preview metadata older than this is refetched when next painted.
pub(crate) const PREVIEW_STALE_SECS: u64 = 7 * 24 * 60 * 60;
/// Concurrent preview fetches; cards queue behind this, they do not
/// stampede a host because a note links it twenty times.
pub(crate) const MAX_PREVIEW_FETCHES: usize = 4;
/// Cache files read at vault load (offline-first card paint). Far
/// above a real vault's distinct linked hosts.
const MAX_CACHE_PRELOAD: usize = 512;
/// Article blocks kept from one page; beyond this the page is a feed,
/// not an article, and the clip would be noise.
const MAX_BLOCKS: usize = 2_000;

// ---- URLs ---------------------------------------------------------------

/// Whether `url` is an http(s) URL we are willing to fetch or open.
/// Everything else (`file:`, `javascript:`, bare words) is refused at
/// every entry point, so a hostile note cannot make the reader fetch
/// local files or hand curl a flag.
pub(crate) fn is_web_url(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    let host = host_of(url);
    !host.is_empty()
        && !rest.starts_with(['/', '?', '#'])
        && !url.chars().any(|c| c.is_control() || c == ' ')
}

/// The host of a URL (no port, no `www.`), or the empty string.
pub(crate) fn host_of(url: &str) -> &str {
    let after = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = after.split(['/', '?', '#']).next().unwrap_or(after);
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    let host = authority.split(':').next().unwrap_or(authority);
    host.strip_prefix("www.").unwrap_or(host)
}

/// What the address field accepts: a full http(s) URL, or a bare host
/// (`example.com/post`) which gains `https://`. A search phrase is
/// refused honestly rather than guessed into a search engine URL.
pub(crate) fn normalize_url(input: &str) -> Option<String> {
    let input = input.trim();
    if input.is_empty() || input.chars().any(|c| c.is_control() || c == ' ') {
        return None;
    }
    if is_web_url(input) {
        return Some(input.to_string());
    }
    if input.contains("://") {
        return None;
    }
    let host = host_of(input);
    let plausible = host == "localhost"
        || (host.contains('.')
            && host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.')));
    plausible.then(|| format!("https://{input}"))
}

/// Resolve a possibly-relative `href`/`src` against the page URL.
/// Handles absolute, protocol-relative, root-relative and
/// path-relative (with `.`/`..`) references; fragments and non-web
/// schemes resolve to `None` (the reader does not navigate to them).
pub(crate) fn resolve_url(base: &str, href: &str) -> Option<String> {
    let href = href.trim();
    if href.is_empty() || href.starts_with('#') {
        return None;
    }
    if is_web_url(href) {
        return Some(href.to_string());
    }
    if href.contains("://") || href.starts_with("mailto:") || href.starts_with("tel:") {
        return None;
    }
    let (scheme, rest) = base.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    if let Some(stripped) = href.strip_prefix("//") {
        let url = format!("{scheme}://{stripped}");
        return is_web_url(&url).then_some(url);
    }
    if href.starts_with('/') {
        return Some(format!("{scheme}://{authority}{href}"));
    }
    // Path-relative: keep the base path's directory, then fold ./..
    let base_path = rest[authority.len()..]
        .split(['?', '#'])
        .next()
        .unwrap_or("");
    let dir = match base_path.rfind('/') {
        Some(at) => &base_path[..=at],
        None => "/",
    };
    let (href_path, suffix) = match href.find(['?', '#']) {
        Some(at) => (&href[..at], &href[at..]),
        None => (href, ""),
    };
    let mut segments: Vec<&str> = Vec::new();
    for segment in dir.split('/').chain(href_path.split('/')) {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    Some(format!(
        "{scheme}://{authority}/{}{suffix}",
        segments.join("/")
    ))
}

// ---- fetched / extracted shapes -----------------------------------------

/// One inline run of article text. Links keep their absolute URL so
/// the pane can navigate the reader (plain click) or hand off to the
/// system browser (Ctrl/Cmd+click), and the clip can spell them.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Span {
    Text { text: String },
    Link { text: String, url: String },
    Strong { text: String },
    Em { text: String },
    Code { text: String },
}

impl Span {
    pub(crate) fn text(&self) -> &str {
        match self {
            Self::Text { text }
            | Self::Link { text, .. }
            | Self::Strong { text }
            | Self::Em { text }
            | Self::Code { text } => text,
        }
    }

    fn markdown(&self) -> String {
        match self {
            Self::Text { text } => text.clone(),
            Self::Link { text, url } => format!("[{text}]({url})"),
            Self::Strong { text } => format!("**{text}**"),
            Self::Em { text } => format!("*{text}*"),
            Self::Code { text } => format!("`{text}`"),
        }
    }
}

/// One block of an extracted article.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Block {
    Heading { level: u8, spans: Vec<Span> },
    Paragraph { spans: Vec<Span> },
    Quote { spans: Vec<Span> },
    ListItem { ordered: bool, spans: Vec<Span> },
    Code { text: String },
    Image { src: String, alt: String },
    Rule,
}

impl Block {
    fn markdown(&self) -> String {
        let inline = |spans: &[Span]| {
            spans
                .iter()
                .map(Span::markdown)
                .collect::<Vec<_>>()
                .join("")
        };
        match self {
            Self::Heading { level, spans } => {
                format!("{} {}", "#".repeat(usize::from(*level)), inline(spans))
            }
            Self::Paragraph { spans } => inline(spans),
            Self::Quote { spans } => format!("> {}", inline(spans)),
            Self::ListItem { ordered, spans } => {
                format!("{} {}", if *ordered { "1." } else { "-" }, inline(spans))
            }
            Self::Code { text } => format!("```\n{text}\n```"),
            Self::Image { src, alt } => format!("![{alt}]({src})"),
            Self::Rule => "---".to_string(),
        }
    }
}

/// What a link card paints (bezel-markdown's `Preview`, host side).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct LinkPreview {
    pub(crate) title: Option<String>,
    pub(crate) description: Option<String>,
    pub(crate) image: Option<String>,
    pub(crate) icon: Option<String>,
    pub(crate) site_name: Option<String>,
}

/// An extracted article: metadata plus readable blocks.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Article {
    pub(crate) title: String,
    pub(crate) byline: Option<String>,
    pub(crate) site_name: Option<String>,
    pub(crate) description: Option<String>,
    pub(crate) image: Option<String>,
    pub(crate) icon: Option<String>,
    pub(crate) blocks: Vec<Block>,
}

impl Article {
    pub(crate) fn preview(&self) -> LinkPreview {
        LinkPreview {
            title: (!self.title.is_empty()).then(|| self.title.clone()),
            description: self.description.clone(),
            image: self.image.clone(),
            icon: self.icon.clone(),
            site_name: self.site_name.clone(),
        }
    }

    /// The clip note's full contents: frontmatter naming the source
    /// (so a poor extraction loses nothing) plus the markdown body.
    pub(crate) fn clip_markdown(&self, url: &str, clipped: &str) -> String {
        let yaml = |value: &str| value.replace('"', "'");
        let mut out = String::from("---\n");
        out.push_str(&format!("title: \"{}\"\n", yaml(&self.title)));
        out.push_str(&format!("source: \"{url}\"\n"));
        if let Some(byline) = &self.byline {
            out.push_str(&format!("author: \"{}\"\n", yaml(byline)));
        }
        if let Some(site) = &self.site_name {
            out.push_str(&format!("site: \"{}\"\n", yaml(site)));
        }
        out.push_str(&format!("clipped: {clipped}\n"));
        out.push_str("tags: [clipping]\n---\n\n");
        out.push_str(&format!("# {}\n\n", self.title));
        if let Some(byline) = &self.byline {
            out.push_str(&format!("*By {byline}*\n\n"));
        }
        out.push_str(&format!("> Clipped from <{url}>\n\n"));
        for block in &self.blocks {
            out.push_str(&block.markdown());
            out.push_str("\n\n");
        }
        out
    }
}

/// One cache file: preview metadata always, the article once read.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct CacheEntry {
    pub(crate) url: String,
    pub(crate) final_url: String,
    pub(crate) fetched_at: u64,
    pub(crate) preview: LinkPreview,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) article: Option<Article>,
}

pub(crate) fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// `<vault>/.mindvault/cache/web` — inside the vault's own state dir,
/// so it travels with the vault and never pollutes the note tree.
pub(crate) fn cache_dir(vault: &Path) -> PathBuf {
    vault.join(".mindvault").join("cache").join("web")
}

fn cache_file(dir: &Path, url: &str) -> PathBuf {
    // FNV-1a 64: a filename, not a security hash. The entry stores
    // its URL and is checked on load, so a collision degrades to a
    // cache miss, never to the wrong page.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in url.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    dir.join(format!("{hash:016x}.json"))
}

pub(crate) fn cache_load(dir: &Path, url: &str) -> Option<CacheEntry> {
    let text = std::fs::read_to_string(cache_file(dir, url)).ok()?;
    let entry: CacheEntry = serde_json::from_str(&text).ok()?;
    (entry.url == url).then_some(entry)
}

pub(crate) fn cache_store(dir: &Path, entry: &CacheEntry) {
    if let Err(error) = std::fs::create_dir_all(dir) {
        crate::diagnostics::warn(
            &format!("creating link-preview cache folder {}", dir.display()),
            &error,
        );
        return;
    }
    let text = match serde_json::to_string(entry) {
        Ok(text) => text,
        Err(error) => {
            crate::diagnostics::warn("serialising link-preview cache entry", &error);
            return;
        }
    };
    // Write-then-rename so a crash mid-write leaves the old entry,
    // not a torn file the next load would have to guess at.
    let file = cache_file(dir, &entry.url);
    let tmp = file.with_extension("json.tmp");
    match std::fs::write(&tmp, text) {
        Ok(()) => crate::diagnostics::warn_on_err(
            &format!("storing link-preview cache {}", file.display()),
            std::fs::rename(&tmp, &file),
        ),
        Err(error) => crate::diagnostics::warn(
            &format!("writing link-preview cache {}", tmp.display()),
            &error,
        ),
    }
}

/// Every cached preview, for offline-first card paint at vault load.
pub(crate) fn cache_preload(dir: &Path) -> HashMap<String, CacheEntry> {
    let mut entries = HashMap::new();
    let Ok(read) = std::fs::read_dir(dir) else {
        return entries;
    };
    for item in read.flatten().take(MAX_CACHE_PRELOAD) {
        let path = item.path();
        if path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        if let Some(entry) = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<CacheEntry>(&text).ok())
        {
            entries.insert(entry.url.clone(), entry);
        }
    }
    entries
}

// ---- fetching (curl subprocess) ------------------------------------------

/// A fetched page: where redirects landed, and the HTML.
pub(crate) struct Fetched {
    pub(crate) final_url: String,
    pub(crate) html: String,
}

/// Fetch `url` with the system curl. Blocking — call on a background
/// executor. The error names what actually happened (no curl, HTTP
/// status, non-HTML, timeout) so the pane can say it plainly.
pub(crate) fn fetch(url: &str) -> Result<Fetched, String> {
    if !is_web_url(url) {
        return Err(format!("Not a web URL: {url}"));
    }
    // Body on stdout; the trailer after the last newline triple is
    // final-url / status / content-type. `--max-filesize` bounds a
    // hostile body; `--proto` pins redirects to http(s) so a page
    // cannot bounce the reader into file://.
    let output = crate::platform::hidden_command("curl")
        .args([
            "-q",
            "-sSL",
            "--compressed",
            "--max-time",
            "20",
            "--connect-timeout",
            "8",
            "--max-redirs",
            "10",
            "--max-filesize",
            "5242880",
            "--proto",
            "=http,https",
            "--proto-redir",
            "=http,https",
            "-A",
            "MindVault/0.1 (reader; +https://example.invalid/mindvault)",
            "-H",
            "Accept: text/html,application/xhtml+xml",
            "-w",
            "\n%{url_effective}\n%{http_code}\n%{content_type}",
            "--",
            url,
        ])
        .output()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                "curl is not installed; the web viewer fetches with the system curl \
                 (see context/web-viewer-decision.md)"
                    .to_string()
            } else {
                format!("Could not run curl: {error}")
            }
        })?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut lines = stdout.rsplitn(4, '\n');
    let content_type = lines.next().unwrap_or_default().trim().to_string();
    let status = lines.next().unwrap_or_default().trim().to_string();
    let final_url = lines.next().unwrap_or_default().trim().to_string();
    let body = lines.next().unwrap_or_default();
    if !output.status.success() && body.is_empty() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim().lines().last().unwrap_or("network error");
        return Err(format!("Fetch failed: {detail}"));
    }
    if let Ok(code) = status.parse::<u32>()
        && !(200..300).contains(&code)
    {
        return Err(format!("HTTP {code} from {}", host_of(url)));
    }
    if !content_type.is_empty()
        && !content_type.contains("text/html")
        && !content_type.contains("application/xhtml")
        && !content_type.contains("text/plain")
    {
        return Err(format!(
            "Not a web page ({content_type}); open it in your browser instead"
        ));
    }
    if body.len() > MAX_PAGE_BYTES {
        return Err("Page is too large to extract (over 5 MB)".to_string());
    }
    Ok(Fetched {
        final_url: if is_web_url(&final_url) {
            final_url
        } else {
            url.to_string()
        },
        html: body.to_string(),
    })
}

// ---- HTML extraction ------------------------------------------------------
//
// A small tolerant DOM walk, not a browser: enough structure to find
// the article and its metadata, nothing that executes. Malformed
// markup degrades to less text, never to a panic.

#[derive(Debug)]
enum Node {
    Element {
        tag: String,
        attrs: Vec<(String, String)>,
        children: Vec<Node>,
    },
    Text(String),
}

impl Node {
    fn attr(&self, name: &str) -> Option<&str> {
        match self {
            Self::Element { attrs, .. } => attrs
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.as_str()),
            Self::Text(_) => None,
        }
    }

    fn tag(&self) -> Option<&str> {
        match self {
            Self::Element { tag, .. } => Some(tag),
            Self::Text(_) => None,
        }
    }

    fn children(&self) -> &[Node] {
        match self {
            Self::Element { children, .. } => children,
            Self::Text(_) => &[],
        }
    }

    /// All descendant text, whitespace-collapsed.
    fn text(&self) -> String {
        let mut out = String::new();
        self.collect_text(&mut out);
        collapse_ws(&out)
    }

    fn collect_text(&self, out: &mut String) {
        match self {
            Self::Text(text) => {
                out.push_str(text);
                out.push(' ');
            }
            Self::Element { children, .. } => {
                for child in children {
                    child.collect_text(out);
                }
            }
        }
    }

    fn find_all<'a>(&'a self, tag: &str, found: &mut Vec<&'a Node>) {
        if self.tag() == Some(tag) {
            found.push(self);
        }
        for child in self.children() {
            child.find_all(tag, found);
        }
    }
}

const VOID_TAGS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];
/// Subtrees that are never article text.
const SKIP_TAGS: &[&str] = &[
    "script", "style", "noscript", "template", "svg", "iframe", "form", "button", "nav", "header",
    "footer", "aside", "select", "textarea", "input", "video", "audio", "canvas", "map", "object",
    "head",
];
/// class/id fragments that mark boilerplate on generic containers.
const BOILERPLATE_HINTS: &[&str] = &[
    "sidebar",
    "cookie",
    "popup",
    "newsletter",
    "share",
    "social",
    "related",
    "comment",
    "breadcrumb",
    "pagination",
    "advert",
    "promo",
    "banner",
    "menu",
    "toolbar",
    "footer",
    "header",
    "nav-",
    "-nav",
    "signup",
    "subscribe",
    "paywall",
];

fn parse_html(html: &str) -> Node {
    let bytes = html.as_bytes();
    let mut stack: Vec<Node> = vec![Node::Element {
        tag: "#root".to_string(),
        attrs: Vec::new(),
        children: Vec::new(),
    }];
    let mut i = 0;
    let push_text = |stack: &mut Vec<Node>, raw: &str| {
        let text = decode_entities(raw);
        if !text.trim().is_empty()
            && let Some(Node::Element { children, .. }) = stack.last_mut()
        {
            children.push(Node::Text(text));
        }
    };
    while i < bytes.len() {
        if bytes[i] != b'<' {
            let end = html[i..].find('<').map_or(bytes.len(), |at| i + at);
            push_text(&mut stack, &html[i..end]);
            i = end;
            continue;
        }
        // Comments, doctype, processing instructions.
        if html[i..].starts_with("<!--") {
            i = html[i..].find("-->").map_or(bytes.len(), |at| i + at + 3);
            continue;
        }
        let Some(close) = html[i..].find('>') else {
            break;
        };
        let inside = &html[i + 1..i + close];
        i += close + 1;
        let inside = inside.trim();
        if inside.starts_with('!') || inside.starts_with('?') {
            continue;
        }
        if let Some(name) = inside.strip_prefix('/') {
            let name = name.trim().to_ascii_lowercase();
            // Pop to the matching open tag; unmatched closes are noise.
            if let Some(at) = stack.iter().rposition(|node| node.tag() == Some(&name))
                && at > 0
            {
                while stack.len() > at {
                    if let Some(done) = stack.pop()
                        && let Some(Node::Element { children, .. }) = stack.last_mut()
                    {
                        children.push(done);
                    }
                }
            }
            continue;
        }
        let self_closing = inside.ends_with('/');
        let inside = inside.trim_end_matches('/');
        let (name, attr_text) = match inside.find(char::is_whitespace) {
            Some(at) => (&inside[..at], &inside[at..]),
            None => (inside, ""),
        };
        let tag = name.to_ascii_lowercase();
        if tag.is_empty() || !tag.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            continue;
        }
        // Raw-text elements: their content is code, never article text.
        if matches!(tag.as_str(), "script" | "style") && !self_closing {
            let closer = format!("</{tag}");
            i = html[i..]
                .to_ascii_lowercase()
                .find(&closer)
                .map_or(bytes.len(), |at| i + at);
            continue;
        }
        let node = Node::Element {
            tag: tag.clone(),
            attrs: parse_attrs(attr_text),
            children: Vec::new(),
        };
        if self_closing || VOID_TAGS.contains(&tag.as_str()) {
            if let Some(Node::Element { children, .. }) = stack.last_mut() {
                children.push(node);
            }
        } else {
            // Implied closes for the common sloppy cases.
            if matches!(tag.as_str(), "p" | "li" | "tr")
                && stack.last().is_some_and(|top| top.tag() == Some(&tag))
                && let Some(done) = stack.pop()
                && let Some(Node::Element { children, .. }) = stack.last_mut()
            {
                children.push(done);
            }
            stack.push(node);
        }
    }
    while stack.len() > 1 {
        if let Some(done) = stack.pop()
            && let Some(Node::Element { children, .. }) = stack.last_mut()
        {
            children.push(done);
        }
    }
    stack.pop().unwrap_or(Node::Text(String::new()))
}

fn parse_attrs(text: &str) -> Vec<(String, String)> {
    let mut attrs = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        let Some(eq) = rest.find('=') else {
            break;
        };
        let name = rest[..eq].trim().to_ascii_lowercase();
        let after = rest[eq + 1..].trim_start();
        let (value, tail) = if let Some(quoted) = after.strip_prefix('"') {
            match quoted.find('"') {
                Some(end) => (&quoted[..end], &quoted[end + 1..]),
                None => (quoted, ""),
            }
        } else if let Some(quoted) = after.strip_prefix('\'') {
            match quoted.find('\'') {
                Some(end) => (&quoted[..end], &quoted[end + 1..]),
                None => (quoted, ""),
            }
        } else {
            match after.find(char::is_whitespace) {
                Some(end) => (&after[..end], &after[end..]),
                None => (after, ""),
            }
        };
        if !name.is_empty() {
            attrs.push((name, decode_entities(value)));
        }
        rest = tail.trim_start();
    }
    attrs
}

fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let Some(end) = tail.find(';').filter(|end| *end <= 10) else {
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
            "apos" | "#39" | "#x27" => Some('\''),
            "nbsp" => Some(' '),
            "mdash" => Some('—'),
            "ndash" => Some('–'),
            "hellip" => Some('…'),
            "rsquo" => Some('’'),
            "lsquo" => Some('‘'),
            "rdquo" => Some('”'),
            "ldquo" => Some('“'),
            "copy" => Some('©'),
            _ => entity
                .strip_prefix('#')
                .and_then(|num| {
                    num.strip_prefix(['x', 'X'])
                        .map(|hex| u32::from_str_radix(hex, 16))
                        .unwrap_or_else(|| num.parse::<u32>())
                        .ok()
                })
                .and_then(char::from_u32),
        };
        match decoded {
            Some(ch) => out.push(ch),
            None => out.push_str(&tail[..=end]),
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out
}

fn collapse_ws(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn meta_content(metas: &[&Node], keys: &[&str]) -> Option<String> {
    for key in keys {
        for meta in metas {
            let named = meta.attr("property").or_else(|| meta.attr("name"));
            if named.is_some_and(|name| name.eq_ignore_ascii_case(key))
                && let Some(content) = meta.attr("content")
                && !content.trim().is_empty()
            {
                return Some(collapse_ws(content));
            }
        }
    }
    None
}

struct Metadata {
    title: Option<String>,
    description: Option<String>,
    image: Option<String>,
    icon: Option<String>,
    site_name: Option<String>,
    author: Option<String>,
}

fn metadata(root: &Node, page_url: &str) -> Metadata {
    let mut metas = Vec::new();
    root.find_all("meta", &mut metas);
    let mut links = Vec::new();
    root.find_all("link", &mut links);
    let mut titles = Vec::new();
    root.find_all("title", &mut titles);
    let icon = links
        .iter()
        .filter(|link| {
            link.attr("rel").is_some_and(|rel| {
                let rel = rel.to_ascii_lowercase();
                rel.contains("icon") && !rel.contains("mask")
            })
        })
        .filter_map(|link| link.attr("href"))
        .find_map(|href| resolve_url(page_url, href))
        .or_else(|| resolve_url(page_url, "/favicon.ico"));
    Metadata {
        title: meta_content(&metas, &["og:title", "twitter:title"])
            .or_else(|| titles.first().map(|t| t.text()).filter(|t| !t.is_empty())),
        description: meta_content(
            &metas,
            &["og:description", "twitter:description", "description"],
        ),
        image: meta_content(&metas, &["og:image", "twitter:image"])
            .and_then(|src| resolve_url(page_url, &src)),
        icon,
        site_name: meta_content(&metas, &["og:site_name"]),
        author: meta_content(&metas, &["author", "article:author", "twitter:creator"]),
    }
}

/// Card metadata for a fetched page (no article extraction needed).
pub(crate) fn preview_from_html(page_url: &str, html: &str) -> LinkPreview {
    let root = parse_html(html);
    let meta = metadata(&root, page_url);
    LinkPreview {
        title: meta.title,
        description: meta.description,
        image: meta.image,
        icon: meta.icon,
        site_name: meta.site_name,
    }
}

fn is_boilerplate(node: &Node) -> bool {
    let Some(tag) = node.tag() else {
        return false;
    };
    if SKIP_TAGS.contains(&tag) {
        return true;
    }
    if node.attr("hidden").is_some()
        || node
            .attr("aria-hidden")
            .is_some_and(|v| v.eq_ignore_ascii_case("true"))
        || node.attr("role").is_some_and(|role| {
            matches!(
                role.to_ascii_lowercase().as_str(),
                "navigation" | "banner" | "contentinfo" | "complementary" | "search"
            )
        })
    {
        return true;
    }
    // Only generic containers are judged by class/id: an <article
    // class="share-story"> is still the article.
    if matches!(tag, "div" | "section" | "span" | "ul" | "ol") {
        let marker = format!(
            "{} {}",
            node.attr("class").unwrap_or_default(),
            node.attr("id").unwrap_or_default()
        )
        .to_ascii_lowercase();
        if BOILERPLATE_HINTS.iter().any(|hint| marker.contains(hint)) {
            return true;
        }
    }
    false
}

fn inline_spans(node: &Node, page_url: &str, spans: &mut Vec<Span>) {
    match node {
        Node::Text(text) => spans.push(Span::Text { text: text.clone() }),
        Node::Element { tag, children, .. } => {
            if is_boilerplate(node) {
                return;
            }
            match tag.as_str() {
                "br" => spans.push(Span::Text {
                    text: " ".to_string(),
                }),
                "a" => {
                    let text = node.text();
                    if text.is_empty() {
                        return;
                    }
                    match node
                        .attr("href")
                        .and_then(|href| resolve_url(page_url, href))
                    {
                        Some(url) => spans.push(Span::Link { text, url }),
                        None => spans.push(Span::Text { text }),
                    }
                }
                "strong" | "b" => {
                    let text = node.text();
                    if !text.is_empty() {
                        spans.push(Span::Strong { text });
                    }
                }
                "em" | "i" => {
                    let text = node.text();
                    if !text.is_empty() {
                        spans.push(Span::Em { text });
                    }
                }
                "code" => {
                    let text = node.text();
                    if !text.is_empty() {
                        spans.push(Span::Code { text });
                    }
                }
                "img" => {
                    if let Some(alt) = node.attr("alt").filter(|alt| !alt.trim().is_empty()) {
                        spans.push(Span::Text {
                            text: collapse_ws(alt),
                        });
                    }
                }
                _ => {
                    for child in children {
                        inline_spans(child, page_url, spans);
                    }
                }
            }
        }
    }
}

/// Collapse whitespace inside spans, trim the ends, merge neighbours
/// of a kind, and drop empties — the difference between extracted
/// text and a word salad of layout whitespace.
fn clean_spans(raw: Vec<Span>) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    for span in raw {
        let span = match span {
            Span::Text { text } => Span::Text {
                text: collapse_ws_keep_edges(&text),
            },
            Span::Link { text, url } => Span::Link {
                text: collapse_ws(&text),
                url,
            },
            Span::Strong { text } => Span::Strong {
                text: collapse_ws(&text),
            },
            Span::Em { text } => Span::Em {
                text: collapse_ws(&text),
            },
            Span::Code { text } => Span::Code {
                text: collapse_ws(&text),
            },
        };
        if span.text().trim().is_empty() && !matches!(span, Span::Text { .. }) {
            continue;
        }
        match (spans.last_mut(), &span) {
            (Some(Span::Text { text: last }), Span::Text { text }) => {
                last.push_str(text);
            }
            _ => spans.push(span),
        }
    }
    // Trim leading/trailing whitespace of the whole run.
    if let Some(first) = spans.first_mut()
        && let Span::Text { text } = first
    {
        *text = text.trim_start().to_string();
    }
    if let Some(last) = spans.last_mut()
        && let Span::Text { text } = last
    {
        *text = text.trim_end().to_string();
    }
    spans.retain(|span| !span.text().is_empty());
    spans
}

fn collapse_ws_keep_edges(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !last_space {
                out.push(' ');
            }
            last_space = true;
        } else {
            out.push(ch);
            last_space = false;
        }
    }
    out
}

fn spans_text(spans: &[Span]) -> String {
    spans.iter().map(Span::text).collect::<Vec<_>>().join("")
}

fn collect_blocks(node: &Node, page_url: &str, blocks: &mut Vec<Block>, ordered: bool) {
    if blocks.len() >= MAX_BLOCKS || is_boilerplate(node) {
        return;
    }
    let Some(tag) = node.tag() else {
        return;
    };
    match tag {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            let mut spans = Vec::new();
            for child in node.children() {
                inline_spans(child, page_url, &mut spans);
            }
            let spans = clean_spans(spans);
            if !spans.is_empty() {
                let level = tag[1..].parse::<u8>().unwrap_or(2);
                blocks.push(Block::Heading { level, spans });
            }
        }
        "p" | "blockquote" | "li" | "figcaption" | "td" | "th" | "dt" | "dd" => {
            // A block with block children (a quoted article, a list
            // item holding paragraphs) recurses instead of flattening.
            let has_block_child = node.children().iter().any(|child| {
                matches!(
                    child.tag(),
                    Some("p" | "ul" | "ol" | "blockquote" | "div" | "pre" | "table")
                )
            });
            if has_block_child && tag != "p" {
                let start = blocks.len();
                for child in node.children() {
                    collect_blocks(child, page_url, blocks, ordered);
                }
                // A quote wrapping paragraphs stays a quote.
                if tag == "blockquote" {
                    for block in &mut blocks[start..] {
                        if let Block::Paragraph { spans } = block {
                            *block = Block::Quote {
                                spans: std::mem::take(spans),
                            };
                        }
                    }
                }
                return;
            }
            let mut spans = Vec::new();
            for child in node.children() {
                inline_spans(child, page_url, &mut spans);
            }
            let spans = clean_spans(spans);
            if spans_text(&spans).trim().len() < 2 {
                return;
            }
            blocks.push(match tag {
                "blockquote" => Block::Quote { spans },
                "li" => Block::ListItem { ordered, spans },
                _ => Block::Paragraph { spans },
            });
        }
        "pre" => {
            let text = node
                .children()
                .iter()
                .map(|child| child.text())
                .collect::<Vec<_>>()
                .join("\n");
            let text = text.trim().to_string();
            if !text.is_empty() {
                blocks.push(Block::Code { text });
            }
        }
        "hr" => blocks.push(Block::Rule),
        "img" => {
            if let Some(src) = node
                .attr("src")
                .or_else(|| node.attr("data-src"))
                .and_then(|src| resolve_url(page_url, src))
            {
                blocks.push(Block::Image {
                    src,
                    alt: collapse_ws(node.attr("alt").unwrap_or_default()),
                });
            }
        }
        "ul" | "ol" => {
            for child in node.children() {
                collect_blocks(child, page_url, blocks, tag == "ol");
            }
        }
        _ => {
            // Generic container: inline runs become paragraphs, block
            // children recurse. This is what makes div-soup readable.
            let mut pending: Vec<Span> = Vec::new();
            let flush = |pending: &mut Vec<Span>, blocks: &mut Vec<Block>| {
                let spans = clean_spans(std::mem::take(pending));
                if spans_text(&spans).trim().len() >= 40 {
                    blocks.push(Block::Paragraph { spans });
                }
            };
            for child in node.children() {
                let child_tag = child.tag().unwrap_or("");
                if matches!(
                    child_tag,
                    "p" | "h1"
                        | "h2"
                        | "h3"
                        | "h4"
                        | "h5"
                        | "h6"
                        | "ul"
                        | "ol"
                        | "blockquote"
                        | "pre"
                        | "hr"
                        | "img"
                        | "figure"
                        | "table"
                        | "div"
                        | "section"
                        | "article"
                        | "main"
                        | "li"
                ) {
                    flush(&mut pending, blocks);
                    collect_blocks(child, page_url, blocks, ordered);
                } else {
                    inline_spans(child, page_url, &mut pending);
                }
            }
            flush(&mut pending, blocks);
        }
    }
}

/// The readable article of a fetched page.
pub(crate) fn extract_article(page_url: &str, html: &str) -> Article {
    let root = parse_html(html);
    let meta = metadata(&root, page_url);
    // Content root: the article/main with the most text, else body.
    let mut candidates: Vec<&Node> = Vec::new();
    root.find_all("article", &mut candidates);
    root.find_all("main", &mut candidates);
    let mut bodies = Vec::new();
    root.find_all("body", &mut bodies);
    let content = candidates
        .iter()
        .max_by_key(|node| node.text().len())
        .copied()
        .filter(|node| node.text().len() >= 200)
        .or_else(|| bodies.first().copied())
        .unwrap_or(&root);
    let mut blocks = Vec::new();
    collect_blocks(content, page_url, &mut blocks, false);
    // Drop consecutive duplicates (mobile+desktop copies of a block)
    // and a leading heading that merely repeats the title.
    blocks.dedup();
    let title = meta
        .title
        .clone()
        .or_else(|| {
            blocks.iter().find_map(|block| match block {
                Block::Heading { level: 1, spans } => Some(spans_text(spans)),
                Block::Heading { .. }
                | Block::Paragraph { .. }
                | Block::Quote { .. }
                | Block::ListItem { .. }
                | Block::Code { .. }
                | Block::Image { .. }
                | Block::Rule => None,
            })
        })
        .unwrap_or_else(|| host_of(page_url).to_string());
    if let Some(Block::Heading { spans, .. }) = blocks.first()
        && spans_text(spans).eq_ignore_ascii_case(&title)
    {
        blocks.remove(0);
    }
    let byline = meta
        .author
        .filter(|author| author.len() <= 120)
        .or_else(|| {
            let mut found = None;
            fn search(node: &Node, found: &mut Option<String>) {
                if found.is_some() {
                    return;
                }
                let marker = format!(
                    "{} {} {}",
                    node.attr("class").unwrap_or_default(),
                    node.attr("id").unwrap_or_default(),
                    node.attr("rel").unwrap_or_default()
                )
                .to_ascii_lowercase();
                if marker.contains("byline") || marker.contains("author") {
                    let text = node.text();
                    if (2..=120).contains(&text.len()) {
                        *found = Some(text);
                        return;
                    }
                }
                for child in node.children() {
                    search(child, found);
                }
            }
            search(content, &mut found);
            found
        });
    if let Some(byline) = &byline {
        blocks.retain(|block| match block {
            Block::Paragraph { spans } => {
                let text = spans_text(spans);
                text != *byline && text != format!("By {byline}")
            }
            Block::Heading { .. }
            | Block::Quote { .. }
            | Block::ListItem { .. }
            | Block::Code { .. }
            | Block::Image { .. }
            | Block::Rule => true,
        });
    }
    Article {
        title,
        byline,
        site_name: meta
            .site_name
            .or_else(|| Some(host_of(page_url).to_string())),
        description: meta.description,
        image: meta.image,
        icon: meta.icon,
        blocks,
    }
}

/// The seeded article the screenshot hooks paint (no network): the
/// fixture HTML below run through the real extractor, so the shot
/// shows the pipeline's output, not a mock.
pub(crate) const FIXTURE_URL: &str = "https://example.com/notes/reader-mode";
pub(crate) const FIXTURE_HTML: &str = r#"<!DOCTYPE html>
<html><head>
<title>Reader Mode, Honestly — Example Journal</title>
<meta property="og:title" content="Reader Mode, Honestly">
<meta property="og:description" content="Why a notes app should extract the article instead of pretending to be a browser — and what it owes you when extraction falls short.">
<meta property="og:site_name" content="Example Journal">
<meta name="author" content="Ada Example">
<link rel="icon" href="/favicon.ico">
</head><body>
<header class="site-header"><nav>Home Sections Subscribe Sign in</nav></header>
<aside class="sidebar">Trending now: ten links you did not ask for.</aside>
<article>
<h1>Reader Mode, Honestly</h1>
<p class="byline">By Ada Example</p>
<p>A notes app is not a browser, and pretending otherwise helps nobody. On
Linux there is no embeddable WebView to borrow, so the honest options are
to send every link to the system browser, or to <strong>extract the
article</strong> and paint it as a page you can read, clip, and keep.</p>
<h2>Extraction over emulation</h2>
<p>Reader mode keeps the words, the headings, the quotes and the pictures,
and drops the trackers, the popups and the autoplaying video. Links still
work: a plain click follows them <em>inside the reader</em>, while
Ctrl+click hands the page to your real browser, as described in
<a href="/notes/link-cards">the link-cards companion piece</a>.</p>
<blockquote><p>The test of a reader is not whether it can render the web,
but whether what it keeps is worth keeping.</p></blockquote>
<p>Three things make it trustworthy:</p>
<ul>
<li>The source URL is always visible, with an open-in-browser button.</li>
<li>Clips carry frontmatter naming where they came from.</li>
<li>Everything fetched is cached in the vault, so it reads offline.</li>
</ul>
<h2>What it cannot do</h2>
<p>JavaScript never runs. Forms, logins and interactive pages belong in a
browser, and the viewer says so instead of failing quietly. When extraction
falls short, the escape hatch is one click away — that honesty is the
feature.</p>
</article>
<footer>Copyright Example Journal. Privacy · Terms · Cookies</footer>
<script>trackEverything()</script>
</body></html>"#;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn normalize_accepts_hosts_and_refuses_phrases() {
        assert_eq!(
            normalize_url("example.com/post").as_deref(),
            Some("https://example.com/post")
        );
        assert_eq!(
            normalize_url("https://example.com/a?b=c").as_deref(),
            Some("https://example.com/a?b=c")
        );
        assert_eq!(normalize_url("two words"), None);
        assert_eq!(normalize_url("file:///etc/passwd"), None);
        assert_eq!(normalize_url("javascript:alert(1)"), None);
        assert_eq!(normalize_url(""), None);
    }

    #[test]
    fn resolve_handles_relative_forms() {
        let base = "https://example.com/notes/reader-mode?x=1";
        assert_eq!(
            resolve_url(base, "/about").as_deref(),
            Some("https://example.com/about")
        );
        assert_eq!(
            resolve_url(base, "link-cards").as_deref(),
            Some("https://example.com/notes/link-cards")
        );
        assert_eq!(
            resolve_url(base, "../index").as_deref(),
            Some("https://example.com/index")
        );
        assert_eq!(
            resolve_url(base, "//cdn.example.com/a.png").as_deref(),
            Some("https://cdn.example.com/a.png")
        );
        assert_eq!(resolve_url(base, "#fragment"), None);
        assert_eq!(resolve_url(base, "mailto:a@example.com"), None);
    }

    #[test]
    fn fixture_extracts_article_without_boilerplate() {
        let article = extract_article(FIXTURE_URL, FIXTURE_HTML);
        assert_eq!(article.title, "Reader Mode, Honestly");
        assert_eq!(article.byline.as_deref(), Some("Ada Example"));
        assert_eq!(article.site_name.as_deref(), Some("Example Journal"));
        let text: Vec<String> = article
            .blocks
            .iter()
            .map(|block| block.markdown())
            .collect();
        let joined = text.join("\n");
        assert!(joined.contains("## Extraction over emulation"), "{joined}");
        assert!(joined.contains("**extract the article**"), "{joined}");
        assert!(
            joined
                .contains("[the link-cards companion piece](https://example.com/notes/link-cards)"),
            "{joined}"
        );
        assert!(joined.contains("> The test of a reader"), "{joined}");
        assert!(
            joined.contains("- The source URL is always visible"),
            "{joined}"
        );
        // Boilerplate and script never reach the article.
        assert!(!joined.contains("Trending now"), "{joined}");
        assert!(!joined.contains("trackEverything"), "{joined}");
        assert!(!joined.contains("Copyright Example Journal"), "{joined}");
        assert!(!joined.contains("Subscribe Sign in"), "{joined}");
    }

    #[test]
    fn preview_reads_open_graph_and_favicon() {
        let preview = preview_from_html(FIXTURE_URL, FIXTURE_HTML);
        assert_eq!(preview.title.as_deref(), Some("Reader Mode, Honestly"));
        assert!(
            preview
                .description
                .as_deref()
                .is_some_and(|d| d.starts_with("Why a notes app"))
        );
        assert_eq!(
            preview.icon.as_deref(),
            Some("https://example.com/favicon.ico")
        );
        assert_eq!(preview.site_name.as_deref(), Some("Example Journal"));
    }

    #[test]
    fn entities_and_malformed_markup_degrade_gracefully() {
        let html = "<html><body><article><h1>Fish &amp; Chips &#8212; a tale</h1>\
                    <p>Unclosed paragraph with &lt;tags&gt; &amp;&amp; entities\
                    <p>Second&nbsp;paragraph, also unclosed</article>";
        let article = extract_article("https://example.com/x", html);
        assert_eq!(article.title, "Fish & Chips — a tale");
        let joined = article
            .blocks
            .iter()
            .map(Block::markdown)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            joined.contains("Unclosed paragraph with <tags> && entities"),
            "{joined}"
        );
        assert!(joined.contains("Second paragraph"), "{joined}");
    }

    #[test]
    fn clip_markdown_carries_frontmatter_and_source() {
        let article = extract_article(FIXTURE_URL, FIXTURE_HTML);
        let clip = article.clip_markdown(FIXTURE_URL, "2026-12-22");
        assert!(
            clip.starts_with("---\ntitle: \"Reader Mode, Honestly\"\n"),
            "{clip}"
        );
        assert!(clip.contains("source: \"https://example.com/notes/reader-mode\""));
        assert!(clip.contains("author: \"Ada Example\""));
        assert!(clip.contains("clipped: 2026-12-22"));
        assert!(clip.contains("# Reader Mode, Honestly"));
    }

    #[test]
    fn cache_round_trips_and_rejects_collisions() {
        let dir =
            std::env::temp_dir().join(format!("mindvault-web-cache-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let article = extract_article(FIXTURE_URL, FIXTURE_HTML);
        let entry = CacheEntry {
            url: FIXTURE_URL.to_string(),
            final_url: FIXTURE_URL.to_string(),
            fetched_at: 123,
            preview: article.preview(),
            article: Some(article),
        };
        cache_store(&dir, &entry);
        let loaded = cache_load(&dir, FIXTURE_URL).expect("cached entry");
        assert_eq!(loaded.fetched_at, 123);
        assert_eq!(
            loaded.article.as_ref().map(|a| a.title.as_str()),
            Some("Reader Mode, Honestly")
        );
        // A different URL hashing to the same file is a miss, not a hit.
        assert!(cache_load(&dir, "https://example.com/other").is_none());
        let preloaded = cache_preload(&dir);
        assert!(preloaded.contains_key(FIXTURE_URL));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fetch_refuses_non_web_urls_without_network() {
        assert!(fetch("file:///etc/passwd").is_err());
        assert!(fetch("not a url").is_err());
    }
}
