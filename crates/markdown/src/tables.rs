//! Advanced table operations over the [`BlockKind::Table`] model.
//!
//! Everything here is pure: no gpui, no clipboard, no file system. The
//! editor crate turns these into menu rows and key presses, and the
//! serializer pads columns to a common width, so a table is auto-formatted
//! every time it is written — the Advanced Tables behaviour of formatting on
//! Tab/Enter/blur, applied at the one point this model always passes
//! through.
//!
//! Rows are numbered as [`Part::Cell`] numbers them: row 0 is the header,
//! row `n` is `rows[n - 1]`. A table may be ragged (a row shorter than the
//! widest); operations that need a rectangle call [`normalize`] first, which
//! pads with empty cells rather than dropping the cells that stick out.

use std::cmp::Ordering;

use crate::doc::{Align, BlockKind, Doc, Part, Text};

/// Which way a column sort runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortDirection {
    Ascending,
    Descending,
}

/// A cell coordinate, numbered as [`Part::Cell`] numbers cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellPos {
    pub row: usize,
    pub column: usize,
}

impl CellPos {
    pub fn new(row: usize, column: usize) -> Self {
        Self { row, column }
    }

    pub fn part(self) -> Part {
        Part::Cell {
            row: self.row,
            column: self.column,
        }
    }
}

/// The widest line of the table: header, body rows, and the alignment row
/// all count, so no cell is ever outside the rectangle.
pub fn width(align: &[Align], header: &[Text], rows: &[Vec<Text>]) -> usize {
    rows.iter()
        .map(Vec::len)
        .chain([header.len(), align.len()])
        .max()
        .unwrap_or(0)
}

/// Pad `align`, `header`, and every row out to [`width`] with left
/// alignment and empty cells. An empty header stays empty: it is how a
/// headerless table is spelled, and inventing header cells for it would
/// give the caret somewhere new to sit.
pub fn normalize(align: &mut Vec<Align>, header: &mut Vec<Text>, rows: &mut [Vec<Text>]) {
    let width = width(align, header, rows);
    align.resize(width, Align::Left);
    if !header.is_empty() {
        header.resize(width, Text::default());
    }
    for row in rows {
        row.resize(width, Text::default());
    }
}

/// Tab / Shift-Tab: the next or previous cell in reading order over the
/// table's rectangle. `None` going forward means `at` is the last cell —
/// the caller adds a row, which is what Tab in the last cell does. `None`
/// going backward means `at` is the first cell and there is nowhere to go.
///
/// A ragged row's missing cells are still stepped over by coordinate; a
/// caller that cannot place a caret in a missing cell should check the
/// answer exists and fall back to stepping over the parts that do.
pub fn next_cell(
    align: &[Align],
    header: &[Text],
    rows: &[Vec<Text>],
    at: CellPos,
    forward: bool,
) -> Option<CellPos> {
    let width = width(align, header, rows);
    if width == 0 {
        return None;
    }
    let lines = rows.len() + 1;
    let index = at.row.checked_mul(width)?.checked_add(at.column)?;
    let index = if forward {
        index.checked_add(1)?
    } else {
        index.checked_sub(1)?
    };
    if index >= lines * width {
        return None;
    }
    Some(CellPos::new(index / width, index % width))
}

/// Enter: the same column one row down, or `None` when `at` is on the last
/// row — the caller adds a row below, which is what Enter there does.
pub fn cell_below(rows: &[Vec<Text>], at: CellPos) -> Option<CellPos> {
    (at.row < rows.len()).then(|| CellPos::new(at.row + 1, at.column))
}

/// The number a cell spells, when it spells one: an optional currency
/// prefix, thousands separators, a trailing `%`, or accounting parentheses
/// for a negative. Anything else — a date, a range, `1-2` — is text, and
/// sorts as text. `inf` and `NaN` are text too.
pub fn parse_number(cell: &str) -> Option<f64> {
    let mut text = cell.trim();
    if text.is_empty() {
        return None;
    }
    let mut negative = false;
    if let Some(inner) = text.strip_prefix('(').and_then(|t| t.strip_suffix(')')) {
        negative = true;
        text = inner.trim();
    }
    if let Some(inner) = text.strip_suffix('%') {
        text = inner.trim();
    }
    for prefix in ["$", "€", "£", "¥"] {
        if let Some(inner) = text.strip_prefix(prefix) {
            text = inner.trim();
            break;
        }
    }
    // Thousands separators only where they separate: `1,234` is a number,
    // `1,2,3` and `,5` are lists that happen to start with a digit.
    let cleaned;
    if text.contains(',') {
        let (sign, digits) = match text.strip_prefix(['-', '+']) {
            Some(rest) => (&text[..1], rest),
            None => ("", text),
        };
        let mut groups = digits.split(',');
        let first = groups.next().unwrap_or_default();
        let grouped = !first.is_empty()
            && first.len() <= 3
            && first.bytes().all(|b| b.is_ascii_digit())
            && groups.all(|group| {
                let (whole, fraction) = match group.split_once('.') {
                    Some((whole, fraction)) => (whole, Some(fraction)),
                    None => (group, None),
                };
                whole.len() == 3
                    && whole.bytes().all(|b| b.is_ascii_digit())
                    && fraction
                        .is_none_or(|f| !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()))
            });
        if !grouped {
            return None;
        }
        cleaned = format!("{sign}{}", digits.replace(',', ""));
        text = &cleaned;
    }
    let value: f64 = text.parse().ok()?;
    value
        .is_finite()
        .then_some(if negative { -value } else { value })
}

/// Numeric-aware, natural cell comparison, ascending: numbers before text,
/// numbers by value, text case-insensitively with digit runs by value
/// (`item2` before `item10`), and the original spelling as the last
/// tiebreak so the order is total. Empty cells compare greatest; [`sort_rows`]
/// keeps them last in both directions rather than reversing this.
pub fn compare_cells(a: &str, b: &str) -> Ordering {
    let (a, b) = (a.trim(), b.trim());
    match (a.is_empty(), b.is_empty()) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        (false, false) => {}
    }
    match (parse_number(a), parse_number(b)) {
        (Some(x), Some(y)) => x
            .partial_cmp(&y)
            .unwrap_or(Ordering::Equal)
            .then_with(|| a.cmp(b)),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => natural_cmp(a, b).then_with(|| a.cmp(b)),
    }
}

/// Case-insensitive comparison where a run of digits is one number.
fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek(), b.peek()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(&x), Some(&y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let run = |chars: &mut std::iter::Peekable<std::str::Chars<'_>>| {
                    let mut run = String::new();
                    while chars.peek().is_some_and(char::is_ascii_digit) {
                        if let Some(c) = chars.next() {
                            run.push(c);
                        }
                    }
                    run
                };
                let (x, y) = (run(&mut a), run(&mut b));
                let (x, y) = (x.trim_start_matches('0'), y.trim_start_matches('0'));
                match x.len().cmp(&y.len()).then_with(|| x.cmp(y)) {
                    Ordering::Equal => {}
                    order => return order,
                }
            }
            (Some(&x), Some(&y)) => {
                let order = x
                    .to_lowercase()
                    .cmp(y.to_lowercase())
                    .then_with(|| x.cmp(&y));
                if order != Ordering::Equal {
                    return order;
                }
                a.next();
                b.next();
            }
        }
    }
}

/// Sort the body rows by `column`, stably, leaving the header where it is.
/// Empty cells sink to the bottom in both directions, the way a spreadsheet
/// keeps blanks out of the way. A row too short to have the column counts
/// as empty there.
pub fn sort_rows(rows: &mut [Vec<Text>], column: usize, direction: SortDirection) {
    fn cell<'a>(row: &'a [Text], column: usize) -> &'a str {
        row.get(column).map_or("", |text| text.text.as_str())
    }
    rows.sort_by(|a, b| {
        let (a, b) = (cell(a, column), cell(b, column));
        match (a.trim().is_empty(), b.trim().is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => {
                let order = compare_cells(a, b);
                match direction {
                    SortDirection::Ascending => order,
                    SortDirection::Descending => order.reverse(),
                }
            }
        }
    });
}

/// Set one column's alignment, growing the alignment row if the table was
/// ragged enough not to have one for this column yet.
pub fn set_alignment(align: &mut Vec<Align>, column: usize, value: Align) {
    if align.len() <= column {
        align.resize(column + 1, Align::Left);
    }
    align[column] = value;
}

/// The table as CSV (RFC 4180 quoting, `\n` line endings): header first,
/// then every body row, padded to the table's width. Marks have no CSV
/// spelling, so a cell exports as its plain text — a wikilink as the words
/// it shows, a pipe as a pipe.
pub fn to_csv(align: &[Align], header: &[Text], rows: &[Vec<Text>]) -> String {
    let width = width(align, header, rows);
    let line = |cells: &[Text]| {
        (0..width)
            .map(|ix| csv_field(cells.get(ix).map_or("", |text| text.text.as_str())))
            .collect::<Vec<_>>()
            .join(",")
    };
    let mut lines = Vec::with_capacity(rows.len() + 1);
    if !header.is_empty() || rows.is_empty() {
        lines.push(line(header));
    }
    lines.extend(rows.iter().map(|row| line(row)));
    lines.join("\n")
}

fn csv_field(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

/// Parse CSV into a header and body rows — the first record is the header.
/// Quoted fields may hold commas, doubled quotes, and newlines; a newline
/// inside a cell collapses to a space, because a table cell is one line.
/// Ragged records pad out to the widest. `None` for empty input, an
/// unterminated quote, or a grid with nothing in it.
pub fn from_csv(source: &str) -> Option<(Vec<Text>, Vec<Vec<Text>>)> {
    let grid = parse_csv(source)?;
    grid_to_table(grid)
}

/// Parse tab- or comma-delimited text (what a spreadsheet copy puts on the
/// clipboard, or a `.csv` file holds) into a raw grid of cell strings.
/// Tabs win when the first line has any, since a spreadsheet cell may hold
/// commas freely. `None` when the text is not a grid of at least two
/// columns — one column of prose is prose — or when it is already a
/// markdown table, which the markdown parser owns.
pub fn parse_delimited(source: &str) -> Option<Vec<Vec<String>>> {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let first = source.lines().next().unwrap_or_default().trim_start();
    if first.starts_with('|') {
        return None;
    }
    let grid = if first.contains('\t') {
        parse_csv_with(source, '\t')?
    } else {
        parse_csv(source)?
    };
    let width = grid.iter().map(Vec::len).max().unwrap_or(0);
    (width >= 2).then_some(grid)
}

/// [`parse_delimited`] as a table block, ready to splice into a document.
pub fn block_from_delimited(source: &str) -> Option<BlockKind> {
    let (header, rows) = grid_to_table(parse_delimited(source)?)?;
    let align = vec![Align::Left; header.len()];
    Some(BlockKind::Table {
        align,
        header,
        rows,
    })
}

fn grid_to_table(mut grid: Vec<Vec<String>>) -> Option<(Vec<Text>, Vec<Vec<Text>>)> {
    grid.retain(|row| row.iter().any(|cell| !cell.trim().is_empty()));
    if grid.is_empty() {
        return None;
    }
    let width = grid.iter().map(Vec::len).max().unwrap_or(0);
    let mut lines = grid.into_iter().map(|mut row| {
        row.resize(width, String::new());
        row.into_iter()
            .map(|cell| Text::plain(one_line(&cell)))
            .collect::<Vec<_>>()
    });
    let header = lines.next()?;
    Some((header, lines.collect()))
}

/// A table cell is one line; a break inside an imported cell is a space.
fn one_line(cell: &str) -> String {
    cell.split(['\n', '\r'])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn parse_csv(source: &str) -> Option<Vec<Vec<String>>> {
    parse_csv_with(source, ',')
}

/// The RFC 4180 state machine, with `delimiter` free so a spreadsheet's
/// tab-separated copy — which quotes fields holding tabs and newlines the
/// same way — parses through the same code.
fn parse_csv_with(source: &str, delimiter: char) -> Option<Vec<Vec<String>>> {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let mut grid: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut chars = source.chars().peekable();
    let mut quoted = false;
    let mut field_started = false;
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                _ => field.push(c),
            }
            continue;
        }
        match c {
            '"' if !field_started => {
                quoted = true;
                field_started = true;
            }
            c if c == delimiter => {
                row.push(std::mem::take(&mut field));
                field_started = false;
            }
            '\n' => {
                row.push(std::mem::take(&mut field));
                field_started = false;
                grid.push(std::mem::take(&mut row));
            }
            '\r' => {}
            _ => {
                field.push(c);
                field_started = true;
            }
        }
    }
    if quoted {
        return None;
    }
    if field_started || !field.is_empty() || !row.is_empty() {
        row.push(field);
        grid.push(row);
    }
    (!grid.is_empty()).then_some(grid)
}

/// Whether any cell holds a formula [`evaluate_formulas`] understands.
pub fn has_formula(header: &[Text], rows: &[Vec<Text>]) -> bool {
    header
        .iter()
        .chain(rows.iter().flatten())
        .any(|cell| parse_formula(cell.text.trim()).is_some())
}

/// Formulas-lite, evaluated in place: a cell spelling `=SUM(ABOVE)`,
/// `=MEAN(B2:B5)`, `=COUNT(LEFT)`, or `=A1+B2` is replaced by its value.
/// Aggregates are `SUM`, `MEAN`/`AVG`, `COUNT`, `MIN`, and `MAX` over the
/// numeric cells of a direction (`ABOVE`/`BELOW` in the column, body rows
/// only; `LEFT`/`RIGHT` in the row) or of a range in spreadsheet spelling,
/// where `A1` is the header's first cell. A binary `+ - * /` between two
/// cell references or numbers also evaluates. Anything else starting with
/// `=` is left exactly as typed, as is a formula with nothing numeric to
/// aggregate (except `SUM`/`COUNT`, which are honestly zero) or a division
/// by zero. Formulas evaluate in reading order, so one may build on an
/// earlier one's result. Returns how many cells changed.
///
/// The formula itself is not kept — markdown has nowhere to put it that
/// other renderers would not show — so this is a command the reader runs,
/// and undo is how they get the formula back.
pub fn evaluate_formulas(header: &mut [Text], rows: &mut [Vec<Text>]) -> usize {
    // The working grid, header first, updated as formulas land so a later
    // formula reads an earlier one's value.
    let mut grid: Vec<Vec<String>> = std::iter::once(&*header)
        .chain(rows.iter().map(Vec::as_slice))
        .map(|cells| cells.iter().map(|cell| cell.text.clone()).collect())
        .collect();
    let mut changed = 0;
    for row in 0..grid.len() {
        for column in 0..grid[row].len() {
            let Some(formula) = parse_formula(grid[row][column].trim()) else {
                continue;
            };
            let Some(value) = formula.value(&grid, CellPos::new(row, column)) else {
                continue;
            };
            let text = format_number(value);
            grid[row][column] = text.clone();
            if row == 0 {
                header[column] = Text::plain(text);
            } else {
                rows[row - 1][column] = Text::plain(text);
            }
            changed += 1;
        }
    }
    changed
}

enum Formula {
    Aggregate {
        kind: Aggregate,
        over: Over,
    },
    Binary {
        left: Operand,
        op: char,
        right: Operand,
    },
}

#[derive(Clone, Copy)]
enum Aggregate {
    Sum,
    Mean,
    Count,
    Min,
    Max,
}

enum Over {
    Above,
    Below,
    Left,
    Right,
    Range(CellPos, CellPos),
}

enum Operand {
    Number(f64),
    Cell(CellPos),
}

impl Formula {
    fn value(&self, grid: &[Vec<String>], at: CellPos) -> Option<f64> {
        match self {
            Formula::Binary { left, op, right } => {
                let (left, right) = (left.value(grid)?, right.value(grid)?);
                match op {
                    '+' => Some(left + right),
                    '-' => Some(left - right),
                    '*' => Some(left * right),
                    '/' if right != 0.0 => Some(left / right),
                    _ => None,
                }
            }
            Formula::Aggregate { kind, over } => {
                let values: Vec<f64> = over
                    .cells(grid, at)
                    .into_iter()
                    .filter_map(|pos| {
                        grid.get(pos.row)
                            .and_then(|row| row.get(pos.column))
                            .and_then(|cell| parse_number(cell))
                    })
                    .collect();
                match kind {
                    Aggregate::Sum => Some(values.iter().sum()),
                    Aggregate::Count => Some(values.len() as f64),
                    Aggregate::Mean if !values.is_empty() => {
                        Some(values.iter().sum::<f64>() / values.len() as f64)
                    }
                    Aggregate::Min => values.into_iter().reduce(f64::min),
                    Aggregate::Max => values.into_iter().reduce(f64::max),
                    Aggregate::Mean => None,
                }
            }
        }
    }
}

impl Over {
    fn cells(&self, grid: &[Vec<String>], at: CellPos) -> Vec<CellPos> {
        match self {
            // Body rows only: the header is labels, and a header that
            // happens to spell a number is still a label.
            Over::Above => (1..at.row)
                .map(|row| CellPos::new(row, at.column))
                .collect(),
            Over::Below => ((at.row + 1)..grid.len())
                .map(|row| CellPos::new(row, at.column))
                .collect(),
            Over::Left => (0..at.column)
                .map(|column| CellPos::new(at.row, column))
                .collect(),
            Over::Right => {
                let width = grid.get(at.row).map_or(0, Vec::len);
                ((at.column + 1)..width)
                    .map(|column| CellPos::new(at.row, column))
                    .collect()
            }
            Over::Range(from, to) => {
                let (rows, columns) = (
                    from.row.min(to.row)..=from.row.max(to.row),
                    from.column.min(to.column)..=from.column.max(to.column),
                );
                rows.flat_map(|row| columns.clone().map(move |column| CellPos::new(row, column)))
                    .filter(|pos| *pos != at)
                    .collect()
            }
        }
    }
}

impl Operand {
    fn value(&self, grid: &[Vec<String>]) -> Option<f64> {
        match self {
            Operand::Number(value) => Some(*value),
            Operand::Cell(pos) => grid
                .get(pos.row)
                .and_then(|row| row.get(pos.column))
                .and_then(|cell| parse_number(cell)),
        }
    }
}

fn parse_formula(cell: &str) -> Option<Formula> {
    let body = cell.strip_prefix('=')?.trim();
    if let Some(open) = body.find('(') {
        let kind = match body[..open].trim().to_ascii_uppercase().as_str() {
            "SUM" => Aggregate::Sum,
            "MEAN" | "AVG" | "AVERAGE" => Aggregate::Mean,
            "COUNT" => Aggregate::Count,
            "MIN" => Aggregate::Min,
            "MAX" => Aggregate::Max,
            _ => return None,
        };
        let argument = body[open + 1..].strip_suffix(')')?.trim();
        let over = match argument.to_ascii_uppercase().as_str() {
            "ABOVE" => Over::Above,
            "BELOW" => Over::Below,
            "LEFT" => Over::Left,
            "RIGHT" => Over::Right,
            _ => {
                let (from, to) = match argument.split_once(':') {
                    Some((from, to)) => (parse_ref(from)?, parse_ref(to)?),
                    None => {
                        let at = parse_ref(argument)?;
                        (at, at)
                    }
                };
                Over::Range(from, to)
            }
        };
        return Some(Formula::Aggregate { kind, over });
    }
    // A binary operation: the operator is the first `+ - * /` that is not a
    // leading sign and not inside a reference (references hold neither).
    let bytes = body.as_bytes();
    for (ix, &byte) in bytes.iter().enumerate().skip(1) {
        if matches!(byte, b'+' | b'-' | b'*' | b'/') {
            let left = parse_operand(body[..ix].trim())?;
            let right = parse_operand(body[ix + 1..].trim())?;
            return Some(Formula::Binary {
                left,
                op: byte as char,
                right,
            });
        }
    }
    None
}

fn parse_operand(text: &str) -> Option<Operand> {
    if let Some(pos) = parse_ref(text) {
        return Some(Operand::Cell(pos));
    }
    parse_number(text).map(Operand::Number)
}

/// Spreadsheet spelling: `A1` is the header's first cell, `B3` the second
/// column of the second body row. Columns past `Z` are `AA`, as usual.
fn parse_ref(text: &str) -> Option<CellPos> {
    let text = text.trim();
    let split = text.find(|c: char| c.is_ascii_digit())?;
    let (letters, digits) = text.split_at(split);
    if letters.is_empty() || !letters.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let row: usize = digits.parse().ok()?;
    if row == 0 {
        return None;
    }
    let mut column = 0usize;
    for byte in letters.bytes() {
        column = column
            .checked_mul(26)?
            .checked_add((byte.to_ascii_uppercase() - b'A' + 1) as usize)?;
    }
    Some(CellPos::new(row - 1, column - 1))
}

/// A computed value as a cell spells it: whole numbers without a decimal
/// point, fractions without float noise or trailing zeros.
fn format_number(value: f64) -> String {
    if value == value.trunc() && value.abs() < 1e15 {
        return format!("{}", value as i64);
    }
    let text = format!("{value:.10}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

impl Doc {
    fn table_mut(
        &mut self,
        ix: usize,
    ) -> Option<(&mut Vec<Align>, &mut Vec<Text>, &mut Vec<Vec<Text>>)> {
        match self.blocks.get_mut(ix).map(|block| &mut block.kind) {
            Some(BlockKind::Table {
                align,
                header,
                rows,
            }) => Some((align, header, rows)),
            _ => None,
        }
    }

    /// Sort table `ix`'s body rows by `column`. `false` when `ix` is not a
    /// table or the column is not in it.
    pub fn sort_table(&mut self, ix: usize, column: usize, direction: SortDirection) -> bool {
        let Some((align, header, rows)) = self.table_mut(ix) else {
            return false;
        };
        if column >= width(align, header, rows) {
            return false;
        }
        sort_rows(rows, column, direction);
        true
    }

    /// Set table `ix`'s `column` alignment. `false` when `ix` is not a
    /// table or the column is not in it.
    pub fn set_table_alignment(&mut self, ix: usize, column: usize, value: Align) -> bool {
        let Some((align, header, rows)) = self.table_mut(ix) else {
            return false;
        };
        if column >= width(align, header, rows) {
            return false;
        }
        set_alignment(align, column, value);
        true
    }

    /// Copy body row `row` of table `ix` in below itself; the header
    /// duplicates as the first body row. `false` when there is no such row.
    pub fn duplicate_row(&mut self, ix: usize, row: usize) -> bool {
        let Some((_, header, rows)) = self.table_mut(ix) else {
            return false;
        };
        let copy = if row == 0 {
            if header.is_empty() {
                return false;
            }
            header.clone()
        } else {
            match rows.get(row - 1) {
                Some(cells) => cells.clone(),
                None => return false,
            }
        };
        rows.insert(row.min(rows.len()), copy);
        true
    }

    /// Copy `column` of table `ix` in to its right, alignment included.
    /// `false` when there is no such column.
    pub fn duplicate_column(&mut self, ix: usize, column: usize) -> bool {
        let Some((align, header, rows)) = self.table_mut(ix) else {
            return false;
        };
        if column >= width(align, header, rows) {
            return false;
        }
        normalize(align, header, rows);
        if !header.is_empty() {
            let cell = header[column].clone();
            header.insert(column + 1, cell);
        }
        for row in rows.iter_mut() {
            let cell = row[column].clone();
            row.insert(column + 1, cell);
        }
        let alignment = align[column];
        align.insert(column + 1, alignment);
        true
    }

    /// Evaluate every formula cell in table `ix`, header included.
    /// Returns how many cells changed; 0 when `ix` is not a table.
    pub fn evaluate_table_formulas(&mut self, ix: usize) -> usize {
        let Some((_, header, rows)) = self.table_mut(ix) else {
            return 0;
        };
        evaluate_formulas(header, rows)
    }

    /// Table `ix` as CSV, or `None` when `ix` is not a table.
    pub fn table_csv(&self, ix: usize) -> Option<String> {
        match self.blocks.get(ix).map(|block| &block.kind) {
            Some(BlockKind::Table {
                align,
                header,
                rows,
            }) => Some(to_csv(align, header, rows)),
            _ => None,
        }
    }

    /// Replace table `ix`'s contents with an imported grid: first line the
    /// header, alignment reset to left. `false` when `ix` is not a table
    /// or the grid is empty.
    pub fn set_table_grid(&mut self, ix: usize, grid: Vec<Vec<String>>) -> bool {
        let Some((header, rows)) = grid_to_table(grid) else {
            return false;
        };
        let Some((align, old_header, old_rows)) = self.table_mut(ix) else {
            return false;
        };
        *align = vec![Align::Left; header.len()];
        *old_header = header;
        *old_rows = rows;
        true
    }

    /// Write a pasted grid into table `ix` starting at (`row`, `column`),
    /// growing rows and columns as far as the grid reaches — what pasting
    /// spreadsheet cells into a table does. Existing cells outside the
    /// grid keep their text and marks; cells inside are replaced plain.
    /// `false` when `ix` is not a table or the grid is empty.
    pub fn paste_table_cells(
        &mut self,
        ix: usize,
        row: usize,
        column: usize,
        grid: &[Vec<String>],
    ) -> bool {
        if grid.is_empty() || grid.iter().all(Vec::is_empty) {
            return false;
        }
        let Some((align, header, rows)) = self.table_mut(ix) else {
            return false;
        };
        normalize(align, header, rows);
        let grid_width = grid.iter().map(Vec::len).max().unwrap_or(0);
        let needed_width = column + grid_width;
        if header.is_empty() && row == 0 {
            // A headerless table pasted into at the top grows a header:
            // the grid's first line has to land somewhere.
            *header = vec![Text::default(); needed_width];
        }
        align.resize(align.len().max(needed_width), Align::Left);
        if !header.is_empty() {
            header.resize(header.len().max(needed_width), Text::default());
        }
        let needed_rows = (row + grid.len()).saturating_sub(1);
        while rows.len() < needed_rows {
            rows.push(Vec::new());
        }
        for cells in rows.iter_mut() {
            cells.resize(cells.len().max(needed_width), Text::default());
        }
        for (dy, line) in grid.iter().enumerate() {
            for (dx, cell) in line.iter().enumerate() {
                let at = CellPos::new(row + dy, column + dx);
                let target = if at.row == 0 {
                    header.get_mut(at.column)
                } else {
                    rows.get_mut(at.row - 1)
                        .and_then(|cells| cells.get_mut(at.column))
                };
                if let Some(target) = target {
                    *target = Text::plain(one_line(cell));
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(cells: &[&str]) -> Vec<Text> {
        cells.iter().map(|cell| Text::plain(*cell)).collect()
    }

    fn grid(rows: &[&[&str]]) -> Vec<Vec<Text>> {
        rows.iter().map(|row| texts(row)).collect()
    }

    fn plain(rows: &[Vec<Text>]) -> Vec<Vec<&str>> {
        rows.iter()
            .map(|row| row.iter().map(|cell| cell.text.as_str()).collect())
            .collect()
    }

    #[test]
    fn navigation_walks_the_rectangle_and_stops_at_its_ends() {
        let header = texts(&["a", "b"]);
        let rows = grid(&[&["1", "2"], &["3", "4"]]);
        let align = vec![Align::Left; 2];
        let at = |row, column| CellPos::new(row, column);
        assert_eq!(
            next_cell(&align, &header, &rows, at(0, 0), true),
            Some(at(0, 1))
        );
        assert_eq!(
            next_cell(&align, &header, &rows, at(0, 1), true),
            Some(at(1, 0))
        );
        // Tab in the last cell: no next cell, the caller adds a row.
        assert_eq!(next_cell(&align, &header, &rows, at(2, 1), true), None);
        assert_eq!(
            next_cell(&align, &header, &rows, at(1, 0), false),
            Some(at(0, 1))
        );
        assert_eq!(next_cell(&align, &header, &rows, at(0, 0), false), None);
        assert_eq!(cell_below(&rows, at(0, 1)), Some(at(1, 1)));
        assert_eq!(cell_below(&rows, at(2, 1)), None);
    }

    #[test]
    fn sort_is_numeric_aware_stable_and_keeps_blanks_last() {
        let mut rows = grid(&[
            &["item10", "10"],
            &["item2", "2"],
            &["", ""],
            &["Item2", "$1,234.50"],
            &["apple", "-3"],
            &["banana", "50%"],
        ]);
        sort_rows(&mut rows, 1, SortDirection::Ascending);
        assert_eq!(
            plain(&rows).iter().map(|row| row[1]).collect::<Vec<_>>(),
            ["-3", "2", "10", "50%", "$1,234.50", ""]
        );
        sort_rows(&mut rows, 1, SortDirection::Descending);
        assert_eq!(rows[0][1].text, "$1,234.50");
        assert_eq!(rows[5][1].text, "");

        sort_rows(&mut rows, 0, SortDirection::Ascending);
        assert_eq!(
            plain(&rows).iter().map(|row| row[0]).collect::<Vec<_>>(),
            ["apple", "banana", "item2", "Item2", "item10", ""]
        );
    }

    #[test]
    fn numbers_are_only_what_spells_a_number() {
        assert_eq!(parse_number(" 42 "), Some(42.0));
        assert_eq!(parse_number("-1.5e3"), Some(-1500.0));
        assert_eq!(parse_number("$1,234.50"), Some(1234.5));
        assert_eq!(parse_number("(2,000)"), Some(-2000.0));
        assert_eq!(parse_number("50%"), Some(50.0));
        for text in ["", "2026-12-21", "1,2,3", "inf", "NaN", "1-2", "a1"] {
            assert_eq!(parse_number(text), None, "{text}");
        }
    }

    #[test]
    fn csv_round_trips_quoting_and_pipes() {
        let header = texts(&["Name", "Note"]);
        let rows = grid(&[&["a, b", "say \"hi\""], &["x|y", "one\ntwo"]]);
        let csv = to_csv(&[Align::Left; 2], &header, &rows);
        assert_eq!(
            csv,
            "Name,Note\n\"a, b\",\"say \"\"hi\"\"\"\nx|y,\"one\ntwo\""
        );
        let (back_header, back_rows) = from_csv(&csv).expect("csv parses");
        assert_eq!(plain(&[back_header]), [["Name", "Note"]]);
        // The embedded newline collapses: a cell is one line.
        assert_eq!(
            plain(&back_rows),
            [["a, b", "say \"hi\""], ["x|y", "one two"]]
        );
        assert_eq!(from_csv(""), None);
        assert_eq!(from_csv("\"unterminated"), None);
        // Ragged records pad to the widest.
        let (_, rows) = from_csv("a,b,c\n1\n").expect("ragged csv");
        assert_eq!(plain(&rows), [["1", "", ""]]);
    }

    #[test]
    fn delimited_sniffs_tabs_and_refuses_prose_and_markdown() {
        let grid = parse_delimited("a\tb\n1\t2").expect("tsv");
        assert_eq!(grid, [["a", "b"], ["1", "2"]]);
        assert!(parse_delimited("just a sentence\nanother one").is_none());
        assert!(parse_delimited("| a | b |\n| --- | --- |").is_none());
        // Commas inside spreadsheet cells do not split a tab grid.
        let grid = parse_delimited("a,b\tc\n1\t2").expect("tsv with commas");
        assert_eq!(grid[0], ["a,b", "c"]);
    }

    #[test]
    fn formulas_aggregate_and_leave_the_rest_alone() {
        let mut header = texts(&["Item", "Qty"]);
        let mut rows = grid(&[
            &["a", "2"],
            &["b", "3.5"],
            &["total", "=SUM(ABOVE)"],
            &["mean", "=mean(b2:b3)"],
            &["double", "=B4*2"],
            &["note", "=not a formula"],
            &["empty", "=MEAN(BELOW)"],
        ]);
        assert!(has_formula(&header, &rows));
        assert_eq!(evaluate_formulas(&mut header, &mut rows), 3);
        assert_eq!(rows[2][1].text, "5.5");
        assert_eq!(rows[3][1].text, "2.75");
        assert_eq!(rows[4][1].text, "11");
        assert_eq!(rows[5][1].text, "=not a formula");
        assert_eq!(rows[6][1].text, "=MEAN(BELOW)");
    }

    #[test]
    fn normalize_pads_ragged_tables_without_inventing_a_header() {
        let mut align = vec![Align::Right];
        let mut header = texts(&["a"]);
        let mut rows = grid(&[&["1", "2", "3"], &["4"]]);
        normalize(&mut align, &mut header, &mut rows);
        assert_eq!(align, [Align::Right, Align::Left, Align::Left]);
        assert_eq!(plain(&[header]), [["a", "", ""]]);
        assert_eq!(plain(&rows), [["1", "2", "3"], ["4", "", ""]]);

        let mut align = Vec::new();
        let mut header = Vec::new();
        let mut rows = grid(&[&["1", "2"]]);
        normalize(&mut align, &mut header, &mut rows);
        assert!(header.is_empty());
        assert_eq!(align.len(), 2);
    }
}
