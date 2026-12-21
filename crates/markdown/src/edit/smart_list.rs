//! Smart lists in the source view: Enter continues a list, Tab
//! indents it.
//!
//! The blocks view gets this from the model — [`Doc::split`] carries
//! a marker to the new block and [`Doc::repair`] renumbers — but the
//! source is one run of text, so the same manners are spelled here
//! over lines: Enter at the end of `- item` opens `- ` below, an
//! ordered item counts up and the items after it renumber, a task
//! continues unchecked, Enter in an empty item steps out (outdenting
//! first where it is nested), and Tab / Shift-Tab move whole lines
//! by one indent unit.
//!
//! [`Doc::split`]: crate::Doc::split
//! [`Doc::repair`]: crate::Doc::repair

use std::ops::Range;

/// One replacement in a run of source text, and where the selection
/// lands after it. The editor applies it as a single edit, so
/// renumbering a list is one undo step with the Enter that caused it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmartEdit {
    /// The range replaced.
    pub range: Range<usize>,
    /// What replaces it.
    pub text: String,
    /// The selection after the edit, in the new text.
    pub selection: Range<usize>,
}

/// A line's list prefix: indent, quote marks, and the marker.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Prefix {
    /// Bytes of leading spaces/tabs.
    indent: usize,
    /// Bytes of `> ` quote marks after the indent.
    quote: usize,
    /// The marker, where the line has one.
    marker: Option<Marker>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Marker {
    Bullet(char),
    Ordered { number: u64, delimiter: char },
    Task(char),
}

impl Prefix {
    /// Bytes the whole prefix occupies.
    fn len(&self) -> usize {
        self.indent + self.quote + self.marker.as_ref().map_or(0, Marker::len)
    }

    /// The prefix the next line opens with.
    fn continued(&self, line: &str) -> String {
        let mut out = line[..self.indent + self.quote].to_string();
        match &self.marker {
            Some(Marker::Bullet(bullet)) => {
                out.push(*bullet);
                out.push(' ');
            }
            Some(Marker::Ordered { number, delimiter }) => {
                out.push_str(&format!("{}{delimiter} ", number + 1));
            }
            Some(Marker::Task(bullet)) => {
                out.push_str(&format!("{bullet} [ ] "));
            }
            None => {}
        }
        out
    }
}

impl Marker {
    fn len(&self) -> usize {
        match self {
            Self::Bullet(_) => 2,
            Self::Ordered { number, .. } => number.to_string().len() + 2,
            Self::Task(_) => 6,
        }
    }
}

/// Read a line's prefix. `None` where the line is not a list item
/// or a quote line — the two shapes Enter continues.
fn line_prefix(line: &str) -> Option<Prefix> {
    let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
    let mut at = indent;
    while line[at..].starts_with("> ") {
        at += 2;
    }
    let quote = at - indent;
    let rest = &line[at..];
    let marker = if let Some(task) = task_marker(rest) {
        Some(task)
    } else if rest.len() >= 2
        && matches!(rest.as_bytes()[0], b'-' | b'*' | b'+')
        && rest.as_bytes()[1] == b' '
    {
        Some(Marker::Bullet(rest.as_bytes()[0] as char))
    } else {
        ordered_marker(rest)
    };
    if marker.is_none() && quote == 0 {
        return None;
    }
    Some(Prefix {
        indent,
        quote,
        marker,
    })
}

fn task_marker(rest: &str) -> Option<Marker> {
    let bytes = rest.as_bytes();
    (bytes.len() >= 6
        && matches!(bytes[0], b'-' | b'*' | b'+')
        && &rest[1..3] == " ["
        && matches!(bytes[3], b' ' | b'x' | b'X')
        && &rest[4..6] == "] ")
        .then(|| Marker::Task(bytes[0] as char))
}

fn ordered_marker(rest: &str) -> Option<Marker> {
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if digits == 0 || digits > 9 {
        return None;
    }
    let mut chars = rest[digits..].chars();
    let delimiter = chars.next().filter(|c| matches!(c, '.' | ')'))?;
    if chars.next() != Some(' ') {
        return None;
    }
    Some(Marker::Ordered {
        number: rest[..digits].parse().ok()?,
        delimiter,
    })
}

/// The line `caret` stands in: its start and end (newline excluded).
fn line_at(text: &str, caret: usize) -> (usize, usize) {
    let start = text[..caret].rfind('\n').map_or(0, |at| at + 1);
    let end = text[caret..].find('\n').map_or(text.len(), |at| caret + at);
    (start, end)
}

/// Enter at `caret` in source `text`: continue the list or quote the
/// caret is in, renumbering what follows an ordered item. `unit` is
/// one indent step (a tab, or `tab_width` spaces), used to step an
/// empty nested item out one level. `None` where Enter is an
/// ordinary newline.
pub fn smart_enter(text: &str, caret: usize, unit: &str) -> Option<SmartEdit> {
    if caret > text.len() || !text.is_char_boundary(caret) {
        return None;
    }
    let (start, end) = line_at(text, caret);
    let line = &text[start..end];
    let prefix = line_prefix(line)?;
    // In the prefix itself Enter is ordinary: the marker is being
    // written, not continued.
    if caret < start + prefix.len() {
        return None;
    }
    let content = &line[prefix.len()..];
    if content.trim().is_empty() && caret >= start + prefix.len() {
        // An empty item steps out: one indent level where it is
        // nested, the marker itself at the margin. A quote line
        // sheds its quote the same way.
        if prefix.indent > 0 {
            let step = unit.len().min(prefix.indent);
            let step = if line.starts_with('\t') { 1 } else { step };
            return Some(SmartEdit {
                range: start..start + step,
                text: String::new(),
                selection: (caret - step)..(caret - step),
            });
        }
        return Some(SmartEdit {
            range: start..start + prefix.len(),
            text: String::new(),
            selection: start..start,
        });
    }
    let continued = prefix.continued(line);
    let mut replacement = format!("\n{continued}");
    let mut range_end = caret;
    // An ordered item counts up, and its successors follow: split
    // `2.` out of `1. 2. 3.` and the old `3.` is `4.`. Only the run
    // at this indent and quote renumbers; a nested list, a bullet,
    // or prose ends it.
    if let Some(Marker::Ordered { number, delimiter }) = &prefix.marker {
        let mut next = number + 2;
        let mut at = end;
        while at < text.len() {
            let (line_start, line_end) = line_at(text, at + 1);
            let following = &text[line_start..line_end];
            let Some(other) = line_prefix(following) else {
                break;
            };
            // A nested list under an item is that item's business;
            // the run being renumbered resumes below it.
            if other.indent > prefix.indent && other.marker.is_some() {
                at = line_end;
                continue;
            }
            let same = other.indent == prefix.indent
                && other.quote == prefix.quote
                && matches!(&other.marker, Some(Marker::Ordered { delimiter: d, .. }) if *d == *delimiter);
            if !same {
                break;
            }
            let Some(Marker::Ordered { number: was, .. }) = &other.marker else {
                break;
            };
            if *was == next {
                // Already counting from here; nothing below moves.
                break;
            }
            replacement.push_str(&text[range_end..line_start + other.indent + other.quote]);
            replacement.push_str(&format!("{next}{delimiter} "));
            range_end = line_start + other.len();
            next += 1;
            at = line_end;
        }
    }
    let landed = caret + 1 + continued.len();
    Some(SmartEdit {
        range: caret..range_end,
        text: replacement,
        selection: landed..landed,
    })
}

/// Whether the line `caret` stands in is a list item — where Tab
/// indents the item rather than inserting an indent unit.
pub fn in_list(text: &str, caret: usize) -> bool {
    if caret > text.len() {
        return false;
    }
    let (start, end) = line_at(text, caret);
    line_prefix(&text[start..end]).is_some_and(|prefix| prefix.marker.is_some())
}

/// Tab (`outdent` false) or Shift-Tab over the lines `selection`
/// touches, by one `unit`. The selection follows the text it covered.
/// `None` where nothing would move.
pub fn indent_lines(
    text: &str,
    selection: Range<usize>,
    unit: &str,
    outdent: bool,
) -> Option<SmartEdit> {
    let (start, end) = (
        selection.start.min(text.len()),
        selection.end.min(text.len()),
    );
    let (first, _) = line_at(text, start);
    // A selection ending at a line's first column does not touch
    // that line.
    let last_caret = if end > start && text[..end].ends_with('\n') {
        end - 1
    } else {
        end
    };
    let (_, last) = line_at(text, last_caret);
    let mut out = String::new();
    let mut moved_first = 0isize;
    let mut moved_total = 0isize;
    for (ix, line) in text[first..last].split('\n').enumerate() {
        if ix > 0 {
            out.push('\n');
        }
        let delta = if outdent {
            let taken = outdent_width(line, unit);
            out.push_str(&line[taken..]);
            -(taken as isize)
        } else if line.is_empty() {
            out.push_str(line);
            0
        } else {
            out.push_str(unit);
            out.push_str(line);
            unit.len() as isize
        };
        if ix == 0 {
            moved_first = delta;
        }
        moved_total += delta;
    }
    if moved_total == 0 {
        return None;
    }
    let shift = |at: usize, by: isize| (at as isize + by).max(first as isize) as usize;
    Some(SmartEdit {
        range: first..last,
        text: out,
        selection: shift(start, moved_first)..shift(end, moved_total),
    })
}

/// Bytes one outdent takes from a line: a tab, one `unit` of spaces,
/// or whatever leading spaces there are up to that.
fn outdent_width(line: &str, unit: &str) -> usize {
    if line.starts_with('\t') {
        return 1;
    }
    let spaces = line.len() - line.trim_start_matches(' ').len();
    spaces.min(unit.len().max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enter(text: &str, caret: usize) -> Option<(String, usize)> {
        let edit = smart_enter(text, caret, "  ")?;
        let mut out = text.to_string();
        out.replace_range(edit.range, &edit.text);
        Some((out, edit.selection.start))
    }

    #[test]
    fn bullet_continues() {
        assert_eq!(enter("- one", 5), Some(("- one\n- ".into(), 8)));
        assert_eq!(enter("* one", 5), Some(("* one\n* ".into(), 8)));
        // Mid-item, the tail rides to the new item.
        assert_eq!(
            enter("- on|e".replace('|', "").as_str(), 4),
            Some(("- on\n- e".into(), 7))
        );
        // Nested keeps its indent.
        assert_eq!(
            enter("- a\n  - b", 9),
            Some(("- a\n  - b\n  - ".into(), 14))
        );
    }

    #[test]
    fn task_continues_unchecked() {
        assert_eq!(
            enter("- [x] done", 10),
            Some(("- [x] done\n- [ ] ".into(), 17))
        );
        assert_eq!(
            enter("- [ ] todo", 10),
            Some(("- [ ] todo\n- [ ] ".into(), 17))
        );
    }

    #[test]
    fn ordered_counts_and_renumbers() {
        assert_eq!(
            enter("1. a\n2. b\n3. c", 4),
            Some(("1. a\n2. \n3. b\n4. c".into(), 8))
        );
        assert_eq!(enter("3) a", 4), Some(("3) a\n4) ".into(), 8)));
        // A nested run is not the run being split.
        assert_eq!(
            enter("1. a\n   1. x\n2. b", 4),
            Some(("1. a\n2. \n   1. x\n3. b".into(), 8))
        );
        // Prose ends the run; what follows keeps its number.
        assert_eq!(
            enter("1. a\n\ntext\n5. b", 4),
            Some(("1. a\n2. \n\ntext\n5. b".into(), 8))
        );
    }

    #[test]
    fn empty_item_steps_out() {
        assert_eq!(enter("- ", 2), Some(("".into(), 0)));
        assert_eq!(enter("- a\n- ", 6), Some(("- a\n".into(), 4)));
        // Nested outdents one level first, marker kept.
        assert_eq!(enter("- a\n  - ", 8), Some(("- a\n- ".into(), 6)));
        assert_eq!(enter("> ", 2), Some(("".into(), 0)));
    }

    #[test]
    fn quote_continues() {
        assert_eq!(enter("> words", 7), Some(("> words\n> ".into(), 10)));
        assert_eq!(enter("> - item", 8), Some(("> - item\n> - ".into(), 13)));
    }

    #[test]
    fn ordinary_lines_are_left_alone() {
        assert_eq!(enter("words", 5), None);
        assert_eq!(enter("# head", 6), None);
        assert_eq!(enter("-item", 5), None);
        // In the marker itself.
        assert_eq!(enter("- item", 1), None);
        assert_eq!(
            enter("2024. year", 10).map(|(t, _)| t),
            Some("2024. year\n2025. ".into())
        );
    }

    #[test]
    fn tab_indents_lines_and_selection_follows() {
        let edit = indent_lines("- a\n- b", 0..7, "  ", false).unwrap();
        assert_eq!(edit.text, "  - a\n  - b");
        assert_eq!(edit.selection, 2..11);
        let edit = indent_lines("  - a\n  - b", 2..11, "  ", true).unwrap();
        assert_eq!(edit.text, "- a\n- b");
        assert_eq!(edit.selection, 0..7);
        // A tab unit outdents a tab; spaces outdent up to the unit.
        let edit = indent_lines("\t- a", 0..4, "\t", true).unwrap();
        assert_eq!(edit.text, "- a");
        let edit = indent_lines("   - a", 0..6, "    ", true).unwrap();
        assert_eq!(edit.text, "- a");
        assert_eq!(indent_lines("- a", 0..3, "  ", true), None);
        // Empty lines stay empty.
        let edit = indent_lines("a\n\nb", 0..4, "  ", false).unwrap();
        assert_eq!(edit.text, "  a\n\n  b");
    }

    #[test]
    fn in_list_knows_items() {
        assert!(in_list("- a", 3));
        assert!(in_list("> 1. a", 6));
        assert!(!in_list("words", 5));
        assert!(!in_list("> quote", 7));
    }
}
