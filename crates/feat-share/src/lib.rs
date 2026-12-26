//! Share-one-note core: make a single note's HTML truly standalone
//! (no external resource loads) and optionally upload it as a
//! GitHub gist with the user's own token.
//!
//! Honest limits, stated rather than faked:
//! * GitHub gists have **no expiry** — a gist lives until deleted.
//!   Revoke = delete ([`delete_gist`]); the UI says so.
//! * A "secret" gist is unlisted, not private: anyone with the link
//!   can read it. The payload defaults to secret and the UI warns.
//! * Without a token this is local-only: copy the HTML, or save it
//!   and host it anywhere. [`UploadHook`] is the config shape for a
//!   future user-run upload command; nothing runs without the user
//!   configuring it (the app does not execute hooks yet — documented
//!   in `docs/feat-web.md`).
//!
//! The token never appears in argv (visible in `ps`): it goes in a
//! curl config file created `0600` in a temp dir and deleted after,
//! the same pattern as the app's AI client.

use std::io::Write;
use std::path::PathBuf;

/// Result of hardening an HTML document for standalone sharing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Standalone {
    pub html: String,
    /// External resources removed/replaced (scripts, stylesheets,
    /// remote images, iframes).
    pub removed: usize,
}

/// Strip everything that would make the document load a remote
/// resource: `<script src>`, `<link href>`, `<iframe>`, remote
/// `<img>`/`<source>`/`<video>`/`<audio>` srcs (replaced with an
/// inline placeholder keeping the alt text), and CSS `@import` /
/// remote `url(...)`. Anchor `href`s stay — they are links the
/// reader may choose to follow, not loads. Inline `data:` images
/// (the exporter's embedded attachments) stay.
pub fn make_standalone(html: &str) -> Standalone {
    let mut removed = 0usize;
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    loop {
        let Some(start) = rest.find('<') else {
            out.push_str(&strip_css_imports(rest, &mut removed));
            break;
        };
        out.push_str(&strip_css_imports(&rest[..start], &mut removed));
        let Some(end) = rest[start..].find('>') else {
            out.push_str(&rest[start..]);
            break;
        };
        let raw = &rest[start..start + end + 1];
        let inner = raw[1..raw.len() - 1].trim();
        let closing = inner.starts_with('/');
        let name: String = inner
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        let after = &rest[start + end + 1..];
        match name.as_str() {
            "script" | "iframe" | "object" | "embed" if !closing => {
                removed += 1;
                rest = skip_element(after, &name);
            }
            "link" if !closing => {
                removed += 1;
                rest = after;
            }
            "img" | "source" | "video" | "audio" | "track" if !closing => match attr(raw, "src") {
                Some(src) if is_remote(&src) => {
                    removed += 1;
                    if name == "img" {
                        let alt = attr(raw, "alt").unwrap_or_default();
                        out.push_str(&format!(
                            "<span class=\"mv-remote-image\">[image: {}]</span>",
                            escape_html(&alt)
                        ));
                    }
                    rest = after;
                }
                _ => {
                    if attr(raw, "srcset")
                        .is_some_and(|set| set.split(',').any(|part| is_remote(part.trim())))
                    {
                        removed += 1;
                        out.push_str(&strip_attr(raw, "srcset"));
                    } else {
                        out.push_str(raw);
                    }
                    rest = after;
                }
            },
            _ => {
                // srcset can smuggle remote loads past a clean src.
                if !closing
                    && attr(raw, "srcset")
                        .is_some_and(|set| set.split(',').any(|part| is_remote(part.trim())))
                {
                    removed += 1;
                    out.push_str(&strip_attr(raw, "srcset"));
                } else {
                    out.push_str(raw);
                }
                rest = after;
            }
        }
    }
    Standalone { html: out, removed }
}

fn is_remote(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("//")
}

fn skip_element<'a>(html: &'a str, name: &str) -> &'a str {
    let lower = html.to_ascii_lowercase();
    let close = format!("</{name}");
    match lower.find(&close) {
        Some(at) => match html[at..].find('>') {
            Some(end) => &html[at + end + 1..],
            None => "",
        },
        None => "",
    }
}

fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut search = lower.as_str();
    loop {
        let at = search.find(name)?;
        let boundary = at == 0
            || !search[..at]
                .chars()
                .last()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        let after = search[at + name.len()..].trim_start();
        if boundary {
            if let Some(value) = after.strip_prefix('=') {
                let value = value.trim_start();
                let offset = tag.len() - value.len();
                let original = &tag[offset..];
                if let Some(quoted) = original.strip_prefix('"') {
                    return quoted.split('"').next().map(str::to_string);
                }
                if let Some(quoted) = original.strip_prefix('\'') {
                    return quoted.split('\'').next().map(str::to_string);
                }
                return original
                    .split(|c: char| c.is_whitespace() || c == '>')
                    .next()
                    .map(str::to_string);
            }
        }
        search = &search[at + name.len()..];
    }
}

fn strip_attr(tag: &str, name: &str) -> String {
    let lower = tag.to_ascii_lowercase();
    let Some(at) = lower.find(name) else {
        return tag.to_string();
    };
    let after_name = &tag[at + name.len()..];
    let trimmed = after_name.trim_start();
    let Some(value) = trimmed.strip_prefix('=') else {
        return tag.to_string();
    };
    let value = value.trim_start();
    let value_len = if let Some(quoted) = value.strip_prefix('"') {
        quoted.find('"').map(|end| end + 2).unwrap_or(value.len())
    } else if let Some(quoted) = value.strip_prefix('\'') {
        quoted.find('\'').map(|end| end + 2).unwrap_or(value.len())
    } else {
        value
            .find(|c: char| c.is_whitespace() || c == '>')
            .unwrap_or(value.len())
    };
    let value_start = tag.len() - value.len();
    format!("{}{}", &tag[..at], &tag[value_start + value_len..])
}

fn strip_css_imports(text: &str, removed: &mut usize) -> String {
    if !text.contains("@import") && !text.contains("url(") {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let lower = line.to_ascii_lowercase();
        if lower.contains("@import") {
            *removed += 1;
            continue;
        }
        if lower.contains("url(")
            && (lower.contains("http://") || lower.contains("https://") || lower.contains("url(//"))
        {
            *removed += 1;
            // Keep the declaration shape, drop the remote load.
            // Scan forward past each replacement (it contains "url("
            // itself, so rescanning from the start would loop).
            let mut cleaned = String::with_capacity(line.len());
            let mut rest = line;
            while let Some(at) = rest.to_ascii_lowercase().find("url(") {
                let Some(end) = rest[at..].find(')') else {
                    break;
                };
                cleaned.push_str(&rest[..at]);
                cleaned.push_str("url(data:,)");
                rest = &rest[at + end + 1..];
            }
            cleaned.push_str(rest);
            out.push_str(&cleaned);
            out.push('\n');
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

pub fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Wrap a body fragment in a minimal standalone document (used when
/// the caller has a fragment; the app's exporter already produces a
/// full document, which then only needs [`make_standalone`]).
pub fn standalone_document(title: &str, body_html: &str) -> Standalone {
    let doc = format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <title>{}</title>\n<style>body{{font-family:system-ui,sans-serif;line-height:1.65;\
         margin:2rem auto;max-width:46rem;padding:0 1rem}}img{{max-width:100%}}</style>\n\
         </head>\n<body>\n<main>\n{body_html}\n</main>\n</body>\n</html>\n",
        escape_html(title)
    );
    make_standalone(&doc)
}

// ---- gist ---------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gist {
    pub id: String,
    pub html_url: String,
}

/// The JSON body for `POST /gists`. Secret (unlisted) by default.
pub fn gist_payload(filename: &str, description: &str, html: &str, public: bool) -> String {
    serde_json::json!({
        "description": description,
        "public": public,
        "files": { filename: { "content": html } }
    })
    .to_string()
}

pub fn parse_gist_response(json: &str) -> Result<Gist, String> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|error| format!("Bad GitHub response: {error}"))?;
    let id = value
        .get("id")
        .and_then(|id| id.as_str())
        .ok_or_else(|| {
            value
                .get("message")
                .and_then(|message| message.as_str())
                .map(|message| format!("GitHub: {message}"))
                .unwrap_or_else(|| "GitHub response has no gist id".to_string())
        })?
        .to_string();
    let html_url = value
        .get("html_url")
        .and_then(|url| url.as_str())
        .unwrap_or_default()
        .to_string();
    Ok(Gist { id, html_url })
}

/// Upload `html` as a secret gist. `token` is the user's GitHub
/// token (gist scope), read from the OS keychain by the caller.
pub fn upload_gist(
    token: &str,
    filename: &str,
    description: &str,
    html: &str,
    public: bool,
) -> Result<Gist, String> {
    let payload = gist_payload(filename, description, html, public);
    let (status, body) = github_request(
        token,
        "POST",
        "https://api.github.com/gists",
        Some(&payload),
    )?;
    if !(200..300).contains(&status) {
        return Err(github_error(status, &body));
    }
    parse_gist_response(&body)
}

/// Revoke a shared gist (gists have no expiry; delete is the revoke).
pub fn delete_gist(token: &str, gist_id: &str) -> Result<(), String> {
    if gist_id.is_empty()
        || !gist_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return Err("Not a valid gist id".to_string());
    }
    let url = format!("https://api.github.com/gists/{gist_id}");
    let (status, body) = github_request(token, "DELETE", &url, None)?;
    if status == 204 || status == 404 {
        return Ok(()); // already gone counts as revoked
    }
    Err(github_error(status, &body))
}

fn github_error(status: u32, body: &str) -> String {
    let message = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|value| {
            value
                .get("message")
                .and_then(|message| message.as_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| body.chars().take(200).collect());
    match status {
        401 => "GitHub rejected the token (check it has the gist scope)".to_string(),
        403 => format!("GitHub refused the request: {message}"),
        _ => format!("GitHub HTTP {status}: {message}"),
    }
}

fn github_request(
    token: &str,
    method: &str,
    url: &str,
    payload: Option<&str>,
) -> Result<(u32, String), String> {
    if token.trim().is_empty() {
        return Err("No GitHub token saved".to_string());
    }
    let config = TempFile::new("share-curlrc")?;
    let escaped = token.replace('\\', "\\\\").replace('"', "\\\"");
    config.write(
        format!(
            "header = \"Authorization: Bearer {escaped}\"\n\
             header = \"Accept: application/vnd.github+json\"\n\
             header = \"Content-Type: application/json\"\n"
        )
        .as_bytes(),
    )?;
    let body_file = match payload {
        Some(payload) => {
            let file = TempFile::new("share-body")?;
            file.write(payload.as_bytes())?;
            Some(file)
        }
        None => None,
    };
    let mut command = std::process::Command::new("curl");
    command.args([
        "-q",
        "-sS",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--max-redirs",
        "0",
        "--connect-timeout",
        "8",
        "--max-time",
        "30",
        "--max-filesize",
        "2097152",
        "-K",
    ]);
    command.arg(&config.path);
    command.args(["-X", method]);
    if let Some(file) = &body_file {
        command.arg("--data-binary");
        command.arg(format!("@{}", file.path.display()));
    }
    command.args(["-w", "\n%{http_code}", "--", url]);
    let output = command.output().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            "curl is not installed; sharing uploads with the system curl".to_string()
        } else {
            format!("Could not run curl: {error}")
        }
    })?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let (body, status) = match stdout.rsplit_once('\n') {
        Some((body, code)) => (body.to_string(), code.trim().parse::<u32>().unwrap_or(0)),
        None => (stdout.into_owned(), 0),
    };
    if status == 0 {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim().lines().last().unwrap_or("network error");
        return Err(format!("GitHub request failed: {detail}"));
    }
    Ok((status, body))
}

struct TempFile {
    path: PathBuf,
}

impl TempFile {
    fn new(tag: &str) -> Result<Self, String> {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path =
            std::env::temp_dir().join(format!("mindvault-{tag}-{}-{unique}", std::process::id()));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options
            .open(&path)
            .map_err(|error| format!("Could not create temp file: {error}"))?;
        Ok(Self { path })
    }

    fn write(&self, bytes: &[u8]) -> Result<(), String> {
        let mut file = std::fs::File::create(&self.path)
            .map_err(|error| format!("Could not write temp file: {error}"))?;
        file.write_all(bytes)
            .map_err(|error| format!("Could not write temp file: {error}"))
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

// ---- upload hook config ---------------------------------------------------------

/// Config shape for a user-run upload hook (e.g. `scp {file} host:`).
/// Parsed and validated here; the app does not execute hooks yet, so
/// a configured hook is reported, never silently run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UploadHook {
    pub command: String,
}

impl UploadHook {
    pub fn parse(raw: &str) -> Result<Option<Self>, String> {
        let raw = raw.trim();
        if raw.is_empty() {
            return Ok(None);
        }
        if !raw.contains("{file}") {
            return Err("Upload hook must contain {file} where the HTML path goes".to_string());
        }
        Ok(Some(Self {
            command: raw.to_string(),
        }))
    }

    /// The command with the file path substituted (shell-quoted).
    pub fn render(&self, file: &str) -> String {
        let quoted = format!("'{}'", file.replace('\'', "'\\''"));
        self.command.replace("{file}", &quoted)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn standalone_removes_external_loads_keeps_links_and_data() {
        let html = r#"<!DOCTYPE html><html><head>
          <link rel="stylesheet" href="https://cdn.example.com/x.css">
          <script src="https://cdn.example.com/x.js"></script>
          <style>@import "https://fonts.example.com/f.css";
          body{background:url(https://example.com/bg.png);color:red}</style>
          </head><body><h1>Note</h1>
          <p><a href="https://example.com/page">a link stays</a></p>
          <img src="https://example.com/cat.png" alt="A cat">
          <img src="data:image/png;base64,iVBOR" alt="embedded">
          <img srcset="https://example.com/a.png 1x" src="data:,x" alt="set">
          <iframe src="https://example.com/embed"></iframe>
          </body></html>"#;
        let result = make_standalone(html);
        assert!(result.removed >= 5, "removed={}", result.removed);
        for needle in [
            "cdn.example.com",
            "fonts.example.com",
            "bg.png",
            "cat.png",
            "example.com/embed",
        ] {
            assert!(
                !result.html.contains(needle),
                "leaked {needle}:\n{}",
                result.html
            );
        }
        assert!(result.html.contains("href=\"https://example.com/page\""));
        assert!(result.html.contains("data:image/png;base64,iVBOR"));
        assert!(result.html.contains("[image: A cat]"));
        // No resource-loading attribute points at http(s) any more.
        for attr_name in ["src=\"http", "src='http", "href=\"http://cdn", "srcset"] {
            assert!(!result.html.contains(attr_name), "still has {attr_name}");
        }
    }

    #[test]
    fn gist_payload_and_response() {
        let payload = gist_payload("note.html", "Shared: Note", "<p>hi</p>", false);
        let value: serde_json::Value = serde_json::from_str(&payload).unwrap();
        assert_eq!(value["public"], false);
        assert_eq!(value["files"]["note.html"]["content"], "<p>hi</p>");
        let gist =
            parse_gist_response(r#"{"id":"abc123","html_url":"https://gist.github.com/abc123"}"#)
                .unwrap();
        assert_eq!(gist.id, "abc123");
        assert!(
            parse_gist_response(r#"{"message":"Bad credentials"}"#)
                .unwrap_err()
                .contains("Bad credentials")
        );
    }

    #[test]
    fn upload_hook_config() {
        assert_eq!(UploadHook::parse("").unwrap(), None);
        assert!(UploadHook::parse("scp file host:").is_err());
        let hook = UploadHook::parse("scp {file} host:~/public/")
            .unwrap()
            .unwrap();
        assert_eq!(
            hook.render("/tmp/a b.html"),
            "scp '/tmp/a b.html' host:~/public/"
        );
    }

    #[test]
    fn delete_rejects_bad_id_without_network() {
        assert!(delete_gist("token", "../etc").is_err());
        assert!(upload_gist("", "n.html", "d", "<p/>", false).is_err());
    }
}
