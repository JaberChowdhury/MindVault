//! Tables.

use super::*;

/// A GFM table.
///
/// Columns are content-proportional with a per-column floor: each cell is
/// shaped unwrapped to get its max-content width, and the flex resolution does
/// the rest. When even the floors no longer fit, the table scrolls sideways
/// rather than crushing every column into per-character wrapping.
#[allow(
    clippy::too_many_arguments,
    reason = "a table, its overlay, and what paints them"
)]
pub(super) fn table(
    align: &[Align],
    header: &[Text],
    rows: &[Vec<Text>],
    overlay: Overlay,
    typography: &Typography,
    theme: &Theme,
    window: &mut Window,
    cx: &App,
) -> AnyElement {
    let ix = overlay.block;
    let all: Vec<&[Text]> = std::iter::once(header)
        .filter(|row| !row.is_empty())
        .chain(rows.iter().map(|row| row.as_slice()))
        .collect();
    let columns = all.iter().map(|row| row.len()).max().unwrap_or(0);
    if columns == 0 {
        return gpui::Empty.into_any_element();
    }
    let has_header = !header.is_empty();

    // Paint caps (see `caps`): rows/cells bounded while the selection
    // is elsewhere, and column widths estimated instead of shaping
    // every cell on every frame once the table is large. The 100x20
    // audit table shaped 2,000 cells per frame just to size columns.
    let total_rows = all.len();
    let selection_here = overlay.selection_touches_block();
    let mut painted = painted_rows(total_rows, MAX_PAINTED_TABLE_ROWS, selection_here);
    if !selection_here {
        painted = painted.min((MAX_PAINTED_TABLE_CELLS / columns).max(1));
    }
    let shape_cells = total_rows.saturating_mul(columns) <= TABLE_SHAPE_CELL_LIMIT;

    let text_system = window.text_system();
    let mut flats: Vec<Vec<Option<(Flat, usize)>>> = Vec::with_capacity(painted);
    let mut content = vec![0.0f32; columns];
    for (r, row) in all.iter().take(painted).enumerate() {
        let weight = if has_header && r == 0 {
            FontWeight::BOLD
        } else {
            FontWeight::NORMAL
        };
        let mut out = Vec::with_capacity(columns);
        for (c, natural) in content.iter_mut().enumerate() {
            let Some(cell) = row.get(c) else {
                out.push(None);
                continue;
            };
            // `all` drops an empty header, so a table without one starts
            // at part row 1 — row 0 is the header slot whether or not it
            // is filled. (The paint loop below derives the same part.)
            let part = Part::Cell {
                row: if has_header { r } else { r + 1 },
                column: c,
            };
            let flat = flatten_with_math(
                cell,
                weight,
                theme,
                overlay.selection_touches_block(),
                |name| crate::paint::marks::paint_of(cx, name, theme),
                |url| crate::app::link::preview(crate::Link::new(url, overlay.base), cx),
                InlineMath::of(&overlay.at(part), cell.text.len(), cx),
            );
            if !flat.text.is_empty() {
                let width = if shape_cells {
                    f32::from(
                        text_system
                            .shape_line(
                                flat.text.clone(),
                                px(typography.body.size()),
                                &flat.runs,
                                None,
                            )
                            .width(),
                    )
                } else {
                    estimated_cell_width(flat.text.chars().count(), typography.body.size())
                };
                *natural = natural.max(width);
            }
            out.push(Some((flat, cell.text.len())));
        }
        flats.push(out);
    }

    let naturals: Vec<f32> = content
        .iter()
        .map(|width| width.max(TABLE_MIN_COLUMN_CONTENT) + 2.0 * TABLE_CELL_PADDING)
        .collect();
    let minimums: Vec<f32> = naturals
        .iter()
        .map(|natural| natural.min(TABLE_MIN_COLUMN_WIDTH))
        .collect();
    let hairline = theme.border;

    let mut inner = div()
        .flex()
        .flex_col()
        .w_full()
        .min_w(px(minimums.iter().sum::<f32>()));
    for (r, row) in flats.into_iter().enumerate() {
        if r > 0 {
            // The divider under the header is stronger than the body
            // hairlines: bold alone left the header indistinct from
            // the first body row (Wave 11).
            let under_header = has_header && r == 1;
            inner = inner.child(
                div()
                    .flex_none()
                    .h(px(if under_header {
                        TABLE_DIVIDER * 2.0
                    } else {
                        TABLE_DIVIDER
                    }))
                    .w_full()
                    .bg(if under_header {
                        theme.text_faint
                    } else {
                        hairline
                    }),
            );
        }
        let mut row_el = div().flex().flex_row();
        if has_header && r == 0 {
            // Header fill: a raised surface band, theme-token based
            // so light/dark/glass all keep contrast.
            row_el = row_el
                .bg(theme.surface_raised)
                .rounded(px(theme::layout::RADIUS_6));
        }
        for (c, cell) in row.into_iter().enumerate() {
            let mut cell_el = div()
                .flex_grow(naturals[c])
                .flex_shrink(naturals[c])
                .flex_basis(px(theme::layout::WIDTH_0))
                .min_w(px(minimums[c]))
                .p(px(TABLE_CELL_PADDING))
                .text_size(px(typography.body.size()))
                .line_height(px(typography.body.line_height()));
            cell_el = match align.get(c).copied().unwrap_or_default() {
                Align::Left => cell_el,
                Align::Center => cell_el.text_center(),
                Align::Right => cell_el.text_right(),
            };
            if let Some((flat, len)) = cell {
                // `all` drops an empty header, so a table without one starts at
                // part row 1 — row 0 is the header slot whether or not it is
                // filled.
                let row = if has_header { r } else { r + 1 };
                let part = Part::Cell { row, column: c };
                cell_el = cell_el.relative().children(overlay.layouts.map(|layouts| {
                    let layouts = layouts.clone();
                    canvas(
                        move |bounds, _, _| layouts.record_cell(ix, part, bounds),
                        |_, _, _, _| (),
                    )
                    .absolute()
                    .top(px(theme::layout::SPACE_0))
                    .left(px(theme::layout::SPACE_0))
                    .size_full()
                }));
                // The column's alignment, with auto-direction in
                // the default case: an RTL cell in a left column
                // hangs from the right, as its paragraph would.
                let cell_align = match align.get(c).copied().unwrap_or_default() {
                    Align::Center => TextAlign::Center,
                    Align::Right => TextAlign::Right,
                    Align::Left if crate::bidi::paragraph_direction(&flat.text).is_rtl() => {
                        TextAlign::Right
                    }
                    Align::Left => TextAlign::Left,
                };
                cell_el = cell_el.child(painted_text(
                    flat,
                    len,
                    typography.body.size(),
                    typography.body.line_height(),
                    overlay.at(part),
                    theme,
                    cell_align,
                ));
            }
            row_el = row_el.child(cell_el);
        }
        inner = inner.child(row_el);
    }

    let table = ui::scroll::Viewport::new(
        format!("md-table-scroll-{ix}"),
        div()
            .id(ElementId::named_usize("md-table", ix))
            .w_full()
            .child(inner),
        gpui::Axis::Horizontal,
    );
    // Honest affordances: a wide table scrolls sideways (the audit
    // found columns silently cut off) — said above the table, where
    // it is seen before scrolling — and a capped table says below
    // how much of it is not painted.
    let hint = (columns > TABLE_SCROLL_HINT_COLUMNS).then(|| {
        SharedString::from(format!(
            "{columns} columns — scroll sideways to see them all."
        ))
    });
    let truncated = (painted < total_rows).then(|| {
        SharedString::from(format!(
            "Showing first {painted} of {total_rows} rows. \
             Click into the table to edit it in full."
        ))
    });
    let notice = |text: SharedString, above: bool| {
        div()
            .when(above, |el| el.pb(px(theme::layout::SPACE_6)))
            .when(!above, |el| el.pt(px(theme::layout::SPACE_6)))
            .text_size(px(theme::layout::TEXT_12))
            .text_color(theme.text_muted)
            .child(text)
            .into_any_element()
    };
    let table = if hint.is_none() && truncated.is_none() {
        table.into_any_element()
    } else {
        div()
            .flex()
            .flex_col()
            .w_full()
            .children(hint.map(|hint| notice(hint, true)))
            .child(table)
            .children(truncated.map(|text| notice(text, false)))
            .into_any_element()
    };
    if overlay.table_controls {
        div()
            .w_full()
            .p(px(TABLE_CONTROL_SIZE))
            .child(table)
            .into_any_element()
    } else {
        table
    }
}
