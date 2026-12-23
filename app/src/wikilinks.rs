//! Wikilinks in the vault: resolving `[[note]]` to a note, suggesting notes
//! on `[[`, and receiving the clicks the editor paints.
//!
//! The pure half — [`resolve`], [`suggestions`], [`create_path`] — works
//! over [`Candidate`]s the app builds from its note list and the vault
//! index's frontmatter aliases, so it is testable without a window. The
//! impure half is two function pointers the libraries ask for: the editor's
//! `[[` source and markdown's link handler. Both reach the running
//! [`NotesApp`] through a weak entity installed at construction, the same
//! shape as the mermaid viewer hook.

use std::path::{Component, Path, PathBuf};

use gpui::{App, Global, WeakEntity, Window, prelude::*};

use crate::app::NotesApp;

/// One note a wikilink can name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Candidate {
    /// File stem, as shown in the explorer.
    pub(crate) title: String,
    /// Vault-relative path without the `.md`, `/`-separated
    /// (`folder/Note`). `None` for a note with no file yet.
    pub(crate) relative: Option<String>,
    /// Frontmatter `aliases:` values, from the vault index.
    pub(crate) aliases: Vec<String>,
}

/// The destination as resolution compares it: trimmed, `/`-separated, no
/// leading slash, no `.md` suffix.
fn normalize(destination: &str) -> String {
    let destination = destination.trim().replace('\\', "/");
    let destination = destination.trim_start_matches('/');
    let destination = match destination
        .get(destination.len().saturating_sub(3)..)
        .filter(|suffix| suffix.eq_ignore_ascii_case(".md"))
    {
        Some(_) => &destination[..destination.len() - 3],
        None => destination,
    };
    destination.trim().to_string()
}

/// Resolve a wikilink's note part to a candidate index, Obsidian's way:
/// an exact vault-relative path first, then a title, then a frontmatter
/// alias, then a bare name under a folder prefix that no longer matches,
/// then a path suffix. Case-insensitive throughout; ties go to the
/// shortest path, then to candidate order, so the answer is stable.
pub(crate) fn resolve(note: &str, candidates: &[Candidate]) -> Option<usize> {
    let wanted = normalize(note);
    if wanted.is_empty() {
        return None;
    }
    let wanted_lower = wanted.to_lowercase();
    let basename = wanted_lower.rsplit('/').next().unwrap_or_default();

    // Lower is a stronger claim on the name.
    let rank = |candidate: &Candidate| -> Option<u8> {
        let title = candidate.title.to_lowercase();
        let relative = candidate.relative.as_deref().map(str::to_lowercase);
        if relative.as_deref() == Some(wanted_lower.as_str()) {
            Some(0)
        } else if title == wanted_lower {
            Some(1)
        } else if candidate
            .aliases
            .iter()
            .any(|alias| alias.trim().eq_ignore_ascii_case(&wanted))
        {
            Some(2)
        } else if title == basename {
            Some(3)
        } else if relative
            .as_deref()
            .is_some_and(|relative| relative.ends_with(&format!("/{wanted_lower}")))
        {
            Some(4)
        } else {
            None
        }
    };

    candidates
        .iter()
        .enumerate()
        .filter_map(|(ix, candidate)| {
            rank(candidate).map(|rank| {
                let depth = candidate
                    .relative
                    .as_deref()
                    .map_or(0, |relative| relative.matches('/').count());
                (rank, depth, ix)
            })
        })
        .min()
        .map(|(_, _, ix)| ix)
}

/// How well `query` matches `text`, lower better: exact, prefix, substring,
/// then subsequence (`rdmp` finds `Roadmap`). `None` is no match. Both are
/// already lowercased by the caller where it matters; this lowercases its
/// own inputs so callers cannot forget.
fn match_rank(query: &str, text: &str) -> Option<u8> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Some(1);
    }
    let text = text.to_lowercase();
    if text == query {
        Some(0)
    } else if text.starts_with(&query) {
        Some(1)
    } else if text.contains(&query) {
        Some(2)
    } else {
        let mut rest = text.chars();
        query
            .chars()
            .all(|wanted| rest.any(|c| c == wanted))
            .then_some(3)
    }
}

/// The destination to write for a candidate: its title, unless another
/// candidate shares that title, in which case the vault-relative path is
/// the only spelling that names this one.
pub(crate) fn target_for(ix: usize, candidates: &[Candidate]) -> String {
    let candidate = &candidates[ix];
    let shared = candidates
        .iter()
        .enumerate()
        .any(|(other, c)| other != ix && c.title.eq_ignore_ascii_case(&candidate.title));
    match (shared, &candidate.relative) {
        (true, Some(relative)) => relative.clone(),
        _ => candidate.title.clone(),
    }
}

/// How a new link is spelled (Settings -> Files & links):
/// wikilink or Markdown, and how much path it carries.
/// `from_dir` is the current note's vault-relative folder, for
/// the relative style.
#[derive(Clone, Debug)]
pub(crate) struct LinkFormat {
    pub(crate) wikilinks: bool,
    pub(crate) style: crate::settings::LinkPathStyle,
    pub(crate) from_dir: String,
}

impl Default for LinkFormat {
    fn default() -> Self {
        Self {
            wikilinks: true,
            style: crate::settings::LinkPathStyle::Shortest,
            from_dir: String::new(),
        }
    }
}

/// Relative path from folder `from` to vault-relative `to`
/// (`a/b` -> `a/c/Note` is `../c/Note`).
fn relative_path(from: &str, to: &str) -> String {
    let from_parts: Vec<&str> = from.split('/').filter(|part| !part.is_empty()).collect();
    let to_parts: Vec<&str> = to.split('/').filter(|part| !part.is_empty()).collect();
    let mut common = 0;
    while common < from_parts.len()
        && common < to_parts.len()
        && from_parts[common] == to_parts[common]
    {
        common += 1;
    }
    let mut parts: Vec<String> = vec!["..".to_string(); from_parts.len() - common];
    parts.extend(to_parts[common..].iter().map(|part| part.to_string()));
    parts.join("/")
}

/// The destination to write for a candidate under `format`.
pub(crate) fn spell_target(ix: usize, candidates: &[Candidate], format: &LinkFormat) -> String {
    let candidate = &candidates[ix];
    let vault_path = candidate
        .relative
        .clone()
        .unwrap_or_else(|| candidate.title.clone());
    let spelled = match format.style {
        crate::settings::LinkPathStyle::Shortest => target_for(ix, candidates),
        crate::settings::LinkPathStyle::Absolute => vault_path,
        crate::settings::LinkPathStyle::Relative => {
            if candidate.relative.is_some() {
                relative_path(&format.from_dir, &vault_path)
            } else {
                candidate.title.clone()
            }
        }
    };
    if format.wikilinks {
        spelled
    } else {
        // Markdown links name the file, extension and all, with
        // spaces encoded so the destination parses.
        format!("{spelled}.md").replace(' ', "%20")
    }
}

/// Rows for the `[[` popup: title, alias and path matches, best first,
/// at most `limit`. An alias row inserts `[[Title|alias]]`; a note whose
/// title is shared inserts its path with the title as display.
pub(crate) fn suggestions(
    query: &str,
    candidates: &[Candidate],
    limit: usize,
    format: &LinkFormat,
) -> Vec<editor::WikilinkSuggestion> {
    let mut rows: Vec<(u8, usize, usize, editor::WikilinkSuggestion)> = Vec::new();
    for (ix, candidate) in candidates.iter().enumerate() {
        let title_rank = match_rank(query, &candidate.title);
        let alias = candidate
            .aliases
            .iter()
            .filter_map(|alias| match_rank(query, alias).map(|rank| (rank, alias)))
            .min_by_key(|(rank, _)| *rank);
        let path_rank = candidate
            .relative
            .as_deref()
            .and_then(|relative| match_rank(query, relative));
        // The best name this note answers to decides both its rank and
        // what the row calls it.
        let best = [title_rank, alias.map(|(rank, _)| rank), path_rank]
            .into_iter()
            .flatten()
            .min();
        let Some(rank) = best else { continue };
        let target = spell_target(ix, candidates, format);
        let (label, display, description) = match alias {
            Some((alias_rank, alias)) if Some(alias_rank) == best && title_rank != best => (
                alias.clone(),
                alias.clone(),
                Some(format!("alias of {}", candidate.title)),
            ),
            _ => (
                candidate.title.clone(),
                candidate.title.clone(),
                candidate
                    .relative
                    .as_ref()
                    .filter(|relative| relative.contains('/'))
                    .map(|relative| {
                        relative
                            .rsplit_once('/')
                            .map_or_else(|| relative.clone(), |(dir, _)| dir.to_string())
                    }),
            ),
        };
        rows.push((
            rank,
            candidate.title.len(),
            ix,
            editor::WikilinkSuggestion {
                label: label.into(),
                description: description.map(Into::into),
                target,
                display,
                markdown: !format.wikilinks,
            },
        ));
    }
    rows.sort_by_key(|(rank, len, ix, _)| (*rank, *len, *ix));
    rows.into_iter()
        .take(limit)
        .map(|(_, _, _, row)| row)
        .collect()
}

/// Where clicking an unresolved `[[note]]` creates the note: the
/// destination read as a vault-relative path (`folder/New Note` creates
/// the folder too), `.md` supplied. `None` for a destination that cannot
/// name a note in the vault — empty, absolute, or climbing out with `..`.
pub(crate) fn create_path(vault: &Path, note: &str) -> Option<PathBuf> {
    let note = normalize(note);
    if note.is_empty() {
        return None;
    }
    let mut path = vault.to_path_buf();
    let mut components = 0;
    for component in Path::new(&note).components() {
        let Component::Normal(part) = component else {
            return None;
        };
        let part = part.to_str()?.trim();
        if part.is_empty() || part.contains('\0') {
            return None;
        }
        path.push(part);
        components += 1;
    }
    if components == 0 {
        return None;
    }
    // A `.todo` destination names a board: keep its extension
    // instead of minting `Board.todo.md`.
    if crate::todo_format::is_todo_name(&note) {
        Some(path)
    } else {
        Some(path.with_extension("md"))
    }
}

/// Whether a destination names an attachment rather than a note: a known
/// non-markdown extension. `[[2024.01.01]]` and `[[Note.v2]]` are notes
/// whose titles happen to hold dots; `[[pic.png]]` is not.
pub(crate) fn is_attachment(note: &str) -> bool {
    let name = note.trim().rsplit('/').next().unwrap_or_default();
    let Some((_, extension)) = name.rsplit_once('.') else {
        return false;
    };
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "svg"
            | "bmp"
            | "ico"
            | "avif"
            | "pdf"
            | "mp3"
            | "wav"
            | "ogg"
            | "m4a"
            | "flac"
            | "mp4"
            | "mov"
            | "webm"
            | "txt"
            | "csv"
            | "json"
            | "canvas"
            | "todo"
            | "base"
            | "excalidraw"
    )
}

// ---- the running app, for the libraries' function pointers -----------------

/// The [`NotesApp`] clicks and the `[[` popup answer to. Installed at
/// construction; a second window's app replaces it, as the mermaid viewer
/// hook already does.
struct Host(WeakEntity<NotesApp>);

impl Global for Host {}

/// The running app, for host callbacks that only get `&mut App`
/// (reading view's callout folds, embed headers).
pub(crate) fn host(cx: &App) -> Option<WeakEntity<NotesApp>> {
    cx.try_global::<Host>().map(|host| host.0.clone())
}

thread_local! {
    /// True while `NotesApp::render` is on the stack — the app entity
    /// is leased then, so `read_with` on it panics ("cannot read
    /// NotesApp while it is already being updated"), it does not
    /// return `Err`. Paint-time host callbacks (fence renderer, link
    /// preview, embeds) must check this and decline instead: surfaces
    /// that render markdown inside the app's own render (reading
    /// view) degrade to plain code/no preview rather than crash.
    /// Child entities (editor, slides) render after the app render
    /// returns, with this clear, and keep the full behaviour.
    static HOST_LEASED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(crate) fn host_leased() -> bool {
    HOST_LEASED.with(|leased| leased.get())
}

pub(crate) fn set_host_leased(leased: bool) {
    HOST_LEASED.with(|cell| cell.set(leased));
}

/// Wire wikilinks into the editor and the link handler. Called from
/// [`NotesApp::new`], which is the first place the entity exists.
pub(crate) fn install(app: WeakEntity<NotesApp>, cx: &mut App) {
    cx.set_global(Host(app));
    markdown::AppExt::set_links::<VaultLinks>(cx);
    editor::AppExt::set_wikilink_source(cx, suggestions_source);
    editor::AppExt::set_tag_source(cx, tag_suggestions_source);
}

/// The editor's `#` source, answering from the vault's tags the way
/// [`suggestions_source`] answers from its notes. A separate source
/// from the mention menu's on purpose: a mention confirms into a
/// chip (`[url](url "chip")` on disk), while a tag must land as the
/// plain `#tag` text Obsidian and the index read.
fn tag_suggestions_source(query: &str, cx: &App) -> Vec<editor::TagSuggestion> {
    if host_leased() {
        return Vec::new();
    }
    let Some(host) = cx.try_global::<Host>() else {
        return Vec::new();
    };
    host.0
        .read_with(cx, |app, _| app.tag_suggestions(query))
        .unwrap_or_default()
}

/// The editor's `[[` source. Asked at paint, so it reads the app without
/// borrowing it mutably and answers empty rather than panicking if the app
/// is mid-update.
fn suggestions_source(query: &str, cx: &App) -> Vec<editor::WikilinkSuggestion> {
    if host_leased() {
        return Vec::new();
    }
    let Some(host) = cx.try_global::<Host>() else {
        return Vec::new();
    };
    host.0
        .read_with(cx, |app, _| {
            suggestions(query, &app.wikilink_candidates(), 50, &app.link_format())
        })
        .unwrap_or_default()
}

/// What a clicked link does. A wikilink goes to the vault; anything else
/// keeps the behaviour it had before wikilinks existed — the system
/// browser for a web link, the system opener for a file.
pub(crate) struct VaultLinks;

impl markdown::Links for VaultLinks {
    fn open(link: markdown::Link<'_>, window: &mut Window, cx: &mut App) {
        // An inline `#tag` travels as a `tag:` link (see the
        // markdown renderer's tag paint); clicking it filters the
        // Tags pane, as Obsidian's tag click searches the tag.
        if let Some(tag) = link.url.strip_prefix("tag:") {
            let host = cx.try_global::<Host>().map(|host| host.0.clone());
            if let Some(host) = host {
                let tag = tag.to_string();
                host.update(cx, |app, cx| app.open_tag(&tag, cx)).ok();
            }
            return;
        }
        if let Some(target) = markdown::Wikilink::from_url(link.url) {
            // Cloned out of the global first: updating the app borrows `cx`
            // mutably, which the global's borrow cannot outlive.
            let host = cx.try_global::<Host>().map(|host| host.0.clone());
            if let Some(host) = host {
                host.update(cx, |app, cx| app.open_wikilink(&target, window, cx))
                    .ok();
            }
            return;
        }
        // Ctrl/Cmd+click a web link reads it in the reader-mode web
        // viewer (Settings -> Editor -> Links; plain click keeps the
        // system browser). See `context/web-viewer-decision.md`.
        let primary = link.modifiers.control || link.modifiers.platform;
        if primary && link.is_web() {
            let host = cx.try_global::<Host>().map(|host| host.0.clone());
            if let Some(host) = host {
                let url = link.url.to_string();
                let opened = host
                    .update(cx, |app, cx| {
                        if app.settings().web_ctrl_click_viewer {
                            app.open_web_viewer(Some(url), window, cx);
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false);
                if opened {
                    return;
                }
            }
        }
        cx.open_url(link.url);
    }

    /// Bookmark blocks and web-link hovers: Open Graph metadata
    /// from the vault cache, fetched asynchronously on first paint
    /// (offline-first; see `web.rs`). `None` paints the host until
    /// the fetch lands and the app notifies.
    fn preview(link: markdown::Link<'_>, cx: &App) -> Option<markdown::Preview> {
        if host_leased() || !link.is_web() {
            return None;
        }
        let host = cx.try_global::<Host>().map(|host| host.0.clone())?;
        let (preview, queued) = host
            .read_with(cx, |app, _| app.link_preview(link.url))
            .ok()?;
        if queued {
            // Paint cannot start the fetch (the app is borrowed);
            // schedule the drain for just after this frame.
            cx.spawn(async move |cx| {
                host.update(cx, |app, cx| app.drain_web_preview_queue(cx))
                    .ok();
            })
            .detach();
        }
        preview
    }

    /// An embed alone in its block transcludes — see [`crate::embeds`].
    fn embed(
        link: markdown::Link<'_>,
        display: &str,
        block: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<gpui::AnyElement> {
        if host_leased() {
            return None;
        }
        let target = markdown::Wikilink::from_url(link.url)?;
        let host = cx.try_global::<Host>().map(|host| host.0.clone())?;
        crate::embeds::element(
            host,
            target,
            display,
            block,
            link.base.map(std::path::Path::to_path_buf),
            window,
            cx,
        )
    }

    /// A wikilink previews its target; an inline `#tag` says how
    /// much of the vault carries it; a web link keeps the bookmark
    /// card it had before wikilinks existed.
    fn hover(
        link: markdown::Link<'_>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<gpui::AnyElement> {
        if let Some(tag) = link.url.strip_prefix("tag:") {
            let host = cx.try_global::<Host>().map(|host| host.0.clone())?;
            let count = host.read_with(cx, |app, _| app.tag_note_count(tag)).ok()?;
            let body = match count {
                0 => "No notes carry this tag yet. Click to open the Tags pane.".to_string(),
                1 => "1 note carries this tag. Click to see it.".to_string(),
                n => format!("{n} notes carry this tag. Click to see them."),
            };
            return Some(
                gpui::div()
                    .child(ui::hover_card::HoverCard::summary(
                        format!("#{tag}"),
                        body,
                        window,
                        cx,
                    ))
                    .into_any_element(),
            );
        }
        let Some(target) = markdown::Wikilink::from_url(link.url) else {
            return link
                .is_web()
                .then(|| markdown::render::hover_bookmark(link, cx));
        };
        let host = cx.try_global::<Host>().map(|host| host.0.clone())?;
        crate::embeds::hover(
            host,
            &target,
            link.base.map(std::path::Path::to_path_buf),
            window,
            cx,
        )
    }

    /// The page-preview delay setting, for wikilinks only: a tag
    /// card or a bookmark is a label, not a preview, and keeps the
    /// tooltip's own wait.
    fn hover_delay(link: markdown::Link<'_>, cx: &App) -> std::time::Duration {
        if host_leased() || markdown::Wikilink::from_url(link.url).is_none() {
            return std::time::Duration::ZERO;
        }
        let Some(host) = cx.try_global::<Host>() else {
            return std::time::Duration::ZERO;
        };
        let delay_ms = host
            .0
            .read_with(cx, |app, _| app.settings().page_preview_delay_ms)
            .unwrap_or(crate::link_intel::PREVIEW_BASE_DELAY_MS);
        std::time::Duration::from_millis(crate::link_intel::preview_extra_delay_ms(delay_ms))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_leased_flag_round_trips() {
        // The presentation panic: paint callbacks reading the app
        // entity during its own render. The flag is what lets them
        // decline instead.
        assert!(!host_leased());
        set_host_leased(true);
        assert!(host_leased());
        set_host_leased(false);
        assert!(!host_leased());
    }

    fn candidate(title: &str, relative: Option<&str>, aliases: &[&str]) -> Candidate {
        Candidate {
            title: title.to_string(),
            relative: relative.map(str::to_string),
            aliases: aliases.iter().map(|alias| alias.to_string()).collect(),
        }
    }

    fn vault() -> Vec<Candidate> {
        vec![
            candidate("Roadmap", Some("Roadmap"), &["Plan"]),
            candidate("Notes", Some("a/Notes"), &[]),
            candidate("Notes", Some("b/deep/Notes"), &[]),
            candidate("Deep", Some("b/deep/Deep"), &[]),
            candidate("Untitled", None, &[]),
        ]
    }

    #[test]
    fn resolution_prefers_path_then_title_then_alias() {
        let candidates = vault();
        assert_eq!(resolve("b/deep/Notes", &candidates), Some(2));
        assert_eq!(resolve("a/Notes.md", &candidates), Some(1));
        // A shared title goes to the shallower note.
        assert_eq!(resolve("notes", &candidates), Some(1));
        assert_eq!(resolve("PLAN", &candidates), Some(0));
        assert_eq!(resolve("Untitled", &candidates), Some(4));
    }

    #[test]
    fn resolution_falls_back_to_name_and_suffix() {
        let candidates = vault();
        // The folder moved; the name still names the note.
        assert_eq!(resolve("old/Deep", &candidates), Some(3));
        assert_eq!(resolve("deep/Deep", &candidates), Some(3));
        assert_eq!(resolve("Missing", &candidates), None);
        assert_eq!(resolve("", &candidates), None);
        assert_eq!(resolve("  Roadmap  ", &candidates), Some(0));
    }

    #[test]
    fn link_format_spells_wikilink_and_markdown_paths() {
        let candidates = vec![
            Candidate {
                title: "Plan".into(),
                relative: Some("projects/Plan".into()),
                aliases: vec![],
            },
            Candidate {
                title: "Roadmap".into(),
                relative: Some("Roadmap".into()),
                aliases: vec![],
            },
        ];
        let absolute = LinkFormat {
            style: crate::settings::LinkPathStyle::Absolute,
            ..LinkFormat::default()
        };
        assert_eq!(spell_target(0, &candidates, &absolute), "projects/Plan");
        let relative = LinkFormat {
            style: crate::settings::LinkPathStyle::Relative,
            from_dir: "notes/daily".into(),
            ..LinkFormat::default()
        };
        assert_eq!(
            spell_target(0, &candidates, &relative),
            "../../projects/Plan"
        );
        let markdown = LinkFormat {
            wikilinks: false,
            style: crate::settings::LinkPathStyle::Absolute,
            ..LinkFormat::default()
        };
        assert_eq!(spell_target(0, &candidates, &markdown), "projects/Plan.md");
        let rows = suggestions("plan", &candidates, 50, &markdown);
        assert!(rows[0].markdown);
        assert_eq!(rows[0].target, "projects/Plan.md");
    }

    #[test]
    fn suggestions_rank_and_spell_their_targets() {
        let candidates = vault();
        let rows = suggestions("road", &candidates, 50, &LinkFormat::default());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].target, "Roadmap");
        assert_eq!(rows[0].display, "Roadmap");

        // An alias row keeps the alias as the display text.
        let rows = suggestions("plan", &candidates, 50, &LinkFormat::default());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].target, "Roadmap");
        assert_eq!(rows[0].display, "Plan");

        // A shared title is spelled as a path, shown as the title.
        let rows = suggestions("notes", &candidates, 50, &LinkFormat::default());
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].target, "a/Notes");
        assert_eq!(rows[0].display, "Notes");
        assert_eq!(rows[1].target, "b/deep/Notes");

        // Subsequence matching, and the empty query lists the vault.
        assert_eq!(
            suggestions("rdmp", &candidates, 50, &LinkFormat::default())[0].target,
            "Roadmap"
        );
        assert_eq!(
            suggestions("", &candidates, 2, &LinkFormat::default()).len(),
            2
        );
        assert!(suggestions("zzzz", &candidates, 50, &LinkFormat::default()).is_empty());
    }

    #[test]
    fn create_path_stays_inside_the_vault() {
        let vault = Path::new("/vault");
        assert_eq!(
            create_path(vault, "New Note"),
            Some(PathBuf::from("/vault/New Note.md"))
        );
        assert_eq!(
            create_path(vault, "folder/New Note.md"),
            Some(PathBuf::from("/vault/folder/New Note.md"))
        );
        assert_eq!(create_path(vault, "../escape"), None);
        assert_eq!(
            create_path(vault, "/absolute"),
            Some(PathBuf::from("/vault/absolute.md"))
        );
        assert_eq!(create_path(vault, ""), None);
        assert_eq!(create_path(vault, "a/../../b"), None);
        // Boards keep their extension, any case, folders too.
        assert_eq!(
            create_path(vault, "Plans/Release.TODO"),
            Some(PathBuf::from("/vault/Plans/Release.TODO"))
        );
    }

    #[test]
    fn attachments_are_known_extensions_only() {
        assert!(is_attachment("pic.png"));
        assert!(is_attachment("folder/report.PDF"));
        assert!(!is_attachment("2024.01.01"));
        assert!(!is_attachment("Note.v2"));
        assert!(!is_attachment("Plain Note"));
        assert!(is_attachment("Release.todo"));
        assert!(is_attachment("folder/Release.TODO"));
    }
}
