//! Mind map view: a note's heading tree as a map.
//!
//! The root is the note title; headings nest by level (a jump from
//! `#` to `###` nests under the nearest shallower heading, as the
//! outline reads it). With the Links toggle on, wikilinks found in a
//! heading's section become leaf children of that heading (links
//! before the first heading hang off the root), deduplicated per
//! parent. The toggle writes through to the vault state immediately.
//!
//! Layout is a tidy left-to-right tree: depth sets x, leaves take
//! rows in document order, parents centre on their children. The
//! pane pans by dragging, zooms by scrolling toward the cursor, and
//! fits with the Fit chip (or `0`). Clicking a heading closes the
//! map and jumps the editor to that heading; clicking a wikilink
//! opens the target note (an unresolved link says so — it never
//! silently creates or swallows the click).
//!
//! Export writes the laid-out map as SVG (vector, text stays text)
//! or PNG (the same SVG rasterised with resvg at 2×).

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, Bounds, Context, FocusHandle, Pixels, Point, Window, actions, prelude::*, px,
};
use theme::Theme;
use ui::icons::glyph;
use ui::stack;
use ui::tooltip::Tooltip;

use crate::app::NotesApp;
use crate::visual;

actions!(
    mindvault_mindmap,
    [MindMapFit, MindMapZoomIn, MindMapZoomOut, MindMapClose]
);

pub(crate) const MINDMAP_CONTEXT: &str = "MindVaultMindMap";

/// Node card metrics in layout units (screen px at zoom 1).
const NODE_W: f32 = 216.0;
const NODE_H: f32 = 34.0;
const GAP_X: f32 = 72.0;
const GAP_Y: f32 = 14.0;
/// A hostile note cannot make the map unbounded: headings and links
/// past the cap are counted and reported in the footer.
const MAX_NODES: usize = 600;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NodeKind {
    Root,
    Heading,
    Link,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MapNode {
    pub(crate) label: String,
    pub(crate) kind: NodeKind,
    /// Heading level (1–6); 0 for root and links.
    pub(crate) level: u8,
    pub(crate) children: Vec<MapNode>,
}

impl MapNode {
    fn count(&self) -> usize {
        1 + self.children.iter().map(MapNode::count).sum::<usize>()
    }
}

/// Clean a heading's inline markdown for a node label.
fn clean_label(text: &str) -> String {
    let mut label = text.trim().trim_end_matches('#').trim().to_string();
    // [[Target|alias]] -> alias, [[Target]] -> Target.
    while let Some(start) = label.find("[[") {
        let Some(end) = label[start..].find("]]").map(|e| start + e) else {
            break;
        };
        let inner = &label[start + 2..end];
        let shown = inner.rsplit('|').next().unwrap_or(inner);
        label = format!("{}{}{}", &label[..start], shown, &label[end + 2..]);
    }
    label = label.replace(['*', '`'], "");
    label.trim().to_string()
}

/// Wikilink targets on a line, as written (`[[Note#Heading|alias]]`
/// yields `Note`).
fn wikilinks_on(line: &str) -> Vec<String> {
    let mut targets = Vec::new();
    let mut rest = line;
    while let Some(start) = rest.find("[[") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("]]") else {
            break;
        };
        let inner = &after[..end];
        let target = inner
            .split(['|', '#', '^'])
            .next()
            .unwrap_or_default()
            .trim()
            .trim_start_matches('!');
        if !target.is_empty() {
            targets.push(target.to_string());
        }
        rest = &after[end + 2..];
    }
    targets
}

/// Build the map tree for a note body. Returns the root and how many
/// nodes the cap left out.
pub(crate) fn build_tree(title: &str, body: &str, include_links: bool) -> (MapNode, usize) {
    // Flatten to (level, node) in document order first: heading
    // levels are the nesting signal, links sit one level below the
    // heading whose section they are in.
    struct Flat {
        level: u8,
        node: MapNode,
    }
    let mut flat: Vec<Flat> = Vec::new();
    let mut current_heading_level = 0u8;
    let mut fence: Option<(char, usize)> = None;
    let mut total = 1usize; // the root
    let mut dropped = 0usize;

    let mut push = |flat: &mut Vec<Flat>, level: u8, node: MapNode| {
        if total >= MAX_NODES {
            dropped += 1;
            return;
        }
        total += 1;
        flat.push(Flat { level, node });
    };

    for line in body.lines() {
        let trimmed = line.trim_start();
        let fence_run = trimmed
            .chars()
            .take_while(|c| *c == '`' || *c == '~')
            .count();
        let fence_char = trimmed.chars().next();
        match fence {
            Some((ch, run)) => {
                if fence_char == Some(ch) && fence_run >= run {
                    fence = None;
                }
                continue;
            }
            None => {
                if fence_run >= 3 && matches!(fence_char, Some('`') | Some('~')) {
                    fence = fence_char.map(|ch| (ch, fence_run));
                    continue;
                }
            }
        }
        let hashes = trimmed.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes)
            && trimmed[hashes..].starts_with([' ', '\t'])
            && !trimmed[hashes..].trim().is_empty()
        {
            current_heading_level = hashes as u8;
            push(
                &mut flat,
                hashes as u8,
                MapNode {
                    label: clean_label(&trimmed[hashes..]),
                    kind: NodeKind::Heading,
                    level: hashes as u8,
                    children: Vec::new(),
                },
            );
            continue;
        }
        if include_links {
            for target in wikilinks_on(line) {
                // Dedupe within the current section: the same link
                // twice under one heading is one child.
                let level = current_heading_level + 1;
                let duplicate = flat.iter().rev().take_while(|f| f.level >= level).any(|f| {
                    f.level == level && f.node.kind == NodeKind::Link && f.node.label == target
                });
                if !duplicate {
                    push(
                        &mut flat,
                        level,
                        MapNode {
                            label: target,
                            kind: NodeKind::Link,
                            level: 0,
                            children: Vec::new(),
                        },
                    );
                }
            }
        }
    }

    // Nest the flat list: each node becomes a child of the nearest
    // preceding node with a smaller level (the root is level 0).
    let mut root = MapNode {
        label: title.to_string(),
        kind: NodeKind::Root,
        level: 0,
        children: Vec::new(),
    };
    // Stack of (level, node) still open for children.
    let mut stack: Vec<(u8, MapNode)> = Vec::new();
    for item in flat {
        while stack.last().is_some_and(|(level, _)| *level >= item.level) {
            if let Some((_, finished)) = stack.pop() {
                attach(&mut stack, &mut root, finished);
            }
        }
        stack.push((item.level, item.node));
    }
    while let Some((_, finished)) = stack.pop() {
        attach(&mut stack, &mut root, finished);
    }
    // A leading H1 that repeats the note title is the root, not a
    // child of itself: promote its children into the root.
    if let Some(at) = root.children.iter().position(|node| {
        node.kind == NodeKind::Heading && node.level == 1 && node.label.eq_ignore_ascii_case(title)
    }) && root
        .children
        .iter()
        .take(at)
        .all(|node| node.kind == NodeKind::Link)
    {
        let title_heading = root.children.remove(at);
        for (offset, child) in title_heading.children.into_iter().enumerate() {
            root.children.insert(at + offset, child);
        }
    }
    (root, dropped)
}

fn attach(stack: &mut [(u8, MapNode)], root: &mut MapNode, node: MapNode) {
    match stack.last_mut() {
        Some((_, parent)) => parent.children.push(node),
        None => root.children.push(node),
    }
}

/// One laid-out node: centre position in layout units.
#[derive(Clone, Debug)]
pub(crate) struct Placed {
    pub(crate) label: String,
    pub(crate) kind: NodeKind,
    pub(crate) x: f32,
    pub(crate) y: f32,
    /// Index of the parent in the placed list.
    pub(crate) parent: Option<usize>,
}

/// Tidy layout: leaves take consecutive rows, parents centre on
/// their first/last child.
pub(crate) fn layout(root: &MapNode) -> Vec<Placed> {
    fn walk(
        node: &MapNode,
        depth: usize,
        parent: Option<usize>,
        next_row: &mut f32,
        placed: &mut Vec<Placed>,
    ) -> usize {
        let index = placed.len();
        placed.push(Placed {
            label: node.label.clone(),
            kind: node.kind,
            x: depth as f32 * (NODE_W + GAP_X),
            y: 0.0,
            parent,
        });
        if node.children.is_empty() {
            let y = *next_row;
            *next_row += NODE_H + GAP_Y;
            if let Some(slot) = placed.get_mut(index) {
                slot.y = y;
            }
        } else {
            let mut first_y = None;
            let mut last_y = 0.0;
            for child in &node.children {
                let child_index = walk(child, depth + 1, Some(index), next_row, placed);
                if let Some(child_placed) = placed.get(child_index) {
                    if first_y.is_none() {
                        first_y = Some(child_placed.y);
                    }
                    last_y = child_placed.y;
                }
            }
            let y = (first_y.unwrap_or(0.0) + last_y) / 2.0;
            if let Some(slot) = placed.get_mut(index) {
                slot.y = y;
            }
        }
        index
    }
    let mut placed = Vec::with_capacity(root.count());
    let mut next_row = 0.0;
    walk(root, 0, None, &mut next_row, &mut placed);
    placed
}

fn escape_xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

/// The laid-out map as standalone SVG on a paper palette.
pub(crate) fn to_svg(placed: &[Placed]) -> String {
    let pad = 24.0;
    let width = placed
        .iter()
        .map(|node| node.x + NODE_W)
        .fold(0.0f32, f32::max)
        + pad * 2.0;
    let height = placed
        .iter()
        .map(|node| node.y + NODE_H)
        .fold(0.0f32, f32::max)
        + pad * 2.0;
    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width:.0}\" height=\"{height:.0}\" \
         viewBox=\"0 0 {width:.0} {height:.0}\" font-family=\"sans-serif\" role=\"img\">\
         <rect width=\"{width:.0}\" height=\"{height:.0}\" fill=\"#ffffff\"/>"
    );
    for node in placed {
        if let Some(parent) = node.parent.and_then(|index| placed.get(index)) {
            let (x1, y1) = (pad + parent.x + NODE_W, pad + parent.y + NODE_H / 2.0);
            let (x2, y2) = (pad + node.x, pad + node.y + NODE_H / 2.0);
            let mid = (x1 + x2) / 2.0;
            svg.push_str(&format!(
                "<path d=\"M {x1:.1} {y1:.1} C {mid:.1} {y1:.1}, {mid:.1} {y2:.1}, {x2:.1} {y2:.1}\" \
                 fill=\"none\" stroke=\"#b6bcc4\" stroke-width=\"1.5\"/>"
            ));
        }
    }
    for node in placed {
        let (fill, stroke, text) = match node.kind {
            NodeKind::Root => ("#7c5cff", "#7c5cff", "#ffffff"),
            NodeKind::Heading => ("#f2f3f7", "#d4d8e0", "#1a1a1a"),
            NodeKind::Link => ("#ffffff", "#b9a8ff", "#5b3df0"),
        };
        let label: String = node.label.chars().take(34).collect();
        svg.push_str(&format!(
            "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{NODE_W:.0}\" height=\"{NODE_H:.0}\" rx=\"8\" \
             fill=\"{fill}\" stroke=\"{stroke}\"/>\
             <text x=\"{:.1}\" y=\"{:.1}\" font-size=\"13\" fill=\"{text}\">{}</text>",
            pad + node.x,
            pad + node.y,
            pad + node.x + 12.0,
            pad + node.y + NODE_H / 2.0 + 4.5,
            escape_xml(&label)
        ));
    }
    svg.push_str("</svg>");
    svg
}

/// Rasterise an SVG to PNG bytes at `scale`× (mind-map export).
pub(crate) fn svg_to_png(svg: &str, scale: f32) -> Option<Vec<u8>> {
    let tree = usvg::Tree::from_data(
        svg.as_bytes(),
        &usvg::Options::default(),
        &usvg::Resolvers::default(),
    )
    .ok()?;
    let size = tree.size().to_int_size().scale_by(scale)?;
    // Bound the raster: a 600-node map at 2× is already large.
    if size.width() > 16000 || size.height() > 16000 {
        return None;
    }
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size.width(), size.height())?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    pixmap.encode_png().ok()
}

// ---- state + paint ---------------------------------------------------------

pub(crate) struct MindMapState {
    pub(crate) note: usize,
    pub(crate) title: String,
    pub(crate) placed: Vec<Placed>,
    pub(crate) dropped: usize,
    pub(crate) zoom: f32,
    pub(crate) pan: (f32, f32),
    pub(crate) drag: Option<(Point<Pixels>, (f32, f32), bool)>,
    /// Set when a pan drag ends, so the click that follows it does
    /// not also jump to the node under the cursor.
    pub(crate) suppress_click: bool,
    pub(crate) bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub(crate) focus: FocusHandle,
    pub(crate) focus_next: bool,
    /// Fit on the first frame that knows the pane size.
    pub(crate) fit_next: bool,
}

impl MindMapState {
    pub(crate) fn new(
        note: usize,
        title: String,
        placed: Vec<Placed>,
        dropped: usize,
        cx: &mut Context<NotesApp>,
    ) -> Self {
        Self {
            note,
            title,
            placed,
            dropped,
            zoom: 1.0,
            pan: (24.0, 24.0),
            drag: None,
            suppress_click: false,
            bounds: Rc::new(Cell::new(None)),
            focus: cx.focus_handle(),
            focus_next: true,
            fit_next: true,
        }
    }

    fn content_size(&self) -> (f32, f32) {
        let width = self
            .placed
            .iter()
            .map(|node| node.x + NODE_W)
            .fold(0.0f32, f32::max);
        let height = self
            .placed
            .iter()
            .map(|node| node.y + NODE_H)
            .fold(0.0f32, f32::max);
        (width.max(1.0), height.max(1.0))
    }

    pub(crate) fn fit(&mut self) {
        let Some(bounds) = self.bounds.get() else {
            self.zoom = 1.0;
            self.pan = (24.0, 24.0);
            return;
        };
        let (content_w, content_h) = self.content_size();
        let view_w = f32::from(bounds.size.width);
        let view_h = f32::from(bounds.size.height);
        self.zoom = ((view_w - 48.0) / content_w)
            .min((view_h - 48.0) / content_h)
            .clamp(0.08, 1.15);
        self.pan = (
            (view_w - content_w * self.zoom) / 2.0,
            (view_h - content_h * self.zoom) / 2.0,
        );
    }

    pub(crate) fn zoom_at(&mut self, position: Point<Pixels>, factor: f32) {
        let new_zoom = (self.zoom * factor).clamp(0.08, 5.0);
        if let Some(bounds) = self.bounds.get() {
            let cursor = (
                f32::from(position.x) - f32::from(bounds.origin.x),
                f32::from(position.y) - f32::from(bounds.origin.y),
            );
            let layout = (
                (cursor.0 - self.pan.0) / self.zoom,
                (cursor.1 - self.pan.1) / self.zoom,
            );
            self.zoom = new_zoom;
            self.pan = (
                cursor.0 - layout.0 * self.zoom,
                cursor.1 - layout.1 * self.zoom,
            );
        } else {
            self.zoom = new_zoom;
        }
    }

    fn screen(&self, node: &Placed) -> (f32, f32) {
        (
            self.pan.0 + node.x * self.zoom,
            self.pan.1 + node.y * self.zoom,
        )
    }
}

pub(crate) fn render(
    app: &NotesApp,
    theme: &Theme,
    _window: &mut Window,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let Some(state) = app.mindmap_state() else {
        return gpui::div().into_any_element();
    };
    let painter = app.painter();
    let links_on = app.visual_settings().mindmap_links;

    let header = stack::row()
        .flex_none()
        .items_center()
        .gap(px(theme::layout::space_6()))
        .px(px(theme::layout::space_12()))
        .py(px(theme::layout::space_8()))
        .border_b_1()
        .border_color(theme.border_faint)
        .child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_BODY)
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text)
                .child(format!("Mind map — {}", state.title)),
        )
        .child(crate::shell::spacer())
        .child(
            visual::chip(theme, "mindmap-links", "Wikilinks", links_on)
                .on_click(cx.listener(|this, _, _, cx| this.mindmap_toggle_links(cx))),
        )
        .child(
            visual::chip(theme, "mindmap-fit", "Fit", false)
                .on_click(cx.listener(|this, _, _, cx| this.mindmap_fit(cx))),
        )
        .child(
            visual::chip(theme, "mindmap-export-svg", "Export SVG", false)
                .on_click(cx.listener(|this, _, _, cx| this.mindmap_export(false, cx))),
        )
        .child(
            visual::chip(theme, "mindmap-export-png", "Export PNG", false)
                .on_click(cx.listener(|this, _, _, cx| this.mindmap_export(true, cx))),
        )
        .child(
            crate::shell::icon(theme, painter, "mindmap-close", glyph::X, false)
                .id("mindmap-close")
                .tooltip(|window, cx| Tooltip::text("Close mind map (Esc)", window, cx))
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.mindmap_close(cx);
                })),
        );

    let headings = state
        .placed
        .iter()
        .filter(|node| node.kind == NodeKind::Heading)
        .count();
    let links = state
        .placed
        .iter()
        .filter(|node| node.kind == NodeKind::Link)
        .count();
    let mut footer_text = format!(
        "{headings} headings · {links} wikilinks · drag to pan · scroll to zoom · \
         click a heading to jump to it"
    );
    if state.dropped > 0 {
        footer_text.push_str(&format!(
            " · {} nodes past the {MAX_NODES}-node cap not shown",
            state.dropped
        ));
    }
    if headings == 0 {
        footer_text =
            "No headings yet — add # headings to the note and they become the map.".to_string();
    }
    let footer = gpui::div()
        .flex_none()
        .px(px(theme::layout::space_12()))
        .py(px(theme::layout::space_6()))
        .border_t_1()
        .border_color(theme.border_faint)
        .child(crate::shell::text(
            theme::TextStyle::Callout,
            theme.text_muted,
            footer_text,
        ));

    // Edges on one canvas under the node cards.
    let edges: Vec<((f32, f32), (f32, f32))> = state
        .placed
        .iter()
        .filter_map(|node| {
            let parent = state.placed.get(node.parent?)?;
            let (px_, py_) = state.screen(parent);
            let (nx, ny) = state.screen(node);
            Some((
                (px_ + NODE_W * state.zoom, py_ + NODE_H * state.zoom / 2.0),
                (nx, ny + NODE_H * state.zoom / 2.0),
            ))
        })
        .collect();
    let edge_color = theme.border_strong.opacity(0.65);
    let bounds_cell = state.bounds.clone();
    let edge_canvas = gpui::canvas(
        move |bounds, _, _| bounds_cell.set(Some(bounds)),
        move |bounds, _, window, _cx| {
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);
            for ((x1, y1), (x2, y2)) in &edges {
                let mid = (x1 + x2) / 2.0;
                let mut path = gpui::PathBuilder::stroke(px(theme::layout::LENGTH_1_5));
                path.move_to(gpui::point(px(ox + x1), px(oy + y1)));
                path.curve_to(
                    gpui::point(px(ox + x2), px(oy + y2)),
                    gpui::point(px(ox + mid), px(oy + y1)),
                );
                if let Ok(path) = path.build() {
                    window.paint_path(path, edge_color);
                }
            }
        },
    )
    .absolute()
    .inset_0()
    .size_full();

    let zoom = state.zoom;
    let font_size = (13.0 * zoom).clamp(8.0, 15.0);
    let mut body = gpui::div()
        .id("mindmap-body")
        .flex_1()
        .min_h_0()
        .min_w_0()
        .relative()
        .overflow_hidden()
        .font_family(theme.font_sans.clone())
        .key_context(MINDMAP_CONTEXT)
        .track_focus(&state.focus)
        .cursor(if state.drag.is_some() {
            gpui::CursorStyle::ClosedHand
        } else {
            gpui::CursorStyle::OpenHand
        })
        .on_action(cx.listener(|this, _: &MindMapFit, _, cx| this.mindmap_fit(cx)))
        .on_action(cx.listener(|this, _: &MindMapZoomIn, _, cx| this.mindmap_zoom_step(1.2, cx)))
        .on_action(
            cx.listener(|this, _: &MindMapZoomOut, _, cx| this.mindmap_zoom_step(1.0 / 1.2, cx)),
        )
        .on_action(cx.listener(|this, _: &MindMapClose, _, cx| this.mindmap_close(cx)))
        .on_scroll(cx.listener(|this, event: &gpui::ScrollEvent, _, cx| {
            cx.stop_propagation();
            let delta = event.delta.pixel_delta(px(theme::layout::LENGTH_16));
            let y: f32 = delta.y.into();
            if y != 0.0 {
                this.mindmap_zoom_at(event.position, if y > 0.0 { 1.1 } else { 1.0 / 1.1 }, cx);
            }
        }))
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                this.mindmap_drag_start(event.position, cx);
            }),
        )
        .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
            if event.dragging() {
                this.mindmap_drag_move(event.position, cx);
            }
        }))
        .on_mouse_up(
            gpui::MouseButton::Left,
            cx.listener(|this, _, _, cx| this.mindmap_drag_end(cx)),
        )
        .on_mouse_up_out(
            gpui::MouseButton::Left,
            cx.listener(|this, _, _, cx| this.mindmap_drag_end(cx)),
        )
        .child(edge_canvas);

    for (index, node) in state.placed.iter().enumerate() {
        let (x, y) = state.screen(node);
        let (bg, fg, border) = match node.kind {
            NodeKind::Root => (theme.accent_strong, theme.on_accent, theme.accent_strong),
            NodeKind::Heading => (theme.surface_card, theme.text, theme.border),
            NodeKind::Link => (
                theme.surface_raised,
                theme.accent_strong,
                theme.accent.opacity(0.5),
            ),
        };
        let label = node.label.clone();
        let kind = node.kind;
        body = body.child(
            gpui::div()
                .id(gpui::SharedString::from(format!("mindmap-node-{index}")))
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(NODE_W * zoom))
                .h(px(NODE_H * zoom))
                .flex()
                .items_center()
                .px(px(10.0 * zoom.max(0.6)))
                .rounded(px(theme::corner::radius(8.0)))
                .border_1()
                .border_color(border)
                .bg(bg)
                .text_size(px(font_size))
                .font_weight(if kind == NodeKind::Root {
                    gpui::FontWeight::SEMIBOLD
                } else {
                    gpui::FontWeight::NORMAL
                })
                .text_color(fg)
                .overflow_hidden()
                .text_ellipsis()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.mindmap_node_click(kind, &label, window, cx);
                }))
                .child(node.label.clone()),
        );
    }

    crate::shell::page(theme)
        .child(header)
        .child(body)
        .child(footer)
        .into_any_element()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const BODY: &str = "Intro [[Alpha]] and [[Beta|B]].\n\n# First\n\nSee [[Gamma]].\nAgain [[Gamma]].\n\n## Nested\n\n### Deep jump\n\n# Second\n\n```\n# not a heading\n[[Nope]]\n```\n";

    #[test]
    fn heading_tree_nests_by_level() {
        let (root, dropped) = build_tree("Note", BODY, false);
        assert_eq!(dropped, 0);
        assert_eq!(root.label, "Note");
        let titles: Vec<&str> = root.children.iter().map(|n| n.label.as_str()).collect();
        assert_eq!(titles, ["First", "Second"]);
        assert_eq!(root.children[0].children[0].label, "Nested");
        assert_eq!(root.children[0].children[0].children[0].label, "Deep jump");
    }

    #[test]
    fn title_h1_promotes_into_root() {
        let (root, _) = build_tree(
            "Roadmap",
            "[[Vision]]\n\n# Roadmap\n\n## Alpha\n\n## Beta\n",
            true,
        );
        let labels: Vec<&str> = root.children.iter().map(|n| n.label.as_str()).collect();
        assert_eq!(labels, ["Vision", "Alpha", "Beta"]);
    }

    #[test]
    fn wikilink_children_attach_and_dedupe() {
        let (root, _) = build_tree("Note", BODY, true);
        let root_links: Vec<&str> = root
            .children
            .iter()
            .filter(|n| n.kind == NodeKind::Link)
            .map(|n| n.label.as_str())
            .collect();
        assert_eq!(root_links, ["Alpha", "Beta"]);
        let first = root
            .children
            .iter()
            .find(|n| n.label == "First")
            .expect("First heading");
        let first_links: Vec<&str> = first
            .children
            .iter()
            .filter(|n| n.kind == NodeKind::Link)
            .map(|n| n.label.as_str())
            .collect();
        assert_eq!(first_links, ["Gamma"]);
    }

    #[test]
    fn layout_rows_do_not_overlap_and_parents_centre() {
        let (root, _) = build_tree("Note", BODY, true);
        let placed = layout(&root);
        assert_eq!(placed.len(), root.count());
        // Leaves (no children in placed terms) occupy distinct rows.
        let parents: std::collections::HashSet<usize> =
            placed.iter().filter_map(|node| node.parent).collect();
        let mut leaf_rows: Vec<f32> = placed
            .iter()
            .enumerate()
            .filter(|(index, _)| !parents.contains(index))
            .map(|(_, node)| node.y)
            .collect();
        leaf_rows.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        for pair in leaf_rows.windows(2) {
            assert!(pair[1] - pair[0] >= NODE_H, "leaf rows overlap: {pair:?}");
        }
        // Depth drives x monotonically along any root path.
        for node in &placed {
            if let Some(parent) = node.parent.and_then(|index| placed.get(index)) {
                assert!(node.x > parent.x);
            }
        }
    }

    #[test]
    fn svg_and_png_export() {
        let (root, _) = build_tree("Note & <Co>", BODY, true);
        let placed = layout(&root);
        let svg = to_svg(&placed);
        assert!(svg.starts_with("<svg"));
        assert!(svg.contains("Note &amp; &lt;Co&gt;"));
        let png = svg_to_png(&svg, 1.0).expect("png");
        assert_eq!(&png[..4], b"\x89PNG");
    }
}
