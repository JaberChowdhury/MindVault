//! Local-first AI: on-device embedding index over the vault.
//!
//! Honest approach, no fake model: there is no bundled neural
//! network and no network call. Each note is embedded as a
//! 384-dimension signed hashing TF-IDF vector built entirely on
//! this machine:
//!
//! * tokens are Unicode alphanumeric words, lower-cased, with a
//!   small English stop-word list removed and a light suffix stem
//!   (`notes`/`noted`/`noting` meet at `not`);
//! * word unigrams (weight 1), adjacent word bigrams (0.6) and
//!   character trigrams of longer words (0.35) are hashed with
//!   FNV-1a into buckets with a pseudo-random sign, so collisions
//!   add noise instead of systematic bias (the "hashing trick");
//! * term frequency is sublinear (`1 + ln tf`), inverse document
//!   frequency is smoothed (`ln((N+1)/(df+1)) + 1`), title terms
//!   count three times, and the result is L2-normalised, so cosine
//!   similarity is a plain dot product.
//!
//! That captures shared vocabulary and phrasing well — related
//! notes, near-duplicates, "more like this" — and it is *not*
//! semantic understanding: synonyms with no shared stems
//! (`car`/`automobile`) do not meet. The UI says so instead of
//! dressing it up as a language model. A real on-device model
//! (e.g. a small sentence transformer) would need a bundled
//! weights file and an inference runtime; that is future work,
//! and this module's [`EmbeddingIndex`] API is the seam it would
//! slot into.
//!
//! Persistence / incrementality: the index stores, per note, only
//! its content hash, its sparse hashed bucket counts and its top
//! terms — never the note text. It is written atomically to
//! `<vault>/.mindvault/local-ai-index.json`. On the next open the
//! stored index is loaded and [`EmbeddingIndex::sync`] re-tokenises
//! only notes whose hash changed, drops vanished notes, and adds
//! new ones; IDF is then recomputed from the stored bucket counts,
//! which is cheap. Deleting the file is always safe: it rebuilds.
//! Nothing here touches the network or an account.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Embedding dimensionality. 384 keeps a 10k-note vault's dense
/// vectors at ~15 MB in memory while collisions stay rare for
/// note-sized vocabularies.
pub(crate) const DIM: usize = 384;
/// On-disk format version; a mismatch rebuilds from scratch.
const FORMAT_VERSION: u32 = 1;
/// File name inside `<vault>/.mindvault/`.
pub(crate) const INDEX_FILE: &str = "local-ai-index.json";
/// Top terms kept per note, for the "shared terms" explanation.
const TOP_TERMS: usize = 24;
/// Notes longer than this are embedded from their first bytes
/// (on a char boundary): relatedness is decided long before a
/// megabyte of prose, and one huge note must not stall the pane.
const MAX_EMBED_BYTES: usize = 256 * 1024;

/// One note to index: a stable key (vault-relative path in the
/// app), its title, and its body text.
#[derive(Clone, Debug)]
pub(crate) struct DocInput {
    pub(crate) key: String,
    pub(crate) title: String,
    pub(crate) body: String,
}

/// One ranked neighbour (or search hit).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Related {
    pub(crate) key: String,
    pub(crate) title: String,
    /// Cosine similarity in `[-1, 1]`; related rows are filtered
    /// to positive scores by the caller-facing methods.
    pub(crate) score: f32,
    /// Terms both notes rank highly — the honest "why".
    pub(crate) shared_terms: Vec<String>,
}

/// What a [`EmbeddingIndex::sync`] actually did, so the UI (and
/// tests) can prove incrementality instead of asserting it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SyncStats {
    pub(crate) added: usize,
    pub(crate) updated: usize,
    pub(crate) removed: usize,
    pub(crate) unchanged: usize,
}

/// One note for [`EmbeddingIndex::sync_hashed`]: the caller has
/// already hashed title+body (cheap, no clone) and only supplies
/// `body` when the hash differs from [`EmbeddingIndex::hash_of`],
/// so a keystroke in one note never clones every other body.
#[derive(Clone, Debug)]
pub(crate) struct SyncDoc {
    pub(crate) key: String,
    pub(crate) title: String,
    pub(crate) hash: u64,
    pub(crate) body: Option<String>,
}

/// App-side cache around the index: which vault it was loaded
/// for, the fingerprint it last synced at, and the last related
/// rows painted. Lives in `NotesApp` behind a `RefCell`.
#[derive(Default)]
pub(crate) struct LocalAiCache {
    pub(crate) index: EmbeddingIndex,
    pub(crate) loaded_for: Option<PathBuf>,
    pub(crate) fingerprint: u64,
    pub(crate) key_to_note: HashMap<String, usize>,
    pub(crate) rows: Option<(usize, u64, Vec<(usize, Related)>)>,
    pub(crate) persist_error: Option<String>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct StoredDoc {
    key: String,
    title: String,
    /// FNV-1a of title + body; the incremental-sync identity.
    hash: u64,
    /// Sparse hashed term counts: `(bucket, signed count)`,
    /// sorted by bucket. Title terms are already weighted in.
    buckets: Vec<(u16, f32)>,
    /// Highest-TF terms (stemmed), for shared-term explanations.
    top_terms: Vec<String>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct StoredIndex {
    version: u32,
    dim: usize,
    docs: Vec<StoredDoc>,
}

/// The embedding index: stored sparse counts plus the dense,
/// IDF-weighted, normalised vectors derived from them.
#[derive(Clone, Debug, Default)]
pub(crate) struct EmbeddingIndex {
    docs: Vec<StoredDoc>,
    by_key: HashMap<String, usize>,
    /// Document frequency per bucket, rebuilt after every sync.
    df: Vec<u32>,
    /// Dense normalised embedding per doc, parallel to `docs`.
    vectors: Vec<Vec<f32>>,
}

impl EmbeddingIndex {
    pub(crate) fn new() -> Self {
        Self {
            docs: Vec::new(),
            by_key: HashMap::new(),
            df: vec![0; DIM],
            vectors: Vec::new(),
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.docs.len()
    }

    // Used by tests and the semantic-search seam; the pane
    // reads `len` directly.
    #[allow(dead_code)]
    pub(crate) fn is_empty(&self) -> bool {
        self.docs.is_empty()
    }

    /// Content hash of an indexed note, for incremental callers.
    pub(crate) fn hash_of(&self, key: &str) -> Option<u64> {
        self.by_key.get(key).map(|at| self.docs[*at].hash)
    }

    /// Where the persisted index for `vault` lives.
    pub(crate) fn index_path(vault: &Path) -> PathBuf {
        vault.join(".mindvault").join(INDEX_FILE)
    }

    /// Load a persisted index. Any problem — missing file, bad
    /// JSON, version/dimension mismatch — yields an empty index
    /// that the next [`Self::sync`] rebuilds; a corrupt cache
    /// must never break opening a vault.
    pub(crate) fn load(path: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Self::new();
        };
        let Ok(stored) = serde_json::from_str::<StoredIndex>(&text) else {
            return Self::new();
        };
        if stored.version != FORMAT_VERSION || stored.dim != DIM {
            return Self::new();
        }
        let mut index = Self::new();
        for doc in stored.docs {
            // Defensive: a hand-edited file must not panic the
            // app or smuggle out-of-range buckets into vectors.
            if doc
                .buckets
                .iter()
                .any(|(bucket, _)| usize::from(*bucket) >= DIM)
                || index.by_key.contains_key(&doc.key)
            {
                continue;
            }
            index.by_key.insert(doc.key.clone(), index.docs.len());
            index.docs.push(doc);
        }
        index.rebuild_vectors();
        index
    }

    /// Persist atomically (temp file + rename, via `save.rs`),
    /// creating `.mindvault/` if needed.
    pub(crate) fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let stored = StoredIndex {
            version: FORMAT_VERSION,
            dim: DIM,
            docs: self.docs.clone(),
        };
        let text = serde_json::to_string(&stored)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
        crate::save::atomic_write(path, &text)
    }

    /// Bring the index in line with `inputs`, re-tokenising only
    /// notes whose content hash changed. Duplicate keys in
    /// `inputs`: the last one wins.
    #[allow(dead_code)] // owned-input convenience; app uses sync_hashed
    pub(crate) fn sync(&mut self, inputs: &[DocInput]) -> SyncStats {
        let docs: Vec<SyncDoc> = inputs
            .iter()
            .map(|input| SyncDoc {
                key: input.key.clone(),
                title: input.title.clone(),
                hash: content_hash(&input.title, &input.body),
                body: Some(input.body.clone()),
            })
            .collect();
        self.sync_hashed(&docs)
    }

    /// [`Self::sync`] for callers that pre-hash (see [`SyncDoc`]).
    /// A doc with `body: None` whose hash does not match the
    /// stored one is ignored rather than embedded from nothing —
    /// the caller promised a body exactly when the hash moved.
    pub(crate) fn sync_hashed(&mut self, inputs: &[SyncDoc]) -> SyncStats {
        let mut stats = SyncStats::default();
        let mut wanted: HashMap<&str, &SyncDoc> = HashMap::new();
        for input in inputs {
            wanted.insert(input.key.as_str(), input);
        }
        let before = self.docs.len();
        self.docs
            .retain(|doc| wanted.contains_key(doc.key.as_str()));
        stats.removed = before - self.docs.len();
        self.reindex_keys();

        let mut dirty = stats.removed > 0;
        for input in wanted.values() {
            match self.by_key.get(&input.key).copied() {
                Some(at) if self.docs[at].hash == input.hash => {
                    stats.unchanged += 1;
                    if self.docs[at].title != input.title {
                        self.docs[at].title.clone_from(&input.title);
                        dirty = true;
                    }
                }
                Some(at) => {
                    if let Some(body) = &input.body {
                        let doc = DocInput {
                            key: input.key.clone(),
                            title: input.title.clone(),
                            body: body.clone(),
                        };
                        self.docs[at] = embed_doc(&doc, input.hash);
                        stats.updated += 1;
                        dirty = true;
                    }
                }
                None => {
                    if let Some(body) = &input.body {
                        let doc = DocInput {
                            key: input.key.clone(),
                            title: input.title.clone(),
                            body: body.clone(),
                        };
                        self.by_key.insert(input.key.clone(), self.docs.len());
                        self.docs.push(embed_doc(&doc, input.hash));
                        stats.added += 1;
                        dirty = true;
                    }
                }
            }
        }
        if dirty {
            // Deterministic order: stable files, stable ties.
            self.docs.sort_by(|a, b| a.key.cmp(&b.key));
            self.reindex_keys();
            self.rebuild_vectors();
        }
        stats
    }

    fn reindex_keys(&mut self) {
        self.by_key = self
            .docs
            .iter()
            .enumerate()
            .map(|(at, doc)| (doc.key.clone(), at))
            .collect();
    }

    /// Recompute document frequencies and every dense vector from
    /// the stored sparse counts. O(total buckets); no note text
    /// is needed, which is what makes the persisted form enough.
    fn rebuild_vectors(&mut self) {
        self.df = vec![0; DIM];
        for doc in &self.docs {
            for (bucket, _) in &doc.buckets {
                self.df[usize::from(*bucket)] += 1;
            }
        }
        self.vectors = self
            .docs
            .iter()
            .map(|doc| dense_vector(&doc.buckets, &self.df, self.docs.len()))
            .collect();
    }

    /// The dense embedding for one indexed note, if present.
    #[allow(dead_code)] // semantic-search seam
    pub(crate) fn vector(&self, key: &str) -> Option<&[f32]> {
        let at = self.by_key.get(key).copied()?;
        self.vectors.get(at).map(Vec::as_slice)
    }

    /// The `limit` nearest neighbours of `key` with cosine
    /// similarity at least `min_score`, best first. Ties break by
    /// title so the pane does not reshuffle between frames.
    pub(crate) fn related(&self, key: &str, limit: usize, min_score: f32) -> Vec<Related> {
        let Some(at) = self.by_key.get(key).copied() else {
            return Vec::new();
        };
        let Some(query) = self.vectors.get(at) else {
            return Vec::new();
        };
        if query.iter().all(|value| *value == 0.0) {
            return Vec::new();
        }
        let source_terms: HashSet<&str> =
            self.docs[at].top_terms.iter().map(String::as_str).collect();
        let mut rows: Vec<Related> = self
            .docs
            .iter()
            .enumerate()
            .filter(|(other, _)| *other != at)
            .filter_map(|(other, doc)| {
                let score = dot(query, self.vectors.get(other)?);
                (score >= min_score && score > 0.0).then(|| Related {
                    key: doc.key.clone(),
                    title: doc.title.clone(),
                    score,
                    shared_terms: doc
                        .top_terms
                        .iter()
                        .filter(|term| source_terms.contains(term.as_str()))
                        .take(4)
                        .cloned()
                        .collect(),
                })
            })
            .collect();
        sort_rows(&mut rows);
        rows.truncate(limit);
        rows
    }

    /// Rank notes against a free-text query embedded with the
    /// same hashing + this corpus's IDF. This is the seam the
    /// semantic-search worker builds on; it is lexical TF-IDF,
    /// not synonym-aware, and callers must label it as such.
    #[allow(dead_code)] // semantic-search seam (see module docs)
    pub(crate) fn search(&self, query: &str, limit: usize, min_score: f32) -> Vec<Related> {
        if self.docs.is_empty() {
            return Vec::new();
        }
        let buckets = bucket_counts("", query);
        let vector = dense_vector(&buckets, &self.df, self.docs.len());
        if vector.iter().all(|value| *value == 0.0) {
            return Vec::new();
        }
        let query_terms: HashSet<String> = tokenize(query).into_iter().collect();
        let mut rows: Vec<Related> = self
            .docs
            .iter()
            .enumerate()
            .filter_map(|(at, doc)| {
                let score = dot(&vector, self.vectors.get(at)?);
                (score >= min_score && score > 0.0).then(|| Related {
                    key: doc.key.clone(),
                    title: doc.title.clone(),
                    score,
                    shared_terms: doc
                        .top_terms
                        .iter()
                        .filter(|term| query_terms.contains(*term))
                        .take(4)
                        .cloned()
                        .collect(),
                })
            })
            .collect();
        sort_rows(&mut rows);
        rows.truncate(limit);
        rows
    }
}

fn sort_rows(rows: &mut [Related]) {
    rows.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
            .then_with(|| a.key.cmp(&b.key))
    });
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// FNV-1a 64-bit, the same family the app's cache fingerprints
/// use. Not a security hash; it only has to notice edits.
fn fnv1a(bytes: &[u8], mut hash: u64) -> u64 {
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Hash a note the way the index identifies it (title + body).
pub(crate) fn input_hash(title: &str, body: &str) -> u64 {
    content_hash(title, body)
}

fn content_hash(title: &str, body: &str) -> u64 {
    let hash = fnv1a(title.as_bytes(), 0xcbf2_9ce4_8422_2325);
    fnv1a(body.as_bytes(), hash ^ 0xff)
}

fn embed_doc(input: &DocInput, hash: u64) -> StoredDoc {
    let body = truncate_bytes(&input.body, MAX_EMBED_BYTES);
    let buckets = bucket_counts(&input.title, body);
    // Top terms by raw count (title weighted), for explanations.
    let mut counts: BTreeMap<String, f32> = BTreeMap::new();
    for token in tokenize(&input.title) {
        *counts.entry(token).or_default() += 3.0;
    }
    for token in tokenize(body) {
        *counts.entry(token).or_default() += 1.0;
    }
    let mut terms: Vec<(String, f32)> = counts.into_iter().collect();
    terms.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
    });
    StoredDoc {
        key: input.key.clone(),
        title: input.title.clone(),
        hash,
        buckets,
        top_terms: terms
            .into_iter()
            .take(TOP_TERMS)
            .map(|(term, _)| term)
            .collect(),
    }
}

fn truncate_bytes(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Sparse signed bucket counts for a title + body. Markdown
/// syntax is mostly punctuation, which tokenisation drops;
/// fenced code is skipped so code identifiers do not drown the
/// prose signal (a note *about* code still matches on its prose
/// and title).
fn bucket_counts(title: &str, body: &str) -> Vec<(u16, f32)> {
    let mut buckets: BTreeMap<u16, f32> = BTreeMap::new();
    let mut add = |feature: &str, weight: f32| {
        let hash = fnv1a(feature.as_bytes(), 0xcbf2_9ce4_8422_2325);
        let bucket = (hash % DIM as u64) as u16;
        // Sign from a high bit: collisions cancel on average.
        let sign = if hash >> 63 == 0 { 1.0 } else { -1.0 };
        *buckets.entry(bucket).or_default() += sign * weight;
    };
    let add_tokens = |tokens: &[String], scale: f32, add: &mut dyn FnMut(&str, f32)| {
        for token in tokens {
            add(token, scale);
            // Character trigrams help morphological variants and
            // typos meet (`embedding`/`embeddings` share most).
            let chars: Vec<char> = token.chars().collect();
            if chars.len() >= 5 {
                for window in chars.windows(3) {
                    let trigram: String = window.iter().collect();
                    add(&format!("#{trigram}"), scale * 0.35);
                }
            }
        }
        for pair in tokens.windows(2) {
            add(&format!("{} {}", pair[0], pair[1]), scale * 0.6);
        }
    };
    add_tokens(&tokenize(title), 3.0, &mut add);
    add_tokens(&tokenize(&strip_code_fences(body)), 1.0, &mut add);
    buckets
        .into_iter()
        .filter(|(_, count)| *count != 0.0)
        .collect()
}

fn dense_vector(buckets: &[(u16, f32)], df: &[u32], doc_count: usize) -> Vec<f32> {
    let mut vector = vec![0.0f32; DIM];
    let n = doc_count.max(1) as f32;
    for (bucket, count) in buckets {
        let at = usize::from(*bucket);
        if at >= DIM {
            continue;
        }
        let tf = count.signum() * (1.0 + count.abs().ln());
        let idf = ((n + 1.0) / (df.get(at).copied().unwrap_or(0) as f32 + 1.0)).ln() + 1.0;
        vector[at] = tf * idf;
    }
    let norm = vector.iter().map(|value| value * value).sum::<f32>().sqrt();
    if norm > 0.0 {
        for value in &mut vector {
            *value /= norm;
        }
    }
    vector
}

/// Drop fenced code blocks (``` / ~~~) line-wise. Inline code
/// stays: it is usually a term the note is about.
fn strip_code_fences(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut fence: Option<&str> = None;
    for line in body.lines() {
        let trimmed = line.trim_start();
        match fence {
            Some(marker) => {
                if trimmed.starts_with(marker) {
                    fence = None;
                }
            }
            None => {
                if trimmed.starts_with("```") {
                    fence = Some("```");
                } else if trimmed.starts_with("~~~") {
                    fence = Some("~~~");
                } else {
                    out.push_str(line);
                    out.push('\n');
                }
            }
        }
    }
    out
}

/// Words worth embedding: alphanumeric runs of length ≥ 2,
/// lower-cased, stop-words removed, lightly stemmed. Wikilink
/// and markdown punctuation simply separates words.
pub(crate) fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let flush = |current: &mut String, tokens: &mut Vec<String>| {
        if current.chars().count() >= 2 && !is_stop_word(current) {
            tokens.push(stem(current));
        }
        current.clear();
    };
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            current.extend(ch.to_lowercase());
        } else {
            flush(&mut current, &mut tokens);
        }
    }
    flush(&mut current, &mut tokens);
    tokens
}

fn is_stop_word(word: &str) -> bool {
    matches!(
        word,
        "the"
            | "and"
            | "for"
            | "are"
            | "but"
            | "not"
            | "you"
            | "all"
            | "can"
            | "had"
            | "her"
            | "was"
            | "one"
            | "our"
            | "out"
            | "has"
            | "have"
            | "been"
            | "were"
            | "they"
            | "this"
            | "that"
            | "with"
            | "from"
            | "will"
            | "would"
            | "there"
            | "their"
            | "what"
            | "when"
            | "which"
            | "into"
            | "than"
            | "then"
            | "them"
            | "these"
            | "some"
            | "more"
            | "also"
            | "just"
            | "like"
            | "over"
            | "such"
            | "only"
            | "other"
            | "about"
            | "after"
            | "before"
            | "between"
            | "through"
            | "because"
            | "should"
            | "being"
            | "does"
            | "done"
            | "each"
            | "very"
            | "much"
            | "many"
            | "most"
            | "own"
            | "same"
            | "too"
            | "now"
            | "how"
            | "its"
            | "it"
            | "is"
            | "in"
            | "on"
            | "of"
            | "to"
            | "an"
            | "as"
            | "at"
            | "be"
            | "by"
            | "do"
            | "if"
            | "me"
            | "my"
            | "no"
            | "or"
            | "so"
            | "up"
            | "us"
            | "we"
            | "am"
            | "he"
            | "she"
    )
}

/// Very light suffix stemmer: enough for plurals and verb forms
/// to meet, conservative enough not to merge unrelated words.
/// Non-ASCII words pass through untouched.
fn stem(word: &str) -> String {
    if !word.is_ascii() || word.len() < 5 {
        return word.to_string();
    }
    let mut stem = word;
    for suffix in ["ingly", "edly", "ing", "edly", "ed", "ies", "es", "s"] {
        if let Some(stripped) = stem.strip_suffix(suffix)
            && stripped.len() >= 3
        {
            stem = if suffix == "ies" {
                // `studies` -> `study` would need allocation;
                // `studi` still meets `studying` -> `study`? No:
                // keep it simple and consistent within the index.
                stripped
            } else {
                stripped
            };
            break;
        }
    }
    // `running` -> `runn` -> `run`: collapse a doubled final
    // consonant left by suffix stripping.
    let bytes = stem.as_bytes();
    if stem.len() >= 4
        && bytes[stem.len() - 1] == bytes[stem.len() - 2]
        && !matches!(bytes[stem.len() - 1], b'a' | b'e' | b'i' | b'o' | b'u')
    {
        stem = &stem[..stem.len() - 1];
    }
    stem.to_string()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn doc(key: &str, title: &str, body: &str) -> DocInput {
        DocInput {
            key: key.to_string(),
            title: title.to_string(),
            body: body.to_string(),
        }
    }

    fn garden_vault() -> Vec<DocInput> {
        vec![
            doc(
                "tomatoes.md",
                "Growing tomatoes",
                "Tomatoes need full sun, deep watering and rich soil. \
                 Prune the suckers, stake the vines, and feed with compost. \
                 Blight spreads in wet weather, so water at the base.",
            ),
            doc(
                "peppers.md",
                "Pepper care",
                "Peppers love sun and warm soil like tomatoes. Water deeply, \
                 mulch the soil with compost, and stake tall plants. \
                 Wet leaves invite blight and mildew.",
            ),
            doc(
                "rust.md",
                "Rust borrow checker",
                "The borrow checker enforces ownership and lifetimes at \
                 compile time. References must not outlive the data they \
                 point to, and mutable borrows are exclusive.",
            ),
            doc(
                "cargo.md",
                "Cargo workspaces",
                "Cargo builds Rust crates; a workspace shares one lockfile \
                 and target directory. Lifetimes and ownership still apply \
                 to every crate in the workspace.",
            ),
        ]
    }

    #[test]
    fn related_notes_rank_shared_vocabulary_first() {
        let mut index = EmbeddingIndex::new();
        index.sync(&garden_vault());
        let rows = index.related("tomatoes.md", 10, 0.01);
        assert_eq!(rows.first().map(|row| row.key.as_str()), Some("peppers.md"));
        assert!(rows[0].score > 0.1, "score {}", rows[0].score);
        assert!(
            rows[0]
                .shared_terms
                .iter()
                .any(|term| term == "soil" || term == "tomato"),
            "shared terms explain the row: {:?}",
            rows[0].shared_terms
        );
        let rust = index.related("rust.md", 10, 0.01);
        assert_eq!(rust.first().map(|row| row.key.as_str()), Some("cargo.md"));
    }

    #[test]
    fn vectors_are_unit_length_and_self_similar() {
        let mut index = EmbeddingIndex::new();
        index.sync(&garden_vault());
        let vector = index.vector("tomatoes.md").unwrap();
        assert_eq!(vector.len(), DIM);
        let norm = vector.iter().map(|v| v * v).sum::<f32>().sqrt();
        assert!((norm - 1.0).abs() < 1e-5, "norm {norm}");
        assert!((dot(vector, vector) - 1.0).abs() < 1e-5);
        assert!(index.vector("missing.md").is_none());
        assert!(index.related("missing.md", 5, 0.0).is_empty());
    }

    #[test]
    fn sync_is_incremental() {
        let mut index = EmbeddingIndex::new();
        let first = index.sync(&garden_vault());
        assert_eq!(
            first,
            SyncStats {
                added: 4,
                updated: 0,
                removed: 0,
                unchanged: 0
            }
        );
        let again = index.sync(&garden_vault());
        assert_eq!(
            again,
            SyncStats {
                added: 0,
                updated: 0,
                removed: 0,
                unchanged: 4
            }
        );
        let mut changed = garden_vault();
        changed[0]
            .body
            .push_str(" Basil grows well beside tomatoes.");
        changed.pop(); // cargo.md deleted
        changed.push(doc(
            "herbs.md",
            "Herbs",
            "Basil, thyme and rosemary in sunny soil.",
        ));
        let third = index.sync(&changed);
        assert_eq!(
            third,
            SyncStats {
                added: 1,
                updated: 1,
                removed: 1,
                unchanged: 2
            }
        );
        assert_eq!(index.len(), 4);
        assert!(index.vector("cargo.md").is_none());
    }

    #[test]
    fn persistence_round_trips_and_survives_corruption() {
        let dir = std::env::temp_dir().join(format!("mv-local-ai-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(INDEX_FILE);
        let mut index = EmbeddingIndex::new();
        index.sync(&garden_vault());
        index.save(&path).unwrap();
        // The persisted form holds hashes/buckets/terms, not prose.
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            !text.contains("Prune the suckers"),
            "note text leaked: {text}"
        );

        let mut loaded = EmbeddingIndex::load(&path);
        assert_eq!(loaded.len(), 4);
        // Loaded + same inputs = fully incremental, no re-embed.
        let stats = loaded.sync(&garden_vault());
        assert_eq!(stats.unchanged, 4);
        assert_eq!(
            loaded.related("tomatoes.md", 1, 0.01)[0].key,
            index.related("tomatoes.md", 1, 0.01)[0].key
        );

        std::fs::write(&path, "{not json").unwrap();
        assert!(EmbeddingIndex::load(&path).is_empty());
        std::fs::write(&path, "{\"version\":99,\"dim\":384,\"docs\":[]}").unwrap();
        assert!(EmbeddingIndex::load(&path).is_empty());
        assert!(EmbeddingIndex::load(&dir.join("absent.json")).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_ranks_by_query_vocabulary() {
        let mut index = EmbeddingIndex::new();
        index.sync(&garden_vault());
        let rows = index.search("watering soil compost for vegetables", 4, 0.01);
        assert!(
            matches!(
                rows.first().map(|row| row.key.as_str()),
                Some("tomatoes.md" | "peppers.md")
            ),
            "rows: {rows:?}"
        );
        assert!(index.search("the and of", 4, 0.0).is_empty());
        assert!(EmbeddingIndex::new().search("tomatoes", 4, 0.0).is_empty());
    }

    #[test]
    fn tokenize_stems_and_drops_stop_words() {
        let tokens = tokenize("The NOTES were noted while noting embeddings!");
        assert!(tokens.iter().all(|token| token != "the" && token != "were"));
        assert_eq!(
            tokens
                .iter()
                .filter(|token| token.as_str() == "not")
                .count(),
            3,
            "tokens: {tokens:?}"
        );
        assert!(tokenize("a I x").is_empty());
        assert_eq!(tokenize("café Über"), vec!["café", "über"]);
    }

    #[test]
    fn code_fences_do_not_drown_prose() {
        let mut index = EmbeddingIndex::new();
        index.sync(&[
            doc(
                "a.md",
                "Alpha",
                "Gardening soil compost watering.\n```\nfn borrow() {}\n```\n",
            ),
            doc("b.md", "Beta", "Soil compost and watering the garden beds."),
            doc(
                "c.md",
                "Gamma",
                "Ownership lifetimes borrow checker references.",
            ),
        ]);
        let rows = index.related("a.md", 2, 0.01);
        assert_eq!(rows.first().map(|row| row.key.as_str()), Some("b.md"));
    }

    #[test]
    fn empty_and_tiny_notes_are_safe() {
        let mut index = EmbeddingIndex::new();
        index.sync(&[doc("empty.md", "", ""), doc("tiny.md", "Hi", "ok")]);
        assert!(index.related("empty.md", 5, 0.0).is_empty());
        assert_eq!(index.len(), 2);
        let stats = index.sync(&[]);
        assert_eq!(stats.removed, 2);
        assert!(index.is_empty());
    }
}
