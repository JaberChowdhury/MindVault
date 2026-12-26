//! Related notes + suggested wikilinks: pure TF-IDF, never auto-edit.
//!
//! Two halves, both on-device and explainable:
//!
//! * **Related**: notes tokenised (Unicode words, lower-cased, a
//!   small English stop-word list dropped), TF-IDF weighted
//!   (sublinear TF, smoothed IDF, title terms ×3), ranked by cosine
//!   similarity. Shared vocabulary, not meaning — synonyms that
//!   share no words do not meet, and the UI says so.
//! * **Suggested wikilinks**: plain-text mentions of another note's
//!   title or alias that are not already linked. A suggestion is
//!   only ever *offered*; accepting inserts `[[Title]]` (or
//!   `[[Title|mention]]` when the mention differs), rejecting is
//!   persisted by the app so it is not offered again. Nothing here
//!   edits a note on its own — [`apply_suggestion`] returns new
//!   text for the caller to write after an explicit accept.

use std::collections::{BTreeSet, HashMap, HashSet};

/// One note: stable key (vault-relative path in the app), title,
/// aliases, body.
#[derive(Clone, Debug)]
pub struct Doc {
    pub key: String,
    pub title: String,
    pub aliases: Vec<String>,
    pub body: String,
}

const STOPWORDS: &[&str] = &[
    "the", "a", "an", "and", "or", "but", "if", "then", "else", "of", "at", "by", "for", "with",
    "about", "into", "through", "after", "over", "between", "out", "against", "during", "without",
    "before", "under", "around", "among", "is", "are", "was", "were", "be", "been", "being",
    "have", "has", "had", "do", "does", "did", "will", "would", "shall", "should", "can", "could",
    "may", "might", "must", "i", "you", "he", "she", "it", "we", "they", "me", "him", "her", "us",
    "them", "my", "your", "his", "its", "our", "their", "this", "that", "these", "those", "am",
    "as", "to", "in", "on", "not", "no", "so", "too", "very", "just",
];

/// Lower-cased alphanumeric words, stop-words and 1-char tokens out.
pub fn tokenize(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| word.chars().count() > 1)
        .map(|word| word.to_lowercase())
        .filter(|word| !STOPWORDS.contains(&word.as_str()))
        .collect()
}

/// TF-IDF index over a note set. Build is O(total tokens); related
/// queries are O(notes × shared terms) via sparse vectors.
pub struct TfIdfIndex {
    keys: Vec<String>,
    titles: Vec<String>,
    /// Sparse normalised TF-IDF vector per doc.
    vectors: Vec<HashMap<String, f32>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Related {
    pub key: String,
    pub title: String,
    /// Cosine similarity in (0, 1].
    pub score: f32,
    /// Highest-weight terms both notes share — the honest "why".
    pub shared_terms: Vec<String>,
}

impl TfIdfIndex {
    pub fn build(docs: &[Doc]) -> Self {
        let mut counts: Vec<HashMap<String, f32>> = Vec::with_capacity(docs.len());
        let mut df: HashMap<String, usize> = HashMap::new();
        for doc in docs {
            let mut count: HashMap<String, f32> = HashMap::new();
            for term in tokenize(&doc.title) {
                *count.entry(term).or_default() += 3.0;
            }
            for term in tokenize(&doc.body) {
                *count.entry(term).or_default() += 1.0;
            }
            for term in count.keys() {
                *df.entry(term.clone()).or_default() += 1;
            }
            counts.push(count);
        }
        let n = docs.len() as f32;
        let vectors = counts
            .into_iter()
            .map(|count| {
                let mut vector: HashMap<String, f32> = count
                    .into_iter()
                    .map(|(term, tf)| {
                        let idf =
                            ((n + 1.0) / (*df.get(&term).unwrap_or(&0) as f32 + 1.0)).ln() + 1.0;
                        (term, (1.0 + tf.ln()) * idf)
                    })
                    .collect();
                let norm = vector.values().map(|w| w * w).sum::<f32>().sqrt();
                if norm > 0.0 {
                    for weight in vector.values_mut() {
                        *weight /= norm;
                    }
                }
                vector
            })
            .collect();
        Self {
            keys: docs.iter().map(|doc| doc.key.clone()).collect(),
            titles: docs.iter().map(|doc| doc.title.clone()).collect(),
            vectors,
        }
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// Top-`n` notes related to `key`, score descending, above
    /// `min_score`. The note itself never appears.
    pub fn related(&self, key: &str, n: usize, min_score: f32) -> Vec<Related> {
        let Some(at) = self.keys.iter().position(|kept| kept == key) else {
            return Vec::new();
        };
        let mine = &self.vectors[at];
        let mut rows: Vec<Related> = Vec::new();
        for (index, vector) in self.vectors.iter().enumerate() {
            if index == at {
                continue;
            }
            // Dot over the smaller side.
            let (small, big) = if mine.len() <= vector.len() {
                (mine, vector)
            } else {
                (vector, mine)
            };
            let mut score = 0.0f32;
            let mut shared: Vec<(f32, String)> = Vec::new();
            for (term, weight) in small {
                if let Some(other) = big.get(term) {
                    let product = weight * other;
                    score += product;
                    shared.push((product, term.clone()));
                }
            }
            if score > min_score {
                shared.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
                rows.push(Related {
                    key: self.keys[index].clone(),
                    title: self.titles[index].clone(),
                    score,
                    shared_terms: shared.into_iter().take(5).map(|(_, term)| term).collect(),
                });
            }
        }
        rows.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.title.cmp(&b.title))
        });
        rows.truncate(n);
        rows
    }
}

/// One offered wikilink: `mention` at byte range `start..end` in the
/// source body names the note `target_key`/`target_title`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Suggestion {
    pub source_key: String,
    pub target_key: String,
    pub target_title: String,
    pub mention: String,
    pub start: usize,
    pub end: usize,
}

impl Suggestion {
    /// Stable identity for the persisted reject list: same source,
    /// same target, same mention text (position may move).
    pub fn reject_key(&self) -> String {
        format!(
            "{}\u{1f}{}\u{1f}{}",
            self.source_key,
            self.target_key,
            self.mention.to_lowercase()
        )
    }
}

/// Persisted accept/reject memory. Rejects survive restarts (the
/// app stores this JSON in `.mindvault/link-suggestions.json`);
/// accepts need no record — the link itself is the record, and an
/// already-linked mention is never re-suggested.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Decisions {
    #[serde(default)]
    pub rejected: BTreeSet<String>,
}

impl Decisions {
    pub fn from_json(raw: &str) -> Self {
        serde_json::from_str(raw).unwrap_or_default()
    }
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".to_string())
    }
    pub fn reject(&mut self, suggestion: &Suggestion) {
        self.rejected.insert(suggestion.reject_key());
    }
    pub fn is_rejected(&self, suggestion: &Suggestion) -> bool {
        self.rejected.contains(&suggestion.reject_key())
    }
}

/// Byte ranges already spoken for: wikilinks `[[…]]`, markdown link
/// text/targets `[…](…)`, inline code and fenced blocks, URLs.
/// Mentions inside them are never suggested.
fn occupied_ranges(body: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let bytes = body.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if body[i..].starts_with("```") {
            let end = body[i + 3..]
                .find("```")
                .map(|at| i + 3 + at + 3)
                .unwrap_or(body.len());
            ranges.push((i, end));
            i = end;
        } else if body[i..].starts_with("[[") {
            let end = body[i + 2..]
                .find("]]")
                .map(|at| i + 2 + at + 2)
                .unwrap_or(body.len());
            ranges.push((i, end));
            i = end;
        } else if bytes[i] == b'`' {
            let end = body[i + 1..]
                .find('`')
                .map(|at| i + 1 + at + 1)
                .unwrap_or(body.len());
            ranges.push((i, end));
            i = end;
        } else if body[i..].starts_with("http://") || body[i..].starts_with("https://") {
            let end = body[i..]
                .find(char::is_whitespace)
                .map(|at| i + at)
                .unwrap_or(body.len());
            ranges.push((i, end));
            i = end;
        } else if bytes[i] == b'[' {
            // Markdown link/image: [text](target) — both halves.
            if let Some(close) = body[i..].find("](") {
                let end = body[i + close..]
                    .find(')')
                    .map(|at| i + close + at + 1)
                    .unwrap_or(body.len());
                ranges.push((i, end));
                i = end;
            } else {
                i += 1;
            }
        } else {
            i += body[i..].chars().next().map_or(1, char::len_utf8);
        }
    }
    ranges
}

fn word_boundary(body: &str, start: usize, end: usize) -> bool {
    let before_ok = body[..start]
        .chars()
        .next_back()
        .is_none_or(|c| !c.is_alphanumeric());
    let after_ok = body[end..]
        .chars()
        .next()
        .is_none_or(|c| !c.is_alphanumeric());
    before_ok && after_ok
}

/// Suggestions for mentions inside `source` of any other doc's
/// title/alias. Longest names win overlaps; one suggestion per
/// (target, mention) — the first occurrence; rejected ones and
/// self-mentions are excluded; a target the source already links
/// anywhere is excluded entirely. Capped, in body order.
pub fn suggestions(
    source: &Doc,
    docs: &[Doc],
    decisions: &Decisions,
    cap: usize,
) -> Vec<Suggestion> {
    // Targets already linked from the source: [[Title…]] / [[alias…]].
    let lower_body = source.body.to_lowercase();
    let mut names: Vec<(String, &Doc)> = Vec::new();
    for doc in docs {
        if doc.key == source.key {
            continue;
        }
        let mut candidates = vec![doc.title.clone()];
        candidates.extend(doc.aliases.iter().cloned());
        let already_linked = candidates.iter().any(|name| {
            let needle = format!("[[{}", name.to_lowercase());
            lower_body.contains(&needle)
        });
        if already_linked {
            continue;
        }
        for name in candidates {
            // One/two-letter titles match everywhere; skip them.
            if name.trim().chars().count() >= 3 {
                names.push((name, doc));
            }
        }
    }
    // Longest first so "Project Alpha" beats "Project" on overlap.
    names.sort_by_key(|name| std::cmp::Reverse(name.0.len()));
    let occupied = occupied_ranges(&source.body);
    let in_occupied =
        |start: usize, end: usize| occupied.iter().any(|&(from, to)| start < to && end > from);
    let mut found: Vec<Suggestion> = Vec::new();
    let mut claimed: Vec<(usize, usize)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for (name, doc) in &names {
        let needle = name.to_lowercase();
        let mut from = 0usize;
        while let Some(offset) = lower_body[from..].find(&needle) {
            let start = from + offset;
            let end = start + needle.len();
            from = end;
            if end > source.body.len()
                || !source.body.is_char_boundary(start)
                || !source.body.is_char_boundary(end)
                || !word_boundary(&source.body, start, end)
                || in_occupied(start, end)
                || claimed.iter().any(|&(a, b)| start < b && end > a)
            {
                continue;
            }
            let suggestion = Suggestion {
                source_key: source.key.clone(),
                target_key: doc.key.clone(),
                target_title: doc.title.clone(),
                mention: source.body[start..end].to_string(),
                start,
                end,
            };
            if decisions.is_rejected(&suggestion) || !seen.insert(suggestion.reject_key()) {
                continue;
            }
            claimed.push((start, end));
            found.push(suggestion);
            break; // first occurrence per name is the offer
        }
    }
    found.sort_by_key(|suggestion| suggestion.start);
    found.truncate(cap);
    found
}

/// The body after accepting: the mention becomes a wikilink,
/// keeping the mention as display text when it differs from the
/// target title. Returns `None` if the body moved under the
/// suggestion (stale range) — the caller must not guess.
pub fn apply_suggestion(body: &str, suggestion: &Suggestion) -> Option<String> {
    if body.get(suggestion.start..suggestion.end) != Some(suggestion.mention.as_str()) {
        return None;
    }
    let link = if suggestion.mention == suggestion.target_title {
        format!("[[{}]]", suggestion.target_title)
    } else {
        format!("[[{}|{}]]", suggestion.target_title, suggestion.mention)
    };
    let mut out = String::with_capacity(body.len() + link.len());
    out.push_str(&body[..suggestion.start]);
    out.push_str(&link);
    out.push_str(&body[suggestion.end..]);
    Some(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn doc(key: &str, title: &str, body: &str) -> Doc {
        Doc {
            key: key.into(),
            title: title.into(),
            aliases: Vec::new(),
            body: body.into(),
        }
    }

    #[test]
    fn tfidf_ranks_shared_vocabulary_first() {
        let docs = vec![
            doc(
                "a.md",
                "Rust borrow checker",
                "ownership lifetimes borrowing references rust compiler",
            ),
            doc(
                "b.md",
                "Rust lifetimes",
                "lifetimes borrowing ownership rust references",
            ),
            doc(
                "c.md",
                "Garden",
                "tomatoes soil watering sunlight garden beds",
            ),
            doc("d.md", "Cooking", "pasta tomato sauce basil cooking dinner"),
        ];
        let index = TfIdfIndex::build(&docs);
        let related = index.related("a.md", 3, 0.01);
        assert_eq!(related[0].key, "b.md", "{related:?}");
        assert!(related[0].score > 0.3);
        assert!(
            related[0]
                .shared_terms
                .iter()
                .any(|t| t == "rust" || t == "lifetimes")
        );
        assert!(related.iter().all(|row| row.key != "a.md"));
        assert!(index.related("missing.md", 3, 0.0).is_empty());
        assert_eq!(
            tokenize("The Quick, brown-fox!"),
            vec!["quick", "brown", "fox"]
        );
    }

    #[test]
    fn suggestions_find_unlinked_mentions_only() {
        let mut alpha = doc("alpha.md", "Project Alpha", "");
        alpha.aliases = vec!["Alpha launch".into()];
        let docs = vec![
            doc(
                "main.md",
                "Main",
                "We discussed Project Alpha and the alpha launch. \
                 Already [[Beta]] linked, plus `Project Alpha` in code, \
                 and Project Alphabet is a different word. Beta again.",
            ),
            alpha,
            doc("beta.md", "Beta", ""),
            doc("gamma.md", "Gamma", "Gamma mentions itself"),
        ];
        let found = suggestions(&docs[0], &docs, &Decisions::default(), 10);
        let mentions: Vec<&str> = found.iter().map(|s| s.mention.as_str()).collect();
        assert_eq!(mentions, vec!["Project Alpha", "alpha launch"], "{found:?}");
        // Accept inserts a link, alias mention keeps display text.
        let applied = apply_suggestion(&docs[0].body, &found[1]).unwrap();
        assert!(
            applied.contains("[[Project Alpha|alpha launch]]"),
            "{applied}"
        );
        let applied = apply_suggestion(&docs[0].body, &found[0]).unwrap();
        assert!(applied.contains("[[Project Alpha]]"));
        // Stale range refuses.
        assert!(apply_suggestion("changed body", &found[0]).is_none());
        // Reject persists and suppresses.
        let mut decisions = Decisions::default();
        decisions.reject(&found[0]);
        let decisions = Decisions::from_json(&decisions.to_json());
        let found = suggestions(&docs[0], &docs, &decisions, 10);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].mention, "alpha launch");
    }
}
