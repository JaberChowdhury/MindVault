//! Local semantic search + auto-tagging suggestions (Wave 13).
//!
//! ## Coordinate interface (for the local-AI / embeddings worker)
//!
//! No dense-embedding module existed on the Wave 13 base, so this is a
//! self-contained sparse-vector implementation: every note becomes an
//! L2-normalised TF-IDF vector (sublinear term frequency, smoothed IDF,
//! title terms weighted ×3, tag terms ×2, light suffix stemming, a small
//! synonym expansion on queries), and ranking is cosine similarity over
//! those vectors. It runs fully offline, builds in memory from the vault
//! index, and stores nothing in the vault.
//!
//! The public surface is deliberately small so a dense-embedding backend
//! can replace the internals without touching callers (merge coordinator:
//! keep these signatures, swap the vector construction):
//!
//! * [`SemanticIndex::build`] — docs in, index out.
//! * [`SemanticIndex::search`] — free-text query → ranked [`SemanticHit`]s.
//! * [`SemanticIndex::related`] — note path → nearest neighbours.
//! * [`SemanticIndex::suggest_tags`] — note path → [`TagSuggestion`]s.
//!   Suggestions only: this module never writes to a note. Accepting one
//!   is an explicit UI action (see `app/ai_pane.rs`).
//!
//! Scores are cosine similarities in `0.0..=1.0` (related/tag scores are
//! similarity-weighted votes, also clamped to that range for display).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// One note handed to [`SemanticIndex::build`], borrowed from wherever
/// the caller keeps it (the vault index, in-memory buffers).
pub(crate) struct SemanticDoc<'a> {
    pub(crate) path: &'a Path,
    /// Vault-relative path with `/` separators (`Projects/Plan.md`).
    pub(crate) rel_path: &'a str,
    pub(crate) title: &'a str,
    pub(crate) body: BodyRef<'a>,
    /// Tags without `#`, nested tags keep their `/`.
    pub(crate) tags: &'a [String],
}

/// A note body handed to the index: shared with the vault index
/// when it comes from there (no copy retained), borrowed from a
/// live buffer otherwise (copied once, open notes only). Wave 16:
/// the index previously cloned every body in the vault.
#[derive(Clone, Copy)]
pub(crate) enum BodyRef<'a> {
    Shared(&'a Arc<str>),
    Borrowed(&'a str),
}

impl BodyRef<'_> {
    fn as_str(&self) -> &str {
        match self {
            BodyRef::Shared(body) => body,
            BodyRef::Borrowed(body) => body,
        }
    }

    fn to_arc(&self) -> Arc<str> {
        match self {
            BodyRef::Shared(body) => (*body).clone(),
            BodyRef::Borrowed(body) => Arc::from(*body),
        }
    }
}

impl<'a> From<&'a str> for BodyRef<'a> {
    fn from(body: &'a str) -> Self {
        BodyRef::Borrowed(body)
    }
}

/// One ranked result of [`SemanticIndex::search`] / [`SemanticIndex::related`].
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SemanticHit {
    pub(crate) path: PathBuf,
    pub(crate) rel_path: String,
    pub(crate) title: String,
    /// Cosine similarity, `0.0..=1.0`.
    pub(crate) score: f32,
    /// Best-matching body line, trimmed for display (may be empty).
    pub(crate) snippet: String,
    /// Query terms (stemmed) that matched this note, strongest first.
    pub(crate) matched_terms: Vec<String>,
}

/// One auto-tagging suggestion. Never auto-applied.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TagSuggestion {
    /// Tag without `#`.
    pub(crate) tag: String,
    /// Similarity-weighted vote, `0.0..=1.0`.
    pub(crate) score: f32,
    /// How many similar notes already carry the tag.
    pub(crate) supporting_notes: usize,
}

struct IndexedDoc {
    path: PathBuf,
    rel_path: String,
    title: String,
    /// Shared with the vault index where possible (see [`BodyRef`]).
    body: Arc<str>,
    tags: Vec<String>,
    /// Sparse L2-normalised TF-IDF vector: (term id, weight),
    /// sorted by term id. Interned (Wave 16): a
    /// `HashMap<String, f32>` per document re-allocated every stem
    /// once per document containing it.
    vector: Vec<(u32, f32)>,
}

/// The in-memory semantic index over one vault snapshot.
#[derive(Default)]
pub(crate) struct SemanticIndex {
    docs: Vec<IndexedDoc>,
    /// Interned stems: term id → stem; `term_ids` shares the
    /// allocation, `idf` is parallel to `vocab`.
    vocab: Vec<Arc<str>>,
    term_ids: HashMap<Arc<str>, u32>,
    idf: Vec<f32>,
}

const TITLE_WEIGHT: f32 = 3.0;
const TAG_WEIGHT: f32 = 2.0;
/// Below this cosine a hit is noise, not a result.
const MIN_SCORE: f32 = 0.03;

impl SemanticIndex {
    pub(crate) fn build(docs: &[SemanticDoc<'_>]) -> Self {
        // Term counts per doc (field-weighted), then document frequency.
        let mut counts: Vec<HashMap<String, f32>> = Vec::with_capacity(docs.len());
        let mut df: HashMap<String, usize> = HashMap::new();
        for doc in docs {
            let mut count: HashMap<String, f32> = HashMap::new();
            for token in tokenize(doc.body.as_str()) {
                *count.entry(token).or_insert(0.0) += 1.0;
            }
            for token in tokenize(doc.title) {
                *count.entry(token).or_insert(0.0) += TITLE_WEIGHT;
            }
            for tag in doc.tags {
                for token in tokenize(&tag.replace('/', " ")) {
                    *count.entry(token).or_insert(0.0) += TAG_WEIGHT;
                }
            }
            for term in count.keys() {
                *df.entry(term.clone()).or_insert(0) += 1;
            }
            counts.push(count);
        }
        let total = docs.len() as f32;
        // Deterministic term ids (sorted stems), so vectors are
        // reproducible across builds.
        let mut stems: Vec<(String, usize)> = df.into_iter().collect();
        stems.sort_by(|a, b| a.0.cmp(&b.0));
        let mut vocab: Vec<Arc<str>> = Vec::with_capacity(stems.len());
        let mut term_ids: HashMap<Arc<str>, u32> = HashMap::with_capacity(stems.len());
        let mut idf: Vec<f32> = Vec::with_capacity(stems.len());
        for (stem, freq) in stems {
            let term: Arc<str> = Arc::from(stem.as_str());
            term_ids.insert(term.clone(), vocab.len() as u32);
            vocab.push(term);
            idf.push(((total + 1.0) / (freq as f32 + 1.0)).ln() + 1.0);
        }
        let docs = docs
            .iter()
            .zip(counts)
            .map(|(doc, count)| IndexedDoc {
                path: doc.path.to_path_buf(),
                rel_path: doc.rel_path.to_string(),
                title: doc.title.to_string(),
                body: doc.body.to_arc(),
                tags: doc.tags.to_vec(),
                vector: vectorize(&count, &term_ids, &idf),
            })
            .collect();
        Self {
            docs,
            vocab,
            term_ids,
            idf,
        }
    }

    pub(crate) fn doc_count(&self) -> usize {
        self.docs.len()
    }

    /// Part of the documented swap-in API; the panel reads
    /// `doc_count` today.
    #[allow(dead_code)]
    pub(crate) fn is_empty(&self) -> bool {
        self.docs.is_empty()
    }

    /// Rank notes against a free-text query ("how do I keep plants alive
    /// while travelling"), best first, at most `limit`.
    pub(crate) fn search(&self, query: &str, limit: usize) -> Vec<SemanticHit> {
        let mut count: HashMap<String, f32> = HashMap::new();
        for token in tokenize(query) {
            *count.entry(token.clone()).or_insert(0.0) += 1.0;
            // Synonyms at half weight: "car" should find the note about
            // the automobile without outranking literal matches.
            for synonym in synonyms(&token) {
                *count.entry((*synonym).to_string()).or_insert(0.0) += 0.5;
            }
        }
        if count.is_empty() {
            return Vec::new();
        }
        let query_vector = vectorize_query(&count, &self.term_ids, &self.idf);
        self.rank(&query_vector, None, limit)
    }

    /// Nearest neighbours of one note (the note itself excluded).
    pub(crate) fn related(&self, path: &Path, limit: usize) -> Vec<SemanticHit> {
        let Some(doc) = self.docs.iter().find(|doc| doc.path == path) else {
            return Vec::new();
        };
        self.rank(&doc.vector, Some(path), limit)
    }

    /// Tag suggestions for one note: tags carried by its nearest
    /// neighbours, voted by similarity, minus tags it already has.
    /// Pure suggestion — applying one is the caller's explicit action.
    pub(crate) fn suggest_tags(&self, path: &Path, limit: usize) -> Vec<TagSuggestion> {
        let Some(doc) = self.docs.iter().find(|doc| doc.path == path) else {
            return Vec::new();
        };
        let existing: HashSet<String> = doc.tags.iter().map(|tag| tag.to_lowercase()).collect();
        // Lowercased tag → (display tag, weighted vote, supporting notes).
        let mut votes: HashMap<String, (String, f32, usize)> = HashMap::new();
        for neighbour in self.rank(&doc.vector, Some(path), 12) {
            let Some(other) = self.docs.iter().find(|d| d.path == neighbour.path) else {
                continue;
            };
            let mut seen: HashSet<String> = HashSet::new();
            for tag in &other.tags {
                let key = tag.to_lowercase();
                if existing.contains(&key) || !seen.insert(key.clone()) {
                    continue;
                }
                let entry = votes.entry(key).or_insert_with(|| (tag.clone(), 0.0, 0));
                entry.1 += neighbour.score;
                entry.2 += 1;
            }
        }
        let mut suggestions: Vec<TagSuggestion> = votes
            .into_values()
            .map(|(tag, vote, supporting_notes)| TagSuggestion {
                tag,
                // One perfect neighbour ≈ 1.0; extra support saturates.
                score: (vote / (1.0 + vote * 0.35)).clamp(0.0, 1.0),
                supporting_notes,
            })
            .collect();
        suggestions.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.tag.cmp(&b.tag)));
        suggestions.truncate(limit);
        suggestions
    }

    fn rank(&self, query: &[(u32, f32)], exclude: Option<&Path>, limit: usize) -> Vec<SemanticHit> {
        if query.is_empty() || limit == 0 {
            return Vec::new();
        }
        let mut hits: Vec<SemanticHit> = self
            .docs
            .iter()
            .filter(|doc| Some(doc.path.as_path()) != exclude)
            .filter_map(|doc| {
                let mut matched: Vec<(u32, f32)> = Vec::new();
                let mut score = 0.0f32;
                // Query vectors are small; binary-search each term
                // in the document's sorted vector.
                for &(term, weight) in query {
                    if let Ok(at) = doc.vector.binary_search_by_key(&term, |(id, _)| *id) {
                        let contribution = weight * doc.vector[at].1;
                        score += contribution;
                        matched.push((term, contribution));
                    }
                }
                if score < MIN_SCORE {
                    return None;
                }
                matched.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                let matched_terms: Vec<String> = matched
                    .into_iter()
                    .take(6)
                    .map(|(id, _)| self.vocab[id as usize].to_string())
                    .collect();
                Some(SemanticHit {
                    path: doc.path.clone(),
                    rel_path: doc.rel_path.clone(),
                    title: doc.title.clone(),
                    score: score.clamp(0.0, 1.0),
                    snippet: snippet(&doc.body, &matched_terms),
                    matched_terms,
                })
            })
            .collect();
        hits.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.rel_path.cmp(&b.rel_path))
        });
        hits.truncate(limit);
        hits
    }

    /// Approximate bytes retained (shared bodies counted once per
    /// document reference at pointer size, not per copy — there is
    /// no copy): the Wave 16 memory audit yardstick.
    #[allow(dead_code)] // memory accounting for dev overlay/tests
    pub(crate) fn retained_bytes(&self) -> usize {
        let docs: usize = self
            .docs
            .iter()
            .map(|doc| {
                doc.path.as_os_str().len()
                    + doc.rel_path.capacity()
                    + doc.title.capacity()
                    + doc.tags.iter().map(|t| t.capacity() + 24).sum::<usize>()
                    + doc.vector.capacity() * size_of::<(u32, f32)>()
                    + 96
            })
            .sum();
        let vocab: usize = self.vocab.capacity() * size_of::<Arc<str>>()
            + self.vocab.iter().map(|t| t.len() + 16).sum::<usize>()
            + self.term_ids.capacity() * 32
            + self.idf.capacity() * size_of::<f32>();
        docs + vocab
    }
}

/// Sublinear TF × IDF, L2-normalised, as interned (term id,
/// weight) pairs sorted by id. Every counted term is in the
/// vocabulary by construction (document path).
fn vectorize(
    count: &HashMap<String, f32>,
    term_ids: &HashMap<Arc<str>, u32>,
    idf: &[f32],
) -> Vec<(u32, f32)> {
    let mut vector: Vec<(u32, f32)> = count
        .iter()
        .filter_map(|(term, freq)| {
            let id = *term_ids.get(term.as_str())?;
            let tf = 1.0 + freq.max(1.0).ln();
            Some((id, tf * idf[id as usize]))
        })
        .collect();
    vector.sort_by_key(|(id, _)| *id);
    vector.shrink_to_fit();
    normalise(&mut vector);
    vector
}

/// Query form: terms unseen in the corpus get a neutral IDF so a
/// query-only term still normalises sensibly (it simply matches
/// nothing) — they count toward the norm, then drop out.
fn vectorize_query(
    count: &HashMap<String, f32>,
    term_ids: &HashMap<Arc<str>, u32>,
    idf: &[f32],
) -> Vec<(u32, f32)> {
    let mut vector: Vec<(u32, f32)> = Vec::new();
    let mut norm_sq = 0.0f32;
    for (term, freq) in count {
        let tf = 1.0 + freq.max(1.0).ln();
        match term_ids.get(term.as_str()) {
            Some(id) => {
                let weight = tf * idf[*id as usize];
                norm_sq += weight * weight;
                vector.push((*id, weight));
            }
            None => norm_sq += tf * tf,
        }
    }
    vector.sort_by_key(|(id, _)| *id);
    let norm = norm_sq.sqrt();
    if norm > 0.0 {
        for weight in vector.iter_mut().map(|(_, w)| w) {
            *weight /= norm;
        }
    }
    vector
}

fn normalise(vector: &mut [(u32, f32)]) {
    let norm = vector.iter().map(|(_, w)| w * w).sum::<f32>().sqrt();
    if norm > 0.0 {
        for weight in vector.iter_mut().map(|(_, w)| w) {
            *weight /= norm;
        }
    }
}

/// Lowercase alphanumeric tokens, stopwords dropped, lightly stemmed.
/// Markdown punctuation simply separates tokens; code fences and link
/// syntax contribute their words, which is what a reader would search.
pub(crate) fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let flush = |current: &mut String, tokens: &mut Vec<String>| {
        if current.chars().count() >= 2 && !is_stopword(current) {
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

fn is_stopword(word: &str) -> bool {
    matches!(
        word,
        "a" | "about"
            | "above"
            | "after"
            | "again"
            | "all"
            | "am"
            | "an"
            | "and"
            | "any"
            | "are"
            | "as"
            | "at"
            | "be"
            | "because"
            | "been"
            | "before"
            | "being"
            | "below"
            | "between"
            | "both"
            | "but"
            | "by"
            | "can"
            | "could"
            | "did"
            | "do"
            | "does"
            | "doing"
            | "down"
            | "during"
            | "each"
            | "few"
            | "for"
            | "from"
            | "further"
            | "had"
            | "has"
            | "have"
            | "having"
            | "he"
            | "her"
            | "here"
            | "hers"
            | "him"
            | "his"
            | "how"
            | "i"
            | "if"
            | "in"
            | "into"
            | "is"
            | "it"
            | "its"
            | "just"
            | "me"
            | "more"
            | "most"
            | "my"
            | "no"
            | "nor"
            | "not"
            | "now"
            | "of"
            | "off"
            | "on"
            | "once"
            | "only"
            | "or"
            | "other"
            | "our"
            | "out"
            | "over"
            | "own"
            | "same"
            | "she"
            | "should"
            | "so"
            | "some"
            | "such"
            | "than"
            | "that"
            | "the"
            | "their"
            | "them"
            | "then"
            | "there"
            | "these"
            | "they"
            | "this"
            | "those"
            | "through"
            | "to"
            | "too"
            | "under"
            | "until"
            | "up"
            | "very"
            | "was"
            | "we"
            | "were"
            | "what"
            | "when"
            | "where"
            | "which"
            | "while"
            | "who"
            | "whom"
            | "why"
            | "will"
            | "with"
            | "you"
            | "your"
    )
}

/// Very light suffix stemming: enough that "travelling" meets "travel"
/// and "plants" meets "plant", without a Porter stemmer's surprises.
/// Only applied to ASCII words long enough to survive it.
fn stem(word: &str) -> String {
    if !word.is_ascii() || word.len() < 5 {
        return word.to_string();
    }
    let mut stemmed = word;
    for suffix in ["ingly", "edly", "ing", "edly", "ed", "ly", "es"] {
        if let Some(rest) = stemmed.strip_suffix(suffix)
            && rest.len() >= 3
        {
            stemmed = rest;
            break;
        }
    }
    if stemmed == word
        && let Some(rest) = stemmed.strip_suffix('s')
        && !rest.ends_with('s')
        && rest.len() >= 3
    {
        stemmed = rest;
    }
    // "travell" (from travelling) / "runn" (running): undouble a final
    // consonant the suffix strip exposed.
    let bytes = stemmed.as_bytes();
    if bytes.len() >= 4
        && bytes[bytes.len() - 1] == bytes[bytes.len() - 2]
        && !matches!(
            bytes[bytes.len() - 1],
            b'a' | b'e' | b'i' | b'o' | b'u' | b's'
        )
    {
        stemmed = &stemmed[..stemmed.len() - 1];
    }
    stemmed.to_string()
}

/// Small hand-kept synonym groups (stemmed forms), expanded at query
/// time only. Deliberately tiny: this is a nudge for TF-IDF, not a
/// thesaurus, and a dense backend replaces it wholesale.
fn synonyms(term: &str) -> &'static [&'static str] {
    match term {
        "car" | "automobile" | "vehicle" => &["car", "automobile", "vehicle"],
        "photo" | "picture" | "image" => &["photo", "picture", "image"],
        "buy" | "purchase" | "shop" => &["buy", "purchase", "shop"],
        "money" | "cost" | "price" | "budget" | "expense" => {
            &["money", "cost", "price", "budget", "expense"]
        }
        "travel" | "trip" | "journey" | "holiday" | "vacation" => {
            &["travel", "trip", "journey", "holiday", "vacation"]
        }
        "food" | "recipe" | "cook" | "meal" => &["food", "recipe", "cook", "meal"],
        "code" | "program" | "software" | "develop" => &["code", "program", "software", "develop"],
        "book" | "read" | "novel" => &["book", "read", "novel"],
        "health" | "fitness" | "exercise" | "workout" => {
            &["health", "fitness", "exercise", "workout"]
        }
        "learn" | "study" | "education" | "course" => &["learn", "study", "education", "course"],
        "meet" | "meeting" | "call" => &["meet", "call"],
        "idea" | "thought" | "concept" => &["idea", "thought", "concept"],
        "plant" | "garden" => &["plant", "garden"],
        "fix" | "repair" | "broken" => &["fix", "repair", "broken"],
        "job" | "work" | "career" => &["job", "work", "career"],
        _ => &[],
    }
}

/// The body line sharing the most matched terms, cleaned of markdown
/// furniture and capped for display. Empty when nothing lines up
/// (title/tag-only match).
fn snippet(body: &str, matched_terms: &[String]) -> String {
    if matched_terms.is_empty() {
        return String::new();
    }
    let mut best: Option<(usize, &str)> = None;
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let tokens: HashSet<String> = tokenize(trimmed).into_iter().collect();
        let overlap = matched_terms
            .iter()
            .filter(|term| tokens.contains(*term))
            .count();
        if overlap > 0 && best.is_none_or(|(score, _)| overlap > score) {
            best = Some((overlap, trimmed));
        }
    }
    let Some((_, line)) = best else {
        return String::new();
    };
    let cleaned = line
        .trim_start_matches(['#', '-', '*', '>', ' '])
        .replace("**", "")
        .replace("[[", "")
        .replace("]]", "");
    let mut out: String = cleaned.chars().take(160).collect();
    if cleaned.chars().count() > 160 {
        out.push('…');
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn index() -> SemanticIndex {
        let docs: Vec<(PathBuf, String, String, String, Vec<String>)> = vec![
            (
                PathBuf::from("/v/plants.md"),
                "plants.md".into(),
                "Watering plants while travelling".into(),
                "Self-watering pots keep houseplants alive on a long trip. \
                 A neighbour can top up the reservoir every week."
                    .into(),
                vec!["garden".into(), "home".into()],
            ),
            (
                PathBuf::from("/v/garden.md"),
                "garden.md".into(),
                "Garden plan".into(),
                "Tomatoes and herbs in raised beds. Water deeply twice a week \
                 in summer; mulch keeps the soil moist."
                    .into(),
                vec!["garden".into()],
            ),
            (
                PathBuf::from("/v/rust.md"),
                "rust.md".into(),
                "Rust borrow checker notes".into(),
                "Lifetimes, ownership and borrowing in Rust programs. \
                 The compiler rejects dangling references."
                    .into(),
                vec!["programming".into(), "rust".into()],
            ),
            (
                PathBuf::from("/v/car.md"),
                "car.md".into(),
                "Automobile maintenance".into(),
                "Oil change every ten thousand kilometres. Check tyre \
                 pressure and brake pads before a long drive."
                    .into(),
                vec!["vehicle".into()],
            ),
        ];
        let refs: Vec<SemanticDoc<'_>> = docs
            .iter()
            .map(|(path, rel, title, body, tags)| SemanticDoc {
                path,
                rel_path: rel,
                title,
                body: BodyRef::Borrowed(body),
                tags,
            })
            .collect();
        SemanticIndex::build(&refs)
    }

    #[test]
    fn search_ranks_by_meaning_not_just_keywords() {
        let index = index();
        let hits = index.search("keep houseplants alive on holiday", 10);
        assert_eq!(
            hits.first().map(|h| h.title.as_str()),
            Some("Watering plants while travelling")
        );
        assert!(hits[0].score > 0.0 && hits[0].score <= 1.0);
        assert!(!hits[0].snippet.is_empty());
        // The Rust note shares nothing with the query.
        assert!(hits.iter().all(|h| h.title != "Rust borrow checker notes"));
    }

    #[test]
    fn synonyms_bridge_vocabulary() {
        let index = index();
        // "car" never appears in the automobile note; the synonym
        // expansion (plus its vehicle tag) must still find it first.
        let hits = index.search("car repair costs", 10);
        assert_eq!(
            hits.first().map(|h| h.title.as_str()),
            Some("Automobile maintenance")
        );
    }

    #[test]
    fn stemming_meets_inflections() {
        assert_eq!(tokenize("Travelling plants"), tokenize("travel plant"));
        assert_eq!(tokenize("running"), vec!["run".to_string()]);
        assert!(tokenize("the and of").is_empty());
    }

    #[test]
    fn related_excludes_self_and_orders_by_similarity() {
        let index = index();
        let hits = index.related(Path::new("/v/plants.md"), 10);
        assert!(hits.iter().all(|h| h.path != Path::new("/v/plants.md")));
        assert_eq!(hits.first().map(|h| h.title.as_str()), Some("Garden plan"));
        assert!(index.related(Path::new("/v/missing.md"), 10).is_empty());
    }

    #[test]
    fn tag_suggestions_come_from_neighbours_and_skip_existing() {
        let index = index();
        // Garden plan (tagged garden) is nearest to the plants note
        // (garden, home): nothing new to suggest from it, and existing
        // tags must never be re-suggested.
        let suggestions = index.suggest_tags(Path::new("/v/garden.md"), 10);
        assert!(suggestions.iter().all(|s| s.tag != "garden"));
        assert!(
            suggestions
                .iter()
                .any(|s| s.tag == "home" && s.supporting_notes >= 1),
            "expected a home suggestion, got {suggestions:?}"
        );
        assert!(suggestions.iter().all(|s| (0.0..=1.0).contains(&s.score)));
    }

    #[test]
    fn empty_inputs_are_honest_empties() {
        let empty = SemanticIndex::default();
        assert!(empty.is_empty());
        assert!(empty.search("anything", 10).is_empty());
        let index = index();
        assert!(index.search("the and of", 10).is_empty());
        assert!(index.search("plants", 0).is_empty());
        assert_eq!(index.doc_count(), 4);
    }
}
