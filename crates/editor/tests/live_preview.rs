//! Live preview: the source's one text buffer, painted as it reads.
//! The switch to and from it must move nothing it does not have to —
//! the bytes, the selection and the anchors stand exactly, and undo
//! steps back over a switch into the form that was left.

use editor::{Anchor, AnchorId, Editor, Mode};
use gpui::{Entity, EntityInputHandler, Focusable, TestAppContext, VisualTestContext, px, size};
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
        "bold",
        "the selection crossed onto exactly the same words, marks excluded"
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
fn code(offset: usize) -> Cursor {
    Cursor::new(0, Part::Code, offset)
}

fn select_code(editor: &Entity<Editor>, start: usize, end: usize, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor.select(Selection::new(code(start), code(end)), cx)
        })
    });
    cx.run_until_parked();
}

#[gpui::test]
fn a_press_on_a_live_checkbox_toggles_it_and_leaves_the_caret(cx: &mut TestAppContext) {
    let text = "- [ ] open\n- [x] done\nplain";
    let (editor, mut cx) = open_with(text, cx);
    set_mode(&editor, Mode::LivePreview, &mut cx);
    let caret = text.len();
    select_code(&editor, caret, caret, &mut cx);

    let bounds = cx
        .update(|_, cx| editor.read(cx).layouts().live_checkbox_bounds(3))
        .expect("the first checkbox painted");
    cx.simulate_click(bounds.center(), gpui::Modifiers::default());
    cx.run_until_parked();
    assert_eq!(source(&editor, &mut cx), "- [x] open\n- [x] done\nplain");
    assert_eq!(selection(&editor, &mut cx), Selection::at(code(caret)));

    let bounds = cx
        .update(|_, cx| editor.read(cx).layouts().live_checkbox_bounds(14))
        .expect("the second checkbox painted");
    cx.simulate_click(bounds.center(), gpui::Modifiers::default());
    cx.run_until_parked();
    assert_eq!(source(&editor, &mut cx), "- [x] open\n- [ ] done\nplain");
    assert_eq!(selection(&editor, &mut cx), Selection::at(code(caret)));

    cx.simulate_keystrokes(&format!("{PRIMARY}-z"));
    cx.run_until_parked();
    assert_eq!(
        source(&editor, &mut cx),
        "- [x] open\n- [x] done\nplain",
        "one toggle is one undo step"
    );
}

#[gpui::test]
fn toggle_checkbox_on_the_caret_line_in_live_preview(cx: &mut TestAppContext) {
    let (editor, mut cx) = open_with("- item\n\nplain\n\n```\n- code\n```", cx);
    set_mode(&editor, Mode::LivePreview, &mut cx);
    select_code(&editor, 3, 3, &mut cx);
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.toggle_checkbox_at_caret(cx)));
    cx.run_until_parked();
    assert_eq!(
        source(&editor, &mut cx),
        "- [ ] item\n\nplain\n\n```\n- code\n```"
    );
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.toggle_checkbox_at_caret(cx)));
    assert_eq!(
        source(&editor, &mut cx),
        "- [x] item\n\nplain\n\n```\n- code\n```"
    );

    // A plain line gains a task; a fenced line is left alone.
    let plain = source(&editor, &mut cx).find("plain").unwrap() + 2;
    select_code(&editor, plain, plain, &mut cx);
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.toggle_checkbox_at_caret(cx)));
    assert!(source(&editor, &mut cx).contains("- [ ] plain"));
    let fenced = source(&editor, &mut cx).find("- code").unwrap() + 2;
    select_code(&editor, fenced, fenced, &mut cx);
    let before = source(&editor, &mut cx);
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.toggle_checkbox_at_caret(cx)));
    assert_eq!(source(&editor, &mut cx), before);
}

static OPENED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
static LINK_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct Record;

impl markdown::Links for Record {
    fn open(link: markdown::Link<'_>, _: &mut gpui::Window, _: &mut gpui::App) {
        OPENED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(link.url.to_string());
    }
}

/// Click the middle of the source range `start..end` as painted.
fn click_range(editor: &Entity<Editor>, start: usize, end: usize, cx: &mut VisualTestContext) {
    let rects = cx.update(|_, cx| {
        editor
            .read(cx)
            .layouts()
            .rects(Selection::new(code(start), code(end)))
    });
    let rect = rects.first().expect("the range painted");
    cx.simulate_click(rect.center(), gpui::Modifiers::default());
    cx.run_until_parked();
}

#[gpui::test]
fn live_links_wikilinks_and_tags_follow_like_blocks(cx: &mut TestAppContext) {
    use markdown::AppExt as _;
    let _guard = LINK_TESTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    OPENED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clear();
    let text = "see [docs](https://example.com) and [[Missing Note]] #project/x end";
    let (editor, mut cx) = open_with(text, cx);
    cx.update(|_, cx| cx.set_links::<Record>());
    set_mode(&editor, Mode::LivePreview, &mut cx);

    let docs = text.find("docs").unwrap();
    click_range(&editor, docs, docs + 4, &mut cx);
    let wiki = text.find("Missing").unwrap();
    click_range(&editor, wiki, wiki + 7, &mut cx);
    let tag = text.find("#project").unwrap();
    click_range(&editor, tag, tag + 8, &mut cx);

    assert_eq!(
        *OPENED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()),
        [
            "https://example.com",
            "wikilink:Missing%20Note",
            "tag:project/x"
        ],
        "the same URLs the block editor hands the app (broken wikilinks included)"
    );
    assert_eq!(source(&editor, &mut cx), text, "following edits nothing");
}

#[gpui::test]
fn live_footnote_and_fragment_clicks_jump(cx: &mut TestAppContext) {
    let text = "[to heading](#set-up) claim[^1]\n\n## Set up\n\n[^1]: the definition";
    let (editor, mut cx) = open_with(text, cx);
    set_mode(&editor, Mode::LivePreview, &mut cx);

    let label = text.find("to heading").unwrap();
    click_range(&editor, label, label + 4, &mut cx);
    assert_eq!(
        selection(&editor, &mut cx).head.offset,
        text.find("## Set up").unwrap(),
        "the fragment lands on its heading line"
    );

    let claim = text.find("[^1]").unwrap();
    click_range(&editor, claim + 2, claim + 3, &mut cx);
    assert_eq!(
        selection(&editor, &mut cx).head.offset,
        text.find("[^1]:").unwrap(),
        "the footnote ref lands on its definition"
    );
}

#[gpui::test]
fn selections_round_trip_exactly_across_modes(cx: &mut TestAppContext) {
    // Marks, a link label, a wikilink alias, heading text and a task's
    // words: each selection made in blocks must cross to live preview
    // over exactly the same source bytes, and back to itself.
    let text = "# Head **bold**\n\nsee [label](https://example.com) and [[Note|alias]] and `code`\n\n- [ ] task words";
    let (editor, mut cx) = open_with(text, cx);
    let cases: &[(usize, usize, usize, &str)] = &[
        // (block, start, end, expected source slice)
        (0, 5, 9, "bold"),
        (1, 4, 9, "label"),
        (1, 14, 19, "alias"),
        (1, 24, 28, "code"),
        (0, 0, 4, "Head"),
        (2, 0, 4, "task"),
    ];
    for &(block, start, end, expected) in cases {
        let in_blocks = Selection::new(
            Cursor::new(block, Part::Body, start),
            Cursor::new(block, Part::Body, end),
        );
        cx.update(|_, cx| editor.update(cx, |editor, cx| editor.select(in_blocks, cx)));
        set_mode(&editor, Mode::LivePreview, &mut cx);
        let (from, to) = selection(&editor, &mut cx).ordered();
        assert_eq!(
            &text[from.offset..to.offset],
            expected,
            "block {block} {start}..{end} in live preview"
        );
        set_mode(&editor, Mode::Blocks, &mut cx);
        assert_eq!(selection(&editor, &mut cx), in_blocks, "and back to itself");
    }
}

#[gpui::test]
fn folding_works_by_line_in_live_preview_and_crosses_modes(cx: &mut TestAppContext) {
    let text = "# A\nbody\n## B\ndeep\n# C\ntail";
    let (editor, mut cx) = open_with(text, cx);
    set_mode(&editor, Mode::LivePreview, &mut cx);
    assert!(cx.update(|_, cx| editor.update(cx, |editor, cx| editor.toggle_fold_at(0, cx))));
    cx.run_until_parked();
    assert!(cx.update(|_, cx| editor.read(cx).is_folded(0)));
    assert_eq!(cx.update(|_, cx| editor.read(cx).folded_lines()), [0]);
    assert_eq!(
        cx.update(|_, cx| editor.read(cx).folded_blocks()),
        [0],
        "persistence still hears block roots"
    );

    // The caret cannot land in the hidden section: Down from the root
    // skips to the next visible line.
    select_code(&editor, 0, 0, &mut cx);
    cx.simulate_keystrokes("down");
    cx.run_until_parked();
    let landed = selection(&editor, &mut cx).head.offset;
    assert_eq!(
        text[..landed].matches('\n').count(),
        4,
        "down from the root lands on the next visible line, not in the fold"
    );

    // The fold crosses into blocks and back.
    set_mode(&editor, Mode::Blocks, &mut cx);
    assert_eq!(cx.update(|_, cx| editor.read(cx).folded_blocks()), [0]);
    set_mode(&editor, Mode::LivePreview, &mut cx);
    assert_eq!(cx.update(|_, cx| editor.read(cx).folded_lines()), [0]);

    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.fold_all(cx)));
    // Every heading line of the source as it now stands (the trip
    // through blocks respelled the blank lines between them).
    let headings: Vec<usize> = source(&editor, &mut cx)
        .lines()
        .enumerate()
        .filter(|(_, line)| line.starts_with('#'))
        .map(|(ix, _)| ix)
        .collect();
    assert_eq!(headings.len(), 3);
    assert_eq!(cx.update(|_, cx| editor.read(cx).folded_lines()), headings);
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.unfold_all(cx)));
    assert!(cx.update(|_, cx| editor.read(cx).folded_lines()).is_empty());
}

#[gpui::test]
fn multi_cursor_and_vim_work_in_live_preview(cx: &mut TestAppContext) {
    let (editor, mut cx) = open_with("one\ntwo\nthree", cx);
    set_mode(&editor, Mode::LivePreview, &mut cx);
    select_code(&editor, 1, 1, &mut cx);
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.add_caret(code(5), cx)));
    cx.simulate_input("X");
    cx.run_until_parked();
    assert_eq!(source(&editor, &mut cx), "oXne\ntXwo\nthree");

    // Vim motions and operators read the buffer as lines.
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.set_vim_enabled(true, cx)));
    cx.run_until_parked();
    select_code(&editor, 0, 0, &mut cx);
    cx.simulate_keystrokes("j");
    cx.run_until_parked();
    assert_eq!(
        selection(&editor, &mut cx).head.offset,
        source(&editor, &mut cx).find("tXwo").unwrap()
    );
    cx.simulate_keystrokes("d d");
    cx.run_until_parked();
    assert_eq!(source(&editor, &mut cx), "oXne\nthree");
}

#[gpui::test]
fn ime_composition_in_live_preview_is_one_undo_step(cx: &mut TestAppContext) {
    let (editor, mut cx) = open_with("ab", cx);
    set_mode(&editor, Mode::LivePreview, &mut cx);
    select_code(&editor, 2, 2, &mut cx);
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.replace_and_mark_text_in_range(None, "か", None, window, cx);
            editor.replace_and_mark_text_in_range(None, "かな", None, window, cx);
            editor.replace_text_in_range(None, "仮名", window, cx);
        })
    });
    cx.run_until_parked();
    assert_eq!(source(&editor, &mut cx), "ab仮名");
    cx.simulate_keystrokes(&format!("{PRIMARY}-z"));
    cx.run_until_parked();
    assert_eq!(source(&editor, &mut cx), "ab");
}

#[gpui::test]
fn outline_jump_lands_by_block_in_live_preview(cx: &mut TestAppContext) {
    let text = "intro\n\n## Later\n\nbody";
    let (editor, mut cx) = open_with(text, cx);
    set_mode(&editor, Mode::LivePreview, &mut cx);
    cx.update(|_, cx| editor.update(cx, |editor, cx| editor.select_block_to_top(1, cx)));
    cx.run_until_parked();
    assert_eq!(
        selection(&editor, &mut cx).head.offset,
        text.find("## Later").unwrap() + 3,
        "the heading's first character in the buffer"
    );
}
