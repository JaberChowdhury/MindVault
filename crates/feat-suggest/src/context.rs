//! Caret context: what the editor hands over, and the suppression
//! rules that keep ghost text out of code, URLs, wikilinks, math
//! and frontmatter. Pure text analysis over the text before the
//! caret; the editor only says which kind of block the caret is
//! in and whether a code/link mark covers it.

/// Which kind of text the caret sits in (blocks mode). In a
/// text-buffer mode (source / live preview) the caret text is the
/// whole markdown source and `Context::source` is set instead;
/// fences and frontmatter are then detected from the text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BlockKind {
    #[default]
    Prose,
    Code,
    Math,
    Html,
    Other,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Context<'a> {
    /// Text before the caret: the block's text (blocks mode) or
    /// the whole source up to the caret (text-buffer modes).
    pub before: &'a str,
    /// First char after the caret, if any.
    pub after: Option<char>,
    pub kind: BlockKind,
    /// `before` is markdown source, not rendered block text:
    /// scan it for fences, frontmatter and display math.
    pub source: bool,
    /// A code/link/wikilink mark covers the caret (blocks mode).
    pub marked: bool,
}

/// The analysed caret: the partial word being typed, the words
/// before it, and how the suggestion should be shaped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caret {
    /// Partial word before the caret, as typed (may be empty for
    /// next-word prediction after a space).
    pub prefix: String,
    /// Byte offset of `prefix` within `Context::before`.
    pub prefix_start: usize,
    /// Up to two words before the prefix, lowercased, nearest
    /// last. Empty at a sentence/line start.
    pub prev: Vec<String>,
    /// The prefix follows `#`: complete tag names only.
    pub tag: bool,
    /// Sentence start: capitalise a next-word suggestion.
    pub sentence_start: bool,
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphabetic() || ch == '\''
}

/// Analyse the caret, or `None` where no ghost may appear.
pub fn analyse(ctx: &Context) -> Option<Caret> {
    if ctx.kind != BlockKind::Prose || ctx.marked {
        return None;
    }
    // Mid-word: a ghost would splice into the word's tail.
    if ctx
        .after
        .is_some_and(|ch| ch.is_alphanumeric() || ch == '\'')
    {
        return None;
    }
    let before = ctx.before;
    if ctx.source && in_source_suppressed(before) {
        return None;
    }
    let line_start = before.rfind('\n').map_or(0, |at| at + 1);
    let line = &before[line_start..];
    if line_suppressed(line) {
        return None;
    }
    // The partial word: trailing word chars (hyphen included when
    // internal, so "well-" completes "well-known").
    let mut start = before.len();
    for (at, ch) in before.char_indices().rev() {
        if is_word_char(ch) || (ch == '-' && at > line_start) {
            start = at;
        } else {
            break;
        }
    }
    let prefix = &before[start..];
    let prefix = prefix.trim_start_matches(['-', '\'']);
    let start = before.len() - prefix.len();
    let char_before = before[..start].chars().next_back();
    // A word glued to a path, address, number or command is not
    // prose: `example.com/sep`, `user@sep`, `v1.sep`, `\sep`.
    if matches!(char_before, Some('/' | '@' | '.' | '\\' | '$' | '`' | '~')) {
        return None;
    }
    if prefix.chars().any(|ch| ch.is_numeric()) {
        return None;
    }
    let tag = char_before == Some('#')
        && before[..start - 1]
            .chars()
            .next_back()
            .is_none_or(|ch| ch.is_whitespace() || ch == '(');
    if char_before == Some('#') && !tag {
        return None; // `a#b` is not a tag being typed
    }
    // Previous words on this line, stopping at sentence ends.
    let head = &before[line_start..start];
    let mut prev: Vec<String> = Vec::new();
    let mut sentence_start = head.trim().is_empty()
        || head
            .trim_end()
            .ends_with(['.', '!', '?', ':', ';', '(', '"', '“']);
    for word in head
        .split(|ch: char| !is_word_char(ch) && ch != '-')
        .filter(|word| !word.is_empty())
    {
        prev.push(word.trim_matches(['-', '\'']).to_lowercase());
    }
    // A sentence boundary inside the head resets the n-gram
    // context: only words after the last terminator count, and
    // the prefix itself starts a sentence when nothing follows
    // the terminator but the prefix.
    if let Some(at) = head.rfind(['.', '!', '?']) {
        let tail = &head[at + 1..];
        let tail_words = tail
            .split(|ch: char| !is_word_char(ch) && ch != '-')
            .filter(|word| !word.is_empty())
            .count();
        if tail_words == 0 {
            prev.clear();
            sentence_start = true;
        } else {
            prev = prev.split_off(prev.len().saturating_sub(tail_words));
            sentence_start = false;
        }
    }
    prev.retain(|word| !word.is_empty());
    let prev = prev.split_off(prev.len().saturating_sub(2));
    Some(Caret {
        prefix: prefix.to_string(),
        prefix_start: start,
        prev,
        tag,
        sentence_start,
    })
}

/// Line-level suppression: inline code, inline math, wikilinks,
/// link destinations, HTML tags and `%%comments%%` that are open
/// at the caret (the line's end). Counts are over the line before
/// the caret, which is where the caret is.
fn line_suppressed(line: &str) -> bool {
    // Inline code: an odd run of backticks. A fence line itself
    // (``` at line start) is handled by the source scan; in
    // blocks mode a code block never reaches here.
    let backticks = line.matches('`').count();
    if backticks % 2 == 1 {
        return true;
    }
    // Wikilink / embed open and not closed: `[[sep`, `![[sep`.
    if let Some(open) = line.rfind("[[")
        && !line[open..].contains("]]")
    {
        return true;
    }
    // Link destination: `[text](sep` — the `](` is unclosed.
    if let Some(open) = line.rfind("](")
        && !line[open..].contains(')')
    {
        return true;
    }
    // Reference-style destination / footnote: `[label]: sep`.
    // (A plain colon after a word is prose; require the bracket.)
    if line.trim_start().starts_with('[') && line.contains("]:") {
        return true;
    }
    // HTML tag open: `<span sep`.
    if let Some(open) = line.rfind('<')
        && !line[open..].contains('>')
        && line[open + 1..]
            .chars()
            .next()
            .is_some_and(|ch| ch.is_alphabetic() || ch == '/')
    {
        return true;
    }
    // Obsidian comment: `%%sep`.
    if line.matches("%%").count() % 2 == 1 {
        return true;
    }
    // Inline math: an odd number of unescaped `$`. `$$` display
    // math on the line counts as two and is caught by the source
    // scan when it spans lines; a lone `$$sep` is odd-`$` twice
    // over only if written `$$ sep`… count `$$` as an opener.
    let dollars = line
        .char_indices()
        .filter(|&(at, ch)| {
            ch == '$'
                && (at == 0 || !line[..at].ends_with('\\'))
                // `$5` is currency, not math.
                && !line[at + 1..].starts_with(|c: char| c.is_numeric())
        })
        .count();
    if dollars % 2 == 1 {
        return true;
    }
    // Bare URL or address being typed: the current token.
    let token = line.rsplit(char::is_whitespace).next().unwrap_or("");
    token.contains("://") || token.starts_with("www.") || token.contains('@')
}

/// Source-level suppression: YAML frontmatter at the top, fenced
/// code blocks and display-math blocks enclosing the caret.
/// Scans lines before the caret's line; the caret line itself is
/// judged by `line_suppressed`.
fn in_source_suppressed(before: &str) -> bool {
    let mut lines = before.split('\n').peekable();
    // Frontmatter: `---` first line, caret before the closing
    // `---`/`...` line.
    let first = lines.peek().copied().unwrap_or("");
    let mut in_frontmatter = first.trim_end() == "---";
    let mut fence: Option<(char, usize)> = None;
    let mut in_math = false;
    let all: Vec<&str> = before.split('\n').collect();
    for (ix, line) in all.iter().enumerate() {
        let last = ix + 1 == all.len();
        let trimmed = line.trim_start();
        if in_frontmatter {
            if ix > 0 && matches!(trimmed.trim_end(), "---" | "...") {
                in_frontmatter = false;
            }
            if last {
                return true;
            }
            continue;
        }
        // Fence open/close: ``` or ~~~ (3+), info string allowed
        // on open only, which this approximation ignores.
        let fence_char = ['`', '~']
            .into_iter()
            .find(|&ch| trimmed.starts_with(&ch.to_string().repeat(3)));
        if let Some(ch) = fence_char {
            let run = trimmed.chars().take_while(|&c| c == ch).count();
            match fence {
                None => {
                    if last {
                        return true; // typing the fence itself
                    }
                    fence = Some((ch, run));
                }
                Some((open_ch, open_run)) if open_ch == ch && run >= open_run => {
                    fence = None;
                }
                _ => {}
            }
            continue;
        }
        if fence.is_some() {
            if last {
                return true;
            }
            continue;
        }
        // Display math block: a line that is only `$$` (or starts
        // with it) toggles. Inline `$$x$$` on one line is closed
        // by its second `$$` and does not toggle.
        let dollars = line.matches("$$").count();
        if dollars % 2 == 1 {
            if last {
                return true;
            }
            in_math = !in_math;
            continue;
        }
        if in_math && last {
            return true;
        }
    }
    in_frontmatter || fence.is_some() || in_math
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn prose(before: &str) -> Option<Caret> {
        analyse(&Context {
            before,
            ..Context::default()
        })
    }
    fn source(before: &str) -> Option<Caret> {
        analyse(&Context {
            before,
            source: true,
            ..Context::default()
        })
    }

    #[test]
    fn extracts_prefix_and_prev_words() {
        let caret = prose("the quick brown fox jum").unwrap();
        assert_eq!(caret.prefix, "jum");
        assert_eq!(caret.prev, ["brown", "fox"]);
        assert!(!caret.sentence_start);
        let caret = prose("Done. Next sen").unwrap();
        assert_eq!(caret.prev, ["next"]);
        let caret = prose("").unwrap();
        assert_eq!(caret.prefix, "");
        assert!(caret.sentence_start);
        let caret = prose("well-").unwrap();
        assert_eq!(caret.prefix, "well-");
        let caret = prose("see #proj").unwrap();
        assert!(caret.tag);
    }

    #[test]
    fn suppresses_non_prose_lines() {
        for before in [
            "run `car",
            "see [[Proj",
            "see [text](https://exam",
            "the $x + alp",
            "a <span cla",
            "note %%hid",
            "go to https://example.com/sep",
            "mail user@exam",
            "path/to/fi",
            "version v1.sep",
        ] {
            assert!(prose(before).is_none(), "{before:?} should suppress");
        }
        // Closed constructs are prose again.
        assert!(prose("run `cargo` then wri").is_some());
        assert!(prose("see [[Project]] and wri").is_some());
        assert!(prose("costs $5 and wri").is_some(), "currency is prose");
    }

    #[test]
    fn suppresses_source_regions() {
        assert!(source("---\ntitle: sep").is_none(), "frontmatter");
        assert!(source("---\ntitle: x\n---\n\nwri").is_some());
        assert!(source("text\n\n```rust\nlet sep").is_none(), "fence");
        assert!(source("text\n\n```\ncode\n```\n\nwri").is_some());
        assert!(source("$$\nx + alp").is_none(), "display math");
        assert!(source("$$\nx\n$$\n\nwri").is_some());
        assert!(source("# Heading\n\nprose wri").is_some());
    }

    #[test]
    fn suppresses_block_kinds_marks_and_mid_word() {
        for kind in [BlockKind::Code, BlockKind::Math, BlockKind::Html] {
            assert!(
                analyse(&Context {
                    before: "sep",
                    kind,
                    ..Context::default()
                })
                .is_none()
            );
        }
        assert!(
            analyse(&Context {
                before: "sep",
                marked: true,
                ..Context::default()
            })
            .is_none()
        );
        assert!(
            analyse(&Context {
                before: "sep",
                after: Some('a'),
                ..Context::default()
            })
            .is_none(),
            "mid-word"
        );
    }
}
