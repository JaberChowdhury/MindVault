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
//! path (then lexicographically smallest). Edges are undirected and
//! deduplicated; self-links are dropped. Links whose target matches no
//! note are counted in [`Graph::unresolved`] rather than drawn as phantom
//! nodes, and links to attachments (images, PDFs, …) are ignored — they
//! are not notes and not unresolved note links either.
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

/// One note in the graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GraphNode {
    pub(crate) path: PathBuf,
    pub(crate) title: String,
    /// Undirected degree within this graph (after any filtering).
    pub(crate) degree: usize,
}

/// An undirected note graph. Nodes are kept sorted by path through
/// every transform so layout seeding is deterministic.
#[derive(Clone, Debug, Default)]
pub(crate) struct Graph {
    pub(crate) nodes: Vec<GraphNode>,
    /// Deduplicated undirected edges as `(min, max)` node indices, sorted.
    pub(crate) edges: Vec<(usize, usize)>,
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
        edges: Vec<(usize, usize)>,
        unresolved: usize,
        total_notes: usize,
    ) -> Self {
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

        let mut edges: BTreeSet<(usize, usize)> = BTreeSet::new();
        let mut unresolved: HashSet<(usize, String)> = HashSet::new();
        for (source, entry) in entries.iter().enumerate() {
            for link in &entry.links {
                let Some(target) = resolve_link(
                    link.target.trim(),
                    link.wikilink,
                    &entry.path,
                    &by_name,
                    &by_path,
                    &entries,
                ) else {
                    // External, attachment and empty targets are not
                    // unresolved note links; resolve_link already
                    // filtered those into `Resolution::Ignored`.
                    if let Some(normalized) = unresolved_key(link.target.trim()) {
                        unresolved.insert((source, normalized));
                    }
                    continue;
                };
                if target != source {
                    edges.insert((source.min(target), source.max(target)));
                }
            }
        }

        let nodes = entries
            .iter()
            .map(|entry| GraphNode {
                path: entry.path.clone(),
                title: entry.title.clone(),
                degree: 0,
            })
            .collect();
        Self::from_parts(
            nodes,
            edges.into_iter().collect(),
            unresolved.len(),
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

    /// Keep notes whose title or path contains `query`
    /// (case-insensitive) plus their direct neighbours, so a match
    /// still shows its context. With `show_orphans` false, degree-0
    /// notes are dropped — except ones the query itself matched, so
    /// searching for an orphan by name still finds it.
    pub(crate) fn filtered(&self, query: &str, show_orphans: bool) -> Graph {
        let query = query.trim().to_lowercase();
        let mut keep: BTreeSet<usize> = BTreeSet::new();
        if query.is_empty() {
            keep.extend(0..self.nodes.len());
            if !show_orphans {
                keep.retain(|&i| self.nodes[i].degree > 0);
            }
        } else {
            let mut matched: Vec<usize> = Vec::new();
            for (i, node) in self.nodes.iter().enumerate() {
                if node.title.to_lowercase().contains(&query)
                    || node.path.to_string_lossy().to_lowercase().contains(&query)
                {
                    matched.push(i);
                }
            }
            for &i in &matched {
                keep.insert(i);
                keep.extend(self.neighbours(i).iter().copied());
            }
            if !show_orphans {
                let matched: HashSet<usize> = matched.into_iter().collect();
                keep.retain(|&i| self.nodes[i].degree > 0 || matched.contains(&i));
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
        let edges = self
            .edges
            .iter()
            .filter_map(|&(a, b)| Some((*remap.get(&a)?, *remap.get(&b)?)))
            .map(|(a, b)| (a.min(b), a.max(b)))
            .collect();
        Graph::from_parts(nodes, edges, self.unresolved, self.total_notes)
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
    let lower = value.to_ascii_lowercase();
    if lower.ends_with(".md") {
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
    pinned: Option<usize>,
    iteration: usize,
    max_iterations: usize,
}

impl Simulation {
    /// Seed positions deterministically: a golden-angle spiral,
    /// jittered by a hash of each node's path. `pinned` (the local
    /// graph's centre) starts — and stays — at the origin.
    pub(crate) fn new(graph: &Graph, pinned: Option<usize>) -> Self {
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
            positions,
            pinned: pinned.filter(|&p| p < n),
            iteration: 0,
            max_iterations: if n <= 1 { 0 } else { MAX_ITERATIONS },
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

        let mut displacement = vec![(0.0f32, 0.0f32); n];

        // Repulsion between every pair: k²/d.
        for i in 0..n {
            for j in (i + 1)..n {
                let (dx, dy) = (
                    self.positions[i].0 - self.positions[j].0,
                    self.positions[i].1 - self.positions[j].1,
                );
                let (dx, dy, dist) = direction(dx, dy, i, j);
                let force = (k * k) / dist;
                displacement[i].0 += dx * force;
                displacement[i].1 += dy * force;
                displacement[j].0 -= dx * force;
                displacement[j].1 -= dy * force;
            }
        }

        // Attraction along edges: d²/k.
        for &(a, b) in &graph.edges {
            if a >= n || b >= n {
                continue;
            }
            let (dx, dy) = (
                self.positions[a].0 - self.positions[b].0,
                self.positions[a].1 - self.positions[b].1,
            );
            let (dx, dy, dist) = direction(dx, dy, a, b);
            let force = (dist * dist) / k;
            displacement[a].0 -= dx * force;
            displacement[a].1 -= dy * force;
            displacement[b].0 += dx * force;
            displacement[b].1 += dy * force;
        }

        for i in 0..n {
            if Some(i) == self.pinned {
                self.positions[i] = (0.0, 0.0);
                continue;
            }
            // Gravity toward the centre, proportional to distance.
            displacement[i].0 -= self.positions[i].0 * GRAVITY;
            displacement[i].1 -= self.positions[i].1 * GRAVITY;

            let (dx, dy) = displacement[i];
            let length = (dx * dx + dy * dy).sqrt();
            if length > 0.0 && length.is_finite() {
                let capped = length.min(temperature);
                self.positions[i].0 += dx / length * capped;
                self.positions[i].1 += dy / length * capped;
            }
            // Keep every node inside the world, whatever the forces did.
            let half = WORLD / 2.0;
            self.positions[i].0 = self.positions[i].0.clamp(-half, half);
            self.positions[i].1 = self.positions[i].1.clamp(-half, half);
            if !self.positions[i].0.is_finite() || !self.positions[i].1.is_finite() {
                self.positions[i] = (0.0, 0.0);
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
        assert_eq!(edge_titles(&graph), vec![("A", "B")]);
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
    fn indexed_note_fixture_is_what_we_think() {
        // Guard the fixture helper: titles come from file stems.
        let note = IndexedNote::parse(PathBuf::from("/v/X.md"), "X".into(), "[[Y]]");
        assert_eq!(note.links.len(), 1);
        assert_eq!(note.links[0].target, "Y");
    }
}
