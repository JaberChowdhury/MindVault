//! The `mindvault://` URI scheme (Wave 12): parse + route decisions.
//!
//! Supported forms (Obsidian-shaped, x-callback-url aware):
//!
//! * `mindvault://open?vault=<name|path>&file=<vault-relative path|title>`
//!   with optional `heading=<text>` / `block=<id>` (or a `#heading`
//!   URI fragment), `new-tab=true`.
//! * `mindvault://vault?vault=<name|path>` — open/switch to a
//!   vault without naming a note (`mindvault open <dir>`).
//! * `mindvault://search?vault=…&query=<text>`
//! * `mindvault://daily?vault=…[&date=YYYY-MM-DD]`
//! * `mindvault://new?vault=…&name=<title>[&folder=<rel>][&content=<md>]`
//! * `mindvault://clip?url=<https://…>` — open the web clipper on a
//!   URL (the bookmarklet route; the user still confirms the clip).
//!   (`file=` is accepted as an alias for `name=`; `append=true`
//!   appends `content` to an existing note instead of failing).
//! * `mindvault://x-callback-url/<action>?…` — the x-callback-url
//!   spelling of all of the above. `x-source`, `x-success` and
//!   `x-error` parameters are carried through on every form; after a
//!   successful route the app opens `x-success` (with `file=` /
//!   `path=` result parameters appended when known), after a failed
//!   one `x-error` (with `errorMessage=`). Callback URLs naming the
//!   `mindvault` scheme itself are refused, so a URI cannot loop.
//!
//! This module is pure: parsing, validation and the Linux `.desktop`
//! registration text. Applying a route to the live app lives in
//! `app/publish_pane.rs` (`NotesApp::route_uri`), because it needs
//! the window. macOS/Windows registration is documented honestly in
//! `docs/publish-uri.md` — not implemented here.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Linux window identity: the Wayland `app_id` / X11 `WM_CLASS` every
/// MindVault window must present, and the `StartupWMClass` of
/// `mindvault.desktop`. GNOME/KDE match a running window to its
/// launcher icon (running dot, grouping, pin) by this string alone —
/// without it the window is an anonymous separate app and the pinned
/// icon never shows as running. Keep in sync with `install.sh`,
/// `assets/mindvault.desktop` and `packaging/linux/mindvault.desktop`.
pub const APP_ID: &str = "mindvault";

/// One parsed, validated `mindvault://` request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UriAction {
    Open {
        vault: Option<String>,
        file: String,
        heading: Option<String>,
        block: Option<String>,
        new_tab: bool,
    },
    Vault {
        vault: Option<String>,
    },
    Search {
        vault: Option<String>,
        query: String,
    },
    Daily {
        vault: Option<String>,
        /// `YYYY-MM-DD`; `None` means today.
        date: Option<String>,
    },
    New {
        vault: Option<String>,
        name: String,
        folder: Option<String>,
        content: Option<String>,
        append: bool,
    },
    Clip {
        vault: Option<String>,
        url: String,
    },
}

/// A parsed URI: the action plus x-callback-url parameters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UriRequest {
    pub action: UriAction,
    pub x_source: Option<String>,
    pub x_success: Option<String>,
    pub x_error: Option<String>,
}

impl UriRequest {
    pub fn vault(&self) -> Option<&str> {
        match &self.action {
            UriAction::Open { vault, .. }
            | UriAction::Vault { vault }
            | UriAction::Search { vault, .. }
            | UriAction::Daily { vault, .. }
            | UriAction::New { vault, .. }
            | UriAction::Clip { vault, .. } => vault.as_deref(),
        }
    }

    /// Short human label for notices / CLI JSON.
    pub fn action_name(&self) -> &'static str {
        match self.action {
            UriAction::Open { .. } => "open",
            UriAction::Vault { .. } => "vault",
            UriAction::Search { .. } => "search",
            UriAction::Daily { .. } => "daily",
            UriAction::New { .. } => "new",
            UriAction::Clip { .. } => "clip",
        }
    }
}

/// Percent-decode one query component (`+` is a space, form-style).
/// Invalid `%` sequences are an error, never silently kept: a URI
/// that cannot be decoded exactly must not open the wrong note.
pub fn percent_decode(text: &str) -> Result<String, String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' => {
                let hex = |byte: u8| (byte as char).to_digit(16);
                match (bytes.get(i + 1).copied(), bytes.get(i + 2).copied()) {
                    (Some(hi), Some(lo)) => match (hex(hi), hex(lo)) {
                        (Some(hi), Some(lo)) => {
                            out.push((hi * 16 + lo) as u8);
                            i += 3;
                        }
                        _ => return Err(format!("invalid percent-escape in '{text}'")),
                    },
                    _ => return Err(format!("truncated percent-escape in '{text}'")),
                }
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| format!("'{text}' is not valid UTF-8 after decoding"))
}

/// RFC 3986 percent-encode (unreserved characters pass through).
pub fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn parse_query(query: &str) -> Result<BTreeMap<String, String>, String> {
    let mut params = BTreeMap::new();
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (key, value) = match pair.split_once('=') {
            Some((key, value)) => (key, value),
            None => (pair, ""),
        };
        // Later duplicates win (documented; matches most URI handlers).
        params.insert(percent_decode(key)?, percent_decode(value)?);
    }
    Ok(params)
}

fn clean_vault_relative(value: &str, what: &str) -> Result<String, String> {
    let value = value.trim().replace('\\', "/");
    let value = value.trim_start_matches('/').to_string();
    if value.is_empty() {
        return Err(format!("{what} must not be empty"));
    }
    if value
        .split('/')
        .any(|part| part == ".." || part.is_empty() && value.contains("//"))
    {
        return Err(format!("{what} '{value}' escapes the vault"));
    }
    if value.chars().any(|ch| ch.is_control()) {
        return Err(format!("{what} contains control characters"));
    }
    Ok(value)
}

fn truthy(value: Option<&String>) -> bool {
    matches!(
        value.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("true" | "1" | "yes")
    )
}

fn check_callback(url: &Option<String>, name: &str) -> Result<(), String> {
    let Some(url) = url else { return Ok(()) };
    let Some((scheme, _)) = url.split_once("://") else {
        return Err(format!("{name} '{url}' is not a URL"));
    };
    if scheme.eq_ignore_ascii_case("mindvault") {
        return Err(format!("{name} must not be a mindvault:// URL"));
    }
    if scheme.is_empty()
        || !scheme
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.'))
    {
        return Err(format!("{name} '{url}' has an invalid scheme"));
    }
    Ok(())
}

/// Parse a `mindvault://` URI. Errors are human-readable and safe to
/// show in a notice or return through `x-error`.
pub fn parse_uri(uri: &str) -> Result<UriRequest, String> {
    let uri = uri.trim();
    let (scheme, rest) = uri
        .split_once("://")
        .ok_or_else(|| format!("'{uri}' is not a mindvault:// URI"))?;
    if !scheme.eq_ignore_ascii_case("mindvault") {
        return Err(format!("unsupported URI scheme '{scheme}'"));
    }
    // Fragment (#heading) is split before the query so an encoded
    // %23 inside a parameter value is not mistaken for it.
    let (rest, fragment) = match rest.split_once('#') {
        Some((rest, fragment)) => (rest, Some(percent_decode(fragment)?)),
        None => (rest, None),
    };
    let (path, query) = match rest.split_once('?') {
        Some((path, query)) => (path, query),
        None => (rest, ""),
    };
    let mut segments = path.split('/').filter(|part| !part.is_empty());
    let first = segments.next().unwrap_or_default().to_ascii_lowercase();
    // x-callback-url spelling: mindvault://x-callback-url/open?…
    let (action, path_tail) = if first == "x-callback-url" {
        let action = segments.next().unwrap_or_default().to_ascii_lowercase();
        (action, segments.collect::<Vec<_>>().join("/"))
    } else {
        (first, segments.collect::<Vec<_>>().join("/"))
    };
    let params = parse_query(query)?;
    let get = |key: &str| params.get(key).filter(|v| !v.trim().is_empty()).cloned();
    let vault = get("vault");
    let x_source = get("x-source");
    let x_success = get("x-success");
    let x_error = get("x-error");
    check_callback(&x_success, "x-success")?;
    check_callback(&x_error, "x-error")?;

    let action = match action.as_str() {
        "open" => {
            // file= wins; a path tail (mindvault://open/Projects/Plan)
            // is the fallback spelling.
            let file = match get("file").or_else(|| {
                (!path_tail.is_empty())
                    .then(|| percent_decode(&path_tail))
                    .transpose()
                    .ok()
                    .flatten()
            }) {
                Some(file) => clean_vault_relative(&file, "file")?,
                None => return Err("open needs a file= parameter".to_string()),
            };
            // file=Note#Heading inside the parameter, too.
            let (file, inline_heading) = match file.split_once('#') {
                Some((file, heading)) => (file.to_string(), Some(heading.to_string())),
                None => (file, None),
            };
            UriAction::Open {
                vault,
                file,
                heading: get("heading").or(inline_heading).or(fragment),
                block: get("block"),
                new_tab: truthy(params.get("new-tab")) || truthy(params.get("newTab")),
            }
        }
        "vault" => UriAction::Vault { vault },
        "search" => {
            let query = get("query")
                .or_else(|| get("q"))
                .ok_or_else(|| "search needs a query= parameter".to_string())?;
            UriAction::Search { vault, query }
        }
        "daily" => {
            let date = get("date");
            if let Some(date) = &date
                && chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").is_err()
            {
                return Err(format!("date '{date}' is not YYYY-MM-DD"));
            }
            UriAction::Daily { vault, date }
        }
        "new" => {
            let name = get("name")
                .or_else(|| get("file"))
                .or_else(|| get("title"))
                .unwrap_or_else(|| "Untitled".to_string());
            let name = clean_vault_relative(&name, "name")?;
            let folder = match get("folder") {
                Some(folder) => Some(clean_vault_relative(&folder, "folder")?),
                None => None,
            };
            UriAction::New {
                vault,
                name,
                folder,
                content: params.get("content").cloned(),
                append: truthy(params.get("append")),
            }
        }
        "clip" => {
            let url = get("url").ok_or_else(|| "clip needs a url= parameter".to_string())?;
            // Shape only here; the clipper's SSRF guard runs on fetch.
            if !(url.starts_with("https://") || url.starts_with("http://")) {
                return Err("clip url= must be an http(s) URL".to_string());
            }
            UriAction::Clip { vault, url }
        }
        "" => {
            return Err(
                "mindvault:// URI has no action (open/vault/search/daily/new/clip)".to_string(),
            );
        }
        other => {
            return Err(format!(
                "unknown mindvault:// action '{other}' (open/vault/search/daily/new/clip)"
            ));
        }
    };
    Ok(UriRequest {
        action,
        x_source,
        x_success,
        x_error,
    })
}

/// Build the callback URL to open after routing: `base` plus result
/// parameters (`file=`, `errorMessage=`, …), form-encoded.
pub fn callback_url(base: &str, results: &[(&str, &str)]) -> String {
    if results.is_empty() {
        return base.to_string();
    }
    let separator = if base.contains('?') { '&' } else { '?' };
    let pairs: Vec<String> = results
        .iter()
        .map(|(key, value)| format!("{}={}", percent_encode(key), percent_encode(value)))
        .collect();
    format!("{base}{separator}{}", pairs.join("&"))
}

// ---- pending URI from process argv -------------------------------------------

static PENDING: Mutex<Option<String>> = Mutex::new(None);

/// Stash a URI handed to the GUI process on argv (the `.desktop`
/// `Exec=… %u` route). The app consumes it once its window exists,
/// because routing needs a `Window` for heading jumps / focus.
pub fn set_pending_uri(uri: String) {
    if let Ok(mut pending) = PENDING.lock() {
        *pending = Some(uri);
    }
}

pub fn take_pending_uri() -> Option<String> {
    PENDING.lock().ok().and_then(|mut pending| pending.take())
}

/// The first `mindvault://` argument in `args`, if any.
pub fn uri_from_args(args: &[String]) -> Option<String> {
    args.iter()
        .find(|arg| arg.to_ascii_lowercase().starts_with("mindvault://"))
        .cloned()
}

// ---- Linux .desktop registration ----------------------------------------------

/// The freedesktop entry that registers the scheme handler.
/// `exec` is the GUI binary path (quoted when it contains spaces).
pub fn desktop_entry(home: &Path, exec: &Path) -> String {
    let try_exec = exec.display().to_string();
    let exec = if try_exec.contains(' ') {
        format!("\"{try_exec}\"")
    } else {
        try_exec.clone()
    };
    // Zed-style absolute icon path: bypasses icon-theme lookup, which
    // some themes/shells fail for user-installed icons (blank dock
    // icon). Fall back to the themed name when no PNG is installed.
    let icon_png = home.join(".local/share/icons/hicolor/512x512/apps/mindvault.png");
    let icon = if icon_png.is_file() {
        icon_png.display().to_string()
    } else {
        APP_ID.to_string()
    };
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=MindVault\n\
         Comment=Markdown vault notes\n\
         TryExec={try_exec}\n\
         Exec={exec} %u\n\
         Icon={icon}\n\
         Terminal=false\n\
         Categories=Office;TextEditor;\n\
         MimeType=x-scheme-handler/mindvault;text/markdown;\n\
         StartupWMClass={APP_ID}\n"
    )
}

/// Where the per-user entry lives under `home`.
pub fn desktop_entry_path(home: &Path) -> PathBuf {
    home.join(".local/share/applications/mindvault.desktop")
}

/// Write the per-user `.desktop` entry (write-through, atomic) and
/// return its path. Registering it as the default handler is the
/// caller's `xdg-mime default mindvault.desktop
/// x-scheme-handler/mindvault` step — this function never shells
/// out, so tests stay hermetic.
pub fn install_linux_desktop_entry(home: &Path, exec: &Path) -> Result<PathBuf, String> {
    let path = desktop_entry_path(home);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("could not create {}: {error}", parent.display()))?;
    }
    crate::save::atomic_write(&path, &desktop_entry(home, exec))
        .map_err(|error| format!("could not write {}: {error}", path.display()))?;
    Ok(path)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn open_parses_vault_file_heading() {
        let req = parse_uri(
            "mindvault://open?vault=My%20Vault&file=Projects/Road%20map.md&heading=Deep%20Dive",
        )
        .unwrap();
        assert_eq!(
            req.action,
            UriAction::Open {
                vault: Some("My Vault".to_string()),
                file: "Projects/Road map.md".to_string(),
                heading: Some("Deep Dive".to_string()),
                block: None,
                new_tab: false,
            }
        );
    }

    #[test]
    fn open_fragment_and_inline_heading_and_path_tail() {
        let req = parse_uri("mindvault://open?vault=V&file=Plan#Next%20steps").unwrap();
        assert!(matches!(
            req.action,
            UriAction::Open { heading: Some(ref h), .. } if h == "Next steps"
        ));
        let req = parse_uri("mindvault://open/Projects/Plan%20B?new-tab=true").unwrap();
        assert!(matches!(
            req.action,
            UriAction::Open { ref file, new_tab: true, .. } if file == "Projects/Plan B"
        ));
        let req = parse_uri("mindvault://open?file=Plan#Fragment").unwrap();
        assert!(matches!(
            req.action,
            UriAction::Open { heading: Some(ref h), .. } if h == "Fragment"
        ));
    }

    #[test]
    fn vault_action_parses() {
        let req = parse_uri("mindvault://vault?vault=%2Fhome%2Fmd%2Fnotes").unwrap();
        assert_eq!(
            req.action,
            UriAction::Vault {
                vault: Some("/home/md/notes".to_string())
            }
        );
        assert_eq!(req.action_name(), "vault");
        let req = parse_uri("mindvault://vault").unwrap();
        assert_eq!(req.action, UriAction::Vault { vault: None });
    }

    #[test]
    fn search_daily_new_parse() {
        let req = parse_uri("mindvault://search?query=release+plan").unwrap();
        assert!(
            matches!(req.action, UriAction::Search { ref query, .. } if query == "release plan")
        );
        let req = parse_uri("mindvault://daily?date=2026-12-22").unwrap();
        assert!(
            matches!(req.action, UriAction::Daily { date: Some(ref d), .. } if d == "2026-12-22")
        );
        assert!(parse_uri("mindvault://daily?date=22-12-2026").is_err());
        let req = parse_uri(
            "mindvault://new?vault=V&name=Inbox%2FIdea&content=Hello%0Aworld&append=true",
        )
        .unwrap();
        assert!(matches!(
            req.action,
            UriAction::New { ref name, content: Some(ref c), append: true, .. }
                if name == "Inbox/Idea" && c == "Hello\nworld"
        ));
    }

    #[test]
    fn x_callback_spelling_and_params() {
        let req = parse_uri(
            "mindvault://x-callback-url/new?name=Note&x-source=Shortcuts\
             &x-success=shortcuts%3A%2F%2Fdone&x-error=shortcuts%3A%2F%2Ffail",
        )
        .unwrap();
        assert_eq!(req.action_name(), "new");
        assert_eq!(req.x_source.as_deref(), Some("Shortcuts"));
        assert_eq!(req.x_success.as_deref(), Some("shortcuts://done"));
        // A callback into mindvault itself would loop: refused.
        assert!(
            parse_uri("mindvault://open?file=A&x-success=mindvault%3A%2F%2Fopen%3Ffile%3DB")
                .is_err()
        );
        assert_eq!(
            callback_url("shortcuts://done?x=1", &[("file", "A B.md")]),
            "shortcuts://done?x=1&file=A%20B.md"
        );
    }

    #[test]
    fn rejects_bad_uris() {
        assert!(parse_uri("obsidian://open?file=A").is_err());
        assert!(parse_uri("mindvault://bogus").is_err());
        assert!(parse_uri("mindvault://open").is_err());
        assert!(parse_uri("mindvault://open?file=..%2Fsecret.md").is_err());
        assert!(parse_uri("mindvault://new?name=..%2Fevil").is_err());
        assert!(parse_uri("mindvault://search").is_err());
        let clip = parse_uri("mindvault://clip?url=https%3A%2F%2Fexample.com%2Fpost").unwrap();
        assert_eq!(
            clip.action,
            UriAction::Clip {
                vault: None,
                url: "https://example.com/post".to_string()
            }
        );
        assert!(parse_uri("mindvault://clip?url=file%3A%2F%2F%2Fetc%2Fpasswd").is_err());
        assert!(parse_uri("mindvault://clip").is_err());
        assert!(parse_uri("mindvault://open?file=%zz").is_err());
    }

    #[test]
    fn desktop_entry_registers_scheme() {
        let entry = desktop_entry(
            Path::new("/home/u"),
            Path::new("/opt/mind vault/markdown-editor"),
        );
        assert!(entry.contains("MimeType=x-scheme-handler/mindvault;"));
        assert!(entry.contains("Exec=\"/opt/mind vault/markdown-editor\" %u"));
        // Dock/launcher grouping: StartupWMClass must equal the
        // app_id windows present (APP_ID), or GNOME shows the pinned
        // icon as not running and the window as a separate app.
        assert!(entry.contains(&format!("StartupWMClass={APP_ID}\n")));
        assert!(entry.contains(&format!("Icon={APP_ID}\n")));
        assert_eq!(
            desktop_entry_path(Path::new("/home/u")),
            PathBuf::from("/home/u/.local/share/applications/mindvault.desktop")
        );
    }

    #[test]
    fn uri_from_args_finds_scheme() {
        let args = vec!["--flag".to_string(), "mindvault://daily".to_string()];
        assert_eq!(uri_from_args(&args).as_deref(), Some("mindvault://daily"));
    }
}
