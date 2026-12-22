//! Publish (Wave 12): a deployable static site from a selection of
//! the vault, plus a local preview server.
//!
//! The site writer itself is `export::export_site_with_options`
//! (pages, resolved wikilinks, backlinks, graph page, client search
//! index JSON + JS, light/dark themes). This module owns what makes
//! it *publish* rather than export: which notes go in (whole vault /
//! one folder / an explicit selection, honouring `publish: false`
//! frontmatter), the dialog state, and serving the result locally
//! for preview. Hosted publish is deliberately not faked: the
//! output is a folder any static host (GitHub Pages, Netlify, nginx)
//! can serve as-is.

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};

use gpui::{AnyElement, Context, SharedString, Window, prelude::*, px};
use theme::Theme;
use ui::scroll;
use ui::stack;

use crate::app::NotesApp;
use crate::export::{self, HtmlOptions, SiteNote, SiteOptions, SiteReport};

/// Which notes a publish run includes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PublishScope {
    #[default]
    All,
    Folder,
    Selected,
}

impl PublishScope {
    pub fn id(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Folder => "folder",
            Self::Selected => "selected",
        }
    }
    pub fn from_id(id: &str) -> Self {
        match id.trim().to_ascii_lowercase().as_str() {
            "folder" => Self::Folder,
            "selected" => Self::Selected,
            _ => Self::All,
        }
    }
    pub fn next(self) -> Self {
        match self {
            Self::All => Self::Folder,
            Self::Folder => Self::Selected,
            Self::Selected => Self::All,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "Whole vault",
            Self::Folder => "One folder",
            Self::Selected => "Selected notes",
        }
    }
}

/// The `publish:` frontmatter flag: `Some(true/false)` when the note
/// declares it, `None` when it does not. Only the top-level key in
/// the leading frontmatter block counts.
pub fn publish_flag(source: &str) -> Option<bool> {
    let (frontmatter, _) = crate::frontmatter::split(source);
    let frontmatter = frontmatter?;
    for line in frontmatter.lines() {
        let line = line.trim_end();
        if line.starts_with(char::is_whitespace) {
            continue;
        }
        if let Some(value) = line.strip_prefix("publish:") {
            return match value
                .trim()
                .trim_matches(['"', '\''])
                .to_ascii_lowercase()
                .as_str()
            {
                "true" | "yes" => Some(true),
                "false" | "no" => Some(false),
                _ => None,
            };
        }
    }
    None
}

/// Apply publish selection to candidate notes. `publish: false`
/// always excludes; `only_published` additionally requires
/// `publish: true`. Returns (included, skipped count).
pub fn select_notes(
    notes: Vec<SiteNote>,
    scope: PublishScope,
    folder: &str,
    selected: &BTreeSet<String>,
    only_published: bool,
) -> (Vec<SiteNote>, usize) {
    let folder = folder.trim().trim_matches('/').to_lowercase();
    let mut included = Vec::new();
    let mut skipped = 0;
    for note in notes {
        let flag = publish_flag(&note.source);
        let in_scope = match scope {
            PublishScope::All => true,
            PublishScope::Folder => {
                folder.is_empty()
                    || note
                        .rel_path
                        .to_lowercase()
                        .starts_with(&format!("{folder}/"))
            }
            PublishScope::Selected => selected.contains(&note.rel_path),
        };
        if in_scope && flag != Some(false) && (!only_published || flag == Some(true)) {
            included.push(note);
        } else {
            skipped += 1;
        }
    }
    (included, skipped)
}

/// Publish `notes` (already selected) into `out_dir`. Refuses an
/// output folder inside the vault's `.mindvault/` config dir, which
/// would publish app state.
pub fn publish_site(
    notes: &[SiteNote],
    site_title: &str,
    out_dir: &Path,
    html: &HtmlOptions,
    site: &SiteOptions,
) -> Result<SiteReport, String> {
    if notes.is_empty() {
        return Err("nothing selected to publish".to_string());
    }
    if out_dir
        .components()
        .any(|part| part.as_os_str() == crate::vault_config::CONFIG_DIR_NAME)
    {
        return Err(format!(
            "refusing to publish into {} (inside the vault config folder)",
            out_dir.display()
        ));
    }
    export::export_site_with_options(notes, site_title, out_dir, html, site)
}

// ---- preview server ----------------------------------------------------------

/// A running preview server: the URL to open. The thread serves
/// until the process exits (preview is a session convenience; the
/// deployable artefact is the folder).
#[derive(Clone, Debug)]
pub struct PreviewServer {
    pub url: String,
    pub root: PathBuf,
}

/// Serve `root` on `127.0.0.1` (port 0 = any free port) in a
/// background thread. Read-only, GET only, traversal-guarded.
pub fn start_preview(root: &Path, port: u16) -> Result<PreviewServer, String> {
    if !root.join("index.html").is_file() {
        return Err(format!(
            "{} has no index.html — publish first",
            root.display()
        ));
    }
    let listener = TcpListener::bind(("127.0.0.1", port))
        .map_err(|error| format!("could not start preview server: {error}"))?;
    let addr = listener
        .local_addr()
        .map_err(|error| format!("could not read preview address: {error}"))?;
    let root = root.to_path_buf();
    let served = root.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            match stream {
                Ok(stream) => serve_one(stream, &served),
                Err(_) => break,
            }
        }
    });
    Ok(PreviewServer {
        url: format!("http://{addr}/"),
        root,
    })
}

fn serve_one(mut stream: TcpStream, root: &Path) {
    let mut buffer = [0u8; 8192];
    let read = stream.read(&mut buffer).unwrap_or(0);
    let request = String::from_utf8_lossy(&buffer[..read]);
    let mut parts = request.split_whitespace();
    let (method, target) = (
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or("/"),
    );
    let (status, content_type, body) = if method != "GET" {
        ("405 Method Not Allowed", "text/plain", b"GET only".to_vec())
    } else {
        match preview_file(root, target) {
            Some((path, content_type)) => match std::fs::read(&path) {
                Ok(bytes) => ("200 OK", content_type, bytes),
                Err(_) => ("404 Not Found", "text/html", not_found_body(root)),
            },
            None => ("404 Not Found", "text/html", not_found_body(root)),
        }
    };
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    // A preview client that hung up mid-response is routine; log at
    // warn so a systematically broken preview is still traceable.
    crate::diagnostics::warn_on_err(
        "writing publish preview response",
        stream.write_all(head.as_bytes()),
    );
    crate::diagnostics::warn_on_err("writing publish preview body", stream.write_all(&body));
    crate::diagnostics::warn_on_err("flushing publish preview response", stream.flush());
}

fn not_found_body(root: &Path) -> Vec<u8> {
    std::fs::read(root.join("404.html"))
        .unwrap_or_else(|_| b"<!DOCTYPE html><title>Not found</title><h1>Not found</h1>".to_vec())
}

/// Resolve a request target to a file under `root`, or `None` when
/// it escapes the root or does not exist. Directories serve their
/// `index.html`; `/` serves the site index.
fn preview_file(root: &Path, target: &str) -> Option<(PathBuf, &'static str)> {
    let path = target.split(['?', '#']).next().unwrap_or("/");
    let decoded = crate::uri::percent_decode(path).ok()?;
    let mut candidate = root.to_path_buf();
    for part in decoded.split('/') {
        match part {
            "" | "." => {}
            ".." => return None,
            part => candidate.push(part),
        }
    }
    if candidate.is_dir() {
        candidate.push("index.html");
    }
    // Canonical containment: symlinks inside the site must not lead out.
    let canonical_root = root.canonicalize().ok()?;
    let canonical = candidate.canonicalize().ok()?;
    if !canonical.starts_with(&canonical_root) || !canonical.is_file() {
        return None;
    }
    let content_type = match canonical
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("html") => "text/html; charset=utf-8",
        Some("css") => "text/css",
        Some("js") => "text/javascript",
        Some("json") => "application/json",
        Some("xml") => "application/xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("svg") => "image/svg+xml",
        Some("webp") => "image/webp",
        _ => "application/octet-stream",
    };
    Some((canonical, content_type))
}

// ---- dialog ------------------------------------------------------------------

#[derive(Default)]
pub(crate) struct PublishDialogState {
    pub open: bool,
    /// Vault-relative paths ticked for the Selected scope.
    pub selected: BTreeSet<String>,
    /// Folder for the Folder scope (vault-relative, "" = root).
    pub folder: String,
    pub status: Option<String>,
    pub error: Option<String>,
    pub last_output: Option<PathBuf>,
    pub preview_url: Option<String>,
}

pub(crate) fn render(
    app: &NotesApp,
    theme: &Theme,
    _window: &mut Window,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let state = app.publish_state();
    let settings = app.settings();
    let notes = app.publish_candidates();
    let scope = settings.publish_scope;
    let included = notes
        .iter()
        .filter(|(rel, _, flag)| {
            *flag != Some(false)
                && match scope {
                    PublishScope::All => true,
                    PublishScope::Folder => {
                        state.folder.is_empty()
                            || rel.to_lowercase().starts_with(&format!(
                                "{}/",
                                state.folder.trim_matches('/').to_lowercase()
                            ))
                    }
                    PublishScope::Selected => state.selected.contains(rel),
                }
        })
        .count();

    let mut rows = stack::column().gap(px(2.0));
    // Cap the rendered checklist; selection state itself is unbounded.
    for (rel, title, flag) in notes.iter().take(200) {
        let ticked = state.selected.contains(rel);
        let rel_owned = rel.clone();
        rows = rows.child(
            stack::row()
                .id(SharedString::from(format!("publish-note-{rel}")))
                .w_full()
                .items_center()
                .gap(px(8.0))
                .px(px(10.0))
                .py(px(4.0))
                .rounded(px(8.0))
                .cursor_pointer()
                .hover(|style| style.bg(theme.element_hover))
                .child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_BODY)
                        .text_color(theme.text)
                        .child(if ticked { "☑" } else { "☐" }),
                )
                .child(
                    gpui::div()
                        .flex_1()
                        .min_w_0()
                        .text_size(crate::ui_tokens::TEXT_BODY)
                        .text_color(theme.text)
                        .child(title.clone()),
                )
                .child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_LABEL)
                        .text_color(theme.text_faint)
                        .child(if *flag == Some(false) {
                            format!("{rel} · publish: false — excluded")
                        } else {
                            rel.clone()
                        }),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_publish_selected(&rel_owned, cx);
                })),
        );
    }
    if notes.len() > 200 {
        rows = rows.child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_faint)
                .child(format!(
                    "…and {} more notes (use folder / whole-vault scope, or the CLI)",
                    notes.len() - 200
                )),
        );
    }

    let chip =
        |label: String, id: SharedString, listener: fn(&mut NotesApp, &mut Context<NotesApp>)| {
            gpui::div()
                .id(id)
                .px(px(10.0))
                .py(px(4.0))
                .rounded(px(999.0))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface_raised)
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text)
                .cursor_pointer()
                .hover(|style| style.bg(theme.element_hover))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| listener(this, cx)))
        };

    let mut body = stack::column()
        .p(px(24.0))
        .gap(px(12.0))
        .child(
            stack::row()
                .w_full()
                .items_center()
                .child(
                    gpui::div()
                        .flex_1()
                        .text_size(crate::ui_tokens::TEXT_TITLE_SM)
                        .text_color(theme.text)
                        .child("Publish static site"),
                )
                .child(chip(
                    "Close".to_string(),
                    "publish-close".into(),
                    NotesApp::close_publish_dialog,
                )),
        )
        .child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(
                    "Writes a deployable folder: HTML pages with resolved wikilinks, \
                     backlinks, a graph page and client search. Notes with \
                     `publish: false` frontmatter are always excluded. Host the \
                     folder anywhere static — there is no MindVault hosting.",
                ),
        )
        .child(
            stack::row()
                .gap(px(8.0))
                .items_center()
                .child(chip(
                    format!("Scope: {}", scope.label()),
                    "publish-scope".into(),
                    NotesApp::cycle_publish_scope,
                ))
                .child(chip(
                    format!("Theme: {}", settings.publish_theme.label()),
                    "publish-theme".into(),
                    NotesApp::cycle_publish_theme,
                ))
                .child(chip(
                    if settings.publish_open_preview {
                        "Preview after publish: On".to_string()
                    } else {
                        "Preview after publish: Off".to_string()
                    },
                    "publish-preview-toggle".into(),
                    NotesApp::toggle_publish_open_preview,
                )),
        )
        .child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(match scope {
                    PublishScope::All => format!("{included} notes will be published."),
                    PublishScope::Folder => format!(
                        "{included} notes under folder “{}” (set from the active note; \
                         empty = vault root).",
                        if state.folder.is_empty() {
                            "—"
                        } else {
                            &state.folder
                        }
                    ),
                    PublishScope::Selected => {
                        format!("{included} selected notes will be published. Tick notes below.")
                    }
                }),
        )
        .child(rows)
        .child(
            stack::row()
                .gap(px(8.0))
                .child(chip(
                    "Publish to folder…".to_string(),
                    "publish-run".into(),
                    NotesApp::run_publish,
                ))
                .child(chip(
                    "Preview last publish".to_string(),
                    "publish-preview".into(),
                    NotesApp::preview_last_publish,
                )),
        );
    if let Some(url) = &state.preview_url {
        body = body.child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(format!("Preview serving at {url}")),
        );
    }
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

    let card = stack::column()
        .w(px(680.0))
        .max_w(px(680.0))
        .max_h(px(780.0))
        .rounded(px(12.0))
        .border_1()
        .border_color(theme.border)
        .overflow_hidden()
        .bg(theme.surface_overlay)
        .child(
            scroll::pane("publish-dialog-content", scroll::Axes::Vertical)
                .flex_1()
                .min_h_0()
                .child(body),
        );

    gpui::div()
        .id("publish-backdrop")
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .p(px(24.0))
        .bg(theme.scrim())
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|this, _, _, cx| this.close_publish_dialog(cx)),
        )
        .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
        .child(
            gpui::div()
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(card),
        )
        .into_any_element()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn note(rel: &str, source: &str) -> SiteNote {
        SiteNote {
            rel_path: rel.to_string(),
            title: rel.trim_end_matches(".md").to_string(),
            source: source.to_string(),
        }
    }

    #[test]
    fn publish_flag_reads_frontmatter() {
        assert_eq!(publish_flag("---\npublish: false\n---\n# A\n"), Some(false));
        assert_eq!(publish_flag("---\npublish: true\n---\n# A\n"), Some(true));
        assert_eq!(publish_flag("# A\n\npublish: false\n"), None);
        assert_eq!(publish_flag("---\n  publish: false\n---\n"), None);
    }

    #[test]
    fn selection_scopes_and_frontmatter_gate() {
        let notes = || {
            vec![
                note("Home.md", "# Home\n"),
                note("Blog/Post.md", "---\npublish: true\n---\n# Post\n"),
                note("Blog/Draft.md", "---\npublish: false\n---\n# Draft\n"),
                note("Private/Secret.md", "# Secret\n"),
            ]
        };
        let (all, skipped) = select_notes(notes(), PublishScope::All, "", &BTreeSet::new(), false);
        assert_eq!(all.len(), 3);
        assert_eq!(skipped, 1);
        let (folder, _) = select_notes(
            notes(),
            PublishScope::Folder,
            "Blog",
            &BTreeSet::new(),
            false,
        );
        assert_eq!(folder.len(), 1);
        assert_eq!(folder[0].rel_path, "Blog/Post.md");
        let selected: BTreeSet<String> = ["Private/Secret.md".to_string()].into_iter().collect();
        let (picked, _) = select_notes(notes(), PublishScope::Selected, "", &selected, false);
        assert_eq!(picked.len(), 1);
        let (only, _) = select_notes(notes(), PublishScope::All, "", &BTreeSet::new(), true);
        assert_eq!(only.len(), 1);
    }

    #[test]
    fn preview_serves_site_and_blocks_traversal() {
        let dir =
            std::env::temp_dir().join(format!("mindvault-publish-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("index.html"), "<h1>Home</h1>").unwrap();
        std::fs::write(dir.join("404.html"), "<h1>Gone</h1>").unwrap();
        std::fs::write(dir.join("sub/page.html"), "<h1>Sub</h1>").unwrap();
        let server = start_preview(&dir, 0).unwrap();
        let get = |path: &str| -> String {
            let addr = server
                .url
                .trim_start_matches("http://")
                .trim_end_matches('/');
            let mut stream = TcpStream::connect(addr).unwrap();
            stream
                .write_all(format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes())
                .unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).unwrap();
            response
        };
        assert!(get("/").contains("<h1>Home</h1>"));
        assert!(get("/sub/page.html").contains("<h1>Sub</h1>"));
        let traversal = get("/../Cargo.toml");
        assert!(traversal.contains("404"), "{traversal}");
        assert!(get("/missing.html").contains("<h1>Gone</h1>"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn publish_refuses_config_folder_and_empty() {
        let notes = vec![note("Home.md", "# Home\n")];
        let err = publish_site(
            &notes,
            "V",
            Path::new("/tmp/vault/.mindvault/site"),
            &HtmlOptions::default(),
            &SiteOptions::default(),
        )
        .unwrap_err();
        assert!(err.contains("config"), "{err}");
        assert!(
            publish_site(
                &[],
                "V",
                Path::new("/tmp/x"),
                &HtmlOptions::default(),
                &SiteOptions::default()
            )
            .is_err()
        );
    }
}
