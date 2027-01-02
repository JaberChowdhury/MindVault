use gpui::{
    AnyElement, Hsla, IntoElement, ParentElement, SharedString, Styled, StyledText, TextRun, div,
    font, prelude::*, px,
};
use theme::Theme;
use ui::stack;

use crate::bezier::{Connector, connector_gutter};
use crate::model::{DiffDisplayRow, DiffLineKind, DiffSide, DiffViewMode, match_ranges};

#[derive(Clone, Debug)]
pub struct DiffViewState {
    pub title: String,
    pub path: String,
    pub rows: Vec<DiffDisplayRow>,
    pub mode: DiffViewMode,
    pub loading: bool,
    pub scanned_commits: usize,
    pub total_commits: Option<usize>,
    pub additions: usize,
    pub deletions: usize,
}

impl DiffViewState {
    pub fn progress_label(&self) -> String {
        match (self.loading, self.total_commits) {
            (true, Some(total)) => format!(
                "Scanning git history… {}/{total} commits",
                self.scanned_commits
            ),
            (true, None) => "Scanning git history…".to_string(),
            (false, Some(total)) => format!(
                "Scanned {}/{total} commits",
                self.scanned_commits.min(total)
            ),
            (false, None) => format!("{} commits", self.scanned_commits),
        }
    }
}

fn row_bg(theme: &Theme, kind: DiffLineKind) -> Hsla {
    match kind {
        DiffLineKind::Add => theme.success.opacity(if theme.appearance.is_dark() {
            0.16
        } else {
            0.12
        }),
        DiffLineKind::Del => theme.danger.opacity(if theme.appearance.is_dark() {
            0.16
        } else {
            0.10
        }),
        DiffLineKind::Context => gpui::transparent_black(),
    }
}
fn word_bg(theme: &Theme, kind: DiffLineKind) -> Hsla {
    match kind {
        DiffLineKind::Add => theme.success.opacity(if theme.appearance.is_dark() {
            0.32
        } else {
            0.22
        }),
        DiffLineKind::Del => theme.danger.opacity(if theme.appearance.is_dark() {
            0.32
        } else {
            0.22
        }),
        // Context rows carry highlights only from search-in-diff.
        DiffLineKind::Context => theme.accent.opacity(0.35),
    }
}
fn marker(kind: DiffLineKind) -> &'static str {
    match kind {
        DiffLineKind::Add => "+",
        DiffLineKind::Del => "-",
        DiffLineKind::Context => " ",
    }
}
fn fg(theme: &Theme, kind: DiffLineKind) -> Hsla {
    match kind {
        DiffLineKind::Add => theme.success,
        DiffLineKind::Del => theme.danger,
        DiffLineKind::Context => theme.text,
    }
}

fn gutter(theme: &Theme, value: Option<u32>, width: f32) -> gpui::Div {
    div()
        .w(px(width))
        .flex_shrink_0()
        .px(px(theme::layout::SPACE_8))
        .text_size(px(theme::layout::TEXT_11))
        .font_family(theme.font_mono.clone())
        .text_color(theme.text_faint)
        .child(value.map(|n| n.to_string()).unwrap_or_default())
}

fn styled_code(
    theme: &Theme,
    text: &str,
    color: Hsla,
    highlights: &[std::ops::Range<usize>],
    highlight: Hsla,
) -> StyledText {
    let mono = font(theme.font_mono.clone());
    let run = |len: usize, color: Hsla, bg: Option<Hsla>| TextRun {
        len,
        font: mono.clone(),
        color,
        background_color: bg,
        underline: None,
        strikethrough: None,
    };
    let mut runs = Vec::new();
    let mut pos = 0usize;
    for range in highlights {
        let start = range.start.min(text.len());
        let end = range.end.min(text.len());
        if start > pos {
            runs.push(run(start - pos, color, None));
        }
        if end > start {
            runs.push(run(end - start, color, Some(highlight)));
        }
        pos = end;
    }
    if pos < text.len() {
        runs.push(run(text.len() - pos, color, None));
    }
    if runs.is_empty() {
        runs.push(run(0, color, None));
    }
    StyledText::new(SharedString::from(text.to_string())).with_runs(runs)
}

/// Word highlights plus search hits, merged and sorted for
/// `styled_code` (which walks ranges left to right).
fn merged_highlights(
    text: &str,
    highlights: &[std::ops::Range<usize>],
    query: Option<&str>,
) -> Vec<std::ops::Range<usize>> {
    let Some(query) = query.filter(|q| !q.trim().is_empty()) else {
        return highlights.to_vec();
    };
    let mut all: Vec<std::ops::Range<usize>> = highlights.to_vec();
    all.extend(match_ranges(text, query));
    all.sort_by_key(|range| range.start);
    let mut merged: Vec<std::ops::Range<usize>> = Vec::new();
    for range in all {
        match merged.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => merged.push(range),
        }
    }
    merged
}

fn code_cell(
    theme: &Theme,
    text: &str,
    kind: DiffLineKind,
    highlights: &[std::ops::Range<usize>],
    wrap: bool,
) -> AnyElement {
    // Wrap on: the whole line is reachable (soft-wrap, no ellipsis).
    // Wrap off: one line per row, ellipsised — the tail needs the
    // horizontal scroll pane (scenario audit, Wave 11).
    let cell = div()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .text_size(px(theme::layout::TEXT_12_5))
        .line_height(px(theme::layout::TEXT_19))
        .py(px(theme::layout::SPACE_2))
        .pr(px(theme::layout::SPACE_12))
        .font_family(theme.font_mono.clone())
        .text_color(fg(theme, kind))
        .when(wrap, |d| d.whitespace_normal())
        .when(!wrap, |d| d.whitespace_nowrap().text_ellipsis());
    if highlights.is_empty() {
        cell.child(text.to_string()).into_any_element()
    } else {
        cell.child(styled_code(
            theme,
            text,
            fg(theme, kind),
            highlights,
            word_bg(theme, kind),
        ))
        .into_any_element()
    }
}

fn hunk_row(theme: &Theme, ix: usize, header: &str) -> AnyElement {
    let label = header
        .split("@@")
        .find(|p| !p.trim().is_empty())
        .map(|p| format!("@@ {} @@", p.trim()))
        .unwrap_or_else(|| header.to_string());
    let ctx = header
        .split("@@")
        .nth(2)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("");
    div()
        .id(("diff-hunk", ix))
        .w_full()
        .flex()
        .items_center()
        .gap(px(theme::layout::SPACE_10))
        .px(px(theme::layout::SPACE_12))
        .py(px(theme::layout::SPACE_6))
        .bg(theme.accent.opacity(if theme.appearance.is_dark() {
            0.10
        } else {
            0.07
        }))
        .border_y_1()
        .border_color(theme.border_faint)
        .text_size(px(theme::layout::TEXT_11))
        .font_family(theme.font_mono.clone())
        .child(div().text_color(theme.accent).child(label))
        .when(!ctx.is_empty(), |d| {
            d.child(div().text_color(theme.text_muted).child(ctx.to_string()))
        })
        .into_any_element()
}

fn unified_row(
    theme: &Theme,
    ix: usize,
    old: Option<u32>,
    new: Option<u32>,
    kind: DiffLineKind,
    text: &str,
    highlights: &[std::ops::Range<usize>],
    wrap: bool,
    query: Option<&str>,
    current: bool,
) -> AnyElement {
    let bg = if current {
        theme.accent.opacity(0.22)
    } else {
        row_bg(theme, kind)
    };
    let highlights = merged_highlights(text, highlights, query);
    let color = fg(theme, kind);
    div()
        .id(("diff-u", ix))
        .min_w_full()
        .flex()
        .items_start()
        .bg(bg)
        .border_b_1()
        .border_color(theme.border_faint.opacity(0.35))
        .child(gutter(theme, old, 52.0))
        .child(gutter(theme, new, 52.0))
        .child(
            div()
                .w(px(theme::layout::WIDTH_20))
                .flex_shrink_0()
                .px(px(theme::layout::SPACE_4))
                .text_size(px(theme::layout::TEXT_12))
                .font_family(theme.font_mono.clone())
                .text_color(color)
                .child(marker(kind)),
        )
        .child(code_cell(theme, text, kind, &highlights, wrap))
        .into_any_element()
}

fn split_side(
    theme: &Theme,
    side: Option<&DiffSide>,
    wrap: bool,
    query: Option<&str>,
) -> AnyElement {
    let (bg, no, kind, text, highlights) = match side {
        Some(s) => (
            row_bg(theme, s.kind),
            s.no,
            s.kind,
            s.text.as_ref(),
            s.highlights.as_slice(),
        ),
        None => (
            gpui::transparent_black(),
            None,
            DiffLineKind::Context,
            "",
            &[][..],
        ),
    };
    let mark = if side.is_some() { marker(kind) } else { " " };
    let color = fg(theme, kind);
    div()
        .flex_1()
        .min_w(px(theme::layout::WIDTH_220))
        .flex()
        .items_start()
        .overflow_hidden()
        .bg(bg)
        .border_b_1()
        .border_color(theme.border_faint.opacity(0.35))
        .child(gutter(theme, no, 52.0))
        .child(
            div()
                .w(px(theme::layout::WIDTH_18))
                .flex_shrink_0()
                .px(px(theme::layout::SPACE_2))
                .text_size(px(theme::layout::TEXT_12))
                .font_family(theme.font_mono.clone())
                .text_color(color)
                .child(mark),
        )
        .child(code_cell(
            theme,
            text,
            kind,
            &merged_highlights(text, highlights, query),
            wrap,
        ))
        .into_any_element()
}

fn split_row(
    theme: &Theme,
    ix: usize,
    left: Option<&DiffSide>,
    right: Option<&DiffSide>,
    wrap: bool,
    query: Option<&str>,
    current: bool,
) -> AnyElement {
    div()
        .id(("diff-s", ix))
        .min_w_full()
        .flex()
        .items_stretch()
        .when(current, |d| d.bg(theme.accent.opacity(0.22)))
        .child(split_side(theme, left, wrap, query))
        .child(
            div()
                .w(px(theme::layout::WIDTH_1))
                .flex_shrink_0()
                .bg(theme.border),
        )
        .child(split_side(theme, right, wrap, query))
        .into_any_element()
}

fn split_block(
    theme: &Theme,
    ix: usize,
    left: &[DiffSide],
    right: &[DiffSide],
    query: Option<&str>,
    current: bool,
) -> AnyElement {
    let row_h = 24.0f32;
    let rows = left.len().max(right.len()).max(1);
    let total_h = rows as f32 * row_h;
    let mut left_col = div()
        .flex_1()
        .min_w(px(theme::layout::WIDTH_220))
        .flex()
        .flex_col()
        .overflow_hidden();
    let mut right_col = div()
        .flex_1()
        .min_w(px(theme::layout::WIDTH_220))
        .flex()
        .flex_col()
        .overflow_hidden();

    for i in 0..rows {
        let l = left.get(i);
        let r = right.get(i);
        // left
        let (bg, no, kind, text, highlights) = match l {
            Some(s) => (
                row_bg(theme, s.kind),
                s.no,
                s.kind,
                s.text.as_ref(),
                s.highlights.as_slice(),
            ),
            None => (
                gpui::transparent_black(),
                None,
                DiffLineKind::Context,
                "",
                &[][..],
            ),
        };
        let mark = if l.is_some() { marker(kind) } else { " " };
        let color = fg(theme, kind);
        left_col = left_col.child(
            div()
                .h(px(row_h))
                .w_full()
                .min_w_0()
                .flex()
                .items_start()
                .bg(bg)
                .border_b_1()
                .border_color(theme.border_faint.opacity(0.35))
                .child(gutter(theme, no, 52.0))
                .child(
                    div()
                        .w(px(theme::layout::WIDTH_18))
                        .flex_shrink_0()
                        .px(px(theme::layout::SPACE_2))
                        .text_size(px(theme::layout::TEXT_12))
                        .font_family(theme.font_mono.clone())
                        .text_color(color)
                        .child(mark),
                )
                .child(code_cell(
                    theme,
                    text,
                    kind,
                    &merged_highlights(text, highlights, query),
                    false,
                )),
        );
        // right
        let (bg, no, kind, text, highlights) = match r {
            Some(s) => (
                row_bg(theme, s.kind),
                s.no,
                s.kind,
                s.text.as_ref(),
                s.highlights.as_slice(),
            ),
            None => (
                gpui::transparent_black(),
                None,
                DiffLineKind::Context,
                "",
                &[][..],
            ),
        };
        let mark = if r.is_some() { marker(kind) } else { " " };
        let color = fg(theme, kind);
        right_col = right_col.child(
            div()
                .h(px(row_h))
                .w_full()
                .min_w_0()
                .flex()
                .items_start()
                .bg(bg)
                .border_b_1()
                .border_color(theme.border_faint.opacity(0.35))
                .child(gutter(theme, no, 52.0))
                .child(
                    div()
                        .w(px(theme::layout::WIDTH_18))
                        .flex_shrink_0()
                        .px(px(theme::layout::SPACE_2))
                        .text_size(px(theme::layout::TEXT_12))
                        .font_family(theme.font_mono.clone())
                        .text_color(color)
                        .child(mark),
                )
                .child(code_cell(
                    theme,
                    text,
                    kind,
                    &merged_highlights(text, highlights, query),
                    false,
                )),
        );
    }

    let (fill_color, stroke_color) = if !left.is_empty() && !right.is_empty() {
        (
            theme.accent.opacity(if theme.appearance.is_dark() {
                0.16
            } else {
                0.10
            }),
            theme.accent.opacity(if theme.appearance.is_dark() {
                0.85
            } else {
                0.70
            }),
        )
    } else if !right.is_empty() {
        (
            theme.success.opacity(if theme.appearance.is_dark() {
                0.16
            } else {
                0.10
            }),
            theme.success.opacity(if theme.appearance.is_dark() {
                0.85
            } else {
                0.70
            }),
        )
    } else {
        (
            theme.danger.opacity(if theme.appearance.is_dark() {
                0.16
            } else {
                0.10
            }),
            theme.danger.opacity(if theme.appearance.is_dark() {
                0.85
            } else {
                0.70
            }),
        )
    };
    let connector = Connector {
        left_top: 0.0,
        left_bottom: total_h * (left.len().max(1) as f32 / rows as f32),
        right_top: 0.0,
        right_bottom: total_h * (right.len().max(1) as f32 / rows as f32),
        fill_color,
        stroke_color,
    };
    let border = theme.border.opacity(if theme.appearance.is_dark() {
        0.75
    } else {
        0.65
    });

    let center = div()
        .w(px(theme::layout::WIDTH_44))
        .h(px(total_h))
        .flex_shrink_0()
        .relative()
        .overflow_hidden()
        .child(connector_gutter(
            vec![connector],
            theme.content_bg(),
            border,
        ));

    div()
        .id(("diff-sb", ix))
        .min_w_full()
        .flex()
        .items_stretch()
        .when(current, |d| d.bg(theme.accent.opacity(0.22)))
        .border_b_1()
        .border_color(theme.border_faint.opacity(0.25))
        .child(left_col)
        .child(center)
        .child(right_col)
        .into_any_element()
}

/// Paint display rows. `wrap` soft-wraps long lines instead of
/// ellipsising them; a wrapped split block pairs its rows without
/// the Bezier connector (its height is no longer rows x row_h).
pub fn render_rows(theme: &Theme, rows: &[DiffDisplayRow], wrap: bool) -> AnyElement {
    render_rows_search(theme, rows, wrap, None, None)
}

/// [`render_rows`] with search-in-diff: hits in `query` are
/// highlighted in place, and the `current` display row (the
/// stepper's landing row) is tinted so it can be found after
/// stepping. Rows are not filtered — context stays readable.
pub fn render_rows_search(
    theme: &Theme,
    rows: &[DiffDisplayRow],
    wrap: bool,
    query: Option<&str>,
    current: Option<usize>,
) -> AnyElement {
    let mut col = stack::column().min_w_full();
    // Budget painted *lines*, not display rows: one SplitBlock can hold
    // hundreds of lines, so counting rows alone let a 10k-line rewrite
    // paint 20k elements (scenario audit, Wave 6).
    let max_lines = 1500usize;
    let mut budget = max_lines;
    let mut truncated = false;
    let mut visible: Vec<&DiffDisplayRow> = Vec::new();
    for row in rows {
        let lines = match row {
            DiffDisplayRow::SplitBlock { left, right } => left.len().max(right.len()).max(1),
            DiffDisplayRow::Hunk { .. }
            | DiffDisplayRow::Notice { .. }
            | DiffDisplayRow::Unified { .. }
            | DiffDisplayRow::Split { .. } => 1,
        };
        if lines > budget {
            truncated = true;
            break;
        }
        budget -= lines;
        visible.push(row);
    }

    for (ix, row) in visible.iter().enumerate() {
        let row = *row;
        let el = match row {
            DiffDisplayRow::Hunk { header } => hunk_row(theme, ix, header),
            DiffDisplayRow::Notice { text, tone: _ } => div()
                .id(("diff-notice", ix))
                .w_full()
                .px(px(theme::layout::SPACE_14))
                .py(px(theme::layout::SPACE_12))
                .text_size(px(theme::layout::TEXT_12))
                .text_color(theme.text_muted)
                .child(text.clone())
                .into_any_element(),
            DiffDisplayRow::Unified {
                old,
                new,
                kind,
                text,
                highlights,
            } => unified_row(
                theme,
                ix,
                *old,
                *new,
                *kind,
                text,
                highlights,
                wrap,
                query,
                current == Some(ix),
            ),
            DiffDisplayRow::Split { left, right } => split_row(
                theme,
                ix,
                left.as_ref(),
                right.as_ref(),
                wrap,
                query,
                current == Some(ix),
            ),
            // Wrap when asked, and always when a line is long:
            // the fixed-height Bezier block ellipsises, which cut
            // Bengali note lines mid-sentence in history.
            DiffDisplayRow::SplitBlock { left, right }
                if wrap
                    || left
                        .iter()
                        .chain(right.iter())
                        .any(|side| side.text.chars().count() > 72) =>
            {
                let mut block = stack::column().min_w_full();
                for j in 0..left.len().max(right.len()) {
                    block = block.child(split_row(
                        theme,
                        ix,
                        left.get(j),
                        right.get(j),
                        true,
                        query,
                        current == Some(ix),
                    ));
                }
                block.into_any_element()
            }
            DiffDisplayRow::SplitBlock { left, right } => {
                split_block(theme, ix, left, right, query, current == Some(ix))
            }
        };
        col = col.child(el);
    }
    if truncated {
        col = col.child(
            div()
                .px(px(theme::layout::SPACE_12))
                .py(px(theme::layout::SPACE_10))
                .text_size(px(theme::layout::TEXT_11))
                .text_color(theme.text_muted)
                .bg(theme.surface_raised)
                .child(format!(
                    "Diff truncated for performance (showing first {max_lines} lines)."
                )),
        );
    }
    col.into_any_element()
}
