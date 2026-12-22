//! Rewrite links that point at a renamed/moved note, Obsidian-style.
//!
//! This module is pure text transformation: given a note's contents, where
//! that note lives, and the old/new paths of the note that moved, it returns
//! the contents with every link to the moved note updated — or `None` when
//! nothing pointed at it. The app (`app.rs`) decides *which* files are
//! candidates (vault index backlinks plus open/dirty buffers), reads and
//! atomically rewrites them, and keeps buffers/index in sync; nothing here
//! touches the filesystem.
//!
//! What is rewritten, preserving alias, heading/block fragment, title,
//! angle-bracket/percent-encoding style and surrounding formatting:
//!
//! - Wikilinks and embeds: `[[Old]]`, `[[Old|alias]]`, `[[Old#heading]]`,
//!   `[[Old#^block]]`, `[[folder/Old]]`, `[[folder/Old.md]]`,
//!   `[[/folder/Old]]` (vault-absolute), `[[../Old]]` (relative), and the
//!   table-escaped alias form `[[Old\|alias]]`.
//! - Markdown links and images: `[text](Old.md)`, `[text](../Old.md)`,
//!   `[text](folder/Old.md)`, `[text](<My Note.md> "title")`,
//!   `[text](My%20Note.md#heading)`, and reference definitions
//!   (`[label]: Old.md`).
//!
//! Matching is case-insensitive, like Obsidian's name resolution. A bare
//! `[[Old]]` is only rewritten when the old name was unambiguous
//! ([`LinkRename::old_stem_unique`]): if another note is also called `Old`,
//! the link may have meant that one, so it is left alone (path-qualified
//! links to the renamed note are still rewritten). Symmetrically, when the
//! new name collides with an existing note, a bare link is rewritten to the
//! vault-relative path so it keeps pointing at the renamed note.
//!
//! Links inside fenced code blocks (``` / ~~~) and inline code spans are
//! examples, not links, and are never rewritten. Indented (4-space) code
//! blocks are not detected — they are too easily confused with nested list
//! content — so a link-looking string there would be rewritten.
//!
//! When the note being rewritten is itself the one that moved
//! (`source_moved_from`), its *outgoing* relative links are rebased so they
//! still resolve to the same files from the new folder (including image
//! attachments), the way Obsidian updates a moved file's relative links.

use std::path::{Component, Path, PathBuf};

/// One note that was renamed or moved.
#[derive(Clone, Debug)]
pub(crate) struct LinkRename {
    pub(crate) old_path: PathBuf,
    pub(crate) new_path: PathBuf,
    /// No other note shares the old file stem, so a bare `[[Old]]` can only
    /// have meant this note.
    pub(crate) old_stem_unique: bool,
    /// No other note shares the new file stem, so `[[New]]` is unambiguous.
    pub(crate) new_stem_unique: bool,
}

/// The result of a rewrite that changed something.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RewriteOutcome {
    pub(crate) content: String,
    /// How many link destinations were replaced.
    pub(crate) replacements: usize,
}

/// Rewrite every link in `content` that points at one of `renames`.
///
/// `source_path` is where the note holding `content` lives now (relative
/// links resolve against its folder); `source_moved_from` is set when that
/// note is itself the renamed/moved one, so its outgoing relative links
/// (written against the old folder) can be rebased. `vault_root` enables
/// vault-relative and vault-absolute path forms. Returns `None` when no
/// link needed changing.
pub(crate) fn rewrite_links(
    content: &str,
    vault_root: Option<&Path>,
    source_path: &Path,
    source_moved_from: Option<&Path>,
    renames: &[LinkRename],
) -> Option<RewriteOutcome> {
    if renames.is_empty() && source_moved_from.is_none() {
        return None;
    }
    let ctx = Ctx {
        vault_root,
        source_path,
        source_moved_from,
        renames,
    };
    let mut out = String::with_capacity(content.len());
    let mut replacements = 0usize;
    let mut fence: Option<(u8, usize)> = None;
    for chunk in content.split_inclusive('\n') {
        let (line, ending) = match chunk.strip_suffix('\n') {
            Some(rest) => match rest.strip_suffix('\r') {
                Some(rest) => (rest, "\r\n"),
                None => (rest, "\n"),
            },
            None => (chunk, ""),
        };
        if let Some((marker, len)) = fence {
            if is_closing_fence(line, marker, len) {
                fence = None;
            }
            out.push_str(line);
        } else if let Some(run) = opening_fence(line) {
            fence = Some(run);
            out.push_str(line);
        } else {
            let (rewritten, count) = rewrite_line(line, &ctx);
            replacements += count;
            out.push_str(&rewritten);
        }
        out.push_str(ending);
    }
    (replacements > 0).then_some(RewriteOutcome {
        content: out,
        replacements,
    })
}

struct Ctx<'a> {
    vault_root: Option<&'a Path>,
    source_path: &'a Path,
    source_moved_from: Option<&'a Path>,
    renames: &'a [LinkRename],
}

impl Ctx<'_> {
    /// The folder relative links in this note were written against: the old
    /// folder when the note itself just moved, else its current folder.
    fn written_against_dir(&self) -> PathBuf {
        let base = self.source_moved_from.unwrap_or(self.source_path);
        parent_dir(base)
    }

    fn source_dir(&self) -> PathBuf {
        parent_dir(self.source_path)
    }
}

fn parent_dir(path: &Path) -> PathBuf {
    path.parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
}

/// A ``` / ~~~ fence opening: up to three leading spaces, a run of at least
/// three markers. A backtick fence's info string may not contain backticks
/// (CommonMark), which keeps inline ```code``` lines out.
fn opening_fence(line: &str) -> Option<(u8, usize)> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    let marker = *rest.as_bytes().first()?;
    if marker != b'`' && marker != b'~' {
        return None;
    }
    let run = rest.bytes().take_while(|b| *b == marker).count();
    if run < 3 || (marker == b'`' && rest[run..].contains('`')) {
        return None;
    }
    Some((marker, run))
}

fn is_closing_fence(line: &str, marker: u8, len: usize) -> bool {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return false;
    }
    let rest = &line[indent..];
    let run = rest.bytes().take_while(|b| *b == marker).count();
    run >= len && rest[run..].trim().is_empty()
}

/// Rewrite one prose line. Scanning is byte-based; every delimiter we look
/// for is ASCII, and UTF-8 continuation bytes are never ASCII, so slices
/// always land on char boundaries.
fn rewrite_line(line: &str, ctx: &Ctx<'_>) -> (String, usize) {
    if let Some((rewritten, count)) = rewrite_reference_definition(line, ctx) {
        return (rewritten, count);
    }
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut replacements = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let byte = bytes[i];
        // Escaped punctuation is literal text, never a link opener.
        if byte == b'\\' && bytes.get(i + 1).is_some_and(|b| b.is_ascii_punctuation()) {
            out.push_str(&line[i..i + 2]);
            i += 2;
            continue;
        }
        // Inline code span: copy verbatim through the closing run.
        if byte == b'`' {
            let run = count_run(bytes, i, b'`');
            match find_backtick_run(bytes, i + run, run) {
                Some(end) => {
                    out.push_str(&line[i..end]);
                    i = end;
                }
                None => {
                    out.push_str(&line[i..i + run]);
                    i += run;
                }
            }
            continue;
        }
        // Wikilink (the `!` of an embed is copied as ordinary text first).
        if byte == b'[' && bytes.get(i + 1) == Some(&b'[') {
            if let Some(close) = find_subslice(bytes, i + 2, b"]]") {
                let inner = &line[i + 2..close];
                if !inner.contains("[[") {
                    match rewrite_wikilink_inner(inner, ctx) {
                        Some(new_inner) => {
                            replacements += 1;
                            out.push_str("[[");
                            out.push_str(&new_inner);
                            out.push_str("]]");
                        }
                        None => out.push_str(&line[i..close + 2]),
                    }
                    i = close + 2;
                    continue;
                }
            }
            out.push_str("[[");
            i += 2;
            continue;
        }
        // Markdown link / image: `[text](destination)`.
        if byte == b'['
            && let Some(link) = parse_markdown_link(line, i)
        {
            match rewrite_destination(link.destination, link.angle, ctx) {
                Some(new_destination) => {
                    replacements += 1;
                    out.push_str(&line[i..link.destination_start]);
                    out.push_str(&new_destination);
                    out.push_str(&line[link.destination_end..link.end]);
                }
                None => out.push_str(&line[i..link.end]),
            }
            i = link.end;
            continue;
        }
        // Ordinary character (copy the whole UTF-8 sequence).
        let width = utf8_width(byte);
        out.push_str(&line[i..(i + width).min(line.len())]);
        i += width;
    }
    (out, replacements)
}

fn count_run(bytes: &[u8], start: usize, byte: u8) -> usize {
    bytes[start..].iter().take_while(|b| **b == byte).count()
}

/// Byte index just past the next run of exactly `run` backticks.
fn find_backtick_run(bytes: &[u8], start: usize, run: usize) -> Option<usize> {
    let mut i = start;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let found = count_run(bytes, i, b'`');
            if found == run {
                return Some(i + found);
            }
            i += found;
        } else {
            i += 1;
        }
    }
    None
}

fn find_subslice(bytes: &[u8], start: usize, needle: &[u8]) -> Option<usize> {
    if start >= bytes.len() || needle.is_empty() {
        return None;
    }
    bytes[start..]
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|pos| start + pos)
}

fn utf8_width(first: u8) -> usize {
    if first < 0x80 {
        1
    } else if first >= 0xF0 {
        4
    } else if first >= 0xE0 {
        3
    } else {
        2
    }
}

// ---- wikilinks -----------------------------------------------------------

/// Rewrite the inside of `[[...]]`, or `None` to keep it as written.
/// Only the target segment is replaced; whitespace, the `#heading`/`^block`
/// fragment and the `|alias` (including a table-escaped `\|`) are preserved
/// byte for byte.
fn rewrite_wikilink_inner(inner: &str, ctx: &Ctx<'_>) -> Option<String> {
    let (target_and_fragment, alias_suffix) = split_alias(inner);
    let fragment_at = target_and_fragment.find(['#', '^']);
    let (target_segment, fragment_suffix) = match fragment_at {
        Some(at) => (&target_and_fragment[..at], &target_and_fragment[at..]),
        None => (target_and_fragment, ""),
    };
    let target = target_segment.trim();
    if target.is_empty() {
        return None; // `[[#heading]]` points at this same note.
    }
    let leading = &target_segment[..target_segment.len() - target_segment.trim_start().len()];
    let trailing = &target_segment[target_segment.trim_end().len()..];
    let new_target = rewrite_wikilink_target(target, ctx)?;
    Some(format!(
        "{leading}{new_target}{trailing}{fragment_suffix}{alias_suffix}"
    ))
}

/// Split `Target|alias` / `Target\|alias` into the target part and the
/// verbatim alias suffix (separator included).
fn split_alias(inner: &str) -> (&str, &str) {
    let bytes = inner.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'|' {
            return (&inner[..i], &inner[i..]);
        }
        if bytes[i] == b'\\' && bytes.get(i + 1) == Some(&b'|') {
            return (&inner[..i], &inner[i..]);
        }
        i += 1;
    }
    (inner, "")
}

fn rewrite_wikilink_target(target: &str, ctx: &Ctx<'_>) -> Option<String> {
    // Windows separators in a link are path separators, as in the index.
    let normalized = target.replace('\\', "/");
    for rename in ctx.renames {
        if let Some(new_target) = match_wikilink_rename(&normalized, rename, ctx) {
            return Some(new_target);
        }
    }
    // No rename matched: if this note itself moved, a relative wikilink
    // still has to be rebased onto the new folder.
    if ctx.source_moved_from.is_some()
        && is_relative_path(&normalized)
        && ctx.source_dir() != ctx.written_against_dir()
    {
        let (stem_path, had_extension) = strip_known_extension(&normalized, None);
        let resolved = normalize_path(&ctx.written_against_dir().join(stem_path));
        let rebased = relative_path(&ctx.source_dir(), &resolved)?;
        let rebased = path_to_slash(&rebased);
        if rebased != normalized {
            return Some(append_extension(rebased, had_extension, &resolved));
        }
    }
    None
}

fn match_wikilink_rename(target: &str, rename: &LinkRename, ctx: &Ctx<'_>) -> Option<String> {
    let old_extension = extension_of(&rename.old_path);
    let (target_stem, had_extension) = strip_known_extension(target, old_extension.as_deref());
    let old_stem = file_stem(&rename.old_path);
    let new_stem = file_stem(&rename.new_path);

    // Vault-absolute: `[[/folder/Old]]`.
    if let Some(vault_relative) = target_stem.strip_prefix('/') {
        let old_relative = vault_relative_stem(ctx, &rename.old_path)?;
        if eq_ignore_case(vault_relative, &old_relative) {
            let new_relative =
                vault_relative_stem(ctx, &rename.new_path).unwrap_or_else(|| new_stem.clone());
            return Some(append_extension(
                format!("/{new_relative}"),
                had_extension,
                &rename.new_path,
            ));
        }
        return None;
    }
    // Relative: `[[../Old]]`, `[[./Old]]`.
    if is_relative_path(target_stem) {
        let resolved = normalize_path(&ctx.written_against_dir().join(target_stem));
        if path_eq_ignore_case(&resolved, &strip_extension_path(&rename.old_path)) {
            let relative =
                relative_path(&ctx.source_dir(), &strip_extension_path(&rename.new_path))?;
            return Some(append_extension(
                path_to_slash(&relative),
                had_extension,
                &rename.new_path,
            ));
        }
        return None;
    }
    // Path-qualified: `[[folder/Old]]` — vault-relative in Obsidian, but a
    // path relative to the linking note's folder is also accepted.
    if target_stem.contains('/') {
        let vault_match = vault_relative_stem(ctx, &rename.old_path)
            .is_some_and(|old_relative| eq_ignore_case(target_stem, &old_relative));
        let relative_match = path_eq_ignore_case(
            &normalize_path(&ctx.written_against_dir().join(target_stem)),
            &strip_extension_path(&rename.old_path),
        );
        if vault_match {
            let new_relative =
                vault_relative_stem(ctx, &rename.new_path).unwrap_or_else(|| new_stem.clone());
            return Some(append_extension(
                new_relative,
                had_extension,
                &rename.new_path,
            ));
        }
        if relative_match {
            let relative =
                relative_path(&ctx.source_dir(), &strip_extension_path(&rename.new_path))?;
            return Some(append_extension(
                path_to_slash(&relative),
                had_extension,
                &rename.new_path,
            ));
        }
        return None;
    }
    // Bare name: `[[Old]]`. Only when unambiguous, and a pure move (same
    // stem) leaves it resolving exactly as before.
    if eq_ignore_case(target_stem, &old_stem) && rename.old_stem_unique {
        if old_stem == new_stem {
            return None;
        }
        let replacement = if rename.new_stem_unique {
            new_stem
        } else {
            vault_relative_stem(ctx, &rename.new_path).unwrap_or(new_stem)
        };
        return Some(append_extension(
            replacement,
            had_extension,
            &rename.new_path,
        ));
    }
    None
}

// ---- markdown links --------------------------------------------------------

struct MarkdownLink {
    /// Byte range of the destination inside the parentheses.
    destination_start: usize,
    destination_end: usize,
    destination: String,
    angle: bool,
    /// Byte index just past the closing `)`.
    end: usize,
}

/// Parse `[text](destination "title")` starting at the `[` at `start`.
/// Link text may contain balanced nested brackets and escapes.
fn parse_markdown_link(line: &str, start: usize) -> Option<MarkdownLink> {
    let bytes = line.as_bytes();
    let mut depth = 0usize;
    let mut i = start;
    let text_end = loop {
        if i >= bytes.len() {
            return None;
        }
        match bytes[i] {
            b'\\' => i += 2,
            b'`' => {
                // A `]` inside a code span in the text does not close it.
                let run = count_run(bytes, i, b'`');
                i = find_backtick_run(bytes, i + run, run).unwrap_or(i + run);
            }
            b'[' => {
                depth += 1;
                i += 1;
            }
            b']' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    break i;
                }
                i += 1;
            }
            _ => i += 1,
        }
    };
    if bytes.get(text_end + 1) != Some(&b'(') {
        return None;
    }
    parse_destination(line, text_end + 2)
}

/// Parse the `(...)` part starting just after the `(` at `start - 1`:
/// optional whitespace, a `<...>` or bare destination, an optional title,
/// and the closing `)`.
fn parse_destination(line: &str, start: usize) -> Option<MarkdownLink> {
    let bytes = line.as_bytes();
    let mut i = skip_whitespace(bytes, start);
    let (destination_start, destination_end, angle) = if bytes.get(i) == Some(&b'<') {
        let close = find_subslice(bytes, i + 1, b">")?;
        let range = (i + 1, close, true);
        i = close + 1;
        range
    } else {
        let dest_start = i;
        let mut parens = 0usize;
        while i < bytes.len() {
            match bytes[i] {
                b'\\' => i += 2,
                b'(' => {
                    parens += 1;
                    i += 1;
                }
                b')' => {
                    if parens == 0 {
                        break;
                    }
                    parens -= 1;
                    i += 1;
                }
                b' ' | b'\t' => break,
                _ => i += 1,
            }
        }
        (dest_start, i, false)
    };
    // Optional title, then the closing paren must follow.
    i = skip_whitespace(bytes, i);
    if matches!(bytes.get(i), Some(b'"' | b'\'' | b'(')) {
        i = skip_title(bytes, i)?;
        i = skip_whitespace(bytes, i);
    }
    if bytes.get(i) != Some(&b')') {
        return None;
    }
    Some(MarkdownLink {
        destination_start,
        destination_end,
        destination: line[destination_start..destination_end].to_string(),
        angle,
        end: i + 1,
    })
}

fn skip_whitespace(bytes: &[u8], mut i: usize) -> usize {
    while matches!(bytes.get(i), Some(b' ' | b'\t')) {
        i += 1;
    }
    i
}

fn skip_title(bytes: &[u8], start: usize) -> Option<usize> {
    let close = match bytes[start] {
        b'"' => b'"',
        b'\'' => b'\'',
        _ => b')',
    };
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            byte if byte == close => return Some(i + 1),
            _ => i += 1,
        }
    }
    None
}

/// Reference definitions: `[label]: destination "title"` on its own line.
/// Footnote definitions (`[^1]: ...`) are prose, not links, and are skipped.
fn rewrite_reference_definition(line: &str, ctx: &Ctx<'_>) -> Option<(String, usize)> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    if !rest.starts_with('[') || rest.starts_with("[^") {
        return None;
    }
    let label_end = rest.find("]:")?;
    let after = indent + label_end + 2;
    let bytes = line.as_bytes();
    let dest_start = skip_whitespace(bytes, after);
    let (destination, angle, destination_end) = if bytes.get(dest_start) == Some(&b'<') {
        let close = find_subslice(bytes, dest_start + 1, b">")?;
        (line[dest_start + 1..close].to_string(), true, close + 1)
    } else {
        let mut i = dest_start;
        while i < bytes.len() && !matches!(bytes[i], b' ' | b'\t') {
            i += 1;
        }
        (line[dest_start..i].to_string(), false, i)
    };
    if destination.is_empty() {
        return None;
    }
    // The rest of the line may only be an optional title.
    let tail = line[destination_end..].trim();
    if !tail.is_empty()
        && !((tail.starts_with('"') && tail.ends_with('"') && tail.len() >= 2)
            || (tail.starts_with('\'') && tail.ends_with('\'') && tail.len() >= 2)
            || (tail.starts_with('(') && tail.ends_with(')')))
    {
        return None;
    }
    let new_destination = rewrite_destination(destination, angle, ctx)?;
    let (range_start, range_end) = if angle {
        (dest_start + 1, destination_end - 1)
    } else {
        (dest_start, destination_end)
    };
    let mut out = String::with_capacity(line.len());
    out.push_str(&line[..range_start]);
    out.push_str(&new_destination);
    out.push_str(&line[range_end..]);
    Some((out, 1))
}

/// Rewrite a markdown destination, preserving its fragment and its
/// angle-bracket / percent-encoding style.
fn rewrite_destination(destination: String, angle: bool, ctx: &Ctx<'_>) -> Option<String> {
    let (path_part, fragment) = match destination.find('#') {
        Some(at) => (destination[..at].to_string(), destination[at..].to_string()),
        None => (destination.clone(), String::new()),
    };
    if path_part.is_empty() || has_scheme(&path_part) {
        return None;
    }
    let was_encoded = percent_decode(&path_part) != path_part;
    let decoded = percent_decode(&path_part).replace('\\', "/");

    for rename in ctx.renames {
        if let Some(new_path) = match_markdown_rename(&decoded, rename, ctx) {
            return Some(format!(
                "{}{fragment}",
                encode_destination(&new_path, angle, was_encoded)
            ));
        }
    }
    // Outgoing relative link of the note that itself moved: rebase it onto
    // the new folder so it still resolves to the same file. Vault-absolute
    // destinations do not depend on the folder and are left alone.
    if ctx.source_moved_from.is_some()
        && !decoded.starts_with('/')
        && ctx.source_dir() != ctx.written_against_dir()
    {
        let resolved = normalize_path(&ctx.written_against_dir().join(&decoded));
        let rebased = relative_path(&ctx.source_dir(), &resolved)?;
        let rebased = path_to_slash(&rebased);
        if rebased != decoded {
            return Some(format!(
                "{}{fragment}",
                encode_destination(&rebased, angle, was_encoded)
            ));
        }
    }
    None
}

/// Match a decoded markdown destination against one rename; on a match,
/// return the new destination path in the same style (relative,
/// vault-relative, or vault-absolute; extension kept iff it was written).
fn match_markdown_rename(decoded: &str, rename: &LinkRename, ctx: &Ctx<'_>) -> Option<String> {
    let old_extension = extension_of(&rename.old_path);
    let (dest_stem, had_extension) = strip_known_extension(decoded, old_extension.as_deref());
    // A destination with some other extension (`Old.png`) simply never
    // resolves to this note's stem path below, so it is left alone.
    let old_stem_path = strip_extension_path(&rename.old_path);
    let new_stem_path = strip_extension_path(&rename.new_path);
    let finish = |path: String| append_extension(path, had_extension, &rename.new_path);

    if let Some(vault_relative) = dest_stem.strip_prefix('/') {
        let root = ctx.vault_root?;
        let resolved = normalize_path(&root.join(vault_relative));
        if path_eq_ignore_case(&resolved, &old_stem_path) {
            let new_relative = vault_relative_stem(ctx, &rename.new_path)?;
            return Some(finish(format!("/{new_relative}")));
        }
        return None;
    }
    // Relative to the linking note's folder (the usual markdown form).
    let resolved = normalize_path(&ctx.written_against_dir().join(dest_stem));
    if path_eq_ignore_case(&resolved, &old_stem_path) {
        let mut relative = path_to_slash(&relative_path(&ctx.source_dir(), &new_stem_path)?);
        if dest_stem.starts_with("./") && !relative.starts_with('.') {
            relative = format!("./{relative}");
        }
        return Some(finish(relative));
    }
    // Vault-relative path form (`folder/Old.md` written from elsewhere).
    // Bare names are not tried this way: `Old.md` in a subfolder means the
    // sibling file under relative semantics, and rewriting it for a
    // same-named note at the root would steal the link.
    if dest_stem.contains('/') && !is_relative_path(dest_stem) {
        let root = ctx.vault_root?;
        let resolved = normalize_path(&root.join(dest_stem));
        if path_eq_ignore_case(&resolved, &old_stem_path) {
            let new_relative = vault_relative_stem(ctx, &rename.new_path)?;
            return Some(finish(new_relative));
        }
    }
    None
}

fn has_scheme(path: &str) -> bool {
    let mut chars = path.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() => {}
        _ => return false,
    }
    for ch in chars {
        if ch == ':' {
            return true;
        }
        if !(ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.')) {
            return false;
        }
    }
    false
}

/// Percent-encode a destination for bare (non-angle) form. Angle form keeps
/// the path literal. Encoding is applied when the original was encoded, and
/// always for characters that would break a bare destination.
fn encode_destination(path: &str, angle: bool, was_encoded: bool) -> String {
    if angle {
        return path.to_string();
    }
    let mut out = String::with_capacity(path.len());
    for ch in path.chars() {
        let needs = matches!(
            ch,
            ' ' | '(' | ')' | '<' | '>' | '"' | '\'' | '#' | '?' | '%'
        ) || (ch as u32) < 0x20
            || (was_encoded && !ch.is_ascii());
        if needs {
            let mut buf = [0u8; 4];
            for byte in ch.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("%{byte:02X}"));
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn percent_decode(value: &str) -> String {
    if !value.contains('%') {
        return value.to_string();
    }
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_value(bytes[i + 1]), hex_value(bytes[i + 2]))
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

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

// ---- path helpers ----------------------------------------------------------

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn extension_of(path: &Path) -> Option<String> {
    path.extension()
        .map(|ext| ext.to_string_lossy().into_owned())
}

fn strip_extension_path(path: &Path) -> PathBuf {
    path.with_extension("")
}

/// Split a written target into its stem path and whether it carried the
/// renamed note's extension (`.md` when `extension` is `None`, for rebasing
/// links whose target file is unknown). A trailing `.md` is always treated
/// as the note extension.
fn strip_known_extension<'a>(target: &'a str, extension: Option<&str>) -> (&'a str, bool) {
    for ext in [extension, Some("md")].into_iter().flatten() {
        let suffix = format!(".{ext}");
        if target.len() > suffix.len()
            && target[target.len() - suffix.len()..].eq_ignore_ascii_case(&suffix)
        {
            return (&target[..target.len() - suffix.len()], true);
        }
    }
    (target, false)
}

fn append_extension(stem_path: String, had_extension: bool, new_path: &Path) -> String {
    if had_extension && let Some(ext) = extension_of(new_path) {
        format!("{stem_path}.{ext}")
    } else {
        stem_path
    }
}

fn is_relative_path(path: &str) -> bool {
    path == "." || path == ".." || path.starts_with("./") || path.starts_with("../")
}

/// `path` relative to the vault root, extension stripped, `/`-separated.
fn vault_relative_stem(ctx: &Ctx<'_>, path: &Path) -> Option<String> {
    let root = ctx.vault_root?;
    let stem_path = strip_extension_path(path);
    let relative = stem_path.strip_prefix(root).ok()?;
    Some(path_to_slash(relative))
}

fn path_to_slash(path: &Path) -> String {
    path.components()
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// Lexically resolve `.` and `..` components (no filesystem access, so it
/// works for paths that no longer exist — the old location of a moved note).
fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other @ (Component::Prefix(_) | Component::RootDir | Component::Normal(_)) => {
                out.push(other.as_os_str());
            }
        }
    }
    out
}

/// `target` expressed relative to directory `from_dir`, lexically. `None`
/// when they share no root (e.g. different Windows drives).
fn relative_path(from_dir: &Path, target: &Path) -> Option<PathBuf> {
    let from_dir = normalize_path(from_dir);
    let target = normalize_path(target);
    let from: Vec<_> = from_dir.components().collect();
    let to: Vec<_> = target.components().collect();
    let mut common = 0;
    while common < from.len()
        && common < to.len()
        && from[common].as_os_str() == to[common].as_os_str()
    {
        common += 1;
    }
    // No shared prefix at all between absolute paths means different roots.
    if common == 0 && (from_dir.is_absolute() || target.is_absolute()) {
        // Still fine on Unix when both are absolute (shared `/` is a
        // component, so common would be at least 1); reaching here means
        // one side is relative and the other is not.
        if from_dir.is_absolute() != target.is_absolute() {
            return None;
        }
    }
    let mut out = PathBuf::new();
    for _ in common..from.len() {
        out.push("..");
    }
    for component in &to[common..] {
        out.push(component.as_os_str());
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    Some(out)
}

fn eq_ignore_case(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn path_eq_ignore_case(a: &Path, b: &Path) -> bool {
    eq_ignore_case(
        &path_to_slash(&normalize_path(a)),
        &path_to_slash(&normalize_path(b)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rename(old: &str, new: &str) -> LinkRename {
        LinkRename {
            old_path: PathBuf::from(old),
            new_path: PathBuf::from(new),
            old_stem_unique: true,
            new_stem_unique: true,
        }
    }

    /// Rewrite `content` in `/vault/Index.md` for a rename, returning the
    /// new content (or the original when nothing changed).
    fn run(content: &str, renames: &[LinkRename]) -> String {
        run_from(content, "/vault/Index.md", None, renames)
    }

    fn run_from(
        content: &str,
        source: &str,
        moved_from: Option<&str>,
        renames: &[LinkRename],
    ) -> String {
        rewrite_links(
            content,
            Some(Path::new("/vault")),
            Path::new(source),
            moved_from.map(Path::new),
            renames,
        )
        .map(|outcome| outcome.content)
        .unwrap_or_else(|| content.to_string())
    }

    #[test]
    fn wikilink_bare_alias_heading_block_and_embed() {
        let renames = [rename("/vault/Old.md", "/vault/New.md")];
        assert_eq!(run("See [[Old]].\n", &renames), "See [[New]].\n");
        assert_eq!(run("[[Old|the old one]]", &renames), "[[New|the old one]]");
        assert_eq!(run("[[Old#Section]]", &renames), "[[New#Section]]");
        assert_eq!(run("[[Old#^abc123]]", &renames), "[[New#^abc123]]");
        assert_eq!(
            run("[[Old#Section|alias]]", &renames),
            "[[New#Section|alias]]"
        );
        assert_eq!(run("![[Old]]", &renames), "![[New]]");
        assert_eq!(run("[[old]] and [[OLD]]", &renames), "[[New]] and [[New]]");
        assert_eq!(run("[[ Old | alias ]]", &renames), "[[ New | alias ]]");
        // Table-escaped alias separator is preserved.
        assert_eq!(run("| [[Old\\|alias]] |", &renames), "| [[New\\|alias]] |");
        // Self-heading links and unrelated links are untouched.
        assert_eq!(
            run("[[#Local]] [[Other]]", &renames),
            "[[#Local]] [[Other]]"
        );
    }

    #[test]
    fn wikilink_path_forms_follow_a_move() {
        let renames = [rename("/vault/folder/Old.md", "/vault/other/New.md")];
        assert_eq!(run("[[folder/Old]]", &renames), "[[other/New]]");
        assert_eq!(run("[[folder/Old.md]]", &renames), "[[other/New.md]]");
        assert_eq!(run("[[/folder/Old]]", &renames), "[[/other/New]]");
        assert_eq!(run("[[folder/Old#H|a]]", &renames), "[[other/New#H|a]]");
        // A path to a same-named note elsewhere is not this note.
        assert_eq!(run("[[elsewhere/Old]]", &renames), "[[elsewhere/Old]]");
        // Relative form resolves against the linking note's folder.
        assert_eq!(
            run_from("[[../folder/Old]]", "/vault/sub/Index.md", None, &renames),
            "[[../other/New]]"
        );
        assert_eq!(
            run_from("[[./Old]]", "/vault/folder/Index.md", None, &renames),
            "[[../other/New]]"
        );
    }

    #[test]
    fn wikilink_pure_move_leaves_bare_name_alone() {
        let renames = [rename("/vault/Old.md", "/vault/folder/Old.md")];
        assert_eq!(run("[[Old]]", &renames), "[[Old]]");
        assert_eq!(run("[[Old#H]]", &renames), "[[Old#H]]");
        // But a path-qualified link must follow the file.
        let renames = [rename("/vault/a/Old.md", "/vault/b/Old.md")];
        assert_eq!(run("[[a/Old]]", &renames), "[[b/Old]]");
    }

    #[test]
    fn ambiguous_old_name_only_rewrites_path_links() {
        let mut ambiguous = rename("/vault/a/Old.md", "/vault/a/New.md");
        ambiguous.old_stem_unique = false;
        let renames = [ambiguous];
        assert_eq!(run("[[Old]]", &renames), "[[Old]]");
        assert_eq!(run("[[a/Old]]", &renames), "[[a/New]]");
    }

    #[test]
    fn colliding_new_name_rewrites_bare_link_to_path() {
        let mut colliding = rename("/vault/a/Old.md", "/vault/a/Taken.md");
        colliding.new_stem_unique = false;
        let renames = [colliding];
        assert_eq!(run("[[Old]]", &renames), "[[a/Taken]]");
    }

    #[test]
    fn similar_names_are_not_rewritten() {
        let renames = [rename("/vault/Old.md", "/vault/New.md")];
        let content = "[[Old Town]] [[Older]] [[Old2]] [x](Older.md) [y](Old.md.bak) Old";
        assert_eq!(run(content, &renames), content);
    }

    #[test]
    fn markdown_links_relative_vault_and_encoded() {
        let renames = [rename(
            "/vault/folder/My Note.md",
            "/vault/other/New Note.md",
        )];
        assert_eq!(
            run("[text](folder/My%20Note.md)", &renames),
            "[text](other/New%20Note.md)"
        );
        assert_eq!(
            run_from(
                "[text](../folder/My%20Note.md#Heading)",
                "/vault/sub/Index.md",
                None,
                &renames
            ),
            "[text](../other/New%20Note.md#Heading)"
        );
        assert_eq!(
            run("[text](<folder/My Note.md> \"A title\")", &renames),
            "[text](<other/New Note.md> \"A title\")"
        );
        assert_eq!(
            run("[text](/folder/My%20Note.md)", &renames),
            "[text](/other/New%20Note.md)"
        );
        // Extensionless destination stays extensionless.
        assert_eq!(
            run("[text](folder/My%20Note)", &renames),
            "[text](other/New%20Note)"
        );
        // External and anchor-only destinations are untouched.
        let content = "[a](https://example.com/My%20Note.md) [b](#local) [c](mailto:x@y.z)";
        assert_eq!(run(content, &renames), content);
    }

    #[test]
    fn markdown_bare_name_means_sibling_not_vault_root() {
        // `Old.md` written in a subfolder resolves to the sibling file, so
        // renaming the root note must not steal it.
        let renames = [rename("/vault/Old.md", "/vault/New.md")];
        assert_eq!(
            run_from("[x](Old.md)", "/vault/sub/Index.md", None, &renames),
            "[x](Old.md)"
        );
        assert_eq!(run("[x](Old.md)", &renames), "[x](New.md)");
        assert_eq!(run("[x](./Old.md)", &renames), "[x](./New.md)");
    }

    #[test]
    fn markdown_reference_definitions() {
        let renames = [rename("/vault/Old.md", "/vault/New.md")];
        assert_eq!(
            run("[see][ref]\n\n[ref]: Old.md \"Title\"\n", &renames),
            "[see][ref]\n\n[ref]: New.md \"Title\"\n"
        );
        // Footnote definitions are prose.
        assert_eq!(
            run("[^1]: Old.md is a file\n", &renames),
            "[^1]: Old.md is a file\n"
        );
    }

    #[test]
    fn code_fences_and_inline_code_are_not_rewritten() {
        let renames = [rename("/vault/Old.md", "/vault/New.md")];
        let content = "[[Old]]\n\n```markdown\n[[Old]] and [x](Old.md)\n```\n\n`[[Old]]` but [[Old]]\n\n~~~\n[[Old]]\n~~~\n";
        let expected = "[[New]]\n\n```markdown\n[[Old]] and [x](Old.md)\n```\n\n`[[Old]]` but [[New]]\n\n~~~\n[[Old]]\n~~~\n";
        assert_eq!(run(content, &renames), expected);
        // Double-backtick span containing a single backtick and a link.
        assert_eq!(
            run("`` ` [[Old]] `` [[Old]]", &renames),
            "`` ` [[Old]] `` [[New]]"
        );
        // Unclosed fence: the rest of the note is code.
        assert_eq!(run("```\n[[Old]]\n", &renames), "```\n[[Old]]\n");
    }

    #[test]
    fn moved_note_outgoing_relative_links_are_rebased() {
        // The renamed note itself: its links to siblings, parents and
        // images must still resolve from the new folder, and a self-link
        // follows the rename.
        let renames = [rename("/vault/a/Old.md", "/vault/b/c/New.md")];
        let content = "[sibling](Sibling.md) [up](../Top.md) ![img](pic.png) [[Old]] [self](Old.md) [[../Top]] [web](https://example.com/x) [[Sibling]]";
        let expected = "[sibling](../../a/Sibling.md) [up](../../Top.md) ![img](../../a/pic.png) [[New]] [self](New.md) [[../../Top]] [web](https://example.com/x) [[Sibling]]";
        assert_eq!(
            run_from(
                content,
                "/vault/b/c/New.md",
                Some("/vault/a/Old.md"),
                &renames
            ),
            expected
        );
    }

    #[test]
    fn multiple_renames_and_replacement_count() {
        // A folder move is a batch of per-note renames.
        let renames = [
            rename("/vault/a/One.md", "/vault/b/One.md"),
            rename("/vault/a/Two.md", "/vault/b/Two.md"),
        ];
        let outcome = rewrite_links(
            "[[a/One]] [[a/Two]] [x](a/One.md) [[One]]",
            Some(Path::new("/vault")),
            Path::new("/vault/Index.md"),
            None,
            &renames,
        );
        assert_eq!(
            outcome,
            Some(RewriteOutcome {
                content: "[[b/One]] [[b/Two]] [x](b/One.md) [[One]]".to_string(),
                replacements: 3,
            })
        );
    }

    #[test]
    fn no_match_returns_none_and_preserves_line_endings() {
        let renames = [rename("/vault/Old.md", "/vault/New.md")];
        assert_eq!(
            rewrite_links(
                "nothing here\r\n[[Other]]\r\n",
                Some(Path::new("/vault")),
                Path::new("/vault/Index.md"),
                None,
                &renames,
            ),
            None
        );
        assert_eq!(run("[[Old]]\r\nnext\r\n", &renames), "[[New]]\r\nnext\r\n");
    }

    #[test]
    fn frontmatter_links_are_rewritten() {
        let renames = [rename("/vault/Old.md", "/vault/New.md")];
        assert_eq!(
            run("---\nrelated: \"[[Old]]\"\n---\nBody [[Old]]\n", &renames),
            "---\nrelated: \"[[New]]\"\n---\nBody [[New]]\n"
        );
    }

    #[test]
    fn escaped_and_malformed_links_are_left_alone() {
        let renames = [rename("/vault/Old.md", "/vault/New.md")];
        let content = "\\[[Old]] [[Old] [x](Old.md [y] (Old.md)";
        assert_eq!(run(content, &renames), content);
    }

    #[test]
    fn rename_into_subfolder_keeps_alias_and_counts_each_link() {
        let renames = [rename("/vault/Old.md", "/vault/projects/New.md")];
        let outcome = rewrite_links(
            "[[Old|keep me]] and [[Old]] and [[Unrelated]]\n",
            Some(Path::new("/vault")),
            Path::new("/vault/Index.md"),
            None,
            &renames,
        )
        .expect("links rewritten");
        assert_eq!(outcome.replacements, 2);
        assert!(outcome.content.contains("keep me"), "{}", outcome.content);
        assert!(
            outcome.content.contains("[[Unrelated]]"),
            "{}",
            outcome.content
        );
        assert!(!outcome.content.contains("[[Old"), "{}", outcome.content);
    }
}
