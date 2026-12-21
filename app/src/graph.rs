//! The vault link graph: notes as nodes, resolved links as edges, plus
//! the force-directed layout that places them.
//!
//! The graph is built from the [`VaultIndex`](crate::vault_index::VaultIndex),
//! so it covers every note on disk, opened or not. Link resolution mirrors
//! the index's backlink rules (title / file stem / frontmatter alias /
//! vault-relative path, all case-insensitive, `.md` suffix optional;
//! markdown links also resolve relative to the linking note's folder),
//! with one deliberate difference: where backlinks collect *every* note
//! sharing a name, a graph edge needs a single endpoint, so an ambiguous
//! name resolves deterministically to the candidate with the shortest
//! path (then lexicographically smallest). Edges keep their direction
//! ([`Graph::directed_edges`], for arrows and the relations panel) and
//! are deduplicated; self-links are dropped. Links whose target matches
//! no note become [`NodeKind::Unresolved`] nodes (hidden by the
//! "existing only" filter), links to attachments (images, PDFs, …)
//! become [`NodeKind::Attachment`] nodes, and each distinct `#tag`
//! becomes a [`NodeKind::Tag`] node — the view's filters decide which
//! kinds are drawn, Obsidian-style.
//!
//! Layout is Fruchterman–Reingold with a deterministic seed: nodes start
//! on a golden-angle spiral (jittered by a hash of their path, so the
//! same vault always opens the same way) and cool from a fixed
//! temperature over a fixed iteration count. The view steps the
//! simulation a few iterations per frame so large graphs settle
//! animated instead of freezing the UI; [`Simulation::settle`] runs it
//! to completion synchronously (tests, small graphs).

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Component, Path, PathBuf};

use crate::vault_index::VaultIndex;

/// Most nodes the graph view will lay out at once. The layout is
/// O(n²) per iteration and every node is a painted element, so past
/// this the view keeps the highest-degree notes and says how many it
/// hid (see [`Graph::capped`]) instead of grinding to a halt.
pub(crate) const MAX_GRAPH_NODES: usize = 500;

/// What a graph node is. Only `Note` nodes are files in the vault;
/// the rest are link/tag targets the filters can show or hide.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum NodeKind {
    #[default]
    Note,
    /// A link target no note answers to yet.
    Unresolved,
    /// A non-markdown link target (`pic.png`, `report.pdf`, …).
    Attachment,
    /// A `#tag` carried by one or more notes.
    Tag,
}

/// One node in the graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GraphNode {
    /// The note's path; for non-note nodes a synthetic path holding
    /// just the display name (never opened as a file).
    pub(crate) path: PathBuf,
    pub(crate) title: String,
    /// Undirected degree within this graph (after any filtering).
    pub(crate) degree: usize,
    pub(crate) kind: NodeKind,
    /// Tags on the note (no leading `#`); for a tag node, its own tag.
    pub(crate) tags: Vec<String>,
    /// Vault-relative folder (`""` = vault root, also for non-notes).
    pub(crate) folder: String,
}

/// An undirected note graph. Nodes are kept sorted by path through
/// every transform so layout seeding is deterministic.
#[derive(Clone, Debug, Default)]
pub(crate) struct Graph {
    pub(crate) nodes: Vec<GraphNode>,
    /// Deduplicated undirected edges as `(min, max)` node indices, sorted.
    pub(crate) edges: Vec<(usize, usize)>,
    /// Deduplicated directed edges `(source, target)`, sorted: who
    /// links to whom. Drives arrows and incoming/outgoing relations.
    pub(crate) directed_edges: Vec<(usize, usize)>,
    /// Adjacency lists, parallel to `nodes`, each sorted.
    adjacency: Vec<Vec<usize>>,
    /// Distinct `(source, target)` links that matched no note.
    pub(crate) unresolved: usize,
    /// Notes in the whole vault, before filtering/capping.
    pub(crate) total_notes: usize,
}

impl Graph {
    fn from_parts(
        mut nodes: Vec<GraphNode>,
        directed_edges: Vec<(usize, usize)>,
        unresolved: usize,
        total_notes: usize,
    ) -> Self {
        let edges: Vec<(usize, usize)> = directed_edges
            .iter()
            .map(|&(a, b)| (a.min(b), a.max(b)))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut adjacency = vec![Vec::new(); nodes.len()];
        for &(a, b) in &edges {
            if a < nodes.len() && b < nodes.len() && a != b {
                adjacency[a].push(b);
                adjacency[b].push(a);
            }
        }
        for (node, neighbours) in nodes.iter_mut().zip(&mut adjacency) {
            neighbours.sort_unstable();
            neighbours.dedup();
            node.degree = neighbours.len();
        }
        Self {
            nodes,
            edges,
            directed_edges,
            adjacency,
            unresolved,
            total_notes,
        }
    }

    /// Build the global graph over every indexed note.
    pub(crate) fn build(index: &VaultIndex) -> Self {
        let mut entries: Vec<_> = index.entries().collect();
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        let total_notes = entries.len();

        // Name -> candidate node indices, for every name a link may use.
        let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
        let mut by_path: HashMap<PathBuf, usize> = HashMap::new();
        for (i, entry) in entries.iter().enumerate() {
            by_path.insert(entry.path.clone(), i);
            let mut names = vec![entry.title.to_lowercase()];
            if let Some(stem) = entry.path.file_stem().and_then(|s| s.to_str()) {
                names.push(stem.to_lowercase());
            }
            names.extend(entry.aliases.iter().map(|alias| alias.to_lowercase()));
            if let Some(root) = index.root()
                && let Ok(relative) = entry.path.strip_prefix(root)
            {
                names.push(
                    strip_md_extension(&relative.to_string_lossy())
                        .replace('\\', "/")
                        .to_lowercase(),
                );
            }
            names.sort();
            names.dedup();
            for name in names {
                if !name.is_empty() {
                    by_name.entry(name).or_default().push(i);
                }
            }
        }

        // Directed note->note edges, plus the non-note targets seen
        // along the way, keyed for deduplication with a display name.
        let mut directed: BTreeSet<(usize, usize)> = BTreeSet::new();
        let mut unresolved_targets: Vec<(String, String)> = Vec::new(); // (key, display)
        let mut attachment_targets: Vec<(String, String)> = Vec::new();
        let mut seen_phantoms: std::collections::HashSet<(NodeKind, String)> =
            std::collections::HashSet::new();
        let mut pending: Vec<(usize, NodeKind, String)> = Vec::new(); // (source, kind, key)
        for (source, entry) in entries.iter().enumerate() {
            for link in &entry.links {
                let raw = link.target.trim();
                if let Some(target) = resolve_link(
                    raw,
                    link.wikilink,
                    &entry.path,
                    &by_name,
                    &by_path,
                    &entries,
                ) {
                    if target != source {
                        directed.insert((source, target));
                    }
                } else if let Some((key, display)) = attachment_key(raw) {
                    if seen_phantoms.insert((NodeKind::Attachment, key.clone())) {
                        attachment_targets.push((key.clone(), display));
                    }
                    pending.push((source, NodeKind::Attachment, key));
                } else if let Some(key) = unresolved_key(raw) {
                    if seen_phantoms.insert((NodeKind::Unresolved, key.clone())) {
                        unresolved_targets.push((key.clone(), display_target(raw)));
                    }
                    pending.push((source, NodeKind::Unresolved, key));
                }
                // External / anchor / empty targets are not graph nodes.
            }
            for tag in &entry.tags {
                pending.push((source, NodeKind::Tag, tag.to_lowercase()));
            }
        }

        let root = index.root().map(Path::to_path_buf);
        let mut nodes: Vec<GraphNode> = entries
            .iter()
            .map(|entry| GraphNode {
                path: entry.path.clone(),
                title: entry.title.clone(),
                degree: 0,
                kind: NodeKind::Note,
                tags: entry.tags.clone(),
                folder: root
                    .as_deref()
                    .and_then(|root| entry.path.strip_prefix(root).ok())
                    .and_then(|relative| relative.parent())
                    .map(|parent| parent.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_default(),
            })
            .collect();

        // Phantom nodes after the notes, sorted by kind then name so
        // seeding stays deterministic. Tags are collected from the
        // pending list (display = the tag as first written).
        let mut tag_targets: Vec<(String, String)> = Vec::new();
        let mut seen_tags: std::collections::HashSet<&str> = std::collections::HashSet::new();
        for (source, kind, key) in &pending {
            if *kind == NodeKind::Tag && seen_tags.insert(key.as_str()) {
                let display = entries[*source]
                    .tags
                    .iter()
                    .find(|tag| tag.eq_ignore_ascii_case(key))
                    .cloned()
                    .unwrap_or_else(|| key.clone());
                tag_targets.push((key.clone(), display));
            }
        }
        let unresolved_count = unresolved_targets.len();
        let mut phantom_index: HashMap<(NodeKind, String), usize> = HashMap::new();
        for (kind, targets) in [
            (NodeKind::Unresolved, unresolved_targets),
            (NodeKind::Attachment, attachment_targets),
            (NodeKind::Tag, tag_targets),
        ] {
            let mut targets = targets;
            targets.sort_by(|a, b| a.0.cmp(&b.0));
            for (key, display) in targets {
                phantom_index.insert((kind, key), nodes.len());
                nodes.push(GraphNode {
                    path: PathBuf::from(&display),
                    title: match kind {
                        NodeKind::Tag => format!("#{display}"),
                        NodeKind::Note | NodeKind::Unresolved | NodeKind::Attachment => {
                            display.clone()
                        }
                    },
                    degree: 0,
                    kind,
                    tags: if kind == NodeKind::Tag {
                        vec![display]
                    } else {
                        Vec::new()
                    },
                    folder: String::new(),
                });
            }
        }
        for (source, kind, key) in pending {
            if let Some(&target) = phantom_index.get(&(kind, key)) {
                directed.insert((source, target));
            }
        }
        Self::from_parts(
            nodes,
            directed.into_iter().collect(),
            unresolved_count,
            total_notes,
        )
    }

    /// An empty graph carrying this graph's vault-wide counts (for
    /// "centre note not in the index" and similar dead ends).
    pub(crate) fn cleared(&self) -> Graph {
        Graph {
            unresolved: self.unresolved,
            total_notes: self.total_notes,
            ..Graph::default()
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub(crate) fn node_index(&self, path: &Path) -> Option<usize> {
        self.nodes.iter().position(|node| node.path == path)
    }

    pub(crate) fn neighbours(&self, node: usize) -> &[usize] {
        self.adjacency.get(node).map_or(&[], Vec::as_slice)
    }

    /// The subgraph within `depth` hops of `center` (undirected),
    /// reindexed. Depth 0 is the centre alone.
    pub(crate) fn local(&self, center: usize, depth: usize) -> Graph {
        if center >= self.nodes.len() {
            return self.cleared();
        }
        let mut distance: HashMap<usize, usize> = HashMap::new();
        let mut queue = VecDeque::from([center]);
        distance.insert(center, 0);
        while let Some(node) = queue.pop_front() {
            let d = distance.get(&node).copied().unwrap_or(0);
            if d >= depth {
                continue;
            }
            for &next in self.neighbours(node) {
                if let std::collections::hash_map::Entry::Vacant(e) = distance.entry(next) {
                    e.insert(d + 1);
                    queue.push_back(next);
                }
            }
        }
        let keep: BTreeSet<usize> = distance.keys().copied().collect();
        self.subgraph(&keep)
    }

    /// Incoming / outgoing / all neighbours of one node, by title.
    /// Incoming = notes linking here, outgoing = targets linked from
    /// here (any kind); neighbours is the undirected union.
    pub(crate) fn relations(&self, node: usize) -> Relations {
        let mut incoming: Vec<usize> = Vec::new();
        let mut outgoing: Vec<usize> = Vec::new();
        for &(a, b) in &self.directed_edges {
            if b == node && a != node {
                incoming.push(a);
            }
            if a == node && b != node {
                outgoing.push(b);
            }
        }
        let by_title = |list: &mut Vec<usize>| {
            list.sort_by(|&a, &b| {
                self.nodes[a]
                    .title
                    .to_lowercase()
                    .cmp(&self.nodes[b].title.to_lowercase())
                    .then_with(|| self.nodes[a].path.cmp(&self.nodes[b].path))
            });
            list.dedup();
        };
        by_title(&mut incoming);
        by_title(&mut outgoing);
        let mut neighbours = self.neighbours(node).to_vec();
        by_title(&mut neighbours);
        Relations {
            incoming,
            outgoing,
            neighbours,
        }
    }

    /// Keep notes whose title or path contains `query`
    /// (case-insensitive) plus their direct neighbours, so a match
    /// still shows its context. With `show_orphans` false, degree-0
    /// notes are dropped — except ones the query itself matched, so
    /// searching for an orphan by name still finds it.
    #[cfg(test)] // convenience wrapper exercised by tests; the view uses filtered_with
    pub(crate) fn filtered(&self, query: &str, show_orphans: bool) -> Graph {
        self.filtered_with(
            query,
            &GraphFilters {
                show_orphans,
                show_tags: false,
                show_attachments: false,
                existing_only: true,
            },
        )
    }

    /// [`Graph::filtered`] with the full Obsidian filter set: search
    /// text, orphans, tag nodes, attachment nodes, and existing-only
    /// (hide unresolved targets). A search match keeps its neighbours
    /// for context; kind filters apply to matches and neighbours
    /// alike, and orphanhood is judged within the kind-visible set
    /// (a note linked only to a hidden tag node is an orphan here).
    pub(crate) fn filtered_with(&self, query: &str, filters: &GraphFilters) -> Graph {
        let kind_visible = |node: &GraphNode| match node.kind {
            NodeKind::Note => true,
            NodeKind::Unresolved => !filters.existing_only,
            NodeKind::Attachment => filters.show_attachments,
            NodeKind::Tag => filters.show_tags,
        };
        // Degree within the kind-visible set, for the orphans rule.
        let visible_degree: Vec<usize> = (0..self.nodes.len())
            .map(|i| {
                self.neighbours(i)
                    .iter()
                    .filter(|&&j| kind_visible(&self.nodes[j]))
                    .count()
            })
            .collect();
        let query = query.trim().to_lowercase();
        let mut keep: BTreeSet<usize> = BTreeSet::new();
        if query.is_empty() {
            keep.extend((0..self.nodes.len()).filter(|&i| kind_visible(&self.nodes[i])));
            if !filters.show_orphans {
                keep.retain(|&i| visible_degree[i] > 0);
            }
        } else {
            let mut matched: Vec<usize> = Vec::new();
            for (i, node) in self.nodes.iter().enumerate() {
                if kind_visible(node)
                    && (node.title.to_lowercase().contains(&query)
                        || node.path.to_string_lossy().to_lowercase().contains(&query)
                        || node
                            .tags
                            .iter()
                            .any(|tag| tag.to_lowercase().contains(query.trim_start_matches('#'))))
                {
                    matched.push(i);
                }
            }
            for &i in &matched {
                keep.insert(i);
                keep.extend(
                    self.neighbours(i)
                        .iter()
                        .copied()
                        .filter(|&j| kind_visible(&self.nodes[j])),
                );
            }
            if !filters.show_orphans {
                let matched: HashSet<usize> = matched.into_iter().collect();
                keep.retain(|&i| visible_degree[i] > 0 || matched.contains(&i));
            }
        }
        self.subgraph(&keep)
    }

    /// Limit to `max` nodes, keeping the highest-degree ones (ties by
    /// title, then path) and always keeping `keep` when given (the
    /// local graph's centre). Returns the capped graph and how many
    /// nodes were hidden.
    pub(crate) fn capped(&self, max: usize, keep: Option<usize>) -> (Graph, usize) {
        if self.nodes.len() <= max {
            return (self.clone(), 0);
        }
        let mut ranked: Vec<usize> = (0..self.nodes.len()).collect();
        ranked.sort_by(|&a, &b| {
            self.nodes[b]
                .degree
                .cmp(&self.nodes[a].degree)
                .then_with(|| self.nodes[a].title.cmp(&self.nodes[b].title))
                .then_with(|| self.nodes[a].path.cmp(&self.nodes[b].path))
        });
        let mut chosen: BTreeSet<usize> = ranked.iter().copied().take(max).collect();
        if let Some(keep) = keep.filter(|&k| k < self.nodes.len())
            && !chosen.contains(&keep)
        {
            // Swap the centre in for the lowest-ranked chosen node.
            if let Some(&last) = ranked.iter().rev().find(|i| chosen.contains(i)) {
                chosen.remove(&last);
            }
            chosen.insert(keep);
        }
        let hidden = self.nodes.len() - chosen.len();
        (self.subgraph(&chosen), hidden)
    }

    /// The subgraph induced by `keep`, preserving node order.
    fn subgraph(&self, keep: &BTreeSet<usize>) -> Graph {
        let remap: HashMap<usize, usize> = keep
            .iter()
            .enumerate()
            .map(|(new, &old)| (old, new))
            .collect();
        let nodes = keep
            .iter()
            .filter_map(|&old| self.nodes.get(old).cloned())
            .collect();
        let directed = self
            .directed_edges
            .iter()
            .filter_map(|&(a, b)| Some((*remap.get(&a)?, *remap.get(&b)?)))
            .collect();
        Graph::from_parts(nodes, directed, self.unresolved, self.total_notes)
    }
}

/// Extensions that make a link an attachment rather than a note link.
/// A dotted note title (`[[My.Note]]`) is not in this list, so it still
/// resolves by name.
const ATTACHMENT_EXTENSIONS: &[&str] = &[
    "png",
    "jpg",
    "jpeg",
    "gif",
    "svg",
    "webp",
    "bmp",
    "ico",
    "avif",
    "pdf",
    "mp3",
    "wav",
    "ogg",
    "m4a",
    "flac",
    "mp4",
    "webm",
    "mov",
    "zip",
    "tar",
    "gz",
    "canvas",
    "excalidraw",
];

/// The normalized form of a link target, or `None` when the target is
/// not a note link at all (empty, external, in-note anchor, attachment).
fn unresolved_key(raw: &str) -> Option<String> {
    let normalized = normalize_target(raw)?;
    Some(normalized)
}

/// `(key, display)` when `raw` points at an attachment file, else
/// `None`. The key is the lowercased file name, so `img/pic.png` and
/// `pic.png` are one node.
fn attachment_key(raw: &str) -> Option<(String, String)> {
    let raw = raw.trim();
    if raw.is_empty() || raw.contains("://") || raw.starts_with('#') {
        return None;
    }
    let decoded = percent_decode(raw);
    let file_name = decoded.rsplit(['/', '\\']).next().unwrap_or_default();
    let (_, ext) = file_name.rsplit_once('.')?;
    if ATTACHMENT_EXTENSIONS.contains(&ext.to_lowercase().as_str()) {
        Some((file_name.to_lowercase(), file_name.to_string()))
    } else {
        None
    }
}

/// How an unresolved target is labelled: as written, minus any
/// `#fragment` / `^block` suffix and `.md` extension.
fn display_target(raw: &str) -> String {
    let raw = raw.trim();
    let raw = raw.split('#').next().unwrap_or(raw);
    let raw = raw.split('^').next().unwrap_or(raw);
    strip_md_extension(raw.trim()).to_string()
}

fn normalize_target(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty()
        || raw.contains("://")
        || raw.starts_with("mailto:")
        || raw.starts_with('#')
        || raw.starts_with("data:")
    {
        return None;
    }
    let decoded = percent_decode(raw);
    // Attachment check on the file-name part, before `.md` stripping.
    let file_name = decoded.rsplit(['/', '\\']).next().unwrap_or_default();
    if let Some((_, ext)) = file_name.rsplit_once('.')
        && ATTACHMENT_EXTENSIONS.contains(&ext.to_lowercase().as_str())
    {
        return None;
    }
    let normalized = strip_md_extension(
        decoded
            .trim_start_matches(['/', '.'])
            .trim_start_matches('/'),
    )
    .replace('\\', "/")
    .to_lowercase();
    if normalized.is_empty() {
        None
    } else {
        Some(normalized)
    }
}

/// Resolve one link to a node index, or `None` when it is ignored or
/// matches no note (the caller distinguishes via [`unresolved_key`]).
fn resolve_link(
    raw: &str,
    wikilink: bool,
    source_path: &Path,
    by_name: &HashMap<String, Vec<usize>>,
    by_path: &HashMap<PathBuf, usize>,
    entries: &[&crate::vault_index::IndexedNote],
) -> Option<usize> {
    let normalized = normalize_target(raw)?;

    // Markdown links are usually relative paths: resolve against the
    // linking note's folder and compare files directly. This is the
    // only rule that honours `../` and same-title notes in different
    // folders exactly.
    if !wikilink && let Some(dir) = source_path.parent() {
        let decoded = percent_decode(raw.trim());
        let mut resolved = normalize_path(&dir.join(&decoded));
        if resolved.extension().is_none() {
            resolved.set_extension("md");
        }
        if let Some(&index) = by_path.get(&resolved) {
            return Some(index);
        }
    }

    // Exact name / vault-relative path, then bare-name fallback (a
    // wikilink written with a folder prefix that no longer matches
    // still resolves by name, as Obsidian does).
    let basename = normalized.rsplit('/').next().unwrap_or_default();
    for key in [normalized.as_str(), basename] {
        if let Some(candidates) = by_name.get(key)
            && !candidates.is_empty()
        {
            return candidates.iter().copied().min_by(|&a, &b| {
                let (pa, pb) = (&entries[a].path, &entries[b].path);
                pa.as_os_str()
                    .len()
                    .cmp(&pb.as_os_str().len())
                    .then_with(|| pa.cmp(pb))
            });
        }
    }
    None
}

/// Lexically resolve `.` / `..` components (no filesystem access).
fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other @ (Component::Prefix(_) | Component::RootDir | Component::Normal(_)) => {
                out.push(other.as_os_str());
            }
        }
    }
    out
}

fn strip_md_extension(value: &str) -> &str {
    if value.len() >= 3 && value[value.len() - 3..].eq_ignore_ascii_case(".md") {
        &value[..value.len() - 3]
    } else {
        value
    }
}

/// Minimal `%XX` decoding for link destinations (`My%20Note.md`),
/// mirroring the vault index's.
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

/// The Obsidian graph filter set (search text is passed separately).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GraphFilters {
    pub(crate) show_orphans: bool,
    pub(crate) show_tags: bool,
    pub(crate) show_attachments: bool,
    /// Hide unresolved link targets.
    pub(crate) existing_only: bool,
}

/// One node's relations, as node indices sorted by title.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Relations {
    pub(crate) incoming: Vec<usize>,
    pub(crate) outgoing: Vec<usize>,
    pub(crate) neighbours: Vec<usize>,
}

/// How nodes are coloured into groups (Obsidian's Groups section).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum GroupBy {
    None,
    #[default]
    Folder,
    Tag,
}

impl GroupBy {
    pub(crate) fn label(self) -> &'static str {
        match self {
            GroupBy::None => "None",
            GroupBy::Folder => "Folder",
            GroupBy::Tag => "Tag",
        }
    }
}

/// The group a note belongs to under `by`, if any. Non-notes never
/// group (they keep their kind colour); an untagged note under
/// `GroupBy::Tag` is ungrouped.
pub(crate) fn group_key(node: &GraphNode, by: GroupBy) -> Option<String> {
    if node.kind != NodeKind::Note {
        return None;
    }
    match by {
        GroupBy::None => None,
        GroupBy::Folder => Some(if node.folder.is_empty() {
            "(vault root)".to_string()
        } else {
            node.folder.clone()
        }),
        GroupBy::Tag => node.tags.first().map(|tag| format!("#{tag}")),
    }
}

/// One colour group in the legend.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ColorGroup {
    pub(crate) key: String,
    pub(crate) count: usize,
    /// Hue in `0.0..1.0`, from a fixed palette by sorted-key rank so
    /// a group keeps its colour as counts change.
    pub(crate) hue: f32,
}

/// Distinct, colourblind-tolerant-ish hues cycled by group rank.
pub(crate) const GROUP_HUES: [f32; 10] =
    [0.58, 0.08, 0.36, 0.75, 0.13, 0.92, 0.50, 0.25, 0.66, 0.02];

/// The colour groups present in `graph`, most populous first (ties
/// by key). Hues are assigned by sorted-key rank, not by count, so
/// colours are stable when a note is added.
pub(crate) fn color_groups(graph: &Graph, by: GroupBy) -> Vec<ColorGroup> {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for node in &graph.nodes {
        if let Some(key) = group_key(node, by) {
            match counts.iter_mut().find(|(k, _)| *k == key) {
                Some((_, count)) => *count += 1,
                None => counts.push((key, 1)),
            }
        }
    }
    counts.sort_by(|a, b| a.0.cmp(&b.0));
    let mut groups: Vec<ColorGroup> = counts
        .into_iter()
        .enumerate()
        .map(|(rank, (key, count))| ColorGroup {
            key,
            count,
            hue: GROUP_HUES[rank % GROUP_HUES.len()],
        })
        .collect();
    groups.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.key.cmp(&b.key)));
    groups
}

/// Persisted graph settings (per vault, in `.mindvault/state.json`):
/// filters, grouping, forces and display. Every control in the graph
/// pane writes through immediately; [`GraphSettings::sanitized`]
/// clamps hand-edited or stale values on load.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct GraphSettings {
    pub(crate) show_orphans: bool,
    pub(crate) show_tags: bool,
    pub(crate) show_attachments: bool,
    pub(crate) existing_only: bool,
    /// Directional arrows on links.
    pub(crate) arrows: bool,
    pub(crate) group_by: GroupBy,
    /// Local-graph depth, 1..=3.
    pub(crate) depth: usize,
    /// Centre gravity multiplier, 0..=2.
    pub(crate) center_force: f32,
    /// Node repulsion multiplier, 0.2..=3.
    pub(crate) repel_force: f32,
    /// Preferred link length multiplier, 0.4..=2.5.
    pub(crate) link_distance: f32,
    /// Link attraction multiplier, 0..=2.
    pub(crate) link_strength: f32,
    /// Node radius multiplier, 0.5..=2.
    pub(crate) node_size: f32,
    /// Link stroke multiplier, 0.5..=3.
    pub(crate) link_thickness: f32,
    /// Label fade threshold, 0 (always labelled) ..= 1 (only zoomed in).
    pub(crate) label_fade: f32,
}

impl Default for GraphSettings {
    fn default() -> Self {
        Self {
            show_orphans: true,
            show_tags: false,
            show_attachments: false,
            existing_only: false,
            arrows: true,
            group_by: GroupBy::default(),
            depth: 1,
            center_force: 1.0,
            repel_force: 1.0,
            link_distance: 1.0,
            link_strength: 1.0,
            node_size: 1.0,
            link_thickness: 1.0,
            label_fade: 0.45,
        }
    }
}

impl GraphSettings {
    pub(crate) fn filters(&self) -> GraphFilters {
        GraphFilters {
            show_orphans: self.show_orphans,
            show_tags: self.show_tags,
            show_attachments: self.show_attachments,
            existing_only: self.existing_only,
        }
    }

    pub(crate) fn forces(&self) -> Forces {
        Forces {
            center: self.center_force,
            repel: self.repel_force,
            link_distance: self.link_distance,
            link_strength: self.link_strength,
        }
    }

    /// Clamp every field to its slider range; non-finite values fall
    /// back to the default for that field.
    pub(crate) fn sanitized(mut self) -> Self {
        let defaults = Self::default();
        let clamp = |value: f32, fallback: f32, lo: f32, hi: f32| {
            if value.is_finite() {
                value.clamp(lo, hi)
            } else {
                fallback
            }
        };
        self.depth = self.depth.clamp(1, 3);
        self.center_force = clamp(self.center_force, defaults.center_force, 0.0, 2.0);
        self.repel_force = clamp(self.repel_force, defaults.repel_force, 0.2, 3.0);
        self.link_distance = clamp(self.link_distance, defaults.link_distance, 0.4, 2.5);
        self.link_strength = clamp(self.link_strength, defaults.link_strength, 0.0, 2.0);
        self.node_size = clamp(self.node_size, defaults.node_size, 0.5, 2.0);
        self.link_thickness = clamp(self.link_thickness, defaults.link_thickness, 0.5, 3.0);
        self.label_fade = clamp(self.label_fade, defaults.label_fade, 0.0, 1.0);
        self
    }
}

/// Force multipliers for the layout simulation (Obsidian's Forces).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Forces {
    pub(crate) center: f32,
    pub(crate) repel: f32,
    pub(crate) link_distance: f32,
    pub(crate) link_strength: f32,
}

impl Default for Forces {
    fn default() -> Self {
        Self {
            center: 1.0,
            repel: 1.0,
            link_distance: 1.0,
            link_strength: 1.0,
        }
    }
}

/// Label opacity for a node at `zoom`: fades in as you zoom past a
/// threshold set by the label-fade slider (0 = always visible,
/// 1 = only deep zoom). Hubs (degree ≥ 6) fade in earlier, the way
/// Obsidian keeps big nodes labelled.
pub(crate) fn label_alpha(zoom: f32, fade: f32, degree: usize) -> f32 {
    if fade <= 0.0 {
        return 1.0;
    }
    let threshold = 0.25 + fade.clamp(0.0, 1.0) * 1.75;
    let hub_bonus = if degree >= 6 { 0.45 } else { 0.0 };
    ((zoom + hub_bonus - (threshold - 0.35)) / 0.7).clamp(0.0, 1.0)
}

/// Arrowhead triangle `[tip, wing, wing]` for a directed link drawn
/// from `from` to `to` (screen coordinates), stopping at the target
/// node's edge (`target_radius` + gap). `None` when the nodes are
/// too close to show a head.
pub(crate) fn arrow_head(
    from: (f32, f32),
    to: (f32, f32),
    target_radius: f32,
) -> Option<[(f32, f32); 3]> {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let dist = (dx * dx + dy * dy).sqrt();
    let gap = target_radius + 2.0;
    if !dist.is_finite() || dist < gap + 9.0 {
        return None;
    }
    let (ux, uy) = (dx / dist, dy / dist);
    let tip = (to.0 - ux * gap, to.1 - uy * gap);
    let (length, half_width) = (8.0, 3.4);
    let base = (tip.0 - ux * length, tip.1 - uy * length);
    let (px, py) = (-uy, ux);
    Some([
        tip,
        (base.0 + px * half_width, base.1 + py * half_width),
        (base.0 - px * half_width, base.1 - py * half_width),
    ])
}

// ---- force-directed layout ----------------------------------------------

/// Layout space is a square this many units across, centred on the
/// origin; the view scales it to fit its pane.
pub(crate) const WORLD: f32 = 1000.0;
const MAX_ITERATIONS: usize = 300;
/// Weak pull toward the centre, so disconnected components and orphans
/// stay in frame instead of drifting off under pure repulsion.
const GRAVITY: f32 = 0.012;

/// A Fruchterman–Reingold simulation over one graph. Positions are in
/// layout units (see [`WORLD`]).
pub(crate) struct Simulation {
    positions: Vec<(f32, f32)>,
    /// Reused per-step displacement buffer (allocating it every
    /// step churned 500 tuples x 300 steps per settle).
    displacement: Vec<(f32, f32)>,
    pinned: Option<usize>,
    iteration: usize,
    max_iterations: usize,
    forces: Forces,
}

impl Simulation {
    /// Seed positions deterministically: a golden-angle spiral,
    /// jittered by a hash of each node's path. `pinned` (the local
    /// graph's centre) starts — and stays — at the origin.
    pub(crate) fn new(graph: &Graph, pinned: Option<usize>) -> Self {
        Self::with_forces(graph, pinned, Forces::default())
    }

    pub(crate) fn with_forces(graph: &Graph, pinned: Option<usize>, forces: Forces) -> Self {
        let n = graph.nodes.len();
        let positions = graph
            .nodes
            .iter()
            .enumerate()
            .map(|(i, node)| {
                if Some(i) == pinned || n <= 1 {
                    return (0.0, 0.0);
                }
                let frac = (i as f32 + 0.5) / n as f32;
                let radius = (WORLD * 0.42) * frac.sqrt();
                let angle = i as f32 * 2.399_963 + hash_jitter(&node.path);
                (radius * angle.cos(), radius * angle.sin())
            })
            .collect();
        Self {
            displacement: vec![(0.0, 0.0); n],
            positions,
            pinned: pinned.filter(|&p| p < n),
            iteration: 0,
            max_iterations: if n <= 1 { 0 } else { MAX_ITERATIONS },
            forces,
        }
    }

    /// Apply new force multipliers and reheat partway, so moving a
    /// Forces slider visibly re-settles the layout from where it is
    /// instead of restarting (or doing nothing once settled).
    pub(crate) fn set_forces(&mut self, forces: Forces) {
        self.forces = forces;
        if self.max_iterations > 0 {
            self.iteration = self.iteration.min(self.max_iterations / 3);
        }
    }

    pub(crate) fn positions(&self) -> &[(f32, f32)] {
        &self.positions
    }

    pub(crate) fn settled(&self) -> bool {
        self.iteration >= self.max_iterations
    }

    /// Run up to `iterations` more steps; returns whether the layout
    /// has settled. The view calls this once per frame with a chunk
    /// sized to the graph, so settling is animated and bounded.
    pub(crate) fn step(&mut self, graph: &Graph, iterations: usize) -> bool {
        for _ in 0..iterations {
            if self.settled() {
                break;
            }
            self.step_once(graph);
            self.iteration += 1;
        }
        self.settled()
    }

    /// Run to completion synchronously.
    #[allow(dead_code)] // exercised by tests; the view steps per frame
    pub(crate) fn settle(&mut self, graph: &Graph) {
        while !self.step(graph, 32) {}
    }

    fn step_once(&mut self, graph: &Graph) {
        let n = self.positions.len();
        if n <= 1 || graph.nodes.len() != n {
            return;
        }
        // Optimal pairwise distance for this many nodes in the world.
        let k = (WORLD * WORLD / n as f32).sqrt() * 0.9;
        // Linear cooling: large moves early, fine settling late.
        let progress = self.iteration as f32 / self.max_iterations.max(1) as f32;
        let temperature = (WORLD / 8.0) * (1.0 - progress).max(0.0) + 0.05;

        if self.displacement.len() != n {
            self.displacement = vec![(0.0, 0.0); n];
        }
        for slot in &mut self.displacement {
            *slot = (0.0, 0.0);
        }
        // Split borrows: positions read, displacement written.
        let positions = &self.positions;
        let displacement = &mut self.displacement;

        // Repulsion between every pair: k²/d along the unit vector,
        // i.e. delta * k²/d² — no sqrt or division by d per pair
        // (125k pairs per step at the 500-node cap).
        let repel = k * k * self.forces.repel;
        for i in 0..n {
            for j in (i + 1)..n {
                let dx = positions[i].0 - positions[j].0;
                let dy = positions[i].1 - positions[j].1;
                let dist2 = dx * dx + dy * dy;
                let (dx, dy, factor) = if dist2 > 0.0001 && dist2.is_finite() {
                    (dx, dy, repel / dist2)
                } else {
                    // Coincident nodes: deterministic fallback
                    // direction at the old minimum distance.
                    let angle = ((i * 31 + j * 17) % 360) as f32 * std::f32::consts::PI / 180.0;
                    (angle.cos(), angle.sin(), repel / 0.01)
                };
                displacement[i].0 += dx * factor;
                displacement[i].1 += dy * factor;
                displacement[j].0 -= dx * factor;
                displacement[j].1 -= dy * factor;
            }
        }

        // Attraction along edges: d²/k.
        for &(a, b) in &graph.edges {
            if a >= n || b >= n {
                continue;
            }
            let (dx, dy) = (
                positions[a].0 - positions[b].0,
                positions[a].1 - positions[b].1,
            );
            let (dx, dy, dist) = direction(dx, dy, a, b);
            let force = (dist * dist) / (k * self.forces.link_distance.max(0.05))
                * self.forces.link_strength;
            displacement[a].0 -= dx * force;
            displacement[a].1 -= dy * force;
            displacement[b].0 += dx * force;
            displacement[b].1 += dy * force;
        }

        // Gravity toward the centre, proportional to distance.
        for i in 0..n {
            displacement[i].0 -= positions[i].0 * GRAVITY * self.forces.center;
            displacement[i].1 -= positions[i].1 * GRAVITY * self.forces.center;
        }
        let displacement = &self.displacement;
        let positions = &mut self.positions;
        for i in 0..n {
            if Some(i) == self.pinned {
                positions[i] = (0.0, 0.0);
                continue;
            }
            let (dx, dy) = displacement[i];
            let length = (dx * dx + dy * dy).sqrt();
            if length > 0.0 && length.is_finite() {
                let capped = length.min(temperature);
                positions[i].0 += dx / length * capped;
                positions[i].1 += dy / length * capped;
            }
            // Keep every node inside the world, whatever the forces did.
            let half = WORLD / 2.0;
            positions[i].0 = positions[i].0.clamp(-half, half);
            positions[i].1 = positions[i].1.clamp(-half, half);
            if !positions[i].0.is_finite() || !positions[i].1.is_finite() {
                positions[i] = (0.0, 0.0);
            }
        }
    }
}

/// Unit direction and distance for a delta, with a deterministic
/// fallback direction for coincident nodes so forces never produce
/// NaN or a stuck pair.
fn direction(dx: f32, dy: f32, i: usize, j: usize) -> (f32, f32, f32) {
    let dist = (dx * dx + dy * dy).sqrt();
    if dist > 0.01 && dist.is_finite() {
        (dx / dist, dy / dist, dist)
    } else {
        let angle = ((i * 31 + j * 17) % 360) as f32 * std::f32::consts::PI / 180.0;
        (angle.cos(), angle.sin(), 0.01)
    }
}

/// Small deterministic angle offset from a path (FNV-1a), so two
/// vaults with the same note count don't seed identically and one
/// vault always seeds the same.
fn hash_jitter(path: &Path) -> f32 {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in path.to_string_lossy().bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    (hash % 628) as f32 / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault_index::IndexedNote;

    fn index_with(notes: &[(&str, &str)]) -> VaultIndex {
        // Build an index from in-memory contents via a temp vault, the
        // same path the app uses (VaultIndex::build over disk).
        let dir = std::env::temp_dir().join(format!(
            "mindvault-graph-test-{}-{:p}",
            std::process::id(),
            notes.as_ptr()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        for (relative, contents) in notes {
            let path = dir.join(relative);
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(&path, contents);
        }
        let index = VaultIndex::build(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        index
    }

    fn titles(graph: &Graph) -> Vec<&str> {
        graph.nodes.iter().map(|n| n.title.as_str()).collect()
    }

    fn edge_titles(graph: &Graph) -> Vec<(&str, &str)> {
        graph
            .edges
            .iter()
            .map(|&(a, b)| (graph.nodes[a].title.as_str(), graph.nodes[b].title.as_str()))
            .collect()
    }

    #[test]
    fn build_resolves_wikilinks_aliases_and_markdown_links() {
        let index = index_with(&[
            (
                "Alpha.md",
                "Links [[Beta]] and [[Gamma|the third]] and [[Delta#Heading]].",
            ),
            ("Beta.md", "Back to [[Alpha]]."),
            (
                "sub/Gamma.md",
                "---\naliases: [Third]\n---\nSee [alpha](../Alpha.md).",
            ),
            ("Delta.md", "Alias link [[Third]]."),
        ]);
        let graph = Graph::build(&index);
        assert_eq!(graph.total_notes, 4);
        assert_eq!(graph.unresolved, 0);
        // Alpha-Beta (both directions, one edge), Alpha-Gamma,
        // Alpha-Delta, Gamma-Alpha (same edge), Delta-Gamma via alias.
        assert_eq!(
            edge_titles(&graph),
            vec![
                ("Alpha", "Beta"),
                ("Alpha", "Delta"),
                ("Alpha", "Gamma"),
                ("Delta", "Gamma"),
            ]
        );
        assert_eq!(graph.node_index(Path::new("/nonexistent")), None);
        let degrees: Vec<usize> = graph.nodes.iter().map(|n| n.degree).collect();
        assert_eq!(degrees, vec![3, 1, 2, 2]);
    }

    #[test]
    fn build_dedupes_drops_self_links_and_counts_unresolved() {
        let index = index_with(&[
            (
                "A.md",
                "[[B]] [[B]] [[A]] [[Missing]] [[Missing]] [web](https://example.com) \
                 [mail](mailto:a@b.c) ![[pic.png]] [[B#part]]",
            ),
            ("B.md", "[[A]]"),
            ("Orphan.md", "Nothing links here."),
        ]);
        let graph = Graph::build(&index);
        assert_eq!(
            edge_titles(&graph),
            vec![("A", "B"), ("A", "Missing"), ("A", "pic.png")]
        );
        // One distinct missing target from A; the external, mail and
        // image links are not unresolved note links.
        assert_eq!(graph.unresolved, 1);
        let orphan = graph
            .nodes
            .iter()
            .find(|n| n.title == "Orphan")
            .map(|n| n.degree);
        assert_eq!(orphan, Some(0));
    }

    #[test]
    fn duplicate_titles_resolve_to_shortest_path() {
        let index = index_with(&[
            ("Home.md", "[[Note]]"),
            ("Note.md", ""),
            ("deep/nested/Note.md", ""),
        ]);
        let graph = Graph::build(&index);
        assert_eq!(graph.edges.len(), 1);
        let (a, b) = graph.edges[0];
        let paths: Vec<String> = [a, b]
            .iter()
            .map(|&i| graph.nodes[i].path.to_string_lossy().into_owned())
            .collect();
        assert!(paths.iter().any(|p| p.ends_with("/Home.md")), "{paths:?}");
        assert!(
            paths
                .iter()
                .any(|p| p.ends_with("/Note.md") && !p.contains("nested")),
            "{paths:?}"
        );
    }

    #[test]
    fn local_subgraph_respects_depth() {
        // Chain A-B-C-D plus a branch B-E.
        let index = index_with(&[
            ("A.md", "[[B]]"),
            ("B.md", "[[C]] [[E]]"),
            ("C.md", "[[D]]"),
            ("D.md", ""),
            ("E.md", ""),
        ]);
        let graph = Graph::build(&index);
        let b = graph
            .nodes
            .iter()
            .position(|n| n.title == "B")
            .unwrap_or(usize::MAX);

        let depth1 = graph.local(b, 1);
        assert_eq!(titles(&depth1), vec!["A", "B", "C", "E"]);
        assert_eq!(depth1.edges.len(), 3);

        let depth2 = graph.local(b, 2);
        assert_eq!(titles(&depth2), vec!["A", "B", "C", "D", "E"]);
        assert_eq!(depth2.edges.len(), 4);

        let depth0 = graph.local(b, 0);
        assert_eq!(titles(&depth0), vec!["B"]);
        assert!(depth0.edges.is_empty());

        // Out-of-range centre is an empty graph, not a panic.
        assert!(graph.local(usize::MAX, 2).is_empty());
    }

    #[test]
    fn filtered_keeps_matches_neighbours_and_orphan_rules() {
        let index = index_with(&[
            ("Alpha.md", "[[Beta]]"),
            ("Beta.md", "[[Gamma]]"),
            ("Gamma.md", ""),
            ("Lonely.md", ""),
        ]);
        let graph = Graph::build(&index);

        // Query match keeps its neighbours for context.
        let filtered = graph.filtered("beta", true);
        assert_eq!(titles(&filtered), vec!["Alpha", "Beta", "Gamma"]);

        // Orphans hidden by default rule; a direct match still shows.
        let no_orphans = graph.filtered("", false);
        assert_eq!(titles(&no_orphans), vec!["Alpha", "Beta", "Gamma"]);
        let orphan_match = graph.filtered("lonely", false);
        assert_eq!(titles(&orphan_match), vec!["Lonely"]);

        let none = graph.filtered("no such note", true);
        assert!(none.is_empty());
    }

    #[test]
    fn capped_keeps_highest_degree_and_centre() {
        let index = index_with(&[
            ("Hub.md", "[[A]] [[B]] [[C]]"),
            ("A.md", ""),
            ("B.md", ""),
            ("C.md", ""),
            ("Alone.md", ""),
        ]);
        let graph = Graph::build(&index);
        let (capped, hidden) = graph.capped(2, None);
        assert_eq!(hidden, 3);
        assert_eq!(titles(&capped), vec!["A", "Hub"]);

        let alone = graph
            .nodes
            .iter()
            .position(|n| n.title == "Alone")
            .unwrap_or(usize::MAX);
        let (capped, hidden) = graph.capped(2, Some(alone));
        assert_eq!(hidden, 3);
        assert!(titles(&capped).contains(&"Alone"));
        assert!(titles(&capped).contains(&"Hub"));

        let (uncapped, hidden) = graph.capped(500, None);
        assert_eq!(hidden, 0);
        assert_eq!(uncapped.nodes.len(), 5);
    }

    #[test]
    fn layout_is_deterministic_finite_and_bounded() {
        let index = index_with(&[
            ("A.md", "[[B]] [[C]]"),
            ("B.md", "[[C]] [[D]]"),
            ("C.md", "[[D]]"),
            ("D.md", "[[A]]"),
            ("Orphan.md", ""),
        ]);
        let graph = Graph::build(&index);

        let mut first = Simulation::new(&graph, None);
        first.settle(&graph);
        let mut second = Simulation::new(&graph, None);
        second.settle(&graph);
        assert_eq!(first.positions(), second.positions());
        assert!(first.settled());
        for &(x, y) in first.positions() {
            assert!(x.is_finite() && y.is_finite(), "({x}, {y})");
            assert!(x.abs() <= WORLD / 2.0 && y.abs() <= WORLD / 2.0);
        }
        // Linked nodes end up closer than the world is wide, and not
        // stacked on one point.
        let spread = first
            .positions()
            .iter()
            .map(|&(x, y)| x.abs() + y.abs())
            .fold(0.0f32, f32::max);
        assert!(spread > 10.0, "layout collapsed: {spread}");
    }

    #[test]
    fn layout_pins_centre_and_handles_tiny_graphs() {
        let index = index_with(&[("Only.md", "")]);
        let graph = Graph::build(&index);
        let mut sim = Simulation::new(&graph, Some(0));
        sim.settle(&graph);
        assert_eq!(sim.positions(), &[(0.0, 0.0)]);

        let empty = Graph::default();
        let mut sim = Simulation::new(&empty, None);
        assert!(sim.step(&empty, 4));
        assert!(sim.positions().is_empty());

        // Pinned centre stays at the origin while neighbours settle.
        let index = index_with(&[("A.md", "[[B]]"), ("B.md", "[[C]]"), ("C.md", "")]);
        let graph = Graph::build(&index);
        let mut sim = Simulation::new(&graph, Some(1));
        sim.settle(&graph);
        assert_eq!(sim.positions()[1], (0.0, 0.0));
    }

    #[test]
    fn directed_edges_and_relations() {
        let index = index_with(&[
            ("Hub.md", "[[Alpha]] [[Beta]]"),
            ("Alpha.md", "[[Hub]]"),
            ("Beta.md", ""),
            ("Gamma.md", "[[Hub]]"),
        ]);
        let graph = Graph::build(&index);
        let hub = graph
            .nodes
            .iter()
            .position(|n| n.title == "Hub")
            .unwrap_or(usize::MAX);
        let rel = graph.relations(hub);
        let names = |list: &[usize]| -> Vec<&str> {
            list.iter()
                .map(|&i| graph.nodes[i].title.as_str())
                .collect()
        };
        assert_eq!(names(&rel.incoming), vec!["Alpha", "Gamma"]);
        assert_eq!(names(&rel.outgoing), vec!["Alpha", "Beta"]);
        assert_eq!(names(&rel.neighbours), vec!["Alpha", "Beta", "Gamma"]);
        // Undirected edges dedupe the mutual Hub<->Alpha link.
        assert_eq!(graph.edges.len(), 3);
        assert_eq!(graph.directed_edges.len(), 4);
    }

    #[test]
    fn phantom_nodes_and_kind_filters() {
        let index = index_with(&[
            (
                "Projects/Alpha.md",
                "#work [[Beta]] [[Missing Note]] ![[diagram.png]]",
            ),
            ("Projects/Beta.md", "#work #home"),
            ("Home.md", "#home [[Alpha]]"),
        ]);
        let graph = Graph::build(&index);
        assert_eq!(graph.total_notes, 3);
        assert_eq!(graph.unresolved, 1);
        let kinds: Vec<NodeKind> = graph.nodes.iter().map(|n| n.kind).collect();
        assert!(kinds.contains(&NodeKind::Unresolved));
        assert!(kinds.contains(&NodeKind::Attachment));
        assert_eq!(kinds.iter().filter(|k| **k == NodeKind::Tag).count(), 2);
        // Folder recorded vault-relative; root notes get "".
        let alpha = graph.nodes.iter().find(|n| n.title == "Alpha");
        assert_eq!(alpha.map(|n| n.folder.as_str()), Some("Projects"));

        let base = GraphFilters {
            show_orphans: true,
            show_tags: false,
            show_attachments: false,
            existing_only: true,
        };
        assert_eq!(
            titles(&graph.filtered_with("", &base)),
            vec!["Home", "Alpha", "Beta"]
        );
        let everything = GraphFilters {
            show_tags: true,
            show_attachments: true,
            existing_only: false,
            ..base
        };
        let all = graph.filtered_with("", &everything);
        assert_eq!(all.nodes.len(), 7);
        assert!(titles(&all).contains(&"#work"));
        assert!(titles(&all).contains(&"Missing Note"));
        assert!(titles(&all).contains(&"diagram.png"));
        // Search by tag finds tagged notes plus their neighbours.
        let by_tag = graph.filtered_with("#home", &base);
        assert!(titles(&by_tag).contains(&"Beta"));
        assert!(titles(&by_tag).contains(&"Home"));
    }

    #[test]
    fn color_groups_by_folder_and_tag() {
        let index = index_with(&[
            ("Projects/Alpha.md", "#work"),
            ("Projects/Beta.md", "#work"),
            ("Home.md", "#home"),
            ("Loose.md", ""),
        ]);
        let graph = Graph::build(&index);
        let notes_only = graph.filtered("", true);
        let by_folder = color_groups(&notes_only, GroupBy::Folder);
        // Tie at 2 each: key order puts "(vault root)" first.
        assert!(
            by_folder
                .iter()
                .any(|g| g.key == "Projects" && g.count == 2)
        );
        assert!(
            by_folder
                .iter()
                .any(|g| g.key == "(vault root)" && g.count == 2)
        );
        // Hues differ between groups and are palette values.
        assert_ne!(by_folder[0].hue, by_folder[1].hue);
        assert!(GROUP_HUES.contains(&by_folder[0].hue));
        let by_tag = color_groups(&notes_only, GroupBy::Tag);
        assert_eq!(by_tag[0].key, "#work");
        assert_eq!(by_tag.len(), 2); // untagged Loose is ungrouped
        assert!(color_groups(&notes_only, GroupBy::None).is_empty());
    }

    #[test]
    fn label_alpha_fades_with_zoom_and_hubs() {
        assert_eq!(label_alpha(0.2, 1.0, 0), 0.0);
        assert_eq!(label_alpha(3.0, 1.0, 0), 1.0);
        assert_eq!(label_alpha(0.2, 0.0, 0), 1.0);
        // Monotonic in zoom; hubs visible earlier than leaves.
        assert!(label_alpha(1.0, 0.5, 0) < label_alpha(1.4, 0.5, 0));
        assert!(label_alpha(0.8, 0.5, 9) > label_alpha(0.8, 0.5, 0));
    }

    #[test]
    fn arrow_head_geometry() {
        let head = arrow_head((0.0, 0.0), (100.0, 0.0), 5.0).unwrap_or([(0.0, 0.0); 3]);
        assert!((head[0].0 - 93.0).abs() < 0.01); // tip stops at node edge + gap
        assert!(head[1].1 > 0.0 && head[2].1 < 0.0); // wings straddle the line
        assert!(arrow_head((0.0, 0.0), (10.0, 0.0), 5.0).is_none()); // too close
        assert!(arrow_head((0.0, 0.0), (0.0, 0.0), 5.0).is_none());
    }

    #[test]
    fn settings_sanitize_and_roundtrip() {
        let mut settings = GraphSettings {
            depth: 99,
            repel_force: f32::NAN,
            node_size: 50.0,
            label_fade: -1.0,
            ..GraphSettings::default()
        };
        settings = settings.sanitized();
        assert_eq!(settings.depth, 3);
        assert_eq!(settings.repel_force, 1.0);
        assert_eq!(settings.node_size, 2.0);
        assert_eq!(settings.label_fade, 0.0);
        let json = serde_json::to_string(&settings).unwrap_or_default();
        let back: GraphSettings = serde_json::from_str(&json).unwrap_or_default();
        assert_eq!(back, settings);
        // Old/partial state files still load with defaults.
        let partial: GraphSettings =
            serde_json::from_str(r#"{"show_tags":true}"#).unwrap_or_default();
        assert!(partial.show_tags);
        assert!(partial.arrows);
    }

    #[test]
    fn forces_change_layout() {
        let index = index_with(&[
            ("A.md", "[[B]]"),
            ("B.md", "[[C]]"),
            ("C.md", "[[D]]"),
            ("D.md", "[[A]]"),
            ("E.md", ""),
            ("F.md", ""),
        ]);
        let graph = Graph::build(&index).filtered("", true);
        // Mean pairwise distance: what repulsion actually increases.
        // (Radius-from-centre saturates: displacement is temperature-
        // capped and nodes clamp to the world box, so stronger repel
        // need not push the settled layout further from the centre.)
        let spread = |forces: Forces| {
            let mut sim = Simulation::with_forces(&graph, None, forces);
            sim.settle(&graph);
            let positions = sim.positions();
            let mut total = 0.0f32;
            let mut pairs = 0usize;
            for i in 0..positions.len() {
                for j in (i + 1)..positions.len() {
                    let (dx, dy) = (
                        positions[i].0 - positions[j].0,
                        positions[i].1 - positions[j].1,
                    );
                    total += (dx * dx + dy * dy).sqrt();
                    pairs += 1;
                }
            }
            total / pairs.max(1) as f32
        };
        let calm = spread(Forces::default());
        // Directionality is asserted at the low end: at high repel
        // the settled layout saturates (temperature-capped steps,
        // nodes clamped to the world box), so spread stops growing
        // monotonically even though the layout still changes.
        let weak_repel = spread(Forces {
            repel: 0.2,
            ..Forces::default()
        });
        let centred = spread(Forces {
            center: 2.0,
            repel: 0.2,
            ..Forces::default()
        });
        assert!(weak_repel < calm, "weak repel {weak_repel} vs calm {calm}");
        assert!(centred < calm, "centred {centred} vs calm {calm}");
    }

    #[test]
    fn indexed_note_fixture_is_what_we_think() {
        // Guard the fixture helper: titles come from file stems.
        let note = IndexedNote::parse(PathBuf::from("/v/X.md"), "X".into(), "[[Y]]");
        assert_eq!(note.links.len(), 1);
        assert_eq!(note.links[0].target, "Y");
    }
}
