//! Live preview: the source's one text buffer, painted as it reads.
//! The switch to and from it must move nothing it does not have to —
//! the bytes, the selection and the anchors stand exactly, and undo
//! steps back over a switch into the form that was left.

use editor::{Anchor, AnchorId, Editor, Mode};
use gpui::{Entity, Focusable, TestAppContext, VisualTestContext, px, size};
use markdown::{Cursor, Part, Selection};

const PRIMARY: &str = if cfg!(target_os = "macos") {
    "cmd"
} else {
    "ctrl"
};

fn open_with(source: &str, cx: &mut TestAppContext) -> (Entity<Editor>, VisualTestContext) {
    cx.update(|cx| {
        theme::Theme::install(theme::Appearance::Dark, cx);
        editor::init(cx);
    });
    let window = cx.add_window(|_, cx| Editor::new(source, cx));
    let editor = window.root(cx).unwrap();
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.simulate_resize(size(px(360.0), px(600.0)));
    visual.update(|window, cx| {
        let handle = editor.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    });
    visual.run_until_parked();
    (editor, visual)
}

fn set_mode(editor: &Entity<Editor>, mode: Mode, cx: &mut VisualTestContext) {
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.set_mode(mode, cx)));
    cx.run_until_parked();
}

fn source(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> String {
    cx.update(|_, cx| editor.read(cx).source())
}

fn selection(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Selection {
    cx.update(|_, cx| editor.read(cx).selection())
}

fn mode(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Mode {
    cx.update(|_, cx| editor.read(cx).mode())
}

#[gpui::test]
fn live_preview_round_trips_byte_exact_with_the_caret(cx: &mut TestAppContext) {
    // Spellings a normalized write would change: the point is that no
    // switch rewrites them.
    let text = "*  first\n\nSetext\n======\n\nbody **bold** tail\n";
    let (editor, mut cx) = open_with(text, cx);
    // "bold" in the paragraph: block 2, offsets 5..9 of its text.
    let in_blocks = Selection::new(Cursor::new(2, Part::Body, 5), Cursor::new(2, Part::Body, 9));
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.select(in_blocks, cx)));

    set_mode(&editor, Mode::LivePreview, &mut cx);
    assert_eq!(mode(&editor, &mut cx), Mode::LivePreview);
    assert!(cx.update(|_, cx| editor.read(cx).is_text_buffer()));
    assert_eq!(source(&editor, &mut cx), text, "byte for byte");
    let in_preview = selection(&editor, &mut cx);
    assert_eq!(in_preview.head.part, Part::Code, "one text, the fence's");
    let (start, end) = in_preview.ordered();
    assert_eq!(
        &text[start.offset..end.offset],
        "**bold",
        "the selection crossed onto the same words (opening mark included, as source mapping does)"
    );

    // Source and back: the same buffer, so nothing at all moves.
    set_mode(&editor, Mode::Source, &mut cx);
    assert_eq!(source(&editor, &mut cx), text);
    assert_eq!(selection(&editor, &mut cx), in_preview);
    set_mode(&editor, Mode::LivePreview, &mut cx);
    assert_eq!(source(&editor, &mut cx), text);
    assert_eq!(selection(&editor, &mut cx), in_preview);

    set_mode(&editor, Mode::Blocks, &mut cx);
    assert_eq!(source(&editor, &mut cx), text, "and back, still exact");
    assert_eq!(selection(&editor, &mut cx), in_blocks);
    assert!(!cx.update(|_, cx| editor.read(cx).is_text_buffer()));
    assert!(!Mode::Blocks.is_text_buffer());
    assert!(Mode::LivePreview.is_text_buffer() && Mode::Source.is_text_buffer());
}

#[gpui::test]
fn typing_in_live_preview_is_source_typing_and_undo_crosses_switches(cx: &mut TestAppContext) {
    let (editor, mut cx) = open_with("# Title\n\nbody", cx);
    set_mode(&editor, Mode::LivePreview, &mut cx);
    // Markup typed as markup: a second `#` makes a level-2 heading,
    // and Enter is a newline, not a block split.
    cx.simulate_keystrokes("home");
    cx.simulate_input("#");
    cx.simulate_keystrokes("end enter");
    cx.simulate_input("more");
    assert_eq!(source(&editor, &mut cx), "## Title\nmore\n\nbody");

    set_mode(&editor, Mode::Source, &mut cx);
    assert_eq!(source(&editor, &mut cx), "## Title\nmore\n\nbody");

    // Undo steps back over the switch first, then over the typing,
    // then over the switch into live preview.
    cx.simulate_keystrokes(&format!("{PRIMARY}-z"));
    cx.run_until_parked();
    assert_eq!(mode(&editor, &mut cx), Mode::LivePreview);
    assert_eq!(source(&editor, &mut cx), "## Title\nmore\n\nbody");
    cx.simulate_keystrokes(&format!("{PRIMARY}-z {PRIMARY}-z {PRIMARY}-z"));
    cx.run_until_parked();
    assert_eq!(source(&editor, &mut cx), "# Title\n\nbody");
    cx.simulate_keystrokes(&format!("{PRIMARY}-z"));
    cx.run_until_parked();
    assert_eq!(mode(&editor, &mut cx), Mode::Blocks);
    assert_eq!(source(&editor, &mut cx), "# Title\n\nbody");
}

#[gpui::test]
fn anchors_stand_still_between_live_preview_and_source(cx: &mut TestAppContext) {
    let text = "# Title\n\nbody **bold** tail";
    let (editor, mut cx) = open_with(text, cx);
    set_mode(&editor, Mode::LivePreview, &mut cx);
    let code = |offset| Cursor::new(0, Part::Code, offset);
    let bold = text.find("bold").unwrap();
    let range = Selection::new(code(bold), code(bold + 4));
    cx.update(|_, cx| {
        let document = editor.read(cx).document().clone();
        document.update(cx, |document, cx| {
            document.set_anchors(vec![Anchor::new(AnchorId(1), range)], cx)
        })
    });
    cx.run_until_parked();

    set_mode(&editor, Mode::Source, &mut cx);
    assert_eq!(
        cx.update(|_, cx| editor.read(cx).anchors()[0].range),
        range,
        "the same offsets in the same buffer"
    );
    set_mode(&editor, Mode::Blocks, &mut cx);
    let (start, end) = cx
        .update(|_, cx| editor.read(cx).anchors()[0].range)
        .ordered();
    assert_eq!((start.block, start.offset, end.offset), (1, 5, 9));
}

#[gpui::test]
fn toggle_source_keeps_its_cycle_and_leaves_live_preview(cx: &mut TestAppContext) {
    let (editor, mut cx) = open_with("# Title\n\nbody", cx);
    set_mode(&editor, Mode::LivePreview, &mut cx);
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.toggle_source(cx)));
    cx.run_until_parked();
    assert_eq!(mode(&editor, &mut cx), Mode::Blocks);
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.toggle_source(cx)));
    cx.run_until_parked();
    assert_eq!(mode(&editor, &mut cx), Mode::Source);
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.toggle_source(cx)));
    cx.run_until_parked();
    assert_eq!(mode(&editor, &mut cx), Mode::Blocks);
}

#[gpui::test]
fn tab_steps_table_cells_and_adds_a_row(cx: &mut TestAppContext) {
    let text = "| A | B |\n| --- | ---: |\n| 1 | 2 |";
    let (editor, mut cx) = open_with(text, cx);
    set_mode(&editor, Mode::LivePreview, &mut cx);
    let at = |offset| {
        let cursor = Cursor::new(0, Part::Code, offset);
        Selection::new(cursor, cursor)
    };
    cx.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor.select(at(text.find('A').unwrap()), cx)
        })
    });
    cx.run_until_parked();
    // Tab selects the next cell's content, then the first body cell.
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    let (start, end) = selection(&editor, &mut cx).ordered();
    let current = source(&editor, &mut cx);
    assert_eq!(&current[start.offset..end.offset], "B");
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    let (start, end) = selection(&editor, &mut cx).ordered();
    let current = source(&editor, &mut cx);
    assert_eq!(&current[start.offset..end.offset], "1");
    // Shift-Tab steps back.
    cx.simulate_keystrokes("shift-tab");
    cx.run_until_parked();
    let (start, end) = selection(&editor, &mut cx).ordered();
    let current = source(&editor, &mut cx);
    assert_eq!(&current[start.offset..end.offset], "B");
    // Tab from the last cell adds a row and lands in its first cell;
    // the source is otherwise byte-exact.
    let before = source(&editor, &mut cx);
    let two = before.find('2').unwrap();
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.select(at(two), cx)));
    cx.run_until_parked();
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    assert_eq!(source(&editor, &mut cx), format!("{before}\n|  |  |"));
    let caret = selection(&editor, &mut cx).head.offset;
    assert_eq!(caret, before.len() + 3);
    // Typing fills the new cell in place.
    cx.simulate_input("9");
    assert_eq!(source(&editor, &mut cx), format!("{before}\n| 9 |  |"));
}

#[gpui::test]
fn seeded_random_edits_round_trip_byte_exact(cx: &mut TestAppContext) {
    // A deterministic fuzz over the text buffer: random typing,
    // deletion, motion, table Tabs and mode switches must never
    // rewrite bytes a switch did not have to, panic, or strand the
    // selection outside the text.
    let text = "# Title\n\nSome **bold** and [a link](https://example.com).\n\n\
        | A | B |\n| --- | ---: |\n| 1 | 2 |\n\n- [ ] task\n\n```rust\nlet x = 1;\n```\n";
    let (editor, mut cx) = open_with(text, cx);
    set_mode(&editor, Mode::LivePreview, &mut cx);
    let mut state = 0x9e37_79b9u32;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state
    };
    for step in 0..240 {
        match next() % 10 {
            0..=3 => {
                let ch = ["a", "Z", " ", "*", "|", "#", "é"][(next() % 7) as usize];
                cx.simulate_input(ch);
            }
            4 => cx.simulate_keystrokes("backspace"),
            5 => cx.simulate_keystrokes("enter"),
            6 => cx.simulate_keystrokes(["left", "right", "up", "down"][(next() % 4) as usize]),
            7 => cx.simulate_keystrokes("tab"),
            8 => {
                // LP <-> Source is the same buffer: byte-exact.
                let before = source(&editor, &mut cx);
                set_mode(&editor, Mode::Source, &mut cx);
                assert_eq!(source(&editor, &mut cx), before, "step {step} to source");
                set_mode(&editor, Mode::LivePreview, &mut cx);
                assert_eq!(source(&editor, &mut cx), before, "step {step} back");
            }
            _ => cx.simulate_keystrokes("shift-tab"),
        }
        cx.run_until_parked();
        let current = source(&editor, &mut cx);
        let sel = selection(&editor, &mut cx);
        assert!(
            sel.head.offset <= current.len() && sel.anchor.offset <= current.len(),
            "step {step}: selection {sel:?} outside {} bytes",
            current.len()
        );
    }
    // Whatever the fuzz made of it, LP <-> Source still moves nothing.
    let before = source(&editor, &mut cx);
    set_mode(&editor, Mode::Source, &mut cx);
    assert_eq!(source(&editor, &mut cx), before);
    set_mode(&editor, Mode::LivePreview, &mut cx);
    assert_eq!(source(&editor, &mut cx), before);
}
