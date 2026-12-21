//! Auto-pairing: the closing half of a bracket, quote or markdown
//! delimiter, inserted when its opening half is typed.
//!
//! Pure over one run of text — the editor asks what a typed character
//! means where the caret stands and carries the answer out. The rules
//! are Obsidian's "Auto pair brackets" and "Auto pair markdown syntax"
//! as one switch:
//!
//! - `(` `[` `{` pair with their closing bracket, and typing the
//!   closing bracket over the one already there steps over it instead
//!   of doubling it. `[[` therefore grows `]]` one bracket at a time,
//!   which is the wikilink the second `[` was reaching for.
//! - The symmetric delimiters — `*` `_` `~` `=` `$` `` ` `` `%` and
//!   the quotes — pair only where they can open: after whitespace, an
//!   opening bracket, another delimiter, or nothing. Inside a word
//!   they are literal, so `snake_case`, `don't` and `2*3` type as
//!   written. Typing one where its closing half already stands steps
//!   over it (`**bold|**` then `*` closes), except where the pair is
//!   still empty and opening (`*|*` then `*` is `**|**`, bold being
//!   typed, not italic being closed).
//! - Typing any of them over a selection wraps the selection, so
//!   `*` twice over a word is `**word**`.
//! - Backspace between an empty pair takes both halves
//!   ([`pair_backspace`]).
//!
//! `markdown_syntax` is false inside a code fence's body, where `*`
//! is a multiplication and only brackets and quotes pair. The source
//! view is markdown, so it pairs everything.

use std::ops::Range;

/// What typing one character should do, beyond inserting it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairAction {
    /// Insert the character alone.
    Literal,
    /// Insert the character and this closing half after it, leaving
    /// the caret between them.
    Pair(&'static str),
    /// Insert nothing: the closing half is already under the caret,
    /// so step over it.
    TypeOver,
    /// Wrap the selection in the character and this closing half,
    /// keeping the selection on the text inside.
    Wrap(&'static str),
}

/// The closing half of `typed`, where it has one.
fn closing(typed: char, markdown_syntax: bool) -> Option<&'static str> {
    Some(match typed {
        '(' => ")",
        '[' => "]",
        '{' => "}",
        '"' => "\"",
        '\'' => "'",
        '`' if markdown_syntax => "`",
        '*' if markdown_syntax => "*",
        '_' if markdown_syntax => "_",
        '~' if markdown_syntax => "~",
        '=' if markdown_syntax => "=",
        '$' if markdown_syntax => "$",
        '%' if markdown_syntax => "%",
        _ => return None,
    })
}

/// Whether `typed` is a closing bracket with no opening meaning of
/// its own.
fn is_closer(typed: char) -> bool {
    matches!(typed, ')' | ']' | '}')
}

/// Whether the character before the caret lets a symmetric delimiter
/// open here. `None` — the start of the text — opens.
fn can_open(before: Option<char>) -> bool {
    before.is_none_or(|c| {
        c.is_whitespace()
            || matches!(
                c,
                '(' | '['
                    | '{'
                    | '<'
                    | '"'
                    | '\''
                    | '*'
                    | '_'
                    | '~'
                    | '='
                    | '$'
                    | '`'
                    | '%'
                    | '>'
                    | ':'
                    | ';'
                    | ','
                    | '-'
                    | '/'
                    | '|'
                    | '\\'
            )
    })
}

/// Whether the run of `typed` ending at `caret` stands in opening
/// position: what precedes the run could itself open. This is what
/// tells `*|*` (bold being typed, pair again) from `**bold*|*`
/// (bold being closed, step over).
fn opening_run(text: &str, caret: usize, typed: char) -> bool {
    let head = &text[..caret];
    let run = head.len() - head.trim_end_matches(typed).len();
    if run == 0 {
        return false;
    }
    can_open(text[..caret - run].chars().next_back())
}

/// What typing `typed` at `selection` in `text` should do.
pub fn pair_action(
    text: &str,
    selection: Range<usize>,
    typed: char,
    markdown_syntax: bool,
) -> PairAction {
    let (start, end) = (
        selection.start.min(text.len()),
        selection.end.min(text.len()),
    );
    if !text.is_char_boundary(start) || !text.is_char_boundary(end) {
        return PairAction::Literal;
    }
    // An escaped delimiter is the author saying "literal".
    let head = &text[..start];
    if head.chars().rev().take_while(|&c| c == '\\').count() % 2 == 1 {
        return PairAction::Literal;
    }
    let next = text[end..].chars().next();
    if is_closer(typed) {
        return if start == end && next == Some(typed) {
            PairAction::TypeOver
        } else {
            PairAction::Literal
        };
    }
    let Some(close) = closing(typed, markdown_syntax) else {
        return PairAction::Literal;
    };
    if start != end {
        // Wrapping is the point of selecting first; even a quote,
        // which would not pair mid-word at a caret, wraps.
        return PairAction::Wrap(close);
    }
    let before = head.chars().next_back();
    if matches!(typed, '(' | '[' | '{') {
        // A bracket pairs wherever it is typed — after a word it is
        // `foo(|)`, a footnote's `[^|]`, an index's `a[|]`.
        return PairAction::Pair(close);
    }
    // Symmetric delimiters from here.
    if next == Some(typed) {
        // The closing half is already here. Step over it — unless
        // the pair is empty and still opening, where typing the
        // delimiter again is reaching for the doubled form:
        // `*|*` → `**|**`, `=|=` → `==|==`, `$|$` → `$$|$$`.
        if before == Some(typed) && opening_run(text, start, typed) {
            return PairAction::Pair(close);
        }
        return PairAction::TypeOver;
    }
    // Directly after the same delimiter with no closing half ahead,
    // the typed character is completing or closing by hand (`*|`
    // then `*` is `**|`); pairing would strand a third.
    if before == Some(typed) {
        return PairAction::Literal;
    }
    if can_open(before) {
        PairAction::Pair(close)
    } else {
        PairAction::Literal
    }
}

/// The range backspace should take at `caret` when it stands inside
/// an empty pair — both halves, so no orphan closing delimiter is
/// left behind. `None` where there is no empty pair to take.
pub fn pair_backspace(text: &str, caret: usize, markdown_syntax: bool) -> Option<Range<usize>> {
    if caret > text.len() || !text.is_char_boundary(caret) {
        return None;
    }
    // Doubled delimiters first: `** | **` is bold's empty pair, and
    // taking one star from each side would leave `*|*` behind.
    let doubled: &[&str] = if markdown_syntax {
        &["**", "__", "~~", "==", "$$", "``", "%%", "[["]
    } else {
        &[]
    };
    for pair in doubled.iter().copied() {
        let close = if pair == "[[" { "]]" } else { pair };
        if text[..caret].ends_with(pair) && text[caret..].starts_with(close) {
            return Some(caret - pair.len()..caret + close.len());
        }
    }
    let before = text[..caret].chars().next_back()?;
    let after = text[caret..].chars().next()?;
    let paired = matches!(
        (before, after),
        ('(', ')') | ('[', ']') | ('{', '}') | ('"', '"') | ('\'', '\'')
    ) || (markdown_syntax
        && before == after
        && matches!(before, '`' | '*' | '_' | '~' | '=' | '$' | '%'));
    paired.then(|| caret - before.len_utf8()..caret + after.len_utf8())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str, caret: usize, typed: char) -> PairAction {
        pair_action(text, caret..caret, typed, true)
    }

    #[test]
    fn brackets_pair_and_close_over() {
        assert_eq!(at("", 0, '('), PairAction::Pair(")"));
        assert_eq!(at("foo", 3, '('), PairAction::Pair(")"));
        assert_eq!(at("()", 1, ')'), PairAction::TypeOver);
        assert_eq!(at("()", 0, ')'), PairAction::Literal);
        assert_eq!(at("a[", 2, '['), PairAction::Pair("]"));
        // `[[` grows `]]`: the second `[` pairs inside the first.
        assert_eq!(at("[]", 1, '['), PairAction::Pair("]"));
        assert_eq!(at("[[]]", 2, ']'), PairAction::TypeOver);
        assert_eq!(at("[[]]", 3, ']'), PairAction::TypeOver);
    }

    #[test]
    fn symmetric_delimiters_open_and_double() {
        assert_eq!(at("", 0, '*'), PairAction::Pair("*"));
        assert_eq!(at("*", 1, '*'), PairAction::Literal);
        assert_eq!(at("**", 1, '*'), PairAction::Pair("*"));
        assert_eq!(at("a ", 2, '*'), PairAction::Pair("*"));
        assert_eq!(at("a **", 3, '*'), PairAction::Pair("*"));
        assert_eq!(at("", 0, '='), PairAction::Pair("="));
        assert_eq!(at("=", 0, '='), PairAction::TypeOver);
        assert_eq!(at("==", 1, '='), PairAction::Pair("="));
        assert_eq!(at("$$", 1, '$'), PairAction::Pair("$"));
        assert_eq!(at("``", 1, '`'), PairAction::Pair("`"));
        assert_eq!(at("~~", 1, '~'), PairAction::Pair("~"));
        assert_eq!(at("(x", 1, '*'), PairAction::Pair("*"));
    }

    #[test]
    fn closing_steps_over() {
        assert_eq!(at("**bold**", 6, '*'), PairAction::TypeOver);
        assert_eq!(at("**bold**", 7, '*'), PairAction::TypeOver);
        assert_eq!(at("*it*", 3, '*'), PairAction::TypeOver);
        assert_eq!(at("==hi==", 4, '='), PairAction::TypeOver);
        assert_eq!(at("==hi==", 5, '='), PairAction::TypeOver);
        assert_eq!(at("`code`", 5, '`'), PairAction::TypeOver);
        assert_eq!(at("\"hi\"", 3, '"'), PairAction::TypeOver);
        assert_eq!(at("$x$", 2, '$'), PairAction::TypeOver);
    }

    #[test]
    fn inside_a_word_is_literal() {
        assert_eq!(at("snake", 5, '_'), PairAction::Literal);
        assert_eq!(at("don", 3, '\''), PairAction::Literal);
        assert_eq!(at("2", 1, '*'), PairAction::Literal);
        assert_eq!(at("a=b", 1, '='), PairAction::TypeOver);
        assert_eq!(at("hi", 2, '"'), PairAction::Literal);
        // An escaped opener never pairs.
        assert_eq!(at("\\", 1, '*'), PairAction::Literal);
        assert_eq!(at("\\\\", 2, '*'), PairAction::Pair("*"));
    }

    #[test]
    fn selection_wraps() {
        assert_eq!(pair_action("word", 0..4, '*', true), PairAction::Wrap("*"));
        assert_eq!(
            pair_action("*word*", 1..5, '*', true),
            PairAction::Wrap("*")
        );
        assert_eq!(pair_action("word", 0..4, '[', true), PairAction::Wrap("]"));
        assert_eq!(pair_action("word", 0..4, '"', true), PairAction::Wrap("\""));
        assert_eq!(pair_action("word", 0..4, ')', true), PairAction::Literal);
    }

    #[test]
    fn code_pairs_brackets_only() {
        assert_eq!(pair_action("", 0..0, '*', false), PairAction::Literal);
        assert_eq!(pair_action("", 0..0, '(', false), PairAction::Pair(")"));
        assert_eq!(pair_action("", 0..0, '"', false), PairAction::Pair("\""));
        assert_eq!(pair_action("x", 0..1, '`', false), PairAction::Literal);
    }

    #[test]
    fn backspace_takes_the_empty_pair() {
        assert_eq!(pair_backspace("()", 1, true), Some(0..2));
        assert_eq!(pair_backspace("****", 2, true), Some(0..4));
        assert_eq!(pair_backspace("[[]]", 2, true), Some(0..4));
        assert_eq!(pair_backspace("== ==", 2, true), None);
        assert_eq!(pair_backspace("====", 2, true), Some(0..4));
        assert_eq!(pair_backspace("**", 1, true), Some(0..2));
        assert_eq!(pair_backspace("(x)", 2, true), None);
        assert_eq!(pair_backspace("()", 0, true), None);
        assert_eq!(pair_backspace("()", 2, true), None);
        assert_eq!(pair_backspace("", 0, true), None);
        assert_eq!(pair_backspace("**", 1, false), None);
        assert_eq!(pair_backspace("()", 1, false), Some(0..2));
    }
}
