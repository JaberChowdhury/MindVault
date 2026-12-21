//! Advanced Tables parity: auto-format on serialize, sort, alignment,
//! duplicate, CSV/TSV import, paste-into-table, and formulas-lite — and
//! the round-trip safety all of it has to keep.

use markdown::{Align, Block, BlockKind, Doc, SortDirection, Text, parse, serialize, tables};

#[test]
fn serialize_pads_columns_to_their_widest_cell() {
    let doc = parse("| Name | Age |\n| --- | ---: |\n| Bo | 7 |\n| Alexander | 42 |");
    assert_eq!(
        serialize(&doc),
        "| Name      | Age |\n| --------- | --: |\n| Bo        |   7 |\n| Alexander |  42 |"
    );
    // The padded form parses back to the same document: formatting is a
    // fixed point, not a drift.
    assert_eq!(parse(&serialize(&doc)), doc);
}

#[test]
fn escaped_pipes_survive_formatting() {
    let doc = parse("| a \\| b | c |\n| --- | --- |\n| d | e |");
    let BlockKind::Table { header, .. } = &doc.blocks[0].kind else {
        panic!("a table")
    };
    assert_eq!(header[0].text, "a | b");
    assert_eq!(
        serialize(&doc),
        "| a \\| b | c   |\n| ------ | --- |\n| d      | e   |"
    );
    assert_eq!(parse(&serialize(&doc)), doc);
}

#[test]
fn wikilink_alias_pipes_survive_formatting() {
    let doc = parse("| a | b |\n| --- | --- |\n| [[Roadmap\\|plan]] | [[Notes]] |");
    let written = serialize(&doc);
    assert!(written.contains("[[Roadmap\\|plan]]"), "{written}");
    assert_eq!(parse(&written), doc);
}

#[test]
fn center_alignment_pads_both_sides() {
    let doc = parse("| H |\n| :-: |\n| abcde |\n| x |");
    assert_eq!(
        serialize(&doc),
        "|   H   |\n| :---: |\n| abcde |\n|   x   |"
    );
    assert_eq!(parse(&serialize(&doc)), doc);
}

#[test]
fn a_row_wider_than_the_header_keeps_its_cells() {
    let doc = Doc {
        blocks: vec![
            Block::new(BlockKind::Table {
                align: vec![Align::Left],
                header: vec![Text::plain("A")],
                rows: vec![vec![Text::plain("1"), Text::plain("2"), Text::plain("3")]],
            })
            .into(),
        ],
    };
    let written = serialize(&doc);
    assert!(written.contains("| 1   | 2   | 3   |"), "{written}");
    let back = parse(&written);
    let BlockKind::Table { rows, .. } = &back.blocks[0].kind else {
        panic!("a table")
    };
    assert_eq!(rows[0].len(), 3);
    assert_eq!(rows[0][2].text, "3");
}

#[test]
fn sort_and_alignment_through_the_doc() {
    let mut doc = parse("| Item | Qty |\n| --- | --- |\n| banana | 10 |\n| apple | 2 |");
    assert!(doc.sort_table(0, 1, SortDirection::Ascending));
    assert_eq!(
        serialize(&doc),
        "| Item   | Qty |\n| ------ | --- |\n| apple  | 2   |\n| banana | 10  |"
    );
    assert!(doc.sort_table(0, 0, SortDirection::Descending));
    assert!(serialize(&doc).contains("| banana | 10  |"));
    assert!(!doc.sort_table(0, 2, SortDirection::Ascending));

    assert!(doc.set_table_alignment(0, 1, Align::Right));
    let BlockKind::Table { align, .. } = &doc.blocks[0].kind else {
        panic!("a table")
    };
    assert_eq!(align, &[Align::Left, Align::Right]);
    assert!(!doc.set_table_alignment(0, 9, Align::Center));
    assert_eq!(parse(&serialize(&doc)), doc);
}

#[test]
fn duplicate_row_and_column_carry_alignment_and_marks() {
    let mut doc = parse("| A | B |\n| --- | ---: |\n| **one** | two |\n| three | four |");
    assert!(doc.duplicate_row(0, 1));
    assert!(doc.duplicate_column(0, 1));
    let BlockKind::Table {
        align,
        header,
        rows,
    } = &doc.blocks[0].kind
    else {
        panic!("a table")
    };
    assert_eq!(align, &[Align::Left, Align::Right, Align::Right]);
    assert_eq!(header.len(), 3);
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[1][0].text, "one");
    assert!(!rows[1][0].marks.is_empty());
    assert_eq!(rows[0][2].text, "two");
    assert!(!doc.duplicate_row(0, 9));
    assert!(!doc.duplicate_column(0, 9));
    assert_eq!(parse(&serialize(&doc)), doc);
}

#[test]
fn csv_export_and_import_round_trip() {
    let doc = parse("| Name | Note |\n| --- | --- |\n| a | x \\| y |");
    let csv = doc.table_csv(0).expect("a table exports");
    assert_eq!(csv, "Name,Note\na,x | y");

    let mut doc = parse("before");
    assert!(!doc.set_table_grid(0, vec![vec!["a".into()]]));
    let mut doc = parse("| A |\n| --- |\n| 1 |");
    let grid = tables::parse_delimited("Name,Qty\n\"a, b\",2\nc,3").expect("csv grid");
    assert!(doc.set_table_grid(0, grid));
    assert_eq!(
        serialize(&doc),
        "| Name | Qty |\n| ---- | --- |\n| a, b | 2   |\n| c    | 3   |"
    );
}

#[test]
fn a_spreadsheet_grid_becomes_a_table_block() {
    let kind = tables::block_from_delimited("Name\tQty\napple\t2").expect("tsv block");
    let BlockKind::Table { header, rows, .. } = kind else {
        panic!("a table")
    };
    assert_eq!(header[0].text, "Name");
    assert_eq!(rows[0][1].text, "2");
    assert!(tables::block_from_delimited("one\ntwo").is_none());
}

#[test]
fn pasting_cells_grows_the_table_and_keeps_the_rest() {
    let mut doc = parse("| A | B |\n| --- | --- |\n| **keep** | 1 |");
    let grid = vec![
        vec!["x".to_string(), "y".to_string(), "z".to_string()],
        vec!["1".to_string(), "2".to_string(), "3".to_string()],
    ];
    assert!(doc.paste_table_cells(0, 1, 1, &grid));
    let BlockKind::Table { header, rows, .. } = &doc.blocks[0].kind else {
        panic!("a table")
    };
    assert_eq!(header.len(), 4);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0][0].text, "keep");
    assert!(!rows[0][0].marks.is_empty());
    assert_eq!(rows[0][3].text, "z");
    assert_eq!(rows[1][3].text, "3");
    assert_eq!(parse(&serialize(&doc)), doc);
}

#[test]
fn formulas_evaluate_through_the_doc() {
    let mut doc =
        parse("| Item | Qty |\n| --- | --- |\n| a | 2 |\n| b | 3 |\n| total | =SUM(ABOVE) |");
    assert_eq!(doc.evaluate_table_formulas(0), 1);
    assert!(serialize(&doc).contains("| total | 5   |"));
    // Nothing left to evaluate the second time.
    assert_eq!(doc.evaluate_table_formulas(0), 0);
    assert_eq!(parse(&serialize(&doc)), doc);
}
