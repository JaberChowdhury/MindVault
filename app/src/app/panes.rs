//! `NotesApp` methods: panes.
//! Split mechanically from `app.rs` (Wave 7 architecture);
//! the methods are unchanged, only their visibility widened to
//! `pub(super)` so sibling modules and `app.rs` can call them.

use super::*;

impl NotesApp {
    // ---- split panes & workspaces ---------------------------------------
    //
    // Two panes, swap model (see `SplitPane`): `tabs` is the focused
    // pane, `split.other` the unfocused one. Every mutation below
    // persists immediately (write-through), so the layout on disk is
    // always the layout on screen. Dragging a tab between panes
    // rides Bezel's `ui::docking` (see `drop_tab`); nested splits
    // beyond two panes are not supported — an edge drop on a split
    // window re-axes instead. Pin/stack/group state swaps with the
    // strips (see `tab_state.rs`).

    /// Every note with a tab in either pane, focused pane first.
    pub(super) fn all_tab_notes(&self) -> Vec<usize> {
        let mut ids: Vec<NoteId> = self.tabs.tabs().to_vec();
        if let Some(split) = &self.split {
            for id in split.other.tabs() {
                if !ids.contains(id) {
                    ids.push(*id);
                }
            }
        }
        ids.iter().filter_map(|id| self.note_index(*id)).collect()
    }

    pub(super) fn note_in_other_pane(&self, note: usize) -> bool {
        let Some(id) = self.note_id(note) else {
            return false;
        };
        self.split
            .as_ref()
            .is_some_and(|split| split.other.contains(&id))
    }

    /// The two strips in visual order: (first/left-or-top, second).
    pub(super) fn visual_strips(&self) -> (Strip<NoteId>, Option<Strip<NoteId>>) {
        match &self.split {
            None => (self.tabs.clone(), None),
            Some(split) if split.focused_second => (split.other.clone(), Some(self.tabs.clone())),
            Some(split) => (self.tabs.clone(), Some(split.other.clone())),
        }
    }

    /// Pin/stack/group state for the pane painting on the given
    /// visual side (`false` when unsplit).
    pub(super) fn tab_state_for(&self, visual_second: bool) -> &crate::tab_state::PaneTabState {
        match &self.split {
            Some(split) if split.focused_second != visual_second => &split.other_state,
            _ => &self.tab_state,
        }
    }

    /// The two panes' tab states in visual order, like
    /// [`Self::visual_strips`].
    pub(super) fn visual_tab_states(
        &self,
    ) -> (
        crate::tab_state::PaneTabState,
        Option<crate::tab_state::PaneTabState>,
    ) {
        match &self.split {
            None => (self.tab_state.clone(), None),
            Some(split) if split.focused_second => {
                (split.other_state.clone(), Some(self.tab_state.clone()))
            }
            Some(split) => (self.tab_state.clone(), Some(split.other_state.clone())),
        }
    }

    /// Is `note` pinned in any pane holding it? Close-all uses
    /// this so a note pinned in one pane is not closed out from
    /// under that pane via the other.
    pub(super) fn note_pinned_anywhere(&self, note: usize) -> bool {
        let Some(id) = self.note_id(note) else {
            return false;
        };
        self.tab_state.is_pinned(id)
            || self
                .split
                .as_ref()
                .is_some_and(|split| split.other_state.is_pinned(id))
    }

    /// Split the editor: the new pane duplicates the active note (as
    /// Obsidian does) and takes focus. Splitting again only changes
    /// the direction — nested panes are not supported yet.
    pub(crate) fn split_pane(&mut self, axis: crate::layout::SplitAxis, cx: &mut Context<Self>) {
        if let Some(split) = &mut self.split {
            if split.axis == axis {
                self.show_notice("Already split — nested panes are not supported yet", cx);
                return;
            }
            split.axis = axis;
            self.persist_state(cx);
            cx.notify();
            return;
        }
        let mut new_pane = Strip::new();
        if let Some(active) = self.active_note() {
            self.ensure_open(active, cx);
        }
        if let Some(id) = self.active_note_id() {
            new_pane.open(id);
        }
        let other = std::mem::replace(&mut self.tabs, new_pane);
        // The original pane keeps its pin/stack/group state; the
        // new pane inherits stacked mode and the duplicated tab's
        // pin/group, so splitting never silently unpins the note
        // it duplicated.
        let other_state = std::mem::replace(
            &mut self.tab_state,
            crate::tab_state::PaneTabState::default(),
        );
        self.tab_state.stacked = other_state.stacked;
        if let Some(id) = self.tabs.active().copied() {
            if other_state.is_pinned(id) {
                self.tab_state.set_pinned(id, true);
            }
            if let Some(group) = other_state.group_of(id).cloned() {
                let group_id = group.id.clone();
                self.tab_state.restore_group(group);
                self.tab_state.assign(id, Some(&group_id));
            }
        }
        self.split = Some(SplitPane {
            axis,
            ratio: 0.5,
            focused_second: true,
            other,
            other_state,
            other_history: Vec::new(),
            other_history_at: 0,
        });
        self.graph = None;
        self.attachment_preview = None;
        self.history_tab_active = false;
        self.pane_close_guard_armed = false;
        self.pending_focus = self.tabs.active().copied();
        self.ensure_split_editor(cx);
        self.persist_state(cx);
        cx.notify();
    }

    /// A tab dropped on a pane (Bezel `ui::docking`): centre/bar
    /// joins that pane's strip, an edge splits there (unsplit) or
    /// moves the tab to that side and re-axes (already split —
    /// two panes is the model, so no nesting). Returns the visual
    /// side the tab landed on, or `None` to reject the drop and
    /// send the tab home (same-pane join is reorder's job, a lone
    /// tab cannot split away from itself, group chips stay put).
    pub(super) fn drop_tab(
        &mut self,
        drop: &ui::docking::Drop<bool, NoteId>,
        cx: &mut Context<Self>,
    ) -> Option<bool> {
        let id = drop.item;
        // The statistics tab drags like any tab; group chips
        // (also note-less) are rejected just below.
        let note = self.note_index(id);
        if note.is_none() && !self.is_stats_tab(id) && self.feat_tab_kind(id).is_none() {
            return None;
        }
        // Group chips ride the strip as pseudo-tabs; they are not
        // notes and do not move between panes.
        if self.tab_state.chip_group(id).is_some()
            || self
                .split
                .as_ref()
                .is_some_and(|split| split.other_state.chip_group(id).is_some())
        {
            return None;
        }
        let edge = edge_layout(drop.zone);
        match self.split.take() {
            None => {
                // Unsplit: only an edge drop does anything, and
                // only when another tab stays behind.
                let (axis, dest_second) = edge?;
                if self.tabs.len() <= 1 || !self.tabs.contains(&id) {
                    return None;
                }
                let mut remaining = self.tabs.clone();
                remaining.close(&id);
                let mut remaining_state = self.tab_state.clone();
                let mut new_state = crate::tab_state::PaneTabState::default();
                new_state.stacked = remaining_state.stacked;
                remaining_state.transfer_to(&mut new_state, id);
                let mut new_pane = Strip::new();
                new_pane.open(id);
                self.tabs = new_pane;
                self.tab_state = new_state;
                self.split = Some(SplitPane {
                    axis,
                    ratio: 0.5,
                    focused_second: dest_second,
                    other: remaining,
                    other_state: remaining_state,
                    other_history: Vec::new(),
                    other_history_at: 0,
                });
                self.finish_tab_drop(id, note, cx);
                Some(dest_second)
            }
            Some(split) => {
                // Work in visual order, then hand back in swap form
                // with the destination pane focused.
                let (mut first, mut second) = if split.focused_second {
                    (split.other.clone(), self.tabs.clone())
                } else {
                    (self.tabs.clone(), split.other.clone())
                };
                let (mut first_state, mut second_state) = if split.focused_second {
                    (split.other_state.clone(), self.tab_state.clone())
                } else {
                    (self.tab_state.clone(), split.other_state.clone())
                };
                let source_second = if second.contains(&id) && !first.contains(&id) {
                    true
                } else if first.contains(&id) {
                    false
                } else {
                    self.split = Some(split);
                    return None;
                };
                let dest_second = drop.pane;
                if source_second == dest_second {
                    // Same pane: join is reorder's job; an edge
                    // drop just re-axes the split.
                    let Some((axis, _)) = edge else {
                        self.split = Some(split);
                        return None;
                    };
                    let mut split = split;
                    if split.axis == axis {
                        self.split = Some(split);
                        return None;
                    }
                    split.axis = axis;
                    let focused_second = split.focused_second;
                    self.split = Some(split);
                    self.persist_state(cx);
                    cx.notify();
                    return Some(focused_second);
                }
                move_tab_between(
                    &mut first,
                    &mut second,
                    &mut first_state,
                    &mut second_state,
                    id,
                    dest_second,
                );
                let (dest, dest_state, source, source_state) = if dest_second {
                    (second, second_state, first, first_state)
                } else {
                    (first, first_state, second, second_state)
                };
                // An edge drop also says which side the destination
                // pane sits on and which way the split runs; the
                // panes swap sides to match rather than nesting.
                let (axis, focused_second) = match edge {
                    Some((axis, side)) => (axis, side),
                    None => (split.axis, dest_second),
                };
                self.tabs = dest;
                self.tab_state = dest_state;
                if source.is_empty() {
                    // The source pane emptied into the destination:
                    // back to one pane, nothing closed or lost.
                    self.split = None;
                    self.split_editor = None;
                    self.finish_tab_drop(id, note, cx);
                    return Some(false);
                }
                self.split = Some(SplitPane {
                    axis,
                    ratio: split.ratio,
                    focused_second,
                    other: source,
                    other_state: source_state,
                    other_history: Vec::new(),
                    other_history_at: 0,
                });
                self.finish_tab_drop(id, note, cx);
                Some(focused_second)
            }
        }
    }

    /// Shared tail of a tab drop: focus the landed tab, clear the
    /// surfaces a split change invalidates, persist write-through.
    fn finish_tab_drop(&mut self, id: NoteId, note: Option<usize>, cx: &mut Context<Self>) {
        if let Some(note) = note {
            self.ensure_open(note, cx);
        }
        self.graph = None;
        self.attachment_preview = None;
        self.history_tab_active = false;
        self.pane_close_guard_armed = false;
        self.pending_focus = Some(id);
        self.ensure_split_editor(cx);
        self.persist_state(cx);
        cx.notify();
    }

    /// Focus the pane on the given visual side (`true` = right/down).
    pub(super) fn focus_pane(&mut self, second: bool, cx: &mut Context<Self>) {
        let Some(split) = &mut self.split else {
            return;
        };
        if split.focused_second == second {
            return;
        }
        std::mem::swap(&mut self.tabs, &mut split.other);
        std::mem::swap(&mut self.tab_state, &mut split.other_state);
        std::mem::swap(&mut self.history, &mut split.other_history);
        std::mem::swap(&mut self.history_at, &mut split.other_history_at);
        split.focused_second = second;
        self.pane_close_guard_armed = false;
        self.pending_focus = self.tabs.active().copied();
        self.ensure_split_editor(cx);
        self.persist_state(cx);
        cx.notify();
    }

    pub(super) fn focus_other_pane(&mut self, cx: &mut Context<Self>) {
        match &self.split {
            Some(split) => {
                let second = !split.focused_second;
                self.focus_pane(second, cx);
            }
            None => self.show_notice("No second pane — split right or down first", cx),
        }
    }

    /// Close the pane on the given visual side. Notes that only live
    /// in that pane are committed and dropped, guarded like tab
    /// close when dirty; notes also open in the surviving pane stay.
    pub(super) fn close_pane_at(&mut self, second: bool, cx: &mut Context<Self>) {
        if self.split.is_none() {
            self.show_notice("Only one pane is open", cx);
            return;
        }
        self.focus_pane(second, cx);
        let Some(split) = &self.split else {
            return;
        };
        // Pinned tabs that live only in this pane block closing
        // it, like they block close-all: unpin (or move) first.
        let pinned_exclusive = self
            .tabs
            .tabs()
            .iter()
            .filter(|id| !split.other.contains(id) && self.tab_state.is_pinned(**id))
            .count();
        if pinned_exclusive > 0 {
            self.show_notice(
                format!(
                    "This pane has {pinned_exclusive} pinned tab{} — unpin {} before closing the pane",
                    if pinned_exclusive == 1 { "" } else { "s" },
                    if pinned_exclusive == 1 { "it" } else { "them" },
                ),
                cx,
            );
            return;
        }
        let exclusive: Vec<usize> = self
            .tabs
            .tabs()
            .iter()
            .copied()
            .filter(|id| !split.other.contains(id))
            .filter_map(|id| self.note_index(id))
            .collect();
        let dirty: Vec<usize> = exclusive
            .iter()
            .copied()
            .filter(|note| self.dirty.contains(note))
            .collect();
        if !dirty.is_empty() && !self.pane_close_guard_armed {
            if self.autosave.enabled() {
                let failures: Vec<String> = dirty
                    .iter()
                    .filter_map(|note| self.save_note(*note, cx).err())
                    .collect();
                if failures.is_empty() {
                    self.refresh_git_status(cx);
                } else {
                    self.pane_close_guard_armed = true;
                    self.save_status = Some(format!(
                        "{}. Close the pane again to discard the unsaved changes.",
                        failures.join("; ")
                    ));
                    cx.notify();
                    return;
                }
            } else {
                self.pane_close_guard_armed = true;
                self.show_notice(
                    "This pane has unsaved changes (autosave is off). Save first, or close the pane again to discard them.",
                    cx,
                );
                return;
            }
        }
        for note in &exclusive {
            self.commit(*note, cx);
            self.open.remove(note);
            self.dirty.remove(note);
            self.autosave.cancel(*note);
        }
        if let Some(split) = self.split.take() {
            self.tabs = split.other;
            self.tab_state = split.other_state;
        }
        self.split_editor = None;
        self.pane_close_guard_armed = false;
        self.pending_focus = self.tabs.active().copied();
        self.schedule_recovery_sync(cx);
        self.persist_state(cx);
        cx.notify();
    }

    pub(super) fn close_pane(&mut self, cx: &mut Context<Self>) {
        match &self.split {
            Some(split) => {
                let second = split.focused_second;
                self.close_pane_at(second, cx);
            }
            None => self.show_notice("Only one pane is open", cx),
        }
    }

    /// When the same note is in front of both panes, give the
    /// unfocused pane its own editor entity over the shared
    /// document, so cursor/scroll/mode do not fight. The focused
    /// pane always paints `open[note].editor`.
    pub(super) fn ensure_split_editor(&mut self, cx: &mut Context<Self>) {
        let Some(split) = &self.split else {
            return;
        };
        let focused = self.tabs.active().copied();
        let unfocused = split.other.active().copied();
        let (Some(id), true) = (focused, focused.is_some() && focused == unfocused) else {
            return;
        };
        if self
            .split_editor
            .as_ref()
            .is_some_and(|(cached, _)| *cached == id)
        {
            return;
        }
        let Some(note) = self.note_index(id) else {
            return;
        };
        self.ensure_open(note, cx);
        let Some(document) = self.open.get(&note).map(|open| open.document.clone()) else {
            return;
        };
        let scroll = ScrollHandle::new();
        let base = self.note_dir(note);
        let editor = cx.new({
            let document = document.clone();
            let scroll = scroll.clone();
            move |cx| {
                let editor = Editor::for_document(document, cx)
                    .with_scroll(scroll)
                    .with_chrome(editor::Chrome {
                        mention: true,
                        ..editor::Chrome::default()
                    });
                match base {
                    Some(base) => editor.with_base(base),
                    None => editor,
                }
            }
        });
        self.register_editor_target(note, editor.entity_id(), cx);
        self.wire_editor_vim(&editor, cx);
        self.install_ghost_provider(&editor, cx);
        let fold_settings = self.fold_settings();
        let (focus_mode, line_numbers) = (self.settings.focus_mode, self.settings.line_numbers);
        let indent_settings = self.indent_settings();
        let persisted = self.persisted_folds(note);
        editor.update(cx, |editor, cx| {
            editor.set_focus_mode(focus_mode, cx);
            editor.set_line_numbers(line_numbers, cx);
            editor.set_fold_settings(fold_settings, cx);
            editor.set_indent_settings(indent_settings, cx);
            let roots = crate::folding::restore(&editor.doc().blocks, &persisted);
            editor.set_folded_blocks(roots, cx);
        });
        cx.subscribe(
            &editor,
            move |this, editor, event: &editor::EditorEvent, cx| {
                if matches!(event, editor::EditorEvent::FoldsChanged) {
                    this.note_folds_changed(note, &editor, cx);
                }
            },
        )
        .detach();
        // Font slot follows the form, as in `ensure_open`.
        cx.subscribe(&editor, |this, editor, event: &editor::EditorEvent, cx| {
            if matches!(event, editor::EditorEvent::ModeChanged(_)) {
                this.refresh_spellcheck_editor(&editor, cx);
                this.apply_font_to_editor(&editor, cx);
            }
        })
        .detach();
        let view = match self.open.get(&note) {
            Some(open) => crate::reading::TabView::mirroring(&open.view, cx),
            None => crate::reading::TabView::new(cx),
        };
        // The duplicate editor starts in blocks form; put it in
        // the form the mirrored face needs (live preview/source).
        let editor_mode = view.mode.editor_mode();
        if editor_mode != editor::Mode::Blocks {
            editor.update(cx, |editor, cx| editor.set_mode(editor_mode, cx));
        }
        self.split_editor = Some((
            id,
            OpenNote {
                document,
                editor: editor.clone(),
                scroll,
                scroll_bar: scroll::ScrollbarState::new(Painter::of(cx)),
                view,
            },
        ));
        self.apply_font_to_editor(&editor, cx);
        self.refresh_spellcheck_editor(&editor, cx);
    }

    pub(super) fn left_view_name(&self) -> &'static str {
        match self.left_view {
            LeftView::Files => "files",
            LeftView::Search => "search",
            LeftView::Bookmarks => "bookmarks",
            LeftView::Tags => "tags",
            LeftView::Calendar => "calendar",
            LeftView::Git => "git",
            LeftView::Reports => "reports",
            LeftView::Ai => "ai",
        }
    }

    pub(super) fn right_tab_name(&self) -> &'static str {
        match self.right_tab {
            RightTab::Outline => "outline",
            RightTab::Backlinks => "backlinks",
            RightTab::Links => "links",
            RightTab::Related => "related",
            RightTab::Properties => "properties",
            RightTab::Tasks => "tasks",
        }
    }

    /// Snapshot the live layout in persisted (vault-relative) form.
    pub(super) fn capture_layout(
        &self,
        relativize: &dyn Fn(&Path) -> String,
    ) -> crate::layout::Layout {
        let path_of = |id: NoteId| {
            if self.is_stats_tab(id) {
                return Some(crate::layout::STATS_TAB_PATH.to_string());
            }
            // Board tabs persist by their `.todo` path and
            // restore as board tabs, never notes.
            if let Some(path) = self.todo_tab_path(id) {
                return Some(relativize(&path));
            }
            self.note_index(id)
                .and_then(|note| self.notes.get(note))
                .and_then(|note| note.path.as_deref().map(relativize))
        };
        let pane = |strip: &Strip<NoteId>,
                    state: &crate::tab_state::PaneTabState|
         -> crate::layout::PaneLayout {
            crate::layout::PaneLayout {
                tabs: strip.tabs().iter().filter_map(|id| path_of(*id)).collect(),
                active: strip.active().and_then(|id| path_of(*id)),
                // Pins/groups persist by path like tabs do; a
                // pathless (untitled) tab's pin/group is session
                // state and drops out here, as its tab does.
                pinned: state
                    .pinned()
                    .iter()
                    .filter_map(|id| path_of(*id))
                    .collect(),
                stacked: state.stacked,
                groups: state.groups().to_vec(),
                group_assignments: strip
                    .tabs()
                    .iter()
                    .filter_map(|id| {
                        let group = state.group_of(*id)?;
                        Some((path_of(*id)?, group.id.clone()))
                    })
                    .collect(),
                // Per-tab view mode, stored for every tab
                // (blocks/live/source/reading): a tab explicitly
                // left in the block editor must reopen there even
                // when the default editing mode is live preview
                // or source, so the default face stores its
                // spelling too instead of storing nothing.
                modes: strip
                    .tabs()
                    .iter()
                    .filter_map(|id| {
                        let note = self.note_index(*id)?;
                        let mode = self.view_mode_of(note);
                        path_of(*id).map(|path| (path, mode.as_str().to_string()))
                    })
                    .collect(),
            }
        };
        let (first, second) = self.visual_strips();
        let (first_state, second_state) = self.visual_tab_states();
        crate::layout::Layout {
            first: pane(&first, &first_state),
            second: match (&second, &second_state) {
                (Some(strip), Some(state)) => Some(pane(strip, state)),
                _ => None,
            },
            axis: self
                .split
                .as_ref()
                .map(|split| split.axis)
                .unwrap_or(crate::layout::SplitAxis::Right),
            ratio: self
                .split
                .as_ref()
                .map(|split| crate::layout::clamp_ratio(split.ratio))
                .unwrap_or(0.5),
            focused_second: self
                .split
                .as_ref()
                .is_some_and(|split| split.focused_second),
            left_open: self.left_open,
            left_width: self.left_width,
            left_view: Some(self.left_view_name().to_string()),
            right_open: self.right_open,
            right_width: self.right_width,
            right_tab: Some(self.right_tab_name().to_string()),
        }
        .sanitized()
    }

    /// Apply a persisted layout: panes/tabs (paths that no longer
    /// resolve are skipped), sidebars, focus. Used by vault restore
    /// and by loading a named workspace.
    pub(super) fn apply_layout(&mut self, layout: &crate::layout::Layout, cx: &mut Context<Self>) {
        let layout = layout.clone().sanitized();
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        let strip_for = |this: &mut Self,
                         pane: &crate::layout::PaneLayout,
                         cx: &mut Context<Self>| {
            let mut strip = Strip::new();
            let id_for = |this: &mut Self, stored: &str| {
                if stored == crate::layout::STATS_TAB_PATH {
                    return Some(this.stats_tab_id);
                }
                let resolved = crate::vault_config::resolve_stored_path(&vault, stored);
                if crate::todo_format::is_todo_path(&resolved) {
                    if !resolved.is_file() {
                        return None;
                    }
                    if let Some((id, _)) = this.todo_tabs.iter().find(|(_, path)| *path == resolved)
                    {
                        return Some(*id);
                    }
                    let id = NoteId::next();
                    this.todo_tabs.push((id, resolved));
                    return Some(id);
                }
                this.note_index_for_path(&resolved)
                    .and_then(|note| this.note_id(note))
            };
            for stored in &pane.tabs {
                if stored == crate::layout::STATS_TAB_PATH {
                    strip.open(this.stats_tab_id);
                    continue;
                }
                let resolved = crate::vault_config::resolve_stored_path(&vault, stored);
                if crate::todo_format::is_todo_path(&resolved) {
                    if resolved.is_file() {
                        this.register_todo_attachment(&resolved);
                        if let Some(id) = id_for(this, stored) {
                            strip.open(id);
                        }
                    }
                    continue;
                }
                if let Some(note) = this.note_index_for_path(&resolved) {
                    this.ensure_open(note, cx);
                    // Restore the tab's face before it
                    // paints; the caller persists. A legacy
                    // `live-preview` spelling parses as the
                    // block editor (see `reading.rs`).
                    if let Some(stored) = pane.modes.get(stored) {
                        let mode = crate::reading::ViewMode::parse(stored);
                        this.set_view_mode_for(note, mode, cx);
                    }
                    if let Some(id) = this.note_id(note) {
                        strip.open(id);
                    }
                }
            }
            if let Some(active) = pane.active.as_deref()
                && let Some(id) = id_for(this, active)
                && strip.contains(&id)
            {
                strip.open(id);
            }
            // Pin/stack/group state, resolved by path like the
            // tabs; entries whose note is gone are pruned.
            let mut state = crate::tab_state::PaneTabState::default();
            state.stacked = pane.stacked;
            for group in &pane.groups {
                state.restore_group(group.clone());
            }
            for stored in &pane.pinned {
                if let Some(id) = id_for(this, stored)
                    && strip.contains(&id)
                {
                    state.set_pinned(id, true);
                }
            }
            for (stored, group_id) in &pane.group_assignments {
                if let Some(id) = id_for(this, stored)
                    && strip.contains(&id)
                {
                    state.assign(id, Some(group_id));
                }
            }
            state.prune(strip.tabs());
            (strip, state)
        };
        let (first, first_state) = strip_for(self, &layout.first, cx);
        let second = layout
            .second
            .as_ref()
            .map(|pane| strip_for(self, pane, cx))
            .filter(|(strip, _)| !strip.is_empty());
        match second {
            Some((second, second_state)) if layout.focused_second => {
                self.tabs = second;
                self.tab_state = second_state;
                self.split = Some(SplitPane {
                    axis: layout.axis,
                    ratio: layout.ratio,
                    focused_second: true,
                    other: first,
                    other_state: first_state,
                    other_history: Vec::new(),
                    other_history_at: 0,
                });
            }
            Some((second, second_state)) => {
                self.tabs = first;
                self.tab_state = first_state;
                self.split = Some(SplitPane {
                    axis: layout.axis,
                    ratio: layout.ratio,
                    focused_second: false,
                    other: second,
                    other_state: second_state,
                    other_history: Vec::new(),
                    other_history_at: 0,
                });
            }
            None => {
                self.tabs = first;
                self.tab_state = first_state;
                self.split = None;
            }
        }
        self.left_open = layout.left_open;
        self.left_width = layout.left_width.clamp(SIDEBAR_MIN, SIDEBAR_MAX);
        self.right_open = layout.right_open;
        self.right_width = layout.right_width.clamp(SIDEBAR_MIN, SIDEBAR_MAX);
        self.snap_sidebar_anims();
        self.left_view = match layout.left_view.as_deref() {
            Some("search") => LeftView::Search,
            Some("bookmarks") => LeftView::Bookmarks,
            Some("tags") => LeftView::Tags,
            Some("calendar") => LeftView::Calendar,
            Some("git") => LeftView::Git,
            Some("reports") => LeftView::Reports,
            Some("ai") => LeftView::Ai,
            _ => LeftView::Files,
        };
        self.right_tab = match layout.right_tab.as_deref() {
            Some("backlinks") => RightTab::Backlinks,
            Some("links") => RightTab::Links,
            Some("related") => RightTab::Related,
            Some("properties") => RightTab::Properties,
            _ => RightTab::Outline,
        };
        self.graph = None;
        self.attachment_preview = None;
        self.history_tab_active = false;
        self.pane_close_guard_armed = false;
        self.split_editor = None;
        self.pending_focus = self.tabs.active().copied();
        self.ensure_split_editor(cx);
        // A restored active board tab loads its board pane
        // (empty file auto-inits there), not a note editor.
        if let Some(active) = self.tabs.active().copied()
            && let Some(board) = self.todo_tab_path(active)
        {
            self.open_todo_path(board, cx);
        }
    }

    // ---- workspaces ------------------------------------------------------

    pub(crate) fn open_workspace_switcher(&mut self, cx: &mut Context<Self>) {
        if self.vault_path.is_none() {
            self.show_notice("Open a vault to use workspaces", cx);
            return;
        }
        let name = self.active_workspace.clone().unwrap_or_default();
        self.workspace_name_field
            .update(cx, |field, cx| field.set_content(name, cx));
        self.workspace_switcher_open = true;
        self.workspace_focus_next = true;
        cx.notify();
    }

    pub(super) fn close_workspace_switcher(&mut self, cx: &mut Context<Self>) {
        if self.workspace_switcher_open {
            self.workspace_switcher_open = false;
            cx.notify();
        }
    }

    /// Save the live layout under the name in the switcher's field
    /// (overwriting a same-named workspace), write-through.
    pub(super) fn save_workspace(&mut self, cx: &mut Context<Self>) {
        let name = self.workspace_name_field.read(cx).content().to_string();
        if name.trim().is_empty() {
            self.show_notice("Name the workspace first", cx);
            return;
        }
        let relativize = |path: &Path| match self.vault_path.as_deref() {
            Some(vault) => crate::vault_config::relativize(vault, path),
            None => path.to_string_lossy().to_string(),
        };
        let layout = self.capture_layout(&relativize);
        match crate::layout::upsert_workspace(&mut self.workspaces, &name, layout) {
            Some(stored) => {
                self.active_workspace = Some(stored.clone());
                self.workspace_switcher_open = false;
                self.persist_state(cx);
                self.show_notice(format!("Workspace \u{201c}{stored}\u{201d} saved"), cx);
            }
            None => self.show_notice("Name the workspace first", cx),
        }
    }

    pub(super) fn load_workspace(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(workspace) = self
            .workspaces
            .iter()
            .find(|workspace| workspace.name == name)
            .cloned()
        else {
            return;
        };
        self.apply_layout(&workspace.layout, cx);
        self.active_workspace = Some(workspace.name.clone());
        self.workspace_switcher_open = false;
        self.persist_state(cx);
        self.show_notice(
            format!("Workspace \u{201c}{}\u{201d} loaded", workspace.name),
            cx,
        );
    }

    pub(super) fn delete_workspace(&mut self, name: &str, cx: &mut Context<Self>) {
        if crate::layout::remove_workspace(&mut self.workspaces, name) {
            if self.active_workspace.as_deref() == Some(name) {
                self.active_workspace = None;
            }
            self.persist_state(cx);
            cx.notify();
        }
    }

    /// After notes were deleted, drop their tabs from the unfocused
    /// pane and collapse a pane that lost its last tab. Tabs name
    /// notes by id, so survivors need no remapping — only the
    /// deleted ids are pruned.
    pub(super) fn prune_other_pane(&mut self, removed: &HashSet<NoteId>) {
        self.split_editor = None;
        for id in removed {
            self.tab_state.forget(*id);
        }
        let Some(split) = &mut self.split else {
            return;
        };
        let order: Vec<NoteId> = split
            .other
            .tabs()
            .iter()
            .copied()
            .filter(|id| !removed.contains(id))
            .collect();
        let active = split
            .other
            .active()
            .copied()
            .filter(|id| !removed.contains(id));
        let mut strip = Strip::from_iter(order.clone());
        if let Some(active) = active.or_else(|| order.last().copied()) {
            strip.open(active);
        }
        split.other = strip;
        split.other_state.prune(split.other.tabs());
        if split.other.is_empty() {
            self.split = None;
        } else if self.tabs.is_empty() {
            if let Some(split) = self.split.take() {
                self.tabs = split.other;
                self.tab_state = split.other_state;
            }
        }
    }

    // ---- pinned / stacked / grouped tabs --------------------------------
    //
    // All of these act on the focused pane (callers focus the
    // tab's pane first, as tab clicks do) and persist write-through
    // via `persist_state`, which captures pin/stack/group state
    // into the per-vault layout.

    /// Pin/unpin one tab in the focused pane.
    pub(super) fn toggle_pin_tab_id(&mut self, id: NoteId, cx: &mut Context<Self>) {
        if !self.tabs.contains(&id) {
            self.show_notice("Open the tab first", cx);
            return;
        }
        let title = if self.is_stats_tab(id) {
            "Vault statistics".to_string()
        } else if let Some(kind) = self.feat_tab_kind(id) {
            kind.title().to_string()
        } else {
            self.note_index(id)
                .map(|note| self.note_title(note))
                .unwrap_or_default()
        };
        let pinned = self.tab_state.toggle_pin(id);
        self.persist_state(cx);
        self.show_notice(
            if pinned {
                format!("Pinned \u{201c}{title}\u{201d} \u{2014} it can't be closed until unpinned")
            } else {
                format!("Unpinned \u{201c}{title}\u{201d}")
            },
            cx,
        );
    }

    pub(super) fn toggle_pin_active_tab(&mut self, cx: &mut Context<Self>) {
        match self.active_note_id() {
            Some(id) => self.toggle_pin_tab_id(id, cx),
            None => self.show_notice("Open a tab first", cx),
        }
    }

    /// Obsidian's stacked tabs for the focused pane: every tab
    /// becomes a sliding column. Turning it on opens every tab's
    /// document so each column paints its note, not a placeholder.
    pub(super) fn toggle_stacked_tabs(&mut self, cx: &mut Context<Self>) {
        self.tab_state.stacked = !self.tab_state.stacked;
        if self.tab_state.stacked {
            self.ensure_stacked_open(cx);
            self.stacked_reveal.set(true);
        }
        self.persist_state(cx);
        self.show_notice(
            if self.tab_state.stacked {
                "Stacked tabs on — tabs slide as columns"
            } else {
                "Stacked tabs off"
            },
            cx,
        );
    }

    /// Open every focused-pane tab's document (stacked columns
    /// paint them all). Already-open notes are untouched.
    pub(super) fn ensure_stacked_open(&mut self, cx: &mut Context<Self>) {
        let notes: Vec<usize> = self
            .tabs
            .tabs()
            .iter()
            .filter_map(|id| self.note_index(*id))
            .collect();
        for note in notes {
            self.ensure_open(note, cx);
        }
    }

    /// Close every tab that may close: pinned tabs (in either
    /// pane) survive, and the notice says how many were kept.
    pub(crate) fn close_all_tabs(&mut self, cx: &mut Context<Self>) {
        let stats_pinned = (self.tabs.contains(&self.stats_tab_id)
            && self.tab_state.is_pinned(self.stats_tab_id))
            || self.split.as_ref().is_some_and(|split| {
                split.other.contains(&self.stats_tab_id)
                    && split.other_state.is_pinned(self.stats_tab_id)
            });
        let pinned = self
            .all_tab_notes()
            .iter()
            .filter(|note| self.note_pinned_anywhere(**note))
            .count()
            + usize::from(stats_pinned);
        // The statistics tab closes with the rest unless pinned.
        let stats_open = self.tabs.contains(&self.stats_tab_id)
            || self
                .split
                .as_ref()
                .is_some_and(|split| split.other.contains(&self.stats_tab_id));
        if stats_open && !stats_pinned {
            self.close_stats_tab(cx);
        }
        // A note tabbed in both panes needs one close per pane;
        // a note whose close was blocked (unsaved-changes guard)
        // must not be retried — the retry is the discard confirm.
        // So: pass until nothing closable remains, remembering
        // notes a pass failed to move.
        let mut blocked: Vec<NoteId> = Vec::new();
        loop {
            let candidates: Vec<usize> = self
                .all_tab_notes()
                .into_iter()
                .filter(|note| !self.note_pinned_anywhere(*note))
                .filter(|note| self.note_id(*note).is_none_or(|id| !blocked.contains(&id)))
                .collect();
            if candidates.is_empty() {
                break;
            }
            for note in candidates {
                let Some(id) = self.note_id(note) else {
                    continue;
                };
                let before = usize::from(self.tabs.contains(&id))
                    + usize::from(
                        self.split
                            .as_ref()
                            .is_some_and(|split| split.other.contains(&id)),
                    );
                self.close(note, cx);
                let after = usize::from(self.tabs.contains(&id))
                    + usize::from(
                        self.split
                            .as_ref()
                            .is_some_and(|split| split.other.contains(&id)),
                    );
                if after >= before {
                    blocked.push(id);
                }
            }
        }
        if pinned > 0 {
            self.show_notice(
                format!(
                    "Kept {pinned} pinned tab{} — unpin to close {}",
                    if pinned == 1 { "" } else { "s" },
                    if pinned == 1 { "it" } else { "them" },
                ),
                cx,
            );
        }
    }

    /// Close every focused-pane tab except `keep` and pinned tabs.
    pub(super) fn close_other_tabs_id(&mut self, keep: NoteId, cx: &mut Context<Self>) {
        let ids: Vec<NoteId> = self
            .tab_state
            .closable(self.tabs.tabs())
            .filter(|id| *id != keep)
            .collect();
        self.close_tab_ids(ids, cx);
    }

    /// Close focused-pane tabs right of `note`, except pinned.
    pub(super) fn close_tabs_to_right_id(&mut self, id: NoteId, cx: &mut Context<Self>) {
        let Some(at) = self.tabs.index_of(&id) else {
            return;
        };
        let ids: Vec<NoteId> = self
            .tab_state
            .closable(&self.tabs.tabs()[at + 1..])
            .collect();
        self.close_tab_ids(ids, cx);
    }

    /// Close tabs by id: notes through the unsaved-changes
    /// guard, the statistics tab through its own close.
    fn close_tab_ids(&mut self, ids: Vec<NoteId>, cx: &mut Context<Self>) {
        for id in ids {
            if self.is_stats_tab(id) {
                self.close_stats_tab(cx);
            } else if let Some(kind) = self.feat_tab_kind(id) {
                self.close_feat_tab(kind, cx);
            } else if let Some(note) = self.note_index(id) {
                self.close(note, cx);
            }
        }
    }

    /// Put a tab in a group (or out, with `None`), sliding it
    /// next to the group's existing members so the chip and its
    /// tabs read as one block.
    pub(super) fn assign_tab_to_group_id(
        &mut self,
        id: NoteId,
        group_id: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if !self.tab_state.assign(id, group_id) && group_id.is_some() {
            self.show_notice("That tab group no longer exists", cx);
            return;
        }
        if let Some(group_id) = group_id {
            let order: Vec<NoteId> = self.tabs.tabs().to_vec();
            let members = self.tab_state.members(&order, group_id);
            if let (Some(from), Some(last)) = (
                order.iter().position(|held| *held == id),
                members
                    .iter()
                    .filter(|member| **member != id)
                    .filter_map(|member| order.iter().position(|held| held == member))
                    .max(),
            ) {
                let to = if from < last { last } else { last + 1 };
                if to != from && to < order.len() {
                    self.tabs.reorder(from, to);
                }
            }
        }
        self.tab_state.prune(self.tabs.tabs());
        self.persist_state(cx);
        cx.notify();
    }

    /// Create a group around one tab and open its editor so the
    /// auto-name/colour can be made the user's own immediately.
    pub(super) fn new_group_for_tab_id(&mut self, id: NoteId, cx: &mut Context<Self>) {
        let Some(group_id) = self.tab_state.create_group() else {
            self.show_notice("This pane already has the maximum number of tab groups", cx);
            return;
        };
        self.assign_tab_to_group_id(id, Some(&group_id), cx);
        self.open_tab_group_editor(&group_id, cx);
    }

    pub(super) fn toggle_group_collapsed(&mut self, group_id: &str, cx: &mut Context<Self>) {
        if self.tab_state.toggle_collapsed(group_id).is_some() {
            self.persist_state(cx);
            cx.notify();
        }
    }

    /// Open the rename/recolour overlay for a focused-pane group.
    pub(super) fn open_tab_group_editor(&mut self, group_id: &str, cx: &mut Context<Self>) {
        let Some(group) = self.tab_state.group(group_id).cloned() else {
            self.show_notice("That tab group no longer exists", cx);
            return;
        };
        self.tab_group_name_field
            .update(cx, |field, cx| field.set_content(group.name.clone(), cx));
        self.tab_group_editing = Some(group_id.to_string());
        self.tab_group_focus_next = true;
        cx.notify();
    }

    pub(super) fn close_tab_group_editor(&mut self, cx: &mut Context<Self>) {
        if self.tab_group_editing.take().is_some() {
            cx.notify();
        }
    }

    /// Commit the editor's name (colour swatches write through
    /// on click, like every other setting).
    pub(super) fn save_tab_group_editor(&mut self, cx: &mut Context<Self>) {
        let Some(group_id) = self.tab_group_editing.clone() else {
            return;
        };
        let name = self.tab_group_name_field.read(cx).content().to_string();
        if name.trim().is_empty() {
            self.show_notice("Name the group first", cx);
            return;
        }
        self.tab_state.rename_group(&group_id, &name);
        self.tab_group_editing = None;
        self.persist_state(cx);
        cx.notify();
    }

    pub(super) fn set_editing_group_color(
        &mut self,
        color: crate::tab_state::GroupColor,
        cx: &mut Context<Self>,
    ) {
        if let Some(group_id) = self.tab_group_editing.clone()
            && self.tab_state.set_group_color(&group_id, color)
        {
            self.persist_state(cx);
            cx.notify();
        }
    }

    /// Delete the group being edited; its tabs stay open, ungrouped.
    pub(super) fn delete_editing_group(&mut self, cx: &mut Context<Self>) {
        if let Some(group_id) = self.tab_group_editing.take() {
            self.tab_state.delete_group(&group_id);
            self.persist_state(cx);
            self.show_notice("Tab group deleted — its tabs stay open", cx);
        }
    }

    /// Right-click menu for one tab. Items are built from the
    /// same action list the handler reads, so indices can never
    /// drift from what was painted.
    pub(super) fn tab_menu_items(&self, key: TabMenuKey) -> Vec<menu::Item> {
        let state = self.tab_state_for(key.visual_second);
        let pinned = state.is_pinned(key.id);
        let group = state.group_of(key.id).cloned();
        let mut items =
            vec![
                menu::Item::action(if pinned { "Unpin tab" } else { "Pin tab" })
                    .with_icon(if pinned { glyph::PinOff } else { glyph::Pin }),
                menu::Item::action("Stacked tabs")
                    .with_icon(glyph::Layers)
                    .checked(state.stacked),
                menu::Item::Separator,
                menu::Item::action("Add to new group").with_icon(glyph::Group),
            ];
        if !state.groups().is_empty() {
            let mut submenu: Vec<menu::Item> = state
                .groups()
                .iter()
                .map(|candidate| {
                    menu::Item::action(candidate.name.clone())
                        .checked(group.as_ref().is_some_and(|g| g.id == candidate.id))
                })
                .collect();
            if group.is_some() {
                submenu.push(menu::Item::Separator);
                submenu.push(menu::Item::action("Remove from group"));
            }
            items.push(menu::Item::submenu("Add to group", submenu).with_icon(glyph::Group));
        }
        items.push(
            menu::Item::action("Edit group…")
                .with_icon(glyph::Palette)
                .disabled(group.is_none()),
        );
        items.push(
            menu::Item::action(match &group {
                Some(group) if group.collapsed => "Expand group",
                _ => "Collapse group",
            })
            .with_icon(glyph::ChevronDown)
            .disabled(group.is_none()),
        );
        items.push(menu::Item::Separator);
        items.push(
            menu::Item::action("Close tab")
                .with_icon(glyph::X)
                .disabled(pinned)
                .with_tooltip(if pinned {
                    "Pinned tabs can't be closed — unpin first"
                } else {
                    "Close this tab"
                }),
        );
        // Honest disabled states: a close that would close
        // nothing (or only pinned tabs) says so instead of
        // painting as a live row.
        let (first, second) = self.visual_strips();
        let strip = if key.visual_second {
            second.as_ref().unwrap_or(&first)
        } else {
            &first
        };
        let tabs = strip.tabs();
        let at = tabs.iter().position(|id| *id == key.id).unwrap_or(0);
        let closable = |ids: &[NoteId]| ids.iter().any(|id| !state.is_pinned(*id));
        let others: Vec<NoteId> = tabs.iter().copied().filter(|id| *id != key.id).collect();
        items.push(
            menu::Item::action("Close other tabs")
                .with_icon(glyph::X)
                .disabled(!closable(&others))
                .with_tooltip(if others.is_empty() {
                    "No other tabs in this pane"
                } else {
                    "The other tabs are pinned"
                }),
        );
        items.push(
            menu::Item::action("Close tabs to the right")
                .with_icon(glyph::ArrowRight)
                .disabled(!closable(&tabs[at + 1..]))
                .with_tooltip(if at + 1 >= tabs.len() {
                    "No tabs to the right"
                } else {
                    "The tabs to the right are pinned"
                }),
        );
        items.push(
            menu::Item::action("Close all tabs")
                .with_icon(glyph::X)
                .disabled(!closable(tabs))
                .with_tooltip("Every tab is pinned — unpin to close"),
        );
        items.push(menu::Item::Separator);
        items.push(menu::Item::action("Split right").with_icon(glyph::PanelRight));
        items.push(menu::Item::action("Split down").with_icon(glyph::PanelBottom));
        items
    }

    pub(super) fn handle_tab_menu(
        &mut self,
        key: TabMenuKey,
        path: &[usize],
        cx: &mut Context<Self>,
    ) {
        // Act in the pane the menu was opened in.
        self.focus_pane(key.visual_second, cx);
        let id = key.id;
        if self.note_index(id).is_none()
            && !self.is_stats_tab(id)
            && self.feat_tab_kind(id).is_none()
        {
            return;
        }
        let has_groups = !self.tab_state.groups().is_empty();
        let group = self.tab_state.group_of(key.id).cloned();
        // Index map must mirror tab_menu_items: the "Add to
        // group" submenu row exists only when groups do.
        let base = if has_groups { 1 } else { 0 };
        match path {
            [0] => self.toggle_pin_tab_id(id, cx),
            [1] => self.toggle_stacked_tabs(cx),
            [3] => self.new_group_for_tab_id(id, cx),
            [4, sub] if has_groups => {
                let groups: Vec<String> = self
                    .tab_state
                    .groups()
                    .iter()
                    .map(|g| g.id.clone())
                    .collect();
                if let Some(group_id) = groups.get(*sub) {
                    let group_id = group_id.clone();
                    self.assign_tab_to_group_id(id, Some(&group_id), cx);
                } else if group.is_some() && *sub == groups.len() + 1 {
                    self.assign_tab_to_group_id(id, None, cx);
                }
            }
            [i] if *i == 4 + base => {
                if let Some(group) = group {
                    self.open_tab_group_editor(&group.id, cx);
                }
            }
            [i] if *i == 5 + base => {
                if let Some(group) = group {
                    self.toggle_group_collapsed(&group.id, cx);
                }
            }
            [i] if *i == 7 + base => {
                if self.is_stats_tab(id) {
                    self.close_stats_tab(cx);
                } else if let Some(kind) = self.feat_tab_kind(id) {
                    self.close_feat_tab(kind, cx);
                } else if let Some(note) = self.note_index(id) {
                    self.close(note, cx);
                }
            }
            [i] if *i == 8 + base => self.close_other_tabs_id(id, cx),
            [i] if *i == 9 + base => self.close_tabs_to_right_id(id, cx),
            [i] if *i == 10 + base => self.close_all_tabs(cx),
            [i] if *i == 12 + base => self.split_pane(crate::layout::SplitAxis::Right, cx),
            [i] if *i == 13 + base => self.split_pane(crate::layout::SplitAxis::Down, cx),
            [i] if *i == 15 + base => {
                if let Some(note) = self.note_index(id) {
                    self.start_rename_title(note, cx);
                }
            }
            _ => {}
        }
    }

    pub(super) fn save_active(&mut self, cx: &mut Context<Self>) {
        if self.canvas_pane.is_some() {
            self.canvas_save_now(cx);
            return;
        }
        if let Some(note) = self.active_note() {
            match self.save_note(note, cx) {
                Ok(()) => {
                    self.save_status = None;
                    self.save_error = None;
                    self.refresh_git_status(cx);
                    self.maybe_git_auto_commit_on_save(cx);
                }
                Err(error) => self.save_status = Some(error),
            }
            self.schedule_recovery_sync(cx);
            cx.notify();
        }
    }

    // ---- hotkey capture / rebind ------------------------------------------

    pub(crate) fn begin_capture(&mut self, id: &'static str, cx: &mut Context<Self>) {
        self.capturing_command = Some(id);
        self.hotkey_message = None;
        cx.notify();
    }

    /// Feed a keystroke to an in-progress capture. Returns true when the
    /// keystroke was consumed (the interceptor then stops it reaching any
    /// binding or the editor).
    pub(super) fn capture_keystroke(
        &mut self,
        keystroke: &gpui::Keystroke,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(id) = self.capturing_command else {
            return false;
        };
        if keystroke.key == "escape" && !keystroke.modifiers.modified() {
            self.capturing_command = None;
            self.hotkey_message = Some("Rebinding cancelled.".to_string());
            cx.notify();
            return true;
        }
        let Some(chord) = crate::commands::Chord::from_keystroke(keystroke) else {
            return true; // modifiers only: keep waiting
        };
        if !chord.is_bindable() {
            self.hotkey_message = Some(
                "Add Ctrl/Cmd or Alt, or use a function key — a bare key would block typing."
                    .to_string(),
            );
            cx.notify();
            return true;
        }
        if self.apply_rebind(id, Some(chord), cx) {
            self.capturing_command = None;
            cx.notify();
        }
        true
    }

    /// Set `id`'s chord (`None` = unbound), checking conflicts first.
    /// Returns false (with a message) when another command holds the chord.
    pub(super) fn apply_rebind(
        &mut self,
        id: &'static str,
        new: Option<crate::commands::Chord>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(command) = crate::commands::command(id) else {
            return false;
        };
        if let Some(chord) = &new
            && let Some(other) = crate::commands::conflict(&self.hotkey_overrides, id, chord)
        {
            self.hotkey_message = Some(format!(
                "{} is already bound to “{}”. Unbind or rebind that command first.",
                chord.display(),
                other.title
            ));
            cx.notify();
            return false;
        }
        let old = crate::commands::effective_chord(command, &self.hotkey_overrides);
        if new == crate::commands::default_chord(command) {
            self.hotkey_overrides.remove(id);
        } else {
            self.hotkey_overrides.insert(
                id.to_string(),
                new.as_ref()
                    .map(|chord| chord.canonical())
                    .unwrap_or_default(),
            );
        }
        crate::commands::rebind(cx, command, old.as_ref(), new.as_ref());
        self.hotkey_message = Some(match &new {
            Some(chord) => format!("{} → {}", command.title, chord.display()),
            None => format!("{} unbound", command.title),
        });
        self.persist_state(cx);
        cx.notify();
        true
    }

    pub(crate) fn reset_hotkey(&mut self, id: &'static str, cx: &mut Context<Self>) {
        if let Some(command) = crate::commands::command(id) {
            let default = crate::commands::default_chord(command);
            self.apply_rebind(id, default, cx);
        }
    }

    pub(crate) fn clear_hotkey(&mut self, id: &'static str, cx: &mut Context<Self>) {
        self.apply_rebind(id, None, cx);
    }

    pub(crate) fn reset_all_hotkeys(&mut self, cx: &mut Context<Self>) {
        let olds: Vec<(
            &'static crate::commands::Command,
            Option<crate::commands::Chord>,
        )> = crate::commands::COMMANDS
            .iter()
            .filter(|command| self.hotkey_overrides.contains_key(command.id))
            .map(|command| {
                (
                    command,
                    crate::commands::effective_chord(command, &self.hotkey_overrides),
                )
            })
            .collect();
        self.hotkey_overrides.clear();
        self.capturing_command = None;
        for (command, old) in olds {
            let default = crate::commands::default_chord(command);
            crate::commands::rebind(cx, command, old.as_ref(), default.as_ref());
        }
        self.hotkey_message = Some("All hotkeys reset to defaults.".to_string());
        self.persist_state(cx);
        cx.notify();
    }

    /// Close every tab in the active tab's group (reference #22's
    /// "Close this tab group"). Pinned members stay, and the group
    /// stays with them; with none pinned the group goes too.
    pub(super) fn close_tab_group(&mut self, cx: &mut Context<Self>) {
        let Some(active) = self.active_note_id() else {
            self.show_notice("Open a note first", cx);
            return;
        };
        let Some(group) = self.tab_state.group_of(active).cloned() else {
            self.show_notice("The active tab is not in a group", cx);
            return;
        };
        let members = self.tab_state.members(self.tabs.tabs(), &group.id);
        let mut kept = 0usize;
        for id in members {
            if self.tab_state.is_pinned(id) {
                kept += 1;
            } else if let Some(note) = self.note_index(id) {
                self.close(note, cx);
            }
        }
        if kept == 0 {
            self.tab_state.delete_group(&group.id);
            self.show_notice(format!("Closed tab group “{}”", group.name), cx);
        } else {
            self.show_notice(
                format!(
                    "Kept {kept} pinned tab{} in “{}” — unpin to close {}",
                    if kept == 1 { "" } else { "s" },
                    group.name,
                    if kept == 1 { "it" } else { "them" }
                ),
                cx,
            );
        }
        self.persist_state(cx);
        cx.notify();
    }
}

/// Which split an edge drop asks for: the axis, and whether the
/// dropped tab's pane is the second (right/down) side. `Join`
/// (centre/bar) asks for no split.
fn edge_layout(zone: ui::docking::Zone) -> Option<(crate::layout::SplitAxis, bool)> {
    use crate::layout::SplitAxis;
    use ui::docking::Zone;
    match zone {
        Zone::Join => None,
        Zone::Left => Some((SplitAxis::Right, false)),
        Zone::Right => Some((SplitAxis::Right, true)),
        Zone::Top => Some((SplitAxis::Down, false)),
        Zone::Bottom => Some((SplitAxis::Down, true)),
    }
}

/// Move `id` from whichever visual strip holds it into the
/// destination strip, activating it there and carrying its
/// pin/group state. A note already open in both panes simply
/// leaves the source (no duplicate). The caller decides what an
/// emptied source pane means.
fn move_tab_between(
    first: &mut Strip<NoteId>,
    second: &mut Strip<NoteId>,
    first_state: &mut crate::tab_state::PaneTabState,
    second_state: &mut crate::tab_state::PaneTabState,
    id: NoteId,
    dest_second: bool,
) {
    if dest_second {
        first.close(&id);
        first_state.transfer_to(second_state, id);
        second.open(id);
    } else {
        second.close(&id);
        second_state.transfer_to(first_state, id);
        first.open(id);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod drop_tests {
    use super::{edge_layout, move_tab_between};
    use crate::layout::SplitAxis;
    use crate::note_id::NoteId;
    use crate::tab_state::PaneTabState;
    use ui::docking::Zone;
    use ui::tabs::Strip;

    #[test]
    fn edge_zones_map_to_axis_and_side() {
        assert_eq!(edge_layout(Zone::Join), None);
        assert_eq!(edge_layout(Zone::Left), Some((SplitAxis::Right, false)));
        assert_eq!(edge_layout(Zone::Right), Some((SplitAxis::Right, true)));
        assert_eq!(edge_layout(Zone::Top), Some((SplitAxis::Down, false)));
        assert_eq!(edge_layout(Zone::Bottom), Some((SplitAxis::Down, true)));
    }

    #[test]
    fn move_tab_between_panes_carries_state_and_activates() {
        let a = NoteId::next();
        let b = NoteId::next();
        let c = NoteId::next();
        let mut first = Strip::from_iter([a, b]);
        first.activate(&a);
        let mut second = Strip::from_iter([c]);
        let mut first_state = PaneTabState::default();
        first_state.set_pinned(b, true);
        let mut second_state = PaneTabState::default();

        move_tab_between(
            &mut first,
            &mut second,
            &mut first_state,
            &mut second_state,
            b,
            true,
        );
        assert_eq!(first.tabs(), &[a]);
        assert_eq!(first.active(), Some(&a), "source keeps its front tab");
        assert_eq!(second.tabs(), &[c, b]);
        assert_eq!(second.active(), Some(&b), "dropped tab lands in front");
        assert!(second_state.is_pinned(b), "pin travels");
        assert!(!first_state.is_pinned(b));

        // Moving the last tab out empties the source; moving a note
        // that is in both panes dedupes instead of duplicating.
        move_tab_between(
            &mut first,
            &mut second,
            &mut first_state,
            &mut second_state,
            a,
            true,
        );
        assert!(first.is_empty());
        let mut first = Strip::from_iter([c]);
        move_tab_between(
            &mut first,
            &mut second,
            &mut first_state,
            &mut second_state,
            c,
            false,
        );
        assert_eq!(first.tabs(), &[c]);
        assert_eq!(second.tabs(), &[b, a], "no duplicate left behind");
    }
}
