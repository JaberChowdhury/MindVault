//! Tag aggregation for the Tags pane.
//!
//! The vault index stores each note's tags as a flat list (`project/alpha`
//! keeps its `/`); this module folds those lists into the nested tree the
//! pane paints, with a note count per node. A node's count is the number
//! of notes carrying that tag *or any descendant of it* — exactly the
//! notes clicking the node lists — and a note carrying both `#a` and
//! `#a/b` still counts once for `a`.
//!
//! Tag identity is case-insensitive (`#Work` and `#work` are one tag, as
//! in Obsidian); the casing shown is the first one seen. Pure logic, no
//! GPUI, so the counting is unit-tested without a window.

use std::collections::{HashMap, HashSet};

/// One node of the tag tree: `project/alpha` is a child of `project`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TagNode {
    /// Full tag path without `#`, e.g. `project/alpha`.
    pub(crate) path: String,
    /// Last path segment, what the row shows.
    pub(crate) label: String,
    /// Notes carrying this tag or a descendant of it.
    pub(crate) count: usize,
    pub(crate) children: Vec<TagNode>,
}

/// One visible row of the tree, flattened for painting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FlatTag {
    pub(crate) path: String,
    pub(crate) label: String,
    pub(crate) depth: usize,
    pub(crate) count: usize,
    pub(crate) has_children: bool,
    pub(crate) collapsed: bool,
}

/// Normalize a raw tag (from the index or frontmatter) to the form the
/// pane uses: no leading `#`, no empty segments, no surrounding space.
/// `None` for anything that is not a tag at all.
pub(crate) fn normalize(tag: &str) -> Option<String> {
    let tag = tag.trim().trim_start_matches('#').trim();
    let segments: Vec<&str> = tag
        .split('/')
        .map(str::trim)
        .filter(|segment| !segment.is_empty())
        .collect();
    if segments.is_empty() {
        None
    } else {
        Some(segments.join("/"))
    }
}

/// Whether `tag` is `selected` or nested under it (case-insensitive).
/// This is the filter behind clicking a tag in the pane.
pub(crate) fn matches(tag: &str, selected: &str) -> bool {
    let (Some(tag), Some(selected)) = (normalize(tag), normalize(selected)) else {
        return false;
    };
    let tag = tag.to_lowercase();
    let selected = selected.to_lowercase();
    tag == selected
        || tag
            .strip_prefix(&selected)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Fold per-note tag lists into the sorted tag tree. Ancestor nodes are
/// created even when no note carries the ancestor tag itself (`#a/b`
/// alone still shows an `a` node holding `b`).
pub(crate) fn aggregate<'a>(per_note: impl IntoIterator<Item = &'a [String]>) -> Vec<TagNode> {
    // Lowercased path -> (display path, note count).
    let mut counts: HashMap<String, (String, usize)> = HashMap::new();
    // Scratch reused across notes: expanded ancestor paths for the
    // current note, deduplicated by lowercase form.
    let mut expanded: Vec<std::borrow::Cow<'_, str>> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for tags in per_note {
        // Expand to ancestors and dedupe per note first, so a note with
        // both `#a` and `#a/b` counts once for `a`.
        expanded.clear();
        seen.clear();
        for tag in tags {
            // Fast path: an already-clean tag (the index stores them
            // that way) borrows instead of split/join allocating.
            let clean = !tag.starts_with('#')
                && !tag.contains(char::is_whitespace)
                && !tag.starts_with('/')
                && !tag.ends_with('/')
                && !tag.contains("//");
            let normalized: std::borrow::Cow<'_, str> = if clean && !tag.is_empty() {
                std::borrow::Cow::Borrowed(tag.as_str())
            } else {
                match normalize(tag) {
                    Some(tag) => std::borrow::Cow::Owned(tag),
                    None => continue,
                }
            };
            for (end, _) in normalized.match_indices('/') {
                let ancestor = &normalized[..end];
                if !seen.iter().any(|s| s.eq_ignore_ascii_case(ancestor)) {
                    seen.push(ancestor.to_lowercase());
                    expanded.push(std::borrow::Cow::Owned(ancestor.to_string()));
                }
            }
            if !seen.iter().any(|s| s.eq_ignore_ascii_case(&normalized)) {
                seen.push(normalized.to_lowercase());
                expanded.push(normalized);
            }
        }
        for path in expanded.drain(..) {
            // Already-lowercase paths (most tags) look up in place;
            // only mixed-case paths allocate a lowered key.
            if path.chars().all(|c| !c.is_uppercase()) {
                match counts.get_mut(path.as_ref()) {
                    Some(entry) => entry.1 += 1,
                    None => {
                        counts.insert(path.to_string(), (path.into_owned(), 1));
                    }
                }
            } else {
                let entry = counts
                    .entry(path.to_lowercase())
                    .or_insert_with(|| (path.clone().into_owned(), 0));
                entry.1 += 1;
            }
        }
    }

    // Build the tree from the flat counts, parents before children.
    let mut paths: Vec<&(String, usize)> = counts.values().collect();
    paths.sort_by(|a, b| crate::vault_index::cmp_lower(&a.0, &b.0));
    let mut roots: Vec<TagNode> = Vec::new();
    for (path, count) in paths {
        insert(&mut roots, "", path, *count);
    }
    sort_nodes(&mut roots);
    roots
}

fn insert(nodes: &mut Vec<TagNode>, prefix: &str, path: &str, count: usize) {
    let (head, rest) = match path.split_once('/') {
        Some((head, rest)) => (head, Some(rest)),
        None => (path, None),
    };
    let node_path = if prefix.is_empty() {
        head.to_string()
    } else {
        format!("{prefix}/{head}")
    };
    let position = nodes
        .iter()
        .position(|node| node.label.eq_ignore_ascii_case(head));
    let index = match position {
        Some(index) => index,
        None => {
            nodes.push(TagNode {
                path: node_path.clone(),
                label: head.to_string(),
                count: 0,
                children: Vec::new(),
            });
            nodes.len() - 1
        }
    };
    match rest {
        Some(rest) => insert(&mut nodes[index].children, &node_path, rest, count),
        None => nodes[index].count = count,
    }
}

fn sort_nodes(nodes: &mut [TagNode]) {
    nodes.sort_by(|a, b| crate::vault_index::cmp_lower(&a.label, &b.label));
    for node in nodes {
        sort_nodes(&mut node.children);
    }
}

/// Flatten the tree into visible rows, skipping the children of any node
/// whose lowercased path is in `collapsed`.
pub(crate) fn flatten(nodes: &[TagNode], collapsed: &HashSet<String>) -> Vec<FlatTag> {
    let mut out = Vec::new();
    flatten_into(nodes, 0, collapsed, &mut out);
    out
}

fn flatten_into(
    nodes: &[TagNode],
    depth: usize,
    collapsed: &HashSet<String>,
    out: &mut Vec<FlatTag>,
) {
    for node in nodes {
        let is_collapsed = collapsed.contains(&node.path.to_lowercase());
        out.push(FlatTag {
            path: node.path.clone(),
            label: node.label.clone(),
            depth,
            count: node.count,
            has_children: !node.children.is_empty(),
            collapsed: is_collapsed,
        });
        if !is_collapsed {
            flatten_into(&node.children, depth + 1, collapsed, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(tags: &[&str]) -> Vec<String> {
        tags.iter().map(|tag| tag.to_string()).collect()
    }

    #[test]
    fn counts_notes_per_tag() {
        let notes = [note(&["work", "home"]), note(&["work"]), note(&[])];
        let tree = aggregate(notes.iter().map(Vec::as_slice));
        assert_eq!(tree.len(), 2);
        assert_eq!(tree[0].label, "home");
        assert_eq!(tree[0].count, 1);
        assert_eq!(tree[1].label, "work");
        assert_eq!(tree[1].count, 2);
    }

    #[test]
    fn nested_tags_form_a_tree_with_subtree_counts() {
        let notes = [
            note(&["project/alpha"]),
            note(&["project/beta", "project"]),
            note(&["project/alpha"]),
        ];
        let tree = aggregate(notes.iter().map(Vec::as_slice));
        assert_eq!(tree.len(), 1);
        let project = &tree[0];
        assert_eq!(project.path, "project");
        // All three notes are under `project`; the one carrying both
        // `project` and `project/beta` counts once.
        assert_eq!(project.count, 3);
        assert_eq!(project.children.len(), 2);
        assert_eq!(project.children[0].path, "project/alpha");
        assert_eq!(project.children[0].label, "alpha");
        assert_eq!(project.children[0].count, 2);
        assert_eq!(project.children[1].count, 1);
    }

    #[test]
    fn ancestor_nodes_exist_without_the_ancestor_tag() {
        let notes = [note(&["a/b/c"])];
        let tree = aggregate(notes.iter().map(Vec::as_slice));
        assert_eq!(tree[0].label, "a");
        assert_eq!(tree[0].count, 1);
        assert_eq!(tree[0].children[0].label, "b");
        assert_eq!(tree[0].children[0].children[0].path, "a/b/c");
    }

    #[test]
    fn identity_is_case_insensitive_and_deduped_per_note() {
        let notes = [note(&["Work", "work", "#WORK"]), note(&["work"])];
        let tree = aggregate(notes.iter().map(Vec::as_slice));
        assert_eq!(tree.len(), 1);
        assert_eq!(tree[0].label, "Work");
        assert_eq!(tree[0].count, 2);
    }

    #[test]
    fn junk_tags_are_dropped() {
        let notes = [note(&["", "#", " / ", "real"])];
        let tree = aggregate(notes.iter().map(Vec::as_slice));
        assert_eq!(tree.len(), 1);
        assert_eq!(tree[0].label, "real");
    }

    #[test]
    fn flatten_respects_collapsed_nodes() {
        let notes = [note(&["a/b", "a/c", "z"])];
        let tree = aggregate(notes.iter().map(Vec::as_slice));
        let open = flatten(&tree, &HashSet::new());
        assert_eq!(
            open.iter().map(|row| row.path.as_str()).collect::<Vec<_>>(),
            ["a", "a/b", "a/c", "z"]
        );
        assert_eq!(open[1].depth, 1);
        assert!(open[0].has_children);

        let collapsed: HashSet<String> = ["a".to_string()].into_iter().collect();
        let shut = flatten(&tree, &collapsed);
        assert_eq!(
            shut.iter().map(|row| row.path.as_str()).collect::<Vec<_>>(),
            ["a", "z"]
        );
        assert!(shut[0].collapsed);
    }

    #[test]
    fn matches_covers_descendants_only() {
        assert!(matches("project", "project"));
        assert!(matches("project/alpha", "Project"));
        assert!(matches("#project/alpha", "project"));
        assert!(!matches("projectx", "project"));
        assert!(!matches("project", "project/alpha"));
        assert!(!matches("", "project"));
    }
}
