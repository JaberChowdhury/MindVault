//! `NotesApp` methods: commands pane.
//! Split mechanically from `app.rs` (Wave 7 architecture);
//! the methods are unchanged, only their visibility widened to
//! `pub(super)` so sibling modules and `app.rs` can call them.

use super::*;

impl NotesApp {
    // ---- commands: palette, hotkeys, ribbon pins -------------------------

    pub(crate) fn hotkey_overrides(&self) -> &crate::commands::Overrides {
        &self.hotkey_overrides
    }

    pub(crate) fn pinned_commands(&self) -> &[String] {
        &self.pinned_commands
    }

    pub(crate) fn capturing_command(&self) -> Option<&'static str> {
        self.capturing_command
    }

    pub(crate) fn hotkey_message(&self) -> Option<&str> {
        self.hotkey_message.as_deref()
    }

    /// Open the palette with a fresh query, keyboard in the field.
    pub(super) fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette_open = true;
        self.palette.active = 0;
        self.palette
            .query
            .update(cx, |field, cx| field.set_content("", cx));
        let handle = self.palette.query.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    pub(crate) fn close_palette(&mut self, cx: &mut Context<Self>) {
        if self.palette_open {
            self.palette_open = false;
            cx.notify();
        }
    }

    pub(super) fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette_open {
            self.close_palette(cx);
        } else {
            self.open_palette(window, cx);
        }
    }

    /// Run a registered command by id. Every id in `commands::COMMANDS`
    /// has an arm here dispatching to the existing app method; an unknown
    /// id says so instead of failing silently.
    pub(crate) fn run_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        // Plugin commands: `plugin:<plugin-id>:<command-id>` (see
        // `plugins.rs`). The palette and ribbon dispatch through here
        // exactly like built-in commands.
        if let Some(rest) = id.strip_prefix("plugin:") {
            if let Some((plugin_id, command_id)) = rest.split_once(':') {
                let (plugin_id, command_id) = (plugin_id.to_string(), command_id.to_string());
                self.run_plugin_command(&plugin_id, &command_id, cx);
            } else {
                self.show_notice(format!("Unknown command: {id}"), cx);
            }
            return;
        }
        match id {
            "open-command-palette" => self.toggle_palette(window, cx),
            "new-note" => self.add_note(cx),
            "new-folder" => self.add_folder(cx),
            "daily-note" => self.open_daily_note(cx),
            "save-note" => self.save_active(cx),
            "save-all-notes" => {
                let errors = self.save_all_dirty(cx);
                if errors.is_empty() {
                    self.save_status = None;
                    self.refresh_git_status(cx);
                    self.show_notice("All notes saved", cx);
                } else {
                    self.save_status = Some(errors.join("; "));
                    cx.notify();
                }
                self.schedule_recovery_sync(cx);
            }
            "close-tab" => {
                if let Some(note) = self.active_note() {
                    self.close(note, cx);
                }
            }
            "close-all-tabs" => {
                for note in self.all_tab_notes() {
                    self.close(note, cx);
                }
            }
            "next-tab" => self.cycle_tab(1, cx),
            "previous-tab" => self.cycle_tab(-1, cx),
            "duplicate-note" => {
                self.with_active_note(cx, |this, note, cx| this.duplicate_note(note, cx))
            }
            "rename-note" => {
                if let Some(note) = self.active_note() {
                    self.prompt_rename_note(note, window, cx);
                } else {
                    self.show_notice("Open a note first", cx);
                }
            }
            "delete-note" => {
                self.with_active_note(cx, |this, note, cx| this.request_delete_note(note, cx))
            }
            "toggle-bookmark" => {
                self.with_active_note(cx, |this, note, cx| this.toggle_bookmark(note, cx))
            }
            "copy-note-path" => {
                self.with_active_note(cx, |this, note, cx| this.copy_note_path(note, cx))
            }
            "reveal-note" => self.with_active_note(cx, |this, note, cx| {
                this.reveal_note_in_system_explorer(note, cx)
            }),
            "open-note-default-app" => {
                self.with_active_note(cx, |this, note, cx| this.open_note_in_default_app(note, cx))
            }
            "merge-note" => {
                if let Some(note) = self.active_note() {
                    self.merge_note_with_picker(note, window, cx);
                } else {
                    self.show_notice("Open a note first", cx);
                }
            }
            "export-pdf" => self.open_pdf_export(cx),
            "version-history" => self.with_active_note(cx, |this, note, cx| {
                this.open_version_history_for_note(note, cx)
            }),
            "file-recovery" => {
                self.with_active_note(cx, |this, note, cx| this.open_snapshot_browser(note, cx))
            }
            "open-vault" => self.open_vault_picker(window, cx),
            "switch-vault" => self.open_vault_switcher(cx),
            "quick-switcher" | "show-search" => self.focus_search(window, cx),
            "show-files" => self.show_in_left(LeftView::Files, cx),
            "show-bookmarks" => self.show_in_left(LeftView::Bookmarks, cx),
            "show-tags" => self.show_in_left(LeftView::Tags, cx),
            "show-outline" => self.show_in_right(RightTab::Outline, cx),
            "show-backlinks" => self.show_in_right(RightTab::Backlinks, cx),
            "show-properties" => self.show_in_right(RightTab::Properties, cx),
            "graph-global" => self.open_graph(crate::graph_view::GraphMode::Global, cx),
            "graph-local" => self.open_graph(crate::graph_view::GraphMode::Local, cx),
            "graph-controls" => self.graph_toggle_controls(cx),
            "graph-animate" => self.graph_animate(cx),
            "graph-fit" => self.graph_fit(cx),
            "new-canvas" => self.create_canvas(cx),
            "new-drawing" => self.create_drawing(cx),
            "open-drawing" => self.open_drawing_command(cx),
            "export-drawing-svg" => self.drawing_export(false, cx),
            "export-drawing-png" => self.drawing_export(true, cx),
            "new-kanban-board" => self.kanban_create_board(cx),
            "toggle-kanban-board" => self.kanban_toggle(cx),
            "open-canvas" => self.open_canvas_command(cx),
            "new-base" => self.create_base(cx),
            "open-base" => self.open_base_command(cx),
            "toggle-left-sidebar" => {
                self.left_open = !self.left_open;
                self.persist_state(cx);
                cx.notify();
            }
            "toggle-right-sidebar" => {
                self.right_open = !self.right_open;
                self.persist_state(cx);
                cx.notify();
            }
            "toggle-source-mode" => self.toggle_source(cx),
            "zoom-in" => self.step_zoom(1.0, cx),
            "zoom-out" => self.step_zoom(-1.0, cx),
            "zoom-reset" => self.reset_zoom(cx),
            "toggle-readable-line-length" => self.toggle_readable_line_length(cx),
            "toggle-focus-mode" => {
                self.toggle_focus_mode(cx);
                let state = if self.settings.focus_mode {
                    "Typewriter / focus mode on"
                } else {
                    "Typewriter / focus mode off"
                };
                self.show_notice(state, cx);
            }
            "toggle-line-numbers" => self.toggle_line_numbers(cx),
            "toggle-vim-mode" => self.toggle_vim_mode(cx),
            "toggle-spellcheck" => {
                self.toggle_spellcheck(cx);
                let state = if self.settings.spellcheck_enabled {
                    "Spellcheck on"
                } else {
                    "Spellcheck off"
                };
                self.show_notice(state, cx);
            }
            "go-back" => self.back(cx),
            "go-forward" => self.forward(cx),
            "open-settings" => self.open_settings(cx),
            "open-hotkeys" => {
                self.settings.open = true;
                self.settings.tab = crate::settings::SettingsTab::Hotkeys;
                cx.notify();
            }
            "open-help" => self.open_help(cx),
            "toggle-terminal" => self.toggle_terminal(cx),
            "new-terminal" => self.new_terminal_tab(cx),
            "new-tab" => self.add_note(cx),
            "reopen-closed-tab" => self.reopen_closed_tab(cx),
            "set-icon" => {
                if let Some(note) = self.active_note() {
                    let path = self.note_path(note);
                    let label = self.note_title(note);
                    self.open_icon_picker(path.as_deref(), label, false, window, cx);
                } else {
                    self.show_notice("Open a note first", cx);
                }
            }
            "toggle-performance-overlay" => {
                self.toggle_stats(cx);
                let state = if self.settings.show_stats {
                    "Performance overlay on"
                } else {
                    "Performance overlay off"
                };
                self.show_notice(state, cx);
            }
            "toggle-autosave" => {
                self.toggle_autosave(cx);
                let state = if self.settings.autosave_enabled {
                    "Autosave on"
                } else {
                    "Autosave off"
                };
                self.show_notice(state, cx);
            }
            "toggle-fold" | "fold-all" | "unfold-all" | "fold-more" | "fold-less" => {
                self.fold_command(id, cx)
            }
            "paste-as-plain-text" => {
                if let Some(open) = self.active_open() {
                    let editor = open.editor.clone();
                    editor.update(cx, |editor, cx| editor.paste_plain(cx));
                    cx.notify();
                } else {
                    self.show_notice("Open a note first", cx);
                }
            }
            "find-in-note" => self.open_find(false, cx),
            "replace-in-note" => self.open_find(true, cx),
            "find-next" => self.find_step(1, cx),
            "find-previous" => self.find_step(-1, cx),
            "quick-capture" => {
                if self.capture.open {
                    self.close_quick_capture(cx);
                } else {
                    self.open_quick_capture(cx);
                }
            }
            "new-unique-note" => match self.create_unique_note(None, cx) {
                Ok(note) => {
                    let title = self.note_title(note);
                    self.show(note, cx);
                    self.show_notice(format!("Created unique note {title}"), cx);
                }
                Err(error) => self.show_notice(error, cx),
            },
            "insert-template" => self.open_template_picker(cx),
            "insert-math-block" => self.insert_math(true, cx),
            "insert-inline-math" => self.insert_math(false, cx),
            "create-note-from-template" => self.open_template_picker(cx),
            "show-calendar" => self.show_in_left(LeftView::Calendar, cx),
            "weekly-note" => self.open_period_note_current(crate::periodic::Period::Weekly, cx),
            "monthly-note" => self.open_period_note_current(crate::periodic::Period::Monthly, cx),
            "quarterly-note" => {
                self.open_period_note_current(crate::periodic::Period::Quarterly, cx)
            }
            "yearly-note" => self.open_period_note_current(crate::periodic::Period::Yearly, cx),
            "lint-current-file" => self.lint_current_file(cx),
            "lint-vault" => self.lint_vault(cx),
            "show-git-panel" => self.show_git_panel(cx),
            "git-commit" => self.open_git_commit_dialog(cx),
            "git-pull" => {
                self.show_git_panel(cx);
                self.git_pull(cx);
            }
            "git-push" => {
                self.show_git_panel(cx);
                self.git_push(cx);
            }
            "toggle-git-integration" => {
                self.toggle_git_integration(cx);
                let state = if self.settings.git_integration_enabled {
                    "Git integration on"
                } else {
                    "Git integration off"
                };
                self.show_notice(state, cx);
            }
            "create-task" => self.open_create_task(cx),
            "edit-task" => self.open_edit_task_at_cursor(cx),
            "split-right" => self.split_pane(crate::layout::SplitAxis::Right, cx),
            "split-down" => self.split_pane(crate::layout::SplitAxis::Down, cx),
            "close-pane" => self.close_pane(cx),
            "focus-other-pane" => self.focus_other_pane(cx),
            "save-workspace-layout" | "load-workspace-layout" | "manage-workspaces" => {
                self.open_workspace_switcher(cx)
            }
            other => self.show_notice(format!("Unknown command: {other}"), cx),
        }
    }

    pub(super) fn with_active_note(
        &mut self,
        cx: &mut Context<Self>,
        action: impl FnOnce(&mut Self, usize, &mut Context<Self>),
    ) {
        match self.active_note() {
            Some(note) => action(self, note, cx),
            None => self.show_notice("Open a note first", cx),
        }
    }

    pub(super) fn cycle_tab(&mut self, step: isize, cx: &mut Context<Self>) {
        if (self.canvas_pane.is_some() || self.drawing_pane.is_some()) && !self.leave_panes(cx) {
            return;
        }
        if self.tabs.cycle(step) {
            if let Some(id) = self.tabs.active().copied() {
                self.graph = None;
                self.kanban_sync(cx);
                self.base_pane = None;
                self.pending_focus = Some(id);
                self.persist_state(cx);
            }
            cx.notify();
        }
    }

    /// Ctrl+Shift+T: reopen the most recently closed tab that is not
    /// already open (Obsidian's reopen-closed-tab).
    pub(super) fn reopen_closed_tab(&mut self, cx: &mut Context<Self>) {
        while let Some((path, title)) = self.closed_tabs.pop() {
            let found = self.notes.iter().position(|note| match &path {
                Some(path) => note.path.as_ref() == Some(path),
                None => note.path.is_none() && note.title == title,
            });
            if let Some(note) = found {
                self.show(note, cx);
                return;
            }
        }
        self.show_notice("No closed tab to reopen", cx);
    }
}
