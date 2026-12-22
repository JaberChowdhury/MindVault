//! Mobile companion (Wave 12): an honest PWA, not a native app.
//!
//! GPUI has no production mobile story for MindVault today (see
//! `context/mobile.md`): upstream iOS is experimental, there is no
//! upstream Android backend, and the third-party `gpui-mobile` port
//! targets the crates.io GPUI 0.3 line — not the vendored Bezel fork
//! this app builds against. So the companion is a small HTTP server
//! (std-only, no new dependencies) that serves a responsive,
//! installable PWA over the LAN:
//!
//! * `GET /` — the PWA shell (no vault data; safe unauthenticated).
//! * `GET /manifest.webmanifest`, `GET /sw.js`, `GET /icon.svg` —
//!   installability + offline shell cache.
//! * `GET /api/notes?q=` — list/search notes (title, path, excerpt).
//! * `GET /api/note?path=` — read one note (vault-relative `.md`).
//! * `POST /api/capture` — `{"title": "...", "text": "..."}` writes a
//!   new note under `Inbox/` via [`crate::save::atomic_write`]. The
//!   desktop app's existing vault watcher picks the file up exactly
//!   like any external edit — that is the whole "sync" story: the
//!   vault files on disk are the source of truth, there is no cloud.
//!
//! Every `/api/*` route requires the pairing token
//! (`Authorization: Bearer <token>` or `?token=`), compared in
//! constant time. The transport is plain HTTP: LAN / Tailscale only,
//! never expose the port to the internet (documented in the CLI help
//! and `context/mobile.md`).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use crate::save;
use crate::vault_index::VaultIndex;

/// Default port for `mindvault mobile`.
pub const DEFAULT_PORT: u16 = 8787;
/// Header block cap; anything larger is not a phone browser.
const MAX_HEADER_BYTES: usize = 16 * 1024;
/// Request body cap (a capture is a note, not an upload).
const MAX_BODY_BYTES: usize = 256 * 1024;
/// Notes returned by one list/search response.
const MAX_RESULTS: usize = 200;

/// Server configuration: which vault, and the pairing token.
#[derive(Clone, Debug)]
pub struct MobileConfig {
    pub vault: PathBuf,
    pub token: String,
}

/// Generate a pairing token from the OS RNG (`/dev/urandom` on Unix;
/// a time/pid mix elsewhere — the token only gates a LAN port, and
/// the user can always pass `--token` explicitly).
pub fn generate_token() -> String {
    let mut bytes = [0u8; 16];
    let filled = std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .is_ok();
    if !filled {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
            ^ (u128::from(std::process::id()) << 64);
        bytes.copy_from_slice(&seed.to_le_bytes());
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Bind and serve forever (the CLI path). Prints nothing; the caller
/// announces the URL/token first.
pub fn serve(listener: TcpListener, config: MobileConfig) -> std::io::Result<()> {
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                // Detached by design; connection errors are logged
                // inside handle_connection's caller below.
                drop(spawn_connection(stream, config.clone()));
            }
            Err(error) => {
                crate::diagnostics::warn("accepting mobile companion connection", &error);
                continue;
            }
        }
    }
    Ok(())
}

/// Serve exactly `count` connections, then return (tests).
pub fn serve_n(listener: TcpListener, config: MobileConfig, count: usize) {
    let mut handles = Vec::new();
    for _ in 0..count {
        match listener.accept() {
            Ok((stream, _)) => handles.push(spawn_connection(stream, config.clone())),
            Err(_) => break,
        }
    }
    for handle in handles {
        let _ = handle.join();
    }
}

fn spawn_connection(stream: TcpStream, config: MobileConfig) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        if let Err(error) = handle_connection(stream, &config) {
            crate::diagnostics::warn("mobile companion connection", &error);
        }
    })
}

// ---- HTTP plumbing --------------------------------------------------------

struct Request {
    method: String,
    /// Path without query string, percent-decoded.
    path: String,
    query: Vec<(String, String)>,
    authorization: Option<String>,
    body: Vec<u8>,
}

impl Request {
    fn query_get(&self, key: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
}

fn handle_connection(mut stream: TcpStream, config: &MobileConfig) -> std::io::Result<()> {
    crate::diagnostics::warn_on_err(
        "setting mobile read timeout",
        stream.set_read_timeout(Some(Duration::from_secs(10))),
    );
    crate::diagnostics::warn_on_err(
        "setting mobile write timeout",
        stream.set_write_timeout(Some(Duration::from_secs(10))),
    );
    let request = match read_request(&stream) {
        Ok(Some(request)) => request,
        Ok(None) => return Ok(()),
        Err(status) => {
            return write_response(&mut stream, status, "text/plain", status_text(status));
        }
    };
    let (status, content_type, body) = route(&request, config);
    write_response(&mut stream, status, content_type, &body)
}

/// Parse one HTTP/1.1 request. `Err(status)` for malformed/oversized.
fn read_request(stream: &TcpStream) -> Result<Option<Request>, u16> {
    let mut reader = BufReader::new(stream.try_clone().map_err(|_| 500u16)?);
    let mut header_bytes = 0usize;
    let mut read_line = |reader: &mut BufReader<TcpStream>| -> Result<Option<String>, u16> {
        let mut line = String::new();
        let n = reader.read_line(&mut line).map_err(|_| 400u16)?;
        header_bytes += n;
        if header_bytes > MAX_HEADER_BYTES {
            return Err(431);
        }
        if n == 0 {
            return Ok(None);
        }
        Ok(Some(line.trim_end_matches(['\r', '\n']).to_string()))
    };
    let Some(request_line) = read_line(&mut reader)? else {
        return Ok(None);
    };
    let mut parts = request_line.split_whitespace();
    let (Some(method), Some(target)) = (parts.next(), parts.next()) else {
        return Err(400);
    };
    let method = method.to_string();
    let target = target.to_string();
    let mut authorization = None;
    let mut content_length = 0usize;
    loop {
        let Some(line) = read_line(&mut reader)? else {
            return Err(400);
        };
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            match name.trim().to_ascii_lowercase().as_str() {
                "authorization" => authorization = Some(value.trim().to_string()),
                "content-length" => {
                    content_length = value.trim().parse().map_err(|_| 400u16)?;
                }
                _ => {}
            }
        }
    }
    if content_length > MAX_BODY_BYTES {
        return Err(413);
    }
    let mut body = vec![0u8; content_length];
    reader.read_exact(&mut body).map_err(|_| 400u16)?;
    let (raw_path, raw_query) = match target.split_once('?') {
        Some((path, query)) => (path, query),
        None => (target.as_str(), ""),
    };
    let query = raw_query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| match pair.split_once('=') {
            Some((k, v)) => (percent_decode(k), percent_decode(v)),
            None => (percent_decode(pair), String::new()),
        })
        .collect();
    Ok(Some(Request {
        method,
        path: percent_decode(raw_path),
        query,
        authorization,
        body,
    }))
}

fn status_text(status: u16) -> &'static str {
    match status {
        200 => "200 OK",
        201 => "201 Created",
        400 => "400 Bad Request",
        401 => "401 Unauthorized",
        404 => "404 Not Found",
        405 => "405 Method Not Allowed",
        413 => "413 Payload Too Large",
        431 => "431 Request Header Fields Too Large",
        _ => "500 Internal Server Error",
    }
}

fn write_response(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &str,
) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        status_text(status),
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body.as_bytes())?;
    stream.flush()
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = |b: u8| -> Option<u8> {
                    match b {
                        b'0'..=b'9' => Some(b - b'0'),
                        b'a'..=b'f' => Some(b - b'a' + 10),
                        b'A'..=b'F' => Some(b - b'A' + 10),
                        _ => None,
                    }
                };
                match (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                    (Some(hi), Some(lo)) => {
                        out.push(hi * 16 + lo);
                        i += 3;
                    }
                    _ => {
                        out.push(bytes[i]);
                        i += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Constant-time token comparison (lengths may differ; still walk
/// the longer input so timing does not leak the match prefix).
fn token_matches(provided: &str, expected: &str) -> bool {
    let (a, b) = (provided.as_bytes(), expected.as_bytes());
    let mut diff = (a.len() ^ b.len()) as u32;
    for i in 0..a.len().max(b.len()) {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        diff |= u32::from(x ^ y);
    }
    diff == 0 && !expected.is_empty()
}

fn authorized(request: &Request, config: &MobileConfig) -> bool {
    if let Some(header) = &request.authorization
        && let Some(token) = header.strip_prefix("Bearer ")
        && token_matches(token.trim(), &config.token)
    {
        return true;
    }
    match request.query_get("token") {
        Some(token) => token_matches(token, &config.token),
        None => false,
    }
}

// ---- routes ---------------------------------------------------------------

fn json_error(status: u16, message: &str) -> (u16, &'static str, String) {
    (
        status,
        "application/json",
        serde_json::json!({ "error": message }).to_string(),
    )
}

fn route(request: &Request, config: &MobileConfig) -> (u16, &'static str, String) {
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/" | "/index.html") => (200, "text/html; charset=utf-8", PWA_HTML.to_string()),
        ("GET", "/manifest.webmanifest") => {
            (200, "application/manifest+json", MANIFEST.to_string())
        }
        ("GET", "/sw.js") => (200, "text/javascript", SERVICE_WORKER.to_string()),
        ("GET", "/icon.svg") => (200, "image/svg+xml", ICON_SVG.to_string()),
        ("GET", "/api/notes") if authorized(request, config) => api_notes(request, config),
        ("GET", "/api/note") if authorized(request, config) => api_note(request, config),
        ("POST", "/api/capture") if authorized(request, config) => api_capture(request, config),
        (_, path) if path.starts_with("/api/") => {
            if authorized(request, config) {
                json_error(404, "unknown api route")
            } else {
                json_error(401, "missing or wrong pairing token")
            }
        }
        ("GET", _) => json_error(404, "not found"),
        _ => json_error(405, "method not allowed"),
    }
}

/// Vault-relative path with `/` separators.
fn relative(vault: &Path, path: &Path) -> String {
    path.strip_prefix(vault)
        .map(|rest| rest.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| path.to_string_lossy().into_owned())
}

fn excerpt(body: &str) -> String {
    let mut text = String::new();
    for line in body.lines() {
        let line = line.trim().trim_start_matches('#').trim();
        if line.is_empty() {
            continue;
        }
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(line);
        if text.chars().count() >= 140 {
            break;
        }
    }
    text.chars().take(140).collect()
}

fn api_notes(request: &Request, config: &MobileConfig) -> (u16, &'static str, String) {
    // Rebuilt per request: always fresh (captures and desktop edits
    // show up immediately) and simple. Fine for a LAN companion;
    // a shared long-lived index is future work (context/mobile.md).
    let index = VaultIndex::build(&config.vault);
    let query = request.query_get("q").unwrap_or("").trim().to_string();
    let paths: Vec<PathBuf> = if query.is_empty() {
        let mut all = index.paths();
        all.sort();
        all
    } else {
        index.search(&query)
    };
    let notes: Vec<serde_json::Value> = paths
        .iter()
        .take(MAX_RESULTS)
        .filter_map(|path| index.get(path))
        .map(|note| {
            serde_json::json!({
                "path": relative(&config.vault, &note.path),
                "title": note.title,
                "excerpt": excerpt(&note.body),
                "tags": note.tags,
            })
        })
        .collect();
    (
        200,
        "application/json",
        serde_json::json!({ "notes": notes, "total": paths.len() }).to_string(),
    )
}

/// Resolve a client-supplied vault-relative path, refusing anything
/// that escapes the vault (absolute paths, `..`, symlinks out) or
/// is not a markdown note.
fn resolve_note_path(vault: &Path, raw: &str) -> Option<PathBuf> {
    let rel = Path::new(raw);
    if rel.is_absolute()
        || rel.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
        || rel.extension().is_none_or(|ext| ext != "md")
    {
        return None;
    }
    let canonical_vault = std::fs::canonicalize(vault).ok()?;
    let canonical = std::fs::canonicalize(vault.join(rel)).ok()?;
    canonical.starts_with(&canonical_vault).then_some(canonical)
}

fn api_note(request: &Request, config: &MobileConfig) -> (u16, &'static str, String) {
    let Some(raw) = request.query_get("path") else {
        return json_error(400, "path query parameter required");
    };
    let Some(path) = resolve_note_path(&config.vault, raw) else {
        return json_error(404, "note not found");
    };
    match std::fs::read_to_string(&path) {
        Ok(content) => {
            let title = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default();
            (
                200,
                "application/json",
                serde_json::json!({
                    "path": relative(&config.vault, &path),
                    "title": title,
                    "content": content,
                })
                .to_string(),
            )
        }
        Err(_) => json_error(404, "note not found"),
    }
}

/// Filesystem-safe slug for a capture title (keeps unicode letters).
fn slugify(title: &str) -> String {
    let mut slug = String::new();
    for ch in title.chars() {
        if ch.is_alphanumeric() || ch == '-' || ch == '_' {
            slug.push(ch);
        } else if ch.is_whitespace() && !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
        if slug.chars().count() >= 60 {
            break;
        }
    }
    let slug = slug.trim_matches('-').to_string();
    if slug.is_empty() {
        "capture".to_string()
    } else {
        slug
    }
}

fn api_capture(request: &Request, config: &MobileConfig) -> (u16, &'static str, String) {
    let payload: serde_json::Value = match serde_json::from_slice(&request.body) {
        Ok(value) => value,
        Err(_) => return json_error(400, "body must be JSON {title, text}"),
    };
    let text = payload
        .get("text")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if text.is_empty() {
        return json_error(400, "text is required");
    }
    let title = payload
        .get("title")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .unwrap_or("Capture")
        .to_string();
    let now = chrono::Local::now();
    let inbox = config.vault.join("Inbox");
    if let Err(error) = std::fs::create_dir_all(&inbox) {
        return json_error(500, &format!("could not create Inbox/: {error}"));
    }
    // Unique name: slug + timestamp, suffixed until free. Never
    // overwrite an existing note.
    let stamp = now.format("%Y-%m-%d-%H%M%S");
    let base = format!("{}-{stamp}", slugify(&title));
    let mut path = inbox.join(format!("{base}.md"));
    let mut suffix = 2;
    while path.exists() {
        path = inbox.join(format!("{base}-{suffix}.md"));
        suffix += 1;
    }
    let contents = format!(
        "---\ncaptured: {}\nsource: mobile\n---\n# {title}\n\n{text}\n",
        now.format("%Y-%m-%dT%H:%M:%S")
    );
    match save::atomic_write(&path, &contents) {
        Ok(()) => (
            201,
            "application/json",
            serde_json::json!({ "path": relative(&config.vault, &path) }).to_string(),
        ),
        Err(error) => json_error(500, &format!("could not write capture: {error}")),
    }
}

// ---- PWA assets -----------------------------------------------------------

const MANIFEST: &str = r##"{
  "name": "MindVault",
  "short_name": "MindVault",
  "description": "Read, search and capture notes in your MindVault vault.",
  "start_url": "/",
  "display": "standalone",
  "background_color": "#101014",
  "theme_color": "#101014",
  "icons": [{ "src": "/icon.svg", "sizes": "any", "type": "image/svg+xml", "purpose": "any" }]
}"##;

const ICON_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><rect width="100" height="100" rx="22" fill="#7c5cff"/><path d="M28 72V30l22 26 22-26v42" stroke="#fff" stroke-width="9" fill="none" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

/// Offline shell only: API responses are never cached (the vault on
/// the desktop is the source of truth; stale notes would lie).
const SERVICE_WORKER: &str = r#"
const CACHE = "mindvault-shell-v1";
self.addEventListener("install", (e) => {
  e.waitUntil(caches.open(CACHE).then((c) => c.addAll(["/", "/manifest.webmanifest", "/icon.svg"])));
  self.skipWaiting();
});
self.addEventListener("activate", (e) => e.waitUntil(clients.claim()));
self.addEventListener("fetch", (e) => {
  const url = new URL(e.request.url);
  if (url.pathname.startsWith("/api/")) return; // network only
  e.respondWith(fetch(e.request).catch(() => caches.match(e.request)));
});
"#;

const PWA_HTML: &str = r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
<meta name="theme-color" content="#101014">
<title>MindVault</title>
<link rel="manifest" href="/manifest.webmanifest">
<link rel="icon" href="/icon.svg">
<style>
  :root { color-scheme: dark; --bg:#101014; --card:#1a1a21; --line:#2a2a34; --text:#eceaf4; --muted:#9a97ad; --accent:#7c5cff; }
  * { box-sizing:border-box; -webkit-tap-highlight-color:transparent; }
  body { margin:0; background:var(--bg); color:var(--text); font:16px/1.45 -apple-system,system-ui,"Segoe UI",Roboto,sans-serif; }
  header { position:sticky; top:0; background:rgba(16,16,20,.92); backdrop-filter:blur(8px); padding:14px 16px 10px; border-bottom:1px solid var(--line); }
  h1 { font-size:20px; margin:0 0 10px; display:flex; align-items:center; gap:8px; }
  h1 img { width:26px; height:26px; border-radius:6px; }
  input, textarea { width:100%; background:var(--card); border:1px solid var(--line); border-radius:12px; color:var(--text); padding:12px 14px; font:inherit; }
  main { padding:12px 16px 96px; max-width:720px; margin:0 auto; }
  .note { display:block; width:100%; text-align:left; background:var(--card); border:1px solid var(--line); border-radius:14px; padding:14px; margin:0 0 10px; color:inherit; font:inherit; cursor:pointer; }
  .note b { display:block; font-size:16px; margin-bottom:2px; }
  .note span { color:var(--muted); font-size:13px; display:block; }
  .note p { margin:6px 0 0; color:var(--muted); font-size:14px; }
  #reader { white-space:pre-wrap; word-break:break-word; background:var(--card); border:1px solid var(--line); border-radius:14px; padding:16px; }
  .bar { position:fixed; left:0; right:0; bottom:0; padding:12px 16px calc(12px + env(safe-area-inset-bottom)); background:rgba(16,16,20,.94); border-top:1px solid var(--line); display:flex; gap:10px; }
  button.primary { flex:1; background:var(--accent); color:#fff; border:0; border-radius:12px; padding:14px; font:inherit; font-weight:600; cursor:pointer; }
  button.ghost { background:var(--card); color:var(--text); border:1px solid var(--line); border-radius:12px; padding:14px 18px; font:inherit; cursor:pointer; }
  #status { color:var(--muted); font-size:14px; padding:8px 2px; min-height:20px; }
  .hidden { display:none; }
</style>
</head>
<body>
<header>
  <h1><img src="/icon.svg" alt="">MindVault</h1>
  <input id="search" type="search" placeholder="Search notes…" autocomplete="off">
</header>
<main>
  <div id="status"></div>
  <section id="list"></section>
  <section id="readerWrap" class="hidden">
    <button class="ghost" id="back">← All notes</button>
    <h2 id="readerTitle"></h2>
    <div id="reader"></div>
  </section>
  <section id="captureWrap" class="hidden">
    <h2>Capture</h2>
    <input id="capTitle" placeholder="Title (optional)" style="margin-bottom:10px">
    <textarea id="capText" rows="8" placeholder="Write it down… it lands in Inbox/ in your vault."></textarea>
  </section>
</main>
<div class="bar">
  <button class="ghost" id="browseBtn">Notes</button>
  <button class="primary" id="captureBtn">＋ Capture</button>
</div>
<script>
const $ = (id) => document.getElementById(id);
const params = new URLSearchParams(location.search);
if (params.get("token")) {
  localStorage.setItem("mv-token", params.get("token"));
  history.replaceState(null, "", location.pathname);
}
const token = () => localStorage.getItem("mv-token") || "";
async function api(path, options = {}) {
  const res = await fetch(path, { ...options, headers: { "Authorization": "Bearer " + token(), "Content-Type": "application/json" } });
  if (res.status === 401) { $("status").textContent = "Not paired — open the link with ?token=… printed by `mindvault mobile`."; throw new Error("401"); }
  if (!res.ok) throw new Error(String(res.status));
  return res.json();
}
function show(view) {
  for (const id of ["list", "readerWrap", "captureWrap"]) $(id).classList.toggle("hidden", id !== view);
  $("captureBtn").textContent = view === "captureWrap" ? "Save to Inbox" : "＋ Capture";
}
async function load(q = "") {
  show("list");
  try {
    const data = await api("/api/notes?q=" + encodeURIComponent(q));
    $("status").textContent = data.total + (data.total === 1 ? " note" : " notes");
    $("list").innerHTML = "";
    for (const note of data.notes) {
      const el = document.createElement("button");
      el.className = "note";
      const b = document.createElement("b"); b.textContent = note.title;
      const s = document.createElement("span"); s.textContent = note.path;
      const p = document.createElement("p"); p.textContent = note.excerpt;
      el.append(b, s, p);
      el.onclick = () => open(note.path);
      $("list").append(el);
    }
  } catch (e) { if (e.message !== "401") $("status").textContent = "Could not reach MindVault on your computer."; }
}
async function open(path) {
  const note = await api("/api/note?path=" + encodeURIComponent(path));
  $("readerTitle").textContent = note.title;
  $("reader").textContent = note.content;
  show("readerWrap");
}
let timer;
$("search").addEventListener("input", (e) => { clearTimeout(timer); timer = setTimeout(() => load(e.target.value), 200); });
$("back").onclick = () => load($("search").value);
$("browseBtn").onclick = () => load($("search").value);
$("captureBtn").onclick = async () => {
  if ($("captureWrap").classList.contains("hidden")) { show("captureWrap"); $("capText").focus(); return; }
  const text = $("capText").value.trim();
  if (!text) { $("status").textContent = "Write something first."; return; }
  const saved = await api("/api/capture", { method: "POST", body: JSON.stringify({ title: $("capTitle").value, text }) });
  $("capTitle").value = ""; $("capText").value = "";
  await load("");
  $("status").textContent = "Saved to " + saved.path;
};
if ("serviceWorker" in navigator) navigator.serviceWorker.register("/sw.js");
load("");
</script>
</body>
</html>
"##;

// ---- tests ------------------------------------------------------------------

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "mindvault-mobile-test-{label}-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::SeqCst)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn write(&self, relative: &str, contents: &str) {
            let path = self.0.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, contents).unwrap();
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Start a server answering `count` requests; returns its port.
    fn start(vault: &Path, count: usize) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let config = MobileConfig {
            vault: vault.to_path_buf(),
            token: "test-token".to_string(),
        };
        std::thread::spawn(move || serve_n(listener, config, count));
        port
    }

    fn request(port: u16, raw: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.write_all(raw.as_bytes()).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    }

    fn seeded() -> TempDir {
        let vault = TempDir::new("vault");
        vault.write(
            "Release plan.md",
            "# Release plan\n\nShip the mobile companion.\n",
        );
        vault.write("Ideas/Gardening.md", "# Gardening\n\nTomatoes in spring.\n");
        vault
    }

    #[test]
    fn shell_and_pwa_assets_are_public_but_api_needs_token() {
        let vault = seeded();
        let port = start(&vault.0, 5);
        let shell = request(port, "GET / HTTP/1.1\r\nHost: x\r\n\r\n");
        assert!(shell.contains("200 OK"), "{shell}");
        assert!(shell.contains("manifest.webmanifest"));
        assert!(
            !shell.contains("Release plan"),
            "shell must not leak vault data"
        );
        assert!(request(port, "GET /manifest.webmanifest HTTP/1.1\r\n\r\n").contains("standalone"));
        assert!(request(port, "GET /sw.js HTTP/1.1\r\n\r\n").contains("/api/"));
        let denied = request(port, "GET /api/notes HTTP/1.1\r\n\r\n");
        assert!(denied.contains("401"), "{denied}");
        let wrong = request(
            port,
            "GET /api/notes HTTP/1.1\r\nAuthorization: Bearer nope\r\n\r\n",
        );
        assert!(wrong.contains("401"), "{wrong}");
    }

    #[test]
    fn list_search_and_read_notes() {
        let vault = seeded();
        let port = start(&vault.0, 3);
        let auth = "Authorization: Bearer test-token\r\n";
        let list = request(port, &format!("GET /api/notes HTTP/1.1\r\n{auth}\r\n"));
        assert!(list.contains("Release plan"), "{list}");
        assert!(list.contains("Ideas/Gardening.md"), "{list}");
        let search = request(
            port,
            &format!("GET /api/notes?q=tomatoes HTTP/1.1\r\n{auth}\r\n"),
        );
        assert!(search.contains("Gardening"), "{search}");
        assert!(!search.contains("Release plan"), "{search}");
        let note = request(
            port,
            &format!("GET /api/note?path=Ideas%2FGardening.md HTTP/1.1\r\n{auth}\r\n"),
        );
        assert!(note.contains("Tomatoes in spring"), "{note}");
    }

    #[test]
    fn note_path_cannot_escape_vault() {
        let vault = seeded();
        let port = start(&vault.0, 3);
        let auth = "Authorization: Bearer test-token\r\n";
        for path in ["..%2Fsecret.md", "%2Fetc%2Fpasswd.md", "Release%20plan.txt"] {
            let res = request(
                port,
                &format!("GET /api/note?path={path} HTTP/1.1\r\n{auth}\r\n"),
            );
            assert!(res.contains("404"), "{path}: {res}");
        }
    }

    #[test]
    fn capture_writes_inbox_note_that_index_picks_up() {
        let vault = seeded();
        let port = start(&vault.0, 2);
        let body = r#"{"title":"Call Sam!","text":"Ask about the release checklist."}"#;
        let res = request(
            port,
            &format!(
                "POST /api/capture HTTP/1.1\r\nAuthorization: Bearer test-token\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        );
        assert!(res.contains("201"), "{res}");
        assert!(res.contains("Inbox/Call-Sam-"), "{res}");
        // The file is a real vault note: a fresh index (what the
        // desktop watcher rebuilds on external change) finds it.
        let index = VaultIndex::build(&vault.0);
        let hits = index.search("release checklist");
        assert_eq!(hits.len(), 1, "{hits:?}");
        let contents = std::fs::read_to_string(&hits[0]).unwrap();
        assert!(contents.contains("source: mobile"), "{contents}");
        assert!(contents.contains("# Call Sam!"), "{contents}");
        // Empty capture is rejected, writes nothing.
        let empty = r#"{"text":"  "}"#;
        let res = request(
            port,
            &format!(
                "POST /api/capture HTTP/1.1\r\nAuthorization: Bearer test-token\r\nContent-Length: {}\r\n\r\n{empty}",
                empty.len()
            ),
        );
        assert!(res.contains("400"), "{res}");
    }

    #[test]
    fn token_compare_and_slug() {
        assert!(token_matches("abc", "abc"));
        assert!(!token_matches("abd", "abc"));
        assert!(!token_matches("abc", ""));
        assert!(!token_matches("", "abc"));
        assert_eq!(slugify("Call Sam!"), "Call-Sam");
        assert_eq!(slugify("  !!!  "), "capture");
        assert_eq!(generate_token().len(), 32);
    }
}
