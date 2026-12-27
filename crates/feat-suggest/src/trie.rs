//! Arena trie with best-first prefix completion.
//!
//! Each node remembers the best score in its subtree, so a prefix
//! lookup walks straight to the prefix and then expands only the
//! branches that can still win — the top few completions of a
//! 30k-word dictionary cost microseconds, not a subtree scan.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// Where a candidate came from. The score already encodes the
/// ranking between sources; this is for display and tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Vault,
    Dictionary,
    Title,
    Heading,
    Tag,
    NextWord,
    Spell,
}

#[derive(Default)]
struct Node {
    /// Sorted by byte; binary-searched on insert and lookup.
    children: Vec<(u8, u32)>,
    /// Best terminal score at or below this node.
    best: i32,
    terminal: Option<(i32, Source)>,
}

impl Node {
    fn child(&self, byte: u8) -> Option<u32> {
        self.children
            .binary_search_by_key(&byte, |&(b, _)| b)
            .ok()
            .map(|at| self.children[at].1)
    }
}

pub struct Trie {
    nodes: Vec<Node>,
}

impl Default for Trie {
    fn default() -> Self {
        Self::new()
    }
}

impl Trie {
    pub fn new() -> Self {
        Self {
            nodes: vec![Node {
                best: i32::MIN,
                ..Node::default()
            }],
        }
    }

    /// Insert `word` (already lowercased) at `score`; a word
    /// inserted twice keeps its best score and that score's source.
    pub fn insert(&mut self, word: &str, score: i32, source: Source) {
        let mut at = 0u32;
        let mut path = vec![0u32];
        for &byte in word.as_bytes() {
            let next = match self.nodes[at as usize].child(byte) {
                Some(next) => next,
                None => {
                    let next = self.nodes.len() as u32;
                    self.nodes.push(Node {
                        best: i32::MIN,
                        ..Node::default()
                    });
                    let children = &mut self.nodes[at as usize].children;
                    let pos = children
                        .binary_search_by_key(&byte, |&(b, _)| b)
                        .unwrap_or_else(|pos| pos);
                    children.insert(pos, (byte, next));
                    next
                }
            };
            at = next;
            path.push(at);
        }
        let node = &mut self.nodes[at as usize];
        if node.terminal.is_none_or(|(kept, _)| score > kept) {
            node.terminal = Some((score, source));
        }
        for ix in path {
            let node = &mut self.nodes[ix as usize];
            node.best = node.best.max(score);
        }
    }

    /// Whether `word` itself is a terminal (an exact known word).
    pub fn contains(&self, word: &str) -> bool {
        self.walk(word)
            .is_some_and(|at| self.nodes[at as usize].terminal.is_some())
    }

    fn walk(&self, prefix: &str) -> Option<u32> {
        let mut at = 0u32;
        for &byte in prefix.as_bytes() {
            at = self.nodes[at as usize].child(byte)?;
        }
        Some(at)
    }

    /// The `limit` best completions of `prefix`, best first. The
    /// prefix itself is included when it is a word; callers that
    /// want only longer completions filter it out.
    pub fn best(&self, prefix: &str, limit: usize) -> Vec<(String, i32, Source)> {
        let Some(root) = self.walk(prefix) else {
            return Vec::new();
        };
        // Best-first: expand the node whose subtree can still
        // produce the highest score; a terminal popped at its own
        // score is the next-best completion. Ties break toward
        // the lexicographically smaller word, so results are
        // deterministic. Words travel as bytes so a multi-byte
        // char mid-expansion needs no special case.
        #[derive(PartialEq, Eq)]
        struct Item {
            bound: i32,
            word: Reverse<Vec<u8>>,
            /// Node to expand, or `u32::MAX` for a terminal word
            /// queued at its own score (its source rides along).
            node: u32,
            source: Source,
        }
        impl Ord for Item {
            fn cmp(&self, other: &Self) -> std::cmp::Ordering {
                self.bound
                    .cmp(&other.bound)
                    .then_with(|| self.word.cmp(&other.word))
            }
        }
        impl PartialOrd for Item {
            fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
                Some(self.cmp(other))
            }
        }
        let mut heap = BinaryHeap::from([Item {
            bound: self.nodes[root as usize].best,
            word: Reverse(prefix.as_bytes().to_vec()),
            node: root,
            source: Source::Vault,
        }]);
        let mut out = Vec::with_capacity(limit);
        while let Some(item) = heap.pop() {
            if out.len() >= limit {
                break;
            }
            if item.node == u32::MAX {
                if let Ok(word) = String::from_utf8(item.word.0) {
                    out.push((word, item.bound, item.source));
                }
                continue;
            }
            let node = &self.nodes[item.node as usize];
            if let Some((score, source)) = node.terminal {
                heap.push(Item {
                    bound: score,
                    word: item.word.clone(),
                    node: u32::MAX,
                    source,
                });
            }
            for &(byte, child) in &node.children {
                let mut word = item.word.0.clone();
                word.push(byte);
                heap.push(Item {
                    bound: self.nodes[child as usize].best,
                    word: Reverse(word),
                    node: child,
                    source: Source::Vault,
                });
            }
        }
        out
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn best_first_by_score_then_word() {
        let mut trie = Trie::new();
        trie.insert("separate", 500, Source::Dictionary);
        trie.insert("separation", 300, Source::Dictionary);
        trie.insert("separately", 900, Source::Vault);
        trie.insert("separates", 500, Source::Dictionary);
        trie.insert("other", 999, Source::Vault);
        let best = trie.best("separ", 3);
        assert_eq!(
            best.iter().map(|(w, _, _)| w.as_str()).collect::<Vec<_>>(),
            ["separately", "separate", "separates"]
        );
        assert_eq!(best[0].2, Source::Vault);
        assert!(trie.contains("separate"));
        assert!(!trie.contains("separ"));
        assert!(trie.best("zzz", 4).is_empty());
        // Re-inserting keeps the best score (the longer
        // "separately" still outranks it as a completion).
        trie.insert("separate", 100, Source::Title);
        let best = trie.best("separate", 4);
        assert_eq!(best[0].0, "separately");
        assert!(best.contains(&("separate".to_string(), 500, Source::Dictionary)));
    }

    #[test]
    fn unicode_words_complete() {
        let mut trie = Trie::new();
        trie.insert("café", 10, Source::Vault);
        trie.insert("cafeteria", 5, Source::Dictionary);
        let best = trie.best("caf", 2);
        assert_eq!(best[0].0, "café");
    }
}
