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
pub(crate) const MAX_GRAPH_NODES: usize = 2000;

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
    #[default]
    None,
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
    /// Most nodes laid out at once (highest-degree kept past it).
    #[serde(default = "default_max_nodes")]
    pub(crate) max_nodes: usize,
    /// Bumped when the shipped defaults change meaningfully; older
    /// state files are migrated once (see `sanitized`). Field-level
    /// default is 0 (NOT the struct default) so state files written
    /// before this field existed read as version 0 and migrate.
    #[serde(default)]
    pub(crate) defaults_version: u32,
}

fn default_max_nodes() -> usize {
    MAX_GRAPH_NODES
}

impl Default for GraphSettings {
    fn default() -> Self {
        Self {
            show_orphans: true,
            show_tags: false,
            show_attachments: false,
            existing_only: false,
            arrows: false,
            group_by: GroupBy::default(),
            depth: 1,
            center_force: 1.0,
            repel_force: 1.0,
            link_distance: 1.0,
            link_strength: 1.0,
            node_size: 1.0,
            link_thickness: 1.0,
            label_fade: 0.45,
            max_nodes: MAX_GRAPH_NODES,
            defaults_version: 1,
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
        self.max_nodes = self.max_nodes.clamp(250, 5000);
        // One-time migration to the Obsidian-parity defaults
        // (2026-12-23): state saved by older builds could carry
        // orphans hidden + existing-only + folder rainbow groups +
        // arrows, which made a 233-note vault draw 61 giant
        // coloured blobs instead of Obsidian's full dot field.
        // Reset exactly those four to the new defaults once; a
        // user who re-toggles them afterwards keeps their choice
        // (defaults_version is then 1).
        if self.defaults_version < 1 {
            self.show_orphans = true;
            self.existing_only = false;
            self.group_by = GroupBy::None;
            self.arrows = false;
            self.defaults_version = 1;
        }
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

/// Label opacity for a node at effective `scale` (screen px per
/// layout unit — NOT the relative zoom factor, which is ~1.0 at
/// Fit whether the vault has 20 notes or 2,000; keying fade off
/// zoom labelled every node in the zoomed-out whole-graph view).
/// Fades in as you zoom past a threshold set by the label-fade
/// slider (0 = always visible, 1 = only deep zoom). At the
/// default fade, Fit over a few hundred notes (scale ~0.9) shows
/// no labels and ~1.6x that shows them, Obsidian-style. Hubs
/// (degree >= 6) fade in a little earlier.
pub(crate) fn label_alpha(scale: f32, fade: f32, degree: usize) -> f32 {
    if fade <= 0.0 {
        return 1.0;
    }
    let threshold = 0.7 + fade.clamp(0.0, 1.0) * 1.4;
    let hub_bonus = if degree >= 6 { 0.18 } else { 0.0 };
    ((scale + hub_bonus - (threshold - 0.2)) / 0.4).clamp(0.0, 1.0)
}

/// How a node paints while another (or itself) is hovered:
/// Obsidian parity — hovered + neighbours stay bright, the rest dim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HoverEmphasis {
    Normal,
    Focused,
    Neighbour,
    Dimmed,
}

pub(crate) fn hover_emphasis(
    hovered: Option<usize>,
    node: usize,
    is_neighbour: bool,
) -> HoverEmphasis {
    match hovered {
        None => HoverEmphasis::Normal,
        Some(h) if h == node => HoverEmphasis::Focused,
        Some(_) if is_neighbour => HoverEmphasis::Neighbour,
        Some(_) => HoverEmphasis::Dimmed,
    }
}

impl HoverEmphasis {
    /// Node fill opacity under this emphasis.
    pub(crate) fn fill_opacity(self) -> f32 {
        match self {
            Self::Dimmed => 0.18,
            Self::Normal | Self::Focused | Self::Neighbour => 1.0,
        }
    }
    /// Edge opacity: incident edges brighten, unrelated fade hard.
    pub(crate) fn edge_opacity(self) -> f32 {
        match self {
            Self::Focused | Self::Neighbour => 0.9,
            Self::Dimmed => 0.10,
            Self::Normal => 0.22,
        }
    }
}

/// Graph label text: focused nodes show the full title; others cap
/// at 32 chars on ONE line (never wrapped — Obsidian labels are
/// single-line) with an ellipsis so a cut label never reads as the
/// whole name.
pub(crate) fn label_text(title: &str, focused: bool) -> String {
    if focused || title.chars().count() <= 32 {
        title.to_string()
    } else {
        let head: String = title.chars().take(31).collect();
        format!("{head}\u{2026}")
    }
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

/// Middle-truncate a long group key (folder path) for the legend:
/// keep the head and the leaf, elide the middle
/// (`Academic/6th…/preparation`). The full path stays in the tooltip.
pub(crate) fn middle_truncate(text: &str, max_chars: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars || max_chars < 5 {
        return text.to_string();
    }
    let keep = max_chars - 1;
    let head = keep / 2;
    let tail = keep - head;
    let head: String = chars[..head].iter().collect();
    let tail: String = chars[chars.len() - tail..].iter().collect();
    format!("{head}…{tail}")
}

// ---- force-directed layout ----------------------------------------------

/// Layout space is roughly a square this many units across, centred
/// on the origin; the view scales it to fit its pane. The simulation
/// is *not* clamped to it (see [`Simulation`]) — Fit frames whatever
/// bounding box the forces produce.
pub(crate) const WORLD: f32 = 1000.0;
/// Alpha decays 1 -> ~0 over this many ticks (d3-force style), then
/// the view's settle loop stops and idle CPU is zero.
const MAX_ITERATIONS: usize = 300;
/// Many-body charge at repel = 1 (d3-force `forceManyBody` form:
/// acceleration = delta * charge * alpha / max(d^2, d_min^2)).
const CHARGE: f32 = -85.0;
/// Repulsion cutoff: beyond this, clusters stop shoving each other
/// across the canvas (the old sim's long-range push plus bounds
/// clamping pinned whole clusters in rows along the edges).
const CHARGE_CUTOFF: f32 = 600.0;
/// Preferred link length at link_distance = 1.
const LINK_LENGTH: f32 = 64.0;
/// Centering gravity at center = 1: acceleration toward the origin
/// proportional to distance, strong enough to keep disconnected
/// clusters and orphans in frame, weak enough not to collapse them.
const GRAVITY: f32 = 0.021;
/// Velocity retained per tick (d3-force velocityDecay 0.4).
const VELOCITY_KEEP: f32 = 0.6;
/// Barnes–Hut opening angle.
const THETA: f32 = 0.9;

/// A d3-force-style velocity-Verlet simulation over one graph:
/// Barnes–Hut many-body repulsion, degree-weighted link springs,
/// centering gravity and a collision pass. Positions are layout
/// units (see [`WORLD`]).
///
/// This replaces a Fruchterman–Reingold step that normalised every
/// displacement to a large temperature cap and hard-clamped nodes
/// into the world square: force magnitudes were discarded, nodes
/// slammed into the bounds on the first frames and stayed pinned
/// there in straight rows along the edges with an empty centre
/// (MD's 235-note vault, 2026-12-22).
pub(crate) struct Simulation {
    positions: Vec<(f32, f32)>,
    velocities: Vec<(f32, f32)>,
    /// Collision radius per node (degree-scaled).
    radii: Vec<f32>,
    pinned: Option<usize>,
    /// Node held by an in-progress drag (fixed at the pointer).
    dragged: Option<usize>,
    iteration: usize,
    max_iterations: usize,
    alpha: f32,
    forces: Forces,
    /// Per-tick scratch, reused across ticks: the quadtree cells,
    /// the Barnes-Hut traversal stack, and the collision grid.
    /// Rebuilding them per tick allocated a fresh tree, one stack
    /// Vec per node, and a HashMap of bucket Vecs — at 120fps the
    /// allocator was a visible slice of the 8.3ms frame (Wave 16).
    tree_cells: Vec<QuadCell>,
    stack: Vec<usize>,
    grid: std::collections::HashMap<(i32, i32), Vec<usize>>,
}

impl Simulation {
    /// Seed positions deterministically: a phyllotaxis spiral
    /// (radius grows with sqrt(index), so density is uniform),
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
                let radius = 15.0 * (i as f32 + 0.5).sqrt();
                let angle = i as f32 * 2.399_963 + hash_jitter(&node.path) * 0.15;
                (radius * angle.cos(), radius * angle.sin())
            })
            .collect();
        let radii = graph
            .nodes
            .iter()
            .map(|node| (5.0 + 1.7 * (node.degree as f32).sqrt()).min(13.0))
            .collect();
        Self {
            velocities: vec![(0.0, 0.0); n],
            positions,
            radii,
            pinned: pinned.filter(|&p| p < n),
            dragged: None,
            iteration: 0,
            max_iterations: if n <= 1 { 0 } else { MAX_ITERATIONS },
            alpha: 1.0,
            forces,
            tree_cells: Vec::new(),
            stack: Vec::new(),
            grid: std::collections::HashMap::new(),
        }
    }

    /// Apply new force multipliers and reheat partway, so moving a
    /// Forces slider visibly re-settles the layout from where it is
    /// instead of restarting (or doing nothing once settled).
    pub(crate) fn set_forces(&mut self, forces: Forces) {
        self.forces = forces;
        self.reheat(0.5);
    }

    /// Raise alpha to at least `alpha` and reopen the tick budget,
    /// so a settled layout animates again (forces slider, node drag).
    pub(crate) fn reheat(&mut self, alpha: f32) {
        if self.max_iterations > 0 {
            self.alpha = self.alpha.max(alpha.clamp(0.0, 1.0));
            self.iteration = self.iteration.min(self.max_iterations / 3);
        }
    }

    pub(crate) fn positions(&self) -> &[(f32, f32)] {
        &self.positions
    }

    pub(crate) fn settled(&self) -> bool {
        self.iteration >= self.max_iterations
    }

    /// Hold `node` at a layout position while the user drags it;
    /// neighbours keep simulating around it. `None` releases it.
    pub(crate) fn drag_to(&mut self, node: Option<usize>, pos: (f32, f32)) {
        self.dragged = node.filter(|&i| i < self.positions.len());
        if let Some(i) = self.dragged {
            self.positions[i] = pos;
            self.velocities[i] = (0.0, 0.0);
            self.reheat(0.3);
        }
    }

    /// Run up to `iterations` more ticks; returns whether the layout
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
        // Alpha cooling toward 0 over the tick budget.
        let decay = 1.0 - 0.001f32.powf(1.0 / MAX_ITERATIONS as f32);
        self.alpha += (0.0 - self.alpha) * decay;
        let alpha = self.alpha;

        // Many-body repulsion (Barnes–Hut).
        let charge = CHARGE * self.forces.repel.max(0.0);
        if charge != 0.0 {
            QuadTree::build_into(&mut self.tree_cells, &self.positions);
            for i in 0..n {
                let (ax, ay) = QuadTree::accel(
                    &self.tree_cells,
                    &mut self.stack,
                    &self.positions,
                    i,
                    charge,
                    alpha,
                );
                self.velocities[i].0 += ax;
                self.velocities[i].1 += ay;
            }
        }

        // Link springs (d3 forceLink): strength 1/min(degree),
        // displacement split by degree bias so hubs move less.
        let rest = LINK_LENGTH * self.forces.link_distance.max(0.05);
        for &(a, b) in &graph.edges {
            if a >= n || b >= n {
                continue;
            }
            let (dx, dy) = (
                self.positions[b].0 + self.velocities[b].0
                    - self.positions[a].0
                    - self.velocities[a].0,
                self.positions[b].1 + self.velocities[b].1
                    - self.positions[a].1
                    - self.velocities[a].1,
            );
            let (ux, uy, dist) = direction(dx, dy, a, b);
            let (da, db) = (
                graph.nodes[a].degree.max(1) as f32,
                graph.nodes[b].degree.max(1) as f32,
            );
            let strength = self.forces.link_strength / da.min(db);
            let force = (dist - rest) * alpha * strength;
            let bias = da / (da + db);
            self.velocities[b].0 -= ux * force * bias;
            self.velocities[b].1 -= uy * force * bias;
            self.velocities[a].0 += ux * force * (1.0 - bias);
            self.velocities[a].1 += uy * force * (1.0 - bias);
        }

        // Centering gravity + integrate (velocity Verlet flavour:
        // forces already applied to velocity above).
        let gravity = GRAVITY * self.forces.center.max(0.0);
        for i in 0..n {
            if Some(i) == self.pinned {
                self.positions[i] = (0.0, 0.0);
                self.velocities[i] = (0.0, 0.0);
                continue;
            }
            if Some(i) == self.dragged {
                self.velocities[i] = (0.0, 0.0);
                continue;
            }
            self.velocities[i].0 -= self.positions[i].0 * gravity * alpha;
            self.velocities[i].1 -= self.positions[i].1 * gravity * alpha;
            self.velocities[i].0 *= VELOCITY_KEEP;
            self.velocities[i].1 *= VELOCITY_KEEP;
            self.positions[i].0 += self.velocities[i].0;
            self.positions[i].1 += self.velocities[i].1;
            if !self.positions[i].0.is_finite() || !self.positions[i].1.is_finite() {
                self.positions[i] = (0.0, 0.0);
                self.velocities[i] = (0.0, 0.0);
            }
        }

        self.collide();
    }

    /// Positional collision pass over a uniform grid: overlapping
    /// nodes are pushed apart by half the overlap each (pinned /
    /// dragged nodes don't move; the other node takes the full push).
    fn collide(&mut self) {
        let n = self.positions.len();
        let cell = 40.0f32;
        // Reused grid: buckets cleared, allocations kept. Keys for
        // cells no node visits this tick stay as empty buckets —
        // bounded by the layout's extent, and `get` below treats
        // empty as absent. Taken out so the loop can mutate
        // positions while reading it; put back at the end.
        for bucket in self.grid.values_mut() {
            bucket.clear();
        }
        for (i, &(x, y)) in self.positions.iter().enumerate() {
            self.grid
                .entry(((x / cell).floor() as i32, (y / cell).floor() as i32))
                .or_default()
                .push(i);
        }
        let grid = std::mem::take(&mut self.grid);
        for i in 0..n {
            let (x, y) = self.positions[i];
            let (cx, cy) = ((x / cell).floor() as i32, (y / cell).floor() as i32);
            for gx in (cx - 1)..=(cx + 1) {
                for gy in (cy - 1)..=(cy + 1) {
                    let Some(bucket) = grid.get(&(gx, gy)) else {
                        continue;
                    };
                    for &j in bucket {
                        if j <= i {
                            continue;
                        }
                        let (dx, dy) = (
                            self.positions[j].0 - self.positions[i].0,
                            self.positions[j].1 - self.positions[i].1,
                        );
                        let min = self.radii[i] + self.radii[j];
                        let dist2 = dx * dx + dy * dy;
                        if dist2 >= min * min {
                            continue;
                        }
                        let (ux, uy, dist) = direction(dx, dy, i, j);
                        let push = (min - dist) / 2.0;
                        let i_fixed = Some(i) == self.pinned || Some(i) == self.dragged;
                        let j_fixed = Some(j) == self.pinned || Some(j) == self.dragged;
                        if !i_fixed {
                            let p = if j_fixed { push * 2.0 } else { push };
                            self.positions[i].0 -= ux * p;
                            self.positions[i].1 -= uy * p;
                        }
                        if !j_fixed {
                            let p = if i_fixed { push * 2.0 } else { push };
                            self.positions[j].0 += ux * p;
                            self.positions[j].1 += uy * p;
                        }
                    }
                }
            }
        }
        self.grid = grid;
    }
}

/// Barnes–Hut quadtree over the current positions: each cell stores
/// its point count and centre of mass; a cell far enough away
/// (size / distance < THETA) acts as one body. Keeps repulsion
/// O(n log n) so a 2,000-node graph ticks in well under a frame.
struct QuadTree;

struct QuadCell {
    cx: f32,
    cy: f32,
    half: f32,
    count: usize,
    /// Centre of mass.
    mx: f32,
    my: f32,
    /// Leaf point index, or `usize::MAX` for internal/empty cells.
    point: usize,
    children: [Option<usize>; 4],
}

impl QuadTree {
    /// Build into caller-owned scratch (cleared, capacity kept).
    fn build_into(cells: &mut Vec<QuadCell>, positions: &[(f32, f32)]) {
        let (mut min_x, mut min_y) = (f32::MAX, f32::MAX);
        let (mut max_x, mut max_y) = (f32::MIN, f32::MIN);
        for &(x, y) in positions {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
        let half = ((max_x - min_x).max(max_y - min_y) / 2.0).max(1.0) + 1.0;
        cells.clear();
        cells.push(QuadCell {
            cx: (min_x + max_x) / 2.0,
            cy: (min_y + max_y) / 2.0,
            half,
            count: 0,
            mx: 0.0,
            my: 0.0,
            point: usize::MAX,
            children: [None; 4],
        });
        for i in 0..positions.len() {
            Self::insert(cells, 0, i, positions, 0);
        }
    }

    fn insert(
        cells: &mut Vec<QuadCell>,
        cell: usize,
        point: usize,
        positions: &[(f32, f32)],
        depth: usize,
    ) {
        let (x, y) = positions[point];
        {
            let c = &mut cells[cell];
            let total = c.count as f32;
            c.mx = (c.mx * total + x) / (total + 1.0);
            c.my = (c.my * total + y) / (total + 1.0);
            c.count += 1;
        }
        if depth > 40 {
            return; // coincident points: aggregate only
        }
        if cells[cell].count == 1 {
            cells[cell].point = point;
            return;
        }
        // Internal cell: push any resident leaf point down first.
        let resident = cells[cell].point;
        if resident != usize::MAX {
            cells[cell].point = usize::MAX;
            let child = Self::child_for(cells, cell, positions[resident]);
            Self::insert(cells, child, resident, positions, depth + 1);
        }
        let child = Self::child_for(cells, cell, (x, y));
        Self::insert(cells, child, point, positions, depth + 1);
    }

    fn child_for(cells: &mut Vec<QuadCell>, cell: usize, pos: (f32, f32)) -> usize {
        let (cx, cy, half) = {
            let c = &cells[cell];
            (c.cx, c.cy, c.half)
        };
        let quadrant = usize::from(pos.0 >= cx) + 2 * usize::from(pos.1 >= cy);
        if let Some(child) = cells[cell].children[quadrant] {
            return child;
        }
        let quarter = half / 2.0;
        let child = cells.len();
        cells.push(QuadCell {
            cx: if pos.0 >= cx {
                cx + quarter
            } else {
                cx - quarter
            },
            cy: if pos.1 >= cy {
                cy + quarter
            } else {
                cy - quarter
            },
            half: quarter,
            count: 0,
            mx: 0.0,
            my: 0.0,
            point: usize::MAX,
            children: [None; 4],
        });
        cells[cell].children[quadrant] = Some(child);
        child
    }

    /// Repulsion acceleration on point `i` from the whole tree.
    /// `stack` is caller scratch (cleared here, capacity kept) —
    /// allocating it per node per tick was n allocations a frame.
    fn accel(
        cells: &[QuadCell],
        stack: &mut Vec<usize>,
        positions: &[(f32, f32)],
        i: usize,
        charge: f32,
        alpha: f32,
    ) -> (f32, f32) {
        let (x, y) = positions[i];
        stack.clear();
        stack.push(0usize);
        let (mut ax, mut ay) = (0.0f32, 0.0f32);
        while let Some(idx) = stack.pop() {
            let cell = &cells[idx];
            if cell.count == 0 || cell.point == i {
                continue;
            }
            let (dx, dy) = (cell.mx - x, cell.my - y);
            let dist2 = dx * dx + dy * dy;
            let is_leaf = cell.point != usize::MAX;
            // Aggregate when far enough (Barnes–Hut criterion) or leaf.
            if is_leaf || (cell.half * 2.0) * (cell.half * 2.0) < THETA * THETA * dist2 {
                if dist2 > CHARGE_CUTOFF * CHARGE_CUTOFF {
                    continue;
                }
                // d3 form, softened below 10 units so coincident
                // nodes get a bounded push (collision separates them).
                let w = charge * alpha * cell.count as f32 / dist2.max(100.0);
                if dist2 > 0.0001 {
                    ax += dx * w;
                    ay += dy * w;
                } else {
                    let angle = (i % 360) as f32 * std::f32::consts::PI / 180.0;
                    ax += angle.cos() * charge.abs() * alpha * 0.1;
                    ay += angle.sin() * charge.abs() * alpha * 0.1;
                }
            } else {
                for child in cell.children.into_iter().flatten() {
                    stack.push(child);
                }
            }
        }
        (ax, ay)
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
            assert!(x.abs() <= WORLD && y.abs() <= WORLD);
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

    /// MD-like synthetic vault graph: hub clusters + chains +
    /// orphans, deterministic (no RNG): cluster sizes cycle, links
    /// follow a fixed pattern, the last ~15% are orphans.
    fn synthetic_graph(n: usize) -> Graph {
        let mut edges: Vec<(usize, usize)> = Vec::new();
        let mut i = 0;
        let mut cluster_no = 0;
        while i < n {
            let size = [3usize, 5, 8, 12, 20, 30][cluster_no % 6].min(n - i);
            let hub = i;
            for j in (i + 1)..(i + size) {
                if j % 5 != 4 {
                    edges.push((hub, j));
                }
                if j > i + 1 && j % 3 == 0 {
                    edges.push((j - 1, j));
                }
            }
            i += size;
            cluster_no += 1;
        }
        let orphan_from = n * 85 / 100;
        edges.retain(|&(a, b)| a < orphan_from && b < orphan_from);
        edges.sort_unstable();
        edges.dedup();
        let mut degree = vec![0usize; n];
        for &(a, b) in &edges {
            degree[a] += 1;
            degree[b] += 1;
        }
        let nodes = (0..n)
            .map(|i| GraphNode {
                path: PathBuf::from(format!("folder{}/note{i}.md", i % 8)),
                title: format!("note{i}"),
                degree: degree[i],
                kind: NodeKind::Note,
                tags: Vec::new(),
                folder: format!("folder{}", i % 8),
            })
            .collect();
        Graph {
            nodes,
            directed_edges: edges.clone(),
            edges,
            adjacency: vec![Vec::new(); n],
            unresolved: 0,
            total_notes: n,
        }
    }

    fn layout_metrics(graph: &Graph, sim: &Simulation) -> (f32, f32, f32, f32, f32) {
        let pos = sim.positions();
        let (mut min_x, mut min_y) = (f32::MAX, f32::MAX);
        let (mut max_x, mut max_y) = (f32::MIN, f32::MIN);
        for &(x, y) in pos {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
        let mut edge_lens: Vec<f32> = graph
            .edges
            .iter()
            .map(|&(a, b)| {
                let (dx, dy) = (pos[a].0 - pos[b].0, pos[a].1 - pos[b].1);
                (dx * dx + dy * dy).sqrt()
            })
            .collect();
        edge_lens.sort_by(|a, b| a.total_cmp(b));
        let edge_median = edge_lens.get(edge_lens.len() / 2).copied().unwrap_or(0.0);
        let center_frac = pos
            .iter()
            .filter(|&&(x, y)| x * x + y * y < 250.0 * 250.0)
            .count() as f32
            / pos.len().max(1) as f32;
        // Fraction of nodes pinned near the bounding-box border
        // (the old clamp bug put whole clusters in edge rows).
        let border = pos
            .iter()
            .filter(|&&(x, y)| {
                x - min_x < 2.0 || max_x - x < 2.0 || y - min_y < 2.0 || max_y - y < 2.0
            })
            .count() as f32
            / pos.len().max(1) as f32;
        (
            max_x - min_x,
            max_y - min_y,
            edge_median,
            center_frac,
            border,
        )
    }

    #[test]
    fn layout_235_nodes_is_organic_not_edge_pinned() {
        // MD's vault size. Regression: nodes clumped in straight
        // rows along the bounds, huge empty centre.
        let graph = synthetic_graph(235);
        let mut sim = Simulation::new(&graph, None);
        sim.settle(&graph);
        assert!(sim.settled());
        let (w, h, edge_median, center_frac, border) = layout_metrics(&graph, &sim);
        assert!((450.0..1500.0).contains(&w), "bbox width {w}");
        assert!((450.0..1500.0).contains(&h), "bbox height {h}");
        assert!(
            (25.0..120.0).contains(&edge_median),
            "median edge {edge_median}"
        );
        assert!(center_frac > 0.06, "empty centre: {center_frac}");
        assert!(border < 0.12, "edge-pinned rows: {border}");
        // No two nodes stacked.
        let pos = sim.positions();
        let mut min_pair = f32::MAX;
        for i in 0..pos.len() {
            for j in (i + 1)..pos.len() {
                let (dx, dy) = (pos[i].0 - pos[j].0, pos[i].1 - pos[j].1);
                min_pair = min_pair.min((dx * dx + dy * dy).sqrt());
            }
        }
        assert!(min_pair > 6.0, "stacked nodes: {min_pair}");
    }

    #[test]
    fn layout_md_vault_233_sparse_spreads_like_obsidian() {
        // MD's vault shape: 233 notes, only ~61 linked (89 links),
        // the rest orphans. Obsidian draws an organic circular dot
        // field; the old tuning collapsed linked clusters into
        // cramped blobs. Build that shape: 10 small clusters
        // covering 61 notes + 172 orphans, all shown.
        let mut edges: Vec<(usize, usize)> = Vec::new();
        let mut i = 0;
        for size in [12usize, 10, 8, 7, 6, 5, 5, 4, 2, 2] {
            for j in (i + 1)..(i + size) {
                edges.push((i, j));
                if j > i + 1 {
                    edges.push((j - 1, j));
                }
            }
            i += size;
        }
        assert_eq!(i, 61);
        let n = 233;
        let mut degree = vec![0usize; n];
        for &(a, b) in &edges {
            degree[a] += 1;
            degree[b] += 1;
        }
        let nodes = (0..n)
            .map(|k| GraphNode {
                path: PathBuf::from(format!("note{k}.md")),
                title: format!("note{k}"),
                degree: degree[k],
                kind: NodeKind::Note,
                tags: Vec::new(),
                folder: String::new(),
            })
            .collect();
        let graph = Graph {
            nodes,
            directed_edges: edges.clone(),
            edges,
            adjacency: vec![Vec::new(); n],
            unresolved: 23,
            total_notes: n,
        };
        // Default filters show every note (orphans included).
        let shown = graph.filtered_with("", &GraphSettings::default().filters());
        assert_eq!(shown.nodes.len(), 233);
        let mut sim = Simulation::new(&graph, None);
        sim.settle(&graph);
        let (w, h, edge_median, _center, border) = layout_metrics(&graph, &sim);
        // Roughly circular, well spread (not a collapsed blob,
        // not exploded past framing).
        assert!((550.0..1600.0).contains(&w), "bbox width {w}");
        assert!((550.0..1600.0).contains(&h), "bbox height {h}");
        assert!((w / h) > 0.55 && (w / h) < 1.8, "aspect {w}x{h}");
        assert!((30.0..130.0).contains(&edge_median), "edge {edge_median}");
        assert!(border < 0.12, "edge-pinned {border}");
        // Orphans distribute through the field, not one clump:
        // their mean radius is comparable to linked nodes'.
        let pos = sim.positions();
        let mean_radius = |orphans: bool| {
            let (mut sum, mut count) = (0.0f32, 0usize);
            for (k, &(x, y)) in pos.iter().enumerate() {
                if (degree[k] == 0) == orphans {
                    sum += (x * x + y * y).sqrt();
                    count += 1;
                }
            }
            sum / count.max(1) as f32
        };
        let (orphan_r, linked_r) = (mean_radius(true), mean_radius(false));
        assert!(
            orphan_r > linked_r * 0.6,
            "orphans clumped centre: {orphan_r} vs linked {linked_r}"
        );
        // No stacked dots.
        let mut min_pair = f32::MAX;
        for a in 0..pos.len() {
            for b in (a + 1)..pos.len() {
                let (dx, dy) = (pos[a].0 - pos[b].0, pos[a].1 - pos[b].1);
                min_pair = min_pair.min((dx * dx + dy * dy).sqrt());
            }
        }
        assert!(min_pair > 5.0, "stacked nodes: {min_pair}");
    }

    #[test]
    fn layout_50_and_2000_nodes_settle() {
        for n in [50usize, 2000] {
            let graph = synthetic_graph(n);
            let started = std::time::Instant::now();
            let mut sim = Simulation::new(&graph, None);
            sim.settle(&graph);
            let elapsed = started.elapsed();
            assert!(sim.settled());
            assert!(
                sim.positions()
                    .iter()
                    .all(|&(x, y)| x.is_finite() && y.is_finite())
            );
            let (w, h, edge_median, _, border) = layout_metrics(&graph, &sim);
            assert!(w > 200.0 && h > 200.0, "n={n} bbox {w}x{h}");
            assert!(edge_median < 160.0, "n={n} median edge {edge_median}");
            assert!(border < 0.12, "n={n} edge-pinned {border}");
            // Barnes-Hut keeps 2,000 nodes interactive; generous
            // bound for debug builds on a shared VM.
            assert!(elapsed.as_secs() < 30, "n={n} settle took {elapsed:?}");
        }
    }

    /// Frame-budget bench (Wave 16): per-tick sim cost at MD's vault
    /// size (233), the drawn cap (500) and the uncapped stress size
    /// (2,000). Ignored: run explicitly in release —
    /// `cargo test -p markdown-editor --release graph_step_bench --
    /// --ignored --nocapture`. Reports the median tick over a full
    /// settle, so the number is what one frame's step chunk pays.
    #[test]
    #[ignore = "bench; run in release with --nocapture"]
    #[allow(clippy::print_stdout)] // bench output is the point
    fn graph_step_bench() {
        for n in [233usize, 500, 2000] {
            let graph = synthetic_graph(n);
            let mut sim = Simulation::new(&graph, None);
            let mut ticks = Vec::new();
            while !sim.settled() {
                let started = std::time::Instant::now();
                sim.step(&graph, 1);
                ticks.push(started.elapsed().as_secs_f64() * 1000.0);
            }
            ticks.sort_by(f64::total_cmp);
            let median = ticks[ticks.len() / 2];
            let p95 = ticks[(ticks.len() * 95 / 100).min(ticks.len() - 1)];
            println!(
                "graph_step n={n} edges={} tick_ms median={median:.3} p95={p95:.3}",
                graph.edges.len()
            );
        }
    }

    #[test]
    fn drag_holds_node_and_reheats() {
        let graph = synthetic_graph(50);
        let mut sim = Simulation::new(&graph, None);
        sim.settle(&graph);
        assert!(sim.settled());
        sim.drag_to(Some(3), (400.0, -300.0));
        assert!(!sim.settled(), "drag reheats the layout");
        sim.step(&graph, 10);
        assert_eq!(sim.positions()[3], (400.0, -300.0));
        sim.drag_to(None, (0.0, 0.0));
        sim.settle(&graph);
        assert!(sim.settled());
    }

    #[test]
    fn middle_truncate_keeps_head_and_leaf() {
        assert_eq!(middle_truncate("Rust/projects", 34), "Rust/projects");
        let long = "Academic/6th semister/Data Communication/final/preparation";
        let cut = middle_truncate(long, 34);
        assert_eq!(cut.chars().count(), 34);
        assert!(cut.starts_with("Academic/6th"), "{cut}");
        assert!(cut.ends_with("preparation"), "{cut}");
        assert!(cut.contains('…'));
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
        // Scale is screen px per layout unit: Fit over a few
        // hundred notes is ~0.9 and must show NO labels at the
        // default fade (Obsidian zoomed-out); zooming in ~1.7x
        // (scale ~1.55) shows them.
        assert_eq!(label_alpha(0.9, 0.45, 0), 0.0);
        assert_eq!(label_alpha(0.9, 0.45, 9), 0.0);
        assert!(label_alpha(1.55, 0.45, 0) > 0.9);
        assert_eq!(label_alpha(0.2, 1.0, 0), 0.0);
        assert_eq!(label_alpha(3.0, 1.0, 0), 1.0);
        assert_eq!(label_alpha(0.2, 0.0, 0), 1.0);
        // Monotonic in scale; hubs visible earlier than leaves.
        assert!(label_alpha(1.0, 0.5, 0) < label_alpha(1.4, 0.5, 0));
        assert!(label_alpha(1.1, 0.5, 9) > label_alpha(1.1, 0.5, 0));
    }

    #[test]
    fn hover_emphasis_dims_non_neighbours() {
        assert_eq!(hover_emphasis(None, 3, false), HoverEmphasis::Normal);
        assert_eq!(hover_emphasis(Some(3), 3, false), HoverEmphasis::Focused);
        assert_eq!(hover_emphasis(Some(3), 4, true), HoverEmphasis::Neighbour);
        assert_eq!(hover_emphasis(Some(3), 5, false), HoverEmphasis::Dimmed);
        assert!(HoverEmphasis::Dimmed.fill_opacity() < 0.25);
        assert!(HoverEmphasis::Dimmed.edge_opacity() < HoverEmphasis::Normal.edge_opacity());
        assert!(HoverEmphasis::Focused.edge_opacity() > HoverEmphasis::Normal.edge_opacity());
    }

    #[test]
    fn label_text_caps_unfocused_titles() {
        assert_eq!(label_text("Short", false), "Short");
        let long = "x".repeat(80);
        assert_eq!(label_text(&long, true), long);
        let capped = label_text(&long, false);
        assert_eq!(capped.chars().count(), 32);
        assert!(capped.ends_with('\u{2026}'));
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
        // Obsidian defaults: orphans shown, unresolved shown, no
        // group colours, no arrows.
        assert!(partial.show_orphans);
        assert!(!partial.existing_only);
        assert_eq!(partial.group_by, GroupBy::None);
        assert!(!partial.arrows);
        assert_eq!(partial.max_nodes, MAX_GRAPH_NODES);
        // State saved by pre-parity builds migrates once...
        let legacy: GraphSettings = serde_json::from_str(
            r#"{"show_orphans":false,"existing_only":true,"group_by":"folder","arrows":true}"#,
        )
        .unwrap_or_default();
        let migrated = legacy.sanitized();
        assert!(migrated.show_orphans);
        assert!(!migrated.existing_only);
        assert_eq!(migrated.group_by, GroupBy::None);
        assert!(!migrated.arrows);
        // ...but a deliberate re-toggle afterwards is kept.
        let mut retoggled = migrated;
        retoggled.show_orphans = false;
        assert!(!retoggled.sanitized().show_orphans);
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
