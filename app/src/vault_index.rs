//! Vault-wide index: every markdown file in the vault, parsed once, so
//! full-text search and backlinks cover notes that have never been opened.
//!
//! Notes are lazy-loaded (an unopened note's in-memory `source` is empty),
//! so scanning `Note::source` — what search and backlinks used to do —
//! silently missed most of the vault. This index is the fix: it is built
//! over all vault `.md` files on a background thread when a vault opens
//! (see `NotesApp::start_index_build`), then kept current incrementally:
//! saves, renames/moves, deletes, creations and watcher-reported external
//! changes upsert or remove single entries. Unsaved edits are *not*
//! re-indexed per keystroke; search/backlinks also scan the in-memory
//! source of open notes, which covers live edits until the next save.
//!
//! Memory: each entry keeps the note's body text (frontmatter split off)
//! plus its parsed links/tags/headings, i.e. roughly the vault's markdown
//! size in RAM — the same trade Obsidian makes. To bound pathological
//! cases, a single note's indexed body is capped at
//! [`MAX_INDEXED_BODY_BYTES`] (truncated on a char boundary, flagged in
//! [`IndexedNote::truncated`]) and the index holds at most
//! [`MAX_INDEXED_NOTES`] entries, mirroring the vault scan's cap. Search
//! is a case-insensitive substring scan (no inverted index yet); title
//! matches rank ahead of body matches.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::frontmatter;
use crate::watcher;

/// Mirrors the vault scan's `MAX_NOTES` cap in `app.rs`.
pub(crate) const MAX_INDEXED_NOTES: usize = 20_000;
/// Per-note cap on indexed body text. Notes larger than this are still
/// listed and title-searchable; only body search/links past the cap are
/// missed.
pub(crate) const MAX_INDEXED_BODY_BYTES: usize = 1024 * 1024;
/// Per-note cap on indexed frontmatter text (search only; the block
/// on disk is preserved verbatim by `frontmatter.rs` regardless).
pub(crate) const MAX_INDEXED_FRONTMATTER_BYTES: usize = 64 * 1024;

/// One outgoing link from a note.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Link {
    /// The link target as written, with any `|alias`, `#heading` and
    /// `^block` parts split off (wikilinks) or the raw destination
    /// (markdown links).
    pub(crate) target: String,
    /// Display text after `|` for wikilinks; `None` otherwise.
    pub(crate) alias: Option<String>,
    /// Heading (`#…`) or block (`^…`) fragment, without the marker.
    pub(crate) fragment: Option<String>,
    /// The fragment names a block (`[[Note^id]]` or `[[Note#^id]]`),
    /// so a destination rebuilt from this link keeps the block form.
    pub(crate) block_fragment: bool,
    /// True for `[[wikilinks]]` (including `![[embeds]]`), false for
    /// `[text](destination)` markdown links.
    pub(crate) wikilink: bool,
    /// True for an embed, `![[target]]` — a transclusion, not just a link.
    pub(crate) embed: bool,
}

/// Everything the index keeps for one note.
#[derive(Clone, Debug)]
pub(crate) struct IndexedNote {
    pub(crate) path: PathBuf,
    /// File stem, as shown in the explorer.
    pub(crate) title: String,
    /// Markdown body with frontmatter split off (possibly truncated, see
    /// [`MAX_INDEXED_BODY_BYTES`]). Shared (`Arc`) so the semantic
    /// index, dataview pages and multi-window index clones reference
    /// the same allocation instead of copying the vault's text again
    /// (Wave 16 memory); exact-sized, no capacity slack.
    pub(crate) body: Arc<str>,
    /// Raw frontmatter block (fences included), indexed for search.
    pub(crate) frontmatter: Option<String>,
    /// Frontmatter `aliases:` / `alias:` values.
    pub(crate) aliases: Vec<String>,
    /// `#tags` from the body plus frontmatter `tags:` (no leading `#`).
    pub(crate) tags: Vec<String>,
    /// ATX headings as `(level, text)`.
    pub(crate) headings: Vec<(u8, String)>,
    /// `^block-id` anchors the note carries, in document order.
    pub(crate) block_ids: Vec<String>,
    pub(crate) links: Vec<Link>,
    /// Body hit [`MAX_INDEXED_BODY_BYTES`] and was cut short.
    #[allow(dead_code)] // surfaced by tests; a future index-status UI reads it
    pub(crate) truncated: bool,
}

impl IndexedNote {
    /// Parse one note's full file contents.
    pub(crate) fn parse(path: PathBuf, title: String, contents: &str) -> Self {
        let (frontmatter, body) = frontmatter::split(contents);
        Self::from_parts(path, title, frontmatter, &body)
    }

    /// Build an entry from already-split frontmatter and body (the save
    /// path, where the app holds both).
    pub(crate) fn from_parts(
        path: PathBuf,
        title: String,
        frontmatter: Option<String>,
        body: &str,
    ) -> Self {
        let (body, truncated) = truncate_body(body);
        // The stored frontmatter is search text only; cap it too, so a
        // note that is nearly all frontmatter cannot pin unbounded RAM
        // in the index. (The note file itself is untouched.)
        let frontmatter = frontmatter.map(|raw| {
            if raw.len() <= MAX_INDEXED_FRONTMATTER_BYTES {
                raw
            } else {
                let mut end = MAX_INDEXED_FRONTMATTER_BYTES;
                while end > 0 && !raw.is_char_boundary(end) {
                    end -= 1;
                }
                raw[..end].to_string()
            }
        });
        let prose = prose_lines(&body);
        let (mut tags, aliases) = frontmatter
            .as_deref()
            .map(parse_frontmatter_fields)
            .unwrap_or_default();
        for tag in extract_tags(&prose) {
            if !tags.iter().any(|t| t.eq_ignore_ascii_case(&tag)) {
                tags.push(tag);
            }
        }
        let mut entry = Self {
            path,
            title,
            headings: extract_headings(&prose),
            block_ids: extract_block_ids(&prose),
            links: extract_links(&prose),
            body: Arc::from(body.as_str()),
            frontmatter,
            aliases,
            tags,
            truncated,
        };
        // Push-grown Vecs carry up to 2x capacity slack; at vault
        // scale that is real retained bytes per note.
        entry.aliases.shrink_to_fit();
        entry.tags.shrink_to_fit();
        entry.headings.shrink_to_fit();
        entry.block_ids.shrink_to_fit();
        entry.links.shrink_to_fit();
        if let Some(frontmatter) = &mut entry.frontmatter {
            frontmatter.shrink_to_fit();
        }
        entry
    }

    /// Search rank for an already-lowercased needle: lower is better,
    /// `None` is no match. Title first, then aliases/tags/headings, then
    /// frontmatter, then body text.
    pub(crate) fn search_rank(&self, needle_lower: &str) -> Option<u8> {
        if needle_lower.is_empty() || contains_lower(&self.title, needle_lower) {
            return Some(0);
        }
        if self
            .aliases
            .iter()
            .chain(self.tags.iter())
            .chain(self.block_ids.iter())
            .any(|value| contains_lower(value, needle_lower))
            || self
                .headings
                .iter()
                .any(|(_, text)| contains_lower(text, needle_lower))
        {
            return Some(1);
        }
        if self
            .frontmatter
            .as_deref()
            .is_some_and(|raw| contains_lower(raw, needle_lower))
        {
            return Some(2);
        }
        if contains_lower(&self.body, needle_lower) {
            return Some(3);
        }
        None
    }
}

/// The whole vault index, keyed by file path. Paths (not note indices)
/// are the key because note indices shift as notes are added/removed,
/// while paths are what the watcher and save paths already speak.
/// `Clone` so a new window can adopt the shared snapshot (see
/// `multi_window`) instead of re-parsing the vault; the clone is
/// a memory copy of already-parsed entries, no disk IO.
#[derive(Clone, Default)]
pub(crate) struct VaultIndex {
    root: Option<PathBuf>,
    entries: HashMap<PathBuf, IndexedNote>,
    /// Eligible `.md` files the last full build skipped because
    /// [`MAX_INDEXED_NOTES`] was reached. Non-zero means search,
    /// backlinks, tags and the graph silently cover only part of the
    /// vault unless the UI says so — see `truncation_notice`.
    skipped_over_cap: usize,
    /// This vault's excluded-file patterns (see
    /// `explorer_ops::is_excluded`): matching notes are never
    /// indexed, so search/backlinks/graph never see them.
    excluded: Vec<String>,
    /// Bumped on every mutation, so a pane caching index-derived
    /// rows (the Links pane's mentions) can tell when they went stale
    /// without hashing the vault.
    revision: u64,
}

impl VaultIndex {
    #[allow(dead_code)] // foundation API: tests + future index-status UI
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    /// Notes whose indexed body was cut at [`MAX_INDEXED_BODY_BYTES`].
    #[allow(dead_code)] // scale harness + tests; UI reads truncation_notice
    pub(crate) fn truncated_count(&self) -> usize {
        self.entries.values().filter(|e| e.truncated).count()
    }

    /// Eligible notes skipped by the last full build's cap.
    #[allow(dead_code)] // scale harness + tests; UI reads truncation_notice
    pub(crate) fn skipped_over_cap(&self) -> usize {
        self.skipped_over_cap
    }

    /// User-facing notice when the index does not cover the whole
    /// vault, or `None` when it does. Shown in the status bar and the
    /// search panel so a capped vault never looks fully searched.
    pub(crate) fn truncation_notice(&self) -> Option<String> {
        let truncated = self.truncated_count();
        if self.skipped_over_cap == 0 && truncated == 0 {
            return None;
        }
        let mut parts = Vec::new();
        if self.skipped_over_cap > 0 {
            parts.push(format!(
                "index capped at {} notes: {} more not searched, linked or graphed",
                self.entries.len(),
                self.skipped_over_cap
            ));
        }
        if truncated > 0 {
            parts.push(format!(
                "{truncated} note{} over {} MiB indexed only in part",
                if truncated == 1 { "" } else { "s" },
                MAX_INDEXED_BODY_BYTES / (1024 * 1024)
            ));
        }
        Some(parts.join("; "))
    }

    /// Mutation counter; see the field. Only ever compared for
    /// equality within one index's lifetime.
    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    #[allow(dead_code)] // foundation API: tests + future tags/outline panes
    pub(crate) fn get(&self, path: &Path) -> Option<&IndexedNote> {
        self.entries.get(path)
    }

    /// Every indexed note, in no particular order (the graph builder
    /// sorts by path itself).
    pub(crate) fn entries(&self) -> impl Iterator<Item = &IndexedNote> {
        self.entries.values()
    }

    /// The vault root this index was built for, if any.
    pub(crate) fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }

    /// Build the index for `root` from disk. Blocking file IO — callers
    /// run this on a background thread. Respects the same skip-list and
    /// caps as the vault scan: hidden entries, skipped directory names
    /// and symlinked directories are not descended into, only `.md`
    /// files are indexed, at most [`MAX_INDEXED_NOTES`] of them.
    pub(crate) fn build(root: &Path) -> Self {
        Self::build_with_excluded(root, &[])
    }

    /// [`Self::build`] honouring the vault's excluded-file patterns:
    /// excluded folders are not descended into and excluded notes are
    /// not indexed (nor counted against the cap).
    pub(crate) fn build_with_excluded(root: &Path, excluded: &[String]) -> Self {
        let mut index = Self {
            root: Some(root.to_path_buf()),
            entries: HashMap::new(),
            skipped_over_cap: 0,
            excluded: excluded.to_vec(),
            revision: 0,
        };
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let Ok(read_dir) = std::fs::read_dir(&dir) else {
                continue;
            };
            let mut paths: Vec<(PathBuf, Option<std::fs::FileType>)> = read_dir
                .filter_map(|entry| {
                    entry
                        .ok()
                        .map(|entry| (entry.path(), entry.file_type().ok()))
                })
                .collect();
            paths.sort_by(|a, b| a.0.cmp(&b.0));
            // Push subdirectories in reverse so traversal is in sorted
            // order (deterministic when the cap cuts the walk short).
            let mut subdirs = Vec::new();
            for (path, file_type) in paths {
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if name.starts_with('.') {
                    continue;
                }
                // DirEntry::file_type does not follow symlinks and
                // needs no extra stat on Linux.
                let Some(file_type) = file_type else {
                    continue;
                };
                if file_type.is_dir() {
                    if !watcher::is_skipped_dir(name) && !index.is_excluded_path(&path) {
                        subdirs.push(path);
                    }
                } else if file_type.is_file()
                    && !watcher::is_ignored_path(root, &path)
                    && !index.is_excluded_path(&path)
                {
                    if index.entries.len() < MAX_INDEXED_NOTES {
                        index.index_file(&path);
                    } else {
                        // Past the cap: keep walking (directory entries
                        // only, no file reads) so the skipped count the
                        // UI reports is exact, not "at least one".
                        index.skipped_over_cap += 1;
                    }
                }
            }
            stack.extend(subdirs.into_iter().rev());
        }
        index.entries.shrink_to_fit();
        index
    }

    /// Approximate bytes retained by the index (bodies, parsed
    /// metadata, map capacity): the Wave 16 memory audit yardstick.
    #[allow(dead_code)] // memory accounting for dev overlay/tests
    pub(crate) fn retained_bytes(&self) -> usize {
        let entries: usize = self
            .entries
            .iter()
            .map(|(path, note)| {
                path.as_os_str().len()
                    + note.path.as_os_str().len()
                    + note.title.capacity()
                    + note.body.len()
                    + note.frontmatter.as_ref().map_or(0, |raw| raw.capacity())
                    + note
                        .aliases
                        .iter()
                        .map(|s| s.capacity() + 24)
                        .sum::<usize>()
                    + note.tags.iter().map(|s| s.capacity() + 24).sum::<usize>()
                    + note
                        .headings
                        .iter()
                        .map(|(_, s)| s.capacity() + 32)
                        .sum::<usize>()
                    + note
                        .block_ids
                        .iter()
                        .map(|s| s.capacity() + 24)
                        .sum::<usize>()
                    + note
                        .links
                        .iter()
                        .map(|link| {
                            link.target.capacity()
                                + link.alias.as_ref().map_or(0, |s| s.capacity())
                                + link.fragment.as_ref().map_or(0, |s| s.capacity())
                                + 96
                        })
                        .sum::<usize>()
                    + 128
            })
            .sum();
        entries + self.entries.capacity() * 64
    }

    /// Whether `path` is excluded by this vault's patterns.
    pub(crate) fn is_excluded_path(&self, path: &Path) -> bool {
        let Some(root) = self.root.as_deref() else {
            return false;
        };
        crate::explorer_ops::rel_key(root, path)
            .is_some_and(|rel| crate::explorer_ops::is_excluded(&self.excluded, &rel))
    }

    /// Adopt new excluded patterns, dropping entries they now cover.
    /// (Entries they no longer cover come back via a rebuild.)
    pub(crate) fn set_excluded(&mut self, excluded: Vec<String>) {
        self.excluded = excluded;
        self.revision += 1;
        let root = self.root.clone();
        if let Some(root) = root {
            let excluded = self.excluded.clone();
            self.entries.retain(|path, _| {
                crate::explorer_ops::rel_key(&root, path)
                    .is_none_or(|rel| !crate::explorer_ops::is_excluded(&excluded, &rel))
            });
        }
    }

    /// Read and index one file from disk, replacing any existing entry.
    /// Returns false (and drops any stale entry) when the file cannot be
    /// read, so a vanished note never lingers in search results.
    pub(crate) fn index_file(&mut self, path: &Path) -> bool {
        self.revision += 1;
        // A `.todo` board is never a note entry, whatever path
        // asked to index it (rename across the boundary, stale
        // pending set, external creation).
        if crate::todo_format::is_todo_path(path) || self.is_excluded_path(path) {
            self.entries.remove(path);
            return false;
        }
        match read_index_prefix(path) {
            Some((bytes, file_truncated)) => {
                let contents = String::from_utf8_lossy(&bytes);
                let title = title_for_path(path);
                let mut entry = IndexedNote::parse(path.to_path_buf(), title, &contents);
                entry.truncated = entry.truncated || file_truncated;
                self.entries.insert(path.to_path_buf(), entry);
                true
            }
            None => {
                self.entries.remove(path);
                false
            }
        }
    }

    /// Index content the app already holds in memory (the save path),
    /// avoiding a re-read of the file just written.
    pub(crate) fn upsert_content(
        &mut self,
        path: &Path,
        title: &str,
        frontmatter: Option<&str>,
        body: &str,
    ) {
        if self.is_excluded_path(path) {
            self.revision += 1;
            self.entries.remove(path);
            return;
        }
        let entry = IndexedNote::from_parts(
            path.to_path_buf(),
            title.to_string(),
            frontmatter.map(str::to_string),
            body,
        );
        self.revision += 1;
        self.entries.insert(path.to_path_buf(), entry);
    }

    /// Every indexed path (link rewriting uses this to tell whether a
    /// note name is unambiguous across the vault).
    pub(crate) fn paths(&self) -> Vec<PathBuf> {
        self.entries.keys().cloned().collect()
    }

    pub(crate) fn remove(&mut self, path: &Path) {
        self.revision += 1;
        self.entries.remove(path);
    }

    /// Drop every entry under `dir` (a deleted folder).
    pub(crate) fn remove_prefix(&mut self, dir: &Path) {
        self.revision += 1;
        self.entries.retain(|path, _| !path.starts_with(dir));
    }

    /// Re-key an entry after a rename/move, keeping its parsed content
    /// (the file's bytes did not change). Falls back to reading the new
    /// path when there was no entry to move.
    pub(crate) fn rename(&mut self, from: &Path, to: &Path) {
        self.revision += 1;
        if crate::todo_format::is_todo_path(to) || self.is_excluded_path(to) {
            self.entries.remove(from);
            self.entries.remove(to);
            return;
        }
        match self.entries.remove(from) {
            Some(mut entry) => {
                entry.path = to.to_path_buf();
                entry.title = title_for_path(to);
                self.entries.insert(to.to_path_buf(), entry);
            }
            None => {
                self.index_file(to);
            }
        }
    }

    /// Paths of notes matching `needle`, best rank first, then title.
    /// Covers every indexed note whether or not it has been opened.
    #[allow(dead_code)] // the app ranks via rank_path; this is the plain API
    pub(crate) fn search(&self, needle: &str) -> Vec<PathBuf> {
        let needle = needle.trim().to_lowercase();
        if needle.is_empty() {
            return Vec::new();
        }
        let mut hits: Vec<(u8, &str, PathBuf)> = self
            .entries
            .values()
            .filter_map(|entry| {
                entry
                    .search_rank(&needle)
                    .map(|rank| (rank, entry.title.as_str(), entry.path.clone()))
            })
            .collect();
        hits.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| cmp_lower(a.1, b.1))
                .then_with(|| a.2.cmp(&b.2))
        });
        hits.into_iter().map(|(_, _, path)| path).collect()
    }

    /// Every indexed note's path and tags, sorted by path — the Tags
    /// pane's source (it merges in unsaved notes itself).
    pub(crate) fn tag_entries(&self) -> Vec<(PathBuf, Vec<String>)> {
        let mut out: Vec<(PathBuf, Vec<String>)> = self
            .entries
            .values()
            .map(|entry| (entry.path.clone(), entry.tags.clone()))
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Whether the entry at `path` matches an already-lowercased needle.
    pub(crate) fn matches_path(&self, path: &Path, needle_lower: &str) -> bool {
        self.entries
            .get(path)
            .is_some_and(|entry| entry.search_rank(needle_lower).is_some())
    }

    /// Rank of the entry at `path` for an already-lowercased needle.
    /// (The search panel ranks via `search.rs` BM25 now; this stays as
    /// the plain per-note API alongside `search`/`matches_path`.)
    #[allow(dead_code)]
    pub(crate) fn rank_path(&self, path: &Path, needle_lower: &str) -> Option<u8> {
        self.entries
            .get(path)
            .and_then(|entry| entry.search_rank(needle_lower))
    }

    /// Paths of indexed notes linking to the note identified by
    /// `title`/`path`. Wikilink targets match the title, file stem,
    /// frontmatter aliases, or vault-relative path (all
    /// case-insensitive, `.md` suffix optional); markdown links also
    /// resolve relative to the linking note's folder. The target note
    /// itself is excluded.
    pub(crate) fn backlinks(&self, title: &str, path: Option<&Path>) -> Vec<PathBuf> {
        let mut names: Vec<String> = vec![title.to_lowercase()];
        if let Some(path) = path {
            names.push(title_for_path(path).to_lowercase());
            if let Some(entry) = self.entries.get(path) {
                names.extend(entry.aliases.iter().map(|alias| alias.to_lowercase()));
            }
            if let Some(root) = &self.root
                && let Ok(relative) = path.strip_prefix(root)
            {
                names.push(strip_md_extension(&relative.to_string_lossy()).to_lowercase());
            }
        }
        names.sort();
        names.dedup();

        let mut out: Vec<PathBuf> = self
            .entries
            .values()
            .filter(|entry| Some(entry.path.as_path()) != path)
            .filter(|entry| {
                entry
                    .links
                    .iter()
                    .any(|link| link_targets(link, &entry.path, &names, path))
            })
            .map(|entry| entry.path.clone())
            .collect();
        out.sort();
        out
    }
}

/// How much of a note file the indexer will read: the body cap plus
/// slack for a frontmatter block. Reading the whole file first and
/// truncating after (the old behaviour) meant a multi-GB `.md` — a
/// binary renamed, a log file dropped in the vault — was slurped
/// into RAM on every index build and watcher update.
const MAX_INDEXED_FILE_BYTES: u64 = (MAX_INDEXED_BODY_BYTES + 256 * 1024) as u64;

/// Read at most [`MAX_INDEXED_FILE_BYTES`] of `path`; the flag says
/// the file continues past what was read. `None` when unreadable.
fn read_index_prefix(path: &Path) -> Option<(Vec<u8>, bool)> {
    use std::io::Read as _;
    let mut file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    // One byte past the cap tells us whether the file was truncated.
    file.by_ref()
        .take(MAX_INDEXED_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    let truncated = bytes.len() as u64 > MAX_INDEXED_FILE_BYTES;
    bytes.truncate(MAX_INDEXED_FILE_BYTES as usize);
    Some((bytes, truncated))
}

fn title_for_path(path: &Path) -> String {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("Untitled")
        .to_string()
}

fn truncate_body(body: &str) -> (String, bool) {
    if body.len() <= MAX_INDEXED_BODY_BYTES {
        return (body.to_string(), false);
    }
    let mut end = MAX_INDEXED_BODY_BYTES;
    while end > 0 && !body.is_char_boundary(end) {
        end -= 1;
    }
    (body[..end].to_string(), true)
}

/// Case-insensitive substring check against an already-lowercased
/// needle. The ASCII fast path avoids lowercasing the (potentially
/// large) haystack on every keystroke of a search.
pub(crate) fn contains_lower(haystack: &str, needle_lower: &str) -> bool {
    find_lower(haystack, needle_lower, 0).is_some()
}

/// Byte offset of the first case-insensitive match of the
/// already-lowercased `needle_lower` at or after `from`, or `None`.
/// The ASCII path scans for the needle's first byte (either case)
/// and only compares full windows at candidate positions — no
/// haystack copy, and no per-window iterator overhead, which is
/// what made a 10k-note body scan cost hundreds of milliseconds.
pub(crate) fn find_lower(haystack: &str, needle_lower: &str, from: usize) -> Option<usize> {
    if needle_lower.is_empty() {
        return Some(from.min(haystack.len()));
    }
    if !needle_lower.is_ascii() {
        // Rare (non-ASCII needle): fall back to a lowered copy.
        return haystack[from.min(haystack.len())..]
            .to_lowercase()
            .find(needle_lower)
            .map(|pos| from + pos);
    }
    let hay = haystack.as_bytes();
    let needle = needle_lower.as_bytes();
    if needle.len() > hay.len() || from > hay.len() - needle.len() {
        return None;
    }
    let first = needle[0];
    let first_upper = first.to_ascii_uppercase();
    let last_start = hay.len() - needle.len();
    let mut i = from;
    while i <= last_start {
        // Advance to the next candidate first byte.
        while i <= last_start && hay[i] != first && hay[i] != first_upper {
            i += 1;
        }
        if i > last_start {
            return None;
        }
        if hay[i..i + needle.len()].eq_ignore_ascii_case(needle) {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Case-insensitive ordering without allocating lowercased copies
/// (sort comparators run O(n log n) times).
pub(crate) fn cmp_lower(a: &str, b: &str) -> std::cmp::Ordering {
    a.chars()
        .flat_map(char::to_lowercase)
        .cmp(b.chars().flat_map(char::to_lowercase))
}

/// Body lines with fenced code blocks removed and inline code spans
/// blanked, so links/tags/headings are not harvested from code samples.
/// Line structure is preserved (one entry per surviving line).
fn prose_lines(body: &str) -> Vec<Cow<'_, str>> {
    let mut lines = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    for line in body.lines() {
        let trimmed = line.trim_start();
        let fence_run = trimmed
            .chars()
            .next()
            .filter(|c| *c == '`' || *c == '~')
            .map(|c| (c, trimmed.chars().take_while(|ch| *ch == c).count()))
            .filter(|(_, count)| *count >= 3);
        match fence {
            Some((marker, len)) => {
                if let Some((c, count)) = fence_run
                    && c == marker
                    && count >= len
                {
                    fence = None;
                }
                continue;
            }
            None => {
                if let Some(run) = fence_run {
                    fence = Some(run);
                    continue;
                }
            }
        }
        // Borrow the line unless inline code must be blanked: the
        // index parses every note at vault open, and copying every
        // line of every note was pure allocation churn.
        lines.push(if line.contains('`') {
            Cow::Owned(blank_inline_code(line))
        } else {
            Cow::Borrowed(line)
        });
    }
    lines
}

/// Replace inline code spans (backtick runs) with spaces.
fn blank_inline_code(line: &str) -> String {
    if !line.contains('`') {
        return line.to_string();
    }
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '`' {
            out.push(c);
            continue;
        }
        let mut run = 1;
        while chars.peek() == Some(&'`') {
            chars.next();
            run += 1;
        }
        // Collect until a closing run of the same length; an unclosed
        // run is literal text, kept as-is.
        let rest: String = chars.clone().collect();
        match find_backtick_run(&rest, run) {
            Some((start, end)) => {
                for _ in 0..run {
                    out.push(' ');
                }
                for _ in rest[..start].chars() {
                    out.push(' ');
                }
                for _ in 0..run {
                    out.push(' ');
                }
                for _ in 0..rest[..end].chars().count() {
                    chars.next();
                }
            }
            None => {
                for _ in 0..run {
                    out.push('`');
                }
            }
        }
    }
    out
}

/// Byte range of the first run of exactly `run` backticks in `text`
/// (a longer run contains a closing run of `run` at its start).
fn find_backtick_run(text: &str, run: usize) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            if i - start >= run {
                return Some((start, start + run));
            }
        } else {
            i += 1;
        }
    }
    None
}

/// ATX headings (`#` … `######`) from prose lines. Setext headings are
/// not extracted (v1).
pub(crate) fn extract_headings<S: AsRef<str>>(lines: &[S]) -> Vec<(u8, String)> {
    let mut headings = Vec::new();
    for line in lines {
        let line = line.as_ref();
        let trimmed = line.trim_start();
        // Up to three leading spaces still count as a heading; four is
        // an indented code block.
        if line.len() - trimmed.len() > 3 {
            continue;
        }
        let level = trimmed.chars().take_while(|c| *c == '#').count();
        if level == 0 || level > 6 {
            continue;
        }
        let rest = &trimmed[level..];
        if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
            continue;
        }
        let text = rest.trim().trim_end_matches('#').trim();
        if !text.is_empty() {
            headings.push((level as u8, text.to_string()));
        }
    }
    headings
}

/// `^block-id` anchors from prose lines: a trailing ` ^id` on a
/// paragraph, heading or list item, or a lone `^id` line anchoring the
/// block before it. The same spelling [`markdown::Text::trailing_block_id`]
/// recognises in a parsed document.
pub(crate) fn extract_block_ids<S: AsRef<str>>(lines: &[S]) -> Vec<String> {
    let mut ids = Vec::new();
    for line in lines {
        let line = line.as_ref().trim_end();
        let Some((before, id)) = line.rsplit_once('^') else {
            continue;
        };
        if !before.is_empty() && !before.ends_with(char::is_whitespace) {
            continue;
        }
        if markdown::is_block_id(id) && !ids.iter().any(|seen| seen == id) {
            ids.push(id.to_string());
        }
    }
    ids
}

/// `#tags` from prose lines, by the markdown crate's one scanner
/// — the same reading live preview paints and clicks, so the
/// index never counts a tag the page does not show (or misses one
/// it does). Deduped case-insensitively, first spelling kept.
pub(crate) fn extract_tags<S: AsRef<str>>(lines: &[S]) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();
    for line in lines {
        for tag in markdown::tags::inline_tags(line.as_ref(), None) {
            if !tags.iter().any(|t| t.eq_ignore_ascii_case(&tag.name)) {
                tags.push(tag.name);
            }
        }
    }
    tags
}

/// Wikilinks and markdown links from prose lines.
pub(crate) fn extract_links<S: AsRef<str>>(lines: &[S]) -> Vec<Link> {
    let mut links = Vec::new();
    for line in lines {
        let line = line.as_ref();
        // Merge both kinds back into document order.
        let mut found: Vec<(usize, Link)> = Vec::new();
        extract_wikilinks(line, &mut found);
        extract_markdown_links(line, &mut found);
        found.sort_by_key(|(pos, _)| *pos);
        links.extend(found.into_iter().map(|(_, link)| link));
    }
    links
}

/// Links in a note body, with the index's prose rules (fenced and
/// inline code excluded) — the Links pane's outgoing list over the
/// live buffer, which the index has not seen yet.
pub(crate) fn links_in_body(body: &str) -> Vec<Link> {
    extract_links(&prose_lines(body))
}

fn extract_wikilinks(line: &str, links: &mut Vec<(usize, Link)>) {
    let mut offset = 0;
    let mut rest = line;
    while let Some(open) = rest.find("[[") {
        let after = &rest[open + 2..];
        let Some(close) = after.find("]]") else {
            break;
        };
        let inner = &after[..close];
        // A nested `[[` before the close means the first was literal.
        if !inner.contains("[[") && !inner.contains('\n') {
            let (target_part, alias) = match inner.split_once('|') {
                Some((target, alias)) => (target, Some(alias.trim().to_string())),
                None => (inner, None),
            };
            let (target, fragment, block_fragment) = split_fragment(target_part.trim());
            if !target.is_empty() || fragment.is_some() {
                let embed = rest[..open].ends_with('!') && !rest[..open].ends_with("\\!");
                links.push((
                    offset + open,
                    Link {
                        target,
                        alias: alias.filter(|a| !a.is_empty()),
                        fragment,
                        block_fragment,
                        wikilink: true,
                        embed,
                    },
                ));
            }
        }
        offset += open + 2 + close + 2;
        rest = &after[close + 2..];
    }
}

/// Split `Target#Heading` / `Target^block` into target, fragment,
/// and whether the fragment names a block.
fn split_fragment(target: &str) -> (String, Option<String>, bool) {
    for marker in ['#', '^'] {
        if let Some((before, after)) = target.split_once(marker) {
            let fragment = after.trim();
            let block_fragment = marker == '^' || fragment.starts_with('^');
            return (
                before.trim().to_string(),
                (!fragment.is_empty()).then(|| fragment.to_string()),
                block_fragment,
            );
        }
    }
    (target.to_string(), None, false)
}

fn extract_markdown_links(line: &str, links: &mut Vec<(usize, Link)>) {
    let mut offset = 0;
    let mut rest = line;
    while let Some(open) = rest.find("](") {
        // Must be a `[...](...)`: a `[` somewhere before on this line,
        // and not the second half of a wikilink.
        let before = &rest[..open];
        let after = &rest[open + 2..];
        let Some(close) = after.find(')') else {
            break;
        };
        let destination = after[..close].trim();
        if before.contains('[') && !before.ends_with('[') {
            let target = parse_link_destination(destination);
            if !target.is_empty() {
                let (target, fragment, block_fragment) = split_fragment(&target);
                links.push((
                    offset + open,
                    Link {
                        target,
                        alias: None,
                        fragment,
                        block_fragment,
                        wikilink: false,
                        embed: false,
                    },
                ));
            }
        }
        offset += open + 2 + close + 1;
        rest = &after[close + 1..];
    }
}

/// `[text](<target with spaces> "title")` / `[text](target "title")`.
fn parse_link_destination(destination: &str) -> String {
    if let Some(stripped) = destination.strip_prefix('<')
        && let Some(end) = stripped.find('>')
    {
        return stripped[..end].trim().to_string();
    }
    destination
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_string()
}

/// Frontmatter `tags:` and `aliases:`/`alias:` values, parsed with a
/// deliberately small YAML subset: inline lists (`tags: [a, b]`),
/// scalars (`tags: a`), and block lists (`- item` lines under the key).
/// This is indexing only — the raw block is preserved verbatim elsewhere
/// and never rewritten from these values.
pub(crate) fn parse_frontmatter_fields(raw: &str) -> (Vec<String>, Vec<String>) {
    let mut tags = Vec::new();
    let mut aliases = Vec::new();
    let mut current: Option<&str> = None;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed == "---" || trimmed == "..." || trimmed.is_empty() {
            continue;
        }
        if let Some(item) = trimmed.strip_prefix("- ") {
            match current {
                Some("tags") => push_field(&mut tags, item),
                Some("aliases") => push_field(&mut aliases, item),
                _ => {}
            }
            continue;
        }
        // A top-level `key: value` (no leading indentation).
        if !line.starts_with([' ', '\t'])
            && let Some((key, value)) = line.split_once(':')
        {
            let key = key.trim().to_ascii_lowercase();
            current = match key.as_str() {
                "tags" | "tag" => Some("tags"),
                "aliases" | "alias" => Some("aliases"),
                _ => None,
            };
            let value = value.trim();
            if value.is_empty() {
                continue;
            }
            let values: Vec<&str> = match value.strip_prefix('[').and_then(|v| v.strip_suffix(']'))
            {
                Some(inner) => inner.split(',').collect(),
                None => vec![value],
            };
            for value in values {
                match current {
                    Some("tags") => push_field(&mut tags, value),
                    Some("aliases") => push_field(&mut aliases, value),
                    _ => {}
                }
            }
        }
    }
    (tags, aliases)
}

fn push_field(out: &mut Vec<String>, value: &str) {
    let value = value
        .trim()
        .trim_matches(['"', '\''])
        .trim()
        .trim_start_matches('#')
        .trim();
    if !value.is_empty() && !out.iter().any(|v| v.eq_ignore_ascii_case(value)) {
        out.push(value.to_string());
    }
}

/// Whether `link` (found in the note at `source_path`) points at the
/// note whose lowercase names are `names` / whose file is `target_path`.
fn link_targets(
    link: &Link,
    source_path: &Path,
    names: &[String],
    target_path: Option<&Path>,
) -> bool {
    let raw = link.target.trim();
    if raw.is_empty() {
        return false;
    }
    // External destinations never point at a vault note.
    if raw.contains("://") || raw.starts_with("mailto:") || raw.starts_with('#') {
        return false;
    }
    // Fast path (the overwhelmingly common wikilink): no percent
    // escapes or backslashes, so compare case-insensitively in
    // place instead of allocating a normalised copy per link —
    // backlinks() runs this over every link in the vault.
    if raw.is_ascii() && !raw.contains(['%', '\\']) {
        let trimmed =
            strip_md_extension(raw.trim_start_matches(['/', '.']).trim_start_matches('/'));
        if names.iter().any(|name| name.eq_ignore_ascii_case(trimmed)) {
            return true;
        }
        let basename = trimmed.rsplit('/').next().unwrap_or_default();
        if names.iter().any(|name| name.eq_ignore_ascii_case(basename)) {
            return true;
        }
        if link.wikilink {
            return false;
        }
        // Markdown relative-path resolution below still applies.
    }
    let decoded = percent_decode(raw);
    let normalized = strip_md_extension(
        decoded
            .trim_start_matches(['/', '.'])
            .trim_start_matches('/'),
    )
    .replace('\\', "/")
    .to_lowercase();
    if names.iter().any(|name| name == &normalized) {
        return true;
    }
    // A bare name matches by title/stem/alias even when written with a
    // folder prefix that no longer matches (Obsidian resolves wikilinks
    // by name); duplicate titles can therefore both collect the
    // backlink, which is the documented v1 behaviour.
    let basename = normalized.rsplit('/').next().unwrap_or_default();
    if names.iter().any(|name| name == basename) {
        return true;
    }
    // Markdown links are usually relative paths: resolve against the
    // linking note's folder and compare files directly.
    if !link.wikilink
        && let Some(target_path) = target_path
        && let Some(dir) = source_path.parent()
    {
        let mut resolved = dir.join(&decoded);
        if resolved.extension().is_none() {
            resolved.set_extension("md");
        }
        if resolved == target_path {
            return true;
        }
    }
    false
}

fn strip_md_extension(value: &str) -> &str {
    if value.len() >= 3 && value[value.len() - 3..].eq_ignore_ascii_case(".md") {
        &value[..value.len() - 3]
    } else {
        value
    }
}

/// Minimal `%XX` decoding for link destinations (`My%20Note.md`).
fn percent_decode(value: &str) -> String {
    if !value.contains('%') {
        return value.to_string();
    }
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_value(bytes[i + 1]), hex_value(bytes[i + 2]))
        {
            out.push(hi * 16 + lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prose(body: &str) -> Vec<std::borrow::Cow<'_, str>> {
        prose_lines(body)
    }

    fn temp_vault(name: &str) -> PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let unique = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "mindvault-index-test-{name}-{}-{unique}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp vault");
        dir
    }

    fn write(path: &Path, contents: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent");
        }
        std::fs::write(path, contents).expect("write note");
    }

    #[test]
    fn wikilinks_parse_alias_heading_block_and_embed() {
        let links = extract_links(&prose(
            "See [[Target Note]], [[Target|display]], [[Target#Section]], \
             [[Target^block1]], ![[Image Note]] and [[folder/Deep]].",
        ));
        let targets: Vec<&str> = links.iter().map(|l| l.target.as_str()).collect();
        assert_eq!(
            targets,
            [
                "Target Note",
                "Target",
                "Target",
                "Target",
                "Image Note",
                "folder/Deep"
            ]
        );
        assert_eq!(links[1].alias.as_deref(), Some("display"));
        assert_eq!(links[2].fragment.as_deref(), Some("Section"));
        assert_eq!(links[3].fragment.as_deref(), Some("block1"));
        assert!(links.iter().all(|l| l.wikilink));
        // Only the `![[Image Note]]` is an embed.
        let embeds: Vec<bool> = links.iter().map(|l| l.embed).collect();
        assert_eq!(embeds, [false, false, false, false, true, false]);
    }

    #[test]
    fn block_ids_extract_trailing_and_standalone_anchors() {
        let lines = prose(
            "A paragraph ^para-1\n\n- a list item ^item_2\n\n| a | b |\n^table1\n\n\
             not 2^10, nor ^id with trailing words, nor [[Note#^linked]]\n\n```\n^fenced\n```\n",
        );
        assert_eq!(extract_block_ids(&lines), ["para-1", "item_2", "table1"]);

        // And an indexed note is findable by the anchors it carries.
        let entry = IndexedNote::parse(
            PathBuf::from("/v/Note.md"),
            "Note".into(),
            "A paragraph ^para-1\n",
        );
        assert_eq!(entry.block_ids, ["para-1"]);
        assert_eq!(entry.search_rank("para-1"), Some(1));
    }

    #[test]
    fn markdown_links_parse_and_skip_wikilinks() {
        let links = extract_links(&prose(
            "[a](Other%20Note.md) [b](<folder/Spaced Note.md> \"title\") \
             ![img](pic.png) [web](https://example.com) [[Wiki]]",
        ));
        let targets: Vec<&str> = links.iter().map(|l| l.target.as_str()).collect();
        assert_eq!(
            targets,
            [
                "Other%20Note.md",
                "folder/Spaced Note.md",
                "pic.png",
                "https://example.com",
                "Wiki"
            ]
        );
        assert!(!links[0].wikilink);
        assert!(links[4].wikilink);
    }

    #[test]
    fn links_and_tags_skip_code() {
        let body =
            "Real [[Kept]] #kept\n\n```\n[[Fenced]] #fenced\n```\n\n`[[Inline]] #inline` done\n";
        let lines = prose(body);
        let links = extract_links(&lines);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target, "Kept");
        assert_eq!(extract_tags(&lines), ["kept"]);
    }

    #[test]
    fn tags_avoid_headings_numbers_and_urls() {
        let tags = extract_tags(&prose(
            "# Heading\n##Sub\nText #project/alpha and #done-2026, (#paren) \
             not #123 or http://x.test/#fragment or a#b.",
        ));
        assert_eq!(tags, ["project/alpha", "done-2026", "paren"]);
    }

    #[test]
    fn headings_extract_levels_and_strip_closing_hashes() {
        let headings = extract_headings(&prose(
            "# One\n\n### Three ##\nnot # a heading\n    # indented code\n####### too deep\n",
        ));
        assert_eq!(headings, [(1, "One".to_string()), (3, "Three".to_string())]);
    }

    #[test]
    fn frontmatter_tags_and_aliases_parse() {
        let (tags, aliases) = parse_frontmatter_fields(
            "---\ntitle: Hi\ntags: [alpha, \"beta\"]\naliases:\n  - First Alias\n  - second\n---\n",
        );
        assert_eq!(tags, ["alpha", "beta"]);
        assert_eq!(aliases, ["First Alias", "second"]);

        let (tags, aliases) = parse_frontmatter_fields("---\ntag: solo\nalias: One\n---\n");
        assert_eq!(tags, ["solo"]);
        assert_eq!(aliases, ["One"]);
    }

    #[test]
    fn build_indexes_unopened_notes_and_respects_skip_list() {
        let vault = temp_vault("build");
        write(&vault.join("Alpha.md"), "# Alpha\n\nquixotic body text\n");
        write(&vault.join("sub/Beta.md"), "Links [[Alpha]] #beta\n");
        write(&vault.join("node_modules/Skip.md"), "quixotic skipped\n");
        write(&vault.join(".hidden/Skip.md"), "quixotic hidden\n");
        write(&vault.join(".dotfile.md"), "quixotic dotfile\n");
        write(&vault.join("notes.txt"), "quixotic text\n");

        let index = VaultIndex::build(&vault);
        assert_eq!(index.len(), 2);
        // Full-text search finds content of a note never opened.
        assert_eq!(index.search("quixotic"), [vault.join("Alpha.md")]);
        assert_eq!(index.search("beta"), [vault.join("sub/Beta.md")]);
        // Backlinks find the unopened linking note.
        assert_eq!(
            index.backlinks("Alpha", Some(&vault.join("Alpha.md"))),
            [vault.join("sub/Beta.md")]
        );
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn build_honours_excluded_patterns() {
        let vault = temp_vault("excluded");
        write(&vault.join("Keep.md"), "findme keep\n");
        write(&vault.join("archive/Old.md"), "findme old\n");
        write(&vault.join("drafts/Secret.md"), "findme secret\n");
        write(&vault.join("scratch.tmp.md"), "findme tmp\n");
        let patterns = vec!["archive".to_string(), "drafts/**".to_string()];
        let mut index = VaultIndex::build_with_excluded(&vault, &patterns);
        assert_eq!(index.len(), 2);
        assert_eq!(index.search("findme").len(), 2);
        // Incremental indexing refuses excluded paths too.
        assert!(!index.index_file(&vault.join("archive/Old.md")));
        index.upsert_content(&vault.join("drafts/Secret.md"), "Secret", None, "findme");
        assert_eq!(index.len(), 2);
        // Adopting a wider pattern purges what it now covers.
        index.set_excluded(vec!["*.tmp.md".to_string()]);
        assert!(index.get(&vault.join("scratch.tmp.md")).is_none());
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn search_ranks_title_before_body() {
        let vault = temp_vault("rank");
        write(&vault.join("Zebra.md"), "nothing here\n");
        write(&vault.join("Apple.md"), "mentions zebra in the body\n");
        let index = VaultIndex::build(&vault);
        assert_eq!(
            index.search("zebra"),
            [vault.join("Zebra.md"), vault.join("Apple.md")]
        );
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn backlinks_match_alias_heading_and_relative_markdown_links() {
        let vault = temp_vault("backlinks");
        write(
            &vault.join("Target.md"),
            "---\naliases: [The Target]\n---\n# Target\n",
        );
        write(&vault.join("ByAlias.md"), "See [[the target]]\n");
        write(&vault.join("ByHeading.md"), "See [[Target#Part]]\n");
        write(&vault.join("sub/ByPath.md"), "See [t](../Target.md)\n");
        write(&vault.join("Unrelated.md"), "See [[Elsewhere]]\n");
        let index = VaultIndex::build(&vault);
        let mut links = index.backlinks("Target", Some(&vault.join("Target.md")));
        links.sort();
        assert_eq!(
            links,
            [
                vault.join("ByAlias.md"),
                vault.join("ByHeading.md"),
                vault.join("sub/ByPath.md"),
            ]
        );
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn update_remove_and_rename_entries() {
        let vault = temp_vault("update");
        let alpha = vault.join("Alpha.md");
        write(&alpha, "first version\n");
        let mut index = VaultIndex::build(&vault);
        assert_eq!(index.search("first"), std::slice::from_ref(&alpha));

        // Save path: upsert in-memory content.
        index.upsert_content(&alpha, "Alpha", None, "second version [[Beta]]\n");
        assert!(index.search("first").is_empty());
        assert_eq!(index.search("second"), std::slice::from_ref(&alpha));
        assert_eq!(index.backlinks("Beta", None), std::slice::from_ref(&alpha));

        // Rename re-keys and retitles.
        let renamed = vault.join("Renamed.md");
        index.rename(&alpha, &renamed);
        assert!(index.get(&alpha).is_none());
        assert_eq!(
            index.get(&renamed).map(|e| e.title.as_str()),
            Some("Renamed")
        );

        // External edit re-read from disk; deletion drops the entry.
        write(&renamed, "third version\n");
        assert!(index.index_file(&renamed));
        assert_eq!(index.search("third"), std::slice::from_ref(&renamed));
        index.remove(&renamed);
        assert_eq!(index.len(), 0);
        assert!(!index.index_file(&vault.join("Missing.md")));
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn huge_note_file_is_indexed_from_a_capped_prefix() {
        // A sparse 64 MiB `.md` (binary renamed, log dropped in the
        // vault): indexing must read only the capped prefix, flag the
        // entry truncated, and keep the note title-searchable.
        let vault = temp_vault("huge");
        let path = vault.join("Huge.md");
        let file = std::fs::File::create(&path).expect("create huge note");
        file.set_len(64 * 1024 * 1024).expect("sparse huge note");
        drop(file);
        let mut index = VaultIndex::default();
        assert!(index.index_file(&path));
        let entry = index.get(&path).expect("huge note indexed");
        assert!(entry.truncated);
        assert!(entry.body.len() <= MAX_INDEXED_BODY_BYTES);
        assert_eq!(index.search("huge"), std::slice::from_ref(&path));
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[cfg(unix)]
    #[test]
    fn index_build_survives_a_symlink_loop() {
        let vault = temp_vault("loop");
        write(&vault.join("Real.md"), "real\n");
        std::fs::create_dir_all(vault.join("sub")).expect("sub dir");
        std::os::unix::fs::symlink(&vault, vault.join("sub/loop")).expect("loop link");
        std::os::unix::fs::symlink(vault.join("Real.md"), vault.join("Link.md"))
            .expect("note link");
        // Returns (does not hang/recurse) and indexes the real note
        // exactly once; symlinked dirs/notes are not descended into.
        let index = VaultIndex::build(&vault);
        assert_eq!(index.len(), 1);
        assert!(index.get(&vault.join("Real.md")).is_some());
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn todo_boards_are_never_indexed_as_notes() {
        let vault = temp_vault("todo-index");
        write(&vault.join("Note.md"), "# Note\n");
        write(&vault.join("Board.todo"), "");
        write(&vault.join("Upper.TODO"), "{\"version\":1}");
        let mut index = VaultIndex::build(&vault);
        assert_eq!(index.len(), 1);
        assert!(!index.index_file(&vault.join("Board.todo")));
        index.rename(&vault.join("Note.md"), &vault.join("Renamed.todo"));
        assert_eq!(index.len(), 0);
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn remove_prefix_drops_folder_entries() {
        let vault = temp_vault("prefix");
        write(&vault.join("keep/A.md"), "a\n");
        write(&vault.join("drop/B.md"), "b\n");
        write(&vault.join("drop/nested/C.md"), "c\n");
        let mut index = VaultIndex::build(&vault);
        index.remove_prefix(&vault.join("drop"));
        assert_eq!(index.len(), 1);
        assert!(index.get(&vault.join("keep/A.md")).is_some());
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn oversized_body_is_truncated_not_dropped() {
        let body = "x".repeat(MAX_INDEXED_BODY_BYTES + 10);
        let entry = IndexedNote::from_parts(PathBuf::from("/v/Big.md"), "Big".into(), None, &body);
        assert!(entry.truncated);
        assert_eq!(entry.body.len(), MAX_INDEXED_BODY_BYTES);
        assert_eq!(entry.search_rank("big"), Some(0));
    }

    #[test]
    fn contains_lower_finds_case_insensitive_matches() {
        assert!(contains_lower("Hello World", "world"));
        assert!(contains_lower("Hello World", "hello"));
        assert!(contains_lower("aaaa", "aa"));
        assert!(!contains_lower("Hello", "worlds"));
        assert!(!contains_lower("hi", "hello"));
        assert!(contains_lower("anything", ""));
        assert_eq!(find_lower("aXbXc", "x", 0), Some(1));
        assert_eq!(find_lower("aXbXc", "x", 2), Some(3));
        assert_eq!(find_lower("abc", "x", 0), None);
    }

    #[test]
    fn truncation_notice_reports_caps() {
        let vault = temp_vault("notice");
        write(&vault.join("Alpha.md"), "body\n");
        let mut index = VaultIndex::build(&vault);
        assert_eq!(index.truncation_notice(), None);
        index.skipped_over_cap = 30_000;
        let notice = index.truncation_notice().expect("notice");
        assert!(notice.contains("30000 more not searched"), "{notice}");
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn frontmatter_is_searchable_and_split_from_body() {
        let entry = IndexedNote::parse(
            PathBuf::from("/v/Note.md"),
            "Note".into(),
            "---\nstatus: quixotic\ntags: [alpha]\n---\nBody text.\n",
        );
        assert_eq!(&*entry.body, "Body text.\n");
        assert_eq!(entry.tags, ["alpha"]);
        assert_eq!(entry.search_rank("quixotic"), Some(2));
        assert_eq!(entry.search_rank("alpha"), Some(1));
    }

    #[test]
    fn backlinks_follow_rename_and_delete_lifecycle() {
        let vault = temp_vault("backlink-lifecycle");
        write(&vault.join("Old.md"), "# Old\n");
        write(&vault.join("Linker.md"), "See [[Old]]\n");
        let mut index = VaultIndex::build(&vault);
        assert_eq!(
            index.backlinks("Old", Some(&vault.join("Old.md"))),
            [vault.join("Linker.md")]
        );
        // Rename the target and rewrite the link (what the app does);
        // backlinks must now answer under the new name only.
        std::fs::rename(vault.join("Old.md"), vault.join("New.md")).expect("rename");
        index.rename(&vault.join("Old.md"), &vault.join("New.md"));
        index.upsert_content(&vault.join("Linker.md"), "Linker", None, "See [[New]]\n");
        assert!(index.backlinks("Old", None).is_empty());
        assert_eq!(
            index.backlinks("New", Some(&vault.join("New.md"))),
            [vault.join("Linker.md")]
        );
        // Deleting the linking note removes the backlink.
        index.remove(&vault.join("Linker.md"));
        assert!(
            index
                .backlinks("New", Some(&vault.join("New.md")))
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn self_link_is_not_its_own_backlink() {
        let vault = temp_vault("self-link");
        write(&vault.join("Loop.md"), "See [[Loop]] and [[Other]]\n");
        write(&vault.join("Other.md"), "plain\n");
        let index = VaultIndex::build(&vault);
        assert!(
            index
                .backlinks("Loop", Some(&vault.join("Loop.md")))
                .is_empty()
        );
        assert_eq!(
            index.backlinks("Other", Some(&vault.join("Other.md"))),
            [vault.join("Loop.md")]
        );
        let _ = std::fs::remove_dir_all(&vault);
    }
}
