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
    line_numbers: Option<bool>,
    annotations: Vec<(Selection, markdown::Annotation)>,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().w(px(480.0)).child(render_live_preview(
            &SourceText::new(self.source.as_str(), cx),
            Editing {
                selection: self.selection,
                layouts: Some(&self.layouts),
                line_numbers: self.line_numbers,
                annotations: &self.annotations,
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
        line_numbers: None,
        annotations: Vec::new(),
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

/// A mermaid fence paints as a widget over its lines: a press on it
/// lands at the fence's start (which reveals the source), vertical
/// motion steps onto it rather than over it, and its body lines record
/// no text rows while it stands.
#[gpui::test]
fn a_widget_fence_hits_and_steps_as_one_row(cx: &mut TestAppContext) {
    let source = "before\n\n```mermaid\ngraph TD\n  A --> B\n```\n\nafter";
    let fence_start = source.find("```mermaid").unwrap();
    let fence_end = source.find("\n\nafter").unwrap();
    let (page, mut cx) = open(source, Some(caret(source.len())), cx);
    cx.update(|_, cx| {
        let layouts = &page.read(cx).layouts;
        let (before, before_h) = layouts
            .position(Cursor::new(0, Part::Code, 0), Affinity::Downstream)
            .unwrap();
        let (after, _) = layouts
            .position(
                Cursor::new(0, Part::Code, source.len()),
                Affinity::Downstream,
            )
            .unwrap();
        assert!(
            after.y > before.y + before_h * 4.0,
            "the widget stands tall"
        );
        // The middle of the widget: a press there is the fence's start.
        let middle = point(before.x + px(40.0), (before.y + after.y) / 2.0);
        assert_eq!(
            layouts.hit(middle),
            Some((
                Cursor::new(0, Part::Code, fence_start),
                Affinity::Downstream
            ))
        );
        // Its body has no text position while the widget stands.
        assert!(
            layouts
                .position(
                    Cursor::new(0, Part::Code, fence_start + 12),
                    Affinity::Downstream
                )
                .is_none(),
            "the hidden body records no rows"
        );
        // Stepping down from the blank line above lands on the widget,
        // and stepping up from the blank line below lands at its end.
        assert_eq!(
            layouts.step_row(
                Cursor::new(0, Part::Code, fence_start - 1),
                Affinity::Downstream,
                before.x,
                true
            ),
            Some((
                Cursor::new(0, Part::Code, fence_start),
                Affinity::Downstream
            ))
        );
        assert_eq!(
            layouts.step_row(
                Cursor::new(0, Part::Code, fence_end + 1),
                Affinity::Downstream,
                after.x,
                false
            ),
            Some((Cursor::new(0, Part::Code, fence_end), Affinity::Downstream))
        );
    });
}

/// The caret inside a widget fence reveals its source lines, opening
/// line included, and they hit as code.
#[gpui::test]
fn the_caret_inside_a_widget_fence_reveals_it(cx: &mut TestAppContext) {
    let source = "```mermaid\ngraph TD\n```\nafter";
    let body = source.find("graph").unwrap();
    let (page, mut cx) = open(source, Some(caret(body + 2)), cx);
    cx.update(|_, cx| {
        let layouts = &page.read(cx).layouts;
        let (at, height) = layouts
            .position(Cursor::new(0, Part::Code, body + 2), Affinity::Downstream)
            .expect("the revealed body has a position");
        assert_eq!(
            layouts.hit(point(at.x, at.y + height / 2.0)),
            Some((Cursor::new(0, Part::Code, body + 2), Affinity::Downstream))
        );
        // The opening line paints its spelling, above the body.
        let (open_at, _) = layouts
            .position(Cursor::new(0, Part::Code, 0), Affinity::Downstream)
            .expect("the revealed opening line has a position");
        assert!(open_at.y < at.y);
    });
}

/// A picture and an embed alone on their lines are widgets: a press on
/// either lands at the construct's start, revealing its line.
#[gpui::test]
fn sole_images_and_embeds_hit_as_widgets(cx: &mut TestAppContext) {
    let source = "before\n\n![a cat](cat.png)\n\n![[Other Note]]\n\nafter";
    let image_start = source.find("![").unwrap();
    let embed_start = source.find("![[").unwrap();
    let (page, mut cx) = open(source, Some(caret(source.len())), cx);
    cx.update(|_, cx| {
        let layouts = &page.read(cx).layouts;
        let top_of = |offset| {
            layouts
                .top(Cursor::new(0, Part::Code, offset))
                .unwrap_or_else(|| panic!("no top for offset {offset}"))
        };
        let (before, _) = layouts
            .position(Cursor::new(0, Part::Code, 0), Affinity::Downstream)
            .unwrap();
        // A press just under each widget's top is that widget's start.
        for start in [image_start, embed_start] {
            let y = top_of(start) + px(12.0);
            assert_eq!(
                layouts.hit(point(before.x + px(30.0), y)),
                Some((Cursor::new(0, Part::Code, start), Affinity::Downstream)),
                "widget at {start} hits at its start"
            );
        }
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

/// A table paints as a grid: cells hit-map to their source offsets,
/// right-aligned cells hang from their column's right edge, and the
/// caret's row reveals raw inside the grid.
#[gpui::test]
fn table_grid_maps_cells_and_reveals_the_caret_row(cx: &mut TestAppContext) {
    let source = "| Name | Age |\n| --- | ---: |\n| Bo | 7 |\n| Alexander | 42 |\n\nafter";
    // Caret after the table: every row is a grid row.
    let (page, mut cx) = open(source, Some(caret(source.len())), cx);
    cx.update(|_, cx| {
        let layouts = &page.read(cx).layouts;
        let position = |offset| {
            layouts
                .position(Cursor::new(0, Part::Code, offset), Affinity::Downstream)
                .unwrap_or_else(|| panic!("no position for offset {offset}"))
        };
        let bo = source.find("Bo").unwrap();
        let seven = source.find('7').unwrap();
        let (bo_at, _) = position(bo + 1);
        let (seven_at, height) = position(seven);
        assert!(
            seven_at.x > bo_at.x + px(40.0),
            "second column is right of first"
        );
        assert!(
            (seven_at.y - bo_at.y).abs() < px(1.0),
            "same grid row: {bo_at:?} vs {seven_at:?}"
        );
        // A hit inside the cell lands on its source offset.
        assert_eq!(
            layouts.hit(point(seven_at.x, seven_at.y + height / 2.0)),
            Some((Cursor::new(0, Part::Code, seven), Affinity::Downstream))
        );
        // Right alignment: the short "7" ends near where "42" ends,
        // not where it starts.
        let forty_two = source.find("42").unwrap();
        let (ft_start, _) = position(forty_two);
        let (ft_end, _) = position(forty_two + 2);
        let (seven_end, _) = position(seven + 1);
        assert!(
            (seven_end.x - ft_end.x).abs() < px(2.0),
            "right edges align: {seven_end:?} vs {ft_end:?} (start {ft_start:?})"
        );
    });
    // Caret in the Bo row: that row reveals its pipes, so the caret
    // paints at the raw source position, right of where the grid
    // cell put it.
    let bo = source.find("Bo").unwrap();
    cx.update(|_, cx| {
        page.update(cx, |page, cx| {
            page.selection = Some(caret(bo + 1));
            cx.notify();
        })
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let layouts = &page.read(cx).layouts;
        let (at, height) = layouts
            .position(Cursor::new(0, Part::Code, bo + 1), Affinity::Downstream)
            .expect("caret row painted");
        assert_eq!(
            layouts.hit(point(at.x, at.y + height / 2.0)),
            Some((Cursor::new(0, Part::Code, bo + 1), Affinity::Downstream))
        );
        // The header above is still a grid row: its Age cell hits.
        let age = source.find("Age").unwrap();
        let (age_at, age_height) = layouts
            .position(Cursor::new(0, Part::Code, age + 1), Affinity::Downstream)
            .expect("header cell painted");
        assert_eq!(
            layouts.hit(point(age_at.x, age_at.y + age_height / 2.0)),
            Some((Cursor::new(0, Part::Code, age + 1), Affinity::Downstream))
        );
    });
}

/// Line numbers in live preview use the source gutter: the same text
/// starts further right, and hits still resolve to the same offsets.
#[gpui::test]
fn line_numbers_shift_the_column(cx: &mut TestAppContext) {
    let source = "first line\nsecond line";
    let (plain, mut cx) = open(source, Some(caret(0)), cx);
    cx.update(|_, cx| {
        plain.update(cx, |page, cx| {
            page.line_numbers = Some(false);
            cx.notify();
        })
    });
    cx.run_until_parked();
    let plain_x = cx.update(|_, cx| {
        plain
            .read(cx)
            .layouts
            .position(Cursor::new(0, Part::Code, 0), Affinity::Downstream)
            .unwrap()
            .0
            .x
    });
    cx.update(|_, cx| {
        plain.update(cx, |page, cx| {
            page.line_numbers = Some(true);
            cx.notify();
        })
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let layouts = &plain.read(cx).layouts;
        let (at, height) = layouts
            .position(Cursor::new(0, Part::Code, 0), Affinity::Downstream)
            .unwrap();
        assert!(
            at.x > plain_x + px(10.0),
            "gutter takes room: {plain_x:?} -> {:?}",
            at.x
        );
        assert_eq!(
            layouts.hit(point(at.x, at.y + height / 2.0)),
            Some((Cursor::new(0, Part::Code, 0), Affinity::Downstream))
        );
    });
}

/// A widget fence fills the column: a press near the column's right
/// edge, level with the widget, is the widget's — its panel does not
/// shrink-wrap to the diagram's natural width inside the gutter row.
#[gpui::test]
fn a_widget_fence_fills_the_column_width(cx: &mut TestAppContext) {
    for language in ["mermaid", "chart"] {
        let source = format!("before\n\n```{language}\ngraph LR\n  A --> B\n```\n\nafter");
        let fence_start = source.find("```").unwrap();
        let (page, mut cx) = open(&source, Some(caret(source.len())), cx);
        cx.update(|_, cx| {
            let layouts = &page.read(cx).layouts;
            let (before, _) = layouts
                .position(Cursor::new(0, Part::Code, 0), Affinity::Downstream)
                .unwrap();
            let _ = before;
            let middle_y = layouts
                .top(Cursor::new(0, Part::Code, fence_start))
                .unwrap()
                + px(12.0);
            // The page is 480 wide; near its right edge is inside a
            // full-width panel and far outside a shrink-wrapped one.
            assert_eq!(
                layouts.hit(point(px(450.0), middle_y)),
                Some((
                    Cursor::new(0, Part::Code, fence_start),
                    Affinity::Downstream
                )),
                "{language} widget fills the column"
            );
        });
    }
}

/// Live preview spacing: list items sit a list_gap apart (more than
/// one line height, less than a paragraph break), and a paragraph
/// after a blank line carries the blank row plus block_gap.
#[gpui::test]
fn live_preview_spacing_separates_blocks(cx: &mut TestAppContext) {
    let source = "# Title\n\nFirst para.\n\n- one\n- two\n\nSecond para.\nlast";
    let (page, mut cx) = open(source, Some(caret(source.len())), cx);
    cx.update(|_, cx| {
        let layouts = &page.read(cx).layouts;
        let y_of = |needle: &str| {
            let offset = source.find(needle).unwrap();
            layouts
                .position(Cursor::new(0, Part::Code, offset), Affinity::Downstream)
                .unwrap_or_else(|| panic!("no position for {needle}"))
        };
        let (first, line_h) = y_of("First");
        let (one, _) = y_of("one");
        let (two, _) = y_of("two");
        let (second, _) = y_of("Second");
        let (last, _) = y_of("last");
        // Adjacent paragraph lines: exactly one line height.
        assert!(
            (last.y - second.y - line_h).abs() < px(1.0),
            "wrapped paragraph lines stay tight: {:?} vs {line_h:?}",
            last.y - second.y
        );
        // List items: line height plus a list gap.
        assert!(
            two.y - one.y > line_h + px(2.0),
            "list items breathe: {:?} vs line {line_h:?}",
            two.y - one.y
        );
        // Paragraph, blank, list: blank row plus a block gap is more
        // than two line heights from para to first item.
        assert!(
            one.y - first.y > line_h * 2.0 + px(2.0),
            "block boundary breathes: {:?}",
            one.y - first.y
        );
    });
}
