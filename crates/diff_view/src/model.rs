use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffViewMode {
    Unified,
    Split,
}

#[derive(Clone, Debug)]
pub enum DiffRow {
    Hunk { header: String },
    Line {
        old: Option<u32>,
        new: Option<u32>,
        kind: DiffLineKind,
        text: String,
    },
}

#[derive(Clone, Debug)]
pub enum DiffDisplayRow {
    Hunk { header: String },
    Notice { text: String, tone: DiffNoticeTone },
    Unified {
        old: Option<u32>,
        new: Option<u32>,
        kind: DiffLineKind,
        text: String,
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
}

#[derive(Clone, Debug)]
pub struct DiffSide {
    pub no: Option<u32>,
    pub kind: DiffLineKind,
    pub text: String,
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
            rows.push(DiffRow::Hunk { header: line.to_string() });
            continue;
        }
        if !in_hunk {
            continue;
        }
        if let Some(text) = line.strip_prefix('+') {
            rows.push(DiffRow::Line { old: None, new: Some(new_line), kind: DiffLineKind::Add, text: text.to_string() });
            additions += 1;
            new_line = new_line.saturating_add(1);
        } else if let Some(text) = line.strip_prefix('-') {
            rows.push(DiffRow::Line { old: Some(old_line), new: None, kind: DiffLineKind::Del, text: text.to_string() });
            deletions += 1;
            old_line = old_line.saturating_add(1);
        } else if let Some(text) = line.strip_prefix(' ') {
            rows.push(DiffRow::Line { old: Some(old_line), new: Some(new_line), kind: DiffLineKind::Context, text: text.to_string() });
            old_line = old_line.saturating_add(1);
            new_line = new_line.saturating_add(1);
        } else if line.is_empty() {
            rows.push(DiffRow::Line { old: Some(old_line), new: Some(new_line), kind: DiffLineKind::Context, text: String::new() });
            old_line = old_line.saturating_add(1);
            new_line = new_line.saturating_add(1);
        }
    }

    (rows, additions, deletions)
}

pub fn display_rows(rows: &[DiffRow], mode: DiffViewMode) -> Vec<DiffDisplayRow> {
    match mode {
        DiffViewMode::Unified => rows.iter().map(|row| match row {
            DiffRow::Hunk { header } => DiffDisplayRow::Hunk { header: header.clone() },
            DiffRow::Line { old, new, kind, text } => DiffDisplayRow::Unified { old: *old, new: *new, kind: *kind, text: text.clone() },
        }).collect(),
        DiffViewMode::Split => split_rows(rows),
    }
}

fn split_rows(rows: &[DiffRow]) -> Vec<DiffDisplayRow> {
    let mut out = Vec::with_capacity(rows.len());
    let mut i = 0usize;
    while i < rows.len() {
        match &rows[i] {
            DiffRow::Hunk { header } => { out.push(DiffDisplayRow::Hunk { header: header.clone() }); i += 1; }
            DiffRow::Line { kind: DiffLineKind::Context, old, new, text } => {
                out.push(DiffDisplayRow::Split {
                    left: Some(DiffSide { no: *old, kind: DiffLineKind::Context, text: text.clone(), highlights: Vec::new() }),
                    right: Some(DiffSide { no: *new, kind: DiffLineKind::Context, text: text.clone(), highlights: Vec::new() }),
                });
                i += 1;
            }
            DiffRow::Line { .. } => {
                let mut dels: Vec<(Option<u32>, String)> = Vec::new();
                let mut adds: Vec<(Option<u32>, String)> = Vec::new();
                while i < rows.len() {
                    match &rows[i] {
                        DiffRow::Line { kind: DiffLineKind::Del, old, text, .. } => { dels.push((*old, text.clone())); i += 1; }
                        DiffRow::Line { kind: DiffLineKind::Add, new, text, .. } => { adds.push((*new, text.clone())); i += 1; }
                        DiffRow::Hunk { .. } | DiffRow::Line { .. } => break,
                    }
                }
                let mut left_sides = Vec::new();
                let mut right_sides = Vec::new();
                let paired = dels.len().max(adds.len());
                for j in 0..paired {
                    match (dels.get(j), adds.get(j)) {
                        (Some((no, text)), Some((new_no, new_text))) => {
                            let (lh, rh) = word_diff(text, new_text);
                            left_sides.push(DiffSide { no: *no, kind: DiffLineKind::Del, text: text.clone(), highlights: lh });
                            right_sides.push(DiffSide { no: *new_no, kind: DiffLineKind::Add, text: new_text.clone(), highlights: rh });
                        }
                        (Some((no, text)), None) => left_sides.push(DiffSide { no: *no, kind: DiffLineKind::Del, text: text.clone(), highlights: Vec::new() }),
                        (None, Some((new_no, text))) => right_sides.push(DiffSide { no: *new_no, kind: DiffLineKind::Add, text: text.clone(), highlights: Vec::new() }),
                        (None, None) => {}
                    }
                }
                out.push(DiffDisplayRow::SplitBlock { left: left_sides, right: right_sides });
            }
        }
    }
    out
}

pub fn word_diff(a: &str, b: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    const MAX_TOKENS: usize = 400;
    fn tokenize(s: &str) -> Vec<Range<usize>> {
        let mut out = Vec::new();
        let mut start = 0usize;
        let mut last: Option<u8> = None;
        for (i, ch) in s.char_indices() {
            let class = if ch.is_alphanumeric() || ch == '_' { 1 } else if ch.is_whitespace() { 2 } else { 3 };
            if last.is_some_and(|c| c != class) {
                if i > start { out.push(start..i); }
                start = i;
            }
            last = Some(class);
        }
        if start < s.len() { out.push(start..s.len()); }
        out
    }
    fn changed(tokens: &[Range<usize>], matched: &[bool], text: &str) -> Vec<Range<usize>> {
        let mut out: Vec<Range<usize>> = Vec::new();
        for (ix, range) in tokens.iter().enumerate() {
            if matched[ix] || text[range.clone()].trim().is_empty() { continue; }
            match out.last_mut() {
                Some(last) if last.end == range.start => last.end = range.end,
                _ => out.push(range.clone()),
            }
        }
        out
    }
    let ta = tokenize(a);
    let tb = tokenize(b);
    if ta.is_empty() || tb.is_empty() || ta.len() > MAX_TOKENS || tb.len() > MAX_TOKENS { return (Vec::new(), Vec::new()); }
    let (n, m) = (ta.len(), tb.len());
    let mut dp = vec![vec![0u16; m + 1]; n + 1];
    for i in 1..=n {
        for j in 1..=m {
            dp[i][j] = if a[ta[i - 1].clone()] == b[tb[j - 1].clone()] { dp[i - 1][j - 1].saturating_add(1) } else { dp[i - 1][j].max(dp[i][j - 1]) };
        }
    }
    let mut matched_a = vec![false; n];
    let mut matched_b = vec![false; m];
    let mut matches = 0usize;
    let (mut i, mut j) = (n, m);
    while i > 0 && j > 0 {
        if a[ta[i - 1].clone()] == b[tb[j - 1].clone()] { matched_a[i - 1] = true; matched_b[j - 1] = true; matches += 1; i -= 1; j -= 1; }
        else if dp[i - 1][j] >= dp[i][j - 1] { i -= 1; } else { j -= 1; }
    }
    if matches * 3 < n.max(m) { return (Vec::new(), Vec::new()); }
    (changed(&ta, &matched_a, a), changed(&tb, &matched_b, b))
}
