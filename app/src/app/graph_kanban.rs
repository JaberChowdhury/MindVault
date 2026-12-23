//! `NotesApp` methods: graph kanban.
//! Split mechanically from `app.rs` (Wave 7 architecture);
//! the methods are unchanged, only their visibility widened to
//! `pub(super)` so sibling modules and `app.rs` can call them.

use super::*;

/// One 120Hz frame. The graph loops were the last hard 60fps cap
/// in the app (16ms timers); gpui presents vsync-driven, so on a
/// 60Hz panel these wake-ups coalesce to 60 presented frames.
const FRAME: Duration = Duration::from_micros(8_333);

impl NotesApp {
    // ---- graph -----------------------------------------------------------

    pub(crate) fn graph_state(&self) -> Option<&crate::graph_view::GraphState> {
        self.graph.as_ref()
    }

    pub(crate) fn graph_filter_field(&self) -> &Entity<TextField> {
        &self.graph_filter
    }

    pub(crate) fn is_index_building(&self) -> bool {
        self.index_building
    }

    pub(super) fn active_note_path(&self) -> Option<PathBuf> {
        self.active_note()
            .and_then(|note| self.notes.get(note))
            .and_then(|note| note.path.clone())
    }

    /// Open the graph pane (ribbon: global; editor nav: local), or
    /// close it when that same view is already up.
    pub(crate) fn open_graph(
        &mut self,
        mode: crate::graph_view::GraphMode,
        cx: &mut Context<Self>,
    ) {
        use crate::graph_view::{GraphMode, GraphState};
        if self.graph.as_ref().is_some_and(|state| state.mode == mode) {
            self.graph_close(cx);
            return;
        }
        if self.vault_path.is_none() {
            self.show_notice("Open a vault to see its graph", cx);
            return;
        }
        if !self.leave_panes(cx) {
            return;
        }
        let center = match mode {
            GraphMode::Global => self
                .graph
                .as_ref()
                .and_then(|state| state.center.clone())
                .or_else(|| self.active_note_path()),
            GraphMode::Local => match self.active_note_path() {
                Some(path) => Some(path),
                None => {
                    self.show_notice("Open a note to see its local graph", cx);
                    return;
                }
            },
        };
        // Preserve the filter text and controls panel when switching
        // views; settings themselves are the persisted per-vault ones.
        // A fresh open starts with an empty filter, field included.
        let mut state = GraphState::new(mode, center, self.graph_settings.clone());
        match &self.graph {
            Some(previous) => {
                state.query = previous.query.clone();
                state.show_controls = previous.show_controls;
            }
            None => {
                self.graph_filter
                    .update(cx, |field, cx| field.set_content("", cx));
            }
        }
        self.graph = Some(state);
        self.base_pane = None;
        self.history_tab_active = false;
        self.rebuild_graph(true, cx);
    }

    pub(crate) fn graph_close(&mut self, cx: &mut Context<Self>) {
        if self.graph.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn graph_set_mode(
        &mut self,
        mode: crate::graph_view::GraphMode,
        cx: &mut Context<Self>,
    ) {
        use crate::graph_view::GraphMode;
        if mode == GraphMode::Local {
            // Centre on the active note; keep the previous centre
            // when there is none (the graph pane replaced the editor,
            // so the active note is usually the one we came from).
            if let Some(path) = self.active_note_path()
                && let Some(state) = &mut self.graph
            {
                state.center = Some(path);
            }
            if self
                .graph
                .as_ref()
                .is_some_and(|state| state.center.is_none())
            {
                self.show_notice("Open a note to see its local graph", cx);
                return;
            }
        }
        if let Some(state) = &mut self.graph {
            state.mode = mode;
        }
        self.rebuild_graph(true, cx);
    }

    pub(crate) fn graph_set_depth(&mut self, depth: usize, cx: &mut Context<Self>) {
        self.graph_apply_settings(crate::graph_view::GraphChange::Rebuild, cx, |settings| {
            settings.depth = depth;
        });
        // Depth changes reframe like a mode switch.
        if let Some(state) = &mut self.graph {
            state.zoom = 1.0;
            state.pan = (0.0, 0.0);
        }
        cx.notify();
    }

    pub(crate) fn graph_toggle_controls(&mut self, cx: &mut Context<Self>) {
        match &mut self.graph {
            Some(state) => {
                state.show_controls = !state.show_controls;
                cx.notify();
            }
            None => self.open_graph(crate::graph_view::GraphMode::Global, cx),
        }
    }

    /// Apply one graph-settings edit: sanitize, mirror into the open
    /// pane, write through to the vault state file immediately, then
    /// rebuild / reheat / just repaint as the change requires.
    pub(crate) fn graph_apply_settings(
        &mut self,
        change: crate::graph_view::GraphChange,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut crate::graph::GraphSettings),
    ) {
        edit(&mut self.graph_settings);
        self.graph_settings = self.graph_settings.clone().sanitized();
        if let Some(state) = &mut self.graph {
            state.settings = self.graph_settings.clone();
        }
        self.persist_state(cx);
        match change {
            crate::graph_view::GraphChange::Rebuild => self.rebuild_graph(false, cx),
            crate::graph_view::GraphChange::Forces => {
                let generation = match &mut self.graph {
                    Some(state) => {
                        state.sim.set_forces(state.settings.forces());
                        state.generation += 1;
                        state.generation
                    }
                    None => return,
                };
                cx.notify();
                self.spawn_graph_settle(generation, cx);
            }
            crate::graph_view::GraphChange::Display => cx.notify(),
        }
    }

    /// Timelapse-lite: reveal nodes hub-first over ~1s (the layout
    /// itself is already settled underneath).
    pub(crate) fn graph_animate(&mut self, cx: &mut Context<Self>) {
        let generation = match &mut self.graph {
            Some(state) if !state.graph.is_empty() => {
                state.reveal = Some(0.0);
                state.reveal_generation += 1;
                state.reveal_generation
            }
            _ => {
                self.show_notice("Open the graph to animate it", cx);
                return;
            }
        };
        cx.notify();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(FRAME).await;
                let done = this
                    .update(cx, |this, cx| {
                        let Some(state) = &mut this.graph else {
                            return true;
                        };
                        if state.reveal_generation != generation {
                            return true;
                        }
                        // Half the old 16ms step, twice as often:
                        // same ~0.93s reveal, 120Hz steps.
                        let next = state.reveal.unwrap_or(1.0) + 0.009;
                        state.reveal = if next >= 1.0 { None } else { Some(next) };
                        cx.notify();
                        state.reveal.is_none()
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
        })
        .detach();
    }

    /// Open whatever a graph node / relations row points at: a note
    /// opens, an unresolved target is created (Obsidian-style), a tag
    /// jumps to the tags pane, an attachment is named in a notice.
    pub(crate) fn graph_open_node(
        &mut self,
        kind: crate::graph::NodeKind,
        title: String,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        use crate::graph::NodeKind;
        match kind {
            NodeKind::Note => match self.note_index_for_path(&path) {
                Some(note) => {
                    self.graph = None;
                    self.show(note, cx);
                }
                None => {
                    self.show_notice("That note is no longer in the vault", cx);
                    self.rebuild_graph(false, cx);
                }
            },
            NodeKind::Unresolved => {
                self.graph = None;
                self.create_note_for_wikilink(&title, cx);
            }
            NodeKind::Tag => {
                self.graph = None;
                self.selected_tag = Some(title.trim_start_matches('#').to_string());
                self.show_in_left(LeftView::Tags, cx);
            }
            NodeKind::Attachment => {
                self.show_notice(format!("Attachment: {title}"), cx);
            }
        }
    }

    pub(crate) fn graph_fit(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.graph {
            state.fit();
            cx.notify();
        }
    }

    pub(crate) fn graph_refresh(&mut self, cx: &mut Context<Self>) {
        self.rebuild_graph(false, cx);
    }

    pub(super) fn graph_filter_changed(&mut self, query: String, cx: &mut Context<Self>) {
        let changed = match &mut self.graph {
            Some(state) if state.query != query => {
                state.query = query;
                true
            }
            _ => false,
        };
        if changed {
            self.rebuild_graph(false, cx);
        }
    }

    /// Rebuild the drawn graph from the vault index and restart the
    /// layout. `reset_view` recentres pan/zoom (mode/depth changes);
    /// a plain refresh or filter edit keeps the current framing.
    pub(super) fn rebuild_graph(&mut self, reset_view: bool, cx: &mut Context<Self>) {
        use crate::graph::{Graph, Simulation};
        use crate::graph_view::GraphMode;
        let Some(state) = &mut self.graph else {
            return;
        };
        let full = Graph::build(&self.index);
        let scoped = match state.mode {
            GraphMode::Global => full.clone(),
            GraphMode::Local => match state
                .center
                .as_deref()
                .and_then(|path| full.node_index(path))
            {
                Some(center) => full.local(center, state.settings.depth),
                None => full.cleared(),
            },
        };
        // The orphans toggle only applies globally: in a local graph
        // the centre may legitimately be the only, unlinked node.
        let mut filters = state.settings.filters();
        if state.mode == GraphMode::Local {
            filters.show_orphans = true;
        }
        let filtered = scoped.filtered_with(&state.query, &filters);
        let center_in_filtered = state
            .center
            .as_deref()
            .and_then(|path| filtered.node_index(path));
        let (graph, hidden) = filtered.capped(state.settings.max_nodes, center_in_filtered);
        state.center_index = state
            .center
            .as_deref()
            .and_then(|path| graph.node_index(path));
        state.sim = Simulation::with_forces(&graph, state.center_index, state.settings.forces());
        // Reveal order for the animate/timelapse-lite playback:
        // hubs first, then by title.
        let mut reveal_order: Vec<usize> = (0..graph.nodes.len()).collect();
        reveal_order.sort_by(|&a, &b| {
            graph.nodes[b]
                .degree
                .cmp(&graph.nodes[a].degree)
                .then_with(|| graph.nodes[a].title.cmp(&graph.nodes[b].title))
        });
        state.reveal_order = reveal_order;
        state.reveal = None;
        // Preserve hover across rebuilds (index build finishing,
        // refresh, filter edit) by node identity, not index.
        let hover_key = state
            .hovered
            .and_then(|i| state.graph.nodes.get(i))
            .map(|node| (node.kind, node.path.clone(), node.title.clone()));
        state.full = full;
        state.graph = graph;
        state.hidden_by_cap = hidden;
        state.hovered =
            if state.shot_hover_hub {
                state
                    .graph
                    .nodes
                    .iter()
                    .enumerate()
                    .max_by_key(|(_, node)| node.degree)
                    .map(|(index, _)| index)
            } else {
                hover_key.and_then(|(kind, path, title)| {
                    state.graph.nodes.iter().position(|node| {
                        node.kind == kind && node.path == path && node.title == title
                    })
                })
            };
        state.drag = None;
        state.menu = None;
        if reset_view {
            state.zoom = 1.0;
            state.pan = (0.0, 0.0);
            // Frame the settled layout (Fit) as the opening view.
            state.fit_pending = true;
        }
        state.generation += 1;
        let generation = state.generation;
        cx.notify();
        self.spawn_graph_settle(generation, cx);
    }

    /// Step the layout a few iterations per frame until it settles,
    /// so a large graph animates into place instead of freezing the
    /// UI on open. A rebuild (generation bump) or closing the pane
    /// stops the loop.
    pub(super) fn spawn_graph_settle(&mut self, generation: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(FRAME).await;
                let done = this
                    .update(cx, |this, cx| {
                        let Some(state) = &mut this.graph else {
                            return true;
                        };
                        if state.generation != generation {
                            return true;
                        }
                        let n = state.graph.nodes.len().max(1);
                        // Barnes-Hut ticks are O(n log n); a few per
                        // frame animates the settle (~1s) without
                        // janking, even at the node cap. Half the
                        // old 16ms chunk at twice the rate: same
                        // ticks/sec, half the sim cost per frame —
                        // the 8.3ms budget is what changed.
                        let iterations = (3_000 / n).clamp(2, 10);
                        let settled = state.sim.step(&state.graph, iterations);
                        // Only consume the pending fit once real
                        // nodes exist: opening the graph while the
                        // index builds settles an empty graph first,
                        // and that must not eat the framing.
                        if settled && state.fit_pending && !state.graph.nodes.is_empty() {
                            state.fit_pending = false;
                            state.fit();
                        }
                        cx.notify();
                        settled
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
        })
        .detach();
    }

    /// Right-click: node menu at the pointer; empty canvas fits.
    pub(crate) fn graph_context_menu(
        &mut self,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        let node = self
            .graph
            .as_ref()
            .and_then(|state| state.hit_test(position));
        match node {
            Some(index) => {
                if let Some(state) = &mut self.graph {
                    state.menu = Some((index, position));
                    state.hovered = Some(index);
                }
                cx.notify();
            }
            None => self.graph_fit(cx),
        }
    }

    pub(crate) fn graph_menu_close(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.graph
            && state.menu.take().is_some()
        {
            cx.notify();
        }
    }

    /// Menu: centre the local graph on this node.
    pub(crate) fn graph_open_local(&mut self, index: usize, cx: &mut Context<Self>) {
        let path = self
            .graph
            .as_ref()
            .and_then(|state| state.graph.nodes.get(index))
            .filter(|node| node.kind == crate::graph::NodeKind::Note)
            .map(|node| node.path.clone());
        if let Some(state) = &mut self.graph {
            state.menu = None;
            if let Some(path) = path {
                state.center = Some(path);
            }
        }
        self.graph_set_mode(crate::graph_view::GraphMode::Local, cx);
    }

    /// Menu: open controls with this node's relations.
    pub(crate) fn graph_menu_relations(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.graph {
            if let Some((index, _)) = state.menu.take() {
                state.hovered = Some(index);
            }
            state.show_controls = true;
        }
        cx.notify();
    }

    pub(crate) fn graph_mouse_down(
        &mut self,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = &mut self.graph {
            let node = state.hit_test(position);
            state.drag = Some(crate::graph_view::Drag {
                from: position,
                pan: state.pan,
                moved: false,
                node,
            });
        }
        cx.notify();
    }

    pub(crate) fn graph_mouse_move(
        &mut self,
        position: gpui::Point<gpui::Pixels>,
        dragging: bool,
        cx: &mut Context<Self>,
    ) {
        let mut spawn_generation = None;
        let Some(state) = &mut self.graph else {
            return;
        };
        if let Some(drag) = state.drag {
            if !dragging {
                return;
            }
            let dx = f32::from(position.x - drag.from.x);
            let dy = f32::from(position.y - drag.from.y);
            let first_move = !drag.moved && (dx.abs() > 4.0 || dy.abs() > 4.0);
            if first_move {
                state.drag = Some(crate::graph_view::Drag {
                    moved: true,
                    ..drag
                });
            }
            if let Some(node) = drag.node {
                // Dragging a node moves the node (neighbours
                // re-settle around it); dragging empty canvas pans.
                if drag.moved || first_move {
                    if let Some(layout) = state.layout_at(position) {
                        state.sim.drag_to(Some(node), layout);
                    }
                    if first_move {
                        spawn_generation = Some(state.generation);
                    }
                }
            } else {
                state.pan = (drag.pan.0 + dx, drag.pan.1 + dy);
            }
            cx.notify();
        } else {
            let hovered = state.hit_test(position);
            if hovered != state.hovered {
                state.hovered = hovered;
                cx.notify();
            }
        }
        if let Some(generation) = spawn_generation {
            self.spawn_graph_settle(generation, cx);
        }
    }

    pub(crate) fn graph_mouse_up(
        &mut self,
        _position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        let mut released_drag = false;
        let clicked = match &mut self.graph {
            Some(state) => {
                let drag = state.drag.take();
                if let Some(drag) = drag
                    && drag.moved
                    && drag.node.is_some()
                {
                    // Release the held node; let it settle back.
                    state.sim.drag_to(None, (0.0, 0.0));
                    state.sim.reheat(0.2);
                    released_drag = true;
                }
                drag.and_then(|drag| if drag.moved { None } else { drag.node })
            }
            None => None,
        };
        if released_drag {
            let generation = self.graph.as_ref().map_or(0, |state| state.generation);
            self.spawn_graph_settle(generation, cx);
        }
        if let Some(index) = clicked {
            let node = self
                .graph
                .as_ref()
                .and_then(|state| state.graph.nodes.get(index))
                .map(|node| (node.kind, node.title.clone(), node.path.clone()));
            if let Some((kind, title, path)) = node {
                self.graph_open_node(kind, title, path, cx);
                return;
            }
        }
        cx.notify();
    }

    pub(crate) fn graph_drag_cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.graph
            && state.drag.take().is_some()
        {
            state.sim.drag_to(None, (0.0, 0.0));
            cx.notify();
        }
    }

    pub(crate) fn graph_zoom_at(
        &mut self,
        position: gpui::Point<gpui::Pixels>,
        factor: f32,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = &mut self.graph {
            state.zoom_at(position, factor);
            cx.notify();
        }
    }

    // ---- kanban -----------------------------------------------------------
    //
    // Thin host half for `kanban.rs`: the board logic lives there and
    // reaches the note store through these. Board edits write through
    // `apply_task_source`, so dirty/autosave/recovery behave as typing.

    /// `(frontmatter, body)` for a note, loading it first.
    pub(crate) fn kanban_note_parts(&mut self, note: usize) -> Option<(Option<String>, String)> {
        self.ensure_loaded(note);
        self.notes
            .get(note)
            .map(|note| (note.frontmatter.clone(), note.source.clone()))
    }

    pub(crate) fn kanban_note_title(&self, note: usize) -> String {
        self.note_title(note)
    }

    /// Commit the editor's live text into the note store.
    pub(crate) fn kanban_commit_note(&mut self, note: usize, cx: &Context<Self>) {
        self.commit(note, cx);
    }

    /// Create a board note from full file contents and open it.
    /// In a vault it is a real file (collision-safe, like capture);
    /// without one it is an untitled buffer, like a new note.
    pub(crate) fn kanban_create_note(
        &mut self,
        contents: &str,
        cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        let note = match self.vault_path.clone() {
            Some(vault) => {
                let contents = contents.to_string();
                let (note, _) = self.create_note_file(&vault, cx, |attempt| {
                    let stem = match attempt {
                        0 => "Untitled Board".to_string(),
                        n => format!("Untitled Board {n}"),
                    };
                    (stem, contents.clone())
                })?;
                // `create_note_file` registers the whole file as the
                // body; split the frontmatter back out so the editor
                // and the board detection see the note's real shape.
                let (frontmatter, body) = frontmatter::split(contents.as_str());
                if let Some(entry) = self.notes.get_mut(note) {
                    entry.frontmatter = frontmatter;
                    entry.source = body;
                }
                note
            }
            None => {
                let (frontmatter, body) = frontmatter::split(contents);
                let id = self.notes.len();
                self.notes.push(Note {
                    id: NoteId::next(),
                    title: "Untitled Board".to_string(),
                    source: body,
                    frontmatter,
                    folder: None,
                    path: None,
                });
                id
            }
        };
        self.show(note, cx);
        Ok(note)
    }

    /// Open a board file by path (screenshot hook; also the shape a
    /// future "open board" command wants).
    pub(crate) fn kanban_seed_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if let Some(note) = self.note_index_for_path(&path) {
            self.show(note, cx);
            return;
        }
        let Ok(contents) = std::fs::read_to_string(&path) else {
            self.show_notice(format!("Could not read {}", path.display()), cx);
            return;
        };
        let title = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("Board")
            .to_string();
        let (frontmatter, body) = frontmatter::split(&contents);
        let note = self.register_note_at_path(&path, &title, body, frontmatter);
        self.show(note, cx);
    }
}
