//! Pure file-explorer logic (Wave 9): sort modes and manual order,
//! excluded-file patterns, multi-selection, move planning and folder
//! notes. Everything here is path/string arithmetic with no GPUI and no
//! filesystem access except through caller-supplied predicates, so the
//! rules the explorer paints by are unit-testable without a window.
//!
//! The app layer (`app::paint` / `app::vault_changes`) owns the state
//! and the side effects; this module only decides.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// How explorer rows are ordered within one folder. Folders always
/// paint before files (Obsidian's tree); the mode orders each group.
///
/// Persisted per vault as a string (`explorer_sort` in
/// `.mindvault/state.json`); the legacy `sort_alpha` bool maps onto
/// [`SortMode::NameAsc`] either way it was set, because both of its
/// positions were name order (case-sensitive vs not).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SortMode {
    /// Name, A→Z, case-insensitive (Obsidian's default).
    #[default]
    NameAsc,
    /// Name, Z→A, case-insensitive.
    NameDesc,
    /// The user's own order ([`manual_rank`]); unranked entries follow
    /// in name order so a new file never vanishes into the middle.
    Manual,
}

impl SortMode {
    pub(crate) fn id(self) -> &'static str {
        match self {
            SortMode::NameAsc => "name-asc",
            SortMode::NameDesc => "name-desc",
            SortMode::Manual => "manual",
        }
    }

    pub(crate) fn from_id(id: Option<&str>) -> Self {
        match id {
            Some("name-desc") => SortMode::NameDesc,
            Some("manual") => SortMode::Manual,
            _ => SortMode::NameAsc,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            SortMode::NameAsc => "Sort: name A to Z",
            SortMode::NameDesc => "Sort: name Z to A",
            SortMode::Manual => "Sort: manual order (drag onto a file to reorder)",
        }
    }

    /// The header button cycles through the three modes.
    pub(crate) fn next(self) -> Self {
        match self {
            SortMode::NameAsc => SortMode::NameDesc,
            SortMode::NameDesc => SortMode::Manual,
            SortMode::Manual => SortMode::NameAsc,
        }
    }
}

/// How the explorer presents the vault (Wave 11, Navigator parity).
/// Persisted per vault as a string (`explorer_mode` in
/// `.mindvault/state.json`), like [`SortMode`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ExplorerMode {
    /// The classic nested file tree.
    #[default]
    Tree,
    /// Folder tree above, the selected folder's notes (with previews)
    /// below — the Notebook Navigator layout.
    Navigator,
}

impl ExplorerMode {
    pub(crate) fn id(self) -> &'static str {
        match self {
            ExplorerMode::Tree => "tree",
            ExplorerMode::Navigator => "navigator",
        }
    }

    pub(crate) fn from_id(id: Option<&str>) -> Self {
        match id {
            Some("navigator") => ExplorerMode::Navigator,
            _ => ExplorerMode::Tree,
        }
    }

    pub(crate) fn toggled(self) -> Self {
        match self {
            ExplorerMode::Tree => ExplorerMode::Navigator,
            ExplorerMode::Navigator => ExplorerMode::Tree,
        }
    }
}

/// A one-line preview of a note body for the navigator list: the first
/// prose line, markdown furniture stripped, whitespace collapsed,
/// capped so a huge first line cannot paint unbounded text. Headings,
/// fences, tables, quotes, list markers and frontmatter fences are
/// skipped or unwrapped; an all-furniture body previews as empty.
pub(crate) fn note_preview(body: &str) -> String {
    const MAX: usize = 160;
    let mut in_fence = false;
    for raw in body.lines() {
        let line = raw.trim();
        if line.starts_with("```") || line.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence
            || line.is_empty()
            || line.starts_with('#')
            || line.starts_with('|')
            || line == "---"
            || line == "***"
        {
            continue;
        }
        let line = line
            .trim_start_matches('>')
            .trim_start()
            .trim_start_matches(['-', '*', '+'])
            .trim_start();
        // Task checkboxes and ordered-list numbers are furniture too.
        let line = line
            .strip_prefix("[ ] ")
            .or_else(|| line.strip_prefix("[x] "))
            .or_else(|| line.strip_prefix("[X] "))
            .unwrap_or(line);
        let line = match line.split_once(". ") {
            Some((head, rest)) if !head.is_empty() && head.chars().all(|c| c.is_ascii_digit()) => {
                rest
            }
            _ => line,
        };
        let collapsed: String = line
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .replace("**", "")
            .replace("__", "")
            .replace('`', "");
        if collapsed.is_empty() {
            continue;
        }
        if collapsed.chars().count() > MAX {
            let cut: String = collapsed.chars().take(MAX).collect();
            return format!("{}…", cut.trim_end());
        }
        return collapsed;
    }
    String::new()
}

/// The vault pill's hover text (Obsidian reference #26): the full
/// vault path, then the file/folder counts. No vault open says so
/// instead of inventing a path.
pub(crate) fn vault_pill_tooltip(path: Option<&Path>, files: usize, folders: usize) -> String {
    match path {
        Some(path) => format!(
            "{}\n{} {}, {} {}",
            path.display(),
            files,
            if files == 1 { "file" } else { "files" },
            folders,
            if folders == 1 { "folder" } else { "folders" },
        ),
        None => "No vault open — click to open one".to_string(),
    }
}

/// Vault-relative key for a path, `/`-separated on every platform —
/// the identity manual order, selection and exclusion all share.
/// `None` when `path` is not inside `vault`.
pub(crate) fn rel_key(vault: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(vault).ok()?;
    let parts: Vec<String> = relative
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            std::path::Component::Prefix(_)
            | std::path::Component::RootDir
            | std::path::Component::CurDir
            | std::path::Component::ParentDir => None,
        })
        .collect();
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

/// Rank of each manually ordered key. Bounded by the caller (the
/// persisted list is capped on restore); building the map is linear
/// and the tree cache keeps it off the per-frame path.
pub(crate) fn manual_rank(order: &[String]) -> HashMap<&str, usize> {
    order
        .iter()
        .enumerate()
        .map(|(rank, key)| (key.as_str(), rank))
        .collect()
}

/// Compare two sibling entries under `mode`. `key` is the entry's
/// vault-relative key (for manual rank), `name` its display name.
pub(crate) fn compare_entries(
    mode: SortMode,
    rank: &HashMap<&str, usize>,
    a_key: Option<&str>,
    a_name: &str,
    b_key: Option<&str>,
    b_name: &str,
) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let by_name = a_name
        .to_lowercase()
        .cmp(&b_name.to_lowercase())
        .then_with(|| a_name.cmp(b_name));
    match mode {
        SortMode::NameAsc => by_name,
        SortMode::NameDesc => by_name.reverse(),
        SortMode::Manual => {
            let a_rank = a_key.and_then(|key| rank.get(key).copied());
            let b_rank = b_key.and_then(|key| rank.get(key).copied());
            match (a_rank, b_rank) {
                (Some(a), Some(b)) => a.cmp(&b).then(by_name),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => by_name,
            }
        }
    }
}

/// Move `key` to sit immediately before `before` in the manual order,
/// seeding the order with `siblings` (the folder's current visible
/// order) when it does not mention them yet. Returns the new order,
/// capped so a hostile state file cannot grow it without bound.
pub(crate) fn manual_reorder(
    order: &[String],
    siblings: &[String],
    key: &str,
    before: Option<&str>,
) -> Vec<String> {
    const MAX_MANUAL_ORDER: usize = 20_000;
    let mut out: Vec<String> = order.to_vec();
    for sibling in siblings {
        if !out.contains(sibling) {
            out.push(sibling.clone());
        }
    }
    out.retain(|entry| entry != key);
    let at = before
        .and_then(|before| out.iter().position(|entry| entry == before))
        .unwrap_or(out.len());
    out.insert(at, key.to_string());
    out.truncate(MAX_MANUAL_ORDER);
    out
}

/// Swap `key` with its previous/next sibling in the manual order
/// (the context-menu path, for folders whose drop means "move into").
pub(crate) fn manual_step(
    order: &[String],
    siblings: &[String],
    key: &str,
    down: bool,
) -> Vec<String> {
    let seeded = manual_reorder(order, siblings, key, None);
    // `seeded` has `key` last; rebuild from the sibling order instead:
    // the visible order is the truth the user is stepping through.
    let mut visible: Vec<String> = siblings.to_vec();
    let Some(at) = visible.iter().position(|entry| entry == key) else {
        return seeded;
    };
    let swap_with = if down {
        at.checked_add(1).filter(|next| *next < visible.len())
    } else {
        at.checked_sub(1)
    };
    if let Some(other) = swap_with {
        visible.swap(at, other);
    }
    // Persist the full sibling order, keeping unrelated entries.
    let mut out: Vec<String> = order
        .iter()
        .filter(|entry| !siblings.contains(entry))
        .cloned()
        .collect();
    out.extend(visible);
    out
}

// ---- excluded files ----------------------------------------------------

/// Caps for the excluded-pattern list: enough for real vaults, small
/// enough that matching stays cheap on a 5k-file scan.
pub(crate) const MAX_EXCLUDED_PATTERNS: usize = 64;
pub(crate) const MAX_PATTERN_CHARS: usize = 256;

/// Parse the settings field: patterns separated by commas, semicolons
/// or newlines. Blank and over-long entries are dropped, duplicates
/// removed, the list capped.
pub(crate) fn parse_patterns(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in text.split([',', ';', '\n']) {
        let pattern = raw.trim().trim_matches('/').trim().to_string();
        if pattern.is_empty() || pattern.chars().count() > MAX_PATTERN_CHARS {
            continue;
        }
        if !out.contains(&pattern) {
            out.push(pattern);
        }
        if out.len() >= MAX_EXCLUDED_PATTERNS {
            break;
        }
    }
    out
}

/// Sanitize a persisted pattern list the same way.
pub(crate) fn sanitize_patterns(patterns: &[String]) -> Vec<String> {
    parse_patterns(&patterns.join(","))
}

/// Whether vault-relative `rel` (either separator) is excluded by any
/// pattern. Matching is case-insensitive. Pattern forms:
///
/// * `archive` — a folder or file named `archive` anywhere, and
///   everything under a folder so named;
/// * `drafts/private` — that path and everything under it;
/// * `*.tmp`, `notes/*.md` — `*`/`?` within one segment;
/// * `**/private/**`, `drafts/**` — `**` spans segments.
pub(crate) fn is_excluded(patterns: &[String], rel: &str) -> bool {
    if patterns.is_empty() {
        return false;
    }
    let rel = rel.replace('\\', "/").trim_matches('/').to_lowercase();
    if rel.is_empty() {
        return false;
    }
    let segments: Vec<&str> = rel.split('/').collect();
    patterns.iter().any(|pattern| {
        let pattern = pattern.replace('\\', "/").trim_matches('/').to_lowercase();
        if pattern.is_empty() {
            return false;
        }
        if !pattern.contains(['*', '?']) {
            // Plain name/path: the path itself, anything under it, or
            // (for a single name) any segment with that name — so
            // `archive` catches `projects/archive/old.md`.
            if rel == pattern || rel.starts_with(&format!("{pattern}/")) {
                return true;
            }
            return !pattern.contains('/') && segments.contains(&pattern.as_str());
        }
        let pattern_segments: Vec<&str> = pattern.split('/').collect();
        // A single-segment glob (`*.tmp`) matches that name at any depth.
        if pattern_segments.len() == 1 {
            return segments
                .iter()
                .any(|segment| glob_segment(pattern_segments[0], segment));
        }
        // A glob that matches a leading run of segments excludes the
        // whole subtree under it (`drafts/**`, `*.tmp` files alike:
        // for files the full match below is the same thing).
        glob_segments(&pattern_segments, &segments)
            || (1..segments.len()).any(|end| glob_segments(&pattern_segments, &segments[..end]))
    })
}

/// Segment-wise glob: `**` matches zero or more segments, `*`/`?`
/// match inside one segment.
fn glob_segments(pattern: &[&str], path: &[&str]) -> bool {
    if pattern.is_empty() {
        return path.is_empty();
    }
    if pattern[0] == "**" {
        return (0..=path.len()).any(|skip| glob_segments(&pattern[1..], &path[skip..]));
    }
    !path.is_empty()
        && glob_segment(pattern[0], path[0])
        && glob_segments(&pattern[1..], &path[1..])
}

/// One segment's `*`/`?` glob (classic two-pointer with backtracking).
fn glob_segment(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let (mut p, mut t) = (0usize, 0usize);
    let (mut star, mut star_text) = (None::<usize>, 0usize);
    while t < text.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some(p);
            star_text = t;
            p += 1;
        } else if let Some(star_at) = star {
            p = star_at + 1;
            star_text += 1;
            t = star_text;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == '*' {
        p += 1;
    }
    p == pattern.len()
}

// ---- multi-selection ---------------------------------------------------

/// What a click did to the selection, for the caller's anchor bookkeeping.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClickKind {
    /// Plain click: selection is just this row.
    Replace,
    /// Ctrl/Cmd+click: this row toggled in/out.
    Toggle,
    /// Shift+click: the anchor..=row range (replacing, Obsidian-style;
    /// Ctrl+Shift adds the range).
    Range,
}

/// Apply an explorer click to `selected` (row keys, in row order in
/// `rows`). Returns the kind and the new anchor key. Pure: the caller
/// decides what a plain click additionally opens/toggles.
pub(crate) fn apply_click(
    selected: &mut BTreeSet<String>,
    anchor: Option<&str>,
    rows: &[String],
    clicked: &str,
    toggle: bool,
    range: bool,
) -> (ClickKind, Option<String>) {
    if range
        && let Some(anchor) = anchor
        && let (Some(from), Some(to)) = (
            rows.iter().position(|row| row == anchor),
            rows.iter().position(|row| row == clicked),
        )
    {
        if !toggle {
            selected.clear();
        }
        let (lo, hi) = if from <= to { (from, to) } else { (to, from) };
        for row in &rows[lo..=hi] {
            selected.insert(row.clone());
        }
        return (ClickKind::Range, Some(anchor.to_string()));
    }
    if toggle {
        if !selected.remove(clicked) {
            selected.insert(clicked.to_string());
        }
        return (ClickKind::Toggle, Some(clicked.to_string()));
    }
    selected.clear();
    selected.insert(clicked.to_string());
    (ClickKind::Replace, Some(clicked.to_string()))
}

// ---- move planning -----------------------------------------------------

/// One planned move: `source` lands at `destination` (full path).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PlannedMove {
    pub(crate) source: PathBuf,
    pub(crate) destination: PathBuf,
}

/// Plan moving `sources` into `dest_dir`. Nothing is touched; the
/// caller executes the plan and reports `problems` verbatim.
///
/// Rules: duplicates and anything already inside a selected folder
/// are dropped (moving the folder moves them); a folder cannot move
/// into itself or a descendant; an entry already in `dest_dir` is a
/// no-op, not an error; a name that already exists at the destination
/// (or two sources with the same name) is a conflict — reported and
/// left where it is, never overwritten or silently renamed.
pub(crate) fn plan_moves(
    sources: &[PathBuf],
    dest_dir: &Path,
    exists: impl Fn(&Path) -> bool,
) -> (Vec<PlannedMove>, Vec<String>) {
    let mut problems = Vec::new();
    let mut unique: Vec<PathBuf> = Vec::new();
    for source in sources {
        if !unique.contains(source) {
            unique.push(source.clone());
        }
    }
    // Drop descendants of other selected entries.
    let roots: Vec<PathBuf> = unique
        .iter()
        .filter(|source| {
            !unique
                .iter()
                .any(|other| other != *source && source.starts_with(other))
        })
        .cloned()
        .collect();

    let mut planned: Vec<PlannedMove> = Vec::new();
    let mut claimed: HashSet<PathBuf> = HashSet::new();
    for source in roots {
        let Some(name) = source.file_name() else {
            problems.push(format!("{} has no name to move", source.display()));
            continue;
        };
        if dest_dir == source || dest_dir.starts_with(&source) {
            problems.push(format!(
                "\u{201c}{}\u{201d} cannot be moved into itself",
                name.to_string_lossy()
            ));
            continue;
        }
        let destination = dest_dir.join(name);
        if destination == source {
            continue; // already there
        }
        if exists(&destination) || !claimed.insert(destination.clone()) {
            problems.push(format!(
                "\u{201c}{}\u{201d} already exists in \u{201c}{}\u{201d}; left where it is",
                name.to_string_lossy(),
                dest_dir
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| dest_dir.display().to_string())
            ));
            continue;
        }
        planned.push(PlannedMove {
            source,
            destination,
        });
    }
    (planned, problems)
}

/// Validate a new folder name (single path component). Returns the
/// trimmed name or a user-facing reason. Path separators, `.`/`..`,
/// NUL and trailing dots/spaces (Windows) are rejected; leading dots
/// are allowed (`.config`-style folders are legitimate in a vault).
pub(crate) fn validate_folder_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err("Folder name cannot be empty".into());
    }
    if name == "." || name == ".." {
        return Err(format!("\u{201c}{name}\u{201d} is not a folder name"));
    }
    if name.contains(['/', '\\', '\0']) {
        return Err("Folder name cannot contain path separators".into());
    }
    if name.ends_with('.') {
        return Err("Folder name cannot end with a dot".into());
    }
    Ok(name.to_string())
}

/// Validate a note title typed inline (explorer rename / inline
/// title). The title *is* the file stem, so a trailing `.md` the
/// user typed is dropped and anything that cannot be one file-name
/// component is rejected with a reason the field can show.
pub(crate) fn validate_note_name(raw: &str) -> Result<String, String> {
    let mut name = raw.trim();
    if name.len() >= 3 && name[name.len() - 3..].eq_ignore_ascii_case(".md") {
        name = name[..name.len() - 3].trim_end();
    }
    if name.is_empty() {
        return Err("Name cannot be empty".into());
    }
    if name == "." || name == ".." {
        return Err(format!("\u{201c}{name}\u{201d} is not a note name"));
    }
    if name.contains(['/', '\\', '\0', '<', '>', ':', '"', '|', '?', '*']) {
        return Err("Name cannot contain / \\ < > : \" | ? *".into());
    }
    if name.ends_with('.') {
        return Err("Name cannot end with a dot".into());
    }
    Ok(name.to_string())
}

/// The path an in-app save prompt writes: `raw` as a single file
/// name inside `dir`, with `extension` appended when the user did
/// not type one. Separators are rejected, never honoured — the
/// prompt saves beside the note, "Save as…" is the escape hatch.
pub(crate) fn save_prompt_path(dir: &Path, raw: &str, extension: &str) -> Result<PathBuf, String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err("File name cannot be empty".into());
    }
    if name.contains(['/', '\\', '\0']) || name == "." || name == ".." {
        return Err("File name cannot contain path separators".into());
    }
    let mut path = dir.join(name);
    if path.extension().is_none() && !extension.is_empty() {
        path.set_extension(extension);
    }
    Ok(path)
}

/// First free `name`, `name 1`, `name 2`, … in `dir` (the export
/// default: never silently overwrite an earlier export).
pub(crate) fn unique_save_path(
    dir: &Path,
    file_name: &str,
    exists: impl Fn(&Path) -> bool,
) -> PathBuf {
    let candidate = dir.join(file_name);
    if !exists(&candidate) {
        return candidate;
    }
    let path = Path::new(file_name);
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| file_name.to_string());
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    for n in 1..1000 {
        let candidate = dir.join(format!("{stem} {n}{ext}"));
        if !exists(&candidate) {
            return candidate;
        }
    }
    candidate
}

/// Directory a folder entry names on disk, from its leaf-to-root
/// chain of `(name, path)`. A real path anywhere in the chain
/// anchors the virtual names below it; otherwise the chain hangs
/// under the vault. This is what keeps "New note" inside a
/// right-clicked virtual folder instead of the vault root.
pub(crate) fn folder_chain_dir(
    vault: Option<&Path>,
    chain: &[(String, Option<PathBuf>)],
) -> Option<PathBuf> {
    let mut parts: Vec<&str> = Vec::new();
    for (name, path) in chain {
        if let Some(path) = path {
            let mut dir = path.clone();
            for part in parts.iter().rev() {
                dir.push(part);
            }
            return Some(dir);
        }
        parts.push(name);
    }
    let mut dir = vault?.to_path_buf();
    for part in parts.iter().rev() {
        dir.push(part);
    }
    Some(dir)
}

/// Plan renaming folder `old` to sibling `new_name`. Collision (a
/// different entry already there, case-insensitively on the caller's
/// `exists` check) is an error, never an overwrite. Renaming to the
/// same name is a no-op error the caller can report quietly.
pub(crate) fn plan_folder_rename(
    old: &Path,
    new_name: &str,
    exists: impl Fn(&Path) -> bool,
) -> Result<PlannedMove, String> {
    let name = validate_folder_name(new_name)?;
    let parent = old
        .parent()
        .ok_or_else(|| "That folder has no parent to rename within".to_string())?;
    let destination = parent.join(&name);
    if destination == old {
        return Err(format!("\u{201c}{name}\u{201d} is already its name"));
    }
    if exists(&destination) {
        return Err(format!(
            "\u{201c}{name}\u{201d} already exists here; nothing was renamed"
        ));
    }
    Ok(PlannedMove {
        source: old.to_path_buf(),
        destination,
    })
}

// ---- folder notes ------------------------------------------------------

/// The note that represents a folder, if one of `note_titles_in_folder`
/// matches: `<Folder>.md` first (the folder-notes convention), then
/// `index.md`, then `_index.md`. Case-insensitive; returns the title
/// as it exists so the caller can find the note.
pub(crate) fn folder_note_title<'a>(
    folder_name: &str,
    note_titles_in_folder: &[&'a str],
) -> Option<&'a str> {
    let wanted = [
        folder_name.to_lowercase(),
        "index".to_string(),
        "_index".to_string(),
    ];
    for want in &wanted {
        if let Some(title) = note_titles_in_folder
            .iter()
            .find(|title| title.to_lowercase() == *want)
        {
            return Some(title);
        }
    }
    None
}

/// The file name a created folder note gets: `<Folder>.md`.
pub(crate) fn folder_note_file_name(folder_name: &str) -> String {
    format!("{folder_name}.md")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    #[test]
    fn explorer_modes_round_trip_and_toggle() {
        for mode in [ExplorerMode::Tree, ExplorerMode::Navigator] {
            assert_eq!(ExplorerMode::from_id(Some(mode.id())), mode);
        }
        assert_eq!(ExplorerMode::from_id(None), ExplorerMode::Tree);
        assert_eq!(ExplorerMode::from_id(Some("bogus")), ExplorerMode::Tree);
        assert_eq!(ExplorerMode::Tree.toggled(), ExplorerMode::Navigator);
        assert_eq!(ExplorerMode::Navigator.toggled(), ExplorerMode::Tree);
    }

    #[test]
    fn note_preview_skips_furniture_and_caps() {
        assert_eq!(
            note_preview("# Title\n\nFirst **prose** line.\nSecond."),
            "First prose line."
        );
        assert_eq!(note_preview("- [ ] buy milk"), "buy milk");
        assert_eq!(note_preview("1. ordered item"), "ordered item");
        assert_eq!(note_preview("> quoted words"), "quoted words");
        assert_eq!(note_preview("```\ncode\n```\n\nafter fence"), "after fence");
        assert_eq!(note_preview("# Only\n\n| a | b |\n"), "");
        assert_eq!(note_preview(""), "");
        let long = "word ".repeat(80);
        let preview = note_preview(&long);
        assert!(preview.chars().count() <= 161, "{preview}");
        assert!(preview.ends_with('…'));
    }

    #[test]
    fn vault_pill_tooltip_shows_path_and_counts() {
        assert_eq!(
            vault_pill_tooltip(Some(Path::new("/home/u/vault")), 251, 98),
            "/home/u/vault\n251 files, 98 folders"
        );
        assert_eq!(
            vault_pill_tooltip(Some(Path::new("/v")), 1, 1),
            "/v\n1 file, 1 folder"
        );
        assert!(vault_pill_tooltip(None, 0, 0).contains("No vault open"));
    }

    #[test]
    fn sort_modes_round_trip_and_cycle() {
        for mode in [SortMode::NameAsc, SortMode::NameDesc, SortMode::Manual] {
            assert_eq!(SortMode::from_id(Some(mode.id())), mode);
        }
        assert_eq!(SortMode::from_id(None), SortMode::NameAsc);
        assert_eq!(SortMode::from_id(Some("bogus")), SortMode::NameAsc);
        assert_eq!(SortMode::NameAsc.next().next().next(), SortMode::NameAsc);
    }

    #[test]
    fn name_sort_is_case_insensitive_and_reversible() {
        let rank = HashMap::new();
        let ord = |mode, a: &str, b: &str| compare_entries(mode, &rank, None, a, None, b);
        assert_eq!(
            ord(SortMode::NameAsc, "apple", "Banana"),
            std::cmp::Ordering::Less
        );
        assert_eq!(
            ord(SortMode::NameDesc, "apple", "Banana"),
            std::cmp::Ordering::Greater
        );
    }

    #[test]
    fn manual_sort_ranks_first_then_name() {
        let order = keys(&["b.md", "a.md"]);
        let rank = manual_rank(&order);
        let ord = |a_key: &str, a: &str, b_key: &str, b: &str| {
            compare_entries(SortMode::Manual, &rank, Some(a_key), a, Some(b_key), b)
        };
        assert_eq!(ord("b.md", "b", "a.md", "a"), std::cmp::Ordering::Less);
        // Ranked beats unranked; unranked fall back to name order.
        assert_eq!(ord("a.md", "a", "z.md", "z"), std::cmp::Ordering::Less);
        assert_eq!(ord("y.md", "y", "z.md", "z"), std::cmp::Ordering::Less);
    }

    #[test]
    fn manual_reorder_seeds_siblings_and_moves_before() {
        let siblings = keys(&["a.md", "b.md", "c.md"]);
        let order = manual_reorder(&[], &siblings, "c.md", Some("a.md"));
        assert_eq!(order, keys(&["c.md", "a.md", "b.md"]));
        // Reordering again keeps the rest of the order intact.
        let order = manual_reorder(&order, &siblings, "c.md", None);
        assert_eq!(order, keys(&["a.md", "b.md", "c.md"]));
    }

    #[test]
    fn manual_step_swaps_with_neighbour_and_stops_at_ends() {
        let siblings = keys(&["a.md", "b.md", "c.md"]);
        assert_eq!(
            manual_step(&[], &siblings, "b.md", false),
            keys(&["b.md", "a.md", "c.md"])
        );
        assert_eq!(
            manual_step(&[], &siblings, "a.md", false),
            keys(&["a.md", "b.md", "c.md"])
        );
        assert_eq!(
            manual_step(&[], &siblings, "c.md", true),
            keys(&["a.md", "b.md", "c.md"])
        );
    }

    #[test]
    fn excluded_plain_names_paths_and_globs() {
        let patterns = keys(&[
            "archive",
            "drafts/private",
            "*.tmp",
            "**/secret/**",
            "notes/*.md",
        ]);
        for rel in [
            "archive",
            "archive/old.md",
            "projects/archive/old.md",
            "drafts/private/plan.md",
            "scratch.tmp",
            "deep/nested/file.tmp",
            "a/secret/b.md",
            "secret/top.md",
            "notes/todo.md",
            "ARCHIVE/OLD.MD",
        ] {
            assert!(is_excluded(&patterns, rel), "{rel} should be excluded");
        }
        for rel in [
            "archived/old.md",
            "drafts/public/plan.md",
            "notes/sub/todo.md",
            "secretary.md",
            "readme.md",
        ] {
            assert!(!is_excluded(&patterns, rel), "{rel} should be visible");
        }
        assert!(!is_excluded(&[], "archive/old.md"));
    }

    #[test]
    fn pattern_parsing_caps_and_dedupes() {
        assert_eq!(
            parse_patterns(" archive, *.tmp\narchive; drafts/** "),
            keys(&["archive", "*.tmp", "drafts/**"])
        );
        let many = (0..200)
            .map(|n| format!("p{n}"))
            .collect::<Vec<_>>()
            .join(",");
        assert_eq!(parse_patterns(&many).len(), MAX_EXCLUDED_PATTERNS);
    }

    #[test]
    fn multi_select_toggle_range_and_replace() {
        let rows = keys(&["a", "b", "c", "d", "e"]);
        let mut selected = BTreeSet::new();
        let (kind, anchor) = apply_click(&mut selected, None, &rows, "b", false, false);
        assert_eq!(kind, ClickKind::Replace);
        assert_eq!(selected, BTreeSet::from(["b".to_string()]));

        // Shift+click extends from the anchor, either direction.
        let (kind, anchor) = apply_click(&mut selected, anchor.as_deref(), &rows, "d", false, true);
        assert_eq!(kind, ClickKind::Range);
        assert_eq!(
            selected,
            keys(&["b", "c", "d"]).into_iter().collect::<BTreeSet<_>>()
        );
        let (_, anchor) = apply_click(&mut selected, anchor.as_deref(), &rows, "a", false, true);
        assert_eq!(
            selected,
            keys(&["a", "b"]).into_iter().collect::<BTreeSet<_>>()
        );

        // Ctrl+click toggles one row without disturbing the rest.
        let (kind, _) = apply_click(&mut selected, anchor.as_deref(), &rows, "e", true, false);
        assert_eq!(kind, ClickKind::Toggle);
        assert_eq!(
            selected,
            keys(&["a", "b", "e"]).into_iter().collect::<BTreeSet<_>>()
        );
        apply_click(&mut selected, None, &rows, "e", true, false);
        assert_eq!(
            selected,
            keys(&["a", "b"]).into_iter().collect::<BTreeSet<_>>()
        );

        // Ctrl+Shift adds a range instead of replacing.
        apply_click(&mut selected, Some("d"), &rows, "e", true, true);
        assert_eq!(
            selected,
            keys(&["a", "b", "d", "e"])
                .into_iter()
                .collect::<BTreeSet<_>>()
        );

        // Plain click collapses back to one.
        apply_click(&mut selected, None, &rows, "c", false, false);
        assert_eq!(selected, BTreeSet::from(["c".to_string()]));
    }

    #[test]
    fn move_plan_dedupes_drops_descendants_and_reports_conflicts() {
        let dest = Path::new("/vault/target");
        let sources = vec![
            PathBuf::from("/vault/a.md"),
            PathBuf::from("/vault/a.md"),
            PathBuf::from("/vault/folder"),
            PathBuf::from("/vault/folder/inner.md"),
            PathBuf::from("/vault/target/already.md"),
            PathBuf::from("/vault/clash.md"),
            PathBuf::from("/vault/other/clash.md"),
        ];
        let (planned, problems) = plan_moves(&sources, dest, |path| {
            path == Path::new("/vault/target/clash.md")
        });
        let destinations: Vec<PathBuf> = planned.iter().map(|m| m.destination.clone()).collect();
        assert_eq!(
            destinations,
            vec![
                PathBuf::from("/vault/target/a.md"),
                PathBuf::from("/vault/target/folder"),
            ]
        );
        // Both clash.md sources conflict: one with the existing file,
        // one because the name is already claimed... the first is
        // refused for existing, so the second is refused too (exists).
        assert_eq!(problems.len(), 2);
        assert!(problems.iter().all(|p| p.contains("clash.md")));
    }

    #[test]
    fn move_plan_refuses_folder_into_itself() {
        let (planned, problems) = plan_moves(
            &[PathBuf::from("/vault/folder")],
            Path::new("/vault/folder/sub"),
            |_| false,
        );
        assert!(planned.is_empty());
        assert_eq!(problems.len(), 1);
        // Into its own parent is a no-op, not an error.
        let (planned, problems) = plan_moves(
            &[PathBuf::from("/vault/folder")],
            Path::new("/vault"),
            |_| false,
        );
        assert!(planned.is_empty() && problems.is_empty());
    }

    #[test]
    fn folder_note_prefers_same_name_then_index() {
        assert_eq!(
            folder_note_title("Projects", &["index", "Projects", "Other"]),
            Some("Projects")
        );
        assert_eq!(
            folder_note_title("Projects", &["Index", "Other"]),
            Some("Index")
        );
        assert_eq!(folder_note_title("Projects", &["_index"]), Some("_index"));
        assert_eq!(folder_note_title("Projects", &["Other"]), None);
        assert_eq!(folder_note_file_name("Projects"), "Projects.md");
    }

    #[test]
    fn rel_keys_are_slash_separated() {
        assert_eq!(
            rel_key(Path::new("/vault"), Path::new("/vault/a/b.md")).as_deref(),
            Some("a/b.md")
        );
        assert_eq!(rel_key(Path::new("/vault"), Path::new("/vault")), None);
        assert_eq!(
            rel_key(Path::new("/vault"), Path::new("/elsewhere/b.md")),
            None
        );
    }
    #[test]
    fn folder_rename_validation_and_collision() {
        assert_eq!(validate_folder_name("  Notes  ").unwrap(), "Notes");
        assert!(validate_folder_name("").is_err());
        assert!(validate_folder_name("a/b").is_err());
        assert!(validate_folder_name("..").is_err());
        assert!(validate_folder_name("trailing.").is_err());
        assert_eq!(validate_folder_name(".config").unwrap(), ".config");
        let old = Path::new("/vault/Old");
        let plan = plan_folder_rename(old, "New", |_| false).unwrap();
        assert_eq!(plan.destination, PathBuf::from("/vault/New"));
        assert!(plan_folder_rename(old, "Old", |_| true).is_err());
        assert!(plan_folder_rename(old, "Taken", |p| p.ends_with("Taken")).is_err());
    }

    #[test]
    fn note_name_validation() {
        assert_eq!(validate_note_name("  My note  ").unwrap(), "My note");
        assert_eq!(validate_note_name("My note.md").unwrap(), "My note");
        assert_eq!(validate_note_name("My note.MD").unwrap(), "My note");
        assert!(validate_note_name("").is_err());
        assert!(validate_note_name(".md").is_err());
        assert!(validate_note_name("a/b").is_err());
        assert!(validate_note_name("a\\b").is_err());
        assert!(validate_note_name("..").is_err());
        assert!(validate_note_name("trailing.").is_err());
        assert!(validate_note_name("what?").is_err());
    }

    #[test]
    fn save_prompt_path_stays_in_dir() {
        let dir = Path::new("/vault/Academic");
        assert_eq!(
            save_prompt_path(dir, "notes", "html").unwrap(),
            PathBuf::from("/vault/Academic/notes.html")
        );
        assert_eq!(
            save_prompt_path(dir, "notes.htm", "html").unwrap(),
            PathBuf::from("/vault/Academic/notes.htm")
        );
        assert!(save_prompt_path(dir, "../escape", "html").is_err());
        assert!(save_prompt_path(dir, "sub/notes", "html").is_err());
        assert!(save_prompt_path(dir, "  ", "html").is_err());
    }

    #[test]
    fn folder_chain_dir_resolves_virtual_folders() {
        let vault = Path::new("/vault");
        // Real folder.
        assert_eq!(
            folder_chain_dir(
                Some(vault),
                &[("Academic".into(), Some(PathBuf::from("/vault/Academic")))]
            ),
            Some(PathBuf::from("/vault/Academic"))
        );
        // Virtual child of a real folder.
        assert_eq!(
            folder_chain_dir(
                Some(vault),
                &[
                    ("final".into(), None),
                    ("Academic".into(), Some(PathBuf::from("/vault/Academic"))),
                ]
            ),
            Some(PathBuf::from("/vault/Academic/final"))
        );
        // Fully virtual nested chain under the vault.
        assert_eq!(
            folder_chain_dir(Some(vault), &[("b".into(), None), ("a".into(), None)]),
            Some(PathBuf::from("/vault/a/b"))
        );
        assert_eq!(folder_chain_dir(None, &[("a".into(), None)]), None);
    }

    #[test]
    fn unique_save_path_never_overwrites() {
        let dir = Path::new("/vault");
        let taken = ["/vault/note.pdf", "/vault/note 1.pdf"];
        assert_eq!(
            unique_save_path(dir, "note.pdf", |p| taken.iter().any(|t| Path::new(t) == p)),
            PathBuf::from("/vault/note 2.pdf")
        );
        assert_eq!(
            unique_save_path(dir, "free.pdf", |_| false),
            PathBuf::from("/vault/free.pdf")
        );
    }
}
