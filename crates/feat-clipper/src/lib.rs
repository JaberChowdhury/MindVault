//! Web clipper core: URL validation, an SSRF guard, a capped fetch,
//! readability-ish extraction and HTML→markdown.
//!
//! Fetching shells out to the system `curl` (the app's established
//! pattern — `Cargo.lock` carries no HTTP client). The SSRF guard is
//! the point of this crate and is defence in depth:
//!
//! 1. Only `http`/`https`, no embedded credentials, no control chars.
//! 2. The host is resolved first and *every* answer must be a public
//!    address (private / loopback / link-local / CGNAT / multicast /
//!    documentation / ULA / IPv4-mapped forms are all refused).
//! 3. curl is then pinned to a validated address with `--resolve`,
//!    so a second DNS answer (rebinding) cannot swap in a private IP
//!    between the check and the connect. TLS still verifies against
//!    the hostname.
//! 4. Redirects are followed manually (max [`MAX_REDIRECTS`]) so each
//!    hop re-runs steps 1–3; curl's own `-L` would not.
//! 5. Size and time caps on every hop; content-type checked by caller
//!    via [`Fetched::content_type`].
//!
//! Honest limits: extraction is heuristics, not Readability.js — no
//! JavaScript runs, so JS-rendered pages clip poorly (the frontmatter
//! always names the source). The bookmarklet rides the existing
//! `mindvault://clip?url=…` URI handler instead of a localhost HTTP
//! endpoint: no listening socket, no token to leak, and the OS asks
//! before handing the URL to the app.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, ToSocketAddrs};
use std::path::{Path, PathBuf};

pub const MAX_PAGE_BYTES: usize = 5 * 1024 * 1024;
pub const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_IMAGES: usize = 20;
pub const MAX_IMAGES_TOTAL_BYTES: usize = 40 * 1024 * 1024;
pub const MAX_REDIRECTS: usize = 5;
pub const FETCH_TIMEOUT_SECS: u64 = 20;

// ---- URL validation ---------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedUrl {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub explicit_port: bool,
    /// Path + query, always starting with `/`.
    pub path_query: String,
}

impl ParsedUrl {
    pub fn is_https(&self) -> bool {
        self.scheme == "https"
    }
    pub fn origin(&self) -> String {
        if self.explicit_port {
            format!(
                "{}://{}:{}",
                self.scheme,
                bracket_host(&self.host),
                self.port
            )
        } else {
            format!("{}://{}", self.scheme, bracket_host(&self.host))
        }
    }
}

fn bracket_host(host: &str) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_string()
    }
}

/// Validate a clip target. Bare hosts gain `https://` (like the web
/// viewer's address field); anything else non-http(s) is refused.
pub fn validate_url(input: &str) -> Result<String, String> {
    let input = input.trim();
    if input.is_empty() {
        return Err("Enter a URL to clip".to_string());
    }
    let candidate = if input.contains("://") {
        input.to_string()
    } else {
        format!("https://{input}")
    };
    let parsed = parse_url(&candidate)?;
    Ok(format!("{}{}", parsed.origin(), parsed.path_query))
}

pub fn parse_url(url: &str) -> Result<ParsedUrl, String> {
    if url.chars().any(|c| c.is_control() || c == ' ') {
        return Err(format!("Not a valid URL: {url}"));
    }
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| format!("Not a web URL: {url}"))?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(format!("Only http(s) URLs can be clipped, not {scheme}:"));
    }
    let (authority, tail) = match rest.find(['/', '?', '#']) {
        Some(at) => (&rest[..at], &rest[at..]),
        None => (rest, "/"),
    };
    if authority.contains('@') {
        return Err("URLs with embedded credentials are refused".to_string());
    }
    let (host, port, explicit_port) = if let Some(stripped) = authority.strip_prefix('[') {
        let (host, after) = stripped
            .split_once(']')
            .ok_or_else(|| format!("Not a valid URL: {url}"))?;
        match after.strip_prefix(':') {
            Some(port) => (host.to_string(), parse_port(port, url)?, true),
            None if after.is_empty() => (host.to_string(), default_port(&scheme), false),
            None => return Err(format!("Not a valid URL: {url}")),
        }
    } else {
        match authority.rsplit_once(':') {
            Some((host, port)) if !port.is_empty() => {
                (host.to_string(), parse_port(port, url)?, true)
            }
            _ => (authority.to_string(), default_port(&scheme), false),
        }
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty()
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | ':' | '_'))
    {
        return Err(format!("Not a valid host in URL: {url}"));
    }
    if host == "localhost" || host.ends_with(".localhost") || host.ends_with(".local") {
        return Err(format!("Refusing to clip a local address: {host}"));
    }
    let path_query = if tail.starts_with('/') {
        tail.split('#').next().unwrap_or("/").to_string()
    } else if let Some(query) = tail.strip_prefix('?') {
        format!("/?{}", query.split('#').next().unwrap_or(""))
    } else {
        "/".to_string()
    };
    Ok(ParsedUrl {
        scheme,
        host,
        port,
        explicit_port,
        path_query,
    })
}

fn default_port(scheme: &str) -> u16 {
    if scheme == "https" { 443 } else { 80 }
}

fn parse_port(port: &str, url: &str) -> Result<u16, String> {
    port.parse::<u16>()
        .ok()
        .filter(|port| *port > 0)
        .ok_or_else(|| format!("Not a valid port in URL: {url}"))
}

// ---- SSRF guard -------------------------------------------------------------

/// Whether an address is safe to fetch from: globally routable only.
/// `IpAddr::is_global` is unstable, so the ranges are spelled out.
pub fn ip_is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => ipv4_is_public(v4),
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return ipv4_is_public(mapped);
            }
            if let Some(compat) = v6.to_ipv4() {
                // ::a.b.c.d (deprecated compat) — judge the v4 inside.
                return ipv4_is_public(compat);
            }
            let seg = v6.segments();
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (seg[0] & 0xfe00) == 0xfc00 // fc00::/7 unique-local
                || (seg[0] & 0xffc0) == 0xfe80 // fe80::/10 link-local
                || (seg[0] == 0x2001 && seg[1] == 0x0db8) // documentation
                || (seg[0] == 0x0100 && seg[1] == 0 && seg[2] == 0 && seg[3] == 0) // discard 100::/64
                || seg[0] == 0) // ::/8 reserved (incl. unspecified forms)
        }
    }
}

fn ipv4_is_public(v4: Ipv4Addr) -> bool {
    let [a, b, c, _] = v4.octets();
    !(v4.is_private()
        || v4.is_loopback()
        || v4.is_link_local()
        || v4.is_multicast()
        || v4.is_broadcast()
        || v4.is_unspecified()
        || v4.is_documentation()
        || a == 0 // 0.0.0.0/8 "this host"
        || (a == 100 && (64..128).contains(&b)) // 100.64.0.0/10 CGNAT
        || (a == 192 && b == 0 && c == 0) // 192.0.0.0/24 IETF special
        || (a == 198 && (b == 18 || b == 19)) // benchmarking
        || a >= 240) // reserved
}

/// Resolve `host:port` and require every answer to be public.
/// `resolve` is injectable so tests never touch DNS. A literal IP
/// host is checked directly (no DNS).
pub fn resolve_public(
    parsed: &ParsedUrl,
    resolve: impl Fn(&str, u16) -> Result<Vec<IpAddr>, String>,
) -> Result<Vec<IpAddr>, String> {
    if let Ok(ip) = parsed.host.parse::<IpAddr>() {
        return if ip_is_public(ip) {
            Ok(vec![ip])
        } else {
            Err(format!(
                "Refusing to clip a non-public address: {}",
                parsed.host
            ))
        };
    }
    let addrs = resolve(&parsed.host, parsed.port)?;
    if addrs.is_empty() {
        return Err(format!("Could not resolve {}", parsed.host));
    }
    if let Some(bad) = addrs.iter().find(|ip| !ip_is_public(**ip)) {
        return Err(format!(
            "Refusing to clip {}: it resolves to non-public address {bad}",
            parsed.host
        ));
    }
    Ok(addrs)
}

fn system_resolve(host: &str, port: u16) -> Result<Vec<IpAddr>, String> {
    (host, port)
        .to_socket_addrs()
        .map(|iter| iter.map(|addr| addr.ip()).collect())
        .map_err(|error| format!("Could not resolve {host}: {error}"))
}

// ---- fetch (curl, pinned, manual redirects) ---------------------------------

#[derive(Clone, Debug)]
pub struct Fetched {
    pub final_url: String,
    pub status: u32,
    pub content_type: String,
    pub body: Vec<u8>,
}

impl Fetched {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// curl arguments for one hop. Split out so tests can pin the safety
/// properties (no `-L`, `--resolve` pin, proto lock, caps) without
/// any network.
pub fn curl_args(parsed: &ParsedUrl, pinned: IpAddr, max_bytes: usize, url: &str) -> Vec<String> {
    let mut args: Vec<String> = [
        "-q",
        "-sS",
        "--compressed",
        "--proto",
        "=http,https",
        "--proto-redir",
        "=http,https",
        "--max-redirs",
        "0",
        "--connect-timeout",
        "8",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    args.push("--max-time".into());
    args.push(FETCH_TIMEOUT_SECS.to_string());
    args.push("--max-filesize".into());
    args.push(max_bytes.to_string());
    // Pin DNS to the validated address. Literal-IP hosts need no pin
    // (and --resolve with an IP host is a no-op curl may reject).
    if parsed.host.parse::<IpAddr>().is_err() {
        args.push("--resolve".into());
        args.push(format!("{}:{}:{}", parsed.host, parsed.port, pinned));
    }
    args.push("-A".into());
    args.push("MindVault/0.1 (clipper)".into());
    args.push("-D".into());
    args.push("-".into()); // headers to stdout, body separated below
    args.push("-o".into());
    args.push("-".into());
    args.push("--".into());
    args.push(url.to_string());
    args
}

/// Fetch `url` (already user input; validated here) following at most
/// [`MAX_REDIRECTS`] redirects, each hop SSRF-checked and pinned.
/// Bodies over `max_bytes` are refused.
pub fn fetch(url: &str, max_bytes: usize) -> Result<Fetched, String> {
    let mut current = validate_url(url)?;
    for hop in 0..=MAX_REDIRECTS {
        let parsed = parse_url(&current)?;
        let addrs = resolve_public(&parsed, system_resolve)?;
        let pinned = addrs[0];
        let output = std::process::Command::new("curl")
            .args(curl_args(&parsed, pinned, max_bytes, &current))
            .output()
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    "curl is not installed; the clipper fetches with the system curl".to_string()
                } else {
                    format!("Could not run curl: {error}")
                }
            })?;
        let (status, headers, body) = split_headers(&output.stdout);
        if body.len() > max_bytes {
            return Err(format!(
                "Page is larger than {} MiB; not clipped",
                max_bytes / (1024 * 1024)
            ));
        }
        if (300..400).contains(&status) {
            let Some(location) = header(&headers, "location") else {
                return Err(format!(
                    "HTTP {status} from {} with no Location",
                    parsed.host
                ));
            };
            if hop == MAX_REDIRECTS {
                return Err("Too many redirects".to_string());
            }
            current = resolve_redirect(&current, &location)?;
            continue;
        }
        if status == 0 {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let detail = stderr.trim().lines().last().unwrap_or("network error");
            return Err(format!("Fetch failed: {detail}"));
        }
        if !(200..300).contains(&status) {
            return Err(format!("HTTP {status} from {}", parsed.host));
        }
        return Ok(Fetched {
            final_url: current,
            status,
            content_type: header(&headers, "content-type").unwrap_or_default(),
            body,
        });
    }
    Err("Too many redirects".to_string())
}

/// Split curl `-D -` output: header block(s), blank line, body.
/// With `--compressed` there is one block; a 100-continue style extra
/// block is skipped by taking the last header block that has a status.
fn split_headers(raw: &[u8]) -> (u32, String, Vec<u8>) {
    let mut rest = raw;
    let mut status = 0;
    let mut headers = String::new();
    while let Some(end) = find_subslice(rest, b"\r\n\r\n")
        .map(|at| (at, 4))
        .or_else(|| find_subslice(rest, b"\n\n").map(|at| (at, 2)))
    {
        let block = String::from_utf8_lossy(&rest[..end.0]).into_owned();
        if !block.starts_with("HTTP/") {
            break;
        }
        status = block
            .split_whitespace()
            .nth(1)
            .and_then(|code| code.parse().ok())
            .unwrap_or(0);
        headers = block;
        rest = &rest[end.0 + end.1..];
        if !(100..200).contains(&status) {
            break;
        }
    }
    (status, headers, rest.to_vec())
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn header(headers: &str, name: &str) -> Option<String> {
    headers.lines().skip(1).find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.trim()
            .eq_ignore_ascii_case(name)
            .then(|| value.trim().to_string())
    })
}

/// Resolve a redirect `Location` against the current URL.
pub fn resolve_redirect(base: &str, location: &str) -> Result<String, String> {
    let location = location.trim();
    if location.contains("://") {
        return validate_url(location);
    }
    let parsed = parse_url(base)?;
    if let Some(rest) = location.strip_prefix("//") {
        return validate_url(&format!("{}://{rest}", parsed.scheme));
    }
    if location.starts_with('/') {
        return Ok(format!(
            "{}{}",
            parsed.origin(),
            location.split('#').next().unwrap_or("/")
        ));
    }
    // Path-relative: replace the last segment.
    let dir = match parsed.path_query.rfind('/') {
        Some(at) => &parsed.path_query[..=at],
        None => "/",
    };
    Ok(format!(
        "{}{dir}{}",
        parsed.origin(),
        location.split('#').next().unwrap_or("")
    ))
}

/// Resolve a possibly-relative href/src against a page URL; `None`
/// for fragments and non-web schemes.
pub fn resolve_url(base: &str, href: &str) -> Option<String> {
    let href = href.trim();
    if href.is_empty() || href.starts_with('#') {
        return None;
    }
    resolve_redirect(base, href).ok()
}

// ---- extraction -------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Article {
    pub title: String,
    pub author: Option<String>,
    pub site: Option<String>,
    pub description: Option<String>,
    /// Markdown body (no frontmatter, no title heading).
    pub markdown: String,
    /// Absolute image URLs referenced by the body, in order.
    pub images: Vec<String>,
    /// Hero image (`og:image` / `twitter:image`), absolute URL.
    pub hero_image: Option<String>,
}

const DROP_TAGS: &[&str] = &[
    "script", "style", "nav", "header", "footer", "aside", "form", "button", "svg", "iframe",
    "noscript", "select", "textarea", "input", "object", "embed", "canvas", "video", "audio",
    "map",
];

/// Extract the readable article from `html` fetched from `page_url`.
/// Heuristics: drop chrome subtrees, prefer the largest
/// `<article>`/`<main>`, drop elements whose class/id smells like
/// ads/share/related/comments, then walk blocks to markdown.
pub fn extract(page_url: &str, html: &str) -> Article {
    let title = meta(html, "og:title")
        .or_else(|| tag_text(html, "title"))
        .unwrap_or_default();
    let author = meta(html, "author").or_else(|| meta(html, "article:author"));
    let site = meta(html, "og:site_name");
    let description = meta(html, "description").or_else(|| meta(html, "og:description"));

    let cleaned = strip_comments(html);
    let scope = main_scope(&cleaned).unwrap_or(cleaned.as_str());
    let mut walker = Walker {
        base: page_url.to_string(),
        out: String::new(),
        images: Vec::new(),
        list_depth: 0,
    };
    walker.walk(scope);
    let mut markdown = collapse_blank_lines(&walker.out);
    if markdown.trim().is_empty() {
        // Nothing block-shaped survived; fall back to visible text so
        // the clip is never an empty note.
        markdown = collapse_blank_lines(&visible_text(scope));
    }
    let title = if title.trim().is_empty() {
        first_heading(&markdown).unwrap_or_else(|| "Untitled clip".to_string())
    } else {
        decode_entities(title.trim())
    };
    let hero_image = meta(html, "og:image")
        .or_else(|| meta(html, "twitter:image"))
        .and_then(|src| resolve_url(page_url, decode_entities(src.trim()).trim()));
    Article {
        title,
        author: author.map(|a| decode_entities(a.trim())),
        site: site.map(|s| decode_entities(s.trim())),
        description: description.map(|d| decode_entities(d.trim())),
        markdown,
        images: walker.images,
        hero_image,
    }
}

/// The clip note: frontmatter naming the source + markdown body.
/// `image_rewrites` maps remote image URL → vault-relative path.
pub fn clip_markdown(
    article: &Article,
    url: &str,
    clipped_date: &str,
    image_rewrites: &HashMap<String, String>,
) -> String {
    let yaml = |value: &str| value.replace('\\', "\\\\").replace('"', "'");
    let mut out = String::from("---\n");
    out.push_str(&format!("title: \"{}\"\n", yaml(&article.title)));
    out.push_str(&format!("source: \"{}\"\n", yaml(url)));
    if let Some(author) = &article.author {
        out.push_str(&format!("author: \"{}\"\n", yaml(author)));
    }
    if let Some(site) = &article.site {
        out.push_str(&format!("site: \"{}\"\n", yaml(site)));
    }
    out.push_str(&format!("clipped: {clipped_date}\n"));
    out.push_str("tags: [clipping]\n---\n\n");
    out.push_str(&format!("# {}\n\n", article.title));
    if let Some(author) = &article.author {
        out.push_str(&format!("*By {author}*\n\n"));
    }
    out.push_str(&format!("> Clipped from <{url}>\n\n"));
    let mut body = article.markdown.clone();
    for (remote, local) in image_rewrites {
        body = body.replace(&format!("]({remote})"), &format!("]({local})"));
    }
    out.push_str(body.trim());
    out.push('\n');
    out
}

/// Download article images into `dir` (created if needed), capped.
/// Returns remote→filename rewrites for the ones that landed; a
/// failed image keeps its remote URL (never fails the clip).
pub fn download_images(article: &Article, dir: &Path) -> HashMap<String, String> {
    let mut rewrites = HashMap::new();
    let mut total = 0usize;
    for (index, url) in article.images.iter().take(MAX_IMAGES).enumerate() {
        if total >= MAX_IMAGES_TOTAL_BYTES {
            break;
        }
        let Ok(fetched) = fetch(url, MAX_IMAGE_BYTES) else {
            continue;
        };
        if !fetched.content_type.starts_with("image/") && image_ext(url, "").is_none() {
            continue;
        }
        total += fetched.body.len();
        let ext = image_ext(url, &fetched.content_type).unwrap_or("img");
        let stem = image_stem(url);
        let name = format!("clip-{}-{stem}.{ext}", index + 1);
        if std::fs::create_dir_all(dir).is_err() {
            break;
        }
        let path: PathBuf = dir.join(&name);
        if std::fs::write(&path, &fetched.body).is_ok() {
            rewrites.insert(url.clone(), name);
        }
    }
    rewrites
}

fn image_ext(url: &str, content_type: &str) -> Option<&'static str> {
    let ct = content_type.split(';').next().unwrap_or("").trim();
    match ct {
        "image/png" => return Some("png"),
        "image/jpeg" => return Some("jpg"),
        "image/gif" => return Some("gif"),
        "image/webp" => return Some("webp"),
        "image/svg+xml" => return Some("svg"),
        "image/avif" => return Some("avif"),
        _ => {}
    }
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let ext = path.rsplit('.').next()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("png"),
        "jpg" | "jpeg" => Some("jpg"),
        "gif" => Some("gif"),
        "webp" => Some("webp"),
        "svg" => Some("svg"),
        "avif" => Some("avif"),
        _ => None,
    }
}

fn image_stem(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let file = path.rsplit('/').next().unwrap_or("image");
    let stem = file.rsplit_once('.').map(|(stem, _)| stem).unwrap_or(file);
    let cleaned: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .take(40)
        .collect();
    let cleaned = cleaned.trim_matches('-');
    if cleaned.is_empty() {
        "image".to_string()
    } else {
        cleaned.to_string()
    }
}

/// The bookmarklet: sends the current page to the app through the
/// `mindvault://clip` URI handler. No localhost server is involved.
pub fn bookmarklet_js() -> &'static str {
    "javascript:void(location.href='mindvault://clip?url='+encodeURIComponent(location.href))"
}

// ---- HTML walking -----------------------------------------------------------

struct Walker {
    base: String,
    out: String,
    images: Vec<String>,
    list_depth: usize,
}

impl Walker {
    fn walk(&mut self, html: &str) {
        let mut rest = html;
        while let Some((tag, after)) = next_tag(rest) {
            let before = &rest[..rest.len() - after.len() - tag.raw_len];
            let _ = before; // text outside blocks is handled by block tags
            rest = after;
            if tag.closing {
                continue;
            }
            let name = tag.name.as_str();
            if DROP_TAGS.contains(&name) || looks_like_chrome(&tag.attrs) {
                if !tag.self_closing {
                    rest = skip_subtree(rest, name);
                }
                continue;
            }
            match name {
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    let (inner, tail) = take_subtree(rest, name);
                    let text = inline_markdown(inner, &self.base, &mut self.images);
                    if !text.trim().is_empty() {
                        let level = name[1..].parse::<usize>().unwrap_or(2);
                        self.out.push_str(&format!(
                            "\n\n{} {}\n\n",
                            "#".repeat(level),
                            text.trim()
                        ));
                    }
                    rest = tail;
                }
                "p" | "blockquote" | "figcaption" | "summary" => {
                    let (inner, tail) = take_subtree(rest, name);
                    let text = inline_markdown(inner, &self.base, &mut self.images);
                    if !text.trim().is_empty() {
                        if name == "blockquote" {
                            for line in text.trim().lines() {
                                self.out.push_str(&format!("\n> {line}"));
                            }
                            self.out.push_str("\n\n");
                        } else {
                            self.out.push_str(&format!("\n\n{}\n\n", text.trim()));
                        }
                    }
                    rest = tail;
                }
                "pre" => {
                    let (inner, tail) = take_subtree(rest, name);
                    let text = decode_entities(&strip_tags(inner));
                    self.out
                        .push_str(&format!("\n\n```\n{}\n```\n\n", text.trim_matches('\n')));
                    rest = tail;
                }
                "ul" | "ol" => {
                    let (inner, tail) = take_subtree(rest, name);
                    self.list(inner, name == "ol");
                    rest = tail;
                }
                "table" => {
                    let (inner, tail) = take_subtree(rest, name);
                    self.table(inner);
                    rest = tail;
                }
                "img" => {
                    if let Some(md) = image_markdown(&tag.attrs, &self.base, &mut self.images) {
                        self.out.push_str(&format!("\n\n{md}\n\n"));
                    }
                }
                "hr" => self.out.push_str("\n\n---\n\n"),
                "figure" | "div" | "section" | "article" | "main" | "li" | "body" | "html"
                | "span" | "a" | "strong" | "em" | "code" | "td" | "tr" => {
                    // Container: keep walking into it. (A stray inline
                    // tag at block level just falls through.)
                }
                _ => {}
            }
        }
    }

    fn list(&mut self, html: &str, ordered: bool) {
        self.list_depth += 1;
        let indent = "  ".repeat(self.list_depth - 1);
        let mut rest = html;
        let mut index = 0usize;
        while let Some((tag, after)) = next_tag(rest) {
            rest = after;
            if tag.closing || tag.name != "li" {
                if !tag.closing && DROP_TAGS.contains(&tag.name.as_str()) {
                    rest = skip_subtree(rest, &tag.name);
                }
                continue;
            }
            let (inner, tail) = take_subtree(rest, "li");
            // Nested lists render after the item's own text.
            let (own, nested) = split_nested_list(inner);
            let text = inline_markdown(own, &self.base, &mut self.images);
            index += 1;
            let marker = if ordered {
                format!("{index}.")
            } else {
                "-".to_string()
            };
            if !text.trim().is_empty() {
                self.out
                    .push_str(&format!("\n{indent}{marker} {}", text.trim()));
            }
            if let Some((kind, nested_html)) = nested {
                self.list(nested_html, kind);
            }
            rest = tail;
        }
        self.list_depth -= 1;
        if self.list_depth == 0 {
            self.out.push_str("\n\n");
        }
    }

    fn table(&mut self, html: &str) {
        let mut rows: Vec<Vec<String>> = Vec::new();
        let mut rest = html;
        while let Some((tag, after)) = next_tag(rest) {
            rest = after;
            if tag.closing || tag.name != "tr" {
                continue;
            }
            let (inner, tail) = take_subtree(rest, "tr");
            let mut cells = Vec::new();
            let mut cell_rest = inner;
            while let Some((cell_tag, cell_after)) = next_tag(cell_rest) {
                cell_rest = cell_after;
                if cell_tag.closing || (cell_tag.name != "td" && cell_tag.name != "th") {
                    continue;
                }
                let (cell_inner, cell_tail) = take_subtree(cell_rest, &cell_tag.name);
                let text = inline_markdown(cell_inner, &self.base, &mut self.images);
                cells.push(text.trim().replace('|', "\\|").replace('\n', " "));
                cell_rest = cell_tail;
            }
            if !cells.is_empty() {
                rows.push(cells);
            }
            rest = tail;
        }
        if rows.is_empty() {
            return;
        }
        let width = rows.iter().map(|row| row.len()).max().unwrap_or(0);
        self.out.push_str("\n\n");
        for (index, row) in rows.iter().enumerate() {
            let mut cells = row.clone();
            cells.resize(width, String::new());
            self.out.push_str(&format!("| {} |\n", cells.join(" | ")));
            if index == 0 {
                self.out
                    .push_str(&format!("|{}|\n", " --- |".repeat(width)));
            }
        }
        self.out.push('\n');
    }
}

fn split_nested_list(inner: &str) -> (&str, Option<(bool, &str)>) {
    let lower = inner.to_ascii_lowercase();
    for (needle, ordered) in [("<ul", false), ("<ol", true)] {
        if let Some(at) = lower.find(needle) {
            let name = if ordered { "ol" } else { "ul" };
            let after_open = match inner[at..].find('>') {
                Some(end) => at + end + 1,
                None => return (inner, None),
            };
            let (nested, _) = take_subtree(&inner[after_open..], name);
            // Leak-free trick: nested is a subslice of inner.
            return (&inner[..at], Some((ordered, nested)));
        }
    }
    (inner, None)
}

struct Tag {
    name: String,
    attrs: String,
    closing: bool,
    self_closing: bool,
    raw_len: usize,
}

/// Next tag in `html` and the remainder after it.
fn next_tag(html: &str) -> Option<(Tag, &str)> {
    let start = html.find('<')?;
    let rest = &html[start..];
    let end = rest.find('>')?;
    let raw = &rest[..=end];
    let inner = raw[1..raw.len() - 1].trim();
    if inner.starts_with('!') || inner.starts_with('?') {
        // Comment/doctype/PI: skip and continue.
        return next_tag(&rest[end + 1..]);
    }
    let (closing, inner) = match inner.strip_prefix('/') {
        Some(stripped) => (true, stripped.trim_start()),
        None => (false, inner),
    };
    let self_closing = inner.ends_with('/');
    let inner = inner.trim_end_matches('/').trim_end();
    let (name, attrs) = match inner.find(|c: char| c.is_whitespace()) {
        Some(at) => (&inner[..at], inner[at..].trim()),
        None => (inner, ""),
    };
    Some((
        Tag {
            name: name.to_ascii_lowercase(),
            attrs: attrs.to_string(),
            closing,
            self_closing,
            raw_len: end + 1,
        },
        &rest[end + 1..],
    ))
}

/// Content of the element whose open tag was just consumed, plus the
/// remainder after its close tag. Unclosed → rest is the content.
fn take_subtree<'a>(html: &'a str, name: &str) -> (&'a str, &'a str) {
    let mut depth = 1usize;
    let mut rest = html;
    let mut consumed = 0usize;
    while let Some((tag, after)) = next_tag(rest) {
        let tag_start = html.len() - rest.len() + (rest.len() - after.len() - tag.raw_len);
        if tag.name == name {
            if tag.closing {
                depth -= 1;
                if depth == 0 {
                    return (&html[..tag_start], after);
                }
            } else if !tag.self_closing {
                depth += 1;
            }
        }
        consumed = html.len() - after.len();
        rest = after;
    }
    let _ = consumed;
    (html, "")
}

fn skip_subtree<'a>(html: &'a str, name: &str) -> &'a str {
    take_subtree(html, name).1
}

fn looks_like_chrome(attrs: &str) -> bool {
    let lower = attrs.to_ascii_lowercase();
    let Some(marker) = attr_value(&lower, "class").or_else(|| attr_value(&lower, "id")) else {
        return false;
    };
    const SMELLS: &[&str] = &[
        "advert",
        "ads-",
        "-ads",
        "banner",
        "cookie",
        "newsletter",
        "subscribe",
        "share-",
        "social",
        "related",
        "recommend",
        "comment",
        "sidebar",
        "popup",
        "modal",
        "promo",
        "sponsor",
        "paywall",
        "breadcrumb",
        "pagination",
        "menu",
        "navbar",
        "toolbar",
    ];
    SMELLS.iter().any(|smell| marker.contains(smell))
}

fn attr_value(attrs: &str, name: &str) -> Option<String> {
    // Search case-insensitively, slice values from the original so
    // titles/URLs keep their case.
    let lower = attrs.to_ascii_lowercase();
    let mut offset = 0usize;
    loop {
        let at = lower[offset..].find(name)? + offset;
        let boundary_ok = at == 0
            || !lower[..at]
                .chars()
                .last()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if boundary_ok {
            let after = attrs[at + name.len()..].trim_start();
            if let Some(value) = after.strip_prefix('=') {
                let value = value.trim_start();
                if let Some(quoted) = value.strip_prefix('"') {
                    return quoted.split('"').next().map(str::to_string);
                }
                if let Some(quoted) = value.strip_prefix('\'') {
                    return quoted.split('\'').next().map(str::to_string);
                }
                return value
                    .split(|c: char| c.is_whitespace())
                    .next()
                    .map(str::to_string);
            }
        }
        offset = at + name.len();
    }
}

fn image_markdown(attrs: &str, base: &str, images: &mut Vec<String>) -> Option<String> {
    let src = attr_value(attrs, "src")
        .or_else(|| attr_value(attrs, "data-src"))
        .filter(|src| !src.starts_with("data:"));
    let src = resolve_url(base, &src?)?;
    let alt = attr_value(attrs, "alt").unwrap_or_default();
    if !images.contains(&src) {
        images.push(src.clone());
    }
    Some(format!(
        "![{}]({src})",
        decode_entities(&alt).replace(['[', ']'], "")
    ))
}

/// Inline HTML → markdown: links, images, emphasis, code, breaks.
fn inline_markdown(html: &str, base: &str, images: &mut Vec<String>) -> String {
    let mut out = String::new();
    let mut rest = html;
    loop {
        let Some(start) = rest.find('<') else {
            out.push_str(&decode_entities(rest));
            break;
        };
        out.push_str(&decode_entities(&rest[..start]));
        let Some((tag, after)) = next_tag(&rest[start..]) else {
            break;
        };
        rest = after;
        if tag.closing {
            continue;
        }
        match tag.name.as_str() {
            "br" => out.push('\n'),
            "strong" | "b" => {
                let (inner, tail) = take_subtree(rest, &tag.name);
                let text = inline_markdown(inner, base, images);
                if !text.trim().is_empty() {
                    out.push_str(&format!("**{}**", text.trim()));
                }
                rest = tail;
            }
            "em" | "i" => {
                let (inner, tail) = take_subtree(rest, &tag.name);
                let text = inline_markdown(inner, base, images);
                if !text.trim().is_empty() {
                    out.push_str(&format!("*{}*", text.trim()));
                }
                rest = tail;
            }
            "code" => {
                let (inner, tail) = take_subtree(rest, "code");
                let text = decode_entities(&strip_tags(inner));
                out.push_str(&format!("`{}`", text.trim()));
                rest = tail;
            }
            "a" => {
                let (inner, tail) = take_subtree(rest, "a");
                let text = inline_markdown(inner, base, images);
                match attr_value(&tag.attrs, "href").and_then(|href| resolve_url(base, &href)) {
                    Some(url) if !text.trim().is_empty() => {
                        out.push_str(&format!("[{}]({url})", text.trim()))
                    }
                    _ => out.push_str(text.trim()),
                }
                rest = tail;
            }
            "img" => {
                if let Some(md) = image_markdown(&tag.attrs, base, images) {
                    out.push_str(&md);
                }
            }
            name if DROP_TAGS.contains(&name) && !tag.self_closing => {
                rest = skip_subtree(rest, name);
            }
            _ => {}
        }
    }
    normalize_space(&out)
}

fn normalize_space(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_space = false;
    for ch in text.chars() {
        if ch == '\n' {
            out.push('\n');
            last_space = true;
        } else if ch.is_whitespace() {
            if !last_space && !out.is_empty() {
                out.push(' ');
            }
            last_space = true;
        } else {
            out.push(ch);
            last_space = false;
        }
    }
    out.trim().to_string()
}

fn strip_tags(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    loop {
        let Some(start) = rest.find('<') else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..start]);
        match next_tag(&rest[start..]) {
            Some((_, after)) => rest = after,
            None => break,
        }
    }
    out
}

fn visible_text(html: &str) -> String {
    let mut cleaned = html.to_string();
    for tag in DROP_TAGS {
        loop {
            let lower = cleaned.to_ascii_lowercase();
            let Some(at) = lower.find(&format!("<{tag}")) else {
                break;
            };
            let Some(open_end) = cleaned[at..].find('>') else {
                break;
            };
            let after = &cleaned[at + open_end + 1..];
            let tail = skip_subtree(after, tag);
            let tail_at = cleaned.len() - tail.len();
            cleaned = format!("{}{}", &cleaned[..at], &cleaned[tail_at..]);
        }
    }
    decode_entities(&strip_tags(&cleaned))
}

fn strip_comments(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(at) = rest.find("<!--") {
        out.push_str(&rest[..at]);
        match rest[at..].find("-->") {
            Some(end) => rest = &rest[at + end + 3..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// Largest `<article>` or `<main>` body, if it holds a decent share
/// of the page text.
fn main_scope(html: &str) -> Option<&str> {
    let mut best: Option<&str> = None;
    for name in ["article", "main"] {
        let mut rest = html;
        while let Some((tag, after)) = next_tag(rest) {
            rest = after;
            if tag.closing || tag.name != name || looks_like_chrome(&tag.attrs) {
                continue;
            }
            let (inner, tail) = take_subtree(rest, name);
            if best.is_none_or(|current| inner.len() > current.len()) {
                best = Some(inner);
            }
            rest = tail;
        }
    }
    best.filter(|scope| scope.len() > 200)
}

fn meta(html: &str, key: &str) -> Option<String> {
    let mut rest = html;
    while let Some((tag, after)) = next_tag(rest) {
        rest = after;
        if tag.name != "meta" {
            continue;
        }
        let named = attr_value(&tag.attrs, "property")
            .or_else(|| attr_value(&tag.attrs, "name"))
            .unwrap_or_default();
        if named.eq_ignore_ascii_case(key) {
            return attr_value(&tag.attrs, "content").filter(|v| !v.trim().is_empty());
        }
    }
    None
}

fn tag_text(html: &str, name: &str) -> Option<String> {
    let mut rest = html;
    while let Some((tag, after)) = next_tag(rest) {
        rest = after;
        if !tag.closing && tag.name == name {
            let (inner, _) = take_subtree(rest, name);
            let text = decode_entities(&strip_tags(inner));
            let text = text.trim().to_string();
            return (!text.is_empty()).then_some(text);
        }
    }
    None
}

fn first_heading(markdown: &str) -> Option<String> {
    markdown.lines().find_map(|line| {
        line.strip_prefix("# ")
            .map(|heading| heading.trim().to_string())
            .filter(|heading| !heading.is_empty())
    })
}

fn collapse_blank_lines(text: &str) -> String {
    let mut out = String::new();
    let mut blanks = 0;
    for line in text.lines() {
        if line.trim().is_empty() {
            blanks += 1;
            if blanks <= 1 && !out.is_empty() {
                out.push('\n');
            }
        } else {
            blanks = 0;
            out.push_str(line.trim_end());
            out.push('\n');
        }
    }
    out.trim().to_string()
}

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
            "amp" => Some("&".to_string()),
            "lt" => Some("<".to_string()),
            "gt" => Some(">".to_string()),
            "quot" => Some("\"".to_string()),
            "apos" | "#39" => Some("'".to_string()),
            "nbsp" => Some(" ".to_string()),
            "mdash" => Some("—".to_string()),
            "ndash" => Some("–".to_string()),
            "hellip" => Some("…".to_string()),
            "copy" => Some("©".to_string()),
            _ => entity
                .strip_prefix("#x")
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .or_else(|| entity.strip_prefix('#').and_then(|dec| dec.parse().ok()))
                .and_then(char::from_u32)
                .map(|ch| ch.to_string()),
        };
        match decoded {
            Some(value) => {
                out.push_str(&value);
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn validate_url_accepts_and_normalizes() {
        assert_eq!(
            validate_url("example.com/post").unwrap(),
            "https://example.com/post"
        );
        assert_eq!(
            validate_url("http://Example.COM:8080/a?b=1#frag").unwrap(),
            "http://example.com:8080/a?b=1"
        );
        assert!(validate_url("file:///etc/passwd").is_err());
        assert!(validate_url("javascript:alert(1)").is_err());
        assert!(validate_url("https://user:pass@example.com/").is_err());
        assert!(validate_url("https://localhost/admin").is_err());
        assert!(validate_url("https://printer.local/").is_err());
        assert!(validate_url("").is_err());
        assert!(validate_url("https://exa mple.com/").is_err());
    }

    #[test]
    fn ssrf_blocks_non_public_addresses() {
        for ip in [
            "127.0.0.1",
            "10.0.0.5",
            "172.16.1.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "224.0.0.1",
            "192.0.2.1",
            "198.18.0.1",
            "::1",
            "fe80::1",
            "fd00::1",
            "fc00::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "2001:db8::1",
        ] {
            assert!(!ip_is_public(ip.parse().unwrap()), "{ip} must be blocked");
        }
        for ip in [
            "93.184.216.34",
            "8.8.8.8",
            "2606:2800:220:1:248:1893:25c8:1946",
        ] {
            assert!(ip_is_public(ip.parse().unwrap()), "{ip} must be allowed");
        }
    }

    #[test]
    fn ssrf_dns_answers_all_must_be_public() {
        let parsed = parse_url("https://evil.example.com/").unwrap();
        // One public + one private answer (rebinding shape) refuses.
        let mixed = resolve_public(&parsed, |_, _| {
            Ok(vec![
                "93.184.216.34".parse().unwrap(),
                "127.0.0.1".parse().unwrap(),
            ])
        });
        assert!(mixed.is_err());
        let ok = resolve_public(&parsed, |_, _| Ok(vec!["93.184.216.34".parse().unwrap()]));
        assert!(ok.is_ok());
        // Literal private IP never reaches DNS.
        let literal = parse_url("http://169.254.169.254/latest/meta-data/").unwrap();
        assert!(resolve_public(&literal, |_, _| panic!("no DNS for literals")).is_err());
    }

    #[test]
    fn curl_args_pin_dns_and_refuse_redirects() {
        let parsed = parse_url("https://example.com/post").unwrap();
        let args = curl_args(
            &parsed,
            "93.184.216.34".parse().unwrap(),
            MAX_PAGE_BYTES,
            "https://example.com/post",
        );
        let joined = args.join(" ");
        assert!(joined.contains("--resolve example.com:443:93.184.216.34"));
        assert!(joined.contains("--max-redirs 0"));
        assert!(!args.iter().any(|a| a == "-L"));
        assert!(joined.contains("--proto =http,https"));
    }

    const FIXTURE: &str = r#"<!DOCTYPE html><html><head>
        <title>Fallback Title</title>
        <meta property="og:title" content="The &amp; Article">
        <meta name="author" content="Jane Doe">
        <meta property="og:site_name" content="Example News">
        <script>track()</script></head><body>
        <header><p>Site chrome</p></header>
        <nav><a href="/home">Home</a></nav>
        <article>
          <h1>The Article</h1>
          <p>First <strong>bold</strong> and <a href="/other">a link</a> &amp; more.</p>
          <div class="share-buttons"><p>Share this</p></div>
          <div class="ad-banner"><p>Buy stuff</p></div>
          <ul><li>One</li><li>Two<ul><li>Nested</li></ul></li></ul>
          <blockquote><p>Quoted words</p></blockquote>
          <pre><code>fn main() {}</code></pre>
          <p><img src="/img/cat.png" alt="A cat"></p>
          <table><tr><th>A</th><th>B</th></tr><tr><td>1</td><td>2</td></tr></table>
        </article>
        <aside><p>Related stories</p></aside>
        <footer><p>Copyright</p></footer>
        </body></html>"#;

    #[test]
    fn extraction_strips_chrome_and_converts_markdown() {
        let article = extract("https://example.com/post", FIXTURE);
        assert_eq!(article.title, "The & Article");
        assert_eq!(article.author.as_deref(), Some("Jane Doe"));
        assert_eq!(article.site.as_deref(), Some("Example News"));
        let md = &article.markdown;
        assert!(md.contains("# The Article"), "{md}");
        assert!(md.contains("First **bold** and [a link](https://example.com/other) & more."));
        assert!(md.contains("- One"));
        assert!(md.contains("  - Nested"));
        assert!(md.contains("> Quoted words"));
        assert!(md.contains("```\nfn main() {}\n```"));
        assert!(md.contains("![A cat](https://example.com/img/cat.png)"));
        assert!(md.contains("| A | B |"));
        assert!(md.contains("| --- | --- |"));
        for chrome in [
            "Site chrome",
            "Home",
            "Share this",
            "Buy stuff",
            "Related",
            "Copyright",
        ] {
            assert!(!md.contains(chrome), "chrome leaked: {chrome}\n{md}");
        }
        assert_eq!(article.images, vec!["https://example.com/img/cat.png"]);
    }

    #[test]
    fn clip_markdown_has_frontmatter_and_rewrites_images() {
        let article = extract("https://example.com/post", FIXTURE);
        let rewrites = HashMap::from([(
            "https://example.com/img/cat.png".to_string(),
            "attachments/clip-1-cat.png".to_string(),
        )]);
        let note = clip_markdown(
            &article,
            "https://example.com/post",
            "2026-12-26",
            &rewrites,
        );
        assert!(
            note.starts_with("---\ntitle: \"The & Article\"\nsource: \"https://example.com/post\"")
        );
        assert!(note.contains("author: \"Jane Doe\""));
        assert!(note.contains("clipped: 2026-12-26"));
        assert!(note.contains("tags: [clipping]"));
        assert!(note.contains("](attachments/clip-1-cat.png)"));
        assert!(!note.contains("](https://example.com/img/cat.png)"));
    }

    #[test]
    fn redirect_resolution() {
        assert_eq!(
            resolve_redirect("https://example.com/a/b", "/c").unwrap(),
            "https://example.com/c"
        );
        assert_eq!(
            resolve_redirect("https://example.com/a/b", "c").unwrap(),
            "https://example.com/a/c"
        );
        assert_eq!(
            resolve_redirect("https://example.com/a", "//other.com/x").unwrap(),
            "https://other.com/x"
        );
        assert!(resolve_redirect("https://example.com/a", "file:///etc/passwd").is_err());
    }

    #[test]
    fn bookmarklet_uses_uri_handler_not_localhost() {
        assert!(bookmarklet_js().contains("mindvault://clip?url="));
        assert!(!bookmarklet_js().contains("localhost"));
    }
}
