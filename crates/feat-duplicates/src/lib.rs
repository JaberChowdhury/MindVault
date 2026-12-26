//! Near-duplicate detection + merge plans: pure, confirm-first.
//!
//! Detection: word 3-gram shingles (normalised words), Jaccard
//! similarity over shingle sets. Exact duplicates score 1.0;
//! notes sharing most phrasing score high; same-topic notes with
//! different wording score low — this finds *copies that drifted*,
//! not merely related notes (that is `feat-related`).
//!
//! A merge is a **plan** the user confirms, never an automatic
//! action: survivor keeps its title/path and gains the loser's
//! unique lines under a "Merged from" heading, every wikilink to
//! the loser across the vault is rewritten to the survivor
//! (alias/heading/block fragments preserved), the loser goes to
//! the OS trash (the app does that part), and an undo manifest —
//! both originals plus every rewritten file's original — is
//! written before anything changes, so the merge can be undone
//! byte-for-byte from the manifest alone.

use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Debug)]
pub struct Doc {
    pub key: String,
    pub title: String,
    pub body: String,
}

/// Normalised words: lower-cased alphanumeric runs.
pub fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(|word| word.to_lowercase())
        .collect()
}

/// Word `k`-gram shingle set. Short notes (< k words) shingle as
/// their whole word list so two identical stubs still match.
pub fn shingles(text: &str, k: usize) -> HashSet<String> {
    let words = words(text);
    if words.is_empty() {
        return HashSet::new();
    }
    if words.len() < k {
        return HashSet::from([words.join(" ")]);
    }
    words.windows(k).map(|window| window.join(" ")).collect()
}

/// Jaccard similarity |A∩B| / |A∪B|; two empty sets are 0 (two
/// empty notes are not a merge candidate worth nagging about).
pub fn jaccard(a: &HashSet<String>, b: &HashSet<String>) -> f32 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let intersection = a.intersection(b).count() as f32;
    let union = (a.len() + b.len()) as f32 - intersection;
    intersection / union
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pair {
    pub a_key: String,
    pub b_key: String,
    pub a_title: String,
    pub b_title: String,
    /// Jaccard similarity in [threshold, 1].
    pub similarity: f32,
}

/// All near-duplicate pairs at or above `threshold` (0.5 is a sane
/// default: half the phrasing shared), most similar first, capped.
/// O(n²) pair checks over precomputed shingle sets; the app runs
/// it lazily when the duplicates view opens, never per keystroke.
pub fn find_pairs(docs: &[Doc], threshold: f32, cap: usize) -> Vec<Pair> {
    let sets: Vec<HashSet<String>> = docs.iter().map(|doc| shingles(&doc.body, 3)).collect();
    let mut pairs = Vec::new();
    for i in 0..docs.len() {
        for j in (i + 1)..docs.len() {
            // Cheap bound: Jaccard cannot exceed min/max set size.
            let (small, big) = if sets[i].len() <= sets[j].len() {
                (sets[i].len(), sets[j].len())
            } else {
                (sets[j].len(), sets[i].len())
            };
            if big == 0 || (small as f32 / big as f32) < threshold {
                continue;
            }
            let similarity = jaccard(&sets[i], &sets[j]);
            if similarity >= threshold {
                pairs.push(Pair {
                    a_key: docs[i].key.clone(),
                    b_key: docs[j].key.clone(),
                    a_title: docs[i].title.clone(),
                    b_title: docs[j].title.clone(),
                    similarity,
                });
            }
        }
    }
    pairs.sort_by(|a, b| {
        b.similarity
            .total_cmp(&a.similarity)
            .then_with(|| a.a_title.cmp(&b.a_title))
    });
    pairs.truncate(cap);
    pairs
}

/// Line-level diff summary for the side-by-side preview.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiffSummary {
    pub common_lines: usize,
    pub only_a: Vec<String>,
    pub only_b: Vec<String>,
}

pub fn diff_summary(a: &str, b: &str) -> DiffSummary {
    let lines = |text: &str| -> Vec<String> {
        text.lines()
            .map(|line| line.trim().to_string())
            .filter(|line| !line.is_empty())
            .collect()
    };
    let a_lines = lines(a);
    let b_lines = lines(b);
    let a_set: HashSet<&str> = a_lines.iter().map(String::as_str).collect();
    let b_set: HashSet<&str> = b_lines.iter().map(String::as_str).collect();
    DiffSummary {
        common_lines: a_set.intersection(&b_set).count(),
        only_a: a_lines
            .iter()
            .filter(|line| !b_set.contains(line.as_str()))
            .cloned()
            .collect(),
        only_b: b_lines
            .iter()
            .filter(|line| !a_set.contains(line.as_str()))
            .cloned()
            .collect(),
    }
}

/// Rewrite wikilinks naming `loser_title` (or its path stem) to
/// `survivor_title`, preserving `#heading`/`^block` fragments and
/// `|alias` display text. Returns the new body, or `None` when
/// nothing matched.
pub fn rewrite_links(body: &str, loser_names: &[&str], survivor_title: &str) -> Option<String> {
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    let mut changed = false;
    while let Some(open) = rest.find("[[") {
        let Some(close_rel) = rest[open + 2..].find("]]") else {
            break;
        };
        let inner = &rest[open + 2..open + 2 + close_rel];
        let (target, alias) = match inner.split_once('|') {
            Some((target, alias)) => (target, Some(alias)),
            None => (inner, None),
        };
        let (name, fragment) = match target.find(['#', '^']) {
            Some(at) => (&target[..at], &target[at..]),
            None => (target, ""),
        };
        let name = name.trim();
        // Match by title, or by vault path whose stem is the title.
        let stem = name.rsplit('/').next().unwrap_or(name);
        let matches = loser_names
            .iter()
            .any(|loser| name.eq_ignore_ascii_case(loser) || stem.eq_ignore_ascii_case(loser));
        out.push_str(&rest[..open]);
        if matches {
            changed = true;
            out.push_str("[[");
            out.push_str(survivor_title);
            out.push_str(fragment);
            if let Some(alias) = alias {
                out.push('|');
                out.push_str(alias);
            }
            out.push_str("]]");
        } else {
            out.push_str(&rest[open..open + 2 + close_rel + 2]);
        }
        rest = &rest[open + 2 + close_rel + 2..];
    }
    out.push_str(rest);
    changed.then_some(out)
}

/// One file a merge rewrites (a linking note).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Rewrite {
    pub key: String,
    pub original: String,
    pub rewritten: String,
}

/// Everything needed to undo a merge byte-for-byte, written by the
/// app to `.mindvault/merge-undo/<timestamp>.json` *before* the
/// merge is applied.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct UndoManifest {
    pub survivor_key: String,
    pub survivor_original: String,
    pub loser_key: String,
    pub loser_original: String,
    /// Linking notes as they were (originals) — restore these and
    /// the two notes above and the vault is exactly as it was,
    /// except the loser also sits in the OS trash.
    pub rewrites: Vec<Rewrite>,
}

impl UndoManifest {
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".to_string())
    }
    pub fn from_json(raw: &str) -> Option<Self> {
        serde_json::from_str(raw).ok()
    }
    /// key → original body for every file the merge touched.
    pub fn restore_map(&self) -> BTreeMap<String, String> {
        let mut map = BTreeMap::new();
        map.insert(self.survivor_key.clone(), self.survivor_original.clone());
        map.insert(self.loser_key.clone(), self.loser_original.clone());
        for rewrite in &self.rewrites {
            map.insert(rewrite.key.clone(), rewrite.original.clone());
        }
        map
    }
}

/// A confirmed-merge plan: what the survivor becomes, which files
/// get link rewrites, and the undo manifest. The app applies it
/// (write survivor + rewrites, trash loser) only after the user
/// confirms in the preview.
#[derive(Clone, Debug, PartialEq)]
pub struct MergePlan {
    pub survivor_key: String,
    pub loser_key: String,
    pub merged_body: String,
    pub rewrites: Vec<Rewrite>,
    pub undo: UndoManifest,
}

/// Build the plan. `all` is every note (for link rewriting);
/// survivor/loser are looked up in it by key.
pub fn merge_plan(all: &[Doc], survivor_key: &str, loser_key: &str) -> Option<MergePlan> {
    let survivor = all.iter().find(|doc| doc.key == survivor_key)?;
    let loser = all.iter().find(|doc| doc.key == loser_key)?;
    if survivor_key == loser_key {
        return None;
    }
    // Survivor body + loser's unique lines, clearly attributed.
    // Nothing of the loser's is silently dropped.
    let diff = diff_summary(&survivor.body, &loser.body);
    let mut merged = survivor.body.trim_end().to_string();
    if !diff.only_b.is_empty() {
        merged.push_str(&format!(
            "\n\n## Merged from {}\n\n{}\n",
            loser.title,
            diff.only_b.join("\n")
        ));
    } else if !merged.is_empty() {
        merged.push('\n');
    }
    // Links inside the merged body itself point at the survivor.
    let loser_names: Vec<&str> = vec![loser.title.as_str()];
    if let Some(rewritten) = rewrite_links(&merged, &loser_names, &survivor.title) {
        merged = rewritten;
    }
    let mut rewrites = Vec::new();
    for doc in all {
        if doc.key == survivor_key || doc.key == loser_key {
            continue;
        }
        if let Some(rewritten) = rewrite_links(&doc.body, &loser_names, &survivor.title) {
            rewrites.push(Rewrite {
                key: doc.key.clone(),
                original: doc.body.clone(),
                rewritten,
            });
        }
    }
    Some(MergePlan {
        survivor_key: survivor_key.to_string(),
        loser_key: loser_key.to_string(),
        merged_body: merged,
        undo: UndoManifest {
            survivor_key: survivor_key.to_string(),
            survivor_original: survivor.body.clone(),
            loser_key: loser_key.to_string(),
            loser_original: loser.body.clone(),
            rewrites: rewrites.clone(),
        },
        rewrites,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn doc(key: &str, title: &str, body: &str) -> Doc {
        Doc {
            key: key.into(),
            title: title.into(),
            body: body.into(),
        }
    }

    #[test]
    fn jaccard_and_pairs() {
        let a = shingles("the quick brown fox jumps over", 3);
        assert_eq!(jaccard(&a, &a), 1.0);
        assert_eq!(jaccard(&a, &HashSet::new()), 0.0);
        let docs = vec![
            doc(
                "a.md",
                "Plan",
                "ship the release on friday after testing the build carefully",
            ),
            doc(
                "b.md",
                "Plan copy",
                "ship the release on friday after testing the build thoroughly",
            ),
            doc(
                "c.md",
                "Garden",
                "tomatoes need sunlight water and rich soil in summer",
            ),
        ];
        let pairs = find_pairs(&docs, 0.5, 10);
        assert_eq!(pairs.len(), 1, "{pairs:?}");
        assert_eq!(pairs[0].a_key, "a.md");
        assert!(pairs[0].similarity > 0.5 && pairs[0].similarity < 1.0);
        assert!(find_pairs(&docs, 0.99, 10).is_empty());
    }

    #[test]
    fn rewrite_preserves_alias_and_fragment() {
        let body = "See [[Old Plan]], [[Old Plan#Steps|the steps]], [[folder/Old Plan^block1]] and [[Other]].";
        let out = rewrite_links(body, &["Old Plan"], "Plan").unwrap();
        assert_eq!(
            out,
            "See [[Plan]], [[Plan#Steps|the steps]], [[Plan^block1]] and [[Other]]."
        );
        assert!(rewrite_links("no links here", &["Old Plan"], "Plan").is_none());
    }

    #[test]
    fn merge_plan_and_undo_manifest() {
        let docs = vec![
            doc("plan.md", "Plan", "# Plan\nShip Friday.\nTest the build."),
            doc(
                "plan2.md",
                "Plan copy",
                "# Plan\nShip Friday.\nBook the venue.",
            ),
            doc("index.md", "Index", "Start at [[Plan copy]] then [[Plan]]."),
        ];
        let plan = merge_plan(&docs, "plan.md", "plan2.md").unwrap();
        assert!(plan.merged_body.contains("## Merged from Plan copy"));
        assert!(plan.merged_body.contains("Book the venue."));
        assert!(!plan.merged_body.contains("Ship Friday.\nShip Friday."));
        assert_eq!(plan.rewrites.len(), 1);
        assert_eq!(
            plan.rewrites[0].rewritten,
            "Start at [[Plan]] then [[Plan]]."
        );
        // Undo manifest round-trips and restores every original.
        let manifest = UndoManifest::from_json(&plan.undo.to_json()).unwrap();
        let restore = manifest.restore_map();
        assert_eq!(restore["plan2.md"], docs[1].body);
        assert_eq!(restore["index.md"], docs[2].body);
        assert_eq!(restore["plan.md"], docs[0].body);
        let diff = diff_summary(&docs[0].body, &docs[1].body);
        assert_eq!(diff.common_lines, 2);
        assert_eq!(diff.only_b, vec!["Book the venue.".to_string()]);
        assert!(merge_plan(&docs, "plan.md", "plan.md").is_none());
    }
}
