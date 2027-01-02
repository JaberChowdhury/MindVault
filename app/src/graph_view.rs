//! The graph pane: global and local link graphs over the vault index.
//!
//! Rendering is one canvas: directed edges as stroked paths with
//! arrowheads, nodes as circles sized by degree and coloured by
//! group (folder/tag) or kind (tag/attachment/unresolved), labels
//! fading in with zoom. That keeps a 500-node graph to a single
//! element instead of 500 divs, and lets pan/zoom/hover be plain
//! hit-testing against the layout positions (see [`crate::graph`]).
//! The simulation settles animated — the app steps it a few
//! iterations per frame — then the pane is static until something
//! changes it.
//!
//! The header switches global/local, sets local depth (1–3) and
//! filters by text; the Controls panel carries the Obsidian filter
//! set (orphans/tags/attachments/existing-only), colour groups with
//! a legend, Display sliders (node size, link thickness, label
//! fade), Forces sliders (centre/repel/link distance/link strength)
//! and the relations list (incoming/outgoing/neighbours) for the
//! centre or hovered note. Every setting writes through to the
//! vault's `.mindvault/state.json` immediately.
//!
//! Interactions: drag to pan, scroll to zoom (toward the cursor),
//! hover a node to highlight it and its neighbours, click a node to
//! open that note (an unresolved node creates the note, a tag node
//! jumps to the tags pane). Animate replays a hub-first reveal.

use std::cell::{Cell, RefCell};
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
use ui::widgets::{Content as _, Controls as _};

use crate::app::NotesApp;
use crate::graph::{
    ColorGroup, Graph, GraphNode, GraphSettings, GroupBy, HoverEmphasis, NodeKind, Simulation,
    WORLD, arrow_head, color_groups, group_key, hover_emphasis, label_alpha, label_text,
    middle_truncate,
};
use crate::shell;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GraphMode {
    Global,
    Local,
}

/// What a settings edit needs after it is applied and persisted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GraphChange {
    /// Filter/depth change: rebuild the drawn graph.
    Rebuild,
    /// Force change: reheat the existing layout.
    Forces,
    /// Pure display change: repaint only.
    Display,
}

/// Everything the graph pane remembers between frames. Owned by
/// `NotesApp`; rebuilt (graph + simulation) whenever the mode, depth,
/// filter or underlying index changes.
pub(crate) struct GraphState {
    pub(crate) mode: GraphMode,
    /// Centre note for the local graph, by path (indices shift).
    pub(crate) center: Option<PathBuf>,
    pub(crate) query: String,
    /// Mirror of the persisted per-vault settings.
    pub(crate) settings: GraphSettings,
    pub(crate) show_controls: bool,
    /// The graph actually drawn: mode/filter/cap already applied.
    pub(crate) graph: Graph,
    /// The whole vault graph (uncapped), for accurate relations.
    pub(crate) full: Graph,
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
    /// Animate/timelapse-lite reveal fraction while playing.
    pub(crate) reveal: Option<f32>,
    /// Node indices hub-first, the reveal order.
    pub(crate) reveal_order: Vec<usize>,
    pub(crate) reveal_generation: u64,
    /// Frame the whole graph once the layout settles (fresh open /
    /// mode switch), so Fit's framing is the default view.
    pub(crate) fit_pending: bool,
    /// Right-click menu: node index + window position.
    pub(crate) menu: Option<(usize, Point<Pixels>)>,
    /// Screenshot seed only: keep hover parked on the biggest hub
    /// across rebuilds (the index-build rebuild would clear it).
    pub(crate) shot_hover_hub: bool,
    /// Colour groups cached by (generation, group-by): recomputing
    /// them per frame allocated a key String per node plus an
    /// O(nodes x groups) scan, twice (canvas + legend) — pure waste
    /// at 120fps, since neither input changes between rebuilds.
    groups_cache: RefCell<Option<(u64, GroupBy, Rc<Vec<ColorGroup>>)>>,
}

#[derive(Clone, Copy)]
pub(crate) struct Drag {
    pub(crate) from: Point<Pixels>,
    pub(crate) pan: (f32, f32),
    pub(crate) moved: bool,
    pub(crate) node: Option<usize>,
}

impl GraphState {
    pub(crate) fn new(mode: GraphMode, center: Option<PathBuf>, settings: GraphSettings) -> Self {
        Self {
            mode,
            center,
            query: String::new(),
            settings,
            show_controls: false,
            graph: Graph::default(),
            full: Graph::default(),
            sim: Simulation::new(&Graph::default(), None),
            center_index: None,
            hidden_by_cap: 0,
            hovered: None,
            zoom: 1.0,
            pan: (0.0, 0.0),
            drag: None,
            bounds: Rc::new(Cell::new(None)),
            generation: 0,
            reveal: None,
            reveal_order: Vec::new(),
            reveal_generation: 0,
            fit_pending: false,
            menu: None,
            shot_hover_hub: false,
            groups_cache: RefCell::new(None),
        }
    }

    /// Colour groups for the current graph + grouping, cached
    /// across frames (see `groups_cache`).
    fn groups(&self) -> Rc<Vec<ColorGroup>> {
        let key = (self.generation, self.settings.group_by);
        if let Some((generation, by, groups)) = self.groups_cache.borrow().as_ref()
            && (*generation, *by) == key
        {
            return groups.clone();
        }
        let groups = Rc::new(color_groups(&self.graph, self.settings.group_by));
        *self.groups_cache.borrow_mut() = Some((key.0, key.1, groups.clone()));
        groups
    }

    /// Nodes currently revealed by the animate playback (`None` =
    /// everything, the resting state). A bool per node, not a
    /// HashSet: this is built per frame while the reveal plays.
    fn revealed(&self) -> Option<Vec<bool>> {
        let fraction = self.reveal?;
        let count = (fraction.clamp(0.0, 1.0) * self.reveal_order.len() as f32).ceil() as usize;
        let mut revealed = vec![false; self.graph.nodes.len()];
        for &index in self.reveal_order.iter().take(count) {
            if let Some(slot) = revealed.get_mut(index) {
                *slot = true;
            }
        }
        Some(revealed)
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

    /// Layout position under a screen point (inverse of `screen`),
    /// for dragging a node with the pointer.
    pub(crate) fn layout_at(&self, position: Point<Pixels>) -> Option<(f32, f32)> {
        let bounds = self.bounds.get()?;
        let scale = self.scale(bounds);
        Some((
            (f32::from(position.x)
                - f32::from(bounds.origin.x)
                - f32::from(bounds.size.width) / 2.0
                - self.pan.0)
                / scale,
            (f32::from(position.y)
                - f32::from(bounds.origin.y)
                - f32::from(bounds.size.height) / 2.0
                - self.pan.1)
                / scale,
        ))
    }

    fn scale(&self, bounds: Bounds<Pixels>) -> f32 {
        let fit = f32::from(bounds.size.width).min(f32::from(bounds.size.height)) / WORLD;
        (fit * self.zoom).max(0.01)
    }

    /// Node radius in screen pixels: grows with degree, gently with
    /// zoom, scaled by the node-size slider. Non-notes are smaller.
    fn radius(&self, node: &GraphNode) -> f32 {
        // Small, near-uniform dots (Obsidian): degree scaling is
        // subtle and capped, never giant blobs.
        let base = (2.3 + 1.15 * (node.degree as f32).sqrt()).min(6.8);
        let kind_factor = match node.kind {
            NodeKind::Note => 1.0,
            NodeKind::Tag => 0.72,
            NodeKind::Attachment => 0.8,
            NodeKind::Unresolved => 0.85,
        };
        base * kind_factor * self.zoom.sqrt().clamp(0.8, 1.35) * self.settings.node_size
    }

    /// The node under a screen position, if any (nearest within its
    /// radius plus a small grab margin).
    pub(crate) fn hit_test(&self, position: Point<Pixels>) -> Option<usize> {
        let bounds = self.bounds.get()?;
        let revealed = self.revealed();
        let (px_, py_) = (f32::from(position.x), f32::from(position.y));
        let mut best: Option<(usize, f32)> = None;
        for (i, node) in self.graph.nodes.iter().enumerate() {
            if revealed
                .as_ref()
                .is_some_and(|set| !set.get(i).copied().unwrap_or(false))
            {
                continue;
            }
            let Some(&pos) = self.sim.positions().get(i) else {
                continue;
            };
            let (sx, sy) = self.screen(bounds, pos);
            let dist = ((px_ - sx).powi(2) + (py_ - sy).powi(2)).sqrt();
            let grab = self.radius(node) + 5.0;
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
    /// Target node radius when an arrowhead is drawn, else `None`.
    arrow_radius: Option<f32>,
}

/// Fill colour for a non-note kind (legend swatches match).
fn kind_color(kind: NodeKind, theme: &Theme) -> gpui::Hsla {
    match kind {
        NodeKind::Note => theme.text_muted,
        NodeKind::Tag => gpui::hsla(0.36, 0.38, 0.58, 1.0),
        NodeKind::Attachment => gpui::hsla(0.08, 0.42, 0.58, 1.0),
        NodeKind::Unresolved => theme.text_faint.opacity(0.55),
    }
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
    // Obsidian chrome: the graph fills the tab; controls float
    // over it (see render_body) instead of header/footer bars.
    shell::page(theme)
        .child(render_body(app, state, theme, cx))
        .into_any_element()
}

fn chip(
    theme: &Theme,
    id: impl Into<gpui::ElementId>,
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
        .id(id.into())
        .px(px(theme::layout::space_10()))
        .py(px(theme::layout::space_5()))
        .rounded(px(theme::corner::radius(6.0)))
        .text_size(crate::ui_tokens::TEXT_LABEL)
        .cursor_pointer()
        .bg(bg)
        .text_color(fg)
        .hover(move |s| s.bg(hover_bg))
        .child(label.into())
}

/// Floating top-left: Global/Local segmented control (+ local
/// depth). Obsidian keeps graph chrome to small floating controls
/// over the canvas; the old full-width header/footer bars are gone.
fn render_mode_controls(
    state: &GraphState,
    theme: &Theme,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let local = state.mode == GraphMode::Local;
    let mut row = stack::row()
        .items_center()
        .gap(px(theme::layout::space_4()))
        .p(px(theme::layout::space_4()))
        .rounded(px(theme::layout::RADIUS_10))
        .bg(theme.sidebar_bg().opacity(0.92))
        .border_1()
        .border_color(theme.border_faint)
        .child(
            chip(theme, "graph-mode-global", "Global", !local)
                .on_click(cx.listener(|this, _, _, cx| this.graph_set_mode(GraphMode::Global, cx))),
        )
        .child(
            chip(theme, "graph-mode-local", "Local", local)
                .on_click(cx.listener(|this, _, _, cx| this.graph_set_mode(GraphMode::Local, cx))),
        );
    if local {
        for depth in 1..=3usize {
            row = row.child(
                chip(
                    theme,
                    SharedString::from(format!("graph-depth-{depth}")),
                    depth.to_string(),
                    state.settings.depth == depth,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.graph_set_depth(depth, cx))),
            );
        }
    }
    gpui::div()
        .absolute()
        .top(px(theme::layout::space_10()))
        .left(px(theme::layout::space_10()))
        .child(row)
        .into_any_element()
}

/// Floating top-right icon controls (Obsidian: a small gear that
/// opens the settings panel; animate/fit/refresh/close beside it).
fn render_floating_controls(
    app: &NotesApp,
    state: &GraphState,
    theme: &Theme,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let painter = app.painter();
    let row = stack::row()
        .items_center()
        .gap(px(theme::layout::space_2()))
        .p(px(theme::layout::space_4()))
        .rounded(px(theme::layout::RADIUS_10))
        .bg(theme.sidebar_bg().opacity(0.92))
        .border_1()
        .border_color(theme.border_faint)
        .child(
            shell::icon(
                theme,
                painter,
                "graph-animate",
                glyph::Play,
                state.reveal.is_some(),
            )
            .tooltip(|window, cx| Tooltip::text("Animate", window, cx))
            .on_click(cx.listener(|this, _, _, cx| this.graph_animate(cx))),
        )
        .child(
            shell::icon(theme, painter, "graph-fit", glyph::Maximize, false)
                .tooltip(|window, cx| Tooltip::text("Fit graph", window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.graph_fit(cx))),
        )
        .child(
            shell::icon(theme, painter, "graph-refresh", glyph::RefreshCw, false)
                .tooltip(|window, cx| Tooltip::text("Refresh", window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.graph_refresh(cx))),
        )
        .child(
            shell::icon(
                theme,
                painter,
                "graph-controls",
                glyph::Settings2,
                state.show_controls,
            )
            .tooltip(|window, cx| Tooltip::text("Graph settings", window, cx))
            .on_click(cx.listener(|this, _, _, cx| this.graph_toggle_controls(cx))),
        )
        .child(
            shell::icon(theme, painter, "graph-close", glyph::X, false)
                .tooltip(|window, cx| Tooltip::text("Close graph", window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.graph_close(cx))),
        );
    gpui::div()
        .absolute()
        .top(px(theme::layout::space_10()))
        .right(px(theme::layout::space_10()))
        .child(row)
        .into_any_element()
}

/// Floating bottom-left counts pill (was a full-width footer bar).
fn render_counts(app: &NotesApp, state: &GraphState, theme: &Theme) -> AnyElement {
    let graph = &state.graph;
    let mut parts: Vec<String> = Vec::new();
    if app.is_index_building() {
        parts.push("Indexing vault…".to_string());
    }
    parts.push(format!(
        "{} nodes · {} notes · {} links",
        graph.nodes.len(),
        graph.total_notes,
        graph.directed_edges.len()
    ));
    if graph.unresolved > 0 {
        parts.push(format!("{} unresolved", graph.unresolved));
    }
    if state.hidden_by_cap > 0 {
        parts.push(format!(
            "{} hidden by {}-node cap (raise in settings)",
            state.hidden_by_cap, state.settings.max_nodes
        ));
    }
    if let Some(hovered) = state.hovered.and_then(|i| graph.nodes.get(i)) {
        let kind = match hovered.kind {
            NodeKind::Note => "note",
            NodeKind::Unresolved => "unresolved — click to create",
            NodeKind::Attachment => "attachment",
            NodeKind::Tag => "tag — click to browse",
        };
        parts.push(format!(
            "{} ({kind}) — {} link{}",
            hovered.title,
            hovered.degree,
            if hovered.degree == 1 { "" } else { "s" }
        ));
    }
    gpui::div()
        .absolute()
        .bottom(px(theme::layout::space_10()))
        .left(px(theme::layout::space_10()))
        .px(px(theme::layout::space_10()))
        .py(px(theme::layout::space_5()))
        .rounded(px(theme::layout::RADIUS_10))
        .bg(theme.sidebar_bg().opacity(0.92))
        .border_1()
        .border_color(theme.border_faint)
        .child(shell::text(
            TextStyle::Callout,
            theme.text_muted,
            parts.join("  ·  "),
        ))
        .into_any_element()
}

/// Right-click node menu (Open / Local graph / Relations).
fn render_node_menu(
    state: &GraphState,
    theme: &Theme,
    cx: &mut Context<NotesApp>,
) -> Option<AnyElement> {
    let (index, position) = state.menu?;
    let node = state.graph.nodes.get(index)?;
    let bounds = state.bounds.get()?;
    let (kind, title, path) = (node.kind, node.title.clone(), node.path.clone());
    let left = f32::from(position.x - bounds.origin.x);
    let top = f32::from(position.y - bounds.origin.y);
    let item = |id: &'static str, label: &'static str| {
        let hover_bg = theme.element_hover;
        gpui::div()
            .id(id)
            .px(px(theme::layout::space_10()))
            .py(px(theme::layout::space_6()))
            .rounded(px(theme::layout::RADIUS_6))
            .text_size(crate::ui_tokens::TEXT_SMALL)
            .text_color(theme.text)
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .child(label)
    };
    let menu = stack::column()
        .p(px(theme::layout::space_4()))
        .w(px(theme::layout::WIDTH_180))
        .rounded(px(theme::layout::RADIUS_10))
        .bg(theme.sidebar_bg())
        .border_1()
        .border_color(theme.border_faint)
        .child(
            gpui::div()
                .px(px(theme::layout::space_10()))
                .py(px(theme::layout::space_6()))
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text)
                .child(crate::graph::label_text(&title, false)),
        )
        .child(
            item("graph-menu-open", "Open").on_click(cx.listener(move |this, _, _, cx| {
                this.graph_menu_close(cx);
                this.graph_open_node(kind, title.clone(), path.clone(), cx);
            })),
        )
        .child(
            item("graph-menu-local", "Local graph")
                .on_click(cx.listener(move |this, _, _, cx| this.graph_open_local(index, cx))),
        )
        .child(
            item("graph-menu-relations", "Relations")
                .on_click(cx.listener(|this, _, _, cx| this.graph_menu_relations(cx))),
        );
    Some(
        gpui::div()
            .absolute()
            .left(px(left))
            .top(px(top))
            .child(menu)
            .into_any_element(),
    )
}

fn render_body(
    app: &NotesApp,
    state: &GraphState,
    theme: &Theme,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    // The canvas fills the body absolutely and the controls panel
    // overlays its right edge (Obsidian-style): a flex row here let
    // the tall scroll panel stretch the row past the pane, which
    // pushed the canvas centre off-screen.
    let mut body = gpui::div()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .relative()
        .overflow_hidden()
        .child(render_canvas(app, state, theme, cx))
        .child(render_mode_controls(state, theme, cx))
        .child(render_floating_controls(app, state, theme, cx))
        .child(render_counts(app, state, theme));
    if state.show_controls {
        body = body.child(render_controls(app, state, theme, cx));
    }
    if let Some(menu) = render_node_menu(state, theme, cx) {
        body = body.child(menu);
    }
    body.into_any_element()
}

fn render_canvas(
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
                "No note title, path or tag matches the filter.",
            )
        } else if state.mode == GraphMode::Local {
            (
                "No local graph",
                "Open a note first, then switch to the local graph.",
            )
        } else {
            (
                "Nothing to graph",
                "No nodes pass the current filters — check Controls.",
            )
        };
        return empty(theme, title, copy);
    }

    let graph = &state.graph;
    let settings = &state.settings;
    let hovered = state.hovered.filter(|&i| i < graph.nodes.len());
    // Centre emphasis (accent fill, ring, always-on label) is a
    // local-graph concept; in the global graph the current note is
    // just another dot, like Obsidian's zoomed-out field.
    let centre = if state.mode == GraphMode::Local {
        state.center_index
    } else {
        None
    };
    // Neighbourhood as the adjacency slice itself: degrees are
    // small, so `contains` on the slice beats building a HashSet
    // per frame.
    let neighbours: &[usize] = hovered.map_or(&[], |i| graph.neighbours(i));
    let revealed = state.revealed();
    let is_revealed = |i: usize| {
        revealed
            .as_ref()
            .is_none_or(|set| set.get(i).copied().unwrap_or(false))
    };
    let groups = state.groups();
    let group_hue = |node: &GraphNode| -> Option<f32> {
        let key = group_key(node, settings.group_by)?;
        groups.iter().find(|g| g.key == key).map(|g| g.hue)
    };

    // Directed edges when arrows are on (one line per direction, so
    // a mutual link shows two heads); plain undirected otherwise.
    let edge_pairs: &[(usize, usize)] = if settings.arrows {
        &graph.directed_edges
    } else {
        &graph.edges
    };
    let edges: Vec<PaintEdge> = edge_pairs
        .iter()
        .filter_map(|&(a, b)| {
            if !is_revealed(a) || !is_revealed(b) {
                return None;
            }
            let from = *state.sim.positions().get(a)?;
            let to = *state.sim.positions().get(b)?;
            let emphasis = if hovered.is_some_and(|h| h == a || h == b) {
                HoverEmphasis::Focused
            } else if hovered.is_some() {
                HoverEmphasis::Dimmed
            } else {
                HoverEmphasis::Normal
            };
            let (color, width) = if emphasis == HoverEmphasis::Focused {
                (theme.accent.opacity(emphasis.edge_opacity()), 1.6)
            } else {
                (theme.border_strong.opacity(emphasis.edge_opacity()), 0.8)
            };
            Some(PaintEdge {
                from,
                to,
                color,
                width: width * settings.link_thickness,
                arrow_radius: settings
                    .arrows
                    .then(|| graph.nodes.get(b).map_or(4.0, |node| state.radius(node))),
            })
        })
        .collect();

    // Effective scale (px per layout unit) drives label fade —
    // zoom alone is ~1 at Fit for any vault size.
    let eff_scale = state
        .bounds
        .get()
        .map(|bounds| state.scale(bounds))
        .unwrap_or(state.zoom * 0.9);
    // Label collision culling: candidates by priority (hover /
    // centre / neighbours, then degree); a label whose estimated
    // single-line rect overlaps an already-kept one is skipped, so
    // mid-zoom stays readable instead of a text pile-up.
    let labelled: HashSet<usize> = {
        let mut candidates: Vec<(usize, usize)> = graph
            .nodes
            .iter()
            .enumerate()
            .filter(|(i, node)| {
                is_revealed(*i)
                    && (hovered == Some(*i)
                        || centre == Some(*i)
                        || neighbours.contains(i)
                        || label_alpha(eff_scale, settings.label_fade, node.degree) > 0.04)
            })
            .map(|(i, node)| {
                let priority = if hovered == Some(i) || centre == Some(i) {
                    usize::MAX
                } else if neighbours.contains(&i) {
                    usize::MAX - 1
                } else {
                    node.degree
                };
                (i, priority)
            })
            .collect();
        candidates.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let mut kept: HashSet<usize> = HashSet::new();
        let mut rects: Vec<(f32, f32, f32, f32)> = Vec::new();
        if let Some(bounds) = state.bounds.get() {
            for (i, _) in candidates {
                let Some(&pos) = state.sim.positions().get(i) else {
                    continue;
                };
                let (sx, sy) = state.screen(bounds, pos);
                let width = label_text(&graph.nodes[i].title, hovered == Some(i))
                    .chars()
                    .count() as f32
                    * 5.6;
                let rect = (sx - width / 2.0, sy + 6.0, sx + width / 2.0, sy + 20.0);
                let overlaps = rects
                    .iter()
                    .any(|r| rect.0 < r.2 && rect.2 > r.0 && rect.1 < r.3 && rect.3 > r.1);
                if !overlaps {
                    rects.push(rect);
                    kept.insert(i);
                }
            }
        } else {
            kept.extend(candidates.into_iter().map(|(i, _)| i));
        }
        kept
    };
    let nodes: Vec<PaintNode> = graph
        .nodes
        .iter()
        .enumerate()
        .filter_map(|(i, node)| {
            if !is_revealed(i) {
                return None;
            }
            let pos = *state.sim.positions().get(i)?;
            let is_hovered = hovered == Some(i);
            let is_neighbour = neighbours.contains(&i);
            let is_center = centre == Some(i);
            let emphasis = hover_emphasis(hovered, i, is_neighbour);
            let dimmed = emphasis == HoverEmphasis::Dimmed;
            let fill = if is_hovered || is_center {
                theme.accent_strong
            } else if is_neighbour {
                theme.accent
            } else if node.kind != NodeKind::Note {
                kind_color(node.kind, theme)
            } else if let Some(hue) = group_hue(node) {
                gpui::hsla(hue, 0.38, 0.60, 1.0)
            } else if node.degree == 0 {
                theme.text_faint
            } else {
                theme.text_muted
            };
            let fill = fill.opacity(emphasis.fill_opacity());
            let ring = if is_center || is_hovered {
                Some(theme.text.opacity(0.8))
            } else if node.kind == NodeKind::Unresolved {
                Some(theme.text_faint.opacity(0.7))
            } else {
                None
            };
            // Zoom-dependent label fade; hover/centre/neighbours are
            // always labelled. On big graphs leaves wait for zoom so
            // we never shape hundreds of labels per frame.
            let alpha = if is_hovered || is_center || is_neighbour {
                1.0
            } else {
                label_alpha(eff_scale, settings.label_fade, node.degree)
            };
            let label = labelled.contains(&i).then(|| {
                // Hovered/centre nodes always show the full title;
                // the rest cap to one line with an ellipsis.
                let title = label_text(&node.title, is_hovered || is_center);
                let base = if is_hovered || is_center {
                    theme.text
                } else if dimmed {
                    theme.text_faint.opacity(0.4)
                } else {
                    theme.text_muted
                };
                (SharedString::from(title), base.opacity(alpha))
            });
            Some(PaintNode {
                pos,
                radius: state.radius(node),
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
                if let Some(radius) = edge.arrow_radius
                    && let Some([tip, wing_a, wing_b]) = arrow_head((x1, y1), (x2, y2), radius)
                {
                    let mut head = gpui::PathBuilder::fill();
                    head.move_to(gpui::point(px(tip.0), px(tip.1)));
                    head.line_to(gpui::point(px(wing_a.0), px(wing_a.1)));
                    head.line_to(gpui::point(px(wing_b.0), px(wing_b.1)));
                    head.close();
                    if let Ok(head) = head.build() {
                        window.paint_path(head, edge.color);
                    }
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
                    // Single line, never wrapped (Obsidian).
                    if let Ok(lines) = window.text_system().shape_text(
                        label.clone(),
                        px(theme::layout::LENGTH_10_5),
                        &[run],
                        None,
                        None,
                    ) && let Some(line) = lines.first()
                    {
                        let width = f32::from(line.width());
                        let _ = line.paint(
                            gpui::point(px(x - width / 2.0), px(y + r + 3.0)),
                            px(theme::layout::LENGTH_13),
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
        .absolute()
        .inset_0()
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
            let delta = event.delta.pixel_delta(px(theme::layout::LENGTH_16));
            let y: f32 = delta.y.into();
            if y != 0.0 {
                this.graph_zoom_at(event.position, if y > 0.0 { 1.1 } else { 1.0 / 1.1 }, cx);
            }
        }))
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.graph_menu_close(cx);
                this.graph_mouse_down(event.position, cx);
            }),
        )
        .on_mouse_down(
            gpui::MouseButton::Right,
            cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.graph_context_menu(event.position, cx);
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
        .absolute()
        .inset_0()
        .items_center()
        .justify_center()
        .px(px(theme::layout::space_24()))
        .child(theme.empty_state(glyph::GitGraph, title, copy))
        .into_any_element()
}

// ---- controls panel -------------------------------------------------------

fn section_title(theme: &Theme, title: &'static str) -> AnyElement {
    gpui::div()
        .pt(px(theme::layout::space_10()))
        .pb(px(theme::layout::space_4()))
        .text_size(crate::ui_tokens::TEXT_LABEL)
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.text_muted)
        .child(title.to_uppercase())
        .into_any_element()
}

fn toggle_row(
    theme: &Theme,
    id: &'static str,
    label: &'static str,
    enabled: bool,
    cx: &mut Context<NotesApp>,
    on_toggle: impl Fn(&mut NotesApp, &mut Context<NotesApp>) + 'static,
) -> AnyElement {
    stack::row()
        .items_center()
        .py(px(theme::layout::space_3()))
        .child(
            gpui::div()
                .flex_1()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text)
                .child(label),
        )
        .child(
            gpui::div()
                .id(id)
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| on_toggle(this, cx)))
                .child(theme.toggle(enabled)),
        )
        .into_any_element()
}

/// One Bezel slider row; `on_fraction` receives 0..=1 while dragging.
fn slider_row(
    theme: &Theme,
    id: &'static str,
    label: &'static str,
    fraction: f32,
    value: String,
    cx: &mut Context<NotesApp>,
    on_fraction: impl Fn(&mut NotesApp, f32, &mut Context<NotesApp>) + 'static,
) -> AnyElement {
    use ui::widgets::{Controls as _, SliderDrag, slider_fraction};

    let slider_id: gpui::ElementId = id.into();
    let slider = theme
        .slider(fraction.clamp(0.0, 1.0))
        .id(slider_id.clone())
        .w(px(theme::layout::WIDTH_110))
        .on_drag(SliderDrag(slider_id), |_, _, _, cx| cx.new(|_| gpui::Empty))
        .on_drag_move(cx.listener(
            move |this, event: &gpui::DragMoveEvent<SliderDrag>, _, cx| {
                let Some(f) = slider_fraction(event, id, cx) else {
                    return;
                };
                on_fraction(this, f, cx);
            },
        ));
    stack::row()
        .items_center()
        .gap(px(theme::layout::space_8()))
        .py(px(theme::layout::space_3()))
        .child(
            gpui::div()
                .w(px(theme::layout::WIDTH_82))
                .flex_none()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text)
                .child(label),
        )
        .child(slider)
        .child(
            gpui::div()
                .w(px(theme::layout::WIDTH_34))
                .flex_none()
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_muted)
                .child(value),
        )
        .into_any_element()
}

/// Linear slider mapping helpers (value <-> 0..=1 fraction).
fn fraction_of(value: f32, lo: f32, hi: f32) -> f32 {
    ((value - lo) / (hi - lo)).clamp(0.0, 1.0)
}
fn value_of(fraction: f32, lo: f32, hi: f32) -> f32 {
    lo + fraction.clamp(0.0, 1.0) * (hi - lo)
}

fn legend_row(theme: &Theme, color: gpui::Hsla, label: String, count: usize) -> AnyElement {
    let full = label.clone();
    stack::row()
        .id(SharedString::from(format!("graph-legend-{label}")))
        .items_center()
        .gap(px(theme::layout::space_7()))
        .py(px(theme::layout::space_2()))
        .child(
            gpui::div()
                .w(px(theme::layout::WIDTH_10))
                .h(px(theme::layout::HEIGHT_10))
                .flex_none()
                .rounded(px(theme::corner::radius(5.0)))
                .bg(color),
        )
        .child(
            gpui::div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text)
                .child(middle_truncate(&label, 34)),
        )
        .tooltip(move |window, cx| Tooltip::text(full.clone(), window, cx))
        .child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_muted)
                .child(count.to_string()),
        )
        .into_any_element()
}

fn render_controls(
    app: &NotesApp,
    state: &GraphState,
    theme: &Theme,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let settings = &state.settings;
    let mut col = stack::column()
        .px(px(theme::layout::space_14()))
        .pb(px(theme::layout::space_16()));

    // Search filter (was in the old header bar).
    col = col.child(section_title(theme, "Search"));
    col = col.child(app.graph_filter_field().clone());

    // Filters
    col = col.child(section_title(theme, "Filters"));
    col = col.child(toggle_row(
        theme,
        "graph-toggle-orphans",
        "Orphans",
        settings.show_orphans,
        cx,
        |this, cx| {
            this.graph_apply_settings(GraphChange::Rebuild, cx, |s| {
                s.show_orphans = !s.show_orphans
            });
        },
    ));
    col = col.child(toggle_row(
        theme,
        "graph-toggle-tags",
        "Tags",
        settings.show_tags,
        cx,
        |this, cx| {
            this.graph_apply_settings(GraphChange::Rebuild, cx, |s| s.show_tags = !s.show_tags);
        },
    ));
    col = col.child(toggle_row(
        theme,
        "graph-toggle-attachments",
        "Attachments",
        settings.show_attachments,
        cx,
        |this, cx| {
            this.graph_apply_settings(GraphChange::Rebuild, cx, |s| {
                s.show_attachments = !s.show_attachments
            });
        },
    ));
    col = col.child(toggle_row(
        theme,
        "graph-toggle-existing",
        "Existing files only",
        settings.existing_only,
        cx,
        |this, cx| {
            this.graph_apply_settings(GraphChange::Rebuild, cx, |s| {
                s.existing_only = !s.existing_only
            });
        },
    ));
    col = col.child(toggle_row(
        theme,
        "graph-toggle-arrows",
        "Arrows",
        settings.arrows,
        cx,
        |this, cx| {
            this.graph_apply_settings(GraphChange::Display, cx, |s| s.arrows = !s.arrows);
        },
    ));

    // Groups + legend
    col = col.child(section_title(theme, "Groups"));
    let mut group_row = stack::row().gap(px(theme::layout::space_6()));
    for by in [GroupBy::None, GroupBy::Folder, GroupBy::Tag] {
        group_row = group_row.child(
            chip(
                theme,
                SharedString::from(format!("graph-group-{}", by.label().to_lowercase())),
                by.label(),
                settings.group_by == by,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.graph_apply_settings(GraphChange::Display, cx, |s| s.group_by = by);
            })),
        );
    }
    col = col.child(group_row);
    for group in state.groups().iter() {
        col = col.child(legend_row(
            theme,
            gpui::hsla(group.hue, 0.38, 0.60, 1.0),
            group.key.clone(),
            group.count,
        ));
    }
    for (kind, label) in [
        (NodeKind::Tag, "Tag"),
        (NodeKind::Attachment, "Attachment"),
        (NodeKind::Unresolved, "Unresolved"),
    ] {
        let count = state.graph.nodes.iter().filter(|n| n.kind == kind).count();
        if count > 0 {
            col = col.child(legend_row(
                theme,
                kind_color(kind, theme),
                label.to_string(),
                count,
            ));
        }
    }

    // Display
    col = col.child(section_title(theme, "Display"));
    col = col.child(slider_row(
        theme,
        "graph-node-size",
        "Node size",
        fraction_of(settings.node_size, 0.5, 2.0),
        format!("{:.1}×", settings.node_size),
        cx,
        |this, f, cx| {
            this.graph_apply_settings(GraphChange::Display, cx, |s| {
                s.node_size = value_of(f, 0.5, 2.0);
            })
        },
    ));
    col = col.child(slider_row(
        theme,
        "graph-link-thickness",
        "Link width",
        fraction_of(settings.link_thickness, 0.5, 3.0),
        format!("{:.1}×", settings.link_thickness),
        cx,
        |this, f, cx| {
            this.graph_apply_settings(GraphChange::Display, cx, |s| {
                s.link_thickness = value_of(f, 0.5, 3.0);
            })
        },
    ));
    col = col.child(slider_row(
        theme,
        "graph-label-fade",
        "Label fade",
        settings.label_fade,
        format!("{:.0}%", settings.label_fade * 100.0),
        cx,
        |this, f, cx| {
            this.graph_apply_settings(GraphChange::Display, cx, |s| {
                s.label_fade = f;
            })
        },
    ));

    col = col.child(slider_row(
        theme,
        "graph-max-nodes",
        "Max nodes",
        fraction_of(settings.max_nodes as f32, 250.0, 5000.0),
        format!("{}", settings.max_nodes),
        cx,
        |this, f, cx| {
            this.graph_apply_settings(GraphChange::Rebuild, cx, |s| {
                s.max_nodes = (value_of(f, 250.0, 5000.0) / 250.0).round() as usize * 250;
            })
        },
    ));

    // Forces
    col = col.child(section_title(theme, "Forces"));
    col = col.child(slider_row(
        theme,
        "graph-center-force",
        "Center",
        fraction_of(settings.center_force, 0.0, 2.0),
        format!("{:.1}×", settings.center_force),
        cx,
        |this, f, cx| {
            this.graph_apply_settings(GraphChange::Forces, cx, |s| {
                s.center_force = value_of(f, 0.0, 2.0);
            })
        },
    ));
    col = col.child(slider_row(
        theme,
        "graph-repel-force",
        "Repel",
        fraction_of(settings.repel_force, 0.2, 3.0),
        format!("{:.1}×", settings.repel_force),
        cx,
        |this, f, cx| {
            this.graph_apply_settings(GraphChange::Forces, cx, |s| {
                s.repel_force = value_of(f, 0.2, 3.0);
            })
        },
    ));
    col = col.child(slider_row(
        theme,
        "graph-link-distance",
        "Link dist.",
        fraction_of(settings.link_distance, 0.4, 2.5),
        format!("{:.1}×", settings.link_distance),
        cx,
        |this, f, cx| {
            this.graph_apply_settings(GraphChange::Forces, cx, |s| {
                s.link_distance = value_of(f, 0.4, 2.5);
            })
        },
    ));
    col = col.child(slider_row(
        theme,
        "graph-link-strength",
        "Link force",
        fraction_of(settings.link_strength, 0.0, 2.0),
        format!("{:.1}×", settings.link_strength),
        cx,
        |this, f, cx| {
            this.graph_apply_settings(GraphChange::Forces, cx, |s| {
                s.link_strength = value_of(f, 0.0, 2.0);
            })
        },
    ));

    col = col.child(
        chip(theme, "graph-reset-defaults", "Reset to defaults", false).on_click(cx.listener(
            |this, _, _, cx| {
                this.graph_apply_settings(GraphChange::Rebuild, cx, |s| {
                    *s = GraphSettings::default();
                });
                this.graph_fit(cx);
            },
        )),
    );

    // Relations for the hovered node, else the local centre.
    col = col.child(section_title(theme, "Relations"));
    col = col.child(render_relations(state, theme, cx));

    gpui::div()
        .id("graph-controls-panel")
        .absolute()
        .top(px(theme::layout::space_54()))
        .right(px(theme::layout::space_10()))
        .bottom(px(theme::layout::space_10()))
        .w(px(theme::layout::WIDTH_264))
        .rounded(px(theme::layout::RADIUS_10))
        .bg(theme.sidebar_bg().opacity(0.97))
        .overflow_y_scroll()
        .border_1()
        .border_color(theme.border_faint)
        .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
        .child(col)
        .into_any_element()
}

fn render_relations(state: &GraphState, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    // Focus: hovered drawn node, else the centre note — resolved in
    // the full graph so relations are not limited by depth/cap.
    let focus_path = state
        .hovered
        .and_then(|i| state.graph.nodes.get(i))
        .filter(|node| node.kind == NodeKind::Note)
        .map(|node| node.path.clone())
        .or_else(|| state.center.clone());
    let Some(focus) = focus_path
        .as_deref()
        .and_then(|path| state.full.node_index(path))
    else {
        return gpui::div()
            .text_size(crate::ui_tokens::TEXT_SMALL)
            .text_color(theme.text_muted)
            .child("Hover a note, or open the local graph, to see its relations.")
            .into_any_element();
    };
    let relations = state.full.relations(focus);
    let focus_title = state
        .full
        .nodes
        .get(focus)
        .map(|node| node.title.clone())
        .unwrap_or_default();

    let mut col = stack::column().gap(px(theme::layout::space_2())).child(
        gpui::div()
            .text_size(crate::ui_tokens::TEXT_SMALL)
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.text)
            .child(focus_title),
    );
    for (label, list) in [
        ("Incoming", &relations.incoming),
        ("Outgoing", &relations.outgoing),
        ("Neighbours", &relations.neighbours),
    ] {
        col = col.child(
            gpui::div()
                .pt(px(theme::layout::space_6()))
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_muted)
                .child(format!("{label} ({})", list.len())),
        );
        if list.is_empty() {
            col = col.child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(theme.text_faint)
                    .child("None"),
            );
        }
        for &index in list.iter().take(25) {
            let Some(node) = state.full.nodes.get(index) else {
                continue;
            };
            let (kind, title, path) = (node.kind, node.title.clone(), node.path.clone());
            let hover_bg = theme.element_hover;
            col = col.child(
                gpui::div()
                    .id(SharedString::from(format!(
                        "graph-relation-{}-{}",
                        label.to_lowercase(),
                        path.to_string_lossy()
                    )))
                    .px(px(theme::layout::space_6()))
                    .py(px(theme::layout::space_3()))
                    .rounded(px(theme::corner::radius(5.0)))
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(theme.text)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.graph_open_node(kind, title.clone(), path.clone(), cx);
                    }))
                    .child(node.title.clone()),
            );
        }
        if list.len() > 25 {
            col = col.child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .text_color(theme.text_muted)
                    .child(format!("+{} more", list.len() - 25)),
            );
        }
    }
    col.into_any_element()
}
