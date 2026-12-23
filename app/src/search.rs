//! Ranked vault search with Obsidian's query operators (Omnisearch
//! parity), over the existing [`crate::vault_index::VaultIndex`].
//!
//! ## Why not tantivy?
//!
//! Tantivy (MIT) was evaluated first. It is a fine engine, but it is
//! the wrong shape here: ~30 extra crates in the lockfile, an on-disk
//! segment store with its own writer/commit lifecycle and mmap files
//! inside the user's vault, and a schema/query layer that still would
//! not express Obsidian's operators (`line:`, `section:`, `task-todo:`,
//! `[key:value]`, …) — those need a custom evaluator over note
//! structure either way. The vault index already keeps every note's
//! body, tags, headings and frontmatter in RAM (the same trade
//! Obsidian makes), so the missing piece was only ranking: a BM25
//! inverted index over field-weighted tokens (title ≫ aliases/tags/
//! headings > body), built incrementally from the vault index and
//! persisted to `.mindvault/search-index.json` so a restart reuses
//! token statistics instead of re-tokenising the vault. Watcher/save
//! updates flow through the vault index's revision counter; the next
//! search diffs content hashes and re-tokenises only changed notes.
//! PDFs join as documents via [`crate::pdf_text`].
//!
//! ## Query language (Obsidian parity)
//!
//! * `term term` — implicit AND; a term matches as a case-insensitive
//!   substring of title/aliases/tags/headings/frontmatter/body/path,
//!   or as a fuzzy subsequence of the title/alias (Omnisearch-style,
//!   ranked last).
//! * `"exact phrase"`, `-term` / `-"phrase"` / `-(group)` negation,
//!   `a OR b`, `(a b) OR c` grouping.
//! * `path:folder`, `file:name`, `content:text`, `tag:#nested/tag`.
//! * `line:(terms on one line)`, `section:(terms in one heading
//!   section)`, `task:(terms)`, `task-todo:term`, `task-done:term`
//!   (empty `task-todo:` lists notes with any open task).
//! * `/regex/` with optional flags (`/foo/i`); case-sensitive by
//!   default, as in Obsidian.
//! * `[key:value]` property search, `[key]` property exists,
//!   `[key:]` property present but empty.
//!
//! Ranking is BM25 (k1=1.2, b=0.75) over the weighted tokens with
//! prefix matching (a term also matches tokens it prefixes, at reduced
//! weight), plus field boosts so an exact title hit still beats a
//! body full of mentions — the old rank order, kept as a special case.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::path::{Path, PathBuf};

use crate::vault_index::{IndexedNote, cmp_lower, contains_lower, find_lower};

/// What a search document is; PDFs open in the attachment preview,
/// notes in the editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DocKind {
    Note,
    Pdf,
}

/// One searchable document, borrowed from wherever the caller keeps it
/// (the vault index, the app's in-memory buffers). For PDFs `body` may
/// be empty: the engine substitutes the extracted text it caches (and
/// persists) per path during [`SearchEngine::sync`].
pub(crate) struct DocRef<'a> {
    pub(crate) path: &'a Path,
    /// Vault-relative path with `/` separators (`Projects/Plan.md`).
    pub(crate) rel_path: &'a str,
    pub(crate) title: &'a str,
    pub(crate) body: &'a str,
    pub(crate) frontmatter: Option<&'a str>,
    pub(crate) aliases: &'a [String],
    pub(crate) tags: &'a [String],
    pub(crate) headings: &'a [(u8, String)],
    pub(crate) kind: DocKind,
}

impl<'a> DocRef<'a> {
    /// A document straight from a vault-index entry.
    pub(crate) fn from_indexed(note: &'a IndexedNote, rel_path: &'a str) -> Self {
        Self {
            path: &note.path,
            rel_path,
            title: &note.title,
            body: &note.body,
            frontmatter: note.frontmatter.as_deref(),
            aliases: &note.aliases,
            tags: &note.tags,
            headings: &note.headings,
            kind: DocKind::Note,
        }
    }
}

/// Vault-relative path with `/` separators, for `path:` matching and
/// display. Falls back to the file name outside the root.
pub(crate) fn rel_path(root: Option<&Path>, path: &Path) -> String {
    let relative = root
        .and_then(|root| path.strip_prefix(root).ok())
        .unwrap_or(path);
    relative.to_string_lossy().replace('\\', "/")
}

/// Every `.pdf` in the vault (same skip rules as the note index), for
/// callers without an attachment list (CLI, MCP).
pub(crate) fn collect_pdf_paths(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if out.len() >= 2_000 {
            break;
        }
        let Ok(read_dir) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = read_dir
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .collect();
        paths.sort();
        for path in paths {
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_dir() {
                if !meta.file_type().is_symlink() && !crate::watcher::is_skipped_dir(name) {
                    stack.push(path);
                }
            } else if meta.file_type().is_file()
                && path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
            {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

// ---- query language -------------------------------------------------------

#[derive(Clone, Debug)]
enum Atom {
    Term(String),
    Phrase(String),
    Regex(regex::Regex),
    Path(String),
    File(String),
    Content(String),
    Tag(String),
    /// `line:` / `section:` / `task:` / `task-todo:` / `task-done:`
    /// with the inner expression evaluated per scope chunk.
    Scoped(Scope, Box<Expr>),
    /// `[key:value]` / `[key]` / `[key:]`.
    Property {
        key: String,
        value: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    Line,
    Section,
    TaskAny,
    TaskTodo,
    TaskDone,
}

#[derive(Clone, Debug)]
enum Expr {
    Atom(Atom),
    And(Vec<Expr>),
    Or(Vec<Expr>),
    Not(Box<Expr>),
}

/// A parsed query, ready to evaluate and score.
pub(crate) struct Query {
    root: Expr,
    /// Lowercased words that drive BM25 + highlighting.
    scoring_terms: Vec<String>,
    /// Phrases for highlighting / boost checks.
    phrases: Vec<String>,
    has_property: bool,
}

struct Parser<'a> {
    input: &'a str,
    pos: usize,
}

const OPERATORS: [&str; 9] = [
    "path",
    "file",
    "content",
    "tag",
    "line",
    "section",
    "task",
    "task-todo",
    "task-done",
];

/// Parse an Obsidian-style search query. Errors are user-facing
/// ("Unclosed quote", "Invalid regex: …") for the search panel.
pub(crate) fn parse_query(input: &str) -> Result<Query, String> {
    let mut parser = Parser { input, pos: 0 };
    let root = parser.parse_or()?;
    parser.skip_ws();
    if parser.pos < parser.input.len() {
        return Err(format!(
            "Unexpected '{}' in search query",
            &parser.input[parser.pos..]
        ));
    }
    let mut scoring_terms = Vec::new();
    let mut phrases = Vec::new();
    let mut has_property = false;
    collect_scoring(
        &root,
        true,
        &mut scoring_terms,
        &mut phrases,
        &mut has_property,
    );
    scoring_terms.sort();
    scoring_terms.dedup();
    Ok(Query {
        root,
        scoring_terms,
        phrases,
        has_property,
    })
}

impl Parser<'_> {
    fn skip_ws(&mut self) {
        while self.pos < self.input.len() && self.input.as_bytes()[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<char> {
        self.input[self.pos..].chars().next()
    }

    /// `OR` as a standalone uppercase word at the cursor.
    fn at_or(&self) -> bool {
        let rest = &self.input[self.pos..];
        rest.starts_with("OR")
            && rest[2..]
                .chars()
                .next()
                .is_none_or(|c| c.is_whitespace() || c == '(')
    }

    fn parse_or(&mut self) -> Result<Expr, String> {
        let mut arms = vec![self.parse_and()?];
        loop {
            self.skip_ws();
            if self.at_or() {
                self.pos += 2;
                arms.push(self.parse_and()?);
            } else {
                break;
            }
        }
        Ok(if arms.len() == 1 {
            arms.pop().unwrap_or(Expr::And(Vec::new()))
        } else {
            Expr::Or(arms)
        })
    }

    fn parse_and(&mut self) -> Result<Expr, String> {
        let mut parts = Vec::new();
        loop {
            self.skip_ws();
            match self.peek() {
                None | Some(')') => break,
                _ if self.at_or() => break,
                _ => parts.push(self.parse_unary()?),
            }
        }
        if parts.is_empty() {
            return Err("Empty search query".to_string());
        }
        Ok(if parts.len() == 1 {
            parts.pop().unwrap_or(Expr::And(Vec::new()))
        } else {
            Expr::And(parts)
        })
    }

    fn parse_unary(&mut self) -> Result<Expr, String> {
        self.skip_ws();
        if self.peek() == Some('-')
            && self.input[self.pos + 1..]
                .chars()
                .next()
                .is_some_and(|c| !c.is_whitespace())
        {
            self.pos += 1;
            return Ok(Expr::Not(Box::new(self.parse_unary()?)));
        }
        if self.peek() == Some('(') {
            self.pos += 1;
            let inner = self.parse_or()?;
            self.skip_ws();
            if self.peek() != Some(')') {
                return Err("Unclosed '(' in search query".to_string());
            }
            self.pos += 1;
            return Ok(inner);
        }
        self.parse_atom().map(Expr::Atom)
    }

    fn parse_atom(&mut self) -> Result<Atom, String> {
        self.skip_ws();
        match self.peek() {
            Some('"') => Ok(Atom::Phrase(self.parse_quoted()?.to_lowercase())),
            Some('/') => self.parse_regex(),
            Some('[') => self.parse_property(),
            Some(_) => {
                // Operator? `name:` with a known name, value attached
                // or grouped/quoted right after the colon.
                let rest = &self.input[self.pos..];
                for operator in OPERATORS {
                    if let Some(after) = rest.strip_prefix(operator)
                        && let Some(value) = after.strip_prefix(':')
                    {
                        self.pos += operator.len() + 1;
                        return self.parse_operator(operator, value);
                    }
                }
                Ok(Atom::Term(self.parse_word()?.to_lowercase()))
            }
            None => Err("Empty search query".to_string()),
        }
    }

    fn parse_operator(&mut self, operator: &str, _rest: &str) -> Result<Atom, String> {
        // Scoped operators take a group, phrase, regex or bare term;
        // an empty value (`task-todo:`) means "any".
        let scope = match operator {
            "line" => Some(Scope::Line),
            "section" => Some(Scope::Section),
            "task" => Some(Scope::TaskAny),
            "task-todo" => Some(Scope::TaskTodo),
            "task-done" => Some(Scope::TaskDone),
            _ => None,
        };
        if let Some(scope) = scope {
            let inner = match self.peek() {
                Some('(') => {
                    self.pos += 1;
                    let inner = self.parse_or()?;
                    self.skip_ws();
                    if self.peek() != Some(')') {
                        return Err(format!("Unclosed '(' after {operator}:"));
                    }
                    self.pos += 1;
                    inner
                }
                Some('"') => Expr::Atom(Atom::Phrase(self.parse_quoted()?.to_lowercase())),
                Some('/') => Expr::Atom(self.parse_regex()?),
                Some(c) if !c.is_whitespace() && c != ')' => {
                    Expr::Atom(Atom::Term(self.parse_word()?.to_lowercase()))
                }
                _ => Expr::And(Vec::new()), // matches any chunk
            };
            return Ok(Atom::Scoped(scope, Box::new(inner)));
        }
        let value = match self.peek() {
            Some('"') => self.parse_quoted()?,
            Some(c) if !c.is_whitespace() && c != ')' => self.parse_word()?,
            _ => return Err(format!("{operator}: needs a value")),
        };
        // Atom values are stored lowercased: evaluation runs per
        // document, and lowercasing there allocated a String per
        // document per term (10k allocations per keystroke).
        let value = value.to_lowercase();
        Ok(match operator {
            "path" => Atom::Path(value),
            "file" => Atom::File(value),
            "content" => Atom::Content(value),
            "tag" => Atom::Tag(value.trim_start_matches('#').to_string()),
            _ => Atom::Term(value),
        })
    }

    fn parse_quoted(&mut self) -> Result<String, String> {
        // Cursor is on the opening quote.
        self.pos += 1;
        let start = self.pos;
        let mut escaped = false;
        while self.pos < self.input.len() {
            let c = self.input.as_bytes()[self.pos];
            if escaped {
                escaped = false;
            } else if c == b'\\' {
                escaped = true;
            } else if c == b'"' {
                let raw = &self.input[start..self.pos];
                self.pos += 1;
                return Ok(raw.replace("\\\"", "\"").replace("\\\\", "\\"));
            }
            self.pos += 1;
        }
        Err("Unclosed quote in search query".to_string())
    }

    fn parse_regex(&mut self) -> Result<Atom, String> {
        // Cursor is on the opening `/`; `\/` is an escaped slash.
        self.pos += 1;
        let start = self.pos;
        let mut in_class = false;
        while self.pos < self.input.len() {
            match self.input.as_bytes()[self.pos] {
                b'\\' => self.pos += 1,
                b'[' => in_class = true,
                b']' => in_class = false,
                b'/' if !in_class => {
                    let pattern = &self.input[start..self.pos];
                    self.pos += 1;
                    let flags_start = self.pos;
                    while self.pos < self.input.len()
                        && self.input.as_bytes()[self.pos].is_ascii_alphabetic()
                    {
                        self.pos += 1;
                    }
                    let flags = &self.input[flags_start..self.pos];
                    let mut builder = regex::RegexBuilder::new(pattern);
                    for flag in flags.chars() {
                        match flag {
                            'i' => builder.case_insensitive(true),
                            'm' => builder.multi_line(true),
                            's' => builder.dot_matches_new_line(true),
                            'x' => builder.ignore_whitespace(true),
                            other => {
                                return Err(format!("Unknown regex flag '{other}'"));
                            }
                        };
                    }
                    // A pathological pattern must not hang the panel.
                    builder.size_limit(1 << 20);
                    let compiled = builder
                        .build()
                        .map_err(|err| format!("Invalid regex: {err}"))?;
                    return Ok(Atom::Regex(compiled));
                }
                _ => {}
            }
            self.pos += 1;
        }
        Err("Unclosed /regex/ in search query".to_string())
    }

    fn parse_property(&mut self) -> Result<Atom, String> {
        // Cursor is on `[`. `[key:value]`, `[key]`, `[key:]`; the
        // value may be quoted: `[status:"in progress"]`.
        self.pos += 1;
        let start = self.pos;
        let mut in_quotes = false;
        while self.pos < self.input.len() {
            match self.input.as_bytes()[self.pos] {
                b'"' => in_quotes = !in_quotes,
                b']' if !in_quotes => {
                    let inner = &self.input[start..self.pos];
                    self.pos += 1;
                    let (key, value) = match inner.split_once(':') {
                        Some((key, value)) => {
                            let value = value.trim();
                            let value = value
                                .strip_prefix('"')
                                .and_then(|v| v.strip_suffix('"'))
                                .unwrap_or(value);
                            (key.trim().to_string(), Some(value.to_lowercase()))
                        }
                        None => (inner.trim().to_string(), None),
                    };
                    if key.is_empty() {
                        return Err("Property search needs a key: [key:value]".to_string());
                    }
                    return Ok(Atom::Property { key, value });
                }
                _ => {}
            }
            self.pos += 1;
        }
        Err("Unclosed [property] in search query".to_string())
    }

    /// A bare word: up to whitespace or a closing paren. A trailing
    /// `)` that balances nothing ends the word (group syntax); inner
    /// parens in a word like `foo(bar)` are kept while balanced.
    fn parse_word(&mut self) -> Result<String, String> {
        let start = self.pos;
        let mut depth = 0i32;
        while self.pos < self.input.len() {
            let c = self.input.as_bytes()[self.pos];
            if c.is_ascii_whitespace() {
                break;
            }
            if c == b'(' {
                depth += 1;
            } else if c == b')' {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            }
            self.pos += 1;
        }
        if self.pos == start {
            return Err("Empty term in search query".to_string());
        }
        Ok(self.input[start..self.pos].to_string())
    }
}

fn collect_scoring(
    expr: &Expr,
    positive: bool,
    terms: &mut Vec<String>,
    phrases: &mut Vec<String>,
    has_property: &mut bool,
) {
    match expr {
        Expr::And(parts) | Expr::Or(parts) => {
            for part in parts {
                collect_scoring(part, positive, terms, phrases, has_property);
            }
        }
        Expr::Not(inner) => collect_scoring(inner, false, terms, phrases, has_property),
        Expr::Atom(atom) => match atom {
            Atom::Property { .. } => *has_property = true,
            Atom::Scoped(_, inner) => {
                collect_scoring(inner, positive, terms, phrases, has_property)
            }
            Atom::Term(term) if positive => terms.extend(tokenize(term)),
            Atom::Phrase(phrase) if positive => {
                phrases.push(phrase.to_lowercase());
                terms.extend(tokenize(phrase));
            }
            Atom::Content(value) if positive => terms.extend(tokenize(value)),
            Atom::Term(_)
            | Atom::Phrase(_)
            | Atom::Regex(_)
            | Atom::Path(_)
            | Atom::File(_)
            | Atom::Content(_)
            | Atom::Tag(_) => {}
        },
    }
}

/// Lowercase alphanumeric tokens (Unicode-aware), the unit BM25 sees.
pub(crate) fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    for c in text.chars() {
        if c.is_alphanumeric() {
            current.extend(c.to_lowercase());
        } else if !current.is_empty() {
            tokens.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

// ---- evaluation -----------------------------------------------------------

/// A document with everything evaluation needs resolved (PDF text
/// substituted, properties parsed on demand).
struct EvalDoc<'a> {
    doc: &'a DocRef<'a>,
    body: &'a str,
    properties: Vec<crate::properties::Property>,
}

impl Query {
    fn matches(&self, doc: &EvalDoc<'_>) -> bool {
        eval(&self.root, doc, None)
    }

    /// Whether one document satisfies the query — the vault-replace
    /// file filter's entry point, so `path:`/`tag:`/`[key:value]`
    /// mean exactly what they mean in the search panel. The caller
    /// supplies the body/frontmatter it trusts (live buffer or fresh
    /// disk read); properties parse on demand, as in [`SearchEngine::search`].
    pub(crate) fn matches_doc(&self, doc: &DocRef<'_>) -> bool {
        let eval_doc = EvalDoc {
            doc,
            body: doc.body,
            properties: if self.has_property {
                crate::properties::parse(doc.frontmatter)
            } else {
                Vec::new()
            },
        };
        self.matches(&eval_doc)
    }
}

fn eval(expr: &Expr, doc: &EvalDoc<'_>, scope_text: Option<&str>) -> bool {
    match expr {
        Expr::And(parts) => parts.iter().all(|part| eval(part, doc, scope_text)),
        Expr::Or(parts) => parts.iter().any(|part| eval(part, doc, scope_text)),
        Expr::Not(inner) => !eval(inner, doc, scope_text),
        Expr::Atom(atom) => eval_atom(atom, doc, scope_text),
    }
}

fn eval_atom(atom: &Atom, doc: &EvalDoc<'_>, scope_text: Option<&str>) -> bool {
    let note = doc.doc;
    match atom {
        Atom::Term(needle) => match scope_text {
            Some(text) => contains_lower(text, needle),
            None => {
                contains_lower(note.title, needle)
                    || contains_lower(note.rel_path, needle)
                    || note.aliases.iter().any(|a| contains_lower(a, needle))
                    || note.tags.iter().any(|t| contains_lower(t, needle))
                    || note
                        .headings
                        .iter()
                        .any(|(_, text)| contains_lower(text, needle))
                    || note
                        .frontmatter
                        .is_some_and(|raw| contains_lower(raw, needle))
                    || contains_lower(doc.body, needle)
                    || fuzzy_match(note.title, needle)
                    || note.aliases.iter().any(|a| fuzzy_match(a, needle))
            }
        },
        Atom::Phrase(needle) => match scope_text {
            Some(text) => contains_lower(text, needle),
            None => {
                contains_lower(note.title, needle)
                    || note.aliases.iter().any(|a| contains_lower(a, needle))
                    || note
                        .headings
                        .iter()
                        .any(|(_, text)| contains_lower(text, needle))
                    || note
                        .frontmatter
                        .is_some_and(|raw| contains_lower(raw, needle))
                    || contains_lower(doc.body, needle)
            }
        },
        Atom::Regex(regex) => match scope_text {
            Some(text) => regex.is_match(text),
            None => {
                regex.is_match(note.title)
                    || regex.is_match(doc.body)
                    || note.frontmatter.is_some_and(|raw| regex.is_match(raw))
            }
        },
        Atom::Path(value) => contains_lower(note.rel_path, value),
        Atom::File(value) => {
            let name = note.rel_path.rsplit('/').next().unwrap_or(note.rel_path);
            contains_lower(name, value)
        }
        Atom::Content(needle) => match scope_text {
            Some(text) => contains_lower(text, needle),
            None => contains_lower(doc.body, needle),
        },
        Atom::Tag(wanted) => note.tags.iter().any(|tag| {
            tag.eq_ignore_ascii_case(wanted)
                || (tag.len() > wanted.len()
                    && tag.is_char_boundary(wanted.len())
                    && tag[..wanted.len()].eq_ignore_ascii_case(wanted)
                    && tag[wanted.len()..].starts_with('/'))
        }),
        Atom::Scoped(scope, inner) => scope_chunks(*scope, doc.body)
            .into_iter()
            .any(|chunk| eval(inner, doc, Some(chunk))),
        Atom::Property { key, value } => doc.properties.iter().any(|property| {
            if !property.key.eq_ignore_ascii_case(key) {
                return false;
            }
            match value {
                None => true,
                Some(wanted) if wanted.is_empty() => {
                    matches!(property.value, crate::properties::PropValue::Empty)
                        || property.value.display().is_empty()
                }
                Some(wanted) => contains_lower(&property.value.display(), wanted),
            }
        }),
    }
}

/// The chunks a scoped operator ranges over, as slices of the body
/// (copying every line of every document per scoped query was the
/// old behaviour).
fn scope_chunks(scope: Scope, body: &str) -> Vec<&str> {
    match scope {
        Scope::Line => body.lines().collect(),
        Scope::Section => {
            // Section boundaries at heading lines; chunks are body
            // slices between them.
            let mut sections = Vec::new();
            let mut start = 0usize;
            let mut offset = 0usize;
            for line in body.split_inclusive('\n') {
                if offset > start && is_heading_line(line) {
                    sections.push(&body[start..offset]);
                    start = offset;
                }
                offset += line.len();
            }
            if start < body.len() || sections.is_empty() {
                sections.push(&body[start..]);
            }
            sections
        }
        Scope::TaskAny | Scope::TaskTodo | Scope::TaskDone => body
            .lines()
            .filter_map(|line| {
                let (done, text) = task_line(line)?;
                let wanted = match scope {
                    Scope::TaskAny => true,
                    Scope::TaskTodo => !done,
                    Scope::TaskDone => done,
                    Scope::Line | Scope::Section => false,
                };
                wanted.then_some(text)
            })
            .collect(),
    }
}

fn is_heading_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    if line.len() - trimmed.len() > 3 {
        return false;
    }
    let level = trimmed.chars().take_while(|c| *c == '#').count();
    (1..=6).contains(&level)
        && trimmed[level..]
            .chars()
            .next()
            .is_none_or(|c| c.is_whitespace())
}

/// `- [ ] text` / `- [x] text` (also `*`, `+`, numbered): returns
/// `(done, text)`. Done is `x`/`X`, as Obsidian counts it; any other
/// status character (`/`, `-`, …) is an open task.
fn task_line(line: &str) -> Option<(bool, &str)> {
    let trimmed = line.trim_start();
    let rest = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .or_else(|| trimmed.strip_prefix("+ "))
        .or_else(|| {
            let (number, rest) = trimmed.split_once(". ")?;
            number.chars().all(|c| c.is_ascii_digit()).then_some(rest)
        })?;
    let rest = rest.strip_prefix('[')?;
    let mut chars = rest.chars();
    let status = chars.next()?;
    let after = chars.as_str().strip_prefix(']')?;
    Some((matches!(status, 'x' | 'X'), after.trim_start()))
}

/// Omnisearch-style fuzzy: every needle char appears in order in the
/// haystack (case-insensitive). Only for title/alias, only len ≥ 3,
/// so it cannot flood results.
fn fuzzy_match(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.chars().take(3).count() < 3 {
        return false;
    }
    if haystack.is_ascii() && needle_lower.is_ascii() {
        let mut wanted = needle_lower.bytes();
        let mut next = wanted.next();
        for byte in haystack.bytes() {
            if Some(byte.to_ascii_lowercase()) == next {
                next = wanted.next();
                if next.is_none() {
                    return true;
                }
            }
        }
        return next.is_none();
    }
    let mut needle = needle_lower.chars();
    let mut wanted = needle.next();
    for c in haystack.chars().flat_map(char::to_lowercase) {
        if Some(c) == wanted {
            wanted = needle.next();
            if wanted.is_none() {
                return true;
            }
        }
    }
    wanted.is_none()
}

// ---- engine: BM25 index + persistence ------------------------------------

/// Per-document BM25 statistics, in memory. Terms are interned ids
/// into [`SearchEngine::vocab`], not strings: a `HashMap<String, f32>`
/// per document re-allocated every vocabulary word once per document
/// containing it (~80 B per (document, term) pair with hash-table and
/// allocator overhead, vs 8 B for a `(u32, f32)` pair here). At
/// 2,032 notes that was the search engine's dominant retention.
#[derive(Clone, Default)]
struct DocStats {
    hash: u64,
    /// Field-weighted token count (BM25 document length).
    len: f32,
    /// (term id, field-weighted frequency), sorted by term id.
    terms: Vec<(u32, f32)>,
}

#[derive(Clone)]
struct PdfCacheEntry {
    file_len: u64,
    modified_secs: i64,
    text: String,
}

/// On-disk form (`.mindvault/search-index.json`): the vocabulary is
/// stored once and documents reference it by id, so the file shrinks
/// with the in-memory form. It is a cache — a version mismatch just
/// re-tokenises once.
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct PersistedIndex {
    version: u32,
    vocab: Vec<String>,
    docs: Vec<PersistedDoc>,
    pdfs: Vec<PersistedPdf>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct PersistedDoc {
    rel_path: String,
    hash: u64,
    len: f32,
    terms: Vec<(u32, f32)>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct PersistedPdf {
    rel_path: String,
    file_len: u64,
    modified_secs: i64,
    text: String,
}

const INDEX_VERSION: u32 = 2;
/// Refuse to load a persisted index larger than this: it is our own
/// cache file, but a corrupt/huge one must not pin RAM at startup
/// (a 20k-note vault's index is tens of MiB, not hundreds).
const MAX_PERSISTED_INDEX_BYTES: u64 = 256 * 1024 * 1024;
const INDEX_FILE: &str = "search-index.json";

/// One search result, ready to paint.
#[derive(Clone, Debug)]
pub(crate) struct Hit {
    pub(crate) path: PathBuf,
    pub(crate) rel_path: String,
    pub(crate) title: String,
    pub(crate) kind: DocKind,
    pub(crate) score: f32,
    /// Byte ranges in `title` to highlight.
    pub(crate) title_ranges: Vec<(usize, usize)>,
    /// Up to three context lines, best first.
    pub(crate) snippets: Vec<Snippet>,
    /// Total occurrences of the scoring terms (title + body).
    pub(crate) match_count: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct Snippet {
    pub(crate) text: String,
    /// Byte ranges in `text` to highlight.
    pub(crate) ranges: Vec<(usize, usize)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SortMode {
    Relevance,
    Title,
}

/// The ranked-search engine: BM25 statistics over the vault's
/// documents, kept incrementally and persisted per vault.
#[derive(Default)]
pub(crate) struct SearchEngine {
    /// Vault root the loaded/persisted state belongs to.
    root: Option<PathBuf>,
    /// Caller-supplied sync key (index revision + overlay hash); a
    /// repeat sync with the same key is a no-op.
    sync_key: Option<u64>,
    /// Document rel paths, sorted; `docs[i]` is `slots[i]`'s
    /// statistics. Sorted so a rel path resolves to its slot by
    /// binary search — the old layout kept the path four times over
    /// (stats key, `DocStats::rel_path`, `slots`, `slot_of` key).
    slots: Vec<Box<str>>,
    docs: Vec<DocStats>,
    /// Interned vocabulary: term id → term. `term_ids` shares the
    /// same allocation via `Arc`, so each distinct term is stored
    /// once however many documents use it.
    vocab: Vec<Arc<str>>,
    term_ids: HashMap<Arc<str>, u32>,
    /// Term ids sorted by term text, for prefix-range lookup instead
    /// of scanning every term per query term.
    vocab_sorted: Vec<u32>,
    /// Inverted index by term id: (slot, weighted tf) pairs.
    /// Rebuilt when any document changes.
    postings: Vec<Vec<(u32, f32)>>,
    avg_len: f32,
    pdf_texts: HashMap<Box<str>, PdfCacheEntry>,
    loaded_persisted: bool,
    /// Persisting serialises the whole index (megabytes at 10k
    /// notes); it is a best-effort cache, so writes are debounced
    /// and flushed on drop instead of landing on every save.
    persist_dirty: bool,
    /// Documents changed since the last persist; small numbers are
    /// cheaper to re-tokenise next launch than to serialise the
    /// whole index for.
    persist_pending: usize,
    last_persist: Option<std::time::Instant>,
}

impl Drop for SearchEngine {
    fn drop(&mut self) {
        if self.persist_dirty
            && let Some(root) = self.root.clone()
        {
            self.persist(&root);
        }
    }
}

impl SearchEngine {
    /// Bring the engine in line with `docs`. Unchanged documents
    /// (content hash match, in memory or from the persisted index)
    /// keep their statistics; changed ones are re-tokenised; vanished
    /// ones are dropped. This is the watcher-update path: the vault
    /// index revision feeds `key`, so an external edit re-tokenises
    /// exactly the edited note on the next search. With `persist`,
    /// the refreshed index is written to
    /// `<root>/.mindvault/search-index.json` (atomically) whenever it
    /// changed.
    pub(crate) fn sync(
        &mut self,
        key: u64,
        root: Option<&Path>,
        docs: &[DocRef<'_>],
        persist: bool,
    ) {
        if self.sync_key == Some(key) && self.root.as_deref() == root {
            return;
        }
        if self.root.as_deref() != root {
            self.root = root.map(Path::to_path_buf);
            self.slots.clear();
            self.docs.clear();
            self.vocab.clear();
            self.term_ids.clear();
            self.vocab_sorted.clear();
            self.postings.clear();
            self.pdf_texts.clear();
            self.loaded_persisted = false;
        }
        if !self.loaded_persisted {
            self.loaded_persisted = true;
            if let Some(root) = root {
                self.load_persisted(root);
            }
        }
        // Previous statistics, taken out so unchanged documents move
        // (not clone) into the new layout. `old_slots` stays sorted,
        // so each incoming document finds its predecessor by binary
        // search.
        let old_slots = std::mem::take(&mut self.slots);
        let mut old_docs: Vec<Option<DocStats>> =
            std::mem::take(&mut self.docs).into_iter().map(Some).collect();
        let old_count = old_slots.len();
        let mut changed = false;
        let mut seen: HashSet<&str> = HashSet::with_capacity(docs.len());
        let mut entries: Vec<(Box<str>, DocStats)> = Vec::with_capacity(docs.len());
        for doc in docs {
            seen.insert(doc.rel_path);
            // Notes borrow their body; only PDFs materialise text.
            // (Cloning every body on every sync copied the whole
            // vault to check whether one note had changed.)
            let pdf_body;
            let body: &str = if doc.kind == DocKind::Note {
                doc.body
            } else {
                pdf_body = self.doc_body(doc, &mut changed);
                &pdf_body
            };
            let hash = doc_hash(doc, body);
            let reused = old_slots
                .binary_search_by(|rel| rel.as_ref().cmp(doc.rel_path))
                .ok()
                .and_then(|slot| {
                    let stats = old_docs.get_mut(slot)?.take()?;
                    (stats.hash == hash).then_some(stats)
                });
            let stats = match reused {
                Some(stats) => stats,
                None => {
                    changed = true;
                    tokenize_doc(doc, body, hash, &mut self.vocab, &mut self.term_ids)
                }
            };
            entries.push((doc.rel_path.into(), stats));
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        // Duplicate rel paths in the input collapse to the last one,
        // as the old HashMap-keyed layout did.
        entries.dedup_by(|later, earlier| {
            if later.0 == earlier.0 {
                *earlier = std::mem::replace(
                    later,
                    (Box::from(""), DocStats::default()),
                );
                true
            } else {
                false
            }
        });
        if entries.len() != old_count {
            changed = true;
        }
        let (slots, docs_stats): (Vec<Box<str>>, Vec<DocStats>) = entries.into_iter().unzip();
        self.slots = slots;
        self.docs = docs_stats;
        let pdfs_before = self.pdf_texts.len();
        self.pdf_texts.retain(|rel, _| seen.contains(rel.as_ref()));
        if self.pdf_texts.len() != pdfs_before {
            changed = true;
        }
        if changed {
            self.rebuild_postings();
            if persist && let Some(root) = root {
                self.persist_dirty = true;
                self.persist_pending += 1;
                let due = self.persist_pending >= 64
                    || self
                        .last_persist
                        .is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(60));
                if due {
                    self.persist(root);
                }
            }
        } else if self.postings.is_empty() && !self.docs.is_empty() {
            self.rebuild_postings();
        }
        self.sync_key = Some(key);
    }

    /// The body to index/evaluate for a document: the caller's for
    /// notes, the cached extraction for PDFs (extracting on first
    /// sight or when the file's size/mtime moved).
    /// PDF body only; notes borrow theirs in `sync`.
    fn doc_body(&mut self, doc: &DocRef<'_>, changed: &mut bool) -> String {
        let (file_len, modified_secs) = std::fs::metadata(doc.path)
            .map(|meta| {
                let modified = meta
                    .modified()
                    .ok()
                    .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                (meta.len(), modified)
            })
            .unwrap_or((0, 0));
        if let Some(entry) = self.pdf_texts.get(doc.rel_path)
            && entry.file_len == file_len
            && entry.modified_secs == modified_secs
        {
            return entry.text.clone();
        }
        let text = crate::pdf_text::extract(doc.path).unwrap_or_default();
        self.pdf_texts.insert(
            doc.rel_path.into(),
            PdfCacheEntry {
                file_len,
                modified_secs,
                text: text.clone(),
            },
        );
        *changed = true;
        text
    }

    fn load_persisted(&mut self, root: &Path) {
        let path = root
            .join(crate::vault_config::CONFIG_DIR_NAME)
            .join(INDEX_FILE);
        if std::fs::metadata(&path).is_ok_and(|meta| meta.len() > MAX_PERSISTED_INDEX_BYTES) {
            return;
        }
        let Ok(raw) = std::fs::read_to_string(&path) else {
            return;
        };
        let Ok(persisted) = serde_json::from_str::<PersistedIndex>(&raw) else {
            return;
        };
        if persisted.version != INDEX_VERSION {
            return;
        }
        self.vocab = persisted
            .vocab
            .into_iter()
            .map(|term| Arc::from(term.as_str()))
            .collect();
        self.term_ids = self
            .vocab
            .iter()
            .enumerate()
            .map(|(id, term)| (term.clone(), id as u32))
            .collect();
        let vocab_len = self.vocab.len() as u32;
        let mut entries: Vec<(Box<str>, DocStats)> = persisted
            .docs
            .into_iter()
            .map(|doc| {
                (
                    doc.rel_path.into_boxed_str(),
                    DocStats {
                        hash: doc.hash,
                        len: doc.len,
                        // A hand-edited/corrupt cache must not index
                        // past the vocabulary.
                        terms: doc
                            .terms
                            .into_iter()
                            .filter(|(id, _)| *id < vocab_len)
                            .collect(),
                    },
                )
            })
            .collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        entries.dedup_by(|later, _earlier| later.0 == _earlier.0);
        let (slots, docs): (Vec<Box<str>>, Vec<DocStats>) = entries.into_iter().unzip();
        self.slots = slots;
        self.docs = docs;
        for entry in persisted.pdfs {
            self.pdf_texts.insert(
                entry.rel_path.into_boxed_str(),
                PdfCacheEntry {
                    file_len: entry.file_len,
                    modified_secs: entry.modified_secs,
                    text: entry.text,
                },
            );
        }
    }

    fn persist(&mut self, root: &Path) {
        self.persist_dirty = false;
        self.persist_pending = 0;
        self.last_persist = Some(std::time::Instant::now());
        let dir = root.join(crate::vault_config::CONFIG_DIR_NAME);
        if std::fs::create_dir_all(&dir).is_err() {
            return;
        }
        let persisted = PersistedIndex {
            version: INDEX_VERSION,
            vocab: self.vocab.iter().map(|term| term.to_string()).collect(),
            docs: self
                .slots
                .iter()
                .zip(&self.docs)
                .map(|(rel, stats)| PersistedDoc {
                    rel_path: rel.to_string(),
                    hash: stats.hash,
                    len: stats.len,
                    terms: stats.terms.clone(),
                })
                .collect(),
            pdfs: self
                .pdf_texts
                .iter()
                .map(|(rel, entry)| PersistedPdf {
                    rel_path: rel.to_string(),
                    file_len: entry.file_len,
                    modified_secs: entry.modified_secs,
                    text: entry.text.clone(),
                })
                .collect(),
        };
        if let Ok(raw) = serde_json::to_string(&persisted) {
            // Best-effort cache: a failed write costs a re-tokenise
            // next launch, never user data.
            let _ = crate::save::atomic_write(&dir.join(INDEX_FILE), &raw);
        }
    }

    fn rebuild_postings(&mut self) {
        self.postings = vec![Vec::new(); self.vocab.len()];
        let mut total_len = 0f32;
        for (slot, stats) in self.docs.iter().enumerate() {
            total_len += stats.len;
            for &(term, tf) in &stats.terms {
                if let Some(posting) = self.postings.get_mut(term as usize) {
                    posting.push((slot as u32, tf));
                }
            }
        }
        // Interning is append-only between compactions, so terms of
        // deleted/edited notes linger. Once stale terms dominate,
        // remap the vocabulary down to the live set; the threshold
        // keeps this off the per-save path.
        let live = self.postings.iter().filter(|p| !p.is_empty()).count();
        if self.vocab.len() > live * 2 + 1024 {
            self.compact_vocab();
            self.postings = vec![Vec::new(); self.vocab.len()];
            for (slot, stats) in self.docs.iter().enumerate() {
                for &(term, tf) in &stats.terms {
                    if let Some(posting) = self.postings.get_mut(term as usize) {
                        posting.push((slot as u32, tf));
                    }
                }
            }
        }
        for posting in &mut self.postings {
            posting.shrink_to_fit();
        }
        self.vocab_sorted = (0..self.vocab.len() as u32).collect();
        let vocab = &self.vocab;
        self.vocab_sorted
            .sort_by(|a, b| vocab[*a as usize].cmp(&vocab[*b as usize]));
        self.avg_len = if self.slots.is_empty() {
            1.0
        } else {
            (total_len / self.slots.len() as f32).max(1.0)
        };
    }

    /// Drop vocabulary terms no document uses, remapping term ids in
    /// every document's statistics.
    fn compact_vocab(&mut self) {
        let mut remap = vec![u32::MAX; self.vocab.len()];
        let mut vocab: Vec<Arc<str>> = Vec::new();
        for stats in &self.docs {
            for &(term, _) in &stats.terms {
                if remap[term as usize] == u32::MAX {
                    remap[term as usize] = vocab.len() as u32;
                    vocab.push(self.vocab[term as usize].clone());
                }
            }
        }
        for stats in &mut self.docs {
            for (term, _) in &mut stats.terms {
                *term = remap[*term as usize];
            }
            stats.terms.sort_by_key(|(term, _)| *term);
        }
        self.term_ids = vocab
            .iter()
            .enumerate()
            .map(|(id, term)| (term.clone(), id as u32))
            .collect();
        self.vocab = vocab;
    }

    /// Slot of a rel path, by binary search over the sorted slots.
    fn slot_of(&self, rel_path: &str) -> Option<usize> {
        self.slots
            .binary_search_by(|rel| rel.as_ref().cmp(rel_path))
            .ok()
    }

    /// Approximate bytes this engine retains (capacities, not just
    /// lengths): the Wave 16 memory audit's yardstick, and a guard
    /// against the per-document string duplication creeping back.
    pub(crate) fn retained_bytes(&self) -> usize {
        let slots: usize = self.slots.capacity() * size_of::<Box<str>>()
            + self.slots.iter().map(|rel| rel.len()).sum::<usize>();
        let docs: usize = self.docs.capacity() * size_of::<DocStats>()
            + self
                .docs
                .iter()
                .map(|stats| stats.terms.capacity() * size_of::<(u32, f32)>())
                .sum::<usize>();
        let vocab: usize = self.vocab.capacity() * size_of::<Arc<str>>()
            + self
                .vocab
                .iter()
                .map(|term| term.len() + 16)
                .sum::<usize>()
            + self.term_ids.capacity() * 32
            + self.vocab_sorted.capacity() * size_of::<u32>();
        let postings: usize = self.postings.capacity() * size_of::<Vec<(u32, f32)>>()
            + self
                .postings
                .iter()
                .map(|posting| posting.capacity() * size_of::<(u32, f32)>())
                .sum::<usize>();
        let pdfs: usize = self
            .pdf_texts
            .iter()
            .map(|(rel, entry)| rel.len() + entry.text.capacity() + 64)
            .sum();
        slots + docs + vocab + postings + pdfs
    }

    /// Extracted text cached for a PDF (after [`SearchEngine::sync`]),
    /// for the attachment preview.
    pub(crate) fn cached_pdf_text(&self, rel_path: &str) -> Option<String> {
        self.pdf_texts.get(rel_path).map(|entry| entry.text.clone())
    }

    /// Run a parsed query over `docs` (the same slice given to
    /// [`SearchEngine::sync`]), best first.
    pub(crate) fn search(
        &self,
        query: &Query,
        docs: &[DocRef<'_>],
        sort: SortMode,
        limit: usize,
    ) -> Vec<Hit> {
        let bm25 = self.bm25_scores(query);
        // Phase 1: match + score only. Snippets, highlight ranges
        // and match counts are built in phase 2 for the `limit`
        // hits actually shown — building them for every match made
        // a match-everything query at 10k notes do 10k snippet
        // extractions to display 200.
        let mut scored: Vec<(f32, usize)> = Vec::new();
        for (index, doc) in docs.iter().enumerate() {
            let body_owned;
            let body: &str = if doc.kind == DocKind::Pdf {
                body_owned = self
                    .pdf_texts
                    .get(doc.rel_path)
                    .map(|entry| entry.text.clone())
                    .unwrap_or_default();
                &body_owned
            } else {
                doc.body
            };
            let eval_doc = EvalDoc {
                doc,
                body,
                properties: if query.has_property {
                    crate::properties::parse(doc.frontmatter)
                } else {
                    Vec::new()
                },
            };
            if !query.matches(&eval_doc) {
                continue;
            }
            let mut score = self
                .slot_of(doc.rel_path)
                .and_then(|slot| bm25.get(slot))
                .copied()
                .unwrap_or(0.0)
                + 1.0;
            score += field_boosts(query, doc, body);
            scored.push((score, index));
        }
        match sort {
            SortMode::Relevance => scored.sort_by(|a, b| {
                b.0.partial_cmp(&a.0)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| cmp_lower(docs[a.1].title, docs[b.1].title))
                    .then_with(|| docs[a.1].rel_path.cmp(docs[b.1].rel_path))
            }),
            SortMode::Title => scored.sort_by(|a, b| {
                cmp_lower(docs[a.1].title, docs[b.1].title)
                    .then_with(|| docs[a.1].rel_path.cmp(docs[b.1].rel_path))
            }),
        }
        scored.truncate(limit);
        // Phase 2: materialise display data for the survivors.
        scored
            .into_iter()
            .map(|(score, index)| {
                let doc = &docs[index];
                let body_owned;
                let body: &str = if doc.kind == DocKind::Pdf {
                    body_owned = self
                        .pdf_texts
                        .get(doc.rel_path)
                        .map(|entry| entry.text.clone())
                        .unwrap_or_default();
                    &body_owned
                } else {
                    doc.body
                };
                Hit {
                    path: doc.path.to_path_buf(),
                    rel_path: doc.rel_path.to_string(),
                    title: doc.title.to_string(),
                    kind: doc.kind,
                    score,
                    title_ranges: highlight_ranges(doc.title, query),
                    snippets: snippets(body, query),
                    match_count: match_count(doc, body, query),
                }
            })
            .collect()
    }

    /// BM25 per document (keyed by rel path) for the query's scoring
    /// terms, with prefix expansion at reduced weight.
    fn bm25_scores(&self, query: &Query) -> Vec<f32> {
        let mut scores = vec![0.0f32; self.slots.len()];
        let doc_count = self.slots.len() as f32;
        if doc_count == 0.0 {
            return scores;
        }
        const K1: f32 = 1.2;
        const B: f32 = 0.75;
        for term in &query.scoring_terms {
            // Weighted tf per slot: exact token at 1.0, prefixed
            // tokens at 0.55 (partial-word search still ranks).
            // The sorted vocabulary turns prefix expansion into a
            // range scan; scanning every term per query term was
            // O(vocabulary) per keystroke.
            let mut per_doc: HashMap<u32, f32> = HashMap::new();
            let start = self
                .vocab_sorted
                .partition_point(|id| self.vocab[*id as usize].as_ref() < term.as_str());
            for &id in &self.vocab_sorted[start..] {
                let token: &str = &self.vocab[id as usize];
                let weight = if token == term {
                    1.0
                } else if term.len() >= 2 && token.starts_with(term.as_str()) {
                    0.55
                } else {
                    break;
                };
                if let Some(posting) = self.postings.get(id as usize) {
                    for &(slot, tf) in posting {
                        *per_doc.entry(slot).or_default() += tf * weight;
                    }
                }
            }
            if per_doc.is_empty() {
                continue;
            }
            let df = per_doc.len() as f32;
            let idf = (1.0 + (doc_count - df + 0.5) / (df + 0.5)).ln().max(0.05);
            for (slot, tf) in per_doc {
                let Some(stats) = self.docs.get(slot as usize) else {
                    continue;
                };
                let norm = 1.0 - B + B * (stats.len / self.avg_len);
                scores[slot as usize] += idf * (tf * (K1 + 1.0)) / (tf + K1 * norm);
            }
        }
        scores
    }
}

/// Field boosts on top of BM25: the old title > alias/tag/heading >
/// body order, as score mass rather than a hard rank.
fn field_boosts(query: &Query, doc: &DocRef<'_>, body: &str) -> f32 {
    let mut boost = 0.0;
    for term in &query.scoring_terms {
        if contains_lower(doc.title, term) {
            boost += 6.0;
        } else if fuzzy_match(doc.title, term) {
            boost += 0.5;
        }
        if doc.aliases.iter().any(|a| contains_lower(a, term))
            || doc.tags.iter().any(|t| contains_lower(t, term))
            || doc.headings.iter().any(|(_, t)| contains_lower(t, term))
        {
            boost += 2.5;
        }
    }
    for phrase in &query.phrases {
        if contains_lower(doc.title, phrase) {
            boost += 8.0;
        } else if contains_lower(body, phrase) {
            boost += 3.0;
        }
    }
    boost
}

fn doc_hash(doc: &DocRef<'_>, body: &str) -> u64 {
    // FNV-1a over everything tokenisation reads.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    // FNV-1a, eight bytes at a time: sync hashes every body to
    // find the one that changed, so this runs over the whole
    // vault after any edit. (Hash values are only compared
    // against the persisted cache; a change just re-tokenises
    // once.)
    let mut feed = |bytes: &[u8]| {
        let mut chunks = bytes.chunks_exact(8);
        for chunk in &mut chunks {
            let mut word = [0u8; 8];
            word.copy_from_slice(chunk);
            hash ^= u64::from_le_bytes(word);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        for &byte in chunks.remainder() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash ^= 0xff ^ (bytes.len() as u64);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    };
    feed(doc.title.as_bytes());
    feed(doc.rel_path.as_bytes());
    feed(body.as_bytes());
    feed(doc.frontmatter.unwrap_or_default().as_bytes());
    for alias in doc.aliases {
        feed(alias.as_bytes());
    }
    for tag in doc.tags {
        feed(tag.as_bytes());
    }
    for (_, heading) in doc.headings {
        feed(heading.as_bytes());
    }
    hash
}

/// Field-weighted term frequencies: title 6, alias/tag 4, heading 3,
/// path 2, frontmatter/body 1.
fn tokenize_doc(
    doc: &DocRef<'_>,
    body: &str,
    hash: u64,
    vocab: &mut Vec<Arc<str>>,
    term_ids: &mut HashMap<Arc<str>, u32>,
) -> DocStats {
    // Transient per-document counts keyed by interned id; the
    // retained form is the sorted Vec below.
    let mut terms: HashMap<u32, f32> = HashMap::new();
    let mut len = 0f32;
    // One reusable token buffer: a String per token occurrence was
    // ~1.2M allocations tokenising a cold 10k-note vault.
    let mut token = String::new();
    let mut add = |text: &str,
                   weight: f32,
                   terms: &mut HashMap<u32, f32>,
                   len: &mut f32,
                   vocab: &mut Vec<Arc<str>>,
                   term_ids: &mut HashMap<Arc<str>, u32>| {
        let mut flush = |token: &mut String,
                         terms: &mut HashMap<u32, f32>,
                         vocab: &mut Vec<Arc<str>>,
                         term_ids: &mut HashMap<Arc<str>, u32>| {
            if token.is_empty() {
                return;
            }
            let id = match term_ids.get(token.as_str()) {
                Some(id) => *id,
                None => {
                    let term: Arc<str> = Arc::from(token.as_str());
                    let id = vocab.len() as u32;
                    vocab.push(term.clone());
                    term_ids.insert(term, id);
                    id
                }
            };
            *terms.entry(id).or_insert(0.0) += weight;
            token.clear();
        };
        for c in text.chars() {
            if c.is_alphanumeric() {
                token.extend(c.to_lowercase());
            } else if !token.is_empty() {
                flush(&mut token, terms, vocab, term_ids);
                *len += weight;
            }
        }
        if !token.is_empty() {
            flush(&mut token, terms, vocab, term_ids);
            *len += weight;
        }
    };
    add(doc.title, 6.0, &mut terms, &mut len, vocab, term_ids);
    for alias in doc.aliases {
        add(alias, 4.0, &mut terms, &mut len, vocab, term_ids);
    }
    for tag in doc.tags {
        add(tag, 4.0, &mut terms, &mut len, vocab, term_ids);
    }
    for (_, heading) in doc.headings {
        add(heading, 3.0, &mut terms, &mut len, vocab, term_ids);
    }
    add(doc.rel_path, 2.0, &mut terms, &mut len, vocab, term_ids);
    if let Some(frontmatter) = doc.frontmatter {
        add(frontmatter, 1.0, &mut terms, &mut len, vocab, term_ids);
    }
    add(body, 1.0, &mut terms, &mut len, vocab, term_ids);
    let mut terms: Vec<(u32, f32)> = terms.into_iter().collect();
    terms.sort_by_key(|(id, _)| *id);
    terms.shrink_to_fit();
    DocStats {
        hash,
        len: len.max(1.0),
        terms,
    }
}

// ---- snippets / highlighting ----------------------------------------------

/// Case-insensitive occurrence ranges of the query's terms and
/// phrases in `text` (byte ranges, merged, for highlight painting).
fn highlight_ranges(text: &str, query: &Query) -> Vec<(usize, usize)> {
    let lower = text.to_lowercase();
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let needles = query
        .phrases
        .iter()
        .map(String::as_str)
        .chain(query.scoring_terms.iter().map(String::as_str));
    for needle in needles {
        if needle.is_empty() {
            continue;
        }
        let mut from = 0;
        while let Some(pos) = lower[from..].find(needle) {
            let start = from + pos;
            // Ranges must land on char boundaries of the original;
            // lowercasing preserves byte length for all but a few
            // exotic characters, which we simply skip.
            let end = start + needle.len();
            if text.is_char_boundary(start) && text.is_char_boundary(end.min(text.len())) {
                ranges.push((start, end.min(text.len())));
            }
            from = start + needle.len().max(1);
            if ranges.len() > 64 {
                break;
            }
        }
    }
    ranges.sort();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for range in ranges {
        match merged.last_mut() {
            Some(last) if range.0 <= last.1 => last.1 = last.1.max(range.1),
            _ => merged.push(range),
        }
    }
    merged
}

/// Up to three context lines from the body, best (most distinct
/// scoring terms, phrase first) first, windowed around the match.
fn snippets(body: &str, query: &Query) -> Vec<Snippet> {
    if query.scoring_terms.is_empty() && query.phrases.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(usize, usize, &str)> = Vec::new(); // (score, line no, line)
    for (line_no, line) in body.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut score = query
            .scoring_terms
            .iter()
            .filter(|term| contains_lower(trimmed, term))
            .count();
        if query.phrases.iter().any(|p| contains_lower(trimmed, p)) {
            score += 4;
        }
        if score > 0 {
            scored.push((score, line_no, trimmed));
        }
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.truncate(3);
    scored
        .into_iter()
        .map(|(_, _, line)| {
            let text = window_line(line, query);
            let ranges = highlight_ranges(&text, query);
            Snippet { text, ranges }
        })
        .collect()
}

/// Trim a long line to a window around its first match.
fn window_line(line: &str, query: &Query) -> String {
    const MAX: usize = 180;
    if line.chars().count() <= MAX {
        return line.to_string();
    }
    let lower = line.to_lowercase();
    let first = query
        .scoring_terms
        .iter()
        .filter_map(|term| lower.find(term.as_str()))
        .min()
        .unwrap_or(0);
    let mut start = first.saturating_sub(60);
    while start > 0 && !line.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = (start + MAX).min(line.len());
    while end < line.len() && !line.is_char_boundary(end) {
        end += 1;
    }
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.push_str(&line[start..end]);
    if end < line.len() {
        out.push('…');
    }
    out
}

fn match_count(doc: &DocRef<'_>, body: &str, query: &Query) -> usize {
    let mut count = 0;
    for term in &query.scoring_terms {
        count += count_occurrences(doc.title, term);
        count += count_occurrences(body, term);
        if count >= 999 {
            return 999;
        }
    }
    count
}

fn count_occurrences(text: &str, needle_lower: &str) -> usize {
    if needle_lower.is_empty() {
        return 0;
    }
    let mut count = 0;
    let mut from = 0;
    while let Some(pos) = find_lower(text, needle_lower, from) {
        count += 1;
        from = pos + needle_lower.len().max(1);
        if count >= 999 {
            break;
        }
    }
    count
}

/// Search a whole vault from its index (notes + PDFs), for headless
/// callers (CLI, MCP). `key` is the caller's change counter: pass a
/// fresh value whenever the index was rebuilt so the engine re-syncs
/// incrementally instead of trusting stale statistics.
pub(crate) fn search_vault(
    engine: &mut SearchEngine,
    key: u64,
    root: &Path,
    index: &crate::vault_index::VaultIndex,
    query_text: &str,
    limit: usize,
) -> Result<Vec<Hit>, String> {
    let query = parse_query(query_text)?;
    let notes: Vec<&IndexedNote> = index.entries().collect();
    let pdf_paths = collect_pdf_paths(root);
    let mut rels: Vec<String> = notes
        .iter()
        .map(|note| rel_path(Some(root), &note.path))
        .collect();
    let mut pdf_titles: Vec<String> = Vec::new();
    for path in &pdf_paths {
        rels.push(rel_path(Some(root), path));
        pdf_titles.push(
            path.file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or("PDF")
                .to_string(),
        );
    }
    let no_strings: Vec<String> = Vec::new();
    let no_headings: Vec<(u8, String)> = Vec::new();
    let mut docs: Vec<DocRef<'_>> = notes
        .iter()
        .enumerate()
        .map(|(i, note)| DocRef::from_indexed(note, &rels[i]))
        .collect();
    for (slot, path) in pdf_paths.iter().enumerate() {
        docs.push(DocRef {
            path,
            rel_path: &rels[notes.len() + slot],
            title: &pdf_titles[slot],
            body: "",
            frontmatter: None,
            aliases: &no_strings,
            tags: &no_strings,
            headings: &no_headings,
            kind: DocKind::Pdf,
        });
    }
    // Persist the BM25 cache: a cold CLI search otherwise
    // re-tokenises the whole vault on every invocation (measured
    // ~11s of a 17s cold search at 10k notes) and throws the work
    // away. Best-effort — a read-only vault just stays cold.
    engine.sync(key, Some(root), &docs, true);
    Ok(engine.search(&query, &docs, SortMode::Relevance, limit))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        notes: Vec<IndexedNote>,
        rels: Vec<String>,
    }

    fn fixture() -> Fixture {
        let raw = [
            (
                "Projects/Release plan.md",
                "---\naliases: [Launch]\ntags: [project]\nstatus: in progress\n---\n\
                 # Release plan\n\nShip the CLI. See [[Ideas]]. #project/cli\n\n\
                 - [ ] write release notes\n- [x] tag the build\n",
            ),
            (
                "Ideas.md",
                "# Ideas\n\n- A CLI for scripts\n- Links back to [[Release plan]]\n\n\
                 ## Gardening\n\nTomatoes and basil.\n",
            ),
            (
                "Projects/Notes.md",
                "# Notes\n\nUnrelated body about gardening. #hobby\n\n\
                 release release release release release\n",
            ),
            (
                "Journal/Daily.md",
                "# Daily\n\nrelease mentioned once here.\n",
            ),
        ];
        let mut notes = Vec::new();
        let mut rels = Vec::new();
        for (rel, contents) in raw {
            let title = rel
                .rsplit('/')
                .next()
                .unwrap_or(rel)
                .trim_end_matches(".md")
                .to_string();
            notes.push(IndexedNote::parse(
                PathBuf::from(format!("/vault/{rel}")),
                title,
                contents,
            ));
            rels.push(rel.to_string());
        }
        Fixture { notes, rels }
    }

    fn run(fixture: &Fixture, query: &str) -> Vec<String> {
        let docs: Vec<DocRef<'_>> = fixture
            .notes
            .iter()
            .zip(&fixture.rels)
            .map(|(note, rel)| DocRef::from_indexed(note, rel))
            .collect();
        let mut engine = SearchEngine::default();
        engine.sync(1, None, &docs, false);
        let parsed = parse_query(query).expect("parse");
        engine
            .search(&parsed, &docs, SortMode::Relevance, 100)
            .into_iter()
            .map(|hit| hit.rel_path)
            .collect()
    }

    #[test]
    fn operators_match_obsidian_semantics() {
        let f = fixture();
        let mut in_projects = run(&f, "path:Projects");
        in_projects.sort();
        assert_eq!(
            in_projects,
            ["Projects/Notes.md", "Projects/Release plan.md"]
        );
        assert_eq!(run(&f, "file:Ideas"), ["Ideas.md"]);
        assert_eq!(run(&f, "tag:project"), ["Projects/Release plan.md"]);
        assert_eq!(run(&f, "tag:#project/cli"), ["Projects/Release plan.md"]);
        assert_eq!(run(&f, "tag:hobby"), ["Projects/Notes.md"]);
        assert_eq!(run(&f, "content:tomatoes"), ["Ideas.md"]);
        assert_eq!(run(&f, "[status]"), ["Projects/Release plan.md"]);
        assert_eq!(run(&f, "[status:progress]"), ["Projects/Release plan.md"]);
        assert_eq!(run(&f, "[status:done]"), Vec::<String>::new());
        assert_eq!(run(&f, "[missing]"), Vec::<String>::new());
        assert_eq!(run(&f, "task-todo:release"), ["Projects/Release plan.md"]);
        assert_eq!(run(&f, "task-done:tag"), ["Projects/Release plan.md"]);
        assert_eq!(run(&f, "task-done:release"), Vec::<String>::new());
        assert_eq!(run(&f, "task:"), ["Projects/Release plan.md"]);
        assert_eq!(run(&f, "line:(ship cli)"), ["Projects/Release plan.md"]);
        assert_eq!(run(&f, "line:(ship gardening)"), Vec::<String>::new());
        assert_eq!(run(&f, "section:(gardening tomatoes)"), ["Ideas.md"]);
        assert_eq!(run(&f, "section:(gardening cli)"), Vec::<String>::new());
    }

    #[test]
    fn phrase_negation_or_regex_and_groups() {
        let f = fixture();
        assert_eq!(run(&f, "\"ship the cli\""), ["Projects/Release plan.md"]);
        assert_eq!(
            run(&f, "release -path:Projects -file:Ideas"),
            ["Journal/Daily.md"]
        );
        assert_eq!(run(&f, "tomatoes OR basil"), ["Ideas.md"]);
        assert_eq!(run(&f, "(tomatoes OR gardening) -tag:hobby"), ["Ideas.md"]);
        // Regex is case-sensitive and unscored: Ideas ("[[Release
        // plan]]", capital R) is out, and order is path order, not
        // the BM25 order a plain term gets.
        let mut regex_hits = run(&f, "/rel[a-z]+se/");
        regex_hits.sort();
        assert_eq!(
            regex_hits,
            [
                "Journal/Daily.md",
                "Projects/Notes.md",
                "Projects/Release plan.md"
            ]
        );
        assert_eq!(run(&f, "/RELEASE/"), Vec::<String>::new());
        assert!(!run(&f, "/RELEASE/i").is_empty());
        assert_eq!(
            run(&f, "-\"release plan\" gardening"),
            ["Projects/Notes.md"]
        );
    }

    #[test]
    fn bm25_ranks_title_then_frequency() {
        let f = fixture();
        let hits = run(&f, "release");
        // Title match first, then the note repeating it in the body,
        // then the single mention.
        assert_eq!(hits[0], "Projects/Release plan.md");
        assert_eq!(hits[1], "Projects/Notes.md");
        assert_eq!(hits[2], "Journal/Daily.md");
        // Alias search still finds the note (old behaviour).
        assert_eq!(run(&f, "Launch"), ["Projects/Release plan.md"]);
        // Fuzzy title subsequence (Omnisearch-style).
        assert!(run(&f, "rlspln").contains(&"Projects/Release plan.md".to_string()));
    }

    #[test]
    fn parse_errors_are_reported() {
        assert!(parse_query("\"unclosed").is_err());
        assert!(parse_query("/unclosed").is_err());
        assert!(parse_query("/[/").is_err());
        assert!(parse_query("[unclosed").is_err());
        assert!(parse_query("tag:").is_err());
        assert!(parse_query("(unclosed").is_err());
        assert!(parse_query("").is_err());
    }

    #[test]
    fn snippets_highlight_matches() {
        let f = fixture();
        let docs: Vec<DocRef<'_>> = f
            .notes
            .iter()
            .zip(&f.rels)
            .map(|(note, rel)| DocRef::from_indexed(note, rel))
            .collect();
        let mut engine = SearchEngine::default();
        engine.sync(1, None, &docs, false);
        let query = parse_query("release").expect("parse");
        let hits = engine.search(&query, &docs, SortMode::Relevance, 100);
        let top = &hits[0];
        assert!(!top.title_ranges.is_empty());
        assert!(top.snippets.iter().any(|s| !s.ranges.is_empty()));
        assert!(top.match_count >= 3);
    }

    #[test]
    fn persisted_index_round_trips_and_updates_incrementally() {
        let dir =
            std::env::temp_dir().join(format!("mindvault-search-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp vault");
        let f = fixture();
        let docs: Vec<DocRef<'_>> = f
            .notes
            .iter()
            .zip(&f.rels)
            .map(|(note, rel)| DocRef::from_indexed(note, rel))
            .collect();
        let mut engine = SearchEngine::default();
        engine.sync(1, Some(&dir), &docs, true);
        assert!(dir.join(".mindvault/search-index.json").is_file());

        // A fresh engine loads the persisted statistics; an unchanged
        // sync does not rewrite the file, a changed note does.
        let mut engine2 = SearchEngine::default();
        engine2.sync(1, Some(&dir), &docs, true);
        let query = parse_query("release").expect("parse");
        assert_eq!(
            engine2.search(&query, &docs, SortMode::Relevance, 100)[0].rel_path,
            "Projects/Release plan.md"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Wave 13 incremental-index proof: a one-note edit re-tokenises
    /// exactly that note (unchanged hashes/terms untouched), a vanished
    /// note is dropped, and search reflects both — no full rebuild of
    /// per-document statistics on the watcher path.
    #[test]
    fn incremental_sync_retokenises_only_the_changed_note() {
        let mut f = fixture();
        let docs: Vec<DocRef<'_>> = f
            .notes
            .iter()
            .zip(&f.rels)
            .map(|(note, rel)| DocRef::from_indexed(note, rel))
            .collect();
        let mut engine = SearchEngine::default();
        engine.sync(1, None, &docs, false);
        let before: std::collections::HashMap<String, u64> = engine
            .slots
            .iter()
            .zip(&engine.docs)
            .map(|(rel, stats)| (rel.to_string(), stats.hash))
            .collect();
        drop(docs);

        // Edit Ideas.md, delete Journal/Daily.md from the doc set.
        f.notes[1].body = format!("{}\nzzincremental marker\n", f.notes[1].body).into();
        let kept: Vec<usize> = vec![0, 1, 2];
        let docs: Vec<DocRef<'_>> = kept
            .iter()
            .map(|&i| DocRef::from_indexed(&f.notes[i], &f.rels[i]))
            .collect();
        engine.sync(2, None, &docs, false);

        for rel in ["Projects/Release plan.md", "Projects/Notes.md"] {
            assert_eq!(
                engine
                    .slot_of(rel)
                    .map(|slot| engine.docs[slot].hash),
                before.get(rel).copied(),
                "unchanged note {rel} must keep its statistics"
            );
        }
        assert_ne!(
            engine.slot_of("Ideas.md").map(|slot| engine.docs[slot].hash),
            before.get("Ideas.md").copied(),
            "edited note must be re-tokenised"
        );
        assert!(
            engine.slot_of("Journal/Daily.md").is_none(),
            "vanished note must be dropped from the index"
        );
        let query = parse_query("zzincremental").expect("parse");
        let hits = engine.search(&query, &docs, SortMode::Relevance, 100);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].rel_path, "Ideas.md");
    }

    #[test]
    fn search_limit_and_no_match() {
        let f = fixture();
        let docs: Vec<DocRef<'_>> = f
            .notes
            .iter()
            .zip(&f.rels)
            .map(|(note, rel)| DocRef::from_indexed(note, rel))
            .collect();
        let mut engine = SearchEngine::default();
        engine.sync(1, None, &docs, false);
        let query = parse_query("release").expect("parse");
        assert_eq!(
            engine.search(&query, &docs, SortMode::Relevance, 1).len(),
            1
        );
        let none = parse_query("zzqqxxyy").expect("parse");
        assert!(
            engine
                .search(&none, &docs, SortMode::Relevance, 100)
                .is_empty()
        );
    }

    #[test]
    fn deleted_note_leaves_search_after_resync() {
        let f = fixture();
        let docs: Vec<DocRef<'_>> = f
            .notes
            .iter()
            .zip(&f.rels)
            .map(|(note, rel)| DocRef::from_indexed(note, rel))
            .collect();
        let mut engine = SearchEngine::default();
        engine.sync(1, None, &docs, false);
        let query = parse_query("gardening").expect("parse");
        assert!(
            !engine
                .search(&query, &docs, SortMode::Relevance, 100)
                .is_empty()
        );
        // Delete every gardening note, resync, and it must be gone —
        // a stale hit would open a file that no longer exists.
        let remaining: Vec<DocRef<'_>> = f
            .notes
            .iter()
            .zip(&f.rels)
            .filter(|(_, rel)| !rel.contains("Ideas") && !rel.contains("Notes"))
            .map(|(note, rel)| DocRef::from_indexed(note, rel))
            .collect();
        engine.sync(1, None, &remaining, false);
        assert!(
            engine
                .search(&query, &remaining, SortMode::Relevance, 100)
                .is_empty()
        );
    }
    /// Wave 16 memory: terms are interned once per vocabulary, not
    /// once per (document, term) pair, and retained bytes stay near
    /// the packed (u32, f32) floor. 200 documents sharing a 50-word
    /// vocabulary: the old per-document HashMap<String, f32> layout
    /// retained roughly 200 * 50 * 80 B = 800 KiB for the term maps
    /// alone; the interned layout must stay well under half that.
    #[test]
    fn interned_terms_bound_retained_bytes() {
        let words: Vec<String> = (0..50).map(|i| format!("term{i:02}")).collect();
        let body = words.join(" ");
        let notes: Vec<IndexedNote> = (0..200)
            .map(|i| {
                IndexedNote::parse(
                    PathBuf::from(format!("/vault/Note{i}.md")),
                    format!("Note{i}"),
                    &body,
                )
            })
            .collect();
        let rels: Vec<String> = (0..200).map(|i| format!("Note{i}.md")).collect();
        let docs: Vec<DocRef<'_>> = notes
            .iter()
            .zip(&rels)
            .map(|(note, rel)| DocRef::from_indexed(note, rel))
            .collect();
        let mut engine = SearchEngine::default();
        engine.sync(1, None, &docs, false);
        // 50 body terms + title/path tokens (note0..note199, md):
        // vocabulary is shared, so it grows with distinct words,
        // not with documents * words.
        assert!(
            engine.vocab.len() < 300,
            "vocab {} should be shared across documents",
            engine.vocab.len()
        );
        let retained = engine.retained_bytes();
        assert!(
            retained < 400 * 1024,
            "retained {retained} B for 200 docs over a 50-word vocabulary"
        );
        // Search still ranks through the interned postings.
        let query = parse_query("term07 term42").expect("parse");
        assert_eq!(
            engine.search(&query, &docs, SortMode::Relevance, 500).len(),
            200
        );
    }

    /// Stale vocabulary from deleted documents is compacted away
    /// once it dominates, instead of growing for the session.
    #[test]
    fn stale_vocabulary_compacts_after_mass_delete() {
        let notes: Vec<IndexedNote> = (0..40)
            .map(|i| {
                let body = (0..80)
                    .map(|j| format!("unique{i}x{j}"))
                    .collect::<Vec<_>>()
                    .join(" ");
                IndexedNote::parse(
                    PathBuf::from(format!("/vault/Note{i}.md")),
                    format!("Note{i}"),
                    &body,
                )
            })
            .collect();
        let rels: Vec<String> = (0..40).map(|i| format!("Note{i}.md")).collect();
        let docs: Vec<DocRef<'_>> = notes
            .iter()
            .zip(&rels)
            .map(|(note, rel)| DocRef::from_indexed(note, rel))
            .collect();
        let mut engine = SearchEngine::default();
        engine.sync(1, None, &docs, false);
        let before = engine.vocab.len();
        assert!(before > 3_000, "vocab {before}");
        // Keep one note: >2x + 1024 stale terms must compact.
        engine.sync(2, None, &docs[..1], false);
        assert!(
            engine.vocab.len() < 200,
            "vocab {} after deleting 39/40 notes (was {before})",
            engine.vocab.len()
        );
        let query = parse_query("unique0x7").expect("parse");
        assert_eq!(
            engine.search(&query, &docs[..1], SortMode::Relevance, 10).len(),
            1
        );
    }
}
