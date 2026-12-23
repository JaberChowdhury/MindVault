use std::ops::Range;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffViewMode {
    Unified,
    Split,
}

/// Hard cap on stored diff lines. A 10k-line (or 1M-line) rewrite must
/// not allocate a row + painted element per line; additions/deletions
/// past the cap are still counted and a truncation notice is appended.
pub const MAX_DIFF_LINES: usize = 6000;
/// Paired rows per split block, so the renderer's line budget can cut
/// a giant change block instead of one block painting every line.
pub const MAX_SPLIT_BLOCK_ROWS: usize = 200;

#[derive(Clone, Debug)]
pub enum DiffRow {
    Hunk {
        header: String,
    },
    /// Non-line diff metadata worth showing (binary, rename, delete…).
    Notice {
        text: String,
    },
    Line {
        old: Option<u32>,
        new: Option<u32>,
        kind: DiffLineKind,
        /// Shared with the display rows built from it: mode toggles
        /// clone the `Arc`, not the line (was a full text copy per
        /// toggle, on top of the raw diff + parsed rows).
        text: Arc<str>,
    },
}

#[derive(Clone, Debug)]
pub enum DiffDisplayRow {
    Hunk {
        header: String,
    },
    Notice {
        text: String,
        tone: DiffNoticeTone,
    },
    Unified {
        old: Option<u32>,
        new: Option<u32>,
        kind: DiffLineKind,
        text: Arc<str>,
        /// Word-level highlights within a paired del/add run, like
        /// split mode's (GitHub parity; empty for context/unpaired).
        highlights: Vec<Range<usize>>,
    },
    Split {
        left: Option<DiffSide>,
        right: Option<DiffSide>,
    },
    /// A paired change block rendered with a curved Bezier connector gutter.
    SplitBlock {
        left: Vec<DiffSide>,
        right: Vec<DiffSide>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffNoticeTone {
    Loading,
    Info,
}

#[derive(Clone, Debug)]
pub struct DiffSide {
    pub no: Option<u32>,
    pub kind: DiffLineKind,
    pub text: Arc<str>,
    pub highlights: Vec<Range<usize>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffLineKind {
    Context,
    Add,
    Del,
}

pub fn parse_unified_diff(diff: &str) -> (Vec<DiffRow>, usize, usize) {
    let mut rows = Vec::new();
    let mut old_line: u32 = 0;
    let mut new_line: u32 = 0;
    let mut in_hunk = false;
    let mut additions = 0usize;
    let mut deletions = 0usize;
    // Per-kind caps: a full rewrite emits all deletions before all
    // additions, so a single first-N cap would store only deletions
    // and the split view would lose the new side entirely.
    let mut stored = [0usize; 3]; // context, add, del
    let mut skipped_lines = 0usize;
    // Rename/delete/binary headers arrive before any hunk; collect them
    // so those commits explain themselves instead of painting blank.
    let mut rename_from: Option<String> = None;
    let mut rename_to: Option<String> = None;

    for line in diff.lines() {
        if line.starts_with("@@") {
            let mut a = 0u32;
            let mut c = 0u32;
            for part in line.split_whitespace() {
                if let Some(rest) = part.strip_prefix('-') {
                    a = rest.split(',').next().unwrap_or("0").parse().unwrap_or(0);
                } else if let Some(rest) = part.strip_prefix('+') {
                    c = rest.split(',').next().unwrap_or("0").parse().unwrap_or(0);
                }
            }
            old_line = a;
            new_line = c;
            in_hunk = true;
            if stored.iter().sum::<usize>() < MAX_DIFF_LINES {
                rows.push(DiffRow::Hunk {
                    header: line.to_string(),
                });
            }
            continue;
        }
        if !in_hunk {
            if let Some(rest) = line.strip_prefix("rename from ") {
                rename_from = Some(rest.to_string());
            } else if let Some(rest) = line.strip_prefix("rename to ") {
                rename_to = Some(rest.to_string());
            } else if line.starts_with("Binary files ") || line == "GIT binary patch" {
                rows.push(DiffRow::Notice {
                    text: "Binary file changed — no textual diff to show.".to_string(),
                });
            } else if line.starts_with("deleted file mode") {
                rows.push(DiffRow::Notice {
                    text: "File deleted in this commit.".to_string(),
                });
            } else if line.starts_with("new file mode") {
                rows.push(DiffRow::Notice {
                    text: "File added in this commit.".to_string(),
                });
            } else if line.starts_with("old mode") || line.starts_with("new mode") {
                rows.push(DiffRow::Notice {
                    text: format!("Mode change: {line}"),
                });
            } else if line.starts_with("mindvault: diff truncated") {
                rows.push(DiffRow::Notice {
                    text:
                        "Diff truncated for performance — open the file in git for the full change."
                            .to_string(),
                });
            }
            continue;
        }
        let row = if let Some(text) = line.strip_prefix('+') {
            additions += 1;
            let row = DiffRow::Line {
                old: None,
                new: Some(new_line),
                kind: DiffLineKind::Add,
                text: Arc::from(text),
            };
            new_line = new_line.saturating_add(1);
            Some(row)
        } else if let Some(text) = line.strip_prefix('-') {
            deletions += 1;
            let row = DiffRow::Line {
                old: Some(old_line),
                new: None,
                kind: DiffLineKind::Del,
                text: Arc::from(text),
            };
            old_line = old_line.saturating_add(1);
            Some(row)
        } else if let Some(text) = line.strip_prefix(' ') {
            let row = DiffRow::Line {
                old: Some(old_line),
                new: Some(new_line),
                kind: DiffLineKind::Context,
                text: Arc::from(text),
            };
            old_line = old_line.saturating_add(1);
            new_line = new_line.saturating_add(1);
            Some(row)
        } else if line.is_empty() {
            let row = DiffRow::Line {
                old: Some(old_line),
                new: Some(new_line),
                kind: DiffLineKind::Context,
                text: Arc::from(""),
            };
            old_line = old_line.saturating_add(1);
            new_line = new_line.saturating_add(1);
            Some(row)
        } else if line.starts_with("\\ No newline") {
            Some(DiffRow::Notice {
                text: "No newline at end of file.".to_string(),
            })
        } else {
            None
        };
        if let Some(row) = row {
            let slot = match &row {
                DiffRow::Line {
                    kind: DiffLineKind::Context,
                    ..
                } => 0,
                DiffRow::Line {
                    kind: DiffLineKind::Add,
                    ..
                } => 1,
                DiffRow::Line {
                    kind: DiffLineKind::Del,
                    ..
                } => 2,
                DiffRow::Hunk { .. } | DiffRow::Notice { .. } => 0,
            };
            let cap = if slot == 0 {
                MAX_DIFF_LINES
            } else {
                MAX_DIFF_LINES / 2
            };
            if stored[slot] < cap {
                stored[slot] += 1;
                rows.push(row);
            } else {
                skipped_lines += 1;
            }
        }
    }

    if let (Some(from), Some(to)) = (rename_from, rename_to) {
        rows.insert(
            0,
            DiffRow::Notice {
                text: format!("Renamed: {from} → {to}"),
            },
        );
    }
    if skipped_lines > 0 {
        rows.push(DiffRow::Notice {
            text: format!(
                "Diff truncated for performance: {skipped_lines} lines not loaded (+{additions} −{deletions} total)."
            ),
        });
    }
    (rows, additions, deletions)
}

pub fn display_rows(rows: &[DiffRow], mode: DiffViewMode) -> Vec<DiffDisplayRow> {
    if rows.is_empty() {
        // Empty history, a merge commit, or a commit that did not touch
        // the file: say so instead of painting an empty pane.
        return vec![DiffDisplayRow::Notice {
            text: "No textual diff for this commit.".to_string(),
            tone: DiffNoticeTone::Info,
        }];
    }
    // Added/deleted file (or any one-sided change): split would
    // waste half the pane on an empty column, so render full-width
    // unified rows instead — the note text gets the whole width.
    let one_sided = {
        let (mut add, mut del) = (false, false);
        for row in rows {
            if let DiffRow::Line { kind, .. } = row {
                match kind {
                    DiffLineKind::Add => add = true,
                    DiffLineKind::Del => del = true,
                    DiffLineKind::Context => {}
                }
            }
        }
        add ^ del
    };
    match mode {
        DiffViewMode::Unified => unified_rows(rows),
        DiffViewMode::Split if one_sided => unified_rows(rows),
        DiffViewMode::Split => split_rows(rows),
    }
}

/// Unified rows, with word highlights: within a del/add run the
/// i-th deletion pairs with the i-th addition (split mode's pairing),
/// so the changed words light up in both modes.
fn unified_rows(rows: &[DiffRow]) -> Vec<DiffDisplayRow> {
    // Highlights per row index, filled by pairing runs.
    let mut highlights: Vec<Vec<Range<usize>>> = vec![Vec::new(); rows.len()];
    let mut i = 0usize;
    while i < rows.len() {
        let is_change = matches!(
            &rows[i],
            DiffRow::Line {
                kind: DiffLineKind::Add | DiffLineKind::Del,
                ..
            }
        );
        if !is_change {
            i += 1;
            continue;
        }
        let (mut dels, mut adds) = (Vec::new(), Vec::new());
        while i < rows.len() {
            match &rows[i] {
                DiffRow::Line {
                    kind: DiffLineKind::Del,
                    text,
                    ..
                } => dels.push((i, text.clone())),
                DiffRow::Line {
                    kind: DiffLineKind::Add,
                    text,
                    ..
                } => adds.push((i, text.clone())),
                DiffRow::Hunk { .. }
                | DiffRow::Notice { .. }
                | DiffRow::Line {
                    kind: DiffLineKind::Context,
                    ..
                } => break,
            }
            i += 1;
        }
        for ((del_ix, del), (add_ix, add)) in dels.iter().zip(adds.iter()) {
            let (lh, rh) = word_diff(del, add);
            highlights[*del_ix] = lh;
            highlights[*add_ix] = rh;
        }
    }
    rows.iter()
        .enumerate()
        .map(|(ix, row)| match row {
            DiffRow::Hunk { header } => DiffDisplayRow::Hunk {
                header: header.clone(),
            },
            DiffRow::Notice { text } => DiffDisplayRow::Notice {
                text: text.clone(),
                tone: DiffNoticeTone::Info,
            },
            DiffRow::Line {
                old,
                new,
                kind,
                text,
            } => DiffDisplayRow::Unified {
                old: *old,
                new: *new,
                kind: *kind,
                text: text.clone(),
                highlights: highlights[ix].clone(),
            },
        })
        .collect()
}

fn split_rows(rows: &[DiffRow]) -> Vec<DiffDisplayRow> {
    let mut out = Vec::with_capacity(rows.len());
    let mut i = 0usize;
    while i < rows.len() {
        match &rows[i] {
            DiffRow::Hunk { header } => {
                out.push(DiffDisplayRow::Hunk {
                    header: header.clone(),
                });
                i += 1;
            }
            DiffRow::Notice { text } => {
                out.push(DiffDisplayRow::Notice {
                    text: text.clone(),
                    tone: DiffNoticeTone::Info,
                });
                i += 1;
            }
            DiffRow::Line {
                kind: DiffLineKind::Context,
                old,
                new,
                text,
            } => {
                out.push(DiffDisplayRow::Split {
                    left: Some(DiffSide {
                        no: *old,
                        kind: DiffLineKind::Context,
                        text: text.clone(),
                        highlights: Vec::new(),
                    }),
                    right: Some(DiffSide {
                        no: *new,
                        kind: DiffLineKind::Context,
                        text: text.clone(),
                        highlights: Vec::new(),
                    }),
                });
                i += 1;
            }
            DiffRow::Line { .. } => {
                let mut dels: Vec<(Option<u32>, Arc<str>)> = Vec::new();
                let mut adds: Vec<(Option<u32>, Arc<str>)> = Vec::new();
                while i < rows.len() {
                    match &rows[i] {
                        DiffRow::Line {
                            kind: DiffLineKind::Del,
                            old,
                            text,
                            ..
                        } => {
                            dels.push((*old, text.clone()));
                            i += 1;
                        }
                        DiffRow::Line {
                            kind: DiffLineKind::Add,
                            new,
                            text,
                            ..
                        } => {
                            adds.push((*new, text.clone()));
                            i += 1;
                        }
                        DiffRow::Hunk { .. } | DiffRow::Notice { .. } | DiffRow::Line { .. } => {
                            break;
                        }
                    }
                }
                // Chunk giant change blocks: one SplitBlock per
                // MAX_SPLIT_BLOCK_ROWS paired rows, so the renderer's
                // line budget applies inside a block too.
                let paired = dels.len().max(adds.len());
                let mut start = 0usize;
                while start < paired {
                    let end = (start + MAX_SPLIT_BLOCK_ROWS).min(paired);
                    let mut left_sides = Vec::new();
                    let mut right_sides = Vec::new();
                    for j in start..end {
                        match (dels.get(j), adds.get(j)) {
                            (Some((no, text)), Some((new_no, new_text))) => {
                                let (lh, rh) = word_diff(text, new_text);
                                left_sides.push(DiffSide {
                                    no: *no,
                                    kind: DiffLineKind::Del,
                                    text: text.clone(),
                                    highlights: lh,
                                });
                                right_sides.push(DiffSide {
                                    no: *new_no,
                                    kind: DiffLineKind::Add,
                                    text: new_text.clone(),
                                    highlights: rh,
                                });
                            }
                            (Some((no, text)), None) => left_sides.push(DiffSide {
                                no: *no,
                                kind: DiffLineKind::Del,
                                text: text.clone(),
                                highlights: Vec::new(),
                            }),
                            (None, Some((new_no, text))) => right_sides.push(DiffSide {
                                no: *new_no,
                                kind: DiffLineKind::Add,
                                text: text.clone(),
                                highlights: Vec::new(),
                            }),
                            (None, None) => {}
                        }
                    }
                    out.push(DiffDisplayRow::SplitBlock {
                        left: left_sides,
                        right: right_sides,
                    });
                    start = end;
                }
            }
        }
    }
    out
}

pub fn word_diff(a: &str, b: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    const MAX_TOKENS: usize = 400;
    // Bail before tokenising multi-KB lines (minified/long-line notes):
    // the token cap below only helps after the whole line is scanned.
    if a.len() > 4096 || b.len() > 4096 {
        return (Vec::new(), Vec::new());
    }
    fn tokenize(s: &str) -> Vec<Range<usize>> {
        let mut out = Vec::new();
        let mut start = 0usize;
        let mut last: Option<u8> = None;
        for (i, ch) in s.char_indices() {
            let class = if ch.is_alphanumeric() || ch == '_' {
                1
            } else if ch.is_whitespace() {
                2
            } else {
                3
            };
            if last.is_some_and(|c| c != class) {
                if i > start {
                    out.push(start..i);
                }
                start = i;
            }
            last = Some(class);
        }
        if start < s.len() {
            out.push(start..s.len());
        }
        out
    }
    fn changed(tokens: &[Range<usize>], matched: &[bool], text: &str) -> Vec<Range<usize>> {
        let mut out: Vec<Range<usize>> = Vec::new();
        for (ix, range) in tokens.iter().enumerate() {
            if matched[ix] || text[range.clone()].trim().is_empty() {
                continue;
            }
            match out.last_mut() {
                Some(last) if last.end == range.start => last.end = range.end,
                _ => out.push(range.clone()),
            }
        }
        out
    }
    let ta = tokenize(a);
    let tb = tokenize(b);
    if ta.is_empty() || tb.is_empty() || ta.len() > MAX_TOKENS || tb.len() > MAX_TOKENS {
        return (Vec::new(), Vec::new());
    }
    let (n, m) = (ta.len(), tb.len());
    let mut dp = vec![vec![0u16; m + 1]; n + 1];
    for i in 1..=n {
        for j in 1..=m {
            dp[i][j] = if a[ta[i - 1].clone()] == b[tb[j - 1].clone()] {
                dp[i - 1][j - 1].saturating_add(1)
            } else {
                dp[i - 1][j].max(dp[i][j - 1])
            };
        }
    }
    let mut matched_a = vec![false; n];
    let mut matched_b = vec![false; m];
    let mut matches = 0usize;
    let (mut i, mut j) = (n, m);
    while i > 0 && j > 0 {
        if a[ta[i - 1].clone()] == b[tb[j - 1].clone()] {
            matched_a[i - 1] = true;
            matched_b[j - 1] = true;
            matches += 1;
            i -= 1;
            j -= 1;
        } else if dp[i - 1][j] >= dp[i][j - 1] {
            i -= 1;
        } else {
            j -= 1;
        }
    }
    if matches * 3 < n.max(m) {
        return (Vec::new(), Vec::new());
    }
    (changed(&ta, &matched_a, a), changed(&tb, &matched_b, b))
}

/// Byte ranges of `query` in `text`, case-insensitive
/// (search-in-diff, Wave 14). Lowercasing can change byte
/// lengths for a few Unicode codepoints; when it does, fall
/// back to exact-case matching rather than return ranges that
/// do not line up with `text`.
pub fn match_ranges(text: &str, query: &str) -> Vec<Range<usize>> {
    if query.is_empty() || text.is_empty() {
        return Vec::new();
    }
    let lowered = text.to_lowercase();
    let needle = query.to_lowercase();
    let (haystack, needle) = if lowered.len() == text.len() && needle.len() == query.len() {
        (lowered.as_str(), needle.as_str())
    } else {
        (text, query)
    };
    let mut out = Vec::new();
    let mut from = 0usize;
    while let Some(at) = haystack[from..].find(needle) {
        let start = from + at;
        out.push(start..start + needle.len());
        from = start + needle.len().max(1);
    }
    out
}

/// Display-row indices whose text contains `query`
/// (case-insensitive), in paint order — the search-in-diff
/// stepper walks this list.
pub fn search_match_rows(rows: &[DiffDisplayRow], query: &str) -> Vec<usize> {
    if query.trim().is_empty() {
        return Vec::new();
    }
    let hits = |text: &str| !match_ranges(text, query).is_empty();
    rows.iter()
        .enumerate()
        .filter_map(|(ix, row)| {
            let matched = match row {
                DiffDisplayRow::Hunk { header } => hits(header),
                DiffDisplayRow::Notice { .. } => false,
                DiffDisplayRow::Unified { text, .. } => hits(text),
                DiffDisplayRow::Split { left, right } => [left, right]
                    .into_iter()
                    .flatten()
                    .any(|side| hits(&side.text)),
                DiffDisplayRow::SplitBlock { left, right } => {
                    left.iter().chain(right).any(|side| hits(&side.text))
                }
            };
            matched.then_some(ix)
        })
        .collect()
}

/// The next expand-context step: history starts at 5, the Git
/// diff at git's 3; each press roughly doubles the unchanged
/// lines around hunks, capped at 100 (the display caps still
/// bound what paints).
pub fn expanded_context(current: u32) -> u32 {
    match current {
        0..=2 => 3,
        3..=9 => 10,
        10..=24 => 25,
        25..=49 => 50,
        _ => 100,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notices(rows: &[DiffRow]) -> Vec<&str> {
        rows.iter()
            .filter_map(|r| match r {
                DiffRow::Notice { text } => Some(text.as_str()),
                DiffRow::Hunk { .. } | DiffRow::Line { .. } => None,
            })
            .collect()
    }

    #[test]
    fn binary_rename_delete_explain_themselves() {
        let (rows, _, _) = parse_unified_diff(
            "diff --git a/img.png b/img.png\nBinary files a/img.png and b/img.png differ\n",
        );
        assert!(notices(&rows).iter().any(|t| t.contains("Binary")));
        let (rows, _, _) = parse_unified_diff(
            "diff --git a/old.md b/new.md\nsimilarity index 100%\nrename from old.md\nrename to new.md\n",
        );
        assert!(notices(&rows).iter().any(|t| t.contains("Renamed: old.md")));
        let (rows, _, del) = parse_unified_diff(
            "diff --git a/gone.md b/gone.md\ndeleted file mode 100644\n--- a/gone.md\n+++ /dev/null\n@@ -1 +0,0 @@\n-bye\n",
        );
        assert!(notices(&rows).iter().any(|t| t.contains("deleted")));
        assert_eq!(del, 1);
    }

    #[test]
    fn huge_diff_is_capped_but_counted() {
        let mut diff = String::from("@@ -1,10000 +1,10000 @@\n");
        for i in 0..10000 {
            diff.push_str(&format!("-old {i}\n"));
        }
        for i in 0..10000 {
            diff.push_str(&format!("+new {i}\n"));
        }
        let (rows, add, del) = parse_unified_diff(&diff);
        assert_eq!((add, del), (10000, 10000));
        assert!(rows.len() <= MAX_DIFF_LINES + 2, "rows={}", rows.len());
        let adds = rows
            .iter()
            .filter(|r| {
                matches!(
                    r,
                    DiffRow::Line {
                        kind: DiffLineKind::Add,
                        ..
                    }
                )
            })
            .count();
        let dels = rows
            .iter()
            .filter(|r| {
                matches!(
                    r,
                    DiffRow::Line {
                        kind: DiffLineKind::Del,
                        ..
                    }
                )
            })
            .count();
        assert!(
            adds > 0 && dels > 0,
            "both sides survive the cap: +{adds} -{dels}"
        );
        assert!(notices(&rows).iter().any(|t| t.contains("truncated")));
        // Split display chunks the giant block so render budgets apply.
        let display = display_rows(&rows, DiffViewMode::Split);
        for row in &display {
            if let DiffDisplayRow::SplitBlock { left, right } = row {
                assert!(left.len() <= MAX_SPLIT_BLOCK_ROWS && right.len() <= MAX_SPLIT_BLOCK_ROWS);
            }
        }
    }

    #[test]
    fn display_rows_share_line_text_not_clone_it() {
        let (rows, _, _) = parse_unified_diff("@@ -1,2 +1,2 @@\n ctx\n-old\n+new\n");
        let parsed: Vec<Arc<str>> = rows
            .iter()
            .filter_map(|r| match r {
                DiffRow::Line { text, .. } => Some(text.clone()),
                DiffRow::Hunk { .. } | DiffRow::Notice { .. } => None,
            })
            .collect();
        for mode in [DiffViewMode::Unified, DiffViewMode::Split] {
            let display = display_rows(&rows, mode);
            let mut shown: Vec<Arc<str>> = Vec::new();
            for row in &display {
                match row {
                    DiffDisplayRow::Unified { text, .. } => shown.push(text.clone()),
                    DiffDisplayRow::Split { left, right } => {
                        // Context: both sides are the *same* allocation.
                        let (l, r) = (
                            left.as_ref().map(|s| &s.text),
                            right.as_ref().map(|s| &s.text),
                        );
                        if let (Some(l), Some(r)) = (l, r) {
                            assert!(Arc::ptr_eq(l, r));
                            shown.push(l.clone());
                        }
                    }
                    DiffDisplayRow::SplitBlock { left, right } => {
                        shown.extend(left.iter().chain(right).map(|s| s.text.clone()));
                    }
                    DiffDisplayRow::Hunk { .. } | DiffDisplayRow::Notice { .. } => {}
                }
            }
            assert!(!shown.is_empty());
            for text in &shown {
                assert!(
                    parsed.iter().any(|p| Arc::ptr_eq(p, text)),
                    "display text must alias parsed text in {mode:?}"
                );
            }
        }
    }

    #[test]
    fn added_file_split_is_full_width_unified() {
        let (rows, _, _) = parse_unified_diff(
            "new file mode 100644\n@@ -0,0 +1,2 @@\n+## Data Link (\u{09a1}\u{09c7}\u{099f}\u{09be})\n+long Bengali line that must wrap, never truncate\n",
        );
        let display = display_rows(&rows, DiffViewMode::Split);
        assert!(
            display.iter().all(|r| !matches!(
                r,
                DiffDisplayRow::Split { .. } | DiffDisplayRow::SplitBlock { .. }
            )),
            "no half-empty split rows for an added file: {display:?}"
        );
        assert!(display.iter().any(|r| matches!(
            r,
            DiffDisplayRow::Unified {
                kind: DiffLineKind::Add,
                ..
            }
        )));
    }

    #[test]
    fn empty_diff_shows_notice_not_blank() {
        let display = display_rows(&[], DiffViewMode::Split);
        assert!(matches!(&display[0], DiffDisplayRow::Notice { .. }));
    }

    #[test]
    fn unified_rows_carry_word_highlights() {
        let (rows, _, _) = parse_unified_diff(
            "@@ -1,2 +1,2 @@\n ctx\n-the quick brown fox jumps\n+the quick red fox leaps\n",
        );
        let display = display_rows(&rows, DiffViewMode::Unified);
        let lit: Vec<(&str, Vec<Range<usize>>)> = display
            .iter()
            .filter_map(|row| {
                if let DiffDisplayRow::Unified {
                    text, highlights, ..
                } = row
                    && !highlights.is_empty()
                {
                    Some((text.as_ref(), highlights.clone()))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(lit.len(), 2, "both sides of the pair light up: {lit:?}");
        assert!(lit[0].1.iter().any(|r| &lit[0].0[r.clone()] == "brown"));
        assert!(lit[1].1.iter().any(|r| &lit[1].0[r.clone()] == "red"));
    }

    #[test]
    fn search_matches_rows_case_insensitively() {
        let (rows, _, _) =
            parse_unified_diff("@@ -1,3 +1,3 @@\n Alpha ctx\n-old BETA\n+new beta here\n");
        for mode in [DiffViewMode::Unified, DiffViewMode::Split] {
            let display = display_rows(&rows, mode);
            let matches = search_match_rows(&display, "beta");
            assert_eq!(
                matches.len(),
                if mode == DiffViewMode::Unified { 2 } else { 1 },
                "{mode:?}"
            );
            assert_eq!(search_match_rows(&display, "ALPHA").len(), 1, "{mode:?}");
            assert!(search_match_rows(&display, "  ").is_empty());
            assert!(search_match_rows(&display, "gamma").is_empty());
        }
        assert_eq!(match_ranges("Beta beta BETA", "beta").len(), 3);
        assert!(match_ranges("abc", "").is_empty());
    }

    #[test]
    fn context_expands_in_steps_to_a_cap() {
        assert_eq!(expanded_context(3), 10);
        assert_eq!(expanded_context(5), 10);
        assert_eq!(expanded_context(10), 25);
        assert_eq!(expanded_context(50), 100);
        assert_eq!(expanded_context(100), 100);
    }

    #[test]
    fn word_diff_skips_very_long_lines() {
        let a = "alpha ".repeat(1000);
        let b = "alpha ".repeat(999) + "changed ";
        assert_eq!(word_diff(&a, &b), (Vec::new(), Vec::new()));
    }
}
