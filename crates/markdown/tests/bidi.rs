//! RTL and complex-script caret behaviour: paragraph direction,
//! visual arrow steps, numbers inside RTL runs, and the grapheme
//! steps Bengali and Devanagari conjuncts are taken in.

use markdown::{
    Cursor, Direction, Part,
    bidi::{line_direction, paragraph_direction, visual_order, visual_step},
    parse,
};

fn visual(line: &str) -> String {
    visual_order(line)
        .into_iter()
        .map(|range| &line[range])
        .collect()
}

#[test]
fn paragraph_direction_is_the_first_strong_character() {
    assert_eq!(paragraph_direction("hello مرحبا"), Direction::Ltr);
    assert_eq!(paragraph_direction("مرحبا hello"), Direction::Rtl);
    assert_eq!(paragraph_direction("שלום"), Direction::Rtl);
    // Numbers and punctuation before the first letter do not vote.
    assert_eq!(paragraph_direction("123 مرحبا"), Direction::Rtl);
    assert_eq!(paragraph_direction("… (123) hello"), Direction::Ltr);
    assert_eq!(paragraph_direction("١٢٣ مرحبا"), Direction::Rtl);
    // Bengali and Devanagari read left to right.
    assert_eq!(paragraph_direction("বাংলা ভাষা"), Direction::Ltr);
    assert_eq!(paragraph_direction("हिन्दी भाषा"), Direction::Ltr);
    assert_eq!(paragraph_direction(""), Direction::Ltr);
    assert_eq!(paragraph_direction("123 …"), Direction::Ltr);
    // The marks say it outright.
    assert_eq!(paragraph_direction("\u{200f}hello"), Direction::Rtl);
    assert_eq!(paragraph_direction("\u{200e}مرحبا"), Direction::Ltr);
}

#[test]
fn each_line_of_a_part_reads_its_own_way() {
    let text = "hello\nمرحبا\nবাংলা";
    assert_eq!(line_direction(text, 0), Direction::Ltr);
    assert_eq!(line_direction(text, 6), Direction::Rtl);
    assert_eq!(line_direction(text, text.len()), Direction::Ltr);
}

#[test]
fn visual_order_reverses_rtl_runs_and_keeps_numbers() {
    assert_eq!(visual("abc אבג def"), "abc גבא def");
    assert_eq!(visual("אבג abc דהו"), "והד abc גבא");
    // European digits inside Arabic: the run is carried right to
    // left, the number itself still reads left to right.
    assert_eq!(visual("السعر 123 ريال"), "لاير 123 رعسلا");
    // Arabic-Indic digits behave the same.
    assert_eq!(visual("العدد ١٢٣"), "١٢٣ ددعلا");
    // A number opening an RTL paragraph sits at its right end.
    assert_eq!(visual("123 مرحبا"), "ابحرم 123");
    assert_eq!(visual("বাংলা"), "বাংলা");
}

#[test]
fn arrows_step_visually_through_an_rtl_line() {
    // אבג: three two-byte letters, logical offsets 0, 2, 4, 6.
    let line = "אבג";
    assert_eq!(
        visual_step(line, 0, true),
        None,
        "already at the right edge"
    );
    assert_eq!(visual_step(line, 0, false), Some(2));
    assert_eq!(visual_step(line, 2, false), Some(4));
    assert_eq!(visual_step(line, 4, false), Some(6));
    assert_eq!(visual_step(line, 6, false), None, "the visual left edge");
    assert_eq!(visual_step(line, 6, true), Some(4));
    assert_eq!(visual_step(line, 2, true), Some(0));
}

#[test]
fn arrows_cross_a_mixed_line_in_visual_order() {
    // "abc אבג def": the Hebrew run paints גבא between the spaces.
    let line = "abc אבג def";
    // Right from the space before the run walks it right to left
    // in logical terms, then leaves at its far side.
    assert_eq!(visual_step(line, 3, true), Some(8), "before ג");
    assert_eq!(visual_step(line, 8, true), Some(6), "before ב");
    assert_eq!(visual_step(line, 6, true), Some(4), "before א");
    assert_eq!(visual_step(line, 4, true), Some(11), "before d");
    // And left retraces it.
    assert_eq!(visual_step(line, 11, false), Some(10), "after ג");
    assert_eq!(visual_step(line, 10, false), Some(6));
    assert_eq!(visual_step(line, 6, false), Some(8));
    // The slot between the first space and ג belongs to no single
    // boundary (the dual caret), so it is stepped over.
    assert_eq!(visual_step(line, 8, false), Some(3));
    // The Latin ends are ordinary.
    assert_eq!(visual_step(line, 0, false), None);
    assert_eq!(visual_step(line, 14, true), None);
    assert_eq!(visual_step(line, 14, false), Some(13));
}

#[test]
fn a_visual_step_stays_in_its_line() {
    let text = "אבג\nabc";
    assert_eq!(visual_step(text, 6, false), None);
    assert_eq!(visual_step(text, 7, false), None);
    assert_eq!(visual_step(text, 7, true), Some(8));
}

fn body(offset: usize) -> Cursor {
    Cursor::new(0, Part::Body, offset)
}

#[test]
fn the_caret_steps_over_a_bengali_conjunct_whole() {
    // ক্ষত্রিয়: ক্ষ is ক + virama + ষ, nine bytes and one cluster.
    let doc = parse("ক্ষত্রিয় বাংলা");
    assert_eq!(body(0).right(&doc), body("ক্ষ".len()));
    assert_eq!(body("ক্ষ".len()).left(&doc), body(0));
    // Backspace's step, from the end of the word, takes য় whole
    // rather than its nukta.
    let end = "ক্ষত্রিয়".len();
    assert_eq!(body(end).left(&doc), body(end - "য়".len()));
    // স্ত্রী is one cluster end to end.
    let doc = parse("স্ত্রী");
    assert_eq!(body(0).right(&doc), body("স্ত্রী".len()));
}

#[test]
fn the_caret_steps_over_a_devanagari_cluster_whole() {
    let doc = parse("नमस्ते");
    // न म स्ते: the last step is the whole conjunct with its sign.
    let end = "नमस्ते".len();
    assert_eq!(body(end).left(&doc), body(end - "स्ते".len()));
    assert_eq!(body(0).right(&doc), body("न".len()));
}

#[test]
fn a_caret_inside_a_cluster_steps_out_of_it() {
    let doc = parse("ক্ষ");
    // One character in — between ক and the virama — a grapheme
    // step either way lands on the cluster's edge.
    assert_eq!(body("ক".len()).left(&doc), body(0));
    assert_eq!(body("ক".len()).right(&doc), body("ক্ষ".len()));
}

#[test]
fn word_motion_takes_a_bengali_word_whole() {
    // The virama is not alphanumeric; a run-of-alphanumerics word
    // motion used to stop inside ক্ষত্রিয় at every conjunct.
    let doc = parse("আমি ক্ষত্রিয় বলি");
    let end = "আমি ক্ষত্রিয়".len();
    assert_eq!(body(end).word_left(&doc), body("আমি ".len()));
    assert_eq!(body("আমি ".len()).word_right(&doc), body(end));
}

#[test]
fn word_motion_takes_an_arabic_word_whole() {
    let doc = parse("مرحبا بالعالم");
    let end = "مرحبا بالعالم".len();
    assert_eq!(body(end).word_left(&doc), body("مرحبا ".len()));
    assert_eq!(body(0).word_right(&doc), body("مرحبا".len()));
}
