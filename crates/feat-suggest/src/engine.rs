//! The suggestion engine: vault index (vocabulary, titles,
//! headings, tags, n-grams) plus the ranking that merges it with
//! the embedded dictionary and spell correction.
//!
//! Score bands, highest first: vault vocabulary (1000+), a
//! next-word prediction the n-gram model is sure of, the
//! frequency dictionary (445–700 by rank), headings (440), tags
//! (440), titles (420). A candidate the n-gram model predicted
//! from the previous words gets a boost inside its band, so
//! context can lift a dictionary word over a vault word the
//! sentence was never heading toward.

use std::collections::HashMap;

use crate::context::{Caret, Context, analyse};
use crate::dict;
use crate::learn::Learning;
use crate::trie::{Source, Trie};
use crate::{Config, Suggestion, SuggestionKind};

/// One note handed to the index: its title and markdown body
/// (frontmatter already split off by the app, though a leading
/// `---` block is skipped here too).
#[derive(Clone, Copy, Debug)]
pub struct NoteText<'a> {
    pub title: &'a str,
    pub source: &'a str,
}

#[derive(Default)]
pub struct Engine {
    config: Config,
    vault: Trie,
    /// Vault word frequencies, so spell correction can tell a
    /// word the vault genuinely uses from the single typed
    /// instance of a misspelling indexing itself.
    word_counts: HashMap<String, u32>,
    tags: Trie,
    /// Bigram continuations: word → (next, count), best first.
    bigrams: HashMap<String, Vec<(String, u32)>>,
    /// Trigram continuations: (word, word) → (next, count).
    trigrams: HashMap<(String, String), Vec<(String, u32)>>,
    pub learning: Learning,
    indexed_notes: usize,
}

impl Engine {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            ..Self::default()
        }
    }

    pub fn config(&self) -> Config {
        self.config
    }

    pub fn set_config(&mut self, config: Config) {
        self.config = config;
    }

    pub fn indexed_notes(&self) -> usize {
        self.indexed_notes
    }

    /// (Re)build the vault index from every note. Learning and
    /// config survive. Frontmatter, fenced code and inline code
    /// do not teach the model; headings and titles enter as
    /// phrases as well as words.
    pub fn index_notes(&mut self, notes: &[NoteText]) {
        self.vault = Trie::new();
        self.tags = Trie::new();
        self.indexed_notes = notes.len();
        let mut vocab: HashMap<String, u32> = HashMap::new();
        let mut tag_counts: HashMap<String, u32> = HashMap::new();
        let mut bigram_counts: HashMap<(String, String), u32> = HashMap::new();
        let mut trigram_counts: HashMap<(String, String, String), u32> = HashMap::new();
        for note in notes {
            let title = note.title.trim().to_lowercase();
            if title.chars().count() >= 2 {
                self.vault.insert(&title, 420, Source::Title);
            }
            for line in prose_lines(note.source) {
                let trimmed = line.trim_start();
                if let Some(heading) = heading_text(trimmed) {
                    let heading = heading.to_lowercase();
                    if heading.chars().count() >= 2 {
                        self.vault.insert(&heading, 440, Source::Heading);
                    }
                }
                for tag in tags_in_line(&line) {
                    *tag_counts.entry(tag).or_default() += 1;
                }
                // Token sequences per line; sentence terminators
                // break the n-gram chain.
                let mut prev2: Option<String> = None;
                let mut prev1: Option<String> = None;
                for token in tokens(&line) {
                    match token {
                        Token::Word(word) => {
                            *vocab.entry(word.clone()).or_default() += 1;
                            if let Some(prev) = &prev1 {
                                *bigram_counts
                                    .entry((prev.clone(), word.clone()))
                                    .or_default() += 1;
                                if let Some(prev2) = &prev2 {
                                    *trigram_counts
                                        .entry((prev2.clone(), prev.clone(), word.clone()))
                                        .or_default() += 1;
                                }
                            }
                            prev2 = prev1.take();
                            prev1 = Some(word);
                        }
                        Token::Break => {
                            prev2 = None;
                            prev1 = None;
                        }
                    }
                }
            }
        }
        for (word, count) in &vocab {
            if word.chars().count() >= 2 {
                let score = 1000 + (40.0 * f64::from(count + 1).log2()).min(220.0) as i32;
                self.vault.insert(word, score, Source::Vault);
            }
        }
        self.word_counts = vocab;
        for (tag, count) in tag_counts {
            let score = 440 + (20.0 * f64::from(count + 1).log2()).min(80.0) as i32;
            self.tags.insert(&tag, score, Source::Tag);
        }
        self.bigrams = continuations(bigram_counts);
        self.trigrams = trigram_continuations(trigram_counts);
    }

    /// The ghost for this caret, if any.
    pub fn suggest(&self, ctx: &Context) -> Option<Suggestion> {
        if !self.config.enabled {
            return None;
        }
        let caret = analyse(ctx)?;
        if caret.tag {
            return self.complete(&caret, true);
        }
        if caret.prefix.is_empty() {
            return self.next_word(&caret);
        }
        if caret.prefix.chars().count() < usize::from(self.config.min_chars.max(1)) {
            return None;
        }
        self.complete(&caret, false)
            .or_else(|| self.spell_fix(&caret))
    }

    fn complete(&self, caret: &Caret, tag: bool) -> Option<Suggestion> {
        let prefix = caret.prefix.to_lowercase();
        let mut candidates: Vec<(String, i32, Source)> = Vec::new();
        if tag {
            if self.config.sources.vault {
                candidates.extend(self.tags.best(&prefix, 8));
            }
        } else {
            if self.config.sources.vault {
                candidates.extend(self.vault.best(&prefix, 8));
            }
            if self.config.sources.dictionary {
                candidates.extend(dict::trie().best(&prefix, 8));
            }
        }
        // N-gram expectation boosts (never creates) a candidate.
        let expected: Vec<String> = if self.config.sources.next_word && !tag {
            self.predicted(&caret.prev)
                .into_iter()
                .map(|(word, _)| word)
                .collect()
        } else {
            Vec::new()
        };
        // A fully-typed known word does not sprout dictionary
        // completions ("the" -> "they"); the vault's own phrases
        // still complete ("project" -> "project alpha").
        let exact_known = dict::trie().contains(&prefix) || self.vault.contains(&prefix);
        let mut best: Option<(String, i32, Source)> = None;
        for (word, mut score, source) in candidates {
            if word == prefix || (exact_known && source == Source::Dictionary) {
                continue;
            }
            if let Some(at) = expected.iter().position(|want| *want == word) {
                score += if at == 0 { 380 } else { 240 };
            }
            // A slight preference for the shorter completion.
            score -= i32::try_from(word.len().saturating_sub(prefix.len())).unwrap_or(0) * 2;
            let Some(adjust) = self.learning.adjust(&prefix, &word) else {
                continue;
            };
            score += adjust;
            if best.as_ref().is_none_or(|(_, kept, _)| score > *kept) {
                best = Some((word, score, source));
            }
        }
        let (word, _, source) = best?;
        let cased = apply_case(&caret.prefix, &word, caret.sentence_start);
        let ghost: String = cased.chars().skip(caret.prefix.chars().count()).collect();
        if ghost.is_empty() {
            return None;
        }
        Some(Suggestion {
            ghost: ghost.clone(),
            insert: ghost,
            replace_len: 0,
            prefix: caret.prefix.clone(),
            word: cased,
            kind: SuggestionKind::Completion,
            source,
        })
    }

    fn next_word(&self, caret: &Caret) -> Option<Suggestion> {
        if !self.config.sources.next_word || caret.prev.is_empty() {
            return None;
        }
        // Only straight after a single space following a word:
        // not at a line start, not after a blank line, and the
        // previous word is the one the model keys on.
        let (word, count) = self.predicted(&caret.prev).into_iter().next()?;
        let _ = count;
        let adjust = self.learning.adjust("", &word)?;
        if adjust < 0 {
            // Refused here before; the runner-up is rarely what
            // the sentence wants either, so stay quiet.
            return None;
        }
        let cased = if caret.sentence_start {
            capitalise(&word)
        } else {
            word.clone()
        };
        Some(Suggestion {
            ghost: cased.clone(),
            insert: cased,
            replace_len: 0,
            prefix: String::new(),
            word,
            kind: SuggestionKind::NextWord,
            source: Source::NextWord,
        })
    }

    /// Predicted continuations for the previous words, best
    /// first: trigram evidence outranks bigram.
    fn predicted(&self, prev: &[String]) -> Vec<(String, u32)> {
        let mut out: Vec<(String, u32)> = Vec::new();
        if prev.len() >= 2
            && let Some(rows) = self
                .trigrams
                .get(&(prev[prev.len() - 2].clone(), prev[prev.len() - 1].clone()))
        {
            out.extend(rows.iter().cloned());
        }
        if let Some(last) = prev.last()
            && let Some(rows) = self.bigrams.get(last)
        {
            for row in rows {
                if !out.iter().any(|(word, _)| word == &row.0) {
                    out.push(row.clone());
                }
            }
        }
        out.truncate(6);
        out
    }

    /// Spell-correction ghost: the typed word completes to
    /// nothing, is not itself a known word, and sits one edit
    /// (Damerau) from a common word. The ghost names the
    /// correction (` → separate`); Tab replaces the typed word.
    fn spell_fix(&self, caret: &Caret) -> Option<Suggestion> {
        if !self.config.sources.spell {
            return None;
        }
        let typed = caret.prefix.to_lowercase();
        // A word the vault uses repeatedly is the writer's own
        // vocabulary, never a misspelling; a single occurrence
        // is usually this very instance indexing itself.
        if typed.chars().count() < 4
            || typed.contains(['-', '\''])
            || dict::trie().contains(&typed)
            || self.word_counts.get(&typed).is_some_and(|&n| n >= 2)
        {
            return None;
        }
        // Two edits for longer words: "tommorow" is a doubled
        // letter and a missing one away from "tomorrow".
        let max_distance = if typed.chars().count() >= 8 { 2 } else { 1 };
        let mut candidates: Vec<String> = Vec::new();
        let index = dict::deletions();
        // The typed word as a deletion of the correction
        // (insertion), corrections sharing a deletion with the
        // typed word (substitution/transposition), and the typed
        // word's deletions as corrections themselves (deletion).
        if let Some(words) = index.get(&typed) {
            candidates.extend(words.iter().cloned());
        }
        for variant in dict::delete_variants(&typed) {
            if dict::trie().contains(&variant) {
                candidates.push(variant.clone());
            }
            if let Some(words) = index.get(&variant) {
                candidates.extend(words.iter().cloned());
            }
        }
        candidates.sort();
        candidates.dedup();
        let mut best: Option<(String, i32)> = None;
        for word in candidates {
            if word == typed || damerau(&typed, &word, max_distance) > max_distance {
                continue;
            }
            let bucket = dict::bucket(&word).unwrap_or(255);
            if bucket > 215 && !self.vault.contains(&word) {
                continue; // too obscure to be the intent
            }
            let mut score = dict::score(bucket);
            if self.vault.contains(&word) {
                score += 300;
            }
            let Some(adjust) = self.learning.adjust(&typed, &word) else {
                continue;
            };
            score += adjust;
            if best.as_ref().is_none_or(|(_, kept)| score > *kept) {
                best = Some((word, score));
            }
        }
        let (word, _) = best?;
        let cased = apply_case(&caret.prefix, &word, caret.sentence_start);
        Some(Suggestion {
            ghost: format!(" \u{2192} {cased}"),
            insert: cased.clone(),
            replace_len: caret.prefix.len(),
            prefix: caret.prefix.clone(),
            word: cased,
            kind: SuggestionKind::SpellFix,
            source: Source::Spell,
        })
    }
}

fn continuations(counts: HashMap<(String, String), u32>) -> HashMap<String, Vec<(String, u32)>> {
    // Keep single-occurrence bigrams only while the model is
    // small; in a large vault they are mostly noise and memory.
    let keep_singles = counts.len() < 200_000;
    let mut out: HashMap<String, Vec<(String, u32)>> = HashMap::new();
    for ((prev, next), count) in counts {
        if count >= 2 || keep_singles {
            out.entry(prev).or_default().push((next, count));
        }
    }
    for rows in out.values_mut() {
        rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        rows.truncate(8);
    }
    out
}

fn trigram_continuations(
    counts: HashMap<(String, String, String), u32>,
) -> HashMap<(String, String), Vec<(String, u32)>> {
    let keep_singles = counts.len() < 200_000;
    let mut out: HashMap<(String, String), Vec<(String, u32)>> = HashMap::new();
    for ((a, b, next), count) in counts {
        if count >= 2 || keep_singles {
            out.entry((a, b)).or_default().push((next, count));
        }
    }
    for rows in out.values_mut() {
        rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        rows.truncate(8);
    }
    out
}

/// Lines that teach the model: frontmatter and fenced code are
/// skipped, inline code spans and link destinations are blanked.
fn prose_lines(source: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut lines = source.lines().peekable();
    if lines.peek().is_some_and(|line| line.trim_end() == "---") {
        lines.next();
        for line in lines.by_ref() {
            if matches!(line.trim_end(), "---" | "...") {
                break;
            }
        }
    }
    let mut fence: Option<char> = None;
    for line in lines {
        let trimmed = line.trim_start();
        let fence_char = ['`', '~']
            .into_iter()
            .find(|&ch| trimmed.starts_with(&ch.to_string().repeat(3)));
        if let Some(ch) = fence_char {
            fence = if fence == Some(ch) { None } else { Some(ch) };
            continue;
        }
        if fence.is_some() {
            continue;
        }
        out.push(blank_non_prose(line));
    }
    out
}

/// Blank inline code, wikilink targets and URLs so their words
/// never enter the vocabulary or n-grams. Display text stays.
fn blank_non_prose(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    let mut in_code = false;
    while let Some(ch) = chars.next() {
        match ch {
            '`' => {
                in_code = !in_code;
                out.push(' ');
            }
            _ if in_code => out.push(' '),
            '[' if chars.peek() == Some(&'[') => {
                // Wikilink: keep the display text after `|`, else
                // the target's words are still note names — keep
                // them, they are vocabulary the user types.
                out.push_str("[[");
                chars.next();
            }
            ']' if chars.peek() == Some(&'(') => {
                // Link destination: blank to the closing paren.
                out.push_str("] ");
                chars.next();
                for ch in chars.by_ref() {
                    out.push(' ');
                    if ch == ')' {
                        break;
                    }
                }
            }
            _ => out.push(ch),
        }
    }
    // Bare URLs: blank the token.
    out.split_whitespace()
        .map(|token| {
            if token.contains("://") || token.starts_with("www.") {
                " "
            } else {
                token
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn heading_text(line: &str) -> Option<&str> {
    let hashes = line.chars().take_while(|&ch| ch == '#').count();
    if (1..=6).contains(&hashes) && line[hashes..].starts_with(' ') {
        Some(line[hashes..].trim())
    } else {
        None
    }
}

/// `#tag` names on a line (not headings, not `a#b`).
fn tags_in_line(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    for (at, ch) in line.char_indices() {
        if ch != '#' {
            continue;
        }
        let before_ok = at == 0 || bytes[at - 1].is_ascii_whitespace() || bytes[at - 1] == b'(';
        let rest = &line[at + 1..];
        let tag: String = rest
            .chars()
            .take_while(|ch| ch.is_alphanumeric() || matches!(ch, '/' | '-' | '_'))
            .collect();
        if before_ok
            && tag.chars().next().is_some_and(|ch| ch.is_alphabetic())
            && tag.chars().count() >= 2
        {
            out.push(tag.to_lowercase());
        }
    }
    out
}

enum Token {
    Word(String),
    Break,
}

fn tokens(line: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut Vec<Token>| {
        let trimmed = word.trim_matches(['-', '\'']);
        if !trimmed.is_empty() {
            out.push(Token::Word(trimmed.to_lowercase()));
        }
        word.clear();
    };
    for ch in line.chars() {
        if ch.is_alphabetic() || ch == '\'' || ch == '-' {
            word.push(ch);
        } else {
            flush(&mut word, &mut out);
            if matches!(ch, '.' | '!' | '?' | ';' | ':') {
                out.push(Token::Break);
            }
        }
    }
    flush(&mut word, &mut out);
    out
}

fn capitalise(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// Case the candidate the way the typed prefix is cased:
/// `sep` → `separate`, `Sep` → `Separate`, `SEP` → `SEPARATE`.
/// A sentence-start prefix with no case signal yet (next-word)
/// capitalises.
fn apply_case(prefix: &str, word: &str, sentence_start: bool) -> String {
    let letters: Vec<char> = prefix.chars().filter(|ch| ch.is_alphabetic()).collect();
    if !letters.is_empty() && letters.iter().all(|ch| ch.is_uppercase()) && letters.len() > 1 {
        return word.to_uppercase();
    }
    if letters.first().is_some_and(|ch| ch.is_uppercase()) || (letters.is_empty() && sentence_start)
    {
        return capitalise(word);
    }
    word.to_string()
}

/// Damerau–Levenshtein distance, early-out above `max`.
pub fn damerau(a: &str, b: &str, max: usize) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.len().abs_diff(b.len()) > max {
        return max + 1;
    }
    let mut prev2: Vec<usize> = (0..=b.len()).collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut row = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            row[j] = (prev[j] + 1).min(row[j - 1] + 1).min(prev[j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                row[j] = row[j].min(prev2[j - 2] + 1);
            }
        }
        if row.iter().min().copied().unwrap_or(0) > max {
            return max + 1;
        }
        prev2 = prev;
        prev = row;
    }
    prev[b.len()]
}
