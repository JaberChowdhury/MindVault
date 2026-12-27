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

    pub(crate) fn commander(&self) -> &crate::commands::Commander {
        &self.commander
    }

    pub(crate) fn macro_name_field(&self) -> &Entity<TextField> {
        &self.macro_name_field
    }

    pub(crate) fn macro_draft_steps(&self) -> &[String] {
        &self.macro_draft_steps
    }

    pub(crate) fn formatting_toolbar(&self) -> bool {
        self.formatting_toolbar
    }

    /// Pin/unpin on one Commander surface; caps and unknown ids
    /// surface in the Hotkeys message line, never silently.
    pub(crate) fn toggle_pin(
        &mut self,
        surface: crate::commands::PinSurface,
        id: &'static str,
        cx: &mut Context<Self>,
    ) {
        match self.commander.toggle_pin(surface, id) {
            Ok(_) => self.hotkey_message = None,
            Err(message) => self.hotkey_message = Some(message),
        }
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn move_pin(
        &mut self,
        surface: crate::commands::PinSurface,
        index: usize,
        delta: isize,
        cx: &mut Context<Self>,
    ) {
        if self.commander.move_pin(surface, index, delta) {
            self.persist_state(cx);
            cx.notify();
        }
    }

    pub(crate) fn macro_draft_add(&mut self, id: &'static str, cx: &mut Context<Self>) {
        if self.macro_draft_steps.len() >= crate::commands::MAX_MACRO_STEPS {
            self.hotkey_message = Some(format!(
                "A macro holds at most {} steps.",
                crate::commands::MAX_MACRO_STEPS
            ));
        } else {
            self.macro_draft_steps.push(id.to_string());
            self.hotkey_message = None;
        }
        cx.notify();
    }

    pub(crate) fn macro_draft_remove(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.macro_draft_steps.len() {
            self.macro_draft_steps.remove(index);
            cx.notify();
        }
    }

    pub(crate) fn macro_draft_clear(&mut self, cx: &mut Context<Self>) {
        self.macro_draft_steps.clear();
        let field = self.macro_name_field.clone();
        field.update(cx, |field, cx| field.set_content("", cx));
        self.hotkey_message = None;
        cx.notify();
    }

    pub(crate) fn save_macro_draft(&mut self, cx: &mut Context<Self>) {
        let name = self.macro_name_field.read(cx).content().to_string();
        let steps = self.macro_draft_steps.clone();
        match self.commander.add_macro(&name, &steps) {
            Ok(()) => {
                self.hotkey_message = Some(format!(
                    "Macro “{}” saved — run it from the command palette.",
                    name.trim()
                ));
                self.macro_draft_steps.clear();
                let field = self.macro_name_field.clone();
                field.update(cx, |field, cx| field.set_content("", cx));
                self.persist_state(cx);
            }
            Err(message) => self.hotkey_message = Some(message),
        }
        cx.notify();
    }

    pub(crate) fn delete_macro(&mut self, name: &str, cx: &mut Context<Self>) {
        self.commander
            .macros
            .retain(|held| !held.name.eq_ignore_ascii_case(name));
        self.persist_state(cx);
        cx.notify();
    }

    /// Run a macro's steps in order. Steps were validated on save
    /// (real commands, no nested macros), so this cannot recurse.
    pub(crate) fn run_macro(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(steps) = self
            .commander
            .macro_named(name)
            .map(|held| held.steps.clone())
        else {
            self.show_notice(format!("No macro named “{name}”"), cx);
            return;
        };
        for step in &steps {
            self.run_command(step, window, cx);
        }
    }

    pub(crate) fn toggle_formatting_toolbar(&mut self, cx: &mut Context<Self>) {
        self.formatting_toolbar = !self.formatting_toolbar;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn capturing_command(&self) -> Option<&'static str> {
        self.capturing_command
    }

    pub(crate) fn hotkey_message(&self) -> Option<&str> {
        self.hotkey_message.as_deref()
    }

    pub(crate) fn hotkey_filter(&self) -> crate::commands::HotkeyFilter {
        self.settings.hotkey_filter
    }

    pub(crate) fn set_hotkey_filter(
        &mut self,
        filter: crate::commands::HotkeyFilter,
        cx: &mut Context<Self>,
    ) {
        self.settings.hotkey_filter = filter;
        cx.notify();
    }

    /// The stable focus handle for a stateless control (settings nav,
    /// hotkey rows, dialog buttons), created on first paint and kept
    /// for the session so focus survives re-renders. Painting takes
    /// `&self`, hence the `RefCell` registry on the app.
    pub(crate) fn key_focus_handle(&self, key: &str, cx: &mut Context<Self>) -> FocusHandle {
        if let Some(handle) = self.key_focus.borrow().get(key) {
            return handle.clone();
        }
        let handle = cx.focus_handle();
        self.key_focus
            .borrow_mut()
            .insert(key.to_string(), handle.clone());
        handle
    }

    /// Make a div-button a real tab stop: keyboard focus with the
    /// shared focus ring, and Enter/Space press it through the
    /// same closure as the pointer (Wave 14; Wave 11 named the
    /// controls for the a11y tree and installed traversal, but
    /// most chrome div-buttons still were not tab stops). One
    /// closure for both paths, so keyboard and pointer can never
    /// drift into different actions. `key` is the control's
    /// stable id — the focus handle is registered under it.
    pub(crate) fn tab_press<E: gpui::StatefulInteractiveElement>(
        &self,
        theme: &Theme,
        key: &str,
        el: E,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> E {
        let handle = self.key_focus_handle(key, cx);
        let view = cx.entity().downgrade();
        let action = std::rc::Rc::new(action);
        let click = action.clone();
        let view_click = view.clone();
        // Generic over the element (callers hand in Div,
        // Stateful<Div>, and Stateful<Stateful<Div>> after .id()),
        // so this is `ui::focus::pressable`'s wiring spelled out:
        // focusable + one closure behind click and Activate.
        ui::focus::focusable(theme, &handle, el)
            .on_click(move |_, window, cx| {
                let action = click.clone();
                view_click
                    .update(cx, |this, cx| action(this, window, cx))
                    .ok();
            })
            .on_action(move |_: &ui::focus::Activate, window, cx| {
                let action = action.clone();
                view.update(cx, |this, cx| action(this, window, cx)).ok();
            })
    }

    /// Tab/Shift+Tab inside a modal: cycle `keys` (the modal's own
    /// controls, in paint order) instead of walking focus out from
    /// under the scrim. Bound per modal key context in `init`.
    pub(super) fn focus_step_in(
        &mut self,
        keys: &[String],
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if keys.is_empty() {
            return;
        }
        let handles: Vec<FocusHandle> = keys
            .iter()
            .map(|key| self.key_focus_handle(key, cx))
            .collect();
        let current = handles.iter().position(|handle| handle.is_focused(window));
        let next = match current {
            Some(at) => (at as isize + delta).rem_euclid(handles.len() as isize) as usize,
            None if delta < 0 => handles.len() - 1,
            None => 0,
        };
        window.focus(&handles[next], cx);
    }

    /// The settings modal's Tab stops, in paint order: nav, close,
    /// and (on the Hotkeys tab) the filter chips and each visible
    /// row's chord/pin controls.
    pub(super) fn settings_focus_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = crate::settings::SettingsTab::ALL
            .iter()
            .map(|tab| format!("settings-nav-{}", tab.name()))
            .collect();
        keys.push("settings-close".to_string());
        if self.settings.tab == crate::settings::SettingsTab::Hotkeys {
            keys.push("button-Name(\"hotkeys-reset-all\")".to_string());
            for filter in crate::commands::HotkeyFilter::ALL {
                keys.push(format!("hotkey-filter-{}", filter.id()));
            }
            for command in crate::commands::visible_hotkey_commands(
                self.settings.hotkey_filter,
                &self.hotkey_overrides,
            ) {
                keys.push(format!("hotkey-chord-{}", command.id));
                for surface in crate::commands::PinSurface::ALL {
                    keys.push(format!("hotkey-pin-{}-{}", surface.letter(), command.id));
                }
                keys.push(format!("hotkey-macro-add-{}", command.id));
            }
        }
        keys
    }

    /// Tab stops for whichever modal owns the keyboard, topmost
    /// first (the delete/help dialogs paint above Settings).
    pub(super) fn modal_focus_keys(&self) -> Vec<String> {
        if self.pending_delete.is_some() {
            return vec!["delete-cancel".to_string(), "delete-confirm".to_string()];
        }
        if self.help_open {
            return vec!["help-close".to_string()];
        }
        if self.settings.open {
            return self.settings_focus_keys();
        }
        Vec::new()
    }

    /// Hold-the-modifier which-key: primary alone for
    /// `WHICHKEY_DELAY_MS` shows the hint panel. The state machine
    /// (`commands::WhichKey`) owns the anti-sticky rules: any key,
    /// Esc, command, extra modifier, or focus loss dismisses it
    /// for the rest of that hold, and only a full release re-arms.
    pub(super) fn on_modifiers_changed(
        &mut self,
        event: &gpui::ModifiersChangedEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let modifiers = event.modifiers;
        let primary_held = if cfg!(target_os = "macos") {
            modifiers.platform
        } else {
            modifiers.control
        };
        let primary_alone = primary_held
            && !modifiers.alt
            && !modifiers.shift
            && !modifiers.function
            && if cfg!(target_os = "macos") {
                !modifiers.control
            } else {
                !modifiers.platform
            };
        let was_visible = self.whichkey.visible();
        self.whichkey_generation = self.whichkey_generation.wrapping_add(1);
        let generation = self.whichkey_generation;
        let arm = self.whichkey.modifiers(
            primary_held,
            primary_alone,
            self.settings.whichkey_hints,
            generation,
        );
        if was_visible && !self.whichkey.visible() {
            cx.notify();
        }
        if let Some(generation) = arm {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(
                        crate::commands::WHICHKEY_DELAY_MS,
                    ))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.whichkey.timer_fired(generation) {
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// Dismiss the which-key panel now (key press, Esc, command,
    /// setting turned off) and keep it down until the primary
    /// modifier is fully released.
    pub(crate) fn dismiss_whichkey(&mut self, cx: &mut Context<Self>) {
        if self.whichkey.dismiss() {
            cx.notify();
        }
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
            // Focus was in the query field; hand it back or typing
            // goes nowhere after Esc.
            self.refocus_editor();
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
        self.dismiss_whichkey(cx);
        // Plugin commands: `plugin:<plugin-id>:<command-id>` (see
        // `plugins.rs`). The palette and ribbon dispatch through here
        // exactly like built-in commands.
        if let Some(name) = id.strip_prefix("macro:") {
            let name = name.to_string();
            self.run_macro(&name, window, cx);
            return;
        }
        if let Some(rest) = id.strip_prefix("plugin:") {
            if let Some((plugin_id, command_id)) = rest.split_once(':') {
                let (plugin_id, command_id) = (plugin_id.to_string(), command_id.to_string());
                self.run_plugin_command(&plugin_id, &command_id, cx);
            } else {
                self.show_notice(format!("Unknown command: {id}"), cx);
            }
            return;
        }
        // Core plugins (Settings -> Core plugins): a disabled
        // module's commands refuse, wherever they were invoked
        // from (palette, hotkey, ribbon pin).
        if let Some(plugin) = self.disabled_core_plugin_for(id) {
            self.show_notice(
                format!(
                    "{} is turned off \u{2014} enable it in Settings \u{2192} Core plugins",
                    plugin.name
                ),
                cx,
            );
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
                if self.stats_tab_active() {
                    self.close_stats_tab(cx);
                } else if let Some(kind) =
                    self.active_note_id().and_then(|id| self.feat_tab_kind(id))
                {
                    self.close_feat_tab(kind, cx);
                } else if let Some(id) = self.active_note_id().filter(|id| self.is_todo_tab(*id)) {
                    self.close_todo_tab(id, cx);
                } else if let Some(note) = self.active_note() {
                    self.close(note, cx);
                }
            }
            "close-all-tabs" => self.close_all_tabs(cx),
            "toggle-pin-tab" => self.toggle_pin_active_tab(cx),
            "toggle-stacked-tabs" => self.toggle_stacked_tabs(cx),
            "close-other-tabs" => match self.active_note_id() {
                Some(id) => self.close_other_tabs_id(id, cx),
                None => self.show_notice("Open a tab first", cx),
            },
            "close-tabs-to-right" => match self.active_note_id() {
                Some(id) => self.close_tabs_to_right_id(id, cx),
                None => self.show_notice("Open a tab first", cx),
            },
            "add-tab-to-new-group" => match self.active_note_id() {
                Some(id) => self.new_group_for_tab_id(id, cx),
                None => self.show_notice("Open a tab first", cx),
            },
            "remove-tab-from-group" => match self.active_note_id() {
                Some(id) => self.assign_tab_to_group_id(id, None, cx),
                None => self.show_notice("Open a tab first", cx),
            },
            "edit-tab-group" => {
                let group = self
                    .active_note_id()
                    .and_then(|id| self.tab_state.group_of(id))
                    .map(|group| group.id.clone());
                match group {
                    Some(group_id) => self.open_tab_group_editor(&group_id, cx),
                    None => self
                        .show_notice("The active tab is not in a group — add it to one first", cx),
                }
            }
            "toggle-tab-group-collapsed" => {
                let group = self
                    .active_note_id()
                    .and_then(|id| self.tab_state.group_of(id))
                    .map(|group| group.id.clone());
                match group {
                    Some(group_id) => self.toggle_group_collapsed(&group_id, cx),
                    None => self.show_notice("The active tab is not in a group", cx),
                }
            }
            "next-tab" => self.cycle_tab(1, cx),
            "previous-tab" => self.cycle_tab(-1, cx),
            "duplicate-note" => {
                self.with_active_note(cx, |this, note, cx| this.duplicate_note(note, cx))
            }
            "rename-note" => {
                if let Some(note) = self.active_note() {
                    self.start_rename_title(note, cx);
                } else {
                    self.show_notice("Open a note first", cx);
                }
            }
            "rename-folder" => self.rename_selected_folder(window, cx),
            "delete-note" => {
                self.with_active_note(cx, |this, note, cx| this.request_delete_note(note, cx))
            }
            "toggle-bookmark" => {
                self.with_active_note(cx, |this, note, cx| this.toggle_bookmark(note, cx))
            }
            "bookmark-heading" => self.bookmark_active_heading(cx),
            "bookmark-block" => self.bookmark_active_block(cx),
            "bookmark-search" => self.bookmark_current_search(cx),
            "bookmark-folder" => self.bookmark_active_folder(cx),
            "bookmark-all-tabs" => self.bookmark_all_tabs(cx),
            "new-bookmark-group" => self.new_bookmark_group(cx),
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
            "export-pdf-batch" => self.open_pdf_export_batch(cx),
            "print-note" => self.run_export(crate::export::ExportFormat::Print, cx),
            "export-dialog" => self.open_export_dialog(cx),
            "export-html" => self.run_export(crate::export::ExportFormat::Html, cx),
            "export-site" => self.run_export(crate::export::ExportFormat::Site, cx),
            "export-web-app" => self.run_export(crate::export::ExportFormat::WebApp, cx),
            "publish-site" => self.open_publish_dialog(cx),
            "export-docx" => self.run_export(crate::export::ExportFormat::Docx, cx),
            "export-odt" => self.run_export(crate::export::ExportFormat::Odt, cx),
            "export-text" => self.run_export(crate::export::ExportFormat::Text, cx),
            "copy-as-html" => self.run_export(crate::export::ExportFormat::CopyHtml, cx),
            "copy-as-plain-text" => self.run_export(crate::export::ExportFormat::CopyPlain, cx),
            "version-history" => self.with_active_note(cx, |this, note, cx| {
                this.open_version_history_for_note(note, cx)
            }),
            "file-recovery" => {
                self.with_active_note(cx, |this, note, cx| this.open_snapshot_browser(note, cx))
            }
            "open-vault" => self.open_vault_picker(window, cx),
            "switch-vault" => self.open_vault_switcher(cx),
            "quick-switcher" => self.toggle_switcher(window, cx),
            "show-search" => self.focus_search(window, cx),
            "show-files" => self.show_in_left(LeftView::Files, cx),
            "toggle-navigator-explorer" => self.toggle_explorer_mode(cx),
            "show-bookmarks" => self.show_in_left(LeftView::Bookmarks, cx),
            "show-tags" => self.show_in_left(LeftView::Tags, cx),
            "show-outline" => self.show_in_right(RightTab::Outline, cx),
            "show-backlinks" => self.show_in_right(RightTab::Backlinks, cx),
            "show-links" => self.show_in_right(RightTab::Links, cx),
            "toggle-backlinks-in-document" => self.toggle_backlinks_in_document(cx),
            "show-related-notes" => self.show_in_right(RightTab::Related, cx),
            "show-link-suggestions" => self.show_in_right(RightTab::Related, cx),
            "scan-attachments-ocr" => self.scan_ocr_command(cx),
            "show-duplicates" => self.open_duplicates(cx),
            "show-properties" => self.show_in_right(RightTab::Properties, cx),
            "show-tasks" => self.show_in_right(RightTab::Tasks, cx),
            "show-reports" => self.show_in_left(LeftView::Reports, cx),
            "show-ai-panel" => self.show_in_left(LeftView::Ai, cx),
            "semantic-search" => {
                self.ai_panel.tab = super::ai_pane::AiTab::Semantic;
                self.show_in_left(LeftView::Ai, cx);
            }
            "ai-chat" => {
                self.ai_panel.tab = super::ai_pane::AiTab::Chat;
                self.show_in_left(LeftView::Ai, cx);
            }
            "suggest-tags" => {
                self.ai_panel.tab = super::ai_pane::AiTab::Tags;
                self.show_in_left(LeftView::Ai, cx);
            }
            "show-vault-statistics" => self.open_stats_tab(cx),
            "open-flashcards" => self.open_feat_tab(super::study_features::FeatTab::Flashcards, cx),
            "export-flashcards-anki" => self.export_flashcards_anki(cx),
            "open-study-mode" => self.open_feat_tab(super::study_features::FeatTab::Study, cx),
            "check-task-reminders" => self.check_reminders_now(true, cx),
            "toggle-pomodoro" => self.toggle_pomodoro(cx),
            "random-note" => self.open_random_note(cx),
            "random-note-from-search" => self.open_random_from_search(cx),
            "rename-tag" => match self.selected_tag.clone() {
                Some(tag) => self.open_tag_rename(tag, cx),
                None => {
                    self.show_in_left(LeftView::Tags, cx);
                    self.show_notice("Pick a tag first, then rename it from its row", cx);
                }
            },
            "extract-selection-to-note" => self.extract_selection_to_note(cx),
            "split-note-by-headings" => self.split_note_by_headings(cx),
            "open-web-viewer" => self.open_web_viewer(None, window, cx),
            "save-web-clip" => self.web_save_clip(cx),
            "clip-url" => self.open_clip_url("", window, cx),
            "save-link" => self.open_link_bucket(window, cx),
            "open-link-bucket" => self.open_link_index(cx),
            "copy-clip-bookmarklet" => self.copy_clip_bookmarklet(cx),
            "insert-citation" => self.open_citation(window, cx),
            "insert-reference-list" => self.insert_reference_list(cx),
            "share-note" => self.open_share_note(window, cx),
            "image-zoom-in" => self.media_zoom(1.25, cx),
            "image-zoom-out" => self.media_zoom(1.0 / 1.25, cx),
            "image-zoom-fit" => self.media_zoom_fit(cx),
            "image-zoom-actual" => self.media_zoom_actual(cx),
            "media-next-in-folder" => self.media_neighbour(1, cx),
            "media-previous-in-folder" => self.media_neighbour(-1, cx),
            "media-copy-path" => self.media_copy_path(cx),
            "media-play-pause" => self.media_play_pause(cx),
            "record-audio" => self.toggle_recording(cx),
            "global-capture" | "inbox-triage" => {
                self.open_system_modal(crate::system_features::SysModal::Capture, cx)
            }
            "voice-to-text" => self.open_system_modal(crate::system_features::SysModal::Voice, cx),
            "backup-health" => self.open_system_modal(crate::system_features::SysModal::Backup, cx),
            "backup-now" => self.run_backup_now(cx),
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
            "new-todo-board" => self.create_todo_board(cx),
            "open-todo-board" => self.open_todo_command(cx),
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
            "toggle-reading-view" => self.toggle_reading(cx),
            "reading-view" => self.set_view_mode(crate::reading::ViewMode::Reading, cx),
            "block-editor" => self.set_view_mode(crate::reading::ViewMode::Blocks, cx),
            "live-preview" => self.set_view_mode(crate::reading::ViewMode::LivePreview, cx),
            "source-mode" => self.set_view_mode(crate::reading::ViewMode::Source, cx),
            "toggle-source-mode" => self.toggle_source(cx),
            "zoom-in" => self.step_zoom(1.0, cx),
            "zoom-out" => self.step_zoom(-1.0, cx),
            "zoom-reset" => self.reset_zoom(cx),
            "toggle-readable-line-length" => self.toggle_readable_line_length(cx),
            "toggle-editor-alignment" => self.toggle_editor_alignment(cx),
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
            "open-mcp-log" => self.open_mcp_log(cx),
            "check-for-updates" => self.check_for_updates(cx),
            "toggle-terminal" => self.toggle_terminal(cx),
            "new-terminal" => self.new_terminal_tab(cx),
            "new-tab" => self.add_note(cx),
            "new-note-new-tab" => self.add_note(cx),
            "new-window" => self.open_new_window(window, cx),
            "go-to-tab-1" => self.activate_tab_at(0, cx),
            "go-to-tab-2" => self.activate_tab_at(1, cx),
            "go-to-tab-3" => self.activate_tab_at(2, cx),
            "go-to-tab-4" => self.activate_tab_at(3, cx),
            "go-to-tab-5" => self.activate_tab_at(4, cx),
            "go-to-tab-6" => self.activate_tab_at(5, cx),
            "go-to-tab-7" => self.activate_tab_at(6, cx),
            "go-to-tab-8" => self.activate_tab_at(7, cx),
            "go-to-last-tab" => self.activate_tab_at(usize::MAX, cx),
            "insert-link" => self.wrap_selection(crate::commands::link_wrap, cx),
            "toggle-comment" => self.wrap_selection(crate::commands::comment_wrap, cx),
            "add-property" => self.start_add_property(cx),
            "toggle-checkbox" => {
                self.editor_at_caret(cx, |editor, cx| editor.toggle_checkbox_at_caret(cx))
            }
            "delete-line" => self.editor_at_caret(cx, |editor, cx| editor.delete_line_at_caret(cx)),
            "toggle-code" => self.editor_at_caret(cx, |editor, cx| {
                editor.toggle_mark(markdown::Mark::Code, cx)
            }),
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
                    "Developer mode on"
                } else {
                    "Developer mode off"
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
            "replace-in-vault" => self.open_vault_replace(cx),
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
            "insert-date" | "insert-time" | "insert-datetime" => self.insert_datetime(id, cx),
            "insert-emoji" => self.type_at_caret(":", cx),
            "insert-wikilink" => self.type_at_caret("[[", cx),
            "insert-embed" => self.type_at_caret("![[", cx),
            "insert-footnote" => self.insert_text_at_caret("[^1]", 2..3, cx),
            "insert-mermaid" => {
                self.insert_text_at_caret("```mermaid\ngraph TD\n    A --> B\n```\n", 24..25, cx)
            }
            "import-notes" => self.open_import_wizard(cx),
            "open-diagram-editor" => {
                self.open_diagram_editor(crate::mermaid_editor::TEMPLATES[0].source, cx)
            }
            "diagram-gallery" => {
                self.open_diagram_editor(crate::mermaid_editor::TEMPLATES[0].source, cx);
                self.seed_diagram_gallery(cx);
            }
            "export-diagram-svg" => self.diagram_export_command(false, cx),
            "export-diagram-png" => self.diagram_export_command(true, cx),
            "insert-dataview-query" => {
                self.insert_text_at_caret("```dataview\nLIST\nFROM \"\"\n```\n", 24..24, cx)
            }
            "insert-tasks-query" => {
                self.insert_text_at_caret("```tasks\nnot done\n```\n", 9..17, cx)
            }
            "start-presentation" => self.slides_start(cx),
            "export-slides-html" => self.slides_export_html(cx),
            "export-slides-pdf" => self.slides_export_pdf(cx),
            "open-mind-map" => self.mindmap_toggle(cx),
            "insert-chart-block" => self.insert_chart_block(cx),
            "show-word-count" => self.show_word_count(cx),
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
            "git-time-machine" => self.with_active_note(cx, |this, note, cx| {
                this.open_history_pane_for_note(note, HistoryPane::TimeMachine, cx)
            }),
            "git-blame" => self.with_active_note(cx, |this, note, cx| {
                this.open_history_pane_for_note(note, HistoryPane::Blame, cx)
            }),
            "git-stash" => {
                self.show_git_panel(cx);
                self.git_stash_push(cx);
            }
            "open-sync" => self.open_sync_dialog(cx),
            "git-sync-now" => self.run_git_sync(cx),
            "remote-sync-now" => self.run_remote_sync(false, cx),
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
            "toggle-bold"
            | "toggle-italic"
            | "toggle-strikethrough"
            | "toggle-highlight"
            | "toggle-inline-code"
            | "toggle-underline"
            | "heading-1"
            | "heading-2"
            | "heading-3"
            | "toggle-bullet-list"
            | "toggle-numbered-list"
            | "toggle-task-list"
            | "toggle-blockquote" => self.format_command(id, cx),
            "toggle-formatting-toolbar" => self.toggle_formatting_toolbar(cx),
            "create-note-to-right" => {
                // Split first (or focus the right pane), then create
                // there — Obsidian's Ctrl+Shift+N.
                match &self.split {
                    None => self.split_pane(crate::layout::SplitAxis::Right, cx),
                    Some(split) if !split.focused_second => self.focus_pane(true, cx),
                    Some(_) => {}
                }
                self.add_note(cx);
            }
            "close-tab-group" => self.close_tab_group(cx),
            "close-window" => self.request_window_close(window, cx),
            "copy-path-app-url" => self.with_active_note(cx, |this, note, cx| {
                this.copy_path_variant(note, crate::commands::CopyPath::AppUrl, cx)
            }),
            "copy-path-vault" => self.with_active_note(cx, |this, note, cx| {
                this.copy_path_variant(note, crate::commands::CopyPath::Vault, cx)
            }),
            other => self.show_notice(format!("Unknown command: {other}"), cx),
        }
    }

    /// Type `text` into the active editor as if keyed, so a trigger
    /// (`:` emoji, `[[` wikilink, `![[` embed) opens its menu.
    pub(super) fn type_at_caret(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some(open) = self.active_open() else {
            self.show_notice("Open a note first", cx);
            return;
        };
        let editor = open.editor.clone();
        editor.update(cx, |editor, cx| editor.insert_text(text, cx));
        if let Some(note) = self.active_note() {
            self.pending_focus = self.note_id(note);
        }
        cx.notify();
    }

    /// Insert date, time, or both at the caret, in the format from
    /// Settings → Editor (moment-style, like templates).
    pub(super) fn insert_datetime(&mut self, id: &str, cx: &mut Context<Self>) {
        let (format, fallback) = match id {
            "insert-time" => (
                self.settings.time_format.clone(),
                crate::writing::DEFAULT_TIME_FORMAT,
            ),
            "insert-datetime" => (
                self.settings.datetime_format.clone(),
                crate::writing::DEFAULT_DATETIME_FORMAT,
            ),
            _ => (
                self.settings.date_format.clone(),
                crate::writing::DEFAULT_DATE_FORMAT,
            ),
        };
        let now = chrono::Local::now().naive_local();
        let text = crate::writing::format_insert(now, &format, fallback);
        let end = text.len();
        self.insert_text_at_caret(&text, end..end, cx);
    }

    /// Splice `text` over the selection on the markdown source (the
    /// `insert_math` path): one undo step through the document, note
    /// dirty like a typed edit, caret/selection at `select` (byte
    /// offsets inside `text`).
    pub(crate) fn insert_text_at_caret(
        &mut self,
        text: &str,
        select: std::ops::Range<usize>,
        cx: &mut Context<Self>,
    ) {
        let Some((_, _, low, high)) = self.selection_range(cx) else {
            self.show_notice("Open a note first", cx);
            return;
        };
        let select = low + select.start.min(text.len())..low + select.end.min(text.len());
        self.apply_source_splice(low, high, text, select, cx);
    }

    /// Splice `text` over byte range `low..high` of the active
    /// note's body source (the `selection_range` coordinate
    /// space), one undo step through the document, caret/selection
    /// at `select` (absolute byte offsets in the new source).
    /// Shared by
    /// insert-at-caret and plugin editor edits
    /// (`mindvault.editor.*`), whose host-side diff is expressed
    /// in exactly this range+text form.
    pub(super) fn apply_source_splice(
        &mut self,
        low: usize,
        high: usize,
        text: &str,
        select: std::ops::Range<usize>,
        cx: &mut Context<Self>,
    ) {
        let Some(note) = self.active_note() else {
            self.show_notice("Open a note first", cx);
            return;
        };
        let Some(open) = self.open.get(&note) else {
            self.show_notice("Open a note first", cx);
            return;
        };
        let document = open.document.clone();
        let editor = open.editor.clone();
        let mode = editor.read(cx).mode();
        let source = match mode {
            Mode::Source | Mode::LivePreview => document.read(cx).source(),
            Mode::Blocks => {
                let marks = <App as markdown::AppExt>::marks(cx);
                markdown::serialize_at_many(document.read(cx).doc(), &[], &marks).0
            }
        };
        let (low, high) = (low.min(source.len()), high.min(source.len()));
        let (low, high) = if low <= high {
            (low, high)
        } else {
            (high, low)
        };
        let mut new_source = String::with_capacity(source.len() + text.len());
        new_source.push_str(&source[..low]);
        new_source.push_str(text);
        new_source.push_str(&source[high..]);
        let revision = document.read(cx).revision();
        let edit = editor::SourceEdit {
            range: low..high,
            text: text.to_string(),
        };
        if document
            .update(cx, |document, cx| document.apply(revision, &[edit], cx))
            .is_err()
        {
            self.show_notice("Could not insert", cx);
            return;
        }
        let (from, to) = (
            select.start.min(new_source.len()),
            select.end.min(new_source.len()),
        );
        let cursor_at = |offset: usize, cx: &App| match mode {
            Mode::Source | Mode::LivePreview => {
                Cursor::new(0, Part::Code, offset.min(new_source.len()))
            }
            Mode::Blocks => {
                let marks = <App as markdown::AppExt>::marks(cx);
                markdown::parse_at(&new_source, offset.min(new_source.len()), &marks).1
            }
        };
        let anchor = cursor_at(from, cx);
        let head = cursor_at(to, cx);
        editor.update(cx, |editor, cx| {
            editor.select(Selection::new(anchor, head), cx)
        });
        self.pending_focus = self.note_id(note);
        cx.notify();
    }

    /// The active note's word goal: its `word-goal` frontmatter, else
    /// the Settings → Editor default; 0 means no goal.
    pub(super) fn word_goal_for(&self, note: usize) -> u32 {
        self.notes
            .get(note)
            .and_then(|note| crate::writing::goal_from_frontmatter(note.frontmatter.as_deref()))
            .unwrap_or(self.settings.word_goal)
    }

    /// "Show word count": the status bar's numbers in one notice,
    /// selection included.
    pub(super) fn show_word_count(&mut self, cx: &mut Context<Self>) {
        let Some(note) = self.active_note() else {
            self.show_notice("Open a note first", cx);
            return;
        };
        let Some(open) = self.open.get(&note) else {
            self.show_notice("Open a note first", cx);
            return;
        };
        let source = open.document.read(cx).source();
        let counted = crate::writing::stats(&source);
        let mut message = format!("{} words · {} characters", counted.words, counted.chars);
        if let Some(reading) = crate::writing::reading_time(counted.words) {
            message.push_str(&format!(" · {reading}"));
        }
        let goal = self.word_goal_for(note);
        if goal > 0 {
            let (_, label) = crate::writing::goal_progress(counted.words, goal);
            message.push_str(&format!(" · goal {label}"));
        }
        if let Some(selected) = open.editor.read(cx).selected_source() {
            let selection = crate::writing::stats(&selected);
            message.push_str(&format!(
                " · selection {} words, {} characters",
                selection.words, selection.chars
            ));
        }
        self.show_notice(message, cx);
    }

    /// Formatting commands (toolbar + palette): the same Bezel
    /// editor operations the editor chords run, so toolbar, menu
    /// and keys can never disagree. Honest about the modes where
    /// formatting does not apply instead of silently no-oping.
    pub(super) fn format_command(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(note) = self.active_note() else {
            self.show_notice("Open a note first", cx);
            return;
        };
        let Some(open) = self.open.get(&note) else {
            self.show_notice("Open a note first", cx);
            return;
        };
        if open.view.mode.is_reading() {
            self.show_notice("Switch to the block editor or live preview to format", cx);
            return;
        }
        let editor = open.editor.clone();
        if editor.read(cx).mode() == Mode::Source {
            self.show_notice(
                "Formatting applies in the block editor and live preview, not source mode",
                cx,
            );
            return;
        }
        let mark = match id {
            "toggle-bold" => Some(markdown::Mark::Bold),
            "toggle-italic" => Some(markdown::Mark::Italic),
            "toggle-strikethrough" => Some(markdown::Mark::Strike),
            "toggle-highlight" => Some(markdown::Mark::Custom(editor::HIGHLIGHT_MARK.to_string())),
            "toggle-inline-code" => Some(markdown::Mark::Code),
            "toggle-underline" => Some(markdown::Mark::Underline),
            _ => None,
        };
        if let Some(mark) = mark {
            editor.update(cx, |editor, cx| editor.toggle_mark(mark, cx));
        } else if id == "toggle-blockquote" {
            let block = editor.read(cx).selection().head.block;
            editor.update(cx, |editor, cx| editor.toggle_quote(block, None, cx));
        } else {
            // Block turns toggle back to plain text, like the
            // slash/block menus' vocabulary (editor::turns).
            let label = match id {
                "heading-1" => "Heading 1",
                "heading-2" => "Heading 2",
                "heading-3" => "Heading 3",
                "toggle-bullet-list" => "Bullet",
                "toggle-numbered-list" => "Numbered",
                "toggle-task-list" => "Task",
                _ => return,
            };
            let current = editor.read(cx).formatting().block;
            let target = if current.as_deref() == Some(label) {
                "Text"
            } else {
                label
            };
            let Some((_, kind)) = editor::turns()
                .into_iter()
                .find(|(held, _)| &**held == target)
            else {
                return;
            };
            let block = editor.read(cx).selection().head.block;
            editor.update(cx, |editor, cx| editor.set_block(block, kind, cx));
        }
        self.pending_focus = self.note_id(note);
        cx.notify();
    }

    /// Copy one spelling of a note's path (reference #18), with a
    /// notice saying which — and an honest refusal for an unsaved
    /// note or a file outside the vault.
    pub(super) fn copy_path_variant(
        &mut self,
        note: usize,
        kind: crate::commands::CopyPath,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.note_path(note) else {
            self.show_notice("Save the note first — it has no path yet", cx);
            return;
        };
        self.copy_path_text(kind, &path, cx);
    }

    /// The shared tail for notes, attachments and folders.
    pub(super) fn copy_path_text(
        &mut self,
        kind: crate::commands::CopyPath,
        path: &std::path::Path,
        cx: &mut Context<Self>,
    ) {
        match crate::commands::copy_path_text(
            kind,
            &self.vault_name,
            self.vault_path.as_deref(),
            path,
        ) {
            Some(text) => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                self.show_notice(format!("Path copied {}", kind.label()), cx);
            }
            None => self.show_notice(
                "That file is outside the vault — only the system path exists",
                cx,
            ),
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

    /// Ctrl/Cmd+1..8 / +9: activate a tab by strip position
    /// (`usize::MAX` = last). Out of range is a quiet no-op, like
    /// Obsidian's.
    pub(super) fn activate_tab_at(&mut self, index: usize, cx: &mut Context<Self>) {
        if (self.canvas_pane.is_some() || self.drawing_pane.is_some()) && !self.leave_panes(cx) {
            return;
        }
        let tabs = self.tabs.tabs();
        let at = if index == usize::MAX {
            tabs.len().saturating_sub(1)
        } else {
            index
        };
        let Some(id) = tabs.get(at).copied() else {
            return;
        };
        if self.tabs.activate(&id) {
            if self.tab_state.stacked {
                self.stacked_reveal.set(true);
            }
            self.graph = None;
            self.kanban_sync(cx);
            self.base_pane = None;
            self.pending_focus = Some(id);
            self.persist_state(cx);
            cx.notify();
        }
    }

    /// Run an editor-at-caret operation on the active note.
    pub(super) fn editor_at_caret(
        &mut self,
        cx: &mut Context<Self>,
        op: impl FnOnce(&mut editor::Editor, &mut Context<editor::Editor>),
    ) {
        let Some(open) = self.active_open() else {
            self.show_notice("Open a note first", cx);
            return;
        };
        let editor = open.editor.clone();
        editor.update(cx, op);
        if let Some(note) = self.active_note() {
            self.pending_focus = self.note_id(note);
        }
        cx.notify();
    }

    /// Splice a wrap (`[sel](url)`, `%%sel%%`) over the selection.
    pub(super) fn wrap_selection(
        &mut self,
        wrap: fn(&str) -> (String, std::ops::Range<usize>),
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.active_open() else {
            self.show_notice("Open a note first", cx);
            return;
        };
        let selected = open.editor.read(cx).selected_source().unwrap_or_default();
        let (text, select) = wrap(&selected);
        self.insert_text_at_caret(&text, select, cx);
    }

    pub(super) fn cycle_tab(&mut self, step: isize, cx: &mut Context<Self>) {
        if (self.canvas_pane.is_some() || self.drawing_pane.is_some()) && !self.leave_panes(cx) {
            return;
        }
        if self.tabs.cycle(step) {
            if let Some(id) = self.tabs.active().copied() {
                if self.tab_state.stacked {
                    self.stacked_reveal.set(true);
                }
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
