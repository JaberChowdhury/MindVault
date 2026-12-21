//! Wave 8: strict line breaks honoured by parse/serialize, and the
//! public faces of auto-pairing and smart lists.

use markdown::edit::{PairAction, indent_lines, pair_action, pair_backspace, smart_enter};
use markdown::{Marks, ParseOptions, parse, parse_with_options, serialize, serialize_with_options};

const STRICT: ParseOptions = ParseOptions {
    strict_line_breaks: true,
};

fn first_text(source: &str, options: ParseOptions) -> String {
    parse_with_options(source, &Marks::default(), options).blocks[0]
        .text_at(markdown::Part::Body)
        .unwrap()
        .text
        .clone()
}

#[test]
fn strict_line_breaks_read_a_single_newline_as_a_space() {
    assert_eq!(first_text("one\ntwo", ParseOptions::default()), "one\ntwo");
    assert_eq!(first_text("one\ntwo", STRICT), "one two");
    // A blank line is a new paragraph either way.
    assert_eq!(
        parse_with_options("one\n\ntwo", &Marks::default(), STRICT)
            .blocks
            .len(),
        2
    );
}

#[test]
fn strict_line_breaks_keep_hard_breaks() {
    assert_eq!(first_text("one  \ntwo", STRICT), "one\ntwo");
    assert_eq!(first_text("one\\\ntwo", STRICT), "one\ntwo");
}

#[test]
fn strict_serialize_spells_a_break_hard_and_round_trips() {
    let doc = parse_with_options("one\\\ntwo\n\n- a\\\n  b", &Marks::default(), STRICT);
    let written = serialize_with_options(&doc, &Marks::default(), STRICT);
    assert!(written.contains("one\\\ntwo"), "{written:?}");
    let reread = parse_with_options(&written, &Marks::default(), STRICT);
    assert_eq!(reread, doc);
    // The same document written loose keeps the bare newline, and
    // the loose reading of it is the same blocks.
    let loose = serialize(&doc);
    assert!(loose.contains("one\ntwo"), "{loose:?}");
    assert_eq!(parse(&loose), doc);
}

#[test]
fn strict_normalize_is_a_fixed_point() {
    let mut doc = parse_with_options("one\\\ntwo", &Marks::default(), STRICT);
    doc.normalize_with_options(&Marks::default(), STRICT);
    assert_eq!(first_text("one\\\ntwo", STRICT), "one\ntwo");
    assert_eq!(
        serialize_with_options(&doc, &Marks::default(), STRICT),
        "one\\\ntwo"
    );
}

#[test]
fn strict_break_inside_a_mark_round_trips() {
    let doc = parse_with_options("**one\\\ntwo**", &Marks::default(), STRICT);
    let written = serialize_with_options(&doc, &Marks::default(), STRICT);
    assert_eq!(parse_with_options(&written, &Marks::default(), STRICT), doc);
}

#[test]
fn pairing_public_face() {
    assert_eq!(pair_action("", 0..0, '[', true), PairAction::Pair("]"));
    assert_eq!(pair_action("[]", 1..1, '[', true), PairAction::Pair("]"));
    assert_eq!(pair_action("word", 0..4, '*', true), PairAction::Wrap("*"));
    assert_eq!(pair_backspace("****", 2, true), Some(0..4));
}

#[test]
fn smart_lists_public_face() {
    let edit = smart_enter("1. a\n2. b", 4, "  ").unwrap();
    let mut text = "1. a\n2. b".to_string();
    text.replace_range(edit.range, &edit.text);
    assert_eq!(text, "1. a\n2. \n3. b");
    let edit = indent_lines("- a\n- b", 0..7, "\t", false).unwrap();
    assert_eq!(edit.text, "\t- a\n\t- b");
}
