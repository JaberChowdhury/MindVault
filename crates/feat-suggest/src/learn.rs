//! Learned rejections (and acceptances), persisted per vault in
//! `.mindvault/suggest.json`. A suggestion the user keeps
//! refusing — typing past it, Enter, Esc — is downranked, and
//! after three refusals for the same typed prefix it stops
//! appearing for that prefix. Acceptances nudge the other way.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// Refusals of one (prefix, word) pair before it is suppressed
/// for that prefix outright.
pub const SUPPRESS_AFTER: u32 = 3;
/// Score penalty per refusal.
pub const REJECTION_PENALTY: i32 = 220;
/// Score bonus per acceptance, capped in `adjust`.
pub const ACCEPTANCE_BONUS: i32 = 60;
/// Bound on learned pairs, so the file cannot grow without limit.
const MAX_PAIRS: usize = 2_000;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Learning {
    #[serde(default)]
    pub version: u32,
    /// `"prefix\tword"` → refusals.
    #[serde(default)]
    pub rejections: BTreeMap<String, u32>,
    /// `"prefix\tword"` → acceptances.
    #[serde(default)]
    pub acceptances: BTreeMap<String, u32>,
}

fn key(prefix: &str, word: &str) -> String {
    format!("{}\t{}", prefix.to_lowercase(), word.to_lowercase())
}

impl Learning {
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut kept = self.clone();
        kept.version = 1;
        prune(&mut kept.rejections);
        prune(&mut kept.acceptances);
        std::fs::write(
            path,
            serde_json::to_string_pretty(&kept).unwrap_or_default(),
        )
    }

    pub fn reject(&mut self, prefix: &str, word: &str) {
        *self.rejections.entry(key(prefix, word)).or_default() += 1;
    }

    pub fn accept(&mut self, prefix: &str, word: &str) {
        *self.acceptances.entry(key(prefix, word)).or_default() += 1;
    }

    pub fn rejections(&self, prefix: &str, word: &str) -> u32 {
        self.rejections
            .get(&key(prefix, word))
            .copied()
            .unwrap_or(0)
    }

    /// Score adjustment for a candidate, or `None` when the user
    /// has refused it for this prefix often enough.
    pub fn adjust(&self, prefix: &str, word: &str) -> Option<i32> {
        let refused = self.rejections(prefix, word);
        if refused >= SUPPRESS_AFTER {
            return None;
        }
        let accepted = self
            .acceptances
            .get(&key(prefix, word))
            .copied()
            .unwrap_or(0);
        Some(
            i32::try_from(accepted.min(3)).unwrap_or(3) * ACCEPTANCE_BONUS
                - i32::try_from(refused).unwrap_or(0) * REJECTION_PENALTY,
        )
    }
}

fn prune(map: &mut BTreeMap<String, u32>) {
    while map.len() > MAX_PAIRS {
        // Drop the least-learned pair (ties: lexicographically
        // last, deterministically).
        let Some(victim) = map
            .iter()
            .min_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0)))
            .map(|(key, _)| key.clone())
        else {
            break;
        };
        map.remove(&victim);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn rejections_downrank_then_suppress() {
        let mut learning = Learning::default();
        assert_eq!(learning.adjust("sep", "separate"), Some(0));
        learning.reject("sep", "separate");
        assert_eq!(learning.adjust("sep", "separate"), Some(-REJECTION_PENALTY));
        learning.reject("sep", "separate");
        learning.reject("SEP", "Separate");
        assert_eq!(learning.adjust("sep", "separate"), None);
        // A different prefix is a different lesson.
        assert_eq!(learning.adjust("sepa", "separate"), Some(0));
        learning.accept("sep", "separation");
        assert_eq!(learning.adjust("sep", "separation"), Some(ACCEPTANCE_BONUS));
    }

    #[test]
    fn persists_round_trip() {
        let dir = std::env::temp_dir().join(format!("feat-suggest-test-{}", std::process::id()));
        let path = dir.join(".mindvault/suggest.json");
        let mut learning = Learning::default();
        learning.reject("sep", "separate");
        learning.save(&path).unwrap();
        let loaded = Learning::load(&path);
        assert_eq!(loaded.rejections("sep", "separate"), 1);
        assert_eq!(loaded.version, 1);
        std::fs::remove_dir_all(&dir).ok();
        // Missing/corrupt files load as empty, never error.
        assert_eq!(Learning::load(&path).rejections("sep", "separate"), 0);
    }
}
