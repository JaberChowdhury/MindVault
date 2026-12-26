//! The embedded ~30k frequency dictionary (`data/words.bin`,
//! provenance in `data/README.md`): front-coded sorted words with
//! a log-scaled rank bucket each, decoded once into a trie on
//! first use. Nothing is decoded while the feature is off.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::trie::{Source, Trie};

const WORDS: &[u8] = include_bytes!("../data/words.bin");

/// Score of a dictionary word from its rank bucket (0 = most
/// frequent): common words outrank titles/headings, rare ones
/// still do, and every dictionary word sits below vault
/// vocabulary (see `engine` score bands).
pub fn score(bucket: u8) -> i32 {
    700 - i32::from(bucket)
}

/// Decode the front-coded blob into (word, rank bucket) pairs in
/// alphabetical order. Format: `scripts/gen_words.py`.
pub fn decode() -> Vec<(String, u8)> {
    let mut out = Vec::with_capacity(30_000);
    let mut prev = String::new();
    let mut at = 0usize;
    while at < WORDS.len() {
        let packed = WORDS[at];
        at += 1;
        let (shared, len) = if packed == 0xFF {
            let pair = (usize::from(WORDS[at]), usize::from(WORDS[at + 1]));
            at += 2;
            pair
        } else {
            (usize::from(packed >> 4), usize::from(packed & 0x0F))
        };
        let suffix = std::str::from_utf8(&WORDS[at..at + len]).unwrap_or("");
        at += len;
        let bucket = WORDS[at];
        at += 1;
        let mut word: String = prev.chars().take(shared).collect();
        word.push_str(suffix);
        out.push((word.clone(), bucket));
        prev = word;
    }
    out
}

/// The dictionary as a completion trie, built once.
pub fn trie() -> &'static Trie {
    static TRIE: OnceLock<Trie> = OnceLock::new();
    TRIE.get_or_init(|| {
        let mut trie = Trie::new();
        for (word, bucket) in decode() {
            trie.insert(&word, score(bucket), Source::Dictionary);
        }
        trie
    })
}

/// Rank bucket of a word, for spell-correction ranking.
pub fn bucket(word: &str) -> Option<u8> {
    static BUCKETS: OnceLock<HashMap<String, u8>> = OnceLock::new();
    BUCKETS
        .get_or_init(|| decode().into_iter().collect())
        .get(word)
        .copied()
}

/// SymSpell-style deletion index for edit-distance-1 correction:
/// every one-char deletion of every dictionary word, mapping to
/// the words that produce it. Built once, only when a correction
/// is actually needed.
pub fn deletions() -> &'static HashMap<String, Vec<String>> {
    static INDEX: OnceLock<HashMap<String, Vec<String>>> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut index: HashMap<String, Vec<String>> = HashMap::new();
        for (word, _) in decode() {
            for variant in delete_variants(&word) {
                index.entry(variant).or_default().push(word.clone());
            }
        }
        index
    })
}

/// `word` with each single char removed, in order.
pub fn delete_variants(word: &str) -> Vec<String> {
    word.char_indices()
        .map(|(at, ch)| {
            let mut variant = String::with_capacity(word.len() - ch.len_utf8());
            variant.push_str(&word[..at]);
            variant.push_str(&word[at + ch.len_utf8()..]);
            variant
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn dictionary_decodes_sorted_with_ranks() {
        let words = decode();
        assert_eq!(words.len(), 24_798);
        assert!(words.windows(2).all(|pair| pair[0].0 < pair[1].0));
        // "the" is the most frequent word; "separate" is common.
        assert_eq!(bucket("the"), Some(0));
        assert!(bucket("separate").is_some_and(|b| b < 200));
        assert_eq!(bucket("seperate"), None);
        assert!(trie().contains("separate"));
        let best = trie().best("separ", 1);
        assert_eq!(best[0].0, "separate");
    }
}
