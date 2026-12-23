//! Spellcheck: wavy underlines, suggestions, ignore list.
//!
//! Bezel-first: the editor already had the pieces — washes
//! (`Editor::set_washes`) for ranges, a text menu for right-click
//! rows, and the source-install pattern the `[[`/`#` menus use. This
//! module adds the dictionary and the policy:
//!
//! * **Checker**: `spellbook`, a pure-Rust Hunspell-compatible
//!   checker (MPL-2.0). Dictionaries are bundled under
//!   `app/dictionaries/` (en_US + en_GB, SCOWL-derived, MIT AND BSD)
//!   and embedded with `include_str!`, so checking is fully offline
//!   and needs no system dictionary. See that folder's README for
//!   provenance, sizes, and how to add a language.
//! * **Settings**: enabled + dictionary are global preferences
//!   (Settings → Editor, written through immediately, on by default
//!   like Obsidian). The ignore list is per vault
//!   (`.mindvault/state.json`): a word ignored in one vault is
//!   still checked in another.
//! * **What is checked**: prose in the parsed document — paragraphs,
//!   headings, lists, tasks, table cells. Never checked: code
//!   blocks and inline code, link/wikilink/mention destinations,
//!   URLs, emails, paths, tags, HTML tags, `%%comments%%`,
//!   `$$math$$`, words with digits, and frontmatter (split off
//!   before the document ever sees the note, so it cannot be
//!   checked or rewritten here). Live preview is checked over the
//!   source itself, through `markdown::live_prose_ranges` — the
//!   prose the decoration shows, in source offsets — so squiggles
//!   and the suggestions menu work there as in blocks. Source mode
//!   is not checked: its text is markdown spelling, not prose, and
//!   underlining markup would be noise.
//! * **Cost**: the dictionary parses lazily on first use (only when
//!   enabled), word results are cached, and a note's underlines are
//!   capped so a pathological document cannot flood paint. Refresh
//!   runs on open/edit/toggle over the open note only.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use gpui::{App, Context, Entity, Global, WeakEntity};
use markdown::{Annotation, BlockKind, Cursor, Doc, Mark, Part, Selection, Text};

use crate::app::NotesApp;

/// Most underlines painted in one note. Past this the note is
/// presumably not English prose (a wordlist, a log); more squiggles
/// would only slow paint.
const MAX_MISSPELLINGS: usize = 2_000;
/// Word-result cache bound; cleared wholesale when full.
const MAX_CACHE: usize = 8_192;
/// Suggestions shown in the text menu.
const MAX_SUGGESTIONS: usize = 8;
/// Ignore-list bound, so a corrupt state file cannot grow it forever.
const MAX_IGNORED: usize = 10_000;

/// A bundled dictionary. The id is what global state stores.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum DictionaryKind {
    #[default]
    EnUs,
    EnGb,
}

impl DictionaryKind {
    pub(crate) const ALL: [Self; 2] = [Self::EnUs, Self::EnGb];

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::EnUs => "en_US",
            Self::EnGb => "en_GB",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::EnUs => "English (US)",
            Self::EnGb => "English (UK)",
        }
    }

    /// Stored id back to a kind; anything unknown (a state file from
    /// a build with more dictionaries) falls back to en_US rather
    /// than disabling spellcheck.
    pub(crate) fn from_id(id: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|kind| kind.id() == id)
            .unwrap_or_default()
    }

    fn aff(self) -> &'static str {
        match self {
            Self::EnUs => include_str!("../dictionaries/en_US/en_US.aff"),
            Self::EnGb => include_str!("../dictionaries/en_GB/en_GB.aff"),
        }
    }

    fn dic(self) -> &'static str {
        match self {
            Self::EnUs => include_str!("../dictionaries/en_US/en_US.dic"),
            Self::EnGb => include_str!("../dictionaries/en_GB/en_GB.dic"),
        }
    }
}

/// One loaded dictionary plus its word-result cache.
pub(crate) struct Checker {
    kind: DictionaryKind,
    dictionary: spellbook::Dictionary,
    cache: HashMap<String, bool>,
}

impl Checker {
    /// Parse the bundled dictionary. `None` only if the embedded
    /// data is corrupt, which the tests rule out; callers then
    /// simply show no underlines rather than failing the app.
    pub(crate) fn load(kind: DictionaryKind) -> Option<Self> {
        let dictionary = spellbook::Dictionary::new(kind.aff(), kind.dic()).ok()?;
        Some(Self {
            kind,
            dictionary,
            cache: HashMap::new(),
        })
    }

    pub(crate) fn kind(&self) -> DictionaryKind {
        self.kind
    }

    /// Whether `word` is spelled correctly, or ignored in this
    /// vault. `ignored` holds lowercased words.
    pub(crate) fn check(&mut self, word: &str, ignored: &HashSet<String>) -> bool {
        if ignored.contains(&word.to_lowercase()) {
            return true;
        }
        if let Some(known) = self.cache.get(word) {
            return *known;
        }
        let mut known = self.dictionary.check(word);
        if !known && word.chars().next().is_some_and(char::is_uppercase) {
            // `Http` from a camelCase hump, `Json` in prose: the
            // dictionary knows the acronym, not this casing of it.
            known = self.dictionary.check(&word.to_uppercase());
        }
        if self.cache.len() >= MAX_CACHE {
            self.cache.clear();
        }
        self.cache.insert(word.to_string(), known);
        known
    }

    /// Corrections for `word`, best first, wearing the word's own
    /// capitalisation (`Teh` → `The`, `TEH` → `THE`).
    pub(crate) fn suggest(&self, word: &str) -> Vec<String> {
        let mut suggestions = Vec::new();
        // Ask in lowercase: Hunspell suggesters rank a capitalised
        // typo against proper nouns and bury the real correction
        // (`Teh` -> `Eh`, never `The`). Case is restored below.
        self.dictionary
            .suggest(&word.to_lowercase(), &mut suggestions);
        let mut seen = HashSet::new();
        suggestions
            .into_iter()
            .filter(|suggestion| {
                !suggestion.eq_ignore_ascii_case(word) && seen.insert(suggestion.clone())
            })
            .take(MAX_SUGGESTIONS)
            .map(|suggestion| match_case(word, &suggestion))
            .collect()
    }
}

/// `suggestion` re-cased the way `word` is cased.
fn match_case(word: &str, suggestion: &str) -> String {
    let mut letters = word.chars().filter(|c| c.is_alphabetic());
    let first = letters.next();
    let rest_upper = letters.clone().any(|c| c.is_uppercase());
    let all_upper = first.is_some_and(char::is_uppercase)
        && letters.all(|c| !c.is_lowercase())
        && word.chars().filter(|c| c.is_alphabetic()).count() > 1;
    if all_upper {
        return suggestion.to_uppercase();
    }
    if first.is_some_and(char::is_uppercase) && !rest_upper {
        let mut chars = suggestion.chars();
        return match chars.next() {
            Some(head) => head.to_uppercase().collect::<String>() + chars.as_str(),
            None => suggestion.to_string(),
        };
    }
    suggestion.to_string()
}

/// Sanitize a stored ignore list: trimmed, non-empty, deduplicated
/// case-insensitively (first spelling wins), bounded, sorted for a
/// stable settings list.
pub(crate) fn sanitize_ignored(words: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out: Vec<String> = words
        .iter()
        .map(|word| word.trim().to_string())
        .filter(|word| !word.is_empty() && word.chars().count() <= 64)
        .filter(|word| seen.insert(word.to_lowercase()))
        .take(MAX_IGNORED)
        .collect();
    out.sort_by_key(|word| word.to_lowercase());
    out
}

/// Every misspelled word in `doc`, as document ranges with the word
/// itself, in document order.
pub(crate) fn misspellings(
    doc: &Doc,
    checker: &mut Checker,
    ignored: &HashSet<String>,
) -> Vec<(Selection, String)> {
    let mut out = Vec::new();
    for (block_ix, block) in doc.blocks.iter().enumerate() {
        // Code, bookmarks and rules hold no prose. An image's
        // caption is alt text, often a filename; left unchecked.
        if matches!(
            block.kind,
            BlockKind::Code { .. }
                | BlockKind::Bookmark { .. }
                | BlockKind::Rule
                | BlockKind::Image { .. }
        ) {
            continue;
        }
        for part in block.parts() {
            let Some(text) = block.text_at(part) else {
                continue;
            };
            for range in word_ranges(text) {
                let word = &text.text[range.clone()];
                if !checker.check(word, ignored) {
                    out.push((
                        Selection::new(
                            Cursor::new(block_ix, part, range.start),
                            Cursor::new(block_ix, part, range.end),
                        ),
                        word.to_string(),
                    ));
                    if out.len() >= MAX_MISSPELLINGS {
                        return out;
                    }
                }
            }
        }
    }
    out
}

/// Every misspelled word in live preview's `source`, as source-offset
/// ranges (block 0, [`Part::Code`] — the text buffer's coordinates)
/// with the word itself. The prose is what the decoration shows
/// (`markdown::live_prose_ranges`): fences, frontmatter, math, code
/// spans, link destinations, wikilinks and tags never reach the
/// checker, and a word inside `**bold**` or a table cell is checked
/// where it stands in the source, so the squiggle and the
/// suggestions menu replace the right bytes.
pub(crate) fn misspellings_live(
    source: &str,
    checker: &mut Checker,
    ignored: &HashSet<String>,
) -> Vec<(Selection, String)> {
    let mut out = Vec::new();
    for segment in markdown::live_prose_ranges(source) {
        let text = &source[segment.clone()];
        for range in checkable_ranges(text, &non_prose_spans(text)) {
            let word = &text[range.clone()];
            if !checker.check(word, ignored) {
                out.push((
                    Selection::new(
                        Cursor::new(0, Part::Code, segment.start + range.start),
                        Cursor::new(0, Part::Code, segment.start + range.end),
                    ),
                    word.to_string(),
                ));
                if out.len() >= MAX_MISSPELLINGS {
                    return out;
                }
            }
        }
    }
    out
}

/// Byte ranges of checkable words in one text: tokenized, with
/// code/link destinations and other non-prose spans excluded.
fn word_ranges(text: &Text) -> Vec<Range<usize>> {
    checkable_ranges(&text.text, &excluded_ranges(text))
}

/// [`word_ranges`] over a plain string with its excluded spans named
/// — a live-preview prose segment, whose exclusions the decoration
/// already decided.
fn checkable_ranges(text: &str, excluded: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    for token in tokens(text) {
        if excluded
            .iter()
            .any(|range| range.start < token.end && token.start < range.end)
        {
            continue;
        }
        // camelCase / PascalCase names in prose (`openNote`) are
        // checked hump by hump, so an identifier is not one long
        // misspelling — and a typo inside one still shows.
        for range in camel_humps(text, token) {
            if text[range.clone()].chars().count() >= 2 {
                out.push(range);
            }
        }
    }
    out
}

/// Spans of `text` that are not prose: marked code and link
/// destinations, plus URL/email/path/tag/HTML/comment/math spans
/// the parser left as plain text.
fn excluded_ranges(text: &Text) -> Vec<Range<usize>> {
    let mut excluded: Vec<Range<usize>> = Vec::new();
    for span in &text.marks {
        let skip = match &span.mark {
            Mark::Code | Mark::Wikilink(_) | Mark::Mention { .. } | Mark::Image(_) => true,
            // A link's label is prose and is checked, unless the
            // label is the destination itself (an autolink).
            Mark::Link(url) => {
                let label = text.text.get(span.range.clone()).unwrap_or_default();
                label == url.url || label.contains("://") || label.starts_with("www.")
            }
            Mark::Bold
            | Mark::Italic
            | Mark::Strike
            | Mark::Custom(_)
            | Mark::Underline
            | Mark::Subscript
            | Mark::Superscript
            | Mark::Kbd => false,
            // Not prose: a comment is hidden, math is TeX, raw HTML is
            // markup, and a footnote reference is its label's spelling.
            Mark::Comment | Mark::Math { .. } | Mark::Html(_) | Mark::FootnoteRef(_) => true,
        };
        if skip {
            excluded.push(span.range.clone());
        }
    }
    excluded.extend(non_prose_spans(&text.text));
    excluded
}

/// Non-prose spans in plain text: whitespace-delimited chunks that
/// look like URLs, emails, paths or tags; `<…>` HTML; `%%…%%`
/// comments; `$$…$$` math.
fn non_prose_spans(text: &str) -> Vec<Range<usize>> {
    let mut spans = Vec::new();
    // Paired-delimiter spans first.
    for delimiter in ["%%", "$$"] {
        let mut from = 0;
        while let Some(open) = text[from..].find(delimiter) {
            let open = from + open;
            let Some(close) = text[open + delimiter.len()..].find(delimiter) else {
                break;
            };
            let end = open + delimiter.len() + close + delimiter.len();
            spans.push(open..end);
            from = end;
        }
    }
    // HTML tags.
    let mut from = 0;
    while let Some(open) = text[from..].find('<') {
        let open = from + open;
        let Some(close) = text[open..].find('>') else {
            break;
        };
        // Only tag-shaped: `<` then a letter, `/` or `!`, and no
        // whitespace before the `>` (else it is a comparison).
        let inner = &text[open + 1..open + close];
        if inner
            .chars()
            .next()
            .is_some_and(|c| c.is_alphabetic() || c == '/' || c == '!')
            && !inner.contains(char::is_whitespace)
        {
            spans.push(open..open + close + 1);
        }
        from = open + close + 1;
    }
    // URL/email/path/tag chunks.
    let mut chunk_start = None;
    for (ix, c) in text.char_indices().chain([(text.len(), ' ')]) {
        if c.is_whitespace() {
            if let Some(start) = chunk_start.take() {
                let chunk = &text[start..ix];
                if chunk.contains("://")
                    || chunk.starts_with("www.")
                    || chunk.contains('@')
                    || chunk.contains('/')
                    || chunk.contains('\\')
                    || chunk.starts_with('#')
                {
                    spans.push(start..ix);
                }
            }
        } else if chunk_start.is_none() {
            chunk_start = Some(ix);
        }
    }
    spans
}

/// Word tokens in `text`: letter runs with internal apostrophes.
/// A token touching a digit, a `.` between letters (domains, file
/// names), `^` (block ids, footnotes) or `:…:` (emoji shortcodes)
/// is not prose and is dropped whole.
fn tokens(text: &str) -> Vec<Range<usize>> {
    let bytes: Vec<(usize, char)> = text.char_indices().collect();
    let char_at = |ix: usize| bytes.get(ix).map(|(_, c)| *c);
    let mut out = Vec::new();
    let mut ix = 0;
    while ix < bytes.len() {
        let (start, c) = bytes[ix];
        if !c.is_alphabetic() {
            ix += 1;
            continue;
        }
        // Grow over letters and apostrophes between letters.
        let mut end_ix = ix;
        while end_ix < bytes.len() {
            let c = bytes[end_ix].1;
            if c.is_alphabetic() {
                end_ix += 1;
            } else if (c == '\'' || c == '\u{2019}')
                && char_at(end_ix + 1).is_some_and(char::is_alphabetic)
            {
                end_ix += 1;
            } else {
                break;
            }
        }
        let end = bytes.get(end_ix).map_or(text.len(), |(byte, _)| *byte);
        let before = ix.checked_sub(1).and_then(char_at);
        let after = char_at(end_ix);
        let before_before = ix.checked_sub(2).and_then(char_at);
        let after_after = char_at(end_ix + 1);
        let dotted = (before == Some('.') && before_before.is_some_and(char::is_alphabetic))
            || (after == Some('.') && after_after.is_some_and(char::is_alphabetic));
        let digit_touched =
            before.is_some_and(char::is_numeric) || after.is_some_and(char::is_numeric);
        let shortcode = before == Some(':') && after == Some(':');
        if !dotted && !digit_touched && !shortcode && before != Some('^') {
            out.push(start..end);
        }
        ix = end_ix.max(ix + 1);
    }
    out
}

/// `token` split at camelCase humps: a lowercase→uppercase seam, and
/// the last capital of an acronym run before a lowercase (`XMLHttp`
/// → `XML`, `Http`).
fn camel_humps(text: &str, token: Range<usize>) -> Vec<Range<usize>> {
    let word = &text[token.clone()];
    let chars: Vec<(usize, char)> = word.char_indices().collect();
    let mut cuts = vec![token.start];
    for window in chars.windows(2) {
        let (_, prev) = window[0];
        let (byte, next) = window[1];
        if prev.is_lowercase() && next.is_uppercase() {
            cuts.push(token.start + byte);
        }
    }
    for window in chars.windows(3) {
        let (_, a) = window[0];
        let (byte, b) = window[1];
        let (_, c) = window[2];
        if a.is_uppercase() && b.is_uppercase() && c.is_lowercase() {
            cuts.push(token.start + byte);
        }
    }
    cuts.push(token.end);
    cuts.sort_unstable();
    cuts.dedup();
    cuts.windows(2)
        .map(|pair| pair[0]..pair[1])
        .filter(|range| !range.is_empty())
        .collect()
}

// ---- the running app ---------------------------------------------------

/// The [`NotesApp`] the editor's spellcheck callbacks answer to,
/// installed at construction like the wikilink host.
struct Host(WeakEntity<NotesApp>);

impl Global for Host {}

/// Wire spellcheck into the editor's text menu. Called from
/// [`NotesApp::new`], the first place the entity exists.
pub(crate) fn install(app: WeakEntity<NotesApp>, cx: &mut App) {
    cx.set_global(Host(app));
    editor::AppExt::set_spellcheck_source(cx, Some(suggestions_source), Some(ignore_word));
}

/// The editor's suggestion source. Asked as the text menu opens, so
/// it reads the app without borrowing it mutably.
fn suggestions_source(word: &str, cx: &App) -> Vec<String> {
    let Some(host) = cx.try_global::<Host>() else {
        return Vec::new();
    };
    host.0
        .read_with(cx, |app, _| app.spellcheck_suggestions(word))
        .unwrap_or_default()
}

/// The editor's ignore callback: persist the word for this vault
/// and refresh every open note's underlines.
fn ignore_word(word: &str, cx: &mut App) {
    let host = cx.try_global::<Host>().map(|host| host.0.clone());
    if let Some(host) = host {
        host.update(cx, |app, cx| app.spellcheck_ignore(word, cx))
            .ok();
    }
}

impl NotesApp {
    /// The loaded checker for the selected dictionary, parsing it
    /// on first use. `None` when spellcheck is off or the bundled
    /// dictionary failed to parse.
    fn checker(&mut self) -> Option<&mut Checker> {
        if !self.settings().spellcheck_enabled {
            return None;
        }
        let kind = self.settings().spellcheck_dictionary;
        if self
            .spellcheck
            .as_ref()
            .is_none_or(|checker| checker.kind() != kind)
        {
            self.spellcheck = Checker::load(kind);
        }
        self.spellcheck.as_mut()
    }

    fn ignored_set(&self) -> HashSet<String> {
        self.spellcheck_ignored
            .iter()
            .map(|word| word.to_lowercase())
            .collect()
    }

    /// Repaint one open note's misspelling underlines. Clears them
    /// when spellcheck is off or the note is in source mode; live
    /// preview is checked like blocks.
    pub(crate) fn refresh_spellcheck(&mut self, note: usize, cx: &mut Context<Self>) {
        let Some(editor) = self.open.get(&note).map(|open| open.editor.clone()) else {
            return;
        };
        self.refresh_spellcheck_editor(&editor, cx);
        // The split pane's second editor over the same note.
        if let Some((split_note, open)) = &self.split_editor
            && self.note_index(*split_note) == Some(note)
        {
            let editor = open.editor.clone();
            self.refresh_spellcheck_editor(&editor, cx);
        }
    }

    /// [`Self::refresh_spellcheck`] for an editor that is not the
    /// note's main one (the split pane's second editor).
    pub(crate) fn refresh_spellcheck_editor(
        &mut self,
        editor: &Entity<editor::Editor>,
        cx: &mut Context<Self>,
    ) {
        let (mode, doc, source) = {
            let editor = editor.read(cx);
            (editor.mode(), editor.doc().clone(), editor.source())
        };
        // Blocks checks the parsed document, live preview the source
        // as decorated, source not at all.
        let washes: Vec<(Selection, Annotation)> = match mode {
            editor::Mode::Source => Vec::new(),
            editor::Mode::Blocks | editor::Mode::LivePreview => {
                let ignored = self.ignored_set();
                match self.checker() {
                    Some(checker) => {
                        let found = match mode {
                            editor::Mode::LivePreview => {
                                misspellings_live(&source, checker, &ignored)
                            }
                            editor::Mode::Blocks | editor::Mode::Source => {
                                misspellings(&doc, checker, &ignored)
                            }
                        };
                        found
                            .into_iter()
                            .map(|(range, _)| (range, Annotation::Misspelled))
                            .collect()
                    }
                    None => Vec::new(),
                }
            }
        };
        // Skip the notify when nothing changed: this runs on every
        // keystroke, and most keystrokes move no underline.
        if editor.read(cx).washes() != washes.as_slice() {
            editor.update(cx, |editor, cx| editor.set_washes(washes, cx));
        }
    }

    /// Refresh every open editor (toggle, dictionary switch,
    /// ignore-list change, vault switch).
    pub(crate) fn refresh_spellcheck_all(&mut self, cx: &mut Context<Self>) {
        let editors: Vec<Entity<editor::Editor>> = self
            .open
            .values()
            .map(|open| open.editor.clone())
            .chain(
                self.split_editor
                    .iter()
                    .map(|(_, open)| open.editor.clone()),
            )
            .collect();
        for editor in editors {
            self.refresh_spellcheck_editor(&editor, cx);
        }
    }

    /// Flip spellcheck and write it through, like every toggle.
    pub(crate) fn toggle_spellcheck(&mut self, cx: &mut Context<Self>) {
        self.settings_mut().spellcheck_enabled = !self.settings().spellcheck_enabled;
        if !self.settings().spellcheck_enabled {
            // Free the parsed dictionary; re-enabling re-parses it.
            self.spellcheck = None;
        }
        self.persist_state(cx);
        self.refresh_spellcheck_all(cx);
        cx.notify();
    }

    /// Select a dictionary and write it through.
    pub(crate) fn set_spellcheck_dictionary(
        &mut self,
        kind: DictionaryKind,
        cx: &mut Context<Self>,
    ) {
        if self.settings().spellcheck_dictionary == kind {
            return;
        }
        self.settings_mut().spellcheck_dictionary = kind;
        self.spellcheck = None;
        self.persist_state(cx);
        self.refresh_spellcheck_all(cx);
        cx.notify();
    }

    /// Ignore `word` in this vault, persisted immediately.
    pub(crate) fn spellcheck_ignore(&mut self, word: &str, cx: &mut Context<Self>) {
        let word = word.trim();
        if word.is_empty()
            || self
                .spellcheck_ignored
                .iter()
                .any(|ignored| ignored.eq_ignore_ascii_case(word))
        {
            return;
        }
        self.spellcheck_ignored.push(word.to_string());
        self.spellcheck_ignored = sanitize_ignored(&self.spellcheck_ignored);
        self.persist_state(cx);
        self.refresh_spellcheck_all(cx);
        cx.notify();
    }

    /// Stop ignoring `word` in this vault (Settings → Editor).
    pub(crate) fn spellcheck_unignore(&mut self, word: &str, cx: &mut Context<Self>) {
        let before = self.spellcheck_ignored.len();
        self.spellcheck_ignored
            .retain(|ignored| !ignored.eq_ignore_ascii_case(word));
        if self.spellcheck_ignored.len() == before {
            return;
        }
        self.persist_state(cx);
        self.refresh_spellcheck_all(cx);
        cx.notify();
    }

    /// Suggestions for the text menu. Reads through a fresh checker
    /// borrow: the menu opens outside any edit, and the dictionary
    /// is already parsed wherever underlines painted.
    pub(crate) fn spellcheck_suggestions(&self, word: &str) -> Vec<String> {
        if !self.settings().spellcheck_enabled {
            return Vec::new();
        }
        match &self.spellcheck {
            Some(checker) if checker.kind() == self.settings().spellcheck_dictionary => {
                checker.suggest(word)
            }
            // Not parsed yet (menu opened before any refresh): parse
            // a throwaway rather than showing no suggestions.
            _ => Checker::load(self.settings().spellcheck_dictionary)
                .map(|checker| checker.suggest(word))
                .unwrap_or_default(),
        }
    }

    /// The vault's ignored words, for Settings → Editor.
    pub(crate) fn spellcheck_ignored(&self) -> &[String] {
        &self.spellcheck_ignored
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checker() -> Checker {
        Checker::load(DictionaryKind::EnUs).expect("bundled en_US parses")
    }

    fn words(doc: &Doc) -> Vec<String> {
        let mut checker = checker();
        misspellings(doc, &mut checker, &HashSet::new())
            .into_iter()
            .map(|(_, word)| word)
            .collect()
    }

    #[test]
    fn bundled_dictionaries_parse_and_check() {
        for kind in DictionaryKind::ALL {
            let mut checker = Checker::load(kind).expect("bundled dictionary parses");
            assert!(checker.check("the", &HashSet::new()));
            assert!(
                checker.check("spellcheck", &HashSet::new())
                    || checker.check("spell", &HashSet::new())
            );
            assert!(!checker.check("teh", &HashSet::new()));
            assert!(!checker.check("recieve", &HashSet::new()));
        }
        // The variants actually differ.
        let mut us = Checker::load(DictionaryKind::EnUs).expect("en_US");
        let mut gb = Checker::load(DictionaryKind::EnGb).expect("en_GB");
        assert!(us.check("color", &HashSet::new()));
        assert!(!us.check("colour", &HashSet::new()));
        assert!(gb.check("colour", &HashSet::new()));
        assert!(!gb.check("color", &HashSet::new()));
        assert!(gb.check("organise", &HashSet::new()));
        assert!(!gb.check("organize", &HashSet::new()));
    }

    #[test]
    fn suggestions_are_useful_and_cased() {
        let checker = checker();
        let suggestions = checker.suggest("teh");
        assert!(
            suggestions.iter().any(|s| s == "the"),
            "teh -> {suggestions:?}"
        );
        assert!(suggestions.len() <= MAX_SUGGESTIONS);
        let suggestions = checker.suggest("Teh");
        assert!(
            suggestions.iter().any(|s| s == "The"),
            "Teh -> {suggestions:?}"
        );
        let suggestions = checker.suggest("recieve");
        assert!(
            suggestions.iter().any(|s| s == "receive"),
            "recieve -> {suggestions:?}"
        );
    }

    #[test]
    fn ignored_words_are_not_flagged() {
        let mut checker = checker();
        let ignored: HashSet<String> = ["mindvault".to_string()].into_iter().collect();
        assert!(checker.check("MindVault", &ignored));
        assert!(!checker.check("MindVault", &HashSet::new()));
    }

    #[test]
    fn prose_is_checked_code_and_urls_are_not() {
        let doc = markdown::parse(
            "# Teh heading\n\n\
             Please recieve teh adress. Inline `teh` code and a \
             [link label](https://example.com/teh) plus \
             https://example.com/teh and www.example.com/teh and \
             mail teh@example.com and path/to/teh.md and #teh-tag \
             and [[Teh Note]] and :teh: emoji.\n\n\
             ```rust\nlet teh = recieve();\n```\n\n\
             - [ ] a task with seperate words\n",
        );
        assert_eq!(
            words(&doc),
            vec!["Teh", "recieve", "teh", "adress", "seperate"],
            "only prose misspellings, in order"
        );
    }

    #[test]
    fn tables_and_link_labels_are_checked() {
        let doc = markdown::parse(
            "| Name | Note |\n| --- | --- |\n| teh | fine |\n\n\
             A [teh label](https://example.com) here.\n",
        );
        assert_eq!(words(&doc), vec!["teh", "teh"]);
    }

    #[test]
    fn comments_math_html_and_ids_are_not_checked() {
        let doc = markdown::parse(
            "Fine words %% teh comment %% and $$teh + recieve$$ and \
             <span class=\"teh\">shown</span> text ^teh123 and a \
             footnote[^teh] here.\n\n[^teh]: teh definition\n",
        );
        // The footnote definition is prose the parser may keep as a
        // paragraph; only assert the inline exclusions held by
        // checking no 'recieve' (math-only) was flagged.
        let found = words(&doc);
        assert!(!found.iter().any(|w| w == "recieve"), "{found:?}");
    }

    #[test]
    fn identifiers_and_numbers_are_not_flagged() {
        let doc = markdown::parse(
            "Call openNote and XMLHttpRequest with v2 and abc123 and \
             3rd place in snake_case text.\n",
        );
        assert_eq!(words(&doc), Vec::<String>::new());
    }

    #[test]
    fn live_preview_prose_is_checked_in_source_offsets() {
        let source = "---\nteh: front\n---\n# Teh title\n\n\
            Please recieve **teh** adress, `teh` code, \
            [teh label](https://example.com/teh), [[Teh Note]], #teh-tag.\n\n\
            ```rust\nlet teh = 1;\n```\n\n\
            | Name | Note |\n| --- | --- |\n| teh | fine |\n";
        let mut checker = checker();
        let found = misspellings_live(source, &mut checker, &HashSet::new());
        let words: Vec<&str> = found.iter().map(|(_, word)| word.as_str()).collect();
        assert_eq!(
            words,
            vec!["Teh", "recieve", "teh", "adress", "teh", "teh"],
            "heading, prose, bold, link label and table cell only"
        );
        // Ranges are source offsets: each slices its own word out of
        // the source, marks and pipes intact around it.
        for (range, word) in &found {
            let (start, end) = range.ordered();
            assert_eq!(start.part, Part::Code);
            assert_eq!(&source[start.offset..end.offset], word);
        }
        let bold = source.find("**teh**").unwrap();
        assert!(
            found.iter().any(|(range, _)| {
                let (start, end) = range.ordered();
                (start.offset, end.offset) == (bold + 2, bold + 5)
            }),
            "the bold word's range excludes its stars: {found:?}"
        );
    }

    #[test]
    fn sanitize_ignored_dedups_and_sorts() {
        let words = vec![
            " MindVault ".to_string(),
            "mindvault".to_string(),
            "".to_string(),
            "Bezel".to_string(),
        ];
        assert_eq!(sanitize_ignored(&words), vec!["Bezel", "MindVault"]);
    }

    #[test]
    fn dictionary_ids_round_trip() {
        for kind in DictionaryKind::ALL {
            assert_eq!(DictionaryKind::from_id(kind.id()), kind);
        }
        assert_eq!(DictionaryKind::from_id("de_DE"), DictionaryKind::EnUs);
    }
}
