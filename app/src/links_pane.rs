//! The Links pane's pure logic: outgoing links of the current note,
//! unlinked mentions of it in other notes, and `#tag` suggestions.
//!
//! Everything here works over plain text plus the wikilink
//! [`Candidate`]s the app builds, so it is unit-testable without a
//! window. The app (`app.rs`) owns the painting and the writes: it
//! feeds this module the current note's live body, the vault index's
//! bodies (overridden by open/dirty buffers), and carries out the
//! click actions — open, create, linkify — through the same save
//! paths as every other edit.

use std::collections::HashMap;

use crate::tags;
use crate::vault_index;
use crate::wikilinks::{self, Candidate};

// ---- outgoing links -----------------------------------------------------

/// What an outgoing link points at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OutgoingKind {
    /// A note in the vault, by candidate (note) index.
    Note(usize),
    /// A wikilink/markdown target no note answers to yet.
    Unresolved,
    /// A non-markdown file (`[[pic.png]]`, `[x](report.pdf)`).
    Attachment,
    /// A web/mail destination.
    External,
    /// `[[#heading]]` / `[x](#heading)` — this same note.
    SelfLink,
}

/// One row of the outgoing list: every occurrence of one destination,
/// grouped, with how many times the note links there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OutgoingGroup {
    pub(crate) kind: OutgoingKind,
    /// What the row shows: the resolved note's title, or the target
    /// as written for anything unresolved/external.
    pub(crate) label: String,
    /// The destination as first written (note part only, no
    /// fragment): what a click opens or creates.
    pub(crate) target: String,
    /// The first fragment as a full destination (`Note#Heading`,
    /// `Note^block`), so a click can land on it. `None` when no
    /// occurrence carried a fragment.
    pub(crate) destination: Option<String>,
    /// Distinct fragments linked to, in first-seen order.
    pub(crate) fragments: Vec<String>,
    /// Occurrences in the note.
    pub(crate) count: usize,
}

/// Outgoing links of a note body, grouped by destination and sorted:
/// resolved notes first (alphabetical), then unresolved, attachments,
/// external, and same-note fragment links last. Links inside fenced
/// or inline code are examples, not links (the index's prose rules).
///
/// `current_dir` is the note's vault-relative folder (`a/b`, empty at
/// the root, `None` for a note with no file), used to resolve
/// relative markdown links the way the index's backlinks do.
pub(crate) fn outgoing(
    body: &str,
    candidates: &[Candidate],
    current_dir: Option<&str>,
) -> Vec<OutgoingGroup> {
    let mut groups: Vec<OutgoingGroup> = Vec::new();
    let mut by_key: HashMap<String, usize> = HashMap::new();
    for link in vault_index::links_in_body(body) {
        let target = link.target.trim().to_string();
        let (kind, label, key, click_target) =
            classify(&target, link.wikilink, candidates, current_dir);
        let index = match by_key.get(&key) {
            Some(index) => *index,
            None => {
                by_key.insert(key, groups.len());
                groups.push(OutgoingGroup {
                    kind,
                    label,
                    target: click_target,
                    destination: None,
                    fragments: Vec::new(),
                    count: 0,
                });
                groups.len() - 1
            }
        };
        let group = &mut groups[index];
        group.count += 1;
        if let Some(fragment) = &link.fragment {
            if group.destination.is_none() {
                group.destination = Some(destination(&target, fragment, link.block_fragment));
            }
            if !group.fragments.iter().any(|seen| seen == fragment) {
                group.fragments.push(fragment.clone());
            }
        }
    }
    groups.sort_by(|a, b| {
        rank(a.kind)
            .cmp(&rank(b.kind))
            .then_with(|| a.label.to_lowercase().cmp(&b.label.to_lowercase()))
            .then_with(|| a.target.to_lowercase().cmp(&b.target.to_lowercase()))
    });
    groups
}

fn rank(kind: OutgoingKind) -> u8 {
    match kind {
        OutgoingKind::Note(_) => 0,
        OutgoingKind::Unresolved => 1,
        OutgoingKind::Attachment => 2,
        OutgoingKind::External => 3,
        OutgoingKind::SelfLink => 4,
    }
}

/// Rebuild a destination with its fragment, keeping the block form
/// (`Note^id` / `Note#^id`) a block link was written in.
fn destination(target: &str, fragment: &str, block_fragment: bool) -> String {
    if block_fragment && !fragment.starts_with('^') {
        format!("{target}^{fragment}")
    } else {
        format!("{target}#{fragment}")
    }
}

fn classify(
    target: &str,
    wikilink: bool,
    candidates: &[Candidate],
    current_dir: Option<&str>,
) -> (OutgoingKind, String, String, String) {
    if target.is_empty() {
        return (
            OutgoingKind::SelfLink,
            "This note".to_string(),
            "self".into(),
            target.to_string(),
        );
    }
    let lower = target.to_lowercase();
    if lower.contains("://") || lower.starts_with("mailto:") || lower.starts_with("tel:") {
        return (
            OutgoingKind::External,
            target.to_string(),
            format!("external:{lower}"),
            target.to_string(),
        );
    }
    if wikilinks::is_attachment(target) {
        return (
            OutgoingKind::Attachment,
            target.to_string(),
            format!("attachment:{lower}"),
            target.to_string(),
        );
    }
    let resolved = if wikilink {
        wikilinks::resolve(target, candidates)
    } else {
        resolve_markdown(target, candidates, current_dir)
    };
    match resolved {
        Some(index) => (
            OutgoingKind::Note(index),
            candidates[index].title.clone(),
            format!("note:{index}"),
            target.to_string(),
        ),
        None => {
            // A relative markdown destination names a vault path
            // once joined with this note's folder; that joined path
            // is what Create should make, not the `../` spelling.
            let click_target = if wikilink {
                target.to_string()
            } else {
                let decoded = percent_decode(target).replace('\\', "/");
                let decoded = strip_md(decoded.trim());
                match current_dir {
                    Some(dir) if decoded.contains('/') => join_relative(dir, decoded),
                    _ => decoded.to_string(),
                }
            };
            (
                OutgoingKind::Unresolved,
                target.to_string(),
                format!("unresolved:{}", click_target.to_lowercase()),
                click_target,
            )
        }
    }
}

/// A markdown destination (`../My%20Note.md`, `folder/Note`,
/// `Note.md`): percent-decode, drop the `.md`, resolve `.`/`..`
/// against the linking note's folder when it is spelled relative,
/// then let wikilink resolution match path/title/alias.
fn resolve_markdown(
    target: &str,
    candidates: &[Candidate],
    current_dir: Option<&str>,
) -> Option<usize> {
    let decoded = percent_decode(target).replace('\\', "/");
    let decoded = strip_md(decoded.trim()).to_string();
    if decoded.is_empty() {
        return None;
    }
    let relative_spelling = decoded.starts_with("./")
        || decoded.starts_with("../")
        || decoded == "."
        || decoded == "..";
    if relative_spelling || decoded.contains('/') {
        if let Some(dir) = current_dir {
            let joined = join_relative(dir, &decoded);
            if let Some(index) = wikilinks::resolve(&joined, candidates) {
                return Some(index);
            }
        }
    }
    wikilinks::resolve(&decoded, candidates)
}

fn strip_md(value: &str) -> &str {
    match value
        .get(value.len().saturating_sub(3)..)
        .filter(|suffix| suffix.eq_ignore_ascii_case(".md"))
    {
        Some(_) => &value[..value.len() - 3],
        None => value,
    }
}

/// `a/b` + `../c/Note` -> `a/c/Note`. A climb past the vault root
/// keeps its leading `..`s, which then simply resolve to nothing.
fn join_relative(dir: &str, target: &str) -> String {
    let mut parts: Vec<&str> = dir.split('/').filter(|part| !part.is_empty()).collect();
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|last| *last != "..") {
                    parts.pop();
                } else {
                    parts.push("..");
                }
            }
            part => parts.push(part),
        }
    }
    parts.join("/")
}

fn percent_decode(value: &str) -> String {
    if !value.contains('%') {
        return value.to_string();
    }
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |byte: u8| match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        };
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push(hi * 16 + lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

// ---- unlinked mentions --------------------------------------------------

/// One plain-text mention of a note's title or alias in another
/// note's body. `start..end` are byte offsets into that body, so
/// [`linkify`] can rewrite exactly this occurrence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Mention {
    pub(crate) start: usize,
    pub(crate) end: usize,
    /// The text as written (`roadmap` for the note `Roadmap`).
    pub(crate) matched: String,
    /// The title/alias it matched, in its canonical casing.
    pub(crate) name: String,
    /// 1-based line in the body.
    pub(crate) line: usize,
    /// The line it sits on, trimmed and windowed around the match.
    pub(crate) context: String,
}

/// The names a note can be mentioned by: its title, then its
/// frontmatter aliases, deduped case-insensitively. Names that
/// cannot be spelled inside `[[…]]` are dropped — a mention of one
/// could never be linkified safely.
pub(crate) fn mention_names(title: &str, aliases: &[String]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for name in std::iter::once(title).chain(aliases.iter().map(String::as_str)) {
        let name = name.trim();
        if name.is_empty()
            || name.contains(['[', ']', '|', '\n', '\r'])
            || names.iter().any(|seen| seen.eq_ignore_ascii_case(name))
        {
            continue;
        }
        names.push(name.to_string());
    }
    names
}

/// Plain-text mentions of any of `names` in `body`, in document
/// order. Already-linked occurrences do not count: wikilinks,
/// markdown links/images, autolinks and bare URLs are masked out,
/// as are fenced code blocks and inline code spans (a mention in a
/// code sample is not prose asking to be linked). Matching is
/// case-insensitive on word boundaries — `Roadmaps` and
/// `myRoadmap` are not mentions of `Roadmap`, and neither is the
/// `#Roadmap` tag or the `folder/Roadmap` path. Where names overlap
/// (`Roadmap` vs the alias `Roadmap Plan`) the longest wins.
pub(crate) fn find_mentions(body: &str, names: &[String]) -> Vec<Mention> {
    if names.is_empty() || body.is_empty() {
        return Vec::new();
    }
    let masked = mask_non_prose(body);
    // Char view with byte offsets, so case-insensitive comparison
    // never has to lowercase the body (which can change byte
    // lengths and with them every offset after it).
    let chars: Vec<(usize, char)> = masked.char_indices().collect();
    let wanted: Vec<(&String, Vec<char>)> = names
        .iter()
        .map(|name| (name, name.chars().collect::<Vec<char>>()))
        .filter(|(_, chars)| !chars.is_empty())
        .collect();

    let mut found: Vec<Mention> = Vec::new();
    for (name, needle) in &wanted {
        if needle.len() > chars.len() {
            continue;
        }
        for start in 0..=chars.len() - needle.len() {
            let window = &chars[start..start + needle.len()];
            if !window
                .iter()
                .zip(needle.iter())
                .all(|((_, have), want)| chars_eq_ignore_case(*have, *want))
            {
                continue;
            }
            let before = start.checked_sub(1).map(|at| chars[at].1);
            let after = chars.get(start + needle.len()).map(|(_, c)| *c);
            if !boundary_before(before) || !boundary_after(after) {
                continue;
            }
            let byte_start = chars[start].0;
            let byte_end = chars
                .get(start + needle.len())
                .map_or(body.len(), |(offset, _)| *offset);
            // The mask replaced non-prose with spaces; a match that
            // is not the body's own text there is not a mention.
            let Some(matched) = body.get(byte_start..byte_end) else {
                continue;
            };
            if matched.chars().any(|c| c == '\n' || c == '\r') {
                continue;
            }
            found.push(Mention {
                start: byte_start,
                end: byte_end,
                matched: matched.to_string(),
                name: (*name).clone(),
                line: body[..byte_start].matches('\n').count() + 1,
                context: context_line(body, byte_start, byte_end),
            });
        }
    }
    // Longest first at each position, then keep a non-overlapping
    // run in document order.
    found.sort_by(|a, b| {
        a.start
            .cmp(&b.start)
            .then_with(|| (b.end - b.start).cmp(&(a.end - a.start)))
    });
    let mut kept: Vec<Mention> = Vec::new();
    for mention in found {
        if kept.last().is_none_or(|last| mention.start >= last.end) {
            kept.push(mention);
        }
    }
    kept
}

fn chars_eq_ignore_case(a: char, b: char) -> bool {
    a == b || a.to_lowercase().eq(b.to_lowercase())
}

/// What may stand before a mention: nothing, or a character that is
/// not part of a word, a tag (`#Roadmap`), a path (`folder/Roadmap`)
/// or a link being spelled (`[Roadmap]`, `[[Roadmap`).
fn boundary_before(before: Option<char>) -> bool {
    before.is_none_or(|c| !c.is_alphanumeric() && !matches!(c, '_' | '#' | '/' | '[' | '@'))
}

fn boundary_after(after: Option<char>) -> bool {
    after.is_none_or(|c| !c.is_alphanumeric() && !matches!(c, '_' | ']'))
}

/// The mention's line, trimmed; long lines are windowed around the
/// match so the row shows the mention, not the line's start.
fn context_line(body: &str, start: usize, end: usize) -> String {
    let line_start = body[..start].rfind('\n').map_or(0, |at| at + 1);
    let line_end = body[end..].find('\n').map_or(body.len(), |at| end + at);
    let line = body[line_start..line_end].trim();
    const MAX: usize = 96;
    if line.chars().count() <= MAX {
        return line.to_string();
    }
    // Window in chars around the match's position in the trimmed line.
    let match_at = body[line_start..start].trim_start().chars().count();
    let from = match_at.saturating_sub(32);
    let window: String = line.chars().skip(from).take(MAX).collect();
    let prefix = if from > 0 { "…" } else { "" };
    let suffix = if from + MAX < line.chars().count() {
        "…"
    } else {
        ""
    };
    format!("{prefix}{}{suffix}", window.trim())
}

/// Rewrite one mention occurrence into a wikilink to `target` (the
/// note's title, or its vault-relative path when the title is
/// shared). The matched text stays as the display text whenever it
/// is not exactly the target — an alias mention becomes
/// `[[Roadmap|Plan]]`, a case variant `[[Roadmap|roadmap]]` — so
/// linkifying never changes what the sentence reads as. `None`
/// when the body no longer holds `mention` at its offsets, or the
/// target/matched text cannot be spelled inside `[[…]]`.
pub(crate) fn linkify(body: &str, mention: &Mention, target: &str) -> Option<String> {
    if body.get(mention.start..mention.end) != Some(mention.matched.as_str()) {
        return None;
    }
    let spellable = |text: &str| !text.is_empty() && !text.contains(['[', ']', '|', '\n', '\r']);
    if !spellable(target) || !spellable(&mention.matched) {
        return None;
    }
    let replacement = if mention.matched == target {
        format!("[[{target}]]")
    } else {
        format!("[[{target}|{}]]", mention.matched)
    };
    let mut out = String::with_capacity(body.len() + replacement.len());
    out.push_str(&body[..mention.start]);
    out.push_str(&replacement);
    out.push_str(&body[mention.end..]);
    Some(out)
}

/// `body` with everything that is not prose blanked to spaces, byte
/// for byte (newlines kept), so offsets still name the original:
/// fenced code blocks, inline code spans, wikilinks, markdown
/// links/images, autolinks and bare URLs.
fn mask_non_prose(body: &str) -> String {
    let mut masked = body.as_bytes().to_vec();
    let blank = |masked: &mut Vec<u8>, range: std::ops::Range<usize>| {
        for byte in &mut masked[range] {
            if *byte != b'\n' {
                *byte = b' ';
            }
        }
    };

    // Fenced blocks first, line by line; prose lines are collected
    // for the inline passes.
    let mut prose_lines: Vec<std::ops::Range<usize>> = Vec::new();
    let mut fence: Option<(u8, usize)> = None;
    let mut offset = 0;
    for chunk in body.split_inclusive('\n') {
        let line = chunk.strip_suffix('\n').unwrap_or(chunk);
        let line = line.strip_suffix('\r').unwrap_or(line);
        let range = offset..offset + line.len();
        offset += chunk.len();
        let trimmed = line.trim_start_matches(' ');
        let indent = line.len() - trimmed.len();
        let run = trimmed
            .as_bytes()
            .first()
            .filter(|byte| **byte == b'`' || **byte == b'~')
            .map(|byte| (*byte, trimmed.bytes().take_while(|b| b == byte).count()))
            .filter(|(_, count)| *count >= 3 && indent <= 3);
        match fence {
            Some((marker, len)) => {
                blank(&mut masked, range);
                if run.is_some_and(|(byte, count)| byte == marker && count >= len) {
                    fence = None;
                }
            }
            None => match run {
                Some(opening) => {
                    fence = Some(opening);
                    blank(&mut masked, range);
                }
                None => prose_lines.push(range),
            },
        }
    }

    for range in prose_lines {
        let line = &body[range.clone()];
        for span in inline_spans(line) {
            blank(
                &mut masked,
                range.start + span.start..range.start + span.end,
            );
        }
    }
    // Blanking only ever wrote ASCII spaces over whole spans, so the
    // result is still valid UTF-8; fall back to the body if that
    // invariant is ever broken rather than panicking.
    String::from_utf8(masked).unwrap_or_else(|_| body.to_string())
}

/// Spans of one prose line that are not plain text: inline code,
/// wikilinks/embeds, markdown links/images, autolinks, bare URLs.
fn inline_spans(line: &str) -> Vec<std::ops::Range<usize>> {
    let bytes = line.as_bytes();
    let mut spans = Vec::new();
    // A reference definition's destination is a link target, not
    // prose: `[road]: Roadmap.md` does not mention Roadmap. (A
    // footnote definition `[^1]: text` is prose and stays.)
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() <= 3
        && trimmed.starts_with('[')
        && !trimmed.starts_with("[^")
        && let Some(close) = trimmed.find("]:")
    {
        let rest = trimmed[close + 2..].trim_start();
        if !rest.is_empty() {
            spans.push(0..line.len());
            return spans;
        }
    }
    let mut i = 0;
    while i < bytes.len() {
        // Escaped punctuation is literal text.
        if bytes[i] == b'\\' && bytes.get(i + 1).is_some_and(|b| b.is_ascii_punctuation()) {
            i += 2;
            continue;
        }
        // Inline code span.
        if bytes[i] == b'`' {
            let run = count_run(bytes, i, b'`');
            match find_backtick_run(bytes, i + run, run) {
                Some(end) => {
                    spans.push(i..end);
                    i = end;
                }
                None => i += run,
            }
            continue;
        }
        // Wikilink or embed.
        if bytes[i] == b'[' && bytes.get(i + 1) == Some(&b'[') {
            match find_subslice(bytes, i + 2, b"]]") {
                Some(close) if !line[i + 2..close].contains("[[") => {
                    spans.push(i..close + 2);
                    i = close + 2;
                }
                _ => i += 2,
            }
            continue;
        }
        // Markdown link or image: `[text](dest)`, `![alt](dest)`.
        if bytes[i] == b'[' {
            if let Some(end) = markdown_link_end(line, i) {
                spans.push(i..end);
                i = end;
                continue;
            }
            i += 1;
            continue;
        }
        // Autolink `<https://…>` / `<mail@example.com>`.
        if bytes[i] == b'<' {
            if let Some(close) = line[i..].find('>') {
                let inner = &line[i + 1..i + close];
                if inner.contains("://") || inner.starts_with("mailto:") {
                    spans.push(i..i + close + 1);
                    i += close + 1;
                    continue;
                }
            }
            i += 1;
            continue;
        }
        // Bare URL.
        if line[i..].starts_with("http://")
            || line[i..].starts_with("https://")
            || line[i..].starts_with("www.")
        {
            let end = line[i..]
                .find(char::is_whitespace)
                .map_or(line.len(), |at| i + at);
            spans.push(i..end);
            i = end;
            continue;
        }
        // Advance by a whole char: `line[i..]` above requires `i`
        // to stay on a UTF-8 boundary (e.g. past a `²`).
        i += line[i..].chars().next().map_or(1, char::len_utf8);
    }
    spans
}

/// End offset (past `)`) of the markdown link opening at `open`
/// (the `[`), when the line really holds `[text](dest)` there.
fn markdown_link_end(line: &str, open: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    // The matching `]`, allowing nested brackets in the text.
    let mut depth = 0usize;
    let mut i = open;
    let close = loop {
        if i >= bytes.len() {
            return None;
        }
        match bytes[i] {
            b'\\' => i += 1,
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    break i;
                }
            }
            _ => {}
        }
        i += 1;
    };
    if bytes.get(close + 1) != Some(&b'(') {
        return None;
    }
    // The destination, allowing one level of parentheses in it.
    let mut depth = 0usize;
    let mut i = close + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 1,
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn count_run(bytes: &[u8], start: usize, byte: u8) -> usize {
    bytes[start..].iter().take_while(|b| **b == byte).count()
}

/// End offset (past the closing run) of the first run of at least
/// `run` backticks at or after `from`.
fn find_backtick_run(bytes: &[u8], from: usize, run: usize) -> Option<usize> {
    let mut i = from;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let count = count_run(bytes, i, b'`');
            if count >= run {
                return Some(i + run);
            }
            i += count;
        } else {
            i += 1;
        }
    }
    None
}

fn find_subslice(bytes: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    if from >= bytes.len() || needle.is_empty() {
        return None;
    }
    bytes[from..]
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|at| from + at)
}

// ---- tag suggestions ----------------------------------------------------

/// One `#tag` completion row: the tag (no `#`, nested tags keep
/// their `/`) and how many notes carry it or a descendant of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TagSuggestion {
    pub(crate) tag: String,
    pub(crate) count: usize,
}

/// Tags matching `query` (what was typed after `#`), best first, at
/// most `limit`. Ancestor tags are suggested too — a vault holding
/// only `#project/alpha` still offers `#project` — with the Tags
/// pane's subtree counts (see [`tags::aggregate`]). Ranking: exact,
/// prefix, a nested segment's prefix (`alpha` finds
/// `project/alpha`), substring, then subsequence; ties go to the
/// more-used tag, then alphabetical. An empty query lists the
/// most-used tags.
pub(crate) fn tag_suggestions(
    query: &str,
    per_note: &[Vec<String>],
    limit: usize,
) -> Vec<TagSuggestion> {
    let query = query.trim().trim_start_matches('#').trim().to_lowercase();
    let tree = tags::aggregate(per_note.iter().map(Vec::as_slice));
    let mut all: Vec<TagSuggestion> = Vec::new();
    collect_tags(&tree, &mut all);
    let mut rows: Vec<(u8, TagSuggestion)> = all
        .into_iter()
        .filter_map(|row| tag_rank(&query, &row.tag).map(|rank| (rank, row)))
        .collect();
    rows.sort_by(|(rank_a, a), (rank_b, b)| {
        rank_a
            .cmp(rank_b)
            .then_with(|| b.count.cmp(&a.count))
            .then_with(|| a.tag.to_lowercase().cmp(&b.tag.to_lowercase()))
    });
    rows.into_iter().take(limit).map(|(_, row)| row).collect()
}

fn collect_tags(nodes: &[tags::TagNode], out: &mut Vec<TagSuggestion>) {
    for node in nodes {
        out.push(TagSuggestion {
            tag: node.path.clone(),
            count: node.count,
        });
        collect_tags(&node.children, out);
    }
}

fn tag_rank(query: &str, tag: &str) -> Option<u8> {
    if query.is_empty() {
        return Some(1);
    }
    let tag = tag.to_lowercase();
    if tag == query {
        Some(0)
    } else if tag.starts_with(query) {
        Some(1)
    } else if tag.split('/').any(|segment| segment.starts_with(query)) {
        Some(2)
    } else if tag.contains(query) {
        Some(3)
    } else {
        let mut rest = tag.chars();
        query
            .chars()
            .all(|wanted| rest.any(|c| c == wanted))
            .then_some(4)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(title: &str, relative: Option<&str>, aliases: &[&str]) -> Candidate {
        Candidate {
            title: title.to_string(),
            relative: relative.map(str::to_string),
            aliases: aliases.iter().map(|alias| alias.to_string()).collect(),
        }
    }

    fn vault() -> Vec<Candidate> {
        vec![
            candidate("Roadmap", Some("Roadmap"), &["Plan"]),
            candidate("Notes", Some("a/Notes"), &[]),
            candidate("Deep", Some("a/b/Deep"), &[]),
            candidate("Current", Some("a/Current"), &[]),
        ]
    }

    #[test]
    fn outgoing_groups_dedupes_and_counts() {
        let body = "See [[Roadmap]], [[Plan]] and [[roadmap#Later]] again.\n\
                    Also [[Missing Note]] twice: [[Missing Note]].\n\
                    `[[Code]]` is an example.\n\
                    ```\n[[Fenced]]\n```\n";
        let groups = outgoing(body, &vault(), Some("a"));
        assert_eq!(groups.len(), 2);
        let roadmap = &groups[0];
        assert_eq!(roadmap.kind, OutgoingKind::Note(0));
        assert_eq!(roadmap.label, "Roadmap");
        assert_eq!(roadmap.count, 3);
        assert_eq!(roadmap.fragments, ["Later"]);
        assert_eq!(roadmap.destination.as_deref(), Some("roadmap#Later"));
        let missing = &groups[1];
        assert_eq!(missing.kind, OutgoingKind::Unresolved);
        assert_eq!(missing.label, "Missing Note");
        assert_eq!(missing.count, 2);
    }

    #[test]
    fn outgoing_classifies_external_attachment_self_and_markdown() {
        let body = "[site](https://example.com/x) [[pic.png]] [[#Heading]] \
                    [deep](b/Deep.md) [up](../Roadmap.md) [gone](Nope.md) \
                    [[Notes]]";
        let groups = outgoing(body, &vault(), Some("a"));
        let kinds: Vec<OutgoingKind> = groups.iter().map(|group| group.kind).collect();
        // Resolved first (Deep, Notes, Roadmap), then unresolved,
        // attachment, external, self.
        assert_eq!(
            kinds,
            [
                OutgoingKind::Note(2),
                OutgoingKind::Note(1),
                OutgoingKind::Note(0),
                OutgoingKind::Unresolved,
                OutgoingKind::Attachment,
                OutgoingKind::External,
                OutgoingKind::SelfLink,
            ]
        );
        assert_eq!(groups[3].label, "Nope.md");
        assert_eq!(groups[6].fragments, ["Heading"]);
        // The relative spelling resolves to the vault path Create
        // should make.
        let groups = outgoing("[new](../Fresh.md)", &vault(), Some("a"));
        assert_eq!(groups[0].kind, OutgoingKind::Unresolved);
        assert_eq!(groups[0].target, "Fresh");
    }

    #[test]
    fn outgoing_keeps_block_fragment_destinations() {
        let groups = outgoing("[[Roadmap^abc]] [[Roadmap#^def]]", &vault(), None);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].destination.as_deref(), Some("Roadmap^abc"));
        assert_eq!(groups[0].fragments, ["abc", "^def"]);
    }

    #[test]
    fn mentions_find_plain_text_only() {
        let names = mention_names("Roadmap", &["Plan".to_string()]);
        let body = "The Roadmap is here, and the roadmap too.\n\
                    Already [[Roadmap]] linked, and [Roadmap](Roadmap.md) as well.\n\
                    Roadmaps and myRoadmap are other words; #Roadmap is a tag.\n\
                    `Roadmap` in code, https://example.com/Roadmap in a URL.\n\
                    ```\nRoadmap fenced\n```\n\
                    The Plan mentions it by alias.\n";
        let mentions = find_mentions(body, &names);
        let matched: Vec<&str> = mentions.iter().map(|m| m.matched.as_str()).collect();
        assert_eq!(matched, ["Roadmap", "roadmap", "Plan"]);
        assert_eq!(mentions[0].line, 1);
        assert_eq!(mentions[2].name, "Plan");
        assert!(mentions[0].context.contains("The Roadmap is here"));
    }

    #[test]
    fn mentions_scan_past_multibyte_text() {
        // Regression: byte-wise scanning panicked slicing inside
        // `²` when a note mentioned a title after unicode prose.
        let names = mention_names("Roadmap", &[]);
        let mentions = find_mentions("Area is 5 m² — see Roadmap, https://x.example/²", &names);
        assert_eq!(mentions.len(), 1);
        assert_eq!(mentions[0].matched, "Roadmap");
    }

    #[test]
    fn mentions_prefer_the_longest_name_and_respect_boundaries() {
        let names = mention_names("Roadmap", &["Roadmap Plan".to_string()]);
        let mentions = find_mentions("(Roadmap Plan), Roadmap.", &names);
        assert_eq!(mentions.len(), 2);
        assert_eq!(mentions[0].matched, "Roadmap Plan");
        assert_eq!(mentions[1].matched, "Roadmap");
        // A path or a bracketed reference is not a plain mention.
        assert!(find_mentions("folder/Roadmap and [Roadmap]", &names).is_empty());
        // Neither is a reference definition's destination or an email.
        assert!(find_mentions("[road]: Roadmap.md", &names).is_empty());
        assert!(find_mentions("mail me@Roadmap.example", &names).is_empty());
    }

    #[test]
    fn mention_names_drop_unspellable_and_duplicates() {
        let names = mention_names(
            "Roadmap",
            &[
                "roadmap".to_string(),
                "Bad]Name".to_string(),
                " Plan ".to_string(),
                String::new(),
            ],
        );
        assert_eq!(names, ["Roadmap", "Plan"]);
    }

    #[test]
    fn linkify_rewrites_one_occurrence_preserving_display() {
        let names = mention_names("Roadmap", &["Plan".to_string()]);
        let body = "Roadmap and roadmap and Plan and Roadmap";
        let mentions = find_mentions(body, &names);
        assert_eq!(mentions.len(), 4);
        assert_eq!(
            linkify(body, &mentions[0], "Roadmap").as_deref(),
            Some("[[Roadmap]] and roadmap and Plan and Roadmap")
        );
        assert_eq!(
            linkify(body, &mentions[1], "Roadmap").as_deref(),
            Some("Roadmap and [[Roadmap|roadmap]] and Plan and Roadmap")
        );
        assert_eq!(
            linkify(body, &mentions[2], "Roadmap").as_deref(),
            Some("Roadmap and roadmap and [[Roadmap|Plan]] and Roadmap")
        );
        // A shared title is spelled as its path, shown as written.
        assert_eq!(
            linkify(body, &mentions[3], "a/Roadmap").as_deref(),
            Some("Roadmap and roadmap and Plan and [[a/Roadmap|Roadmap]]")
        );
        // Stale offsets or an unspellable target edit nothing.
        assert_eq!(linkify("changed", &mentions[0], "Roadmap"), None);
        assert_eq!(linkify(body, &mentions[0], "Bad]Target"), None);
    }

    fn note_tags(tags: &[&str]) -> Vec<String> {
        tags.iter().map(|tag| tag.to_string()).collect()
    }

    #[test]
    fn tag_suggestions_rank_and_include_ancestors() {
        let per_note = vec![
            note_tags(&["project/alpha", "work"]),
            note_tags(&["project/beta"]),
            note_tags(&["project/alpha", "personal"]),
            note_tags(&["work"]),
        ];
        // Empty query: most-used first, ancestors included.
        let rows = tag_suggestions("", &per_note, 50);
        assert_eq!(rows[0].tag, "project");
        assert_eq!(rows[0].count, 3);
        assert!(
            rows.iter()
                .any(|row| row.tag == "project/alpha" && row.count == 2)
        );

        // Prefix beats segment prefix; nested query narrows.
        let rows = tag_suggestions("pro", &per_note, 50);
        assert_eq!(rows[0].tag, "project");
        let rows = tag_suggestions("project/al", &per_note, 50);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].tag, "project/alpha");
        // A segment prefix finds the nested tag.
        let rows = tag_suggestions("alpha", &per_note, 50);
        assert_eq!(rows[0].tag, "project/alpha");
        // Exact first; no match is empty; limit holds.
        assert_eq!(tag_suggestions("work", &per_note, 50)[0].tag, "work");
        assert!(tag_suggestions("zzzz", &per_note, 50).is_empty());
        assert_eq!(tag_suggestions("", &per_note, 2).len(), 2);
    }
}
