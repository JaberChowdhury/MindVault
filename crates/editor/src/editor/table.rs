//! Table movement shared by the handle drag and menu actions, and the
//! Advanced Tables operations the menu offers: sort, alignment,
//! duplicate, formulas, and CSV. The operations themselves are pure and
//! live in `markdown::tables`; this is the undo-and-caret wrapping.

use super::*;
use gpui::AnyElement;

pub(super) struct TableDrag {
    pub block: usize,
    pub line: Line,
    pub start: gpui::Point<gpui::Pixels>,
    pub to: Option<usize>,
}

impl Editor {
    /// Move a body row to its final index, preserving selection and anchors.
    pub fn move_row(&mut self, block: usize, from: usize, to: usize, cx: &mut Context<Self>) {
        self.move_table_line(block, Line::Row(from), to, cx);
    }

    /// Move a column with its header and alignment.
    pub fn move_column(&mut self, block: usize, from: usize, to: usize, cx: &mut Context<Self>) {
        self.move_table_line(block, Line::Column(from), to, cx);
    }

    fn move_table_line(&mut self, block: usize, from: Line, to: usize, cx: &mut Context<Self>) {
        if !self.blocks() {
            return;
        }
        let Some(BlockKind::Table { header, rows, .. }) =
            self.doc.blocks.get(block).map(|b| &b.kind)
        else {
            return;
        };
        let valid = match from {
            Line::Row(from) => {
                from != to && from > 0 && to > 0 && from <= rows.len() && to <= rows.len()
            }
            Line::Column(from) => {
                let width = rows
                    .iter()
                    .map(Vec::len)
                    .chain([header.len()])
                    .max()
                    .unwrap_or(0);
                from != to && from < width && to < width
            }
        };
        if !valid {
            return;
        }
        self.edit(EditKind::Structure, cx, |this| {
            match from {
                Line::Row(from) => this.doc.edit().move_row(block, from, to),
                Line::Column(from) => this.doc.edit().move_column(block, from, to),
            };
            let delta = Delta::CellsMoved { block, from, to };
            this.selection = Selection::new(
                delta.cursor(this.selection.anchor).unwrap(),
                delta.cursor(this.selection.head).unwrap(),
            );
            this.hovered_cell = None;
            vec![delta]
        });
    }

    pub(super) fn drag_table_to(
        &mut self,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = &mut self.table_drag else {
            return;
        };
        if (position - drag.start).magnitude() > 4.0 {
            self.table_dragged = true;
            self.table_menu.close();
        }
        if !self.table_dragged {
            return;
        }
        drag.to = self
            .layouts
            .block_bounds(drag.block)
            .filter(|bounds| bounds.contains(&position))
            .and_then(|_| self.doc.blocks.get(drag.block))
            .and_then(|block| {
                block.parts().into_iter().find_map(|part| {
                    let bounds = self.layouts.cell_bounds(drag.block, part)?;
                    match (drag.line, part) {
                        (Line::Row(from), Part::Cell { row, .. })
                            if from > 0
                                && row > 0
                                && position.y >= bounds.top()
                                && position.y <= bounds.bottom() =>
                        {
                            Some(row)
                        }
                        (Line::Column(_), Part::Cell { column, .. })
                            if position.x >= bounds.left() && position.x <= bounds.right() =>
                        {
                            Some(column)
                        }
                        _ => None,
                    }
                })
            });
        cx.notify();
    }

    pub(super) fn drop_table_drag(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.table_drag.take() else {
            return false;
        };
        if self.table_dragged
            && let Some(to) = drag.to
        {
            self.move_table_line(drag.block, drag.line, to, cx);
        }
        cx.notify();
        true
    }

    pub(super) fn table_drop_indicator(&self, theme: &theme::Theme) -> Option<AnyElement> {
        let drag = self.table_drag.as_ref()?;
        let to = drag.to?;
        let table = self.layouts.block_bounds(drag.block)?;
        let lane = gpui::px(markdown::render::TABLE_CONTROL_SIZE);
        let (part, after) = match drag.line {
            Line::Row(from) if from != to => (Part::Cell { row: to, column: 0 }, to > from),
            Line::Column(from) if from != to => {
                let row =
                    self.doc.blocks[drag.block]
                        .parts()
                        .first()
                        .and_then(|part| match part {
                            Part::Cell { row, .. } => Some(*row),
                            _ => None,
                        })?;
                (Part::Cell { row, column: to }, to > from)
            }
            _ => return None,
        };
        let cell = self.layouts.cell_bounds(drag.block, part)?;
        let mark = div()
            .absolute()
            .bg(theme.drop_line)
            .debug_selector(|| "table-drop".into());
        Some(
            match drag.line {
                Line::Row(_) => mark
                    .left(table.left() - self.origin.x + lane)
                    .top(if after { cell.bottom() } else { cell.top() } - self.origin.y)
                    .w(table.size.width - lane * 2.0)
                    .h(gpui::px(theme::layout::LENGTH_1)),
                Line::Column(_) => mark
                    .left(if after { cell.right() } else { cell.left() } - self.origin.x)
                    .top(table.top() - self.origin.y + lane)
                    .w(gpui::px(theme::layout::LENGTH_1))
                    .h(table.size.height - lane * 2.0),
            }
            .into_any_element(),
        )
    }

    /// Sort table `block`'s body rows by `column`, numeric-aware, blanks
    /// last. The caret stays on its coordinates; the row under it changes.
    pub fn sort_table_column(
        &mut self,
        block: usize,
        column: usize,
        direction: markdown::SortDirection,
        cx: &mut Context<Self>,
    ) {
        if !self.blocks() {
            return;
        }
        self.edit(EditKind::Structure, cx, |this| {
            this.doc.edit().sort_table(block, column, direction);
            this.selection = this.selection.clamp(&this.doc);
            vec![]
        });
    }

    /// Set `column` of table `block` to `align`. The serializer pads the
    /// column to match, so the source shows the alignment too.
    pub fn set_table_alignment(
        &mut self,
        block: usize,
        column: usize,
        align: markdown::Align,
        cx: &mut Context<Self>,
    ) {
        if !self.blocks() {
            return;
        }
        self.edit(EditKind::Structure, cx, |this| {
            this.doc.edit().set_table_alignment(block, column, align);
            vec![]
        });
    }

    /// Copy body row `row` of table `block` in below itself, caret in the
    /// copy's first cell.
    pub fn duplicate_row(&mut self, block: usize, row: usize, cx: &mut Context<Self>) {
        if !self.blocks() || row == 0 {
            return;
        }
        self.edit(EditKind::Structure, cx, |this| {
            if this.doc.edit().duplicate_row(block, row) {
                this.selection = Selection::at(Cursor::new(
                    block,
                    Part::Cell {
                        row: row + 1,
                        column: 0,
                    },
                    0,
                ));
            }
            vec![Delta::Cells {
                block,
                row: Some(row + 1),
                column: None,
            }]
        });
    }

    /// Copy `column` of table `block` in to its right, caret in the copy on
    /// the caret's row when the caret is in this table.
    pub fn duplicate_column(&mut self, block: usize, column: usize, cx: &mut Context<Self>) {
        if !self.blocks() {
            return;
        }
        let row = match self.cursor() {
            Cursor {
                block: at,
                part: Part::Cell { row, .. },
                ..
            } if at == block => row,
            _ => 0,
        };
        self.edit(EditKind::Structure, cx, |this| {
            if this.doc.edit().duplicate_column(block, column) {
                this.selection = Selection::at(Cursor::new(
                    block,
                    Part::Cell {
                        row,
                        column: column + 1,
                    },
                    0,
                ));
            }
            vec![Delta::Cells {
                block,
                row: None,
                column: Some(column + 1),
            }]
        });
    }

    /// Replace every formula cell in table `block` (`=SUM(ABOVE)` and
    /// friends) with its value. One undo step brings the formulas back.
    pub fn evaluate_table_formulas(&mut self, block: usize, cx: &mut Context<Self>) {
        if !self.blocks() {
            return;
        }
        self.edit(EditKind::Structure, cx, |this| {
            this.doc.edit().evaluate_table_formulas(block);
            this.selection = this.selection.clamp(&this.doc);
            vec![]
        });
    }

    /// Put table `block` on the clipboard as CSV. Not an edit.
    pub fn copy_table_as_csv(&mut self, block: usize, cx: &mut Context<Self>) {
        if let Some(csv) = self.doc.table_csv(block) {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(csv));
        }
    }

    /// Replace table `block` with the CSV or TSV on the clipboard — the
    /// explicit import, as opposed to a spreadsheet paste, which the paste
    /// path recognises on its own. Does nothing when the clipboard holds
    /// no grid.
    pub fn replace_table_with_clipboard(&mut self, block: usize, cx: &mut Context<Self>) {
        if !self.blocks() {
            return;
        }
        let Some(grid) = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .and_then(|text| markdown::tables::parse_delimited(&text))
        else {
            return;
        };
        self.edit(EditKind::Structure, cx, |this| {
            if this.doc.edit().set_table_grid(block, grid) {
                this.selection =
                    Selection::at(Cursor::new(block, Part::Cell { row: 0, column: 0 }, 0));
            }
            vec![]
        });
    }
}
