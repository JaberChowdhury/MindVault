//! Inline `#tags`: the one scanner every surface reads them with —
//! live-preview paint (coloured, clickable), source-mode colour,
//! and the app's vault index — so what paints as a tag is exactly
//! what the index counts as one.
//!
//! A tag is a `#` at the start of the text or after whitespace,
//! `(`, `[` or a quote, followed by tag characters (alphanumerics,
//! `_`, `-`, `/` for nesting) and containing at least one letter
//! or underscore. So `# Heading`, `##x`, URL fragments, `a#b` and
//! `#123` are not tags, matching Obsidian.

use std::ops::Range;

/// One inline tag found in a text: its byte range (`#` included)
/// and its name without the `#`, nested `/` kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineTag {
    pub range: Range<usize>,
    pub name: String,
}

/// The tags in `text`. `before` is the character just ahead of
/// `text` when it is a slice of a larger string (a mark boundary
/// in the renderer), so a tag starting the slice is judged by what
/// really precedes it; `None` reads as the start of a line.
pub fn inline_tags(text: &str, before: Option<char>) -> Vec<InlineTag> {
    let bytes = text.as_bytes();
    let mut tags = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'#' {
            i += 1;
            continue;
        }
        let preceded_ok = if i == 0 {
            before.is_none_or(|c| matches!(c, ' ' | '\t' | '\n' | '(' | '[' | '"' | '\''))
        } else {
            matches!(
                bytes[i - 1],
                b' ' | b'\t' | b'\n' | b'(' | b'[' | b'"' | b'\''
            )
        };
        if !preceded_ok {
            i += 1;
            continue;
        }
        let start = i + 1;
        let mut end = start;
        for (offset, c) in text[start..].char_indices() {
            if c.is_alphanumeric() || matches!(c, '_' | '-' | '/') {
                end = start + offset + c.len_utf8();
            } else {
                break;
            }
        }
        // Trailing `-`/`/` are punctuation the tag borrowed, not
        // part of it (`#project/alpha-` is `#project/alpha`).
        let name = text[start..end].trim_end_matches(['-', '/']);
        let name_end = start + name.len();
        if !name.is_empty()
            && !name.starts_with(['-', '/'])
            && name.chars().any(|c| c.is_alphabetic() || c == '_')
        {
            tags.push(InlineTag {
                range: i..name_end,
                name: name.to_string(),
            });
            i = name_end;
        } else {
            i = end.max(i + 1);
        }
    }
    tags
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(text: &str) -> Vec<String> {
        inline_tags(text, None)
            .into_iter()
            .map(|tag| tag.name)
            .collect()
    }

    #[test]
    fn tags_are_found_where_obsidian_finds_them() {
        assert_eq!(names("#project"), ["project"]);
        assert_eq!(names("a #project/alpha b"), ["project/alpha"]);
        assert_eq!(names("(#one) [#two] \"#three\""), ["one", "two", "three"]);
        assert_eq!(names("#a-b_c #x1"), ["a-b_c", "x1"]);
        assert_eq!(names("#café"), ["café"]);
        assert_eq!(names("line\n#next"), ["next"]);
    }

    #[test]
    fn non_tags_stay_prose() {
        assert!(names("# Heading").is_empty());
        assert!(names("##heading").is_empty());
        assert!(names("#123").is_empty());
        assert!(names("a#b").is_empty());
        assert!(names("https://example.com/#fragment").is_empty());
        assert!(names("C# and F#").is_empty());
        assert!(names("#-").is_empty());
        assert!(names("#/").is_empty());
    }

    #[test]
    fn ranges_cover_the_hash_and_trim_borrowed_punctuation() {
        let tags = inline_tags("see #project/alpha- done, #beta.", None);
        assert_eq!(tags.len(), 2);
        assert_eq!(tags[0].range, 4..18);
        assert_eq!(tags[0].name, "project/alpha");
        assert_eq!(tags[1].name, "beta");
    }

    #[test]
    fn a_slice_is_judged_by_what_precedes_it() {
        assert_eq!(inline_tags("#tag", Some(' ')).len(), 1);
        assert!(inline_tags("#tag", Some('a')).is_empty());
        assert!(inline_tags("#tag", Some('/')).is_empty());
        assert_eq!(inline_tags("#tag", None).len(), 1);
    }
}
