//! Typed markdown prefixes and inline rules.

use super::*;

/// A markdown prefix typed at the start of a block, and what it turns it into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shortcut {
    Heading(u8),
    Bullet,
    Ordered,
    Task(bool),
    Quote,
    Code,
    Rule,
    /// `[^label]: ` — the label is the prefix's, carried because the
    /// prefix itself is stripped before the block turns.
    FootnoteDefinition(String),
    Math,
}

/// The setext level an underline spells: `===` is an H1, `---` an H2.
/// CommonMark allows any number of the one character, with up to three
/// leading spaces and trailing spaces; anything else is literal text.
pub fn setext_level(text: &str) -> Option<u8> {
    let trimmed = text.trim_end();
    let indent = trimmed.len() - trimmed.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let body = trimmed.trim_start_matches(' ');
    match body.chars().next()? {
        '=' if body.bytes().all(|byte| byte == b'=') => Some(1),
        '-' if body.bytes().all(|byte| byte == b'-') => Some(2),
        _ => None,
    }
}

impl Doc {
    /// Block `ix` is a setext underline (`====` / `----`) typed under a
    /// paragraph: that paragraph becomes the heading and the underline
    /// block becomes the empty paragraph Enter would have opened under
    /// it. Answers the heading's level, or `None` when this is not a
    /// setext heading — no paragraph directly above (a blank block in
    /// between is CommonMark's blank line, and the underline is literal
    /// text or, for `---`, a thematic break), a different indent or
    /// quote, or an underline that is not one.
    ///
    /// The parser already reads this spelling from a file; this is the
    /// typed half, the way [`shortcut`] is for `# `. It fires on Enter
    /// rather than on the first `=`, so the underline can be typed to
    /// any length first — the same point Typora converts at.
    pub fn setext_heading(&mut self, ix: usize) -> Option<u8> {
        let level = setext_level(&self.blocks.get(ix)?.text_at(Part::Body)?.text)?;
        let underline = self.blocks.get(ix)?;
        if !matches!(underline.kind, BlockKind::Paragraph(_)) || ix == 0 {
            return None;
        }
        let above = self.blocks.get(ix - 1)?;
        let BlockKind::Paragraph(text) = &above.kind else {
            return None;
        };
        if text.text.trim().is_empty()
            || above.indent != underline.indent
            || above.quote != underline.quote
        {
            return None;
        }
        // A multi-line paragraph is one heading, flattened the way the
        // parser flattens it.
        let mut text = text.clone();
        crate::parse::collapse_to_one_line(&mut text);
        self.blocks[ix - 1].kind = BlockKind::Heading { level, text };
        self.blocks[ix].kind = BlockKind::Paragraph(Text::default());
        self.repair();
        Some(level)
    }

    /// Whether block `ix` sits directly under a paragraph a `---` typed
    /// in it would underline — so the rule shortcut must wait for Enter
    /// to make it an H2 instead of spending it on a thematic break.
    /// CommonMark gives the setext reading precedence over the break.
    pub fn underlines_paragraph(&self, ix: usize) -> bool {
        let (Some(block), Some(above)) = (
            self.blocks.get(ix),
            ix.checked_sub(1).and_then(|ix| self.blocks.get(ix)),
        ) else {
            return false;
        };
        matches!(&above.kind, BlockKind::Paragraph(text) if !text.text.trim().is_empty())
            && above.indent == block.indent
            && above.quote == block.quote
    }

    /// Turn block `ix` the way a typed prefix says, keeping its text. A quote
    /// is the block's [`Block::quote`] and leaves its kind alone.
    pub fn apply(&mut self, ix: usize, shortcut: Shortcut) {
        let text = Text::default;
        let kind = match shortcut {
            Shortcut::Heading(level) => BlockKind::Heading {
                level,
                text: text(),
            },
            Shortcut::Bullet => BlockKind::Bullet(text()),
            Shortcut::Ordered => BlockKind::Ordered {
                number: 1,
                text: text(),
            },
            Shortcut::Task(checked) => BlockKind::Task {
                checked,
                text: text(),
            },
            Shortcut::Quote => return self.set_quote(ix, Some(Quoted::default())),
            Shortcut::Code => BlockKind::Code {
                language: None,
                code: text(),
                height: None,
            },
            Shortcut::Rule => BlockKind::Rule,
            Shortcut::FootnoteDefinition(label) => BlockKind::FootnoteDefinition {
                label,
                text: text(),
            },
            Shortcut::Math => BlockKind::Math { tex: text() },
        };
        self.set_kind(ix, kind);
    }
}

/// Match a markdown prefix at the start of a block, returning it and how many
/// bytes it occupied.
///
/// This is the input side of the same vocabulary [`crate::parse`] reads: typing
/// `## ` makes a heading because pasting `## ` would have. Order matters — a
/// task marker is a bullet with more on the end.
pub fn shortcut(text: &str) -> Option<(Shortcut, usize)> {
    const PREFIXES: &[(&str, Shortcut)] = &[
        ("- [ ] ", Shortcut::Task(false)),
        ("- [x] ", Shortcut::Task(true)),
        ("###### ", Shortcut::Heading(6)),
        ("##### ", Shortcut::Heading(5)),
        ("#### ", Shortcut::Heading(4)),
        ("### ", Shortcut::Heading(3)),
        ("## ", Shortcut::Heading(2)),
        ("# ", Shortcut::Heading(1)),
        ("- ", Shortcut::Bullet),
        ("* ", Shortcut::Bullet),
        ("+ ", Shortcut::Bullet),
        ("1. ", Shortcut::Ordered),
        ("> ", Shortcut::Quote),
        ("```", Shortcut::Code),
        ("---", Shortcut::Rule),
        // `$$` at the start of a block is display math, as in Obsidian:
        // the block turns and the TeX is typed into it, no closing
        // delimiter needed (the serializer writes both).
        ("$$", Shortcut::Math),
    ];
    if let Some((label, len)) = footnote_definition_prefix(text) {
        return Some((Shortcut::FootnoteDefinition(label.to_string()), len));
    }
    PREFIXES
        .iter()
        .find(|(prefix, _)| text.starts_with(prefix))
        .map(|(prefix, shortcut)| (shortcut.clone(), prefix.len()))
}

/// A `[^label]: ` prefix: its label and the bytes it occupies. The label
/// is what a footnote label may hold — no whitespace, no brackets — so
/// typing the colon and space is what commits it, the way the space after
/// `##` commits a heading.
fn footnote_definition_prefix(text: &str) -> Option<(&str, usize)> {
    let rest = text.strip_prefix("[^")?;
    let end = rest.find("]: ")?;
    let label = &rest[..end];
    (!label.is_empty()
        && !label
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '[' | ']')))
    .then_some((label, end + 5))
}

/// A footnote reference just typed, ending at the caret: the range it
/// covers and its label. Unlike the delimiter rules above, nothing is
/// removed — the spelling is the text a [`Mark::FootnoteRef`] stands over,
/// so typing the closing bracket is what marks it.
pub fn footnote_rule(text: &str, caret: usize) -> Option<(Range<usize>, String)> {
    let head = text.get(..caret)?;
    let open = head.rfind("[^")?;
    let label = head[open + 2..].strip_suffix(']')?;
    (!label.is_empty()
        && !label
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '[' | ']')))
    .then(|| (open..caret, label.to_string()))
}

/// A closing inline delimiter just typed, and the run it closes.
///
/// The inline half of the same vocabulary [`shortcut`] covers: typing the last
/// `*` of `**bold**` makes it bold because pasting `**bold**` would have.
/// Returns the opening delimiter's range and the text between it and the caret;
/// the closing delimiter is `inner.end..caret`.
pub fn inline_rule(text: &str, caret: usize) -> Option<(Range<usize>, Range<usize>, Mark)> {
    inline_rule_with(text, caret, &crate::Marks::default())
}

/// [`inline_rule`] with the app's own marks — typing the closing
/// `==` of a highlight collapses it the way `**` collapses, where
/// the app registered the delimiter.
pub fn inline_rule_with(
    text: &str,
    caret: usize,
    marks: &crate::Marks,
) -> Option<(Range<usize>, Range<usize>, Mark)> {
    let head = text.get(..caret)?;
    // Longest first — `**` is bold, and only what is left of it is italic.
    let mut delimiters: Vec<(&str, Mark)> = vec![
        ("**", Mark::Bold),
        ("__", Mark::Bold),
        ("~~", Mark::Strike),
        ("$$", Mark::Math { display: true }),
        ("$", Mark::Math { display: false }),
        ("`", Mark::Code),
        ("_", Mark::Italic),
        ("*", Mark::Italic),
    ];
    for entry in marks.sorted() {
        delimiters.push((&entry.delimiter, Mark::Custom(entry.name.to_string())));
    }
    delimiters.sort_by_key(|(delimiter, _)| std::cmp::Reverse(delimiter.len()));
    for (delimiter, mark) in delimiters {
        let Some(closes) = head.strip_suffix(delimiter) else {
            continue;
        };
        let Some(open) = closes.rfind(delimiter) else {
            continue;
        };
        // `**bold*` is one keystroke from closing. Reading its second opening
        // star as italic's spends it, and the star still to come then finds no
        // `**` to close. The same holds for `__bold_`.
        if matches!(delimiter, "*" | "_") && text[..open].ends_with(delimiter) {
            continue;
        }
        // A lone `$` that is half of a `$$` is not an inline opener:
        // `$$x$` is one keystroke from display math, and spending the
        // first closing dollar on inline math strands the second. An
        // escaped opener (`\$x$`) is the author saying "literal".
        if delimiter == "$" && (closes[..open].ends_with('$') || closes[..open].ends_with('\\')) {
            continue;
        }
        if delimiter == "$$" && closes[..open].ends_with('\\') {
            continue;
        }
        let inner = open + delimiter.len()..closes.len();
        let Some(body) = text.get(inner.clone()).filter(|body| !body.is_empty()) else {
            continue;
        };
        // Emphasis cannot open or close against whitespace, so a mark reaching
        // over one has no spelling and [`Text::normalize_marks`] would shrink
        // it straight back off. A rule that fires and vanishes is worse than
        // one that does not fire.
        if body.starts_with(char::is_whitespace) || body.ends_with(char::is_whitespace) {
            continue;
        }
        // An underscore inside a word is not emphasis in CommonMark, which is
        // the only reason `snake_case_names` survive being typed.
        if delimiter.starts_with('_')
            && text[..open]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric)
        {
            continue;
        }
        return Some((open..open + delimiter.len(), inner, mark));
    }
    None
}
