//! Web version MVP (Wave 12): one self-contained HTML file that is
//! a working MindVault in the browser — note list + search, markdown
//! editor, live preview, edits persisted to `localStorage`, import /
//! download `.md`. Generated from the open vault ("Export vault as
//! web app" in the export dialog / palette), so it opens anywhere
//! with no server and no network.
//!
//! Why not the full GPUI app compiled to WASM? The decision, with
//! the evidence, is `context/web.md`: GPUI/Bezel has a web backend
//! upstream but this vendored stack (filesystem vault, curl/git/
//! ffmpeg subprocesses, keyring, PTY, notify) is native-shaped, and
//! there is no browser filesystem story for a vault folder yet.
//! What *does* compile to `wasm32-unknown-unknown` today is the
//! markdown core — proven by the standalone crate in `web/` — and
//! the generated page's initial preview for every note is rendered
//! by the real export renderer (`export::markdown_to_html_body`),
//! not by the page's own JS. Only *edited* text re-renders through
//! the small JS subset renderer in the shell, and the page says so
//! in its footer. Nothing in the shell phones home; the only
//! storage is the browser's localStorage on that origin.

use crate::export::{self, HtmlOptions};

/// One note embedded in the generated web app.
#[derive(Clone, Debug)]
pub(crate) struct WebNote {
    /// Vault-relative path with `/` separators (the identity edits
    /// are keyed by in localStorage).
    pub path: String,
    pub title: String,
    pub source: String,
}

#[derive(serde::Serialize)]
struct EmbeddedNote {
    path: String,
    title: String,
    source: String,
    /// Preview HTML from the real export renderer, so the first
    /// paint matches desktop export exactly.
    html: String,
}

/// Escape a JSON document for embedding in a `<script>` block: a
/// note containing `</script>` must not break out of the data block
/// (or inject markup into the generated page).
fn script_safe_json(json: &str) -> String {
    json.replace("</", "<\\/")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

/// Index of the note a wikilink target names: exact path, path
/// without `.md`, then title (case-insensitive), mirroring how the
/// desktop resolver prefers paths over bare names.
fn resolve_wikilink(notes: &[WebNote], target: &str) -> Option<usize> {
    let target = target.trim();
    notes
        .iter()
        .position(|note| note.path == target || note.path.trim_end_matches(".md") == target)
        .or_else(|| {
            notes
                .iter()
                .position(|note| note.title.eq_ignore_ascii_case(target))
        })
}

/// Generate the single-file web app for `notes` (already in the
/// order the sidebar should list them). `opts` carries the export
/// settings (image embedding etc.) for the pre-rendered previews.
pub(crate) fn web_app_html(vault_name: &str, notes: &[WebNote], opts: &HtmlOptions) -> String {
    let embedded: Vec<EmbeddedNote> = notes
        .iter()
        .map(|note| {
            let resolver = |target: &str, _heading: Option<&str>| {
                resolve_wikilink(notes, target).map(|index| format!("#/note/{index}"))
            };
            EmbeddedNote {
                path: note.path.clone(),
                title: note.title.clone(),
                source: note.source.clone(),
                html: export::markdown_to_html_body(
                    &note.title,
                    &note.source,
                    opts,
                    Some(&resolver),
                    None,
                ),
            }
        })
        .collect();
    let data = serde_json::json!({
        "vault": vault_name,
        "notes": embedded,
    });
    let json = script_safe_json(&data.to_string());
    SHELL
        .replace("__VAULT_TITLE__", &export::escape_html(vault_name))
        .replace("__DATA_JSON__", &json)
}

const SHELL: &str = include_str!("web_app_shell.html");

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Vec<WebNote> {
        vec![
            WebNote {
                path: "Home.md".into(),
                title: "Home".into(),
                source: "# Home\n\nSee [[Projects/Plan]] and **bold**.\n".into(),
            },
            WebNote {
                path: "Projects/Plan.md".into(),
                title: "Plan".into(),
                source: "# Plan\n\n- [ ] ship it\n".into(),
            },
        ]
    }

    #[test]
    fn generates_self_contained_app_with_prerendered_preview() {
        let html = web_app_html("My Vault", &fixture(), &HtmlOptions::default());
        assert!(html.starts_with("<!DOCTYPE html>"));
        assert!(html.contains("<title>My Vault — MindVault Web</title>"));
        // Editor + preview + localStorage persistence are in the shell.
        assert!(html.contains("id=\"editor\""));
        assert!(html.contains("id=\"preview\""));
        assert!(html.contains("localStorage"));
        // Initial preview came from the real export renderer and the
        // wikilink resolved to the in-app route for note 1.
        assert!(html.contains("#/note/1"));
        // (the closing tag is script-escaped in the JSON data block)
        assert!(html.contains("<strong>bold<\\/strong>"));
        // No external references: the file works offline from disk.
        assert!(!html.contains("src=\"http"));
        assert!(!html.contains("href=\"http"));
    }

    #[test]
    fn note_content_cannot_break_out_of_the_data_block() {
        let notes = vec![WebNote {
            path: "Evil.md".into(),
            title: "</title><script>alert(1)</script>".into(),
            source: "</script><script>alert(2)</script>\n".into(),
        }];
        let html = web_app_html("V", &notes, &HtmlOptions::default());
        assert!(!html.contains("</script><script>alert"));
        assert!(html.contains("<\\/script>"));
    }

    #[test]
    fn wikilink_resolution_prefers_path_then_title() {
        let notes = fixture();
        assert_eq!(resolve_wikilink(&notes, "Projects/Plan"), Some(1));
        assert_eq!(resolve_wikilink(&notes, "Projects/Plan.md"), Some(1));
        assert_eq!(resolve_wikilink(&notes, "plan"), Some(1));
        assert_eq!(resolve_wikilink(&notes, "Missing"), None);
    }

    #[test]
    fn empty_vault_still_generates_a_usable_shell() {
        let html = web_app_html("Empty", &[], &HtmlOptions::default());
        assert!(html.contains("\"notes\":[]"));
        assert!(html.contains("New note"));
    }
}
