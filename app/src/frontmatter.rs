//! YAML frontmatter preservation.
//!
//! The editor edits a note's markdown body only, so the frontmatter block
//! is split off on load and rejoined on every write. The block is kept
//! verbatim — fences, spacing, key order, comments and line endings
//! exactly as they were on disk — because this module's whole job is to
//! make sure saving a note can never delete or rewrite its properties.
//! Nothing here parses YAML.
//!
//! The invariant is `join(split(source)) == source` for every input:
//! [`split`] returns the frontmatter as a byte-for-byte prefix of the
//! source (including the closing fence's line terminator, when present)
//! and the body as the remainder, and [`join`] concatenates them back.

/// Split `source` into its frontmatter block and markdown body.
///
/// Frontmatter is a `---` fence on the very first line (an optional UTF-8
/// BOM may precede it), followed by a closing `---` or `...` fence line.
/// Fences may carry trailing spaces or tabs but no indentation. The
/// returned block includes both fences and the closing fence's line
/// terminator, so it is an exact prefix of `source`.
///
/// Anything else — no opening fence, an opening fence with no closing
/// fence, a blank line first — is not frontmatter: the result is
/// `(None, source)`, so an unterminated block is shown in the editor
/// rather than hidden or dropped. A `---` later in the body (a thematic
/// break, a setext heading underline) is body text; only the first
/// closing fence ends the block.
pub(crate) fn split(source: &str) -> (Option<String>, String) {
    let start = match source.strip_prefix('\u{feff}') {
        Some(rest) => source.len() - rest.len(),
        None => 0,
    };
    let Some((first, mut offset)) = next_line(source, start) else {
        return (None, source.to_string());
    };
    if !is_fence(first, false) {
        return (None, source.to_string());
    }
    while offset < source.len() {
        let Some((line, next)) = next_line(source, offset) else {
            break;
        };
        if is_fence(line, true) {
            return (Some(source[..next].to_string()), source[next..].to_string());
        }
        offset = next;
    }
    // No closing fence: not frontmatter, keep the whole source as body.
    (None, source.to_string())
}

/// Rejoin a frontmatter block from [`split`] with a (possibly edited)
/// body, ready to write back to disk.
///
/// With no frontmatter this is just the body. If the block does not end
/// in a line terminator — the closing fence was the file's last line and
/// the body was empty when split — one newline is inserted before a
/// non-empty body so the fence is not glued onto the first body line.
/// That case cannot arise from an unedited split, so the round-trip
/// identity in the module docs still holds for every input.
pub(crate) fn join(frontmatter: Option<&str>, body: &str) -> String {
    let Some(frontmatter) = frontmatter else {
        return body.to_string();
    };
    let needs_newline = !frontmatter.is_empty()
        && !body.is_empty()
        && !frontmatter.ends_with('\n')
        && !frontmatter.ends_with('\r');
    let mut out = String::with_capacity(frontmatter.len() + body.len() + 1);
    out.push_str(frontmatter);
    if needs_newline {
        out.push('\n');
    }
    out.push_str(body);
    out
}

/// The line starting at byte offset `start`, without its terminator,
/// paired with the offset just past the terminator. `\n`, `\r\n` and a
/// lone `\r` all count as terminators. `None` when `start` is at the end
/// of the source.
fn next_line(source: &str, start: usize) -> Option<(&str, usize)> {
    let rest = source.get(start..)?;
    if rest.is_empty() {
        return None;
    }
    match rest.find(['\n', '\r']) {
        Some(index) => {
            let terminator = if rest[index..].starts_with("\r\n") {
                2
            } else {
                1
            };
            Some((&rest[..index], start + index + terminator))
        }
        None => Some((rest, source.len())),
    }
}

/// Whether `line` is a frontmatter fence: exactly `---`, or — for the
/// closing fence only — the YAML document-end marker `...`, in both
/// cases allowing trailing spaces or tabs but no indentation.
fn is_fence(line: &str, closing: bool) -> bool {
    let line = line.trim_end_matches([' ', '\t']);
    line == "---" || (closing && line == "...")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(source: &str) {
        let (frontmatter, body) = split(source);
        assert_eq!(
            join(frontmatter.as_deref(), &body),
            source,
            "round-trip changed {source:?}"
        );
    }

    #[test]
    fn splits_basic_frontmatter_from_body() {
        let (frontmatter, body) = split("---\ntitle: Hi\ntags: [a, b]\n---\n# Hi\n\nText.\n");
        assert_eq!(
            frontmatter.as_deref(),
            Some("---\ntitle: Hi\ntags: [a, b]\n---\n")
        );
        assert_eq!(body, "# Hi\n\nText.\n");
    }

    #[test]
    fn no_frontmatter_is_all_body() {
        for source in [
            "",
            "# Title\n\nText.\n",
            "Text\n\n---\n\nMore text.\n",
            "\n---\ntitle: Hi\n---\nBody.\n",
            "  ---\ntitle: Hi\n---\nBody.\n",
            "----\ntitle: Hi\n---\nBody.\n",
            "--\ntitle: Hi\n---\nBody.\n",
            "---yaml\ntitle: Hi\n---\nBody.\n",
            "...\ntitle: Hi\n---\nBody.\n",
        ] {
            let (frontmatter, body) = split(source);
            assert_eq!(frontmatter, None, "for {source:?}");
            assert_eq!(body, source, "for {source:?}");
        }
    }

    #[test]
    fn unterminated_frontmatter_is_all_body() {
        for source in [
            "---",
            "---\n",
            "---\ntitle: Hi\n",
            "---\ntitle: Hi",
            "---\n\n\n",
            "\u{feff}---\ntitle: Hi\n",
        ] {
            let (frontmatter, body) = split(source);
            assert_eq!(frontmatter, None, "for {source:?}");
            assert_eq!(body, source, "for {source:?}");
        }
    }

    #[test]
    fn empty_frontmatter_still_splits() {
        let (frontmatter, body) = split("---\n---\nBody.\n");
        assert_eq!(frontmatter.as_deref(), Some("---\n---\n"));
        assert_eq!(body, "Body.\n");

        let (frontmatter, body) = split("---\n---");
        assert_eq!(frontmatter.as_deref(), Some("---\n---"));
        assert_eq!(body, "");
    }

    #[test]
    fn frontmatter_only_file_has_empty_body() {
        let (frontmatter, body) = split("---\ntitle: Hi\n---\n");
        assert_eq!(frontmatter.as_deref(), Some("---\ntitle: Hi\n---\n"));
        assert_eq!(body, "");

        let (frontmatter, body) = split("---\ntitle: Hi\n---");
        assert_eq!(frontmatter.as_deref(), Some("---\ntitle: Hi\n---"));
        assert_eq!(body, "");
    }

    #[test]
    fn dashes_in_body_stay_in_body() {
        let source = "---\ntitle: Hi\n---\nIntro.\n\n---\n\nHeading\n---\n\n```\n---\n```\n";
        let (frontmatter, body) = split(source);
        assert_eq!(frontmatter.as_deref(), Some("---\ntitle: Hi\n---\n"));
        assert_eq!(body, "Intro.\n\n---\n\nHeading\n---\n\n```\n---\n```\n");
    }

    #[test]
    fn indented_dashes_inside_frontmatter_do_not_close_it() {
        let source = "---\ndescription: |\n  ---\n  not a fence\n---\nBody.\n";
        let (frontmatter, body) = split(source);
        assert_eq!(
            frontmatter.as_deref(),
            Some("---\ndescription: |\n  ---\n  not a fence\n---\n")
        );
        assert_eq!(body, "Body.\n");
    }

    #[test]
    fn preserves_crlf_and_mixed_line_endings() {
        let (frontmatter, body) = split("---\r\ntitle: Hi\r\n---\r\nBody.\r\n");
        assert_eq!(frontmatter.as_deref(), Some("---\r\ntitle: Hi\r\n---\r\n"));
        assert_eq!(body, "Body.\r\n");

        let (frontmatter, body) = split("---\r\ntitle: Hi\n---\nBody.\r\nMore.\n");
        assert_eq!(frontmatter.as_deref(), Some("---\r\ntitle: Hi\n---\n"));
        assert_eq!(body, "Body.\r\nMore.\n");
    }

    #[test]
    fn bom_before_frontmatter_is_kept_with_it() {
        let (frontmatter, body) = split("\u{feff}---\ntitle: Hi\n---\nBody.\n");
        assert_eq!(
            frontmatter.as_deref(),
            Some("\u{feff}---\ntitle: Hi\n---\n")
        );
        assert_eq!(body, "Body.\n");

        // A BOM with no frontmatter stays in the body, untouched.
        let (frontmatter, body) = split("\u{feff}# Title\n");
        assert_eq!(frontmatter, None);
        assert_eq!(body, "\u{feff}# Title\n");
    }

    #[test]
    fn fences_may_have_trailing_whitespace() {
        let (frontmatter, body) = split("---  \ntitle: Hi\n---\t\nBody.\n");
        assert_eq!(frontmatter.as_deref(), Some("---  \ntitle: Hi\n---\t\n"));
        assert_eq!(body, "Body.\n");
    }

    #[test]
    fn yaml_document_end_marker_closes_frontmatter() {
        let (frontmatter, body) = split("---\ntitle: Hi\n...\nBody.\n");
        assert_eq!(frontmatter.as_deref(), Some("---\ntitle: Hi\n...\n"));
        assert_eq!(body, "Body.\n");
    }

    #[test]
    fn body_without_trailing_newline_is_kept() {
        let (frontmatter, body) = split("---\ntitle: Hi\n---\nBody without newline");
        assert_eq!(frontmatter.as_deref(), Some("---\ntitle: Hi\n---\n"));
        assert_eq!(body, "Body without newline");
    }

    #[test]
    fn join_without_frontmatter_is_the_body() {
        assert_eq!(join(None, "# Title\n"), "# Title\n");
        assert_eq!(join(None, ""), "");
        assert_eq!(join(Some(""), "Body.\n"), "Body.\n");
    }

    #[test]
    fn join_separates_fence_from_newly_typed_body() {
        // The file was frontmatter only, with no newline after the
        // closing fence; the user then typed a body.
        let (frontmatter, body) = split("---\ntitle: Hi\n---");
        assert_eq!(body, "");
        assert_eq!(
            join(frontmatter.as_deref(), "New body.\n"),
            "---\ntitle: Hi\n---\nNew body.\n"
        );
        // An untouched empty body stays byte-identical.
        assert_eq!(join(frontmatter.as_deref(), ""), "---\ntitle: Hi\n---");
    }

    #[test]
    fn edited_body_keeps_frontmatter_bytes_exactly() {
        let source =
            "---\n# a comment\ntitle:   'Hi'  \nempty:\nlist:\n  - one\n  - two\n---\nOld body.\n";
        let (frontmatter, _) = split(source);
        assert_eq!(
            join(frontmatter.as_deref(), "New body.\n"),
            "---\n# a comment\ntitle:   'Hi'  \nempty:\nlist:\n  - one\n  - two\n---\nNew body.\n"
        );
    }

    #[test]
    fn corrupted_yaml_is_preserved_verbatim() {
        // Hostile/corrupt frontmatter is never parsed here, so tabs,
        // duplicate keys, anchors, unclosed quotes/brackets and
        // binary-ish control characters all round-trip byte-for-byte;
        // saving the note cannot "fix" (i.e. destroy) them.
        for source in [
            "---\n\ttitle: tab-indented\n---\nBody.\n",
            "---\ntitle: one\ntitle: two\ntitle: three\n---\nBody.\n",
            "---\nanchor: &a [1, 2\nalias: *a\n---\nBody.\n",
            "---\ntitle: 'unclosed\nlist: [a, b\n---\nBody.\n",
            "---\nkey: \"\\u0000\\u0007\"\nemoji: \u{1f600}\nrtl: \u{645}\u{631}\u{62d}\u{628}\u{627}\n---\nBody \u{202e}text.\n",
            "---\n: : :\n- - -\n{}\n---\nBody.\n",
        ] {
            round_trip(source);
            let (frontmatter, _) = split(source);
            let frontmatter = frontmatter.expect("fences still split");
            assert!(source.starts_with(&frontmatter));
            assert_eq!(
                join(Some(&frontmatter), "Edited.\n"),
                format!("{frontmatter}Edited.\n"),
                "edited body must keep corrupt frontmatter for {source:?}"
            );
        }
    }

    #[test]
    fn round_trip_is_identity() {
        for source in [
            "",
            "# Title\n\nText.\n",
            "no trailing newline",
            "---\ntitle: Hi\n---\n# Hi\n\nText.\n",
            "---\n---\nBody.\n",
            "---\n---\n",
            "---\n---",
            "---\ntitle: Hi\n---",
            "---\ntitle: Hi\n---\n",
            "---",
            "---\n",
            "---\ntitle: Hi\n",
            "---\ntitle: Hi\n---\n\n\n---\n\nBody after a break.\n",
            "---\r\ntitle: Hi\r\n---\r\nBody.\r\n",
            "---\rtitle: Hi\r---\rBody.\r",
            "---\r\ntitle: Hi\n---\rBody.\n",
            "\u{feff}---\ntitle: Hi\n---\nBody.\n",
            "\u{feff}# Title\n",
            "\u{feff}",
            "---  \ntitle: Hi\n---\t \nBody.\n",
            "---\ntitle: Hi\n...\nBody.\n",
            "---\ntitle: ünïcödé 🎉\n---\nBödÿ 🎉\n",
            "---\nkey: |\n  multi\n  line\n\nother: true\n---\nBody.\n",
            "\n---\ntitle: Hi\n---\nBody.\n",
            "Text\n---\nnot frontmatter\n---\n",
        ] {
            round_trip(source);
        }
    }
}
