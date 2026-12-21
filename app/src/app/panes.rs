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
    // always the layout on screen. Not yet: nested splits, dragging a
    // tab between panes (ui::docking/ui::drag), stacked tabs.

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
        self.split = Some(SplitPane {
            axis,
            ratio: 0.5,
            focused_second: true,
            other,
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

    /// Focus the pane on the given visual side (`true` = right/down).
    pub(super) fn focus_pane(&mut self, second: bool, cx: &mut Context<Self>) {
        let Some(split) = &mut self.split else {
            return;
        };
        if split.focused_second == second {
            return;
        }
        std::mem::swap(&mut self.tabs, &mut split.other);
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
        self.split_editor = Some((
            id,
            OpenNote {
                document,
                editor: editor.clone(),
                scroll,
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
            LeftView::Stats => "stats",
        }
    }

    pub(super) fn right_tab_name(&self) -> &'static str {
        match self.right_tab {
            RightTab::Outline => "outline",
            RightTab::Backlinks => "backlinks",
            RightTab::Links => "links",
            RightTab::Properties => "properties",
        }
    }

    /// Snapshot the live layout in persisted (vault-relative) form.
    pub(super) fn capture_layout(
        &self,
        relativize: &dyn Fn(&Path) -> String,
    ) -> crate::layout::Layout {
        let pane = |strip: &Strip<NoteId>| crate::layout::PaneLayout {
            tabs: strip
                .tabs()
                .iter()
                .filter_map(|id| self.note_index(*id))
                .filter_map(|note| self.notes.get(note))
                .filter_map(|note| note.path.as_deref().map(relativize))
                .collect(),
            active: strip
                .active()
                .and_then(|id| self.note_index(*id))
                .and_then(|note| self.notes.get(note))
                .and_then(|note| note.path.as_deref().map(relativize)),
        };
        let (first, second) = self.visual_strips();
        crate::layout::Layout {
            first: pane(&first),
            second: second.as_ref().map(pane),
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
        let strip_for =
            |this: &mut Self, pane: &crate::layout::PaneLayout, cx: &mut Context<Self>| {
                let mut strip = Strip::new();
                for stored in &pane.tabs {
                    let resolved = crate::vault_config::resolve_stored_path(&vault, stored);
                    if let Some(note) = this.note_index_for_path(&resolved) {
                        this.ensure_open(note, cx);
                        if let Some(id) = this.note_id(note) {
                            strip.open(id);
                        }
                    }
                }
                if let Some(active) = pane.active.as_deref() {
                    let resolved = crate::vault_config::resolve_stored_path(&vault, active);
                    if let Some(note) = this.note_index_for_path(&resolved)
                        && let Some(id) = this.note_id(note)
                        && strip.contains(&id)
                    {
                        strip.open(id);
                    }
                }
                strip
            };
        let first = strip_for(self, &layout.first, cx);
        let second = layout
            .second
            .as_ref()
            .map(|pane| strip_for(self, pane, cx))
            .filter(|strip| !strip.is_empty());
        match second {
            Some(second) if layout.focused_second => {
                self.tabs = second;
                self.split = Some(SplitPane {
                    axis: layout.axis,
                    ratio: layout.ratio,
                    focused_second: true,
                    other: first,
                });
            }
            Some(second) => {
                self.tabs = first;
                self.split = Some(SplitPane {
                    axis: layout.axis,
                    ratio: layout.ratio,
                    focused_second: false,
                    other: second,
                });
            }
            None => {
                self.tabs = first;
                self.split = None;
            }
        }
        self.left_open = layout.left_open;
        self.left_width = layout.left_width.clamp(SIDEBAR_MIN, SIDEBAR_MAX);
        self.right_open = layout.right_open;
        self.right_width = layout.right_width.clamp(SIDEBAR_MIN, SIDEBAR_MAX);
        self.left_view = match layout.left_view.as_deref() {
            Some("search") => LeftView::Search,
            Some("bookmarks") => LeftView::Bookmarks,
            Some("tags") => LeftView::Tags,
            Some("calendar") => LeftView::Calendar,
            Some("git") => LeftView::Git,
            Some("reports") => LeftView::Reports,
            Some("stats") => LeftView::Stats,
            _ => LeftView::Files,
        };
        self.right_tab = match layout.right_tab.as_deref() {
            Some("backlinks") => RightTab::Backlinks,
            Some("links") => RightTab::Links,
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
        if split.other.is_empty() {
            self.split = None;
        } else if self.tabs.is_empty() {
            if let Some(split) = self.split.take() {
                self.tabs = split.other;
            }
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

    pub(crate) fn toggle_pinned(&mut self, id: &'static str, cx: &mut Context<Self>) {
        if let Some(at) = self.pinned_commands.iter().position(|pinned| pinned == id) {
            self.pinned_commands.remove(at);
            self.hotkey_message = None;
        } else if self.pinned_commands.len() >= crate::commands::MAX_PINNED {
            self.hotkey_message = Some(format!(
                "The ribbon holds at most {} pinned commands. Unpin one first.",
                crate::commands::MAX_PINNED
            ));
            cx.notify();
            return;
        } else {
            self.pinned_commands.push(id.to_string());
            self.hotkey_message = None;
        }
        self.persist_state(cx);
        cx.notify();
    }
}
