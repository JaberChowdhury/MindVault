//! Ghost-text auto-suggestions for prose: a faint completion
//! after the caret, Tab accepts, any other key ignores it. Never
//! a popup, never stealing Enter.
//!
//! Sources, ranked: vault vocabulary above the embedded ~25k
//! frequency dictionary (`data/README.md`) above note titles,
//! headings and tags; a local n-gram model trained on the vault
//! predicts the next word and boosts what it expects; a word
//! that completes to nothing and is one edit from a common word
//! gets a spell-correction ghost. Suppressed in code, URLs,
//! wikilinks, math and frontmatter (see `context`).
//!
//! Pure logic: the app supplies caret context and vault notes,
//! the editor paints [`Suggestion::ghost`] and applies
//! [`Suggestion::insert`] on Tab.

mod context;
mod dict;
mod engine;
mod learn;
mod trie;

pub use context::{BlockKind, Caret, Context, analyse};
pub use engine::{Engine, NoteText};
pub use learn::Learning;
pub use trie::Source;

/// Which sources may suggest. Each is a Settings toggle; the
/// master switch is the built-in plugin itself (`enabled` here
/// mirrors it so the engine can be asked unconditionally).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sources {
    /// Vault vocabulary, titles, headings and tags.
    pub vault: bool,
    /// The embedded frequency dictionary.
    pub dictionary: bool,
    /// N-gram next-word prediction.
    pub next_word: bool,
    /// Spell-correction ghosts.
    pub spell: bool,
}

impl Default for Sources {
    fn default() -> Self {
        Self {
            vault: true,
            dictionary: true,
            next_word: true,
            spell: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Config {
    pub enabled: bool,
    /// Minimum typed chars before a completion appears.
    pub min_chars: u8,
    /// Ghost opacity, 0.0–1.0, applied over the theme's muted
    /// text token by the editor.
    pub opacity: f32,
    pub sources: Sources,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: true,
            min_chars: 3,
            opacity: 0.45,
            sources: Sources::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SuggestionKind {
    /// Complete the partial word being typed.
    Completion,
    /// Predict the next word after a space.
    NextWord,
    /// Correct the typed word (`seperate` → `separate`).
    SpellFix,
}

/// One ghost. The editor paints `ghost` faintly after the caret;
/// Tab replaces the `replace_len` bytes before the caret with
/// `insert` (for completions and next-word, `replace_len` is 0
/// and `insert` is the ghost itself; for a spell fix the ghost
/// names the correction and `insert` is the corrected word).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub ghost: String,
    pub insert: String,
    pub replace_len: usize,
    /// The typed prefix this answered (empty for next-word);
    /// with `word`, the learning key.
    pub prefix: String,
    /// The full suggested word, cased as it will land.
    pub word: String,
    pub kind: SuggestionKind,
    pub source: Source,
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn engine() -> Engine {
        let mut engine = Engine::new(Config::default());
        engine.index_notes(&[
            NoteText {
                title: "Project Alpha",
                source: "# Project Alpha\n\nThe mindvault editor renders markdown \
                         beautifully. The mindvault editor is fast. \
                         We write notes about gardening and compost. #project/active\n",
            },
            NoteText {
                title: "Gardening log",
                source: "The compost heap steams in winter. Gardening notes \
                         and compost ratios. Mindvault syncs the vault.\n",
            },
        ]);
        engine
    }

    fn suggest(engine: &Engine, before: &str) -> Option<Suggestion> {
        engine.suggest(&Context {
            before,
            ..Context::default()
        })
    }

    #[test]
    fn vault_vocabulary_outranks_dictionary() {
        let engine = engine();
        // "mindvault" is not in the dictionary; the vault knows it.
        let ghost = suggest(&engine, "I use mindv").unwrap();
        assert_eq!(ghost.word, "mindvault");
        assert_eq!(ghost.ghost, "ault");
        assert_eq!(ghost.source, Source::Vault);
        // Dictionary completion with no vault rival.
        let ghost = suggest(&engine, "please separ").unwrap();
        assert_eq!(ghost.word, "separate");
        assert_eq!(ghost.source, Source::Dictionary);
        // Capitalisation follows the typed prefix.
        let ghost = suggest(&engine, "Separ").unwrap();
        assert_eq!(ghost.word, "Separate");
        assert_eq!(ghost.ghost, "ate");
    }

    #[test]
    fn titles_and_tags_complete() {
        let engine = engine();
        // A fully-typed known word completes to the vault phrase.
        let ghost = suggest(&engine, "see project").unwrap();
        assert_eq!(ghost.word, "project alpha");
        assert_eq!(ghost.ghost, " alpha");
        let ghost = suggest(&engine, "filed under #proj").unwrap();
        assert_eq!(ghost.word, "project/active");
        assert_eq!(ghost.source, Source::Tag);
    }

    #[test]
    fn next_word_from_vault_ngrams() {
        let engine = engine();
        // "the mindvault editor" twice in the vault.
        let ghost = suggest(&engine, "the mindvault ").unwrap();
        assert_eq!(ghost.kind, SuggestionKind::NextWord);
        assert_eq!(ghost.word, "editor");
        // Partial next word: n-gram expectation wins.
        let ghost = suggest(&engine, "the mindvault edi").unwrap();
        assert_eq!(ghost.word, "editor");
        // No context, no prediction.
        assert!(suggest(&engine, "zqxjkv ").is_none());
    }

    #[test]
    fn spell_correction_ghost() {
        let engine = engine();
        let ghost = suggest(&engine, "keep them seperate").unwrap();
        assert_eq!(ghost.kind, SuggestionKind::SpellFix);
        assert_eq!(ghost.word, "separate");
        assert_eq!(ghost.insert, "separate");
        assert_eq!(ghost.replace_len, "seperate".len());
        assert!(ghost.ghost.contains("separate"));
        for (typed, fixed) in [
            ("recieve", "receive"),
            ("adress", "address"),
            ("definately", "definitely"),
            ("tommorow", "tomorrow"),
        ] {
            let ghost = suggest(&engine, &format!("the {typed}")).unwrap();
            assert_eq!(ghost.word, fixed, "{typed}");
        }
        // The misspelling indexing itself once (it is in the
        // note being typed) does not make it vocabulary.
        let mut indexed = Engine::new(Config::default());
        indexed.index_notes(&[NoteText {
            title: "Draft",
            source: "Keep the two folders seperate",
        }]);
        assert_eq!(
            suggest(&indexed, "Keep the two folders seperate")
                .unwrap()
                .word,
            "separate"
        );
        // A known word is never "corrected".
        assert!(
            suggest(&engine, "the separate").is_none_or(|g| g.kind != SuggestionKind::SpellFix)
        );
    }

    #[test]
    fn min_chars_and_toggles_gate() {
        let mut engine = engine();
        assert!(suggest(&engine, "mi").is_none(), "below min chars");
        engine.set_config(Config {
            min_chars: 2,
            ..Config::default()
        });
        assert!(suggest(&engine, "mi").is_some());
        engine.set_config(Config {
            enabled: false,
            ..Config::default()
        });
        assert!(suggest(&engine, "separ").is_none(), "off means no ghost");
        engine.set_config(Config {
            sources: Sources {
                dictionary: false,
                ..Sources::default()
            },
            ..Config::default()
        });
        assert!(suggest(&engine, "please separ").is_none());
        engine.set_config(Config {
            sources: Sources {
                spell: false,
                ..Sources::default()
            },
            ..Config::default()
        });
        assert!(suggest(&engine, "keep them seperate").is_none());
        engine.set_config(Config {
            sources: Sources {
                next_word: false,
                ..Sources::default()
            },
            ..Config::default()
        });
        assert!(suggest(&engine, "the mindvault ").is_none());
    }

    #[test]
    fn rejection_learning_downranks_in_engine() {
        let mut engine = engine();
        assert_eq!(suggest(&engine, "please separ").unwrap().word, "separate");
        for _ in 0..3 {
            engine.learning.reject("separ", "separate");
        }
        // Suppressed for that prefix; the runner-up may appear.
        let ghost = suggest(&engine, "please separ");
        assert!(ghost.is_none_or(|g| g.word != "separate"));
    }

    #[test]
    fn suppression_reaches_engine() {
        let engine = engine();
        for before in ["run `separ", "see [[separ", "the $separ"] {
            assert!(suggest(&engine, before).is_none(), "{before:?}");
        }
        let fenced = engine.suggest(&Context {
            before: "text\n\n```\nsepar",
            source: true,
            ..Context::default()
        });
        assert!(fenced.is_none());
    }

    /// Lookup budget: <0.1 ms per suggestion once warm (the
    /// dictionary trie and deletion index build on first use).
    /// Measured over realistic prefixes in a debug test build;
    /// release is several times faster.
    #[test]
    #[allow(clippy::print_stdout)] // the bench report is the point
    fn bench_lookup() {
        let engine = engine();
        let contexts = [
            "please separ",
            "the mindvault ",
            "I use mindv",
            "keep them seperate",
            "the quick brown fox jum",
            "writing about gard",
        ];
        // Warm the lazy dictionary structures.
        for before in contexts {
            let _ = suggest(&engine, before);
        }
        let rounds = 2_000;
        let start = Instant::now();
        let mut found = 0;
        for _ in 0..rounds {
            for before in contexts {
                if suggest(&engine, before).is_some() {
                    found += 1;
                }
            }
        }
        let per = start.elapsed() / (rounds * contexts.len() as u32);
        println!(
            "suggest lookup: {per:?} avg over {} calls",
            rounds * contexts.len() as u32
        );
        assert!(found > 0);
        assert!(per.as_micros() < 100, "lookup {per:?} exceeds 0.1ms budget");
    }
}
