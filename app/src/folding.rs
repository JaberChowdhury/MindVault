//! Per-note fold persistence.
//!
//! The editor owns fold state while a note is open (see
//! `crates/editor/src/editor/folding.rs`); this module is the shape it
//! takes in the vault's `.mindvault/state.json`, keyed by vault-relative
//! note path like the icon assignments. Obsidian likewise remembers
//! folds per note across sessions.
//!
//! A persisted fold is the root's block index plus the root's text. The
//! index alone would drift when the note is edited elsewhere between
//! sessions; the text alone cannot tell two identical headings apart.
//! Together: an exact index+text match wins, then the first unused
//! foldable block with the same text, then the bare index when it still
//! folds something. A fold that matches nothing is dropped — visible
//! text is the safe failure.

use std::collections::BTreeMap;

use editor::Editor;
use markdown::{Block, Part, SharedBlock};

/// One folded section root, as persisted.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct PersistedFold {
    pub(crate) block: usize,
    pub(crate) text: String,
}

/// Vault-relative note path -> its folded roots.
pub(crate) type FoldMap = BTreeMap<String, Vec<PersistedFold>>;

/// How much of a root's text is kept for matching. Headings and list
/// items identify themselves in their first words; a cap keeps a folded
/// paragraph-sized item from bloating the state file.
const TEXT_CAP: usize = 120;

fn root_text(block: &Block) -> String {
    let text = block
        .text_at(Part::Body)
        .or_else(|| block.text_at(Part::Code))
        .map_or("", |text| text.text.as_str());
    text.trim().chars().take(TEXT_CAP).collect()
}

/// The editor's current folds in persisted form.
pub(crate) fn capture(editor: &Editor) -> Vec<PersistedFold> {
    // In a text-buffer mode `folded_blocks` answers block indices of
    // the source as parsed, so the root text comes from that parse.
    let parsed;
    let blocks = if editor.is_text_buffer() {
        parsed = markdown::parse(&editor.source());
        &parsed.blocks
    } else {
        &editor.doc().blocks
    };
    editor
        .folded_blocks()
        .into_iter()
        .filter_map(|block| {
            blocks.get(block).map(|root| PersistedFold {
                block,
                text: root_text(root),
            })
        })
        .collect()
}

/// Resolve persisted folds against the note as it stands now, to root
/// block indices the editor can take. See the module doc for the
/// matching order.
pub(crate) fn restore(blocks: &[SharedBlock], folds: &[PersistedFold]) -> Vec<usize> {
    let foldable = |ix: usize| markdown::fold::fold_range(blocks, ix).is_some();
    let mut used: Vec<usize> = Vec::new();
    let mut out = Vec::new();
    for fold in folds {
        let exact = blocks
            .get(fold.block)
            .is_some_and(|root| root_text(root) == fold.text)
            && foldable(fold.block)
            && !used.contains(&fold.block);
        let matched = if exact {
            Some(fold.block)
        } else {
            (0..blocks.len()).find(|ix| {
                !used.contains(ix) && foldable(*ix) && root_text(&blocks[*ix]) == fold.text
            })
        }
        .or_else(|| (foldable(fold.block) && !used.contains(&fold.block)).then_some(fold.block));
        if let Some(ix) = matched {
            used.push(ix);
            out.push(ix);
        }
    }
    out.sort_unstable();
    out
}

/// Drop entries that cannot mean anything: empty fold lists, absurd
/// counts, overlong text. Run on load, like the icon map's sanitize.
pub(crate) fn sanitize(map: &mut FoldMap) {
    map.retain(|path, folds| {
        !path.is_empty()
            && !folds.is_empty()
            && folds.len() <= 4096
            && folds
                .iter()
                .all(|fold| fold.text.chars().count() <= TEXT_CAP)
    });
}

/// Move fold entries under a renamed note/folder prefix to the new
/// prefix, so folds follow a rename like icons do.
pub(crate) fn rename_prefix(map: &mut FoldMap, from: &str, to: &str) {
    let keys: Vec<String> = map
        .keys()
        .filter(|path| path.as_str() == from || path.starts_with(&format!("{from}/")))
        .cloned()
        .collect();
    let moved: Vec<(String, Vec<PersistedFold>)> = keys
        .into_iter()
        .filter_map(|path| map.remove(&path).map(|folds| (path, folds)))
        .collect();
    for (path, folds) in moved {
        let renamed = format!("{to}{}", &path[from.len()..]);
        map.insert(renamed, folds);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folds(pairs: &[(usize, &str)]) -> Vec<PersistedFold> {
        pairs
            .iter()
            .map(|(block, text)| PersistedFold {
                block: *block,
                text: text.to_string(),
            })
            .collect()
    }

    const NOTE: &str = "# Alpha\n\nbody\n\n## Beta\n\nbody\n\n# Alpha\n\nbody\n";

    #[test]
    fn exact_index_and_text_restores() {
        let doc = markdown::parse(NOTE);
        assert_eq!(restore(&doc.blocks, &folds(&[(2, "Beta")])), vec![2]);
    }

    #[test]
    fn identical_headings_are_told_apart_by_index() {
        let doc = markdown::parse(NOTE);
        // The second "# Alpha" is block 4; the first is block 0.
        assert_eq!(restore(&doc.blocks, &folds(&[(4, "Alpha")])), vec![4]);
        assert_eq!(
            restore(&doc.blocks, &folds(&[(0, "Alpha"), (4, "Alpha")])),
            vec![0, 4]
        );
    }

    #[test]
    fn a_shifted_section_is_found_by_text() {
        // A paragraph inserted above Beta between sessions.
        let doc = markdown::parse("# Alpha\n\nnew\n\nbody\n\n## Beta\n\nbody\n");
        assert_eq!(restore(&doc.blocks, &folds(&[(2, "Beta")])), vec![3]);
    }

    #[test]
    fn a_vanished_section_is_dropped_not_guessed() {
        let doc = markdown::parse("# Alpha\n\nbody\n");
        assert_eq!(
            restore(&doc.blocks, &folds(&[(4, "Beta")])),
            Vec::<usize>::new()
        );
    }

    #[test]
    fn rename_moves_a_folder_subtree() {
        let mut map = FoldMap::new();
        map.insert("Old/a.md".into(), folds(&[(0, "Alpha")]));
        map.insert("Oldish/b.md".into(), folds(&[(0, "Beta")]));
        rename_prefix(&mut map, "Old", "New");
        assert!(map.contains_key("New/a.md"));
        assert!(map.contains_key("Oldish/b.md"));
    }

    #[test]
    fn sanitize_drops_empty_and_overlong() {
        let mut map = FoldMap::new();
        map.insert("a.md".into(), folds(&[(0, "Alpha")]));
        map.insert("b.md".into(), Vec::new());
        map.insert("c.md".into(), folds(&[(0, &"x".repeat(TEXT_CAP + 1))]));
        sanitize(&mut map);
        assert_eq!(map.keys().collect::<Vec<_>>(), vec!["a.md"]);
    }
}
