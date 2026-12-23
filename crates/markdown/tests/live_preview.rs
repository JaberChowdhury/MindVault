use gpui::{
    Context, Render, TestAppContext, VisualTestContext, Window, div, point, prelude::*, px, size,
};
use markdown::{
    Affinity, BlockLayouts, Cursor, Editing, Part, Selection, SourceText, render_live_preview,
};

struct Page {
    source: String,
    selection: Option<Selection>,
    layouts: BlockLayouts,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().w(px(480.0)).child(render_live_preview(
            &SourceText::new(self.source.as_str(), cx),
            Editing {
                selection: self.selection,
                layouts: Some(&self.layouts),
                ..Default::default()
            },
            cx,
        ))
    }
}

fn open(
    source: &str,
    selection: Option<Selection>,
    cx: &mut TestAppContext,
) -> (gpui::Entity<Page>, VisualTestContext) {
    cx.update(|cx| theme::Theme::install(theme::Appearance::Dark, cx));
    let window = cx.add_window(|_, _| Page {
        source: source.into(),
        selection,
        layouts: BlockLayouts::default(),
    });
    let page = window.root(cx).unwrap();
    let visual = VisualTestContext::from_window(window.into(), cx);
    visual.simulate_resize(size(px(480.0), px(600.0)));
    visual.run_until_parked();
    (page, visual)
}

fn caret(offset: usize) -> Selection {
    let at = Cursor::new(0, Part::Code, offset);
    Selection::new(at, at)
}

/// A click on a decorated line lands on the source offset its shown text
/// stands for: the bold word's glyphs map past the hidden `**`, the
/// heading's past its hashes, the checkbox to its marker.
#[gpui::test]
fn hit_and_position_map_through_hidden_syntax(cx: &mut TestAppContext) {
    let source = "# Title\n\nSome **bold** text\n- [ ] todo\nlast";
    // The caret sits on the last line, so every line above it is decorated.
    let (page, mut cx) = open(source, Some(caret(source.len())), cx);
    cx.update(|_, cx| {
        let layouts = &page.read(cx).layouts;
        let position = |offset| {
            layouts
                .position(Cursor::new(0, Part::Code, offset), Affinity::Downstream)
                .unwrap_or_else(|| panic!("no position for offset {offset}"))
        };
        // Inside "bold" (source 16..20, shown without its markers): the
        // position a caret would paint at, hit back, is the same offset.
        for offset in [17, 18, 19] {
            let (at, height) = position(offset);
            assert_eq!(
                layouts.hit(point(at.x, at.y + height / 2.0)),
                Some((Cursor::new(0, Part::Code, offset), Affinity::Downstream)),
                "bold offset {offset} round-trips"
            );
        }
        // The heading's "Title" starts where the line starts, not three
        // characters in: the hashes are hidden.
        let (title, _) = position(2);
        let (blank, _) = position(8);
        assert!(title.x < blank.x + px(40.0));
        assert!(title.y < blank.y, "the heading paints above the blank line");
        // The task line paints below the bold line, and a hit on its text
        // (source "todo" at 33..37) maps past the checkbox glyph.
        let (todo, height) = position(34);
        let (bold, _) = position(17);
        assert!(todo.y > bold.y);
        assert_eq!(
            layouts.hit(point(todo.x, todo.y + height / 2.0)),
            Some((Cursor::new(0, Part::Code, 34), Affinity::Downstream))
        );
    });
}

/// The caret's own line reveals raw: its position includes the syntax, so
/// the caret paints where the markdown it edits is.
#[gpui::test]
fn the_caret_line_reveals_raw(cx: &mut TestAppContext) {
    let source = "Some **bold** text\nlast";
    // Caret inside "bold" on the first line.
    let (page, mut cx) = open(source, Some(caret(8)), cx);
    cx.update(|_, cx| {
        let layouts = &page.read(cx).layouts;
        let position = |offset| {
            layouts
                .position(Cursor::new(0, Part::Code, offset), Affinity::Downstream)
                .unwrap()
        };
        // Revealed, the line starts with "Some **": offset 8 (the `b` of
        // bold) sits well right of offset 5 (the first `*`).
        let (stars, _) = position(5);
        let (bold, height) = position(8);
        assert!(bold.x > stars.x + px(4.0));
        assert_eq!(
            layouts.hit(point(bold.x, bold.y + height / 2.0)),
            Some((Cursor::new(0, Part::Code, 8), Affinity::Downstream))
        );
    });
}

/// A selection's rects cover the lines it touches, revealed raw.
#[gpui::test]
fn selection_rects_cover_touched_lines(cx: &mut TestAppContext) {
    let source = "# Title\n\nSome **bold** text";
    let selection = Selection::new(
        Cursor::new(0, Part::Code, 2),
        Cursor::new(0, Part::Code, source.len()),
    );
    let (page, mut cx) = open(source, Some(selection), cx);
    cx.update(|_, cx| {
        let rects = page.read(cx).layouts.rects(selection);
        assert!(rects.len() >= 2, "heading and paragraph rects: {rects:?}");
        assert!(rects.iter().all(|rect| rect.size.width > px(0.0)));
    });
}

/// Without a selection nothing reveals, and a fence's body still hits.
#[gpui::test]
fn no_selection_decorates_everything(cx: &mut TestAppContext) {
    let source = "```rust\nlet x = 1;\n```\nafter";
    let (page, mut cx) = open(source, None, cx);
    cx.update(|_, cx| {
        let layouts = &page.read(cx).layouts;
        let (at, height) = layouts
            .position(Cursor::new(0, Part::Code, 12), Affinity::Downstream)
            .unwrap();
        assert_eq!(
            layouts.hit(point(at.x, at.y + height / 2.0)),
            Some((Cursor::new(0, Part::Code, 12), Affinity::Downstream))
        );
    });
}
