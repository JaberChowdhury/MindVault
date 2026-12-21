//! The graph pane: global and local link graphs over the vault index.
//!
//! Rendering is one canvas: edges as stroked paths, nodes as circles
//! sized by degree, labels shaped and painted directly. That keeps a
//! 500-node graph to a single element instead of 500 divs, and lets
//! pan/zoom/hover be plain hit-testing against the layout positions
//! (see [`crate::graph`]). The simulation settles animated — the app
//! steps it a few iterations per frame — then the pane is static
//! until something changes it.
//!
//! Interactions: drag to pan, scroll to zoom (toward the cursor),
//! hover a node to highlight it and its neighbours, click a node to
//! open that note. The header switches global/local, sets local
//! depth (1–2), filters by title/path text, and toggles orphans.

use std::cell::Cell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    AnyElement, BorderStyle, Bounds, Context, Pixels, Point, SharedString, TextRun, Window,
    prelude::*, px,
};
use theme::{TextStyle, Theme};
use ui::icons::glyph;
use ui::stack;
use ui::tooltip::Tooltip;
use ui::widgets::Content as _;

use crate::app::NotesApp;
use crate::graph::{Graph, Simulation, WORLD};
use crate::shell;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GraphMode {
    Global,
    Local,
}

/// Everything the graph pane remembers between frames. Owned by
/// `NotesApp`; rebuilt (graph + simulation) whenever the mode, depth,
/// filter or underlying index changes.
pub(crate) struct GraphState {
    pub(crate) mode: GraphMode,
    /// Centre note for the local graph, by path (indices shift).
    pub(crate) center: Option<PathBuf>,
    /// Local-graph depth: 1 or 2.
    pub(crate) depth: usize,
    pub(crate) show_orphans: bool,
    pub(crate) query: String,
    /// The graph actually drawn: mode/filter/cap already applied.
    pub(crate) graph: Graph,
    pub(crate) sim: Simulation,
    /// Index of the centre node within `graph`, when local.
    pub(crate) center_index: Option<usize>,
    /// Nodes hidden by the node cap (0 when everything fits).
    pub(crate) hidden_by_cap: usize,
    pub(crate) hovered: Option<usize>,
    pub(crate) zoom: f32,
    /// Pan offset in screen pixels from the pane centre.
    pub(crate) pan: (f32, f32),
    pub(crate) drag: Option<Drag>,
    /// Last painted canvas bounds, recorded in prepaint so mouse
    /// handlers can hit-test in screen coordinates.
    pub(crate) bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Bumped on every rebuild so a stale settle loop exits.
    pub(crate) generation: u64,
}

#[derive(Clone, Copy)]
pub(crate) struct Drag {
    pub(crate) from: Point<Pixels>,
    pub(crate) pan: (f32, f32),
    pub(crate) moved: bool,
    pub(crate) node: Option<usize>,
}

impl GraphState {
    pub(crate) fn new(mode: GraphMode, center: Option<PathBuf>) -> Self {
        Self {
            mode,
            center,
            depth: 1,
            show_orphans: true,
            query: String::new(),
            graph: Graph::default(),
            sim: Simulation::new(&Graph::default(), None),
            center_index: None,
            hidden_by_cap: 0,
            hovered: None,
            zoom: 1.0,
            pan: (0.0, 0.0),
            drag: None,
            bounds: Rc::new(Cell::new(None)),
            generation: 0,
        }
    }

    /// Screen position of a layout point within `bounds`.
    fn screen(&self, bounds: Bounds<Pixels>, pos: (f32, f32)) -> (f32, f32) {
        let scale = self.scale(bounds);
        (
            f32::from(bounds.origin.x)
                + f32::from(bounds.size.width) / 2.0
                + self.pan.0
                + pos.0 * scale,
            f32::from(bounds.origin.y)
                + f32::from(bounds.size.height) / 2.0
                + self.pan.1
                + pos.1 * scale,
        )
    }

    fn scale(&self, bounds: Bounds<Pixels>) -> f32 {
        let fit = f32::from(bounds.size.width).min(f32::from(bounds.size.height)) / WORLD;
        (fit * self.zoom).max(0.01)
    }

    /// Node radius in screen pixels: grows with degree, gently with zoom.
    fn radius(&self, degree: usize) -> f32 {
        let base = (3.5 + 2.0 * (degree as f32).sqrt()).min(13.0);
        base * self.zoom.sqrt().clamp(0.7, 1.6)
    }

    /// The node under a screen position, if any (nearest within its
    /// radius plus a small grab margin).
    pub(crate) fn hit_test(&self, position: Point<Pixels>) -> Option<usize> {
        let bounds = self.bounds.get()?;
        let (px_, py_) = (f32::from(position.x), f32::from(position.y));
        let mut best: Option<(usize, f32)> = None;
        for (i, node) in self.graph.nodes.iter().enumerate() {
            let Some(&pos) = self.sim.positions().get(i) else {
                continue;
            };
            let (sx, sy) = self.screen(bounds, pos);
            let dist = ((px_ - sx).powi(2) + (py_ - sy).powi(2)).sqrt();
            let grab = self.radius(node.degree) + 5.0;
            if dist <= grab && best.is_none_or(|(_, d)| dist < d) {
                best = Some((i, dist));
            }
        }
        best.map(|(i, _)| i)
    }

    /// Zoom by `factor`, keeping the layout point under `position`
    /// fixed on screen.
    pub(crate) fn zoom_at(&mut self, position: Point<Pixels>, factor: f32) {
        let new_zoom = (self.zoom * factor).clamp(0.15, 5.0);
        if let Some(bounds) = self.bounds.get() {
            let center = (
                f32::from(bounds.origin.x) + f32::from(bounds.size.width) / 2.0,
                f32::from(bounds.origin.y) + f32::from(bounds.size.height) / 2.0,
            );
            let old_scale = self.scale(bounds);
            let layout = (
                (f32::from(position.x) - center.0 - self.pan.0) / old_scale,
                (f32::from(position.y) - center.1 - self.pan.1) / old_scale,
            );
            self.zoom = new_zoom;
            let new_scale = self.scale(bounds);
            self.pan = (
                f32::from(position.x) - center.0 - layout.0 * new_scale,
                f32::from(position.y) - center.1 - layout.1 * new_scale,
            );
        } else {
            self.zoom = new_zoom;
        }
    }

    /// Frame the whole graph: zoom/pan so the layout bounding box
    /// fits the pane with padding.
    pub(crate) fn fit(&mut self) {
        let Some(bounds) = self.bounds.get() else {
            self.zoom = 1.0;
            self.pan = (0.0, 0.0);
            return;
        };
        let positions = self.sim.positions();
        if positions.is_empty() {
            self.zoom = 1.0;
            self.pan = (0.0, 0.0);
            return;
        }
        let (mut min_x, mut min_y) = (f32::MAX, f32::MAX);
        let (mut max_x, mut max_y) = (f32::MIN, f32::MIN);
        for &(x, y) in positions {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
        let (w, h) = (
            f32::from(bounds.size.width).max(1.0),
            f32::from(bounds.size.height).max(1.0),
        );
        let fit = w.min(h) / WORLD;
        let span_x = (max_x - min_x).max(1.0);
        let span_y = (max_y - min_y).max(1.0);
        let wanted = ((w - 80.0) / span_x).min((h - 80.0) / span_y);
        self.zoom = (wanted / fit).clamp(0.15, 4.0);
        let scale = fit * self.zoom;
        self.pan = (
            -(min_x + max_x) / 2.0 * scale,
            -(min_y + max_y) / 2.0 * scale,
        );
    }
}

/// One node as the canvas paints it (snapshot taken in render).
struct PaintNode {
    pos: (f32, f32),
    radius: f32,
    fill: gpui::Hsla,
    ring: Option<gpui::Hsla>,
    label: Option<(SharedString, gpui::Hsla)>,
}

struct PaintEdge {
    from: (f32, f32),
    to: (f32, f32),
    color: gpui::Hsla,
    width: f32,
}

pub(crate) fn render(
    app: &NotesApp,
    theme: &Theme,
    _window: &mut Window,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let Some(state) = app.graph_state() else {
        return gpui::div().into_any_element();
    };
    let header = render_header(app, state, theme, cx);
    let body = render_body(app, state, theme, cx);
    let footer = render_footer(app, state, theme);

    shell::page(theme)
        .child(header)
        .child(body)
        .child(footer)
        .into_any_element()
}

fn chip(
    theme: &Theme,
    id: &'static str,
    label: impl Into<SharedString>,
    active: bool,
) -> gpui::Stateful<gpui::Div> {
    // Colours copied out first: the hover closure must be 'static.
    let bg = if active {
        theme.accent_strong
    } else {
        theme.surface_raised
    };
    let fg = if active {
        theme.on_accent
    } else {
        theme.text_muted
    };
    let hover_bg = if active {
        theme.accent_strong
    } else {
        theme.element_hover
    };
    gpui::div()
        .id(id)
        .px(px(10.0))
        .py(px(5.0))
        .rounded(px(6.0))
        .text_size(px(11.0))
        .cursor_pointer()
        .bg(bg)
        .text_color(fg)
        .hover(move |s| s.bg(hover_bg))
        .child(label.into())
}

fn render_header(
    app: &NotesApp,
    state: &GraphState,
    theme: &Theme,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let title = match state.mode {
        GraphMode::Global => "Graph".to_string(),
        GraphMode::Local => match state
            .center_index
            .and_then(|i| state.graph.nodes.get(i))
            .map(|n| n.title.clone())
            .or_else(|| {
                state.center.as_ref().and_then(|path| {
                    path.file_stem()
                        .and_then(|s| s.to_str())
                        .map(str::to_string)
                })
            }) {
            Some(title) => format!("Local graph — {title}"),
            None => "Local graph".to_string(),
        },
    };
    let painter = app.painter();
    let local = state.mode == GraphMode::Local;

    let mut row = stack::row()
        .flex_none()
        .items_center()
        .gap(px(6.0))
        .px(px(12.0))
        .py(px(8.0))
        .border_b_1()
        .border_color(theme.border_faint)
        .child(
            gpui::div()
                .text_size(px(13.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text)
                .child(title),
        )
        .child(
            chip(theme, "graph-mode-global", "Global", !local)
                .on_click(cx.listener(|this, _, _, cx| this.graph_set_mode(GraphMode::Global, cx))),
        )
        .child(
            chip(theme, "graph-mode-local", "Local", local)
                .on_click(cx.listener(|this, _, _, cx| this.graph_set_mode(GraphMode::Local, cx))),
        );

    if local {
        row = row
            .child(
                gpui::div()
                    .text_size(px(11.0))
                    .text_color(theme.text_muted)
                    .child("Depth"),
            )
            .child(
                chip(theme, "graph-depth-1", "1", state.depth == 1)
                    .on_click(cx.listener(|this, _, _, cx| this.graph_set_depth(1, cx))),
            )
            .child(
                chip(theme, "graph-depth-2", "2", state.depth == 2)
                    .on_click(cx.listener(|this, _, _, cx| this.graph_set_depth(2, cx))),
            );
    }

    row.child(shell::spacer())
        .child(
            gpui::div()
                .w(px(190.0))
                .flex_none()
                .child(app.graph_filter_field().clone()),
        )
        .child(
            chip(theme, "graph-orphans", "Orphans", state.show_orphans)
                .on_click(cx.listener(|this, _, _, cx| this.graph_toggle_orphans(cx))),
        )
        .child(
            chip(theme, "graph-fit", "Fit", false)
                .on_click(cx.listener(|this, _, _, cx| this.graph_fit(cx))),
        )
        .child(
            chip(theme, "graph-refresh", "Refresh", false)
                .on_click(cx.listener(|this, _, _, cx| this.graph_refresh(cx))),
        )
        .child(
            shell::icon(theme, painter, "graph-close", glyph::X, false)
                .id("graph-close")
                .tooltip(|window, cx| Tooltip::text("Close graph", window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.graph_close(cx))),
        )
        .into_any_element()
}

fn render_footer(app: &NotesApp, state: &GraphState, theme: &Theme) -> AnyElement {
    let graph = &state.graph;
    let mut parts: Vec<String> = Vec::new();
    if app.is_index_building() {
        parts.push("Indexing vault…".to_string());
    }
    parts.push(format!(
        "{} of {} notes",
        graph.nodes.len(),
        graph.total_notes
    ));
    parts.push(format!("{} links", graph.edges.len()));
    if graph.unresolved > 0 {
        parts.push(format!("{} unresolved", graph.unresolved));
    }
    if state.hidden_by_cap > 0 {
        parts.push(format!(
            "{} hidden by the {}-note cap (highest-degree notes shown)",
            state.hidden_by_cap,
            crate::graph::MAX_GRAPH_NODES
        ));
    }
    if let Some(hovered) = state.hovered.and_then(|i| graph.nodes.get(i)) {
        parts.push(format!(
            "{} — {} link{}",
            hovered.title,
            hovered.degree,
            if hovered.degree == 1 { "" } else { "s" }
        ));
    } else {
        parts.push("Drag to pan · scroll to zoom · click a note to open it".to_string());
    }

    gpui::div()
        .flex_none()
        .px(px(12.0))
        .py(px(6.0))
        .border_t_1()
        .border_color(theme.border_faint)
        .child(shell::text(
            TextStyle::Callout,
            theme.text_muted,
            parts.join("  ·  "),
        ))
        .into_any_element()
}

fn render_body(
    app: &NotesApp,
    state: &GraphState,
    theme: &Theme,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    if app.vault_path().is_none() {
        return empty(
            theme,
            "No vault open",
            "Open a vault folder to see how its notes link together.",
        );
    }
    if state.graph.is_empty() {
        let (title, copy) = if app.is_index_building() {
            (
                "Indexing vault…",
                "The graph appears once the vault index is built.",
            )
        } else if !state.query.trim().is_empty() {
            (
                "No matching notes",
                "No note title or path matches the filter.",
            )
        } else if state.mode == GraphMode::Local {
            (
                "No local graph",
                "Open a note first, then switch to the local graph.",
            )
        } else {
            ("No notes yet", "This vault has no markdown notes to graph.")
        };
        return empty(theme, title, copy);
    }

    let graph = &state.graph;
    let hovered = state.hovered.filter(|&i| i < graph.nodes.len());
    let neighbours: HashSet<usize> = hovered
        .map(|i| graph.neighbours(i).iter().copied().collect())
        .unwrap_or_default();
    let show_all_labels = graph.nodes.len() <= 120;

    let edges: Vec<PaintEdge> = graph
        .edges
        .iter()
        .filter_map(|&(a, b)| {
            let from = *state.sim.positions().get(a)?;
            let to = *state.sim.positions().get(b)?;
            let highlighted = hovered.is_some_and(|h| h == a || h == b);
            let (color, width) = if highlighted {
                (theme.accent.opacity(0.9), 1.6)
            } else if hovered.is_some() {
                (theme.border_strong.opacity(0.10), 1.0)
            } else {
                (theme.border_strong.opacity(0.45), 1.0)
            };
            Some(PaintEdge {
                from,
                to,
                color,
                width,
            })
        })
        .collect();

    let nodes: Vec<PaintNode> = graph
        .nodes
        .iter()
        .enumerate()
        .filter_map(|(i, node)| {
            let pos = *state.sim.positions().get(i)?;
            let is_hovered = hovered == Some(i);
            let is_neighbour = neighbours.contains(&i);
            let is_center = state.center_index == Some(i);
            let dimmed = hovered.is_some() && !is_hovered && !is_neighbour;
            let fill = if is_hovered || is_center {
                theme.accent_strong
            } else if is_neighbour {
                theme.accent
            } else if node.degree == 0 {
                theme.text_faint
            } else {
                theme.text_muted
            };
            let fill = if dimmed { fill.opacity(0.25) } else { fill };
            let ring = if is_center || is_hovered {
                Some(theme.text.opacity(0.8))
            } else {
                None
            };
            let labelled = show_all_labels
                || is_hovered
                || is_neighbour
                || is_center
                || node.degree >= 6
                || state.zoom >= 1.8;
            let label = labelled.then(|| {
                let title: String = node.title.chars().take(28).collect();
                let color = if is_hovered || is_center {
                    theme.text
                } else if dimmed {
                    theme.text_faint.opacity(0.4)
                } else {
                    theme.text_muted
                };
                (SharedString::from(title), color)
            });
            Some(PaintNode {
                pos,
                radius: state.radius(node.degree),
                fill,
                ring,
                label,
            })
        })
        .collect();

    let bounds_cell = state.bounds.clone();
    let zoom = state.zoom;
    let pan = state.pan;
    let dragging = state.drag.is_some_and(|drag| drag.moved);

    let canvas = gpui::canvas(
        move |bounds, _, _| bounds_cell.set(Some(bounds)),
        move |bounds, _, window, cx| {
            let scale = (f32::from(bounds.size.width).min(f32::from(bounds.size.height)) / WORLD
                * zoom)
                .max(0.01);
            let to_screen = |pos: (f32, f32)| {
                (
                    f32::from(bounds.origin.x)
                        + f32::from(bounds.size.width) / 2.0
                        + pan.0
                        + pos.0 * scale,
                    f32::from(bounds.origin.y)
                        + f32::from(bounds.size.height) / 2.0
                        + pan.1
                        + pos.1 * scale,
                )
            };

            for edge in &edges {
                let (x1, y1) = to_screen(edge.from);
                let (x2, y2) = to_screen(edge.to);
                let mut path = gpui::PathBuilder::stroke(px(edge.width));
                path.move_to(gpui::point(px(x1), px(y1)));
                path.line_to(gpui::point(px(x2), px(y2)));
                if let Ok(path) = path.build() {
                    window.paint_path(path, edge.color);
                }
            }

            let font = window.text_style().font();
            for node in &nodes {
                let (x, y) = to_screen(node.pos);
                let r = node.radius;
                window.paint_quad(gpui::quad(
                    Bounds {
                        origin: gpui::point(px(x - r), px(y - r)),
                        size: gpui::size(px(r * 2.0), px(r * 2.0)),
                    },
                    px(r),
                    node.fill,
                    px(if node.ring.is_some() { 1.5 } else { 0.0 }),
                    node.ring.unwrap_or_else(gpui::transparent_black),
                    BorderStyle::default(),
                ));
                if let Some((label, color)) = &node.label {
                    let run = TextRun {
                        len: label.len(),
                        font: font.clone(),
                        color: *color,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    if let Ok(lines) = window.text_system().shape_text(
                        label.clone(),
                        px(11.0),
                        &[run],
                        None,
                        None,
                    ) && let Some(line) = lines.first()
                    {
                        let width = f32::from(line.width());
                        let _ = line.paint(
                            gpui::point(px(x - width / 2.0), px(y + r + 3.0)),
                            px(14.0),
                            gpui::TextAlign::Left,
                            None,
                            window,
                            cx,
                        );
                    }
                }
            }
        },
    )
    .absolute()
    .inset_0()
    .size_full();

    gpui::div()
        .id("graph-body")
        .flex_1()
        .min_h_0()
        .relative()
        .overflow_hidden()
        .font_family(theme.font_sans.clone())
        .cursor(if dragging {
            gpui::CursorStyle::ClosedHand
        } else if hovered.is_some() {
            gpui::CursorStyle::PointingHand
        } else {
            gpui::CursorStyle::OpenHand
        })
        .on_scroll(cx.listener(|this, event: &gpui::ScrollEvent, _, cx| {
            cx.stop_propagation();
            let delta = event.delta.pixel_delta(px(16.0));
            let y: f32 = delta.y.into();
            if y != 0.0 {
                this.graph_zoom_at(event.position, if y > 0.0 { 1.1 } else { 1.0 / 1.1 }, cx);
            }
        }))
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.graph_mouse_down(event.position, cx);
            }),
        )
        .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
            this.graph_mouse_move(event.position, event.dragging(), cx);
        }))
        .on_mouse_up(
            gpui::MouseButton::Left,
            cx.listener(|this, event: &gpui::MouseUpEvent, _, cx| {
                this.graph_mouse_up(event.position, cx);
            }),
        )
        .on_mouse_up_out(
            gpui::MouseButton::Left,
            cx.listener(|this, _, _, cx| this.graph_drag_cancel(cx)),
        )
        .child(canvas)
        .into_any_element()
}

fn empty(theme: &Theme, title: &'static str, copy: &'static str) -> AnyElement {
    stack::column()
        .flex_1()
        .min_h_0()
        .items_center()
        .justify_center()
        .px(px(24.0))
        .child(theme.empty_state(glyph::GitGraph, title, copy))
        .into_any_element()
}
