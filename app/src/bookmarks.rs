//! Bookmarks++: the per-vault bookmark store (Obsidian's Bookmarks core
//! plugin). A bookmark names a file/note, a heading or `^block` inside a
//! note, a saved search query, or a folder; bookmarks live at the root
//! or inside a named, collapsible group, in user order.
//!
//! Paths are stored vault-relative (like every other vault-scoped path
//! in `vault_config`), so the store travels with the vault folder. A
//! target whose file/heading/block has gone away is kept and shown as
//! broken — deleting a note never silently deletes its bookmarks.
//!
//! Migration: older builds stored only `bookmarked: Vec<String>` (note
//! paths). [`BookmarkStore::merge_legacy`] folds those in as file
//! bookmarks, losslessly and in order, and `file_paths` mirrors the
//! file bookmarks back into that legacy field on save so a downgrade
//! still sees them. This module is pure data + logic; rendering and
//! click handling live in `app/bookmarks_pane.rs`.

use std::path::Path;

/// Bounds for a hostile/runaway state file, mirroring the other
/// vault-state caps. Real bookmark lists are far below these.
pub(crate) const MAX_BOOKMARKS: usize = 20_000;
const MAX_TITLE_CHARS: usize = 500;
const MAX_TARGET_CHARS: usize = 4_096;

/// What a bookmark points at.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum BookmarkTarget {
    /// A note or any other vault file (attachment, canvas, base…).
    File { path: String },
    /// A heading inside a note, by its text (Obsidian's spelling).
    Heading { path: String, heading: String },
    /// A `^block-id` anchor inside a note, without the `^`.
    Block { path: String, block_id: String },
    /// A saved search: opening it runs the query in the search pane.
    Search { query: String },
    /// A vault folder: opening it reveals the folder in the explorer.
    Folder { path: String },
    /// A web page: opening it shows the reader-mode web viewer
    /// (see `web.rs`); the row is enriched from the preview cache.
    Url { url: String },
}

impl BookmarkTarget {
    /// The vault-relative path this target names, if any.
    #[cfg(test)]
    pub(crate) fn path(&self) -> Option<&str> {
        match self {
            Self::File { path }
            | Self::Heading { path, .. }
            | Self::Block { path, .. }
            | Self::Folder { path } => Some(path),
            Self::Search { .. } | Self::Url { .. } => None,
        }
    }

    fn path_mut(&mut self) -> Option<&mut String> {
        match self {
            Self::File { path }
            | Self::Heading { path, .. }
            | Self::Block { path, .. }
            | Self::Folder { path } => Some(path),
            Self::Search { .. } | Self::Url { .. } => None,
        }
    }

    /// Short kind label for the panel's subtitle ("Heading", "Search"…).
    pub(crate) fn kind_label(&self) -> &'static str {
        match self {
            Self::File { .. } => "File",
            Self::Heading { .. } => "Heading",
            Self::Block { .. } => "Block",
            Self::Search { .. } => "Search",
            Self::Folder { .. } => "Folder",
            Self::Url { .. } => "Web",
        }
    }

    /// The title shown when the user has not renamed the bookmark.
    pub(crate) fn default_title(&self) -> String {
        match self {
            Self::File { path } => file_stem(path),
            Self::Heading { heading, .. } => heading.clone(),
            Self::Block { path, block_id } => format!("{} ^{block_id}", file_stem(path)),
            Self::Search { query } => query.clone(),
            Self::Folder { path } => path
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .filter(|name| !name.is_empty())
                .unwrap_or(path.as_str())
                .to_string(),
            // The preview cache supplies the page title at paint;
            // the host is the honest fallback (see bookmarks pane).
            Self::Url { url } => crate::web::host_of(url).to_string(),
        }
    }

    /// The muted second line: where the bookmark leads.
    pub(crate) fn subtitle(&self) -> String {
        match self {
            Self::File { path } | Self::Folder { path } => path.clone(),
            Self::Heading { path, .. } => format!("{} · heading", file_stem(path)),
            Self::Block { path, .. } => format!("{} · block", file_stem(path)),
            Self::Search { .. } => "Saved search".to_string(),
            Self::Url { url } => url.clone(),
        }
    }

    fn is_valid(&self) -> bool {
        let bounded =
            |text: &str| !text.trim().is_empty() && text.chars().count() <= MAX_TARGET_CHARS;
        match self {
            Self::File { path } | Self::Folder { path } => bounded(path),
            Self::Heading { path, heading } => bounded(path) && bounded(heading),
            Self::Block { path, block_id } => bounded(path) && is_block_id(block_id),
            Self::Search { query } => bounded(query),
            Self::Url { url } => bounded(url) && crate::web::is_web_url(url),
        }
    }
}

/// One bookmark. `title` is the user's rename; `None` shows the
/// target's default title, so renaming the note renames the bookmark.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Bookmark {
    pub(crate) id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) title: Option<String>,
    pub(crate) target: BookmarkTarget,
}

impl Bookmark {
    pub(crate) fn display_title(&self) -> String {
        match &self.title {
            Some(title) if !title.trim().is_empty() => title.clone(),
            _ => self.target.default_title(),
        }
    }
}

/// One root row: either a bookmark, or a group holding bookmarks.
/// Groups do not nest (Obsidian's model); a group's items reorder and
/// move like root items.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct BookmarkNode {
    pub(crate) id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) title: Option<String>,
    /// Groups only: whether the group is folded shut in the panel.
    #[serde(default, skip_serializing_if = "is_false")]
    pub(crate) collapsed: bool,
    /// `Some` for a bookmark row, `None` for a group row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) target: Option<BookmarkTarget>,
    /// Groups only: the bookmarks inside, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) items: Vec<Bookmark>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl BookmarkNode {
    fn item(bookmark: Bookmark) -> Self {
        Self {
            id: bookmark.id,
            title: bookmark.title,
            collapsed: false,
            target: Some(bookmark.target),
            items: Vec::new(),
        }
    }

    fn group(id: String, title: String) -> Self {
        Self {
            id,
            title: Some(title),
            collapsed: false,
            target: None,
            items: Vec::new(),
        }
    }

    pub(crate) fn is_group(&self) -> bool {
        self.target.is_none()
    }

    /// This row as a bookmark, when it is one.
    pub(crate) fn as_bookmark(&self) -> Option<Bookmark> {
        self.target.clone().map(|target| Bookmark {
            id: self.id.clone(),
            title: self.title.clone(),
            target,
        })
    }

    pub(crate) fn display_title(&self) -> String {
        match (&self.title, &self.target) {
            (Some(title), _) if !title.trim().is_empty() => title.clone(),
            (_, Some(target)) => target.default_title(),
            (_, None) => "Bookmarks".to_string(),
        }
    }
}

/// The whole store, persisted in `<vault>/.mindvault/state.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct BookmarkStore {
    #[serde(default)]
    pub(crate) nodes: Vec<BookmarkNode>,
}

impl BookmarkStore {
    pub(crate) fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Total bookmarks (root + grouped); groups themselves excluded.
    pub(crate) fn count(&self) -> usize {
        self.nodes
            .iter()
            .map(|node| if node.is_group() { node.items.len() } else { 1 })
            .sum()
    }

    /// Every bookmark, root and grouped, in display order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = Bookmark> + '_ {
        self.nodes.iter().flat_map(|node| match node.as_bookmark() {
            Some(bookmark) => vec![bookmark],
            None => node.items.clone(),
        })
    }

    /// The groups as `(id, title)`, in display order (move-to menus).
    pub(crate) fn groups(&self) -> Vec<(String, String)> {
        self.nodes
            .iter()
            .filter(|node| node.is_group())
            .map(|node| (node.id.clone(), node.display_title()))
            .collect()
    }

    pub(crate) fn find(&self, id: &str) -> Option<Bookmark> {
        self.iter().find(|bookmark| bookmark.id == id)
    }

    pub(crate) fn find_node(&self, id: &str) -> Option<&BookmarkNode> {
        self.nodes.iter().find(|node| node.id == id)
    }

    /// Which group holds bookmark `id` (`None` = root, or not found).
    pub(crate) fn group_of(&self, id: &str) -> Option<String> {
        self.nodes
            .iter()
            .find(|node| node.items.iter().any(|item| item.id == id))
            .map(|node| node.id.clone())
    }

    fn next_id(&self) -> String {
        let taken: Vec<&str> = self
            .nodes
            .iter()
            .map(|node| node.id.as_str())
            .chain(
                self.nodes
                    .iter()
                    .flat_map(|node| node.items.iter().map(|item| item.id.as_str())),
            )
            .collect();
        let mut n = taken.len() + 1;
        loop {
            let candidate = format!("bm-{n}");
            if !taken.contains(&candidate.as_str()) {
                return candidate;
            }
            n += 1;
        }
    }

    /// Add a bookmark at the root. An identical target already in the
    /// store (anywhere) is not duplicated — its id comes back instead,
    /// so "bookmark this" is idempotent. `None` for an invalid target.
    pub(crate) fn add(&mut self, target: BookmarkTarget) -> Option<String> {
        if !target.is_valid() || self.count() >= MAX_BOOKMARKS {
            return None;
        }
        if let Some(existing) = self.iter().find(|bookmark| bookmark.target == target) {
            return Some(existing.id);
        }
        let id = self.next_id();
        self.nodes.push(BookmarkNode::item(Bookmark {
            id: id.clone(),
            title: None,
            target,
        }));
        Some(id)
    }

    /// Toggle a file bookmark: remove it when present (wherever it
    /// sits), add it at the root when not. Returns the new state.
    pub(crate) fn toggle_file(&mut self, path: &str) -> bool {
        let target = BookmarkTarget::File {
            path: path.to_string(),
        };
        let existing = self
            .iter()
            .find(|bookmark| bookmark.target == target)
            .map(|bookmark| bookmark.id);
        if let Some(existing) = existing {
            self.remove(&existing);
            false
        } else {
            self.add(target).is_some()
        }
    }

    /// Toggle any target (folder context menu's checked item):
    /// remove it when present, add at root when not. Returns new state.
    pub(crate) fn toggle_target(&mut self, target: BookmarkTarget) -> bool {
        let existing = self
            .iter()
            .find(|bookmark| bookmark.target == target)
            .map(|bookmark| bookmark.id);
        if let Some(existing) = existing {
            self.remove(&existing);
            false
        } else {
            self.add(target).is_some()
        }
    }

    pub(crate) fn contains_file(&self, path: &str) -> bool {
        self.contains_target(&BookmarkTarget::File {
            path: path.to_string(),
        })
    }

    pub(crate) fn contains_folder(&self, path: &str) -> bool {
        self.contains_target(&BookmarkTarget::Folder {
            path: path.to_string(),
        })
    }

    /// Borrow-only target lookup (explorer rows ask per visible row).
    pub(crate) fn contains_target(&self, target: &BookmarkTarget) -> bool {
        self.nodes.iter().any(|node| {
            node.target.as_ref() == Some(target)
                || node.items.iter().any(|item| &item.target == target)
        })
    }

    /// File-bookmark paths in display order: the legacy `bookmarked`
    /// mirror written alongside the store.
    pub(crate) fn file_paths(&self) -> Vec<String> {
        self.iter()
            .filter_map(|bookmark| match bookmark.target {
                BookmarkTarget::File { path } => Some(path),
                BookmarkTarget::Heading { .. }
                | BookmarkTarget::Block { .. }
                | BookmarkTarget::Search { .. }
                | BookmarkTarget::Folder { .. }
                | BookmarkTarget::Url { .. } => None,
            })
            .collect()
    }

    /// Create a group at the root (titled `title`, or the next
    /// "Group N"). Returns the new group's id.
    pub(crate) fn create_group(&mut self, title: Option<&str>) -> String {
        let title = title
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                let mut n = self.groups().len() + 1;
                loop {
                    let candidate = format!("Group {n}");
                    if !self.groups().iter().any(|(_, held)| *held == candidate) {
                        return candidate;
                    }
                    n += 1;
                }
            });
        let id = self.next_id();
        self.nodes.push(BookmarkNode::group(id.clone(), title));
        id
    }

    /// Rename a bookmark or group. An empty title clears a bookmark's
    /// rename back to its default; a group keeps a non-empty name.
    pub(crate) fn rename(&mut self, id: &str, title: &str) -> bool {
        let title = title.trim();
        let title: String = title.chars().take(MAX_TITLE_CHARS).collect();
        for node in &mut self.nodes {
            if node.id == id {
                node.title = if title.is_empty() && !node.is_group() {
                    None
                } else if title.is_empty() {
                    node.title.clone()
                } else {
                    Some(title)
                };
                return true;
            }
            for item in &mut node.items {
                if item.id == id {
                    item.title = (!title.is_empty()).then_some(title);
                    return true;
                }
            }
        }
        false
    }

    /// Remove a bookmark, or a group. Deleting a group promotes its
    /// bookmarks to the root where the group stood — removing the
    /// container never silently removes what it held.
    pub(crate) fn remove(&mut self, id: &str) -> bool {
        if let Some(at) = self.nodes.iter().position(|node| node.id == id) {
            let node = self.nodes.remove(at);
            if node.is_group() {
                let promoted: Vec<BookmarkNode> =
                    node.items.into_iter().map(BookmarkNode::item).collect();
                let tail = self.nodes.split_off(at);
                self.nodes.extend(promoted);
                self.nodes.extend(tail);
            }
            return true;
        }
        for node in &mut self.nodes {
            if let Some(at) = node.items.iter().position(|item| item.id == id) {
                node.items.remove(at);
                return true;
            }
        }
        false
    }

    pub(crate) fn toggle_collapsed(&mut self, group_id: &str) -> bool {
        match self
            .nodes
            .iter_mut()
            .find(|node| node.id == group_id && node.is_group())
        {
            Some(node) => {
                node.collapsed = !node.collapsed;
                true
            }
            None => false,
        }
    }

    /// Move a root row or grouped bookmark one step within its
    /// container. `false` at the edge (nothing moved).
    pub(crate) fn move_step(&mut self, id: &str, up: bool) -> bool {
        if let Some(at) = self.nodes.iter().position(|node| node.id == id) {
            return swap_step(&mut self.nodes, at, up);
        }
        for node in &mut self.nodes {
            if let Some(at) = node.items.iter().position(|item| item.id == id) {
                return swap_step(&mut node.items, at, up);
            }
        }
        false
    }

    /// Move a bookmark into `group_id` (`None` = back to the root, at
    /// the end). Groups themselves cannot be moved into a group.
    pub(crate) fn move_to_group(&mut self, id: &str, group_id: Option<&str>) -> bool {
        if group_id == Some(id) {
            return false;
        }
        // Detach from wherever it is.
        let bookmark = if let Some(at) = self.nodes.iter().position(|node| node.id == id) {
            match self.nodes[at].as_bookmark() {
                Some(bookmark) => {
                    self.nodes.remove(at);
                    bookmark
                }
                None => return false,
            }
        } else {
            let mut found = None;
            for node in &mut self.nodes {
                if let Some(at) = node.items.iter().position(|item| item.id == id) {
                    found = Some(node.items.remove(at));
                    break;
                }
            }
            match found {
                Some(bookmark) => bookmark,
                None => return false,
            }
        };
        match group_id {
            None => {
                self.nodes.push(BookmarkNode::item(bookmark));
                true
            }
            Some(group_id) => match self
                .nodes
                .iter_mut()
                .find(|node| node.id == group_id && node.is_group())
            {
                Some(group) => {
                    group.collapsed = false;
                    group.items.push(bookmark);
                    true
                }
                None => {
                    // The group vanished mid-move: keep the bookmark.
                    self.nodes.push(BookmarkNode::item(bookmark));
                    false
                }
            },
        }
    }

    /// Fold legacy `bookmarked` note paths in as file bookmarks, in
    /// order, skipping any already bookmarked. Lossless migration:
    /// every legacy path ends up in the store exactly once.
    pub(crate) fn merge_legacy(&mut self, legacy: &[String]) {
        for path in legacy {
            let path = path.trim();
            if !path.is_empty() && !self.contains_file(path) {
                self.add(BookmarkTarget::File {
                    path: path.to_string(),
                });
            }
        }
    }

    /// Rewrite every target under `old` (a renamed/moved file or
    /// folder, vault-relative) to the same place under `new`, so
    /// bookmarks follow renames instead of breaking.
    pub(crate) fn rewrite_path(&mut self, old: &str, new: &str) {
        let old = old.trim_end_matches('/');
        let new = new.trim_end_matches('/');
        if old.is_empty() || old == new {
            return;
        }
        let rewrite = |path: &mut String| {
            if path == old {
                *path = new.to_string();
            } else if let Some(rest) = path.strip_prefix(old).and_then(|r| r.strip_prefix('/')) {
                *path = format!("{new}/{rest}");
            }
        };
        for node in &mut self.nodes {
            if let Some(path) = node.target.as_mut().and_then(BookmarkTarget::path_mut) {
                rewrite(path);
            }
            for item in &mut node.items {
                if let Some(path) = item.target.path_mut() {
                    rewrite(path);
                }
            }
        }
    }

    /// Make stored paths vault-relative where they point inside
    /// `vault` (legacy absolute paths), leaving others untouched.
    pub(crate) fn relativize(&mut self, vault: &Path) {
        let relativize = |path: &mut String| {
            *path = crate::vault_config::relativize(vault, Path::new(path.as_str()));
        };
        for node in &mut self.nodes {
            if let Some(path) = node.target.as_mut().and_then(BookmarkTarget::path_mut) {
                relativize(path);
            }
            for item in &mut node.items {
                if let Some(path) = item.target.path_mut() {
                    relativize(path);
                }
            }
        }
    }

    /// Drop invalid rows and repair duplicate/empty ids from a
    /// hand-edited or hostile state file; cap the total.
    pub(crate) fn sanitize(&mut self) {
        let mut seen: Vec<String> = Vec::new();
        let mut total = 0usize;
        self.nodes.retain_mut(|node| {
            node.title = node
                .title
                .take()
                .map(|title| title.chars().take(MAX_TITLE_CHARS).collect::<String>())
                .filter(|title| !title.trim().is_empty());
            if node.is_group() {
                node.items.retain(|item| {
                    total += 1;
                    item.target.is_valid() && total <= MAX_BOOKMARKS
                });
                true
            } else {
                total += 1;
                node.target.as_ref().is_some_and(BookmarkTarget::is_valid) && total <= MAX_BOOKMARKS
            }
        });
        // Ids must be unique and non-empty for menus/rename to address
        // rows; regenerate collisions in place.
        let repair = |id: &mut String, seen: &mut Vec<String>| {
            if id.trim().is_empty() || seen.contains(id) {
                let mut n = seen.len() + 1;
                loop {
                    let candidate = format!("bm-{n}");
                    if !seen.contains(&candidate) {
                        *id = candidate;
                        break;
                    }
                    n += 1;
                }
            }
            seen.push(id.clone());
        };
        for node in &mut self.nodes {
            repair(&mut node.id, &mut seen);
            for item in &mut node.items {
                item.title = item
                    .title
                    .take()
                    .map(|title| title.chars().take(MAX_TITLE_CHARS).collect::<String>())
                    .filter(|title| !title.trim().is_empty());
                repair(&mut item.id, &mut seen);
            }
        }
    }
}

fn swap_step<T>(items: &mut [T], at: usize, up: bool) -> bool {
    if up {
        if at == 0 {
            return false;
        }
        items.swap(at, at - 1);
    } else {
        if at + 1 >= items.len() {
            return false;
        }
        items.swap(at, at + 1);
    }
    true
}

/// File stem for display: `notes/Plan.md` -> `Plan`.
fn file_stem(path: &str) -> String {
    let name = path
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(path);
    match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem.to_string(),
        _ => name.to_string(),
    }
}

/// Obsidian block-id spelling: letters/digits/`-`/`_`, at least one
/// alphanumeric (mirrors `markdown::is_block_id`).
pub(crate) fn is_block_id(id: &str) -> bool {
    !id.is_empty()
        && id.chars().any(char::is_alphanumeric)
        && id
            .chars()
            .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
}

/// A fresh `^block-id` for a block's text, unique against `existing`:
/// a slug of the first words, suffixed until free.
pub(crate) fn generate_block_id(text: &str, existing: &[String]) -> String {
    let mut slug = String::new();
    for word in text.split_whitespace().take(4) {
        let cleaned: String = word
            .chars()
            .filter(|c| c.is_alphanumeric())
            .collect::<String>()
            .to_lowercase();
        if cleaned.is_empty() {
            continue;
        }
        if !slug.is_empty() {
            slug.push('-');
        }
        slug.push_str(&cleaned);
        if slug.len() >= 24 {
            break;
        }
    }
    slug.truncate(24);
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() || !slug.chars().any(char::is_alphanumeric) {
        slug = "block".to_string();
    }
    if !existing.iter().any(|held| held == &slug) {
        return slug;
    }
    let mut n = 2usize;
    loop {
        let candidate = format!("{slug}-{n}");
        if !existing.iter().any(|held| held == &candidate) {
            return candidate;
        }
        n += 1;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn file(path: &str) -> BookmarkTarget {
        BookmarkTarget::File {
            path: path.to_string(),
        }
    }

    #[test]
    fn legacy_bookmarks_migrate_losslessly_in_order() {
        let mut store = BookmarkStore::default();
        store.merge_legacy(&[
            "b.md".to_string(),
            "sub/a.md".to_string(),
            "b.md".to_string(),
            "  ".to_string(),
        ]);
        assert_eq!(store.file_paths(), ["b.md", "sub/a.md"]);
        // Merging again (every load does) changes nothing.
        store.merge_legacy(&["b.md".to_string(), "sub/a.md".to_string()]);
        assert_eq!(store.count(), 2);
        // A legacy path already grouped is not duplicated at the root.
        let group = store.create_group(Some("Reading"));
        let first = store.iter().next().unwrap().id;
        assert!(store.move_to_group(&first, Some(&group)));
        store.merge_legacy(&["b.md".to_string()]);
        assert_eq!(store.count(), 2);
        assert_eq!(store.group_of(&first).as_deref(), Some(group.as_str()));
    }

    #[test]
    fn all_target_kinds_round_trip_through_json() {
        let mut store = BookmarkStore::default();
        store.add(file("notes/Plan.md"));
        store.add(BookmarkTarget::Heading {
            path: "notes/Plan.md".to_string(),
            heading: "Milestones".to_string(),
        });
        store.add(BookmarkTarget::Block {
            path: "notes/Plan.md".to_string(),
            block_id: "ship-it".to_string(),
        });
        store.add(BookmarkTarget::Search {
            query: "tag:#todo path:notes".to_string(),
        });
        store.add(BookmarkTarget::Folder {
            path: "notes".to_string(),
        });
        let group = store.create_group(Some("Later"));
        let search = store
            .iter()
            .find(|b| matches!(b.target, BookmarkTarget::Search { .. }))
            .unwrap();
        assert!(store.move_to_group(&search.id, Some(&group)));
        assert!(store.toggle_collapsed(&group));
        assert!(store.rename(&search.id, "Open todos"));

        let json = serde_json::to_string(&store).unwrap();
        let loaded: BookmarkStore = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded, store);
        assert_eq!(loaded.count(), 5);
        assert_eq!(
            loaded.find(&search.id).unwrap().display_title(),
            "Open todos"
        );
        assert!(loaded.find_node(&group).unwrap().collapsed);
        // The legacy mirror carries only the file bookmark.
        assert_eq!(loaded.file_paths(), ["notes/Plan.md"]);
    }

    #[test]
    fn add_dedupes_and_toggle_file_round_trips() {
        let mut store = BookmarkStore::default();
        let first = store.add(file("a.md")).unwrap();
        assert_eq!(store.add(file("a.md")).unwrap(), first);
        assert_eq!(store.count(), 1);
        assert!(store.contains_file("a.md"));
        assert!(!store.toggle_file("a.md"));
        assert!(!store.contains_file("a.md"));
        assert!(store.toggle_file("a.md"));
        // Folder toggle (checked explorer menu item) round-trips too.
        let folder = BookmarkTarget::Folder {
            path: "notes".to_string(),
        };
        assert!(store.toggle_target(folder.clone()));
        assert!(store.contains_folder("notes"));
        assert!(!store.toggle_target(folder));
        assert!(!store.contains_folder("notes"));
        // Invalid targets never enter the store.
        assert!(store.add(file("  ")).is_none());
        assert!(
            store
                .add(BookmarkTarget::Search {
                    query: String::new()
                })
                .is_none()
        );
        assert!(
            store
                .add(BookmarkTarget::Block {
                    path: "a.md".to_string(),
                    block_id: "not valid!".to_string()
                })
                .is_none()
        );
    }

    #[test]
    fn groups_rename_collapse_reorder_and_promote_on_delete() {
        let mut store = BookmarkStore::default();
        let a = store.add(file("a.md")).unwrap();
        let b = store.add(file("b.md")).unwrap();
        let group = store.create_group(None);
        assert_eq!(store.groups()[0].1, "Group 1");
        assert!(store.move_to_group(&a, Some(&group)));
        assert!(store.move_to_group(&b, Some(&group)));
        // Reorder inside the group, then at the root.
        assert!(store.move_step(&b, true));
        assert_eq!(
            store.find_node(&group).unwrap().items[0].id,
            b,
            "b moved above a inside the group"
        );
        assert!(!store.move_step(&b, true), "already first");
        // Root reorder: a later root row swaps with the group.
        let c = store.add(file("c.md")).unwrap();
        assert!(store.move_step(&c, true));
        assert_eq!(store.nodes[0].id, c);
        assert!(store.move_step(&group, true));
        assert_eq!(store.nodes[0].id, group);
        assert!(store.remove(&c));
        // Rename: group keeps a name, bookmark rename clears to default.
        assert!(store.rename(&group, "Reading"));
        assert!(!store.rename(&group, "  ") || store.groups()[0].1 == "Reading");
        assert!(store.rename(&a, "Alpha"));
        assert_eq!(store.find(&a).unwrap().display_title(), "Alpha");
        assert!(store.rename(&a, ""));
        assert_eq!(store.find(&a).unwrap().display_title(), "a");
        // Move back to root, then delete the group: items promote.
        assert!(store.move_to_group(&a, None));
        assert_eq!(store.group_of(&a), None);
        assert!(store.remove(&group));
        assert!(store.contains_file("b.md"), "group delete keeps bookmarks");
        assert_eq!(store.count(), 2);
        assert!(store.remove(&b));
        assert_eq!(store.count(), 1);
    }

    #[test]
    fn rewrite_path_follows_file_and_folder_renames() {
        let mut store = BookmarkStore::default();
        store.add(file("notes/Plan.md"));
        store.add(BookmarkTarget::Heading {
            path: "notes/Plan.md".to_string(),
            heading: "Milestones".to_string(),
        });
        store.add(BookmarkTarget::Folder {
            path: "notes".to_string(),
        });
        store.add(file("notes-other/Keep.md"));
        store.rewrite_path("notes/Plan.md", "notes/Roadmap.md");
        assert!(store.contains_file("notes/Roadmap.md"));
        store.rewrite_path("notes", "archive/notes");
        assert!(store.contains_file("archive/notes/Roadmap.md"));
        assert!(
            store.contains_file("notes-other/Keep.md"),
            "prefix is path-aware"
        );
        let folder = store
            .iter()
            .find(|b| matches!(b.target, BookmarkTarget::Folder { .. }))
            .unwrap();
        assert_eq!(folder.target.path(), Some("archive/notes"));
    }

    #[test]
    fn sanitize_repairs_ids_and_drops_invalid_rows() {
        let mut store: BookmarkStore = serde_json::from_str(
            r#"{"nodes":[
                {"id":"bm-1","target":{"kind":"file","path":"a.md"}},
                {"id":"bm-1","target":{"kind":"search","query":"todo"}},
                {"id":"","target":{"kind":"file","path":""}},
                {"id":"g","title":"G","items":[
                    {"id":"bm-1","target":{"kind":"folder","path":"notes"}},
                    {"id":"x","target":{"kind":"block","path":"a.md","block_id":"bad id"}}
                ]}
            ]}"#,
        )
        .unwrap();
        store.sanitize();
        assert_eq!(store.count(), 3, "empty path and bad block id dropped");
        let mut ids: Vec<String> = store.nodes.iter().map(|n| n.id.clone()).collect();
        ids.extend(store.iter().map(|b| b.id));
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 4, "node + bookmark ids unique: {ids:?}");
    }

    #[test]
    fn generate_block_id_slugs_and_dedupes() {
        assert_eq!(generate_block_id("Ship the thing!", &[]), "ship-the-thing");
        assert_eq!(
            generate_block_id("Ship the thing", &["ship-the-thing".to_string()]),
            "ship-the-thing-2"
        );
        assert_eq!(generate_block_id("!!!", &[]), "block");
        assert!(is_block_id(&generate_block_id("Ünïcode words here", &[])));
    }

    #[test]
    fn default_titles_and_subtitles_name_the_target() {
        assert_eq!(file("notes/Plan.md").default_title(), "Plan");
        assert_eq!(
            BookmarkTarget::Heading {
                path: "notes/Plan.md".to_string(),
                heading: "Milestones".to_string()
            }
            .subtitle(),
            "Plan · heading"
        );
        assert_eq!(
            BookmarkTarget::Folder {
                path: "a/b/notes".to_string()
            }
            .default_title(),
            "notes"
        );
    }
}
