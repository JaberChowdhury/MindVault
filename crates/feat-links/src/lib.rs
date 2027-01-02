//! Link bucket (optional feature): paste a URL, get a readable
//! note in `vault/links/` to read later — in two clicks.
//!
//! Layout inside the vault:
//!
//! ```text
//! links/
//!   index.md                     auto-maintained table
//!   2026-12-27-article-title.md  one note per saved link
//!   assets/                      hero + body images, local
//! .mindvault/link-queue.json     persisted fetch/retry queue
//! ```
//!
//! Saving never blocks on the network and never fails silently:
//! the URL is queued on disk first, a background job fetches it
//! through `feat-clipper` (SSRF-guarded, capped), and a failed
//! fetch still writes a link-only note (title = host, status
//! `unread`, `fetch_error:` in frontmatter) while the queue entry
//! retries with backoff. A later success overwrites that note in
//! place, keeping its filename and read/archive status.
//!
//! Duplicate detection normalizes URLs (scheme/host case,
//! tracking parameters, fragment, trailing slash) and scans the
//! `url:` frontmatter of existing `links/*.md` notes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const LINKS_DIR: &str = "links";
pub const INDEX_FILE: &str = "index.md";
pub const QUEUE_FILE: &str = "link-queue.json";
/// Retry backoff per attempt (seconds); the last value repeats.
pub const BACKOFF_SECS: &[u64] = &[60, 300, 900, 3600];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Unread,
    Read,
    Archived,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Unread => "unread",
            Status::Read => "read",
            Status::Archived => "archived",
        }
    }

    pub fn parse(raw: &str) -> Status {
        match raw.trim().trim_matches('"').to_ascii_lowercase().as_str() {
            "read" => Status::Read,
            "archived" | "archive" => Status::Archived,
            _ => Status::Unread,
        }
    }
}

/// One saved link, as scanned from `links/*.md` frontmatter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkEntry {
    pub path: PathBuf,
    pub title: String,
    pub url: String,
    pub date: String,
    pub description: String,
    pub status: Status,
}

/// Everything needed to render one link note.
#[derive(Clone, Debug, Default)]
pub struct LinkNote {
    pub title: String,
    pub url: String,
    /// `YYYY-MM-DD` the link was saved.
    pub date: String,
    pub description: Option<String>,
    pub site: Option<String>,
    pub author: Option<String>,
    pub tags: Vec<String>,
    pub status: Status,
    /// Vault-relative hero image path (e.g. `links/assets/x.jpg`),
    /// rendered relative to the note when possible.
    pub hero: Option<String>,
    /// Readable markdown body (no frontmatter / title heading).
    pub body: String,
    /// Set when the fetch failed and this is the link-only fallback.
    pub fetch_error: Option<String>,
}

// ---- URL normalization / dedupe -------------------------------------------

const TRACKING_PARAMS: &[&str] = &[
    "fbclid", "gclid", "dclid", "msclkid", "mc_cid", "mc_eid", "igshid", "ref_src",
];

/// Canonical form for duplicate detection: lowercased scheme/host,
/// default ports dropped, fragment and tracking parameters
/// stripped, trailing slash removed. Unparseable input is returned
/// trimmed (it will fail validation upstream anyway).
pub fn normalize_url(raw: &str) -> String {
    let raw = raw.trim();
    let Ok(parsed) = feat_clipper::parse_url(raw) else {
        return raw.to_string();
    };
    let scheme = parsed.scheme.to_ascii_lowercase();
    let host = parsed.host.to_ascii_lowercase();
    let port = if parsed.explicit_port
        && !matches!(
            (scheme.as_str(), parsed.port),
            ("https", 443) | ("http", 80)
        ) {
        format!(":{}", parsed.port)
    } else {
        String::new()
    };
    let (raw_path, raw_query) = parsed
        .path_query
        .split_once('?')
        .map(|(path, query)| (path, Some(query)))
        .unwrap_or((parsed.path_query.as_str(), None));
    let raw_path = raw_path.split('#').next().unwrap_or(raw_path);
    let path = if raw_path.len() > 1 {
        raw_path.trim_end_matches('/')
    } else {
        ""
    };
    let query = raw_query
        .map(|query| {
            query
                .split('&')
                .filter(|pair| {
                    let key = pair.split('=').next().unwrap_or("");
                    !key.starts_with("utm_") && !TRACKING_PARAMS.contains(&key)
                })
                .collect::<Vec<_>>()
                .join("&")
        })
        .filter(|query| !query.is_empty())
        .map(|query| format!("?{query}"))
        .unwrap_or_default();
    format!("{scheme}://{host}{port}{path}{query}")
}

// ---- filenames --------------------------------------------------------------

/// Filesystem-safe slug from a title (lowercase, dashes, ≤60 chars).
pub fn slugify(title: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = true;
    for ch in title.chars() {
        if ch.is_alphanumeric() {
            slug.extend(ch.to_lowercase());
            last_dash = false;
        } else if !last_dash {
            slug.push('-');
            last_dash = true;
        }
        if slug.chars().count() >= 60 {
            break;
        }
    }
    let slug = slug.trim_matches('-').to_string();
    if slug.is_empty() {
        "link".to_string()
    } else {
        slug
    }
}

pub fn note_filename(date: &str, title: &str) -> String {
    format!("{date}-{}.md", slugify(title))
}

/// Host part of a URL, for link-only fallback titles.
pub fn host_of(url: &str) -> String {
    feat_clipper::parse_url(url)
        .map(|parsed| parsed.host)
        .unwrap_or_else(|_| url.trim().to_string())
}

// ---- note rendering / parsing ------------------------------------------------

fn yaml(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "'")
        .replace('\n', " ")
}

pub fn render_note(note: &LinkNote) -> String {
    let mut out = String::from("---\n");
    out.push_str(&format!("title: \"{}\"\n", yaml(&note.title)));
    out.push_str(&format!("url: \"{}\"\n", yaml(&note.url)));
    out.push_str(&format!("date: {}\n", note.date));
    if let Some(description) = &note.description {
        out.push_str(&format!("description: \"{}\"\n", yaml(description)));
    }
    if let Some(site) = &note.site {
        out.push_str(&format!("site: \"{}\"\n", yaml(site)));
    }
    if let Some(author) = &note.author {
        out.push_str(&format!("author: \"{}\"\n", yaml(author)));
    }
    let tags = if note.tags.is_empty() {
        vec!["link".to_string()]
    } else {
        note.tags.clone()
    };
    out.push_str(&format!("tags: [{}]\n", tags.join(", ")));
    out.push_str(&format!("status: {}\n", note.status.as_str()));
    if let Some(error) = &note.fetch_error {
        out.push_str(&format!("fetch_error: \"{}\"\n", yaml(error)));
    }
    out.push_str("---\n\n");
    out.push_str(&format!("# {}\n\n", note.title));
    if let Some(hero) = &note.hero {
        // Hero paths are stored vault-relative; the note lives in
        // links/, so strip that prefix for a working relative embed.
        let rel = hero.strip_prefix("links/").unwrap_or(hero);
        out.push_str(&format!("![]({rel})\n\n"));
    }
    if let Some(description) = &note.description {
        out.push_str(&format!("> {description}\n\n"));
    }
    out.push_str(&format!("Source: <{}>\n\n", note.url));
    if let Some(error) = &note.fetch_error {
        out.push_str(&format!(
            "> ⚠ Could not fetch this page yet ({error}). \
             The link is saved and MindVault will retry automatically.\n\n"
        ));
    }
    out.push_str(note.body.trim());
    out.push('\n');
    out
}

/// Read one `key: value` frontmatter field (quotes stripped).
pub fn frontmatter_field(contents: &str, key: &str) -> Option<String> {
    let mut lines = contents.lines();
    if lines.next()?.trim() != "---" {
        return None;
    }
    for line in lines {
        if line.trim() == "---" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.trim() == key {
                let value = value.trim().trim_matches('"').trim().to_string();
                if !value.is_empty() {
                    return Some(value);
                }
            }
        }
    }
    None
}

/// Flip `status:` in a link note's frontmatter, preserving the rest
/// byte-for-byte. Returns false when there is no frontmatter.
pub fn set_status(contents: &str, status: Status) -> Option<String> {
    let mut lines: Vec<String> = contents.lines().map(str::to_string).collect();
    if lines.first().map(|line| line.trim()) != Some("---") {
        return None;
    }
    let end = lines[1..].iter().position(|line| line.trim() == "---")? + 1;
    let mut replaced = false;
    for line in lines.iter_mut().take(end).skip(1) {
        if line.split(':').next().map(str::trim) == Some("status") {
            *line = format!("status: {}", status.as_str());
            replaced = true;
        }
    }
    let mut out = lines.join("\n");
    if !replaced {
        // Insert before the closing fence.
        let fence = out.match_indices("\n---").nth(1).map(|(at, _)| at);
        if let Some(at) = fence {
            out.insert_str(at, &format!("\nstatus: {}", status.as_str()));
        }
    }
    if contents.ends_with('\n') && !out.ends_with('\n') {
        out.push('\n');
    }
    Some(out)
}

// ---- scanning / index --------------------------------------------------------

pub fn links_dir(vault: &Path) -> PathBuf {
    vault.join(LINKS_DIR)
}

/// All saved links, newest first (date, then filename).
pub fn scan_links(vault: &Path) -> Vec<LinkEntry> {
    let dir = links_dir(vault);
    let Ok(read) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut entries: Vec<LinkEntry> = read
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension().is_some_and(|ext| ext == "md")
                && path.file_name().is_some_and(|name| name != INDEX_FILE)
        })
        .filter_map(|path| {
            let contents = std::fs::read_to_string(&path).ok()?;
            let url = frontmatter_field(&contents, "url")?;
            Some(LinkEntry {
                title: frontmatter_field(&contents, "title").unwrap_or_else(|| {
                    path.file_stem()
                        .map(|stem| stem.to_string_lossy().into_owned())
                        .unwrap_or_default()
                }),
                date: frontmatter_field(&contents, "date").unwrap_or_default(),
                description: frontmatter_field(&contents, "description").unwrap_or_default(),
                status: frontmatter_field(&contents, "status")
                    .map(|raw| Status::parse(&raw))
                    .unwrap_or_default(),
                url,
                path,
            })
        })
        .collect();
    entries.sort_by(|a, b| b.date.cmp(&a.date).then_with(|| b.path.cmp(&a.path)));
    entries
}

pub fn find_duplicate(vault: &Path, url: &str) -> Option<LinkEntry> {
    let wanted = normalize_url(url);
    scan_links(vault)
        .into_iter()
        .find(|entry| normalize_url(&entry.url) == wanted)
}

fn table_cell(raw: &str) -> String {
    raw.replace('|', "\\|").replace('\n', " ")
}

/// `links/index.md`: a Dataview-friendly table, newest first.
pub fn render_index(entries: &[LinkEntry]) -> String {
    let mut out = String::from(
        "---\ntitle: \"Saved links\"\ntags: [link]\n---\n\n# Saved links\n\n\
         Links saved with the link bucket (Ctrl+Shift+L). \
         This index is regenerated automatically — edit the link notes, not this file.\n\n",
    );
    if entries.is_empty() {
        out.push_str("No links saved yet.\n");
        return out;
    }
    out.push_str("| Date | Title | Description | Status |\n| --- | --- | --- | --- |\n");
    for entry in entries {
        let stem = entry
            .path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        out.push_str(&format!(
            "| {} | [[{}|{}]] | {} | {} |\n",
            entry.date,
            stem,
            table_cell(&entry.title),
            table_cell(&entry.description),
            entry.status.as_str()
        ));
    }
    out
}

pub fn write_index(vault: &Path) -> Result<PathBuf, String> {
    let dir = links_dir(vault);
    std::fs::create_dir_all(&dir).map_err(|error| format!("Could not create links/: {error}"))?;
    let path = dir.join(INDEX_FILE);
    std::fs::write(&path, render_index(&scan_links(vault)))
        .map_err(|error| format!("Could not write links/index.md: {error}"))?;
    Ok(path)
}

/// Write a link note, uniquifying the filename (`-2`, `-3`, …).
/// When `existing` is given (retry overwriting its fallback note),
/// that exact path is rewritten instead.
pub fn write_note(
    vault: &Path,
    note: &LinkNote,
    existing: Option<&Path>,
) -> Result<PathBuf, String> {
    let dir = links_dir(vault);
    std::fs::create_dir_all(&dir).map_err(|error| format!("Could not create links/: {error}"))?;
    let path = match existing {
        Some(path) => path.to_path_buf(),
        None => {
            let base = note_filename(&note.date, &note.title);
            let stem = base.trim_end_matches(".md");
            let mut candidate = dir.join(&base);
            let mut attempt = 2;
            while candidate.exists() {
                candidate = dir.join(format!("{stem}-{attempt}.md"));
                attempt += 1;
            }
            candidate
        }
    };
    std::fs::write(&path, render_note(note))
        .map_err(|error| format!("Could not write {}: {error}", path.display()))?;
    Ok(path)
}

/// Flip a saved link's status on disk and refresh the index.
pub fn update_status(vault: &Path, path: &Path, status: Status) -> Result<(), String> {
    let contents =
        std::fs::read_to_string(path).map_err(|error| format!("Could not read link: {error}"))?;
    let updated =
        set_status(&contents, status).ok_or_else(|| "Link note has no frontmatter".to_string())?;
    std::fs::write(path, updated).map_err(|error| format!("Could not update link: {error}"))?;
    write_index(vault)?;
    Ok(())
}

// ---- persisted retry queue ---------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueEntry {
    pub url: String,
    /// `YYYY-MM-DD` first saved.
    pub date: String,
    pub attempts: u32,
    /// Unix seconds; due when `<= now`.
    pub next_retry_unix: u64,
    pub last_error: Option<String>,
    /// Fallback note already written for this URL, if any.
    pub note_path: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Queue {
    pub entries: Vec<QueueEntry>,
}

pub fn queue_path(vault: &Path) -> PathBuf {
    vault.join(".mindvault").join(QUEUE_FILE)
}

pub fn load_queue(vault: &Path) -> Queue {
    std::fs::read_to_string(queue_path(vault))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

pub fn save_queue(vault: &Path, queue: &Queue) -> Result<(), String> {
    let path = queue_path(vault);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|error| format!("Could not create .mindvault/: {error}"))?;
    }
    let text = serde_json::to_string_pretty(queue)
        .map_err(|error| format!("Could not encode link queue: {error}"))?;
    std::fs::write(&path, text).map_err(|error| format!("Could not save link queue: {error}"))
}

/// Enqueue (deduplicated by normalized URL). Returns true when new.
pub fn enqueue(vault: &Path, url: &str, date: &str, now_unix: u64) -> Result<bool, String> {
    let mut queue = load_queue(vault);
    let wanted = normalize_url(url);
    if queue
        .entries
        .iter()
        .any(|entry| normalize_url(&entry.url) == wanted)
    {
        return Ok(false);
    }
    queue.entries.push(QueueEntry {
        url: url.to_string(),
        date: date.to_string(),
        attempts: 0,
        next_retry_unix: now_unix,
        last_error: None,
        note_path: None,
    });
    save_queue(vault, &queue)?;
    Ok(true)
}

/// Manual retry (the toast's Retry button): make every queued
/// entry due now, ignoring backoff. Returns how many entries were
/// waiting. Automatic retries keep their backoff schedule — only
/// an explicit user action lands here.
pub fn make_due(vault: &Path, now_unix: u64) -> usize {
    let mut queue = load_queue(vault);
    let waiting = queue
        .entries
        .iter()
        .filter(|entry| entry.next_retry_unix > now_unix)
        .count();
    for entry in &mut queue.entries {
        entry.next_retry_unix = entry.next_retry_unix.min(now_unix);
    }
    if waiting > 0 {
        let _ = save_queue(vault, &queue);
    }
    waiting
}

pub fn backoff_secs(attempts: u32) -> u64 {
    BACKOFF_SECS
        .get(attempts.saturating_sub(1) as usize)
        .copied()
        .unwrap_or(*BACKOFF_SECS.last().unwrap_or(&3600))
}

// ---- fetching one queued link --------------------------------------------------

/// Outcome of processing one queue entry.
#[derive(Clone, Debug)]
pub struct Processed {
    pub path: PathBuf,
    pub title: String,
    /// True when the fetch failed and a link-only note was written;
    /// the entry stays queued for retry.
    pub fallback: bool,
    pub error: Option<String>,
}

/// Fetch + extract + write one link note. Never errors on network
/// failure: that path writes/refreshes the link-only fallback note
/// and reports `fallback: true` so the caller keeps the queue
/// entry with backoff. Only local write failures return `Err`.
pub fn process_entry(vault: &Path, entry: &QueueEntry) -> Result<Processed, String> {
    let existing = entry.note_path.as_deref().map(Path::new);
    // Preserve a status the user already set on the fallback note.
    let status = existing
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|contents| frontmatter_field(&contents, "status"))
        .map(|raw| Status::parse(&raw))
        .unwrap_or_default();
    match fetch_article(vault, &entry.url) {
        Ok((article, final_url, hero, rewrites)) => {
            let mut body = article.markdown.clone();
            for (remote, local) in &rewrites {
                body = body.replace(&format!("]({remote})"), &format!("]({local})"));
            }
            let note = LinkNote {
                title: article.title.clone(),
                url: final_url,
                date: entry.date.clone(),
                description: article.description.clone(),
                site: article.site.clone(),
                author: article.author.clone(),
                tags: vec!["link".to_string()],
                status,
                hero,
                body,
                fetch_error: None,
            };
            let path = write_note(vault, &note, existing)?;
            write_index(vault)?;
            Ok(Processed {
                path,
                title: article.title,
                fallback: false,
                error: None,
            })
        }
        Err(error) => {
            let note = LinkNote {
                title: host_of(&entry.url),
                url: entry.url.clone(),
                date: entry.date.clone(),
                status,
                body: String::new(),
                fetch_error: Some(error.clone()),
                ..LinkNote::default()
            };
            let path = write_note(vault, &note, existing)?;
            write_index(vault)?;
            Ok(Processed {
                path,
                title: note.title,
                fallback: true,
                error: Some(error),
            })
        }
    }
}

fn fetch_article(
    vault: &Path,
    url: &str,
) -> Result<
    (
        feat_clipper::Article,
        String,
        Option<String>,
        HashMap<String, String>,
    ),
    String,
> {
    let fetched = feat_clipper::fetch(url, feat_clipper::MAX_PAGE_BYTES)?;
    if !fetched.content_type.is_empty()
        && !fetched.content_type.contains("html")
        && !fetched.content_type.contains("text/plain")
    {
        return Err(format!(
            "That URL is {} — only web pages can be saved",
            fetched.content_type
        ));
    }
    let article = feat_clipper::extract(&fetched.final_url, &fetched.text());
    let assets = links_dir(vault).join("assets");
    // Hero first (local, under links/assets/), then body images.
    // Image failures keep the remote URL; they never fail the save.
    let hero = article.hero_image.as_ref().and_then(|hero_url| {
        let mut single = article.clone();
        single.images = vec![hero_url.clone()];
        feat_clipper::download_images(&single, &assets)
            .into_values()
            .next()
            .map(|name| format!("links/assets/{name}"))
    });
    let downloaded = feat_clipper::download_images(&article, &assets);
    let rewrites = downloaded
        .into_iter()
        .map(|(remote, name)| (remote, format!("assets/{name}")))
        .collect();
    Ok((article, fetched.final_url, hero, rewrites))
}

/// Process every due queue entry, updating the persisted queue:
/// successes are removed, failures get attempts+backoff and keep
/// their fallback note path. Returns one outcome per due entry.
pub fn process_due(vault: &Path, now_unix: u64) -> Vec<Result<Processed, String>> {
    let mut queue = load_queue(vault);
    let mut outcomes = Vec::new();
    let mut kept = Vec::new();
    for mut entry in queue.entries.drain(..) {
        if entry.next_retry_unix > now_unix {
            kept.push(entry);
            continue;
        }
        match process_entry(vault, &entry) {
            Ok(processed) if !processed.fallback => outcomes.push(Ok(processed)),
            Ok(processed) => {
                entry.attempts += 1;
                entry.next_retry_unix = now_unix + backoff_secs(entry.attempts);
                entry.last_error = processed.error.clone();
                entry.note_path = Some(processed.path.to_string_lossy().into_owned());
                kept.push(entry);
                outcomes.push(Ok(processed));
            }
            Err(error) => {
                entry.attempts += 1;
                entry.next_retry_unix = now_unix + backoff_secs(entry.attempts);
                entry.last_error = Some(error.clone());
                kept.push(entry);
                outcomes.push(Err(error));
            }
        }
    }
    queue.entries = kept;
    let _ = save_queue(vault, &queue);
    outcomes
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn temp_vault(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mv-feat-links-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn normalize_strips_tracking_fragment_and_case() {
        assert_eq!(
            normalize_url("HTTPS://Example.COM:443/post/?utm_source=x&id=3#top"),
            "https://example.com/post?id=3"
        );
        assert_eq!(
            normalize_url("https://example.com/post?fbclid=abc"),
            "https://example.com/post"
        );
        assert_eq!(normalize_url("https://example.com/"), "https://example.com");
    }

    #[test]
    fn slug_and_filename() {
        assert_eq!(slugify("Hello, World!  A  Test"), "hello-world-a-test");
        assert_eq!(slugify("!!!"), "link");
        assert_eq!(
            note_filename("2026-12-27", "My Article"),
            "2026-12-27-my-article.md"
        );
    }

    #[test]
    fn note_round_trip_and_status_flip() {
        let note = LinkNote {
            title: "A \"quoted\" title".into(),
            url: "https://example.com/a".into(),
            date: "2026-12-27".into(),
            description: Some("Desc | pipe".into()),
            hero: Some("links/assets/hero.jpg".into()),
            body: "Body text".into(),
            ..LinkNote::default()
        };
        let rendered = render_note(&note);
        assert_eq!(
            frontmatter_field(&rendered, "url").as_deref(),
            Some("https://example.com/a")
        );
        assert_eq!(
            frontmatter_field(&rendered, "status").as_deref(),
            Some("unread")
        );
        assert!(rendered.contains("![](assets/hero.jpg)"));
        let flipped = set_status(&rendered, Status::Read).unwrap();
        assert_eq!(
            frontmatter_field(&flipped, "status").as_deref(),
            Some("read")
        );
        assert!(flipped.contains("Body text"));
    }

    #[test]
    fn scan_dedupe_index_and_status_on_disk() {
        let vault = temp_vault("scan");
        let note = LinkNote {
            title: "First".into(),
            url: "https://example.com/a?utm_medium=x".into(),
            date: "2026-12-27".into(),
            description: Some("One".into()),
            body: "x".into(),
            ..LinkNote::default()
        };
        let path = write_note(&vault, &note, None).unwrap();
        // Same title/date uniquifies instead of overwriting.
        let second = write_note(&vault, &note, None).unwrap();
        assert_ne!(path, second);
        std::fs::remove_file(&second).unwrap();

        assert!(find_duplicate(&vault, "https://EXAMPLE.com/a#frag").is_some());
        assert!(find_duplicate(&vault, "https://example.com/other").is_none());

        update_status(&vault, &path, Status::Archived).unwrap();
        let entries = scan_links(&vault);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].status, Status::Archived);
        let index = std::fs::read_to_string(links_dir(&vault).join("index.md")).unwrap();
        assert!(index.contains("[[2026-12-27-first|First]]"));
        assert!(index.contains("| archived |"));
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn queue_persists_dedupes_and_backs_off() {
        let vault = temp_vault("queue");
        assert!(enqueue(&vault, "https://example.com/a", "2026-12-27", 100).unwrap());
        assert!(
            !enqueue(
                &vault,
                "https://example.com/a?utm_source=y",
                "2026-12-27",
                100
            )
            .unwrap()
        );
        let queue = load_queue(&vault);
        assert_eq!(queue.entries.len(), 1);
        assert_eq!(queue.entries[0].next_retry_unix, 100);
        assert_eq!(backoff_secs(1), 60);
        assert_eq!(backoff_secs(99), 3600);
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn failed_fetch_writes_link_only_fallback_and_stays_queued() {
        let vault = temp_vault("fallback");
        // Private address: SSRF guard refuses before any network.
        enqueue(&vault, "http://127.0.0.1:9/secret", "2026-12-27", 0).unwrap();
        let outcomes = process_due(&vault, 10);
        assert_eq!(outcomes.len(), 1);
        let processed = outcomes.into_iter().next().unwrap().unwrap();
        assert!(processed.fallback);
        let contents = std::fs::read_to_string(&processed.path).unwrap();
        assert!(contents.contains("status: unread"));
        assert!(contents.contains("fetch_error:"));
        assert!(contents.contains("127.0.0.1"));
        let queue = load_queue(&vault);
        assert_eq!(queue.entries.len(), 1);
        assert_eq!(queue.entries[0].attempts, 1);
        assert_eq!(queue.entries[0].next_retry_unix, 10 + 60);
        assert!(queue.entries[0].note_path.is_some());
        // Not due yet: no second attempt.
        assert!(process_due(&vault, 20).is_empty());
        // Manual retry (toast Retry button) bypasses the backoff.
        assert_eq!(make_due(&vault, 20), 1);
        assert_eq!(process_due(&vault, 20).len(), 1);
        assert_eq!(load_queue(&vault).entries[0].attempts, 2);
        let _ = std::fs::remove_dir_all(&vault);
    }
}
