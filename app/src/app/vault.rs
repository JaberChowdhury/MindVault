//! `NotesApp` methods: vault.
//! Split mechanically from `app.rs` (Wave 7 architecture);
//! the methods are unchanged, only their visibility widened to
//! `pub(super)` so sibling modules and `app.rs` can call them.

use super::*;

impl NotesApp {
    // ---- the vault -------------------------------------------------------

    /// Load a note's frontmatter and body from disk if they are not in
    /// memory yet. Notes are created empty (see `read_note`) and read
    /// lazily, so every path that writes a note's content must call this
    /// first or it would write an empty body over the file. A note that
    /// is open or dirty already holds the live copy and is left alone.
    pub(super) fn ensure_loaded(&mut self, note: usize) {
        if self.open.contains_key(&note) || self.dirty.contains(&note) {
            return;
        }
        let Some(current) = self.notes.get(note) else {
            return;
        };
        if !current.source.is_empty() || current.frontmatter.is_some() {
            return;
        }
        let Some(path) = current.path.clone() else {
            return;
        };
        if let Ok(contents) = std::fs::read_to_string(&path) {
            self.disk_hashes
                .insert(path, crate::watcher::content_hash(contents.as_bytes()));
            let (frontmatter, body) = frontmatter::split(&contents);
            self.notes[note].frontmatter = frontmatter;
            self.notes[note].source = body;
        }
    }

    /// Drop one open editor/document, unregistering its attachment
    /// target so the registry tracks open editors, not every editor
    /// ever created. Every `open.remove` goes through here.
    pub(super) fn drop_open(&mut self, note: usize, cx: &App) -> Option<OpenNote> {
        let open = self.open.remove(&note)?;
        crate::attachments::unregister(cx, open.editor.entity_id());
        Some(open)
    }

    /// Drop every open editor (vault switch, tab restore).
    pub(super) fn clear_open(&mut self, cx: &App) {
        for (_, open) in self.open.drain() {
            crate::attachments::unregister(cx, open.editor.entity_id());
        }
    }

    /// Release a closed note's in-memory body and frontmatter. The
    /// file on disk is the copy now; `ensure_loaded` reads it back
    /// on reopen, and search/backlinks/tags cover closed notes via
    /// the vault index. Keeping every ever-opened body resident made
    /// RSS grow with the number of distinct notes visited. Untitled
    /// notes (no file), missing files and conflicted notes keep
    /// theirs: for them memory may be the only copy.
    pub(super) fn evict_closed_source(&mut self, note: usize) {
        if self.open.contains_key(&note)
            || self.missing.contains(&note)
            || self.conflicts.contains(&note)
        {
            return;
        }
        let Some(current) = self.notes.get_mut(note) else {
            return;
        };
        if current.path.as_deref().is_some_and(Path::is_file) {
            current.source = String::new();
            current.frontmatter = None;
        }
    }

    /// The configured default faces for a fresh tab.
    pub(super) fn default_tab_faces(
        &self,
    ) -> (
        crate::reading::ViewMode,
        crate::reading::ViewMode,
        crate::reading::ViewMode,
    ) {
        let edit_mode = match self.settings.default_editing_mode {
            crate::settings::DefaultEditingMode::Blocks => crate::reading::ViewMode::Blocks,
            crate::settings::DefaultEditingMode::LivePreview => {
                crate::reading::ViewMode::LivePreview
            }
            crate::settings::DefaultEditingMode::Source => crate::reading::ViewMode::Source,
        };
        crate::reading::ViewMode::for_new_tab(
            edit_mode,
            matches!(
                self.settings.default_view,
                crate::settings::DefaultView::Reading
            ),
        )
    }

    pub(super) fn ensure_open(&mut self, note: usize, cx: &mut Context<Self>) {
        if self.open.contains_key(&note) {
            // Already open in a tab: keep its face. Open only in
            // the background (its tab was closed, or it was
            // pre-opened): this is a new tab, so the configured
            // default view / editing mode applies again instead
            // of the face stamped at first open.
            let in_tab = self.note_id(note).is_some_and(|id| {
                self.tabs.contains(&id)
                    || self
                        .split
                        .as_ref()
                        .is_some_and(|split| split.other.contains(&id))
            });
            if !in_tab {
                let (mode, edit_mode, pre_source_mode) = self.default_tab_faces();
                if let Some(open) = self.open.get_mut(&note) {
                    open.view.mode = mode;
                    open.view.edit_mode = edit_mode;
                    open.view.pre_source_mode = pre_source_mode;
                    let editor = open.editor.clone();
                    let target = mode.editor_mode();
                    editor.update(cx, |editor, cx| editor.set_mode(target, cx));
                }
            }
            return;
        }
        // The editor gets the body only; frontmatter is kept aside on
        // the note and rejoined on save.
        self.ensure_loaded(note);
        let source = self.notes[note].source.clone();
        let scroll = ScrollHandle::new();
        let document = cx.new(|cx| Document::new(&source, cx));
        // Relative image links resolve against the note's own folder, so
        // `../attachments/pic.png` paints. A note with no file yet
        // resolves against the vault root, which is where its pasted
        // images are linked from.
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
        // Fold settings from Settings, and this note's folds from the
        // last session, restored against the note as it stands.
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
        cx.subscribe(
            &document,
            move |this, _document, event: &DocumentEvent, cx| {
                if !event.edited() {
                    return;
                }
                let before = this.notes[note].source.clone();
                if let Some(open) = this.open.get(&note) {
                    this.notes[note].source = open.document.read(cx).source();
                }
                if this.lint_suppressed.remove(&note) {
                    // The linter's own format-on-save edit: the buffer
                    // is synced above, but the save that follows (or
                    // just landed) owns the dirty flag.
                    this.find_note_edited(note, cx);
                    this.refresh_spellcheck(note, cx);
                    return;
                }
                this.on_note_edited(note, cx);
                this.find_note_edited(note, cx);
                this.refresh_spellcheck(note, cx);
                this.suggest_note_edited(note);
                // A checkbox flip stamps (or un-stamps) the Tasks done
                // date. Deferred: applying inside the document's own
                // event would re-enter it, and the recompute against the
                // then-current text keeps typing done meanwhile intact.
                if crate::tasks::stamp_toggles(
                    &before,
                    &this.notes[note].source,
                    crate::tasks::today(),
                )
                .is_some()
                {
                    cx.spawn(async move |this, cx| {
                        this.update(cx, |this, cx| {
                            let Some(current) =
                                this.notes.get(note).map(|note| note.source.clone())
                            else {
                                return;
                            };
                            if let Some(stamped) = crate::tasks::stamp_toggles(
                                &before,
                                &current,
                                crate::tasks::today(),
                            ) {
                                this.apply_task_source(note, &stamped, cx);
                            }
                        })
                        .ok();
                    })
                    .detach();
                }
            },
        )
        .detach();
        // Source mode is not spellchecked; switching forms
        // repaints (or clears) the underlines. The font slot
        // follows the form too: source takes the editor font,
        // the rendered faces the reading font.
        cx.subscribe(&editor, |this, editor, event: &editor::EditorEvent, cx| {
            if matches!(event, editor::EditorEvent::ModeChanged(_)) {
                this.refresh_spellcheck_editor(&editor, cx);
                this.apply_font_to_editor(&editor, cx);
            }
        })
        .detach();
        self.apply_font_to_editor(&editor, cx);
        // Default view / editing mode (Settings -> Editor): a tab
        // opened for the first time lands on the configured face.
        // Layout restore re-applies each tab's saved face after
        // this, so restored sessions keep theirs.
        let mut view = crate::reading::TabView::new(cx);
        let (mode, edit_mode, pre_source_mode) = self.default_tab_faces();
        view.mode = mode;
        view.edit_mode = edit_mode;
        view.pre_source_mode = pre_source_mode;
        // A fresh editor is in blocks form; put it in the form
        // the opening face needs (live preview or source; reading
        // keeps blocks under the read-only render).
        let editor_mode = view.mode.editor_mode();
        if editor_mode != Mode::Blocks {
            editor.update(cx, |editor, cx| editor.set_mode(editor_mode, cx));
        }
        self.open.insert(
            note,
            OpenNote {
                document,
                editor,
                scroll,
                scroll_bar: scroll::ScrollbarState::new(Painter::of(cx)),
                view,
            },
        );
        self.refresh_spellcheck(note, cx);
    }

    /// The folder relative links in `note` resolve against: the note's
    /// own folder, or the vault root for a note with no file yet.
    pub(crate) fn note_dir(&self, note: usize) -> Option<PathBuf> {
        self.notes
            .get(note)
            .and_then(|note| note.path.as_ref())
            .and_then(|path| path.parent().map(Path::to_path_buf))
            .or_else(|| self.vault_path.clone())
    }

    /// Tell the attachment store where `editor`'s pasted/dropped pictures
    /// belong, from the current vault and attachments-folder setting.
    pub(super) fn register_editor_target(&self, note: usize, editor: gpui::EntityId, cx: &mut App) {
        let (Some(vault), Some(note_dir)) = (self.vault_path.clone(), self.note_dir(note)) else {
            return;
        };
        crate::attachments::set_use_wikilinks(cx, self.settings.use_wikilinks);
        crate::attachments::register(
            cx,
            editor,
            crate::attachments::Target {
                vault,
                folder: crate::attachments::effective_folder(&self.settings.attachments_folder),
                note_dir,
            },
        );
    }

    /// Re-point every open editor at the current vault/setting and base
    /// directory (vault switch, setting edit, note moved).
    pub(super) fn refresh_attachment_targets(&mut self, cx: &mut Context<Self>) {
        let open: Vec<(usize, Entity<Editor>)> = self
            .open
            .iter()
            .map(|(note, open)| (*note, open.editor.clone()))
            .collect();
        for (note, editor) in open {
            self.register_editor_target(note, editor.entity_id(), cx);
            let base = self.note_dir(note);
            editor.update(cx, |editor, cx| editor.set_base(base, cx));
        }
    }

    /// One note moved/renamed: its editor's base and store target follow.
    pub(super) fn refresh_editor_base(&mut self, note: usize, cx: &mut Context<Self>) {
        if let Some(open) = self.open.get(&note) {
            let editor = open.editor.clone();
            self.register_editor_target(note, editor.entity_id(), cx);
            let base = self.note_dir(note);
            editor.update(cx, |editor, cx| editor.set_base(base, cx));
        }
    }

    /// List files the image store just created (paste/drop) in the
    /// explorer, and surface store failures. The store runs inside the
    /// editor's update, so it queues these; the edit it causes lands here.
    pub(super) fn drain_created_attachments(&mut self, cx: &mut Context<Self>) {
        for failure in crate::attachments::take_failures(cx) {
            self.set_status(failure, true);
        }
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        let mut added = false;
        for path in crate::attachments::take_created(cx, &vault) {
            if self.attachments.iter().any(|a| a.path == path)
                || !path.is_file()
                || self.path_excluded(Some(&path))
            {
                continue;
            }
            let folder = self.ensure_folder_for_path(&path);
            self.attachments.push(AttachmentFile {
                name: path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("attachment")
                    .to_string(),
                kind: crate::attachments::classify(&path),
                path,
                folder,
            });
            added = true;
        }
        if added {
            self.refresh_git_status(cx);
            cx.notify();
        }
    }

    /// A click on an attachment: images preview in the editor area,
    /// everything else opens in the system's default application.
    pub(crate) fn open_attachment(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(attachment) = self.attachments.get(index) else {
            return;
        };
        let path = attachment.path.clone();
        // Route by extension first: a stale stored kind must
        // never send a `.todo` board to the default app/note.
        if crate::todo_format::is_todo_path(&path) {
            self.open_todo_path(path, cx);
        } else if attachment.kind == crate::attachments::Kind::Canvas {
            self.open_canvas_path(path, cx);
        } else if attachment.kind == crate::attachments::Kind::Base {
            self.open_base_path(path, cx);
        } else if attachment.kind == crate::attachments::Kind::Todo {
            self.open_todo_path(path, cx);
        } else if attachment.kind == crate::attachments::Kind::Pdf {
            self.open_pdf_viewer(path, 0, cx);
        } else if matches!(
            attachment.kind,
            crate::attachments::Kind::Image
                | crate::attachments::Kind::Audio
                | crate::attachments::Kind::Video
        ) {
            if !self.leave_panes(cx) {
                return;
            }
            self.base_pane = None;
            self.history_tab_active = false;
            self.pdf_viewer = None;
            self.open_media_preview(path, cx);
        } else {
            self.open_path_in_default_app(&path, cx);
        }
    }

    // ---- todo board host bridge -------------------------------------
    //
    // `todo_board.rs` lives at the crate root (like kanban/bases),
    // so the app-private pieces it needs are exposed here as one
    // narrow bridge instead of widening fields across the app.

    pub(crate) fn todo_leave_panes(&mut self, cx: &mut Context<Self>) -> bool {
        self.leave_panes(cx)
    }

    /// Clear the surfaces a board tab replaces in front of it
    /// (the open_stats_tab set).
    pub(crate) fn todo_clear_surfaces(&mut self) {
        self.base_pane = None;
        self.web_pane = None;
        self.history_tab_active = false;
        self.attachment_preview = None;
        self.graph = None;
        self.mindmap = None;
        self.slides = None;
    }

    pub(crate) fn todo_folder_path(&self, folder: Option<usize>) -> Option<PathBuf> {
        folder
            .and_then(|folder| self.folders.get(folder))
            .and_then(|folder| folder.path.clone())
    }

    /// List a just-created board/export in the explorer without a
    /// rescan (classify decides the kind).
    pub(crate) fn todo_register_attachment(&mut self, path: &Path) {
        if self.attachments.iter().any(|a| a.path == path) {
            return;
        }
        let folder = self.ensure_folder_for_path(path);
        self.attachments.push(AttachmentFile {
            name: path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("attachment")
                .to_string(),
            path: path.to_path_buf(),
            folder,
            kind: crate::attachments::classify(path),
        });
    }

    pub(crate) fn todo_record_own_write(&self, path: &Path, hash: u64) {
        self.own_writes.record_write(path, hash);
    }

    /// Focus a board's synthetic tab wherever it lives (the
    /// open_stats_tab shape): the other pane if it holds the tab,
    /// else this strip, opening the tab if it is new.
    pub(crate) fn todo_focus_tab(&mut self, id: NoteId, cx: &mut Context<Self>) {
        if !self.tabs.contains(&id)
            && self
                .split
                .as_ref()
                .is_some_and(|split| split.other.contains(&id))
        {
            self.focus_other_pane(cx);
        }
        self.tabs.open(id);
        self.pending_focus = None;
        self.ensure_split_editor(cx);
    }

    /// Remove a board tab from its strip; `false` when pinned
    /// (refused, with the usual notice). Mirrors close_stats_tab.
    pub(crate) fn todo_close_tab_strip(&mut self, id: NoteId, cx: &mut Context<Self>) -> bool {
        if !self.tabs.contains(&id)
            && self
                .split
                .as_ref()
                .is_some_and(|split| split.other.contains(&id))
        {
            self.focus_other_pane(cx);
        }
        if self.tab_state.is_pinned(id) {
            self.show_notice(
                format!(
                    "\u{201c}{}\u{201d} is pinned \u{2014} unpin the tab to close it",
                    self.todo_tab_title(id)
                ),
                cx,
            );
            return false;
        }
        self.tabs.close(&id);
        self.tab_state.forget(id);
        if self.tabs.is_empty()
            && let Some(split) = self.split.take()
        {
            self.tabs = split.other;
            self.tab_state = split.other_state;
            self.split_editor = None;
        }
        self.pending_focus = self.tabs.active().copied();
        self.ensure_split_editor(cx);
        true
    }

    pub(crate) fn open_path_in_default_app(&mut self, path: &Path, cx: &mut Context<Self>) {
        // `open_with_system` reports nothing back, so say what was asked
        // for rather than claiming it opened.
        cx.open_with_system(path);
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("file");
        self.show_notice(format!("Opening {name} in the default app"), cx);
    }

    pub(crate) fn close_attachment_preview(&mut self, cx: &mut Context<Self>) {
        self.pdf_viewer = None;
        self.player.stop();
        self.media_pane = None;
        if self.attachment_preview.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn attachments_field(&self) -> Entity<TextField> {
        self.attachments_field.clone()
    }

    pub(crate) fn drawings_field(&self) -> Entity<TextField> {
        self.drawings_field.clone()
    }

    /// Paths for the quick switcher's recent list, most recent
    /// first: this session's visit history (newest first), then the
    /// open tabs. The switcher merges these behind its persisted
    /// recent-files list.
    pub(crate) fn switcher_recent_paths(&self) -> Vec<PathBuf> {
        let mut paths: Vec<PathBuf> = Vec::new();
        let push = |paths: &mut Vec<PathBuf>, path: Option<PathBuf>| {
            if let Some(path) = path
                && !paths.contains(&path)
            {
                paths.push(path);
            }
        };
        for id in self.history.iter().rev() {
            let path = self
                .note_index(*id)
                .and_then(|note| self.notes.get(note))
                .and_then(|note| note.path.clone());
            push(&mut paths, path);
        }
        for note in self.all_tab_notes() {
            let path = self.notes.get(note).and_then(|note| note.path.clone());
            push(&mut paths, path);
        }
        paths
    }

    pub(super) fn visit(&mut self, note: usize) {
        let Some(id) = self.note_id(note) else {
            return;
        };
        if self.history.get(self.history_at) == Some(&id) {
            return;
        }
        self.history.truncate(self.history_at + 1);
        self.history.push(id);
        // Bounded: back/forward only needs recent visits, and an
        // uncapped Vec grew by one entry per note ever shown.
        const MAX_HISTORY: usize = 200;
        if self.history.len() > MAX_HISTORY {
            let excess = self.history.len() - MAX_HISTORY;
            self.history.drain(..excess);
        }
        self.history_at = self.history.len() - 1;
    }

    pub(crate) fn show(&mut self, note: usize, cx: &mut Context<Self>) {
        // A `.todo` path is a board, never a note editor —
        // whatever stale entry named it a note.
        if let Some(path) = self
            .notes
            .get(note)
            .and_then(|note| note.path.clone())
            .filter(|path| crate::todo_format::is_todo_path(path))
        {
            self.open_todo_path(path, cx);
            return;
        }
        // A drawing note opens as a drawing, not as markdown, unless
        // the pane's Markdown button asked for the markdown face.
        if !std::mem::take(&mut self.drawing_markdown_bypass)
            && let Some(path) = self
                .notes
                .get(note)
                .and_then(|note| note.path.clone())
                .filter(|path| crate::excalidraw::is_drawing_path(path))
        {
            self.open_drawing_path(path, cx);
            return;
        }
        if !self.leave_panes(cx) {
            return;
        }
        self.base_pane = None;
        self.web_pane = None;
        self.history_tab_active = false;
        self.attachment_preview = None;
        self.drain_created_attachments(cx);
        // Navigating to a note leaves the graph pane behind it.
        self.graph = None;
        self.mindmap = None;
        self.slides = None;
        self.ensure_open(note, cx);
        self.pending_focus = self.note_id(note);
        if let Some(id) = self.pending_focus {
            // Opening a note never replaces the tab in front
            // (pinned or not): it joins the strip, so a pinned
            // tab's note is never swapped out from under it.
            self.tabs.open(id);
        }
        if self.tab_state.stacked {
            self.ensure_stacked_open(cx);
            self.stacked_reveal.set(true);
        }
        self.ensure_split_editor(cx);
        self.kanban_sync(cx);
        if self.auto_reveal_active_file {
            self.reveal_note_in_tree(note);
        }
        self.visit(note);
        self.persist_state(cx);
        cx.notify();
    }

    pub(super) fn activate(&mut self, note: usize, cx: &mut Context<Self>) {
        if let Some(path) = self
            .notes
            .get(note)
            .and_then(|note| note.path.clone())
            .filter(|path| crate::todo_format::is_todo_path(path))
        {
            self.open_todo_path(path, cx);
            return;
        }
        if let Some(path) = self
            .notes
            .get(note)
            .and_then(|note| note.path.clone())
            .filter(|path| crate::excalidraw::is_drawing_path(path))
        {
            self.open_drawing_path(path, cx);
            return;
        }
        if !self.leave_panes(cx) {
            return;
        }
        self.base_pane = None;
        self.web_pane = None;
        self.history_tab_active = false;
        self.attachment_preview = None;
        self.graph = None;
        self.mindmap = None;
        self.slides = None;
        self.ensure_open(note, cx);
        self.pending_focus = self.note_id(note);
        if let Some(id) = self.pending_focus {
            // Opening a note never replaces the tab in front
            // (pinned or not): it joins the strip, so a pinned
            // tab's note is never swapped out from under it.
            self.tabs.open(id);
        }
        if self.tab_state.stacked {
            self.ensure_stacked_open(cx);
            self.stacked_reveal.set(true);
        }
        self.ensure_split_editor(cx);
        self.kanban_sync(cx);
        if self.auto_reveal_active_file {
            self.reveal_note_in_tree(note);
        }
        self.persist_state(cx);
        cx.notify();
    }

    /// Close a tab, guarding unsaved changes. Behaviour:
    /// - Clean note: closes immediately.
    /// - Dirty note, autosave on: the note is saved first, then closed.
    ///   If the save fails (including a note with no file yet), the tab
    ///   stays open, the reason is shown in the status bar, and closing
    ///   the same tab again discards the unsaved changes.
    /// - Dirty note, autosave off: the first close is blocked with a
    ///   status-bar message (save manually, or close again to discard).
    ///   Autosave being off must not turn tab close into silent data loss,
    ///   and there is no modal dialog to ask Save/Discard/Cancel with.
    /// Any edit to the note disarms the discard confirmation.
    pub(super) fn close(&mut self, note: usize, cx: &mut Context<Self>) {
        let id = self.note_id(note);
        // A tab that only lives in the unfocused pane is closed by
        // focusing that pane first, so the guard below sees it.
        if !id.is_some_and(|id| self.tabs.contains(&id)) && self.note_in_other_pane(note) {
            self.focus_other_pane(cx);
        }
        // Pinned tabs refuse close outright (Obsidian): unpin
        // first. This is the guard close-all/close-others rely
        // on too — they skip pinned, and even a direct close
        // command on a pinned tab lands here.
        if id.is_some_and(|id| self.tabs.contains(&id) && self.tab_state.is_pinned(id)) {
            self.show_notice(
                format!(
                    "“{}” is pinned — unpin the tab to close it",
                    self.note_title(note)
                ),
                cx,
            );
            return;
        }
        if self.dirty.contains(&note) && self.close_guard_armed != id {
            if self.autosave.enabled() {
                match self.save_note(note, cx) {
                    Ok(()) => self.refresh_git_status(cx),
                    Err(error) => {
                        self.close_guard_armed = id;
                        self.save_status = Some(format!(
                            "{error}. Close the tab again to discard the unsaved changes."
                        ));
                        self.show(note, cx);
                        return;
                    }
                }
            } else {
                self.close_guard_armed = id;
                self.save_status = Some(format!(
                    "'{}' has unsaved changes (autosave is off). Save first, or close the tab again to discard them.",
                    self.note_title(note)
                ));
                self.show(note, cx);
                return;
            }
        }
        self.commit(note, cx);
        // Remember for Ctrl+Shift+T (reopen closed tab), by path so
        // later index shifts cannot point it at the wrong note.
        if let Some(entry) = self.notes.get(note) {
            let closed = (entry.path.clone(), entry.title.clone());
            if self.closed_tabs.last() != Some(&closed) {
                self.closed_tabs.push(closed);
                if self.closed_tabs.len() > 20 {
                    self.closed_tabs.remove(0);
                }
            }
        }
        if let Some(id) = id {
            self.tabs.close(&id);
            self.tab_state.forget(id);
        }
        // Still tabbed in the other pane: its buffer stays open.
        if !self.note_in_other_pane(note) {
            self.drop_open(note, cx);
            self.dirty.remove(&note);
            // Saved, or discarded via the guard: either way the disk
            // copy wins on reopen, so the body need not stay resident.
            self.evict_closed_source(note);
            self.autosave.cancel(note);
        }
        // Closing a pane last tab closes the pane.
        if self.tabs.is_empty()
            && let Some(split) = self.split.take()
        {
            self.tabs = split.other;
            self.tab_state = split.other_state;
            self.split_editor = None;
        }
        if self.close_guard_armed == id && id.is_some() {
            self.close_guard_armed = None;
            self.save_status = None;
        }
        if let Some(next) = self.tabs.active().copied() {
            self.pending_focus = Some(next);
        }
        // The closed note is no longer dirty (saved, or discarded via
        // the guard): its crash-recovery entry must go with it.
        self.schedule_recovery_sync(cx);
        self.ensure_split_editor(cx);
        self.persist_state(cx);
        cx.notify();
    }

    // ---- autosave / saving ------------------------------------------------

    /// An edit landed in `note` (its live source is already updated):
    /// mark it dirty and (re)arm the debounced autosave timer.
    pub(super) fn on_note_edited(&mut self, note: usize, cx: &mut Context<Self>) {
        // A paste/drop edit is how a stored attachment announces itself.
        self.drain_created_attachments(cx);
        self.dirty.insert(note);
        // Mirror the unsaved text into sibling windows live
        // (shared vault model, Wave 13).
        self.publish_shared_buffer(note, cx);
        // Editing after a blocked close means the discard confirmation no
        // longer refers to the content the user was warned about.
        if self.close_guard_armed.is_some() && self.close_guard_armed == self.note_id(note) {
            self.close_guard_armed = None;
        }
        self.window_close_guard_armed = false;
        self.discard_on_quit = false;
        let now = Instant::now();
        if let Some(wakeup) = self.autosave.schedule(note, now) {
            // Wake at the earliest pending deadline, not this note's: an
            // edit to note B must not push out a save already due for A.
            let wait = self.autosave.time_until_next(now).unwrap_or(wakeup.wait);
            self.arm_autosave_timer(Wakeup { wait, ..wakeup }, cx);
        }
        // Persist the dirty buffer for crash recovery, throttled: with
        // autosave on this is belt-and-braces for the 1.5s before the
        // save lands; with autosave off (or an untitled note) it is the
        // only thing standing between a crash and lost work.
        self.schedule_recovery_sync(cx);
        cx.notify();
    }

    pub(super) fn arm_autosave_timer(&mut self, wakeup: Wakeup, cx: &mut Context<Self>) {
        // Replacing the task drops and cancels the previous timer. The
        // generation check covers a timer that was already running.
        self.autosave_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wakeup.wait).await;
            this.update(cx, |this, cx| this.autosave_due(wakeup.generation, cx))
                .ok();
        }));
    }

    /// The autosave timer fired: write every note whose debounce deadline
    /// has passed and that is still dirty. Failures keep the note dirty,
    /// surface in the status bar, and are not retried on a timer (the next
    /// edit, manual save or close retries) so a read-only file is not
    /// hammered forever.
    pub(super) fn autosave_due(&mut self, generation: u64, cx: &mut Context<Self>) {
        if !self.autosave.is_current(generation) {
            return;
        }
        let due = self.autosave.due(Instant::now());
        let mut saved_any = false;
        let mut failures: Vec<String> = Vec::new();
        for note in due {
            if !self.dirty.contains(&note) {
                continue;
            }
            match self.save_note(note, cx) {
                Ok(()) => saved_any = true,
                Err(error) => {
                    // Back off edit-driven retries (read-only vault,
                    // full disk): the error stays in the status bar,
                    // and typing no longer re-attempts a doomed write
                    // after every pause. Manual save still retries
                    // immediately.
                    self.autosave.record_failure(note, Instant::now());
                    failures.push(error);
                }
            }
        }
        if saved_any {
            self.refresh_git_status(cx);
            self.maybe_git_auto_commit_on_save(cx);
            if failures.is_empty() {
                self.save_status = None;
            }
        }
        if !failures.is_empty() {
            self.save_status = Some(failures.join("; "));
        }
        // Notes with later deadlines are still pending: re-arm for them
        // (this also covers a timer that fired a hair early).
        if let Some(wait) = self.autosave.time_until_next(Instant::now()) {
            let generation = self.autosave.generation();
            self.arm_autosave_timer(Wakeup { generation, wait }, cx);
        }
        self.schedule_recovery_sync(cx);
        cx.notify();
    }

    /// Write one note to its file. On success the note is no longer dirty
    /// and any pending autosave for it is cancelled. On failure the note
    /// stays dirty and the error is returned for the status bar. A note
    /// with no file yet is an error, not a silent success: the old manual
    /// save cleared the dirty flag for untitled notes without writing
    /// anything, which is exactly the data loss this guard exists to stop.
    ///
    /// atomic write-temp-then-rename is a separate roadmap item.
    pub(super) fn save_note(&mut self, note: usize, cx: &mut App) -> Result<(), String> {
        if self.notes.get(note).is_none() {
            self.dirty.remove(&note);
            self.autosave.cancel(note);
            return Ok(());
        }
        self.commit(note, cx);
        let title = self.note_title(note);
        let Some(path) = self.note_path(note) else {
            return Err(format!("'{title}' has no file yet and cannot be saved"));
        };
        // Refuse to silently overwrite an external edit made since load.
        let baseline = self.disk_hashes.get(&path).copied();
        let current = crate::watcher::disk_hash(&path);
        if crate::watcher::save_decision(baseline, current, false)
            == crate::watcher::SaveDecision::RefuseChangedOnDisk
        {
            self.conflicts.insert(note);
            return Err(format!(
                "'{title}' changed on disk \u{2014} save refused so neither version is lost"
            ));
        }
        self.ensure_loaded(note);
        // Format-on-save (opt-in, Settings → Linter): lint the
        // buffer before writing, so disk and editor agree. Runs
        // after the conflict check — a refused save must not
        // rewrite the buffer either — and never renames the file:
        // renaming is for the explicit lint commands only.
        if self.linter.format_on_save {
            self.lint_note_in_memory(note, cx, true);
        }
        let full_source = self.notes[note].full_source();
        let hash = crate::watcher::content_hash(full_source.as_bytes());
        self.own_writes.record_write(&path, hash);
        // Snapshot-before-overwrite + atomic write, in that order
        // (data-safety guarantee, `crate::data_safety`).
        let saved = crate::data_safety::save_preserving_previous(
            self.vault_path.as_deref(),
            &path,
            &full_source,
        );
        let saved = saved.map_err(|error| {
            if error.kind() == std::io::ErrorKind::PermissionDenied {
                format!(
                    "Could not save '{title}': {error} \u{2014} the vault may be \
                     read-only; your edit is kept in the buffer and crash recovery"
                )
            } else if error.kind() == std::io::ErrorKind::StorageFull {
                format!(
                    "Could not save '{title}': {error} \u{2014} the disk is full; \
                     the previous version on disk is untouched and your edit is \
                     kept in the buffer and crash recovery"
                )
            } else {
                format!("Could not save '{title}': {error}")
            }
        })?;
        if let Some(error) = saved.snapshot_error {
            self.push_notice(format!(
                "Saved, but the previous version could not be snapshotted: {error}"
            ));
        }
        self.disk_hashes.insert(path.clone(), hash);
        self.clear_shared_buffer(&path);
        self.broadcast_shared_change(
            crate::watcher::VaultChange {
                path,
                kind: crate::watcher::ChangeKind::Modified,
            },
            cx,
        );
        self.conflicts.remove(&note);
        self.missing.remove(&note);
        self.dirty.remove(&note);
        self.autosave.cancel(note);
        self.index_note_content(note);
        // Saved means no longer crash-recovery material. Throttled here
        // (no Context to arm the trailing timer with); callers with one
        // schedule the trailing sync, and quit/close sync immediately.
        self.sync_recovery_throttled(cx);
        if self.close_guard_armed.is_some() && self.close_guard_armed == self.note_id(note) {
            self.close_guard_armed = None;
        }
        Ok(())
    }

    /// Flush every dirty note now, regardless of the autosave setting.
    /// Used where there is no later chance to save: quit, window close
    /// (autosave on) and vault switch. Returns one message per note that
    /// could not be saved; those notes stay dirty.
    pub(super) fn save_all_dirty(&mut self, cx: &mut App) -> Vec<String> {
        // The canvas flushes with the notes: quit, window close and
        // vault switch are all "no later chance to save".
        let canvas_failure = if self.canvas_dirty() {
            self.save_canvas(cx).err()
        } else {
            None
        };
        let drawing_failure = if self.drawing_dirty() {
            self.save_drawing(cx).err()
        } else {
            None
        };
        self.autosave.cancel_all();
        self.autosave_task = None;
        let mut dirty: Vec<usize> = self.dirty.iter().copied().collect();
        dirty.sort_unstable();
        let mut saved_any = false;
        let mut failures: Vec<String> = Vec::new();
        for note in dirty {
            match self.save_note(note, cx) {
                Ok(()) => saved_any = true,
                Err(error) => failures.push(error),
            }
        }
        if let Some(failure) = canvas_failure {
            failures.push(failure);
        }
        if let Some(failure) = drawing_failure {
            failures.push(failure);
        }
        if saved_any {
            self.invalidate_git_status();
        }
        if failures.is_empty() {
            if saved_any {
                self.save_status = None;
            }
        } else {
            self.save_status = Some(failures.join("; "));
        }
        // Immediate, unthrottled: this is the quit / window-close /
        // vault-switch flush, so the recovery file must end up holding
        // exactly what is still dirty (normally nothing = clean exit).
        self.sync_recovery_now(cx);
        failures
    }

    // ---- file recovery: snapshots + crash recovery ------------------------
    //
    // Snapshots (previous versions, in `<vault>/.mindvault/snapshots/`)
    // and crash recovery (dirty buffers, in the config dir) live in
    // `crate::recovery`; this is only the wiring. See that module for
    // the storage layout and retention bounds.

    /// Snapshot the version a save is about to overwrite. Callers run
    /// this *before* the write lands (data-safety guarantee: no crash
    /// window where the previous version exists only in memory).
    /// Best effort: a snapshot failure is reported in the status bar
    /// rather than blocking the save. Throttle/dedupe skips are the
    /// policy working, not failures, and stay silent.
    pub(super) fn snapshot_previous_version(&mut self, path: &Path, previous: &str) {
        match self.take_snapshot_for(path, previous, crate::recovery::SnapshotKind::Save, false) {
            Ok(_) => {}
            Err(error) => {
                self.push_notice(format!(
                    "Saved, but the previous version could not be snapshotted: {error}"
                ));
            }
        }
    }

    pub(super) fn take_snapshot_for(
        &self,
        path: &Path,
        content: &str,
        kind: crate::recovery::SnapshotKind,
        force: bool,
    ) -> std::io::Result<crate::recovery::SnapshotOutcome> {
        let vault = self.vault_path.as_deref().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "no vault is open")
        })?;
        let relative = crate::recovery::relative_note_path(vault, path).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "note is outside the open vault",
            )
        })?;
        crate::recovery::take_snapshot(
            vault,
            &relative,
            content,
            kind,
            crate::recovery::now_ms(),
            force,
        )
    }

    /// A renamed/moved note's snapshots follow it inside the vault.
    pub(super) fn move_note_snapshots(&self, from: &Path, to: &Path) {
        let Some(vault) = self.vault_path.as_deref() else {
            return;
        };
        if let (Some(from_rel), Some(to_rel)) = (
            crate::recovery::relative_note_path(vault, from),
            crate::recovery::relative_note_path(vault, to),
        ) {
            crate::recovery::move_snapshots(vault, &from_rel, &to_rel);
        }
    }

    /// The current dirty buffers as crash-recovery entries. Empty when
    /// the user confirmed discarding on quit: a deliberate discard must
    /// not be resurrected by the next launch.
    pub(super) fn recovery_entries(&mut self, cx: &App) -> Vec<crate::recovery::RecoveryEntry> {
        if self.discard_on_quit {
            return Vec::new();
        }
        let mut dirty: Vec<usize> = self.dirty.iter().copied().collect();
        dirty.sort_unstable();
        let saved_at_ms = crate::recovery::now_ms();
        let mut entries = Vec::new();
        for note in dirty {
            if self.notes.get(note).is_none() {
                continue;
            }
            self.commit(note, cx);
            let entry_note = &self.notes[note];
            let (rel_path, abs_path) = match (&self.vault_path, &entry_note.path) {
                (Some(vault), Some(path)) => {
                    match crate::recovery::relative_note_path(vault, path) {
                        Some(relative) => (Some(relative.to_string_lossy().into_owned()), None),
                        None => (None, Some(path.to_string_lossy().into_owned())),
                    }
                }
                (None, Some(path)) => (None, Some(path.to_string_lossy().into_owned())),
                (_, None) => (None, None),
            };
            entries.push(crate::recovery::RecoveryEntry {
                // Filled in by `sync_recovery` from the vault argument.
                vault_path: None,
                rel_path,
                abs_path,
                title: entry_note.title.clone(),
                content: entry_note.full_source(),
                base_hash: entry_note
                    .path
                    .as_ref()
                    .and_then(|path| self.disk_hashes.get(path).copied()),
                saved_at_ms,
            });
        }
        entries
    }

    /// Write the crash-recovery file now, whatever the throttle says.
    /// Used where there may be no later chance: quit, window close,
    /// vault switch, and right after applying recovered buffers.
    pub(super) fn sync_recovery_now(&mut self, cx: &App) {
        self.recovery_last_sync = Some(Instant::now());
        let Some(file) = crate::recovery::recovery_file_path() else {
            return;
        };
        let entries = self.recovery_entries(cx);
        let vault = self.vault_path.clone();
        if let Err(error) = crate::recovery::sync_recovery(&file, vault.as_deref(), entries) {
            self.push_notice(format!("Could not write crash-recovery data: {error}"));
        }
    }

    /// Sync if the throttle window has passed. Returns whether it did,
    /// so callers with a `Context` can arm the trailing timer.
    pub(super) fn sync_recovery_throttled(&mut self, cx: &App) -> bool {
        let due = self
            .recovery_last_sync
            .is_none_or(|last| last.elapsed() >= RECOVERY_SYNC_INTERVAL);
        if due {
            self.sync_recovery_now(cx);
        }
        due
    }

    /// Sync now if due, otherwise arm one trailing timer for the end of
    /// the throttle window. The timer reads the dirty state when it
    /// fires, so continued typing is captured without a write per
    /// keystroke, and at most ~1s of typing is ever unprotected.
    pub(super) fn schedule_recovery_sync(&mut self, cx: &mut Context<Self>) {
        if self.sync_recovery_throttled(cx) || self.recovery_task.is_some() {
            return;
        }
        let wait = self
            .recovery_last_sync
            .map(|last| RECOVERY_SYNC_INTERVAL.saturating_sub(last.elapsed()))
            .unwrap_or(RECOVERY_SYNC_INTERVAL);
        self.recovery_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| {
                this.recovery_task = None;
                this.sync_recovery_now(cx);
            })
            .ok();
        }));
    }

    /// Put back dirty buffers a previous session left in the
    /// crash-recovery file for the current vault (or, with no vault,
    /// untitled buffers). Restored notes are opened and marked unsaved;
    /// nothing is written to their files until the user saves, so a
    /// second crash simply recovers them again. Entries whose content
    /// already reached disk are dropped, and a file that also changed
    /// externally since the buffer diverged becomes a conflict (the
    /// usual banner), never a silent overwrite.
    pub(super) fn apply_recovery(&mut self, cx: &mut Context<Self>) {
        let Some(file) = crate::recovery::recovery_file_path() else {
            return;
        };
        let stored = crate::recovery::load_recovery(&file);
        let entries = crate::recovery::entries_for_vault(&stored, self.vault_path.as_deref());
        if entries.is_empty() {
            return;
        }
        let mut recovered: Vec<usize> = Vec::new();
        let mut conflicted = 0usize;
        for entry in entries {
            let target = match (&entry.rel_path, &entry.abs_path, &self.vault_path) {
                (Some(relative), _, Some(vault)) => Some(vault.join(relative)),
                (_, Some(absolute), _) => Some(PathBuf::from(absolute)),
                _ => None,
            };
            let note = if let Some(path) = target {
                // The save landed before the crash; only the recovery
                // sync did not. Nothing to recover.
                if crate::watcher::disk_hash(&path)
                    == Some(crate::watcher::content_hash(entry.content.as_bytes()))
                {
                    continue;
                }
                let note = match self.note_index_for_path(&path) {
                    Some(note) => note,
                    None => {
                        // Deleted or moved since: keep the buffer as a
                        // missing note (recreate from the banner) rather
                        // than dropping the only copy of the text.
                        let folder = self.ensure_folder_for_path(&path);
                        self.notes.push(Note {
                            id: NoteId::next(),
                            title: entry.title.clone(),
                            source: String::new(),
                            frontmatter: None,
                            folder,
                            path: Some(path.clone()),
                        });
                        let note = self.notes.len() - 1;
                        if !path.exists() {
                            self.missing.insert(note);
                        }
                        note
                    }
                };
                if let Some(base) = entry.base_hash {
                    if crate::watcher::disk_hash(&path).is_some_and(|current| current != base) {
                        self.conflicts.insert(note);
                        conflicted += 1;
                    }
                    // Baseline the save check against the version the
                    // buffer diverged from, so saving over an external
                    // edit is refused like any other conflict.
                    self.disk_hashes.insert(path, base);
                }
                note
            } else {
                let title = if self.notes.iter().any(|note| note.title == entry.title) {
                    format!("{} (recovered)", entry.title)
                } else {
                    entry.title.clone()
                };
                self.notes.push(Note {
                    id: NoteId::next(),
                    title,
                    source: String::new(),
                    frontmatter: None,
                    folder: None,
                    path: None,
                });
                self.notes.len() - 1
            };
            if self.dirty.contains(&note) {
                // Already applied, or the live session has newer unsaved
                // work in this note: never overwrite it with leftovers.
                continue;
            }
            let (frontmatter, body) = frontmatter::split(&entry.content);
            self.notes[note].frontmatter = frontmatter;
            self.notes[note].source = body;
            self.dirty.insert(note);
            // Replace any open document so the editor shows the
            // recovered text, not what was loaded from disk.
            self.drop_open(note, cx);
            self.ensure_open(note, cx);
            if let Some(id) = self.note_id(note) {
                self.tabs.open(id);
            }
            recovered.push(note);
        }
        if let Some(first) = recovered.first().copied() {
            self.pending_focus = self.note_id(first);
            if let Some(id) = self.pending_focus {
                self.tabs.open(id);
            }
            let mut message = format!(
                "Recovered unsaved changes for {} note(s) from the previous session. \
                 They are marked unsaved \u{2014} save to keep them.",
                recovered.len()
            );
            if conflicted > 0 {
                message.push_str(&format!(
                    " {conflicted} also changed on disk; resolve from the banner on the note."
                ));
            }
            self.push_notice(message);
        }
        // Rewrite the recovery file to match the current dirty state:
        // already-saved entries drop out, recovered buffers stay until
        // they are saved or discarded.
        self.sync_recovery_now(cx);
    }

    pub(super) fn open_snapshot_browser(&mut self, note: usize, cx: &mut Context<Self>) {
        let (Some(vault), Some(path)) = (self.vault_path.clone(), self.note_path(note)) else {
            self.show_notice(
                "File recovery needs a note saved to a file in the open vault.",
                cx,
            );
            return;
        };
        let Some(relative) = crate::recovery::relative_note_path(&vault, &path) else {
            self.show_notice(
                "File recovery snapshots live inside the vault; this note is outside it.",
                cx,
            );
            return;
        };
        self.snapshot_browser = Some(SnapshotBrowser {
            note,
            title: self.note_title(note),
            path,
            entries: crate::recovery::list_snapshots(&vault, &relative),
            message: None,
        });
        cx.notify();
    }

    pub(super) fn close_snapshot_browser(&mut self, cx: &mut Context<Self>) {
        if self.snapshot_browser.take().is_some() {
            cx.notify();
        }
    }

    pub(super) fn refresh_snapshot_browser(&mut self) {
        let (Some(vault), Some(browser)) =
            (self.vault_path.clone(), self.snapshot_browser.as_ref())
        else {
            return;
        };
        let Some(relative) = crate::recovery::relative_note_path(&vault, &browser.path) else {
            return;
        };
        let entries = crate::recovery::list_snapshots(&vault, &relative);
        if let Some(browser) = self.snapshot_browser.as_mut() {
            browser.entries = entries;
        }
    }

    /// "Snapshot now" in the dialog: snapshot the live buffer (dirty or
    /// not), bypassing the throttle. Feedback lands in the dialog.
    pub(super) fn snapshot_current_now(&mut self, cx: &mut Context<Self>) {
        let Some(browser) = self.snapshot_browser.as_ref() else {
            return;
        };
        let (note, path) = (browser.note, browser.path.clone());
        if self.note_path(note).as_ref() != Some(&path) {
            if let Some(browser) = self.snapshot_browser.as_mut() {
                browser.message = Some("This note changed while the dialog was open.".into());
            }
            cx.notify();
            return;
        }
        self.commit(note, cx);
        self.ensure_loaded(note);
        let content = self.notes[note].full_source();
        let message = match self.take_snapshot_for(
            &path,
            &content,
            crate::recovery::SnapshotKind::Manual,
            true,
        ) {
            Ok(crate::recovery::SnapshotOutcome::Written(_)) => "Snapshot taken.".into(),
            Ok(crate::recovery::SnapshotOutcome::SkippedUnchanged) => {
                "Already snapshotted: unchanged since the newest snapshot.".into()
            }
            Ok(crate::recovery::SnapshotOutcome::SkippedTooLarge) => format!(
                "Notes larger than {} MiB are not snapshotted.",
                crate::recovery::MAX_SNAPSHOT_BYTES / (1024 * 1024)
            ),
            Ok(crate::recovery::SnapshotOutcome::SkippedThrottled) => {
                "A snapshot was taken too recently.".into()
            }
            Err(error) => format!("Could not take snapshot: {error}"),
        };
        self.refresh_snapshot_browser();
        if let Some(browser) = self.snapshot_browser.as_mut() {
            browser.message = Some(message);
        }
        cx.notify();
    }

    /// Restore one snapshot into the note's buffer. The current version
    /// is snapshotted first (so restore is undoable), and the restored
    /// text goes through the normal edit path: marked dirty, autosaved,
    /// and crash-recovery protected, rather than written straight to
    /// disk behind the editor's back.
    pub(super) fn restore_snapshot(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(browser) = self.snapshot_browser.as_ref() else {
            return;
        };
        let (note, path) = (browser.note, browser.path.clone());
        let Some(entry) = browser.entries.get(index).cloned() else {
            return;
        };
        if self.note_path(note).as_ref() != Some(&path) {
            if let Some(browser) = self.snapshot_browser.as_mut() {
                browser.message = Some(
                    "This note changed while the dialog was open; nothing was restored.".into(),
                );
            }
            cx.notify();
            return;
        }
        let content = match crate::recovery::read_snapshot(&entry) {
            Ok(content) => content,
            Err(error) => {
                if let Some(browser) = self.snapshot_browser.as_mut() {
                    browser.message = Some(format!("Could not read snapshot: {error}"));
                }
                cx.notify();
                return;
            }
        };
        self.commit(note, cx);
        self.ensure_loaded(note);
        let current = self.notes[note].full_source();
        if current == content {
            self.snapshot_browser = None;
            self.show_notice(
                "That snapshot is identical to the current note; nothing changed.",
                cx,
            );
            return;
        }
        if let Err(error) = self.take_snapshot_for(
            &path,
            &current,
            crate::recovery::SnapshotKind::PreRestore,
            true,
        ) {
            if let Some(browser) = self.snapshot_browser.as_mut() {
                browser.message = Some(format!(
                    "Could not snapshot the current version first, so nothing was restored: {error}"
                ));
            }
            cx.notify();
            return;
        }
        let (frontmatter, body) = frontmatter::split(&content);
        self.notes[note].frontmatter = frontmatter;
        self.notes[note].source = body;
        self.drop_open(note, cx);
        self.ensure_open(note, cx);
        self.pending_focus = self.note_id(note);
        if let Some(id) = self.pending_focus {
            self.tabs.open(id);
        }
        self.snapshot_browser = None;
        self.on_note_edited(note, cx);
        self.show_notice(
            format!(
                "Restored snapshot from {}. The version it replaced was snapshotted first.",
                snapshot_date_label(entry.taken_at_ms)
            ),
            cx,
        );
    }

    /// The file-recovery dialog: snapshot list for one note, newest
    /// first, each with a Restore button. Styled after the
    /// delete-confirmation modal; backdrop click and Escape close it.
    pub(super) fn render_snapshot_browser(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(browser) = self.snapshot_browser.as_ref() else {
            return gpui::div().into_any_element();
        };
        let hover = theme.element_hover;
        let mut list = stack::column()
            .gap(px(theme::layout::space_2()))
            .p(px(theme::layout::space_8()));
        if browser.entries.is_empty() {
            list = list.child(
                gpui::div()
                    .px(px(theme::layout::space_10()))
                    .py(px(theme::layout::space_8()))
                    .text_size(crate::ui_tokens::TEXT_BODY)
                    .text_color(theme.text_muted)
                    .child(
                        "No snapshots yet. The previous version is snapshotted when \
                         this note is saved (at most once a minute, newest 50 kept) \
                         \u{2014} or take one now.",
                    ),
            );
        }
        for (index, entry) in browser.entries.iter().enumerate() {
            let label = format!(
                "{} \u{b7} {} \u{b7} {} KB",
                snapshot_date_label(entry.taken_at_ms),
                entry.kind.label(),
                entry.size_bytes.div_ceil(1024)
            );
            list = list.child(
                stack::row()
                    .items_center()
                    .gap(px(theme::layout::space_8()))
                    .px(px(theme::layout::space_10()))
                    .py(px(theme::layout::space_7()))
                    .rounded(px(theme::corner::radius(8.0)))
                    .hover(move |style| style.bg(hover))
                    .child(
                        gpui::div()
                            .flex_1()
                            .text_size(crate::ui_tokens::TEXT_BODY)
                            .text_color(theme.text)
                            .child(label),
                    )
                    .child(
                        gpui::div()
                            .id(("snapshot-restore", index))
                            .px(px(theme::layout::space_12()))
                            .py(px(theme::layout::space_5()))
                            .rounded(px(theme::corner::radius(8.0)))
                            .border_1()
                            .border_color(theme.border)
                            .hover(move |style| style.bg(hover))
                            .cursor_pointer()
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .text_color(theme.text)
                            .child("Restore")
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.restore_snapshot(index, cx)),
                            ),
                    ),
            );
        }
        let mut card = gpui::div()
            .id("snapshot-browser-card")
            .w(px(theme::layout::WIDTH_560))
            // Compact windows: never wider/taller than the window.
            .max_w_full()
            .max_h_full()
            .h(px(theme::layout::HEIGHT_600))
            .rounded(px(theme::corner::radius(12.0)))
            .border_1()
            .border_color(theme.border)
            .bg(theme.modal_bg())
            .shadow(theme::hig::Elevation::Dialog.shadows())
            .p(px(theme::layout::space_20()))
            .flex()
            .flex_col()
            .gap(px(theme::layout::space_12()))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_HEADLINE)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child(format!("File recovery \u{2014} {}", browser.title)),
            )
            .child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_BODY)
                    .text_color(theme.text_muted)
                    .child(
                        "Previous versions kept in .mindvault/snapshots inside the \
                         vault. Restoring replaces the note's current text (which is \
                         snapshotted first) and marks it unsaved.",
                    ),
            );
        if let Some(message) = &browser.message {
            card = card.child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_BODY)
                    .text_color(theme.warning)
                    .child(message.clone()),
            );
        }
        let card = card
            .child(
                scroll::pane("snapshot-list", Axes::Vertical)
                    .flex_1()
                    .min_h_0()
                    .child(list),
            )
            .child(
                stack::row()
                    .justify_end()
                    .gap(px(theme::layout::space_8()))
                    .child(
                        gpui::div()
                            .id("snapshot-now")
                            .px(px(theme::layout::space_14()))
                            .py(px(theme::layout::space_7()))
                            .rounded(px(theme::corner::radius(8.0)))
                            .border_1()
                            .border_color(theme.border)
                            .hover(move |style| style.bg(hover))
                            .cursor_pointer()
                            .text_size(crate::ui_tokens::TEXT_BODY)
                            .text_color(theme.text)
                            .child("Snapshot now")
                            .on_click(cx.listener(|this, _, _, cx| this.snapshot_current_now(cx))),
                    )
                    .child(
                        gpui::div()
                            .id("snapshot-close")
                            .px(px(theme::layout::space_14()))
                            .py(px(theme::layout::space_7()))
                            .rounded(px(theme::corner::radius(8.0)))
                            .border_1()
                            .border_color(theme.border)
                            .hover(move |style| style.bg(hover))
                            .cursor_pointer()
                            .text_size(crate::ui_tokens::TEXT_BODY)
                            .text_color(theme.text)
                            .child("Close")
                            .on_click(
                                cx.listener(|this, _, _, cx| this.close_snapshot_browser(cx)),
                            ),
                    ),
            );
        gpui::div()
            .id("snapshot-browser-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.scrim())
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_snapshot_browser(cx)),
            )
            .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(card)
            .into_any_element()
    }

    /// May the window close? Same guard as tab close, for all dirty notes:
    /// with autosave on they are saved first and only a failure (or a
    /// file-less note) blocks the close; with autosave off the first close
    /// is blocked so the user can save manually. Either way, closing again
    /// discards. Returning `false` keeps the window open.
    pub(super) fn guard_window_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.dirty.is_empty() && !self.canvas_dirty() && !self.drawing_dirty() {
            // Clean close: clear any recovery entries left by edits that
            // have since been saved, so the next launch does not offer
            // to "recover" work that was never lost.
            self.sync_recovery_now(cx);
            self.unregister_from_registry(cx);
            return true;
        }
        if self.window_close_guard_armed {
            // Confirmed discard: stop the quit flush resurrecting these,
            // in the recovery file as well as on disk. Sibling
            // mirrors of the discarded buffers reload from disk
            // via the unregister broadcast.
            self.discard_on_quit = true;
            self.sync_recovery_now(cx);
            self.unregister_from_registry(cx);
            return true;
        }
        if self.autosave.enabled() {
            let failures = self.save_all_dirty(cx);
            if failures.is_empty() {
                self.unregister_from_registry(cx);
                return true;
            }
            self.window_close_guard_armed = true;
            self.save_status = Some(format!(
                "{}. Close the window again to discard the unsaved changes.",
                failures.join("; ")
            ));
        } else {
            self.window_close_guard_armed = true;
            self.save_status = Some(format!(
                "{} note(s){} have unsaved changes (autosave is off). Save first, or close the window again to discard them.",
                self.dirty.len(),
                if self.canvas_dirty() || self.drawing_dirty() {
                    " and the open board/drawing"
                } else {
                    ""
                }
            ));
        }
        cx.notify();
        false
    }

    /// The app-painted caption close button. `Window::remove_window` does
    /// not consult `on_window_should_close`, so it goes through the guard
    /// explicitly; the OS close path uses the registered hook instead.
    pub(super) fn request_window_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.guard_window_close(cx) {
            window.remove_window();
        }
    }

    // ---- linter (see `linter.rs`) --------------------------------------

    pub(crate) fn linter_config(&self) -> &crate::linter::LinterConfig {
        &self.linter
    }

    /// One Settings → Linter change: apply, sanitize, write through
    /// to the vault state immediately, repaint.
    pub(crate) fn update_linter(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut crate::linter::LinterConfig),
    ) {
        change(&mut self.linter);
        self.linter.sanitize();
        self.persist_state(cx);
        cx.notify();
    }

    /// Lint one note's in-memory text with the vault's rules.
    ///
    /// The body is applied through the editor document when the note
    /// is open (one undo step, caret carried through), otherwise to
    /// the stored source; frontmatter is replaced on the note.
    /// `suppress_dirty` is for callers about to save the note
    /// themselves (format-on-save, vault lint): the resulting
    /// document edit then syncs the buffer without re-marking the
    /// note dirty. Kanban boards are never linted — their layout is
    /// machine-managed.
    pub(super) fn lint_note_in_memory(
        &mut self,
        note: usize,
        cx: &mut App,
        suppress_dirty: bool,
    ) -> LintNoteResult {
        let mut result = LintNoteResult::default();
        if self.notes.get(note).is_none() {
            return result;
        }
        self.commit(note, cx);
        self.ensure_loaded(note);
        if crate::kanban::is_kanban_frontmatter(self.notes[note].frontmatter.as_deref()) {
            result.skipped_kanban = true;
            return result;
        }
        let stem = self.notes[note]
            .path
            .as_deref()
            .and_then(|path| path.file_stem())
            .and_then(|stem| stem.to_str())
            .map(str::to_string)
            .unwrap_or_else(|| self.notes[note].title.clone());
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        let original = self.notes[note].full_source();
        let outcome = crate::linter::lint(
            &original,
            &self.linter,
            &crate::linter::LintContext {
                file_stem: Some(&stem),
                today: &today,
            },
        );
        result.rename_to_stem = outcome.rename_to_stem;
        if outcome.text == original {
            return result;
        }
        let (frontmatter, body) = frontmatter::split(&outcome.text);
        self.notes[note].frontmatter = frontmatter;
        if let Some(open) = self.open.get(&note) {
            let document = open.document.clone();
            let (revision, current) = {
                let document = document.read(cx);
                (document.revision(), document.source())
            };
            if let Some(edit) = editor::SourceEdit::between(&current, &body) {
                if suppress_dirty {
                    self.lint_suppressed.insert(note);
                }
                let applied =
                    document.update(cx, |document, cx| document.apply(revision, &[edit], cx));
                if applied.is_err() {
                    self.lint_suppressed.remove(&note);
                    return result;
                }
            }
            self.notes[note].source = body;
        } else {
            self.notes[note].source = body;
        }
        result.changed = true;
        result
    }

    /// Rename `note` to `stem` (file-name = heading mode), rewriting
    /// links like a manual rename. `false` when the target name is
    /// taken — the note keeps its name rather than overwriting.
    pub(super) fn lint_rename(&mut self, note: usize, stem: &str, cx: &mut Context<Self>) -> bool {
        let Some(old_path) = self.notes.get(note).and_then(|entry| entry.path.clone()) else {
            // Untitled note: the title is its name (a `.todo`
            // heading does not turn it into a board via lint).
            if crate::todo_format::is_todo_name(stem) {
                return false;
            }
            if let Some(entry) = self.notes.get_mut(note) {
                entry.title = stem.to_string();
            }
            return true;
        };
        let Some(parent) = old_path.parent() else {
            return false;
        };
        let new_path = if crate::todo_format::is_todo_name(stem) {
            parent.join(stem)
        } else {
            parent.join(format!("{stem}.md"))
        };
        if new_path == old_path {
            return true;
        }
        if new_path.exists() {
            return false;
        }
        self.rename_note_to_path(note, old_path, new_path, cx);
        true
    }

    /// Lint current file command: apply the enabled rules to the
    /// active note (undoable), renaming it first when the file-name
    /// rule asks. The note is left dirty for autosave/manual save,
    /// like a typed edit.
    pub(crate) fn lint_current_file(&mut self, cx: &mut Context<Self>) {
        let Some(note) = self.active_note() else {
            self.show_notice("Open a note first", cx);
            return;
        };
        let title = self.note_title(note);
        let result = self.lint_note_in_memory(note, cx, false);
        if result.skipped_kanban {
            self.show_notice(
                format!("'{title}' is a kanban board — the linter leaves boards alone"),
                cx,
            );
            return;
        }
        let mut renamed = false;
        let mut rename_blocked = false;
        if let Some(stem) = &result.rename_to_stem {
            renamed = self.lint_rename(note, stem, cx);
            rename_blocked = !renamed;
        }
        let message = if rename_blocked {
            format!("Linted '{title}' — rename skipped, that name is taken")
        } else if renamed {
            format!("Linted and renamed to '{}'", self.note_title(note))
        } else if result.changed {
            format!("Linted '{title}'")
        } else {
            format!("'{title}' is already clean")
        };
        self.show_notice(message, cx);
        cx.notify();
    }

    /// Lint whole vault command: every note in the vault, open or
    /// not. Open/dirty notes are linted in their buffer and saved
    /// (conflict-checked like any save); closed notes are read,
    /// linted and written back atomically with a snapshot of the
    /// previous version. Kanban boards are skipped. One summary
    /// notice reports scanned/changed/renamed/skipped/failed.
    pub(crate) fn lint_vault(&mut self, cx: &mut Context<Self>) {
        if self.vault_path.is_none() {
            self.show_notice("Open a vault first", cx);
            return;
        }
        let notes: Vec<usize> = (0..self.notes.len())
            .filter(|note| self.notes[*note].path.is_some())
            .collect();
        let mut changed = 0usize;
        let mut renamed = 0usize;
        let mut skipped = 0usize;
        let mut failures: Vec<String> = Vec::new();

        for note in &notes {
            let note = *note;
            let Some(path) = self.notes[note].path.clone() else {
                continue;
            };
            if self.open.contains_key(&note) || self.dirty.contains(&note) {
                let was_dirty = self.dirty.contains(&note);
                let result = self.lint_note_in_memory(note, cx, true);
                if result.skipped_kanban {
                    skipped += 1;
                    continue;
                }
                if result.changed {
                    changed += 1;
                }
                if result.changed || was_dirty {
                    if let Err(error) = self.save_note(note, cx) {
                        failures.push(error);
                        continue;
                    }
                }
                if let Some(stem) = &result.rename_to_stem {
                    if self.lint_rename(note, stem, cx) {
                        renamed += 1;
                    } else {
                        failures.push(format!(
                            "'{}' not renamed — that name is taken",
                            self.note_title(note)
                        ));
                    }
                }
                continue;
            }

            // Closed note: disk is the truth.
            let Ok(original) = std::fs::read_to_string(&path) else {
                failures.push(format!("Could not read '{}'", self.note_title(note)));
                continue;
            };
            let (block, _) = frontmatter::split(&original);
            if crate::kanban::is_kanban_frontmatter(block.as_deref()) {
                skipped += 1;
                continue;
            }
            let stem = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or_default()
                .to_string();
            let today = chrono::Local::now().format("%Y-%m-%d").to_string();
            let outcome = crate::linter::lint(
                &original,
                &self.linter,
                &crate::linter::LintContext {
                    file_stem: Some(&stem),
                    today: &today,
                },
            );
            if outcome.text != original {
                let hash = crate::watcher::content_hash(outcome.text.as_bytes());
                self.own_writes.record_write(&path, hash);
                // Snapshot before the overwrite lands (data safety).
                self.snapshot_previous_version(&path, &original);
                match crate::save::atomic_write(&path, &outcome.text) {
                    Ok(()) => {
                        self.disk_hashes.insert(path.clone(), hash);
                        self.index_path_from_disk(&path);
                        changed += 1;
                    }
                    Err(error) => {
                        failures.push(format!(
                            "Could not save '{}': {error}",
                            self.note_title(note)
                        ));
                        continue;
                    }
                }
            }
            if let Some(stem) = &outcome.rename_to_stem {
                if self.lint_rename(note, stem, cx) {
                    renamed += 1;
                } else {
                    failures.push(format!(
                        "'{}' not renamed — that name is taken",
                        self.note_title(note)
                    ));
                }
                // The rename loaded the note to move it; release the
                // body again so vault lint does not pin every note.
                self.evict_closed_source(note);
            }
        }

        self.refresh_git_status(cx);
        let mut message = format!(
            "Linted {} notes: {changed} changed, {renamed} renamed, {skipped} boards skipped",
            notes.len()
        );
        if !failures.is_empty() {
            message.push_str(&format!(
                "; {} failed: {}",
                failures.len(),
                failures.join("; ")
            ));
        }
        self.show_notice(message, cx);
        cx.notify();
    }

    pub(crate) fn toggle_autosave(&mut self, cx: &mut Context<Self>) {
        self.settings.autosave_enabled = !self.settings.autosave_enabled;
        let enabled = self.settings.autosave_enabled;
        self.autosave.set_enabled(enabled);
        if enabled {
            // Flush the existing dirty backlog after the usual quiet
            // period instead of waiting for the next keystroke.
            let now = Instant::now();
            let mut dirty: Vec<usize> = self.dirty.iter().copied().collect();
            dirty.sort_unstable();
            let mut wakeup = None;
            for note in dirty {
                wakeup = self.autosave.schedule(note, now);
            }
            if let Some(wakeup) = wakeup {
                let wait = self.autosave.time_until_next(now).unwrap_or(wakeup.wait);
                self.arm_autosave_timer(Wakeup { wait, ..wakeup }, cx);
            }
            if self.canvas_dirty() {
                self.schedule_canvas_autosave(cx);
            }
            if self.drawing_dirty() {
                self.schedule_drawing_autosave(cx);
            }
        } else {
            self.autosave_task = None;
            self.canvas_autosave_task = None;
            self.drawing_autosave_task = None;
        }
        // Turning autosave off makes crash recovery the only protection
        // for the dirty backlog; make sure it is current either way.
        self.schedule_recovery_sync(cx);
        self.persist_state(cx);
        cx.notify();
    }

    /// Write the editor's markdown back into the vault. The document is the
    /// live copy; this is what a closed and reopened tab reads.
    pub(super) fn commit(&mut self, note: usize, cx: &App) {
        if let Some(open) = self.open.get(&note) {
            self.notes[note].source = open.document.read(cx).source();
        }
    }

    /// Record a save's outcome for the status bar: a failure is shown
    /// until a later save succeeds. Returns whether it landed.
    pub(super) fn apply_save_result(&mut self, path: &Path, result: std::io::Result<()>) -> bool {
        match result {
            Ok(()) => {
                self.save_error = None;
                true
            }
            Err(err) => {
                self.save_error = Some(format!("Save failed for {}: {err}", path.display()));
                false
            }
        }
    }

    /// Directory a folder entry names on disk. Virtual folders
    /// (no path yet) resolve through their parent chain under the
    /// vault, so creating inside one lands in the right place
    /// instead of silently falling back to the vault root.
    pub(super) fn folder_dir(&self, folder: usize) -> Option<PathBuf> {
        let mut chain = Vec::new();
        let mut current = Some(folder);
        while let Some(index) = current {
            let entry = self.folders.get(index)?;
            chain.push((entry.name.clone(), entry.path.clone()));
            current = entry.parent;
        }
        crate::explorer_ops::folder_chain_dir(self.vault_path.as_deref(), &chain)
    }

    /// The single selected explorer folder, if any (toolbar
    /// create actions land inside it, Obsidian-style).
    pub(super) fn selected_folder(&self) -> Option<usize> {
        if self.explorer_selected.len() != 1 {
            return None;
        }
        let key = self.explorer_selected.iter().next()?;
        let vault = self.vault_path.as_ref()?;
        let path = vault.join(key);
        self.folders
            .iter()
            .position(|f| f.path.as_deref() == Some(path.as_path()))
    }

    /// Toolbar / palette / Ctrl+N new note: inside the selected
    /// explorer folder when there is one, else the Files & links
    /// default location.
    pub(super) fn add_note(&mut self, cx: &mut Context<Self>) {
        match self.selected_folder() {
            Some(folder) => self.add_note_in(Some(folder), cx),
            None => self.add_note_in(None, cx),
        }
    }

    /// New note, optionally inside `folder` (explorer context
    /// menu). The file is created on disk immediately in that
    /// folder, opened, and its title focused for naming — title
    /// is the file name, so typing renames it.
    pub(super) fn add_note_in(&mut self, folder: Option<usize>, cx: &mut Context<Self>) {
        let dir = match folder {
            Some(folder) => self.folder_dir(folder).or_else(|| self.vault_path.clone()),
            None => self
                .vault_path
                .clone()
                .map(|vault| match self.settings.new_notes_location {
                    crate::settings::NewNotesLocation::VaultRoot => vault,
                    crate::settings::NewNotesLocation::SameFolder => self
                        .active_note()
                        .and_then(|note| self.notes.get(note))
                        .and_then(|note| note.path.as_ref())
                        .and_then(|path| path.parent().map(Path::to_path_buf))
                        .unwrap_or(vault),
                    crate::settings::NewNotesLocation::SpecifiedFolder => {
                        let folder = self.settings.new_notes_folder.trim();
                        if folder.is_empty() {
                            vault
                        } else {
                            crate::quick_capture::resolve_in_vault(&vault, folder).unwrap_or(vault)
                        }
                    }
                }),
        };
        if let Some(folder) = folder {
            self.expanded.insert(folder);
        }
        let Some(dir) = dir else {
            // No vault: an in-memory buffer, as before.
            let title = self.free_untitled_title(None);
            let id = self.notes.len();
            self.notes.push(Note {
                id: NoteId::next(),
                title: title.clone(),
                source: format!("# {title}\n\n"),
                frontmatter: None,
                folder: None,
                path: None,
            });
            self.show(id, cx);
            self.start_rename_title(id, cx);
            return;
        };
        match self.create_note_file(&dir, cx, |attempt| {
            let title = match attempt {
                0 => "Untitled".to_string(),
                n => format!("Untitled {}", n + 1),
            };
            let contents = format!("# {title}\n\n");
            (title, contents)
        }) {
            Ok((note, _)) => {
                self.show(note, cx);
                self.reveal_note_in_tree(note);
                // Focus the title for immediate naming.
                self.start_rename_title(note, cx);
            }
            Err(error) => {
                self.set_status(error, true);
                cx.notify();
            }
        }
    }

    fn free_untitled_title(&self, dir: Option<&Path>) -> String {
        let mut n = 1;
        loop {
            let title = match n {
                1 => "Untitled".to_string(),
                n => format!("Untitled {n}"),
            };
            let path_taken = dir.is_some_and(|dir| dir.join(format!("{title}.md")).exists());
            if !path_taken && !self.notes.iter().any(|note| note.title == title) {
                return title;
            }
            n += 1;
        }
    }

    /// Open `note` in a new tab honouring Always focus new tabs
    /// (Files & links): focused, or behind the current tab.
    pub(crate) fn open_note_new_tab(&mut self, note: usize, cx: &mut Context<Self>) {
        if let Some(path) = self
            .notes
            .get(note)
            .and_then(|note| note.path.clone())
            .filter(|path| crate::todo_format::is_todo_path(path))
        {
            self.open_todo_path(path, cx);
            return;
        }
        if self.settings.always_focus_new_tabs {
            self.show(note, cx);
            return;
        }
        let Some(id) = self.note_id(note) else {
            self.show(note, cx);
            return;
        };
        if self.tabs.contains(&id) {
            // Already open: background means leave focus where it is.
            cx.notify();
            return;
        }
        self.ensure_open(note, cx);
        let previous = self.tabs.active().copied();
        self.tabs.open(id);
        if let Some(previous) = previous {
            self.tabs.activate(&previous);
            self.pending_focus = Some(previous);
        }
        self.persist_state(cx);
        cx.notify();
    }

    /// Toolbar new folder: inside the selected folder, else root.
    pub(super) fn add_folder(&mut self, cx: &mut Context<Self>) {
        let parent = self.selected_folder();
        self.add_folder_in(parent, cx);
    }

    /// New folder inside `parent` (context menu), created on disk
    /// immediately and renamed inline.
    pub(super) fn add_folder_in(&mut self, parent: Option<usize>, cx: &mut Context<Self>) {
        let parent_dir = match parent {
            Some(folder) => self.folder_dir(folder).or_else(|| self.vault_path.clone()),
            None => self.vault_path.clone(),
        };
        let mut name = "New folder".to_string();
        let mut n = 1;
        while self
            .folders
            .iter()
            .any(|folder| folder.parent == parent && folder.name == name)
            || parent_dir
                .as_ref()
                .is_some_and(|dir| dir.join(&name).exists())
        {
            n += 1;
            name = format!("New folder {n}");
        }
        let path = parent_dir.as_ref().map(|dir| dir.join(&name));
        if let Some(path) = &path
            && let Err(error) = std::fs::create_dir_all(path)
        {
            self.set_status(
                format!("Could not create folder {}: {error}", path.display()),
                true,
            );
            cx.notify();
            return;
        }
        let id = self.folders.len();
        self.folders.push(Folder { name, path, parent });
        if let Some(parent) = parent {
            self.expanded.insert(parent);
        }
        self.expanded.insert(id);
        self.persist_state(cx);
        self.start_rename_folder(id, cx);
    }

    pub(super) fn toggle_folder(&mut self, folder: usize, cx: &mut Context<Self>) {
        if !self.expanded.remove(&folder) {
            self.expanded.insert(folder);
        }
        self.persist_state(cx);
        cx.notify();
    }

    pub(super) fn open_vault_picker(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open vault".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            this.update(cx, |this, cx| this.load_vault_from_path(path, cx))
                .ok();
        })
        .detach();
    }

    // ---- vault index -----------------------------------------------------

    /// (Re)build the vault index for `root` on a background thread: a
    /// large vault must not block first paint. Until the build lands,
    /// search/backlinks fall back to in-memory sources (the old
    /// behaviour); incremental updates made meanwhile are recorded in
    /// `index_pending` and reconciled from disk on install.
    pub(super) fn start_index_build(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        // Shared index (Wave 13): a sibling window already built
        // it; adopt the snapshot + replay deltas instead of
        // re-scanning and re-parsing the whole vault per window.
        if self.adopt_shared_index() {
            self.index_generation += 1;
            if self.graph.is_some() {
                self.rebuild_graph(false, cx);
            }
            cx.notify();
            return;
        }
        self.index_generation += 1;
        let generation = self.index_generation;
        self.index = crate::vault_index::VaultIndex::default();
        self.index_pending.clear();
        self.index_building = true;
        let excluded = self.excluded_files.clone();
        cx.spawn(async move |this, cx| {
            let build_root = root.clone();
            let built = cx
                .background_spawn(async move {
                    crate::vault_index::VaultIndex::build_with_excluded(&build_root, &excluded)
                })
                .await;
            this.update(cx, |this, cx| {
                if this.index_generation != generation
                    || this.vault_path.as_deref() != Some(root.as_path())
                {
                    return;
                }
                this.index = built;
                // Patterns may have changed while the build ran.
                let current = this.excluded_files.clone();
                this.index.set_excluded(current);
                this.index_building = false;
                if let Some(notice) = this.index.truncation_notice() {
                    this.vault_truncation = Some(match this.vault_truncation.take() {
                        Some(scan) => format!("{scan}; {notice}"),
                        None => notice,
                    });
                }
                // Reconcile anything saved/renamed/deleted/externally
                // changed while the build was running.
                let pending: Vec<PathBuf> = this.index_pending.drain().collect();
                for path in pending {
                    this.index.index_file(&path);
                }
                this.publish_shared_index();
                if this.graph.is_some() {
                    this.rebuild_graph(false, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Index a note from the content the app already holds (save path).
    pub(super) fn index_note_content(&mut self, note: usize) {
        let Some(entry) = self.notes.get(note) else {
            return;
        };
        let Some(path) = entry.path.clone() else {
            return;
        };
        if self.index_building {
            self.index_pending.insert(path);
            return;
        }
        let (title, frontmatter, body) = (
            entry.title.clone(),
            entry.frontmatter.clone(),
            entry.source.clone(),
        );
        self.index
            .upsert_content(&path, &title, frontmatter.as_deref(), &body);
    }

    /// Index one file from disk (external change / creation).
    pub(super) fn index_path_from_disk(&mut self, path: &Path) {
        if self.index_building {
            self.index_pending.insert(path.to_path_buf());
            return;
        }
        self.index.index_file(path);
    }

    pub(super) fn index_remove_path(&mut self, path: &Path) {
        if self.index_building {
            self.index_pending.insert(path.to_path_buf());
        }
        self.index.remove(path);
    }

    pub(super) fn index_rename_path(&mut self, from: &Path, to: &Path) {
        if self.index_building {
            self.index_pending.insert(from.to_path_buf());
            self.index_pending.insert(to.to_path_buf());
            return;
        }
        self.index.rename(from, to);
    }

    // ---- link rewriting on rename/move -----------------------------------

    /// Files that might link to the note at `old_path`, gathered *before*
    /// the rename lands in the index (afterwards the index knows the note
    /// only by its new name). The vault index supplies backlinks over
    /// unopened notes; open/dirty buffers are added because their unsaved
    /// text may contain links the index has not seen, as is the renamed
    /// note itself (self-links, and relative outgoing links to rebase).
    /// While the index is still building it cannot be trusted to be
    /// complete, so every known note is a candidate.
    pub(super) fn link_rewrite_candidates(&self, old_path: &Path) -> Vec<PathBuf> {
        let mut candidates: Vec<PathBuf> = Vec::new();
        let mut push = |path: PathBuf| {
            if !candidates.contains(&path) {
                candidates.push(path);
            }
        };
        push(old_path.to_path_buf());
        if self.index_building {
            for note in &self.notes {
                if let Some(path) = &note.path {
                    push(path.clone());
                }
            }
        } else {
            let title = old_path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or_default();
            for path in self.index.backlinks(title, Some(old_path)) {
                push(path);
            }
        }
        for (note, entry) in self.notes.iter().enumerate() {
            if (self.open.contains_key(&note) || self.dirty.contains(&note))
                && let Some(path) = &entry.path
            {
                push(path.clone());
            }
        }
        candidates
    }

    /// After `old_path` has been renamed/moved to `new_path` (and the
    /// explorer/index already updated), rewrite links to it in every
    /// candidate file. See `crate::link_rewrite` for what is rewritten.
    ///
    /// Dirty buffers are rewritten in place and left dirty — their file on
    /// disk is not touched, so no unsaved edit is ever clobbered or
    /// silently saved; the rewritten links land with the user's next save
    /// (discarding the buffer discards the rewrite with it). Clean notes
    /// are rewritten on disk atomically and their open document, if any, is
    /// reloaded (which resets that tab's undo history, as an external
    /// reload does). A clean buffer whose file changed on disk since it was
    /// loaded is skipped and reported rather than overwritten.
    pub(super) fn rewrite_links_for_rename(
        &mut self,
        candidates: Vec<PathBuf>,
        old_path: &Path,
        new_path: &Path,
        cx: &mut Context<Self>,
    ) {
        self.rewrite_links_for_moves(
            candidates,
            &[(old_path.to_path_buf(), new_path.to_path_buf())],
            &[(old_path.to_path_buf(), new_path.to_path_buf())],
            cx,
        );
    }

    /// [`Self::rewrite_links_for_rename`] for a bulk/folder move:
    /// `roots` are the moved entries (files or folders, for remapping
    /// candidate paths that lived inside them) and `file_renames`
    /// every file that moved. Candidates are pre-move paths.
    pub(super) fn rewrite_links_for_moves(
        &mut self,
        candidates: Vec<PathBuf>,
        roots: &[(PathBuf, PathBuf)],
        file_renames: &[(PathBuf, PathBuf)],
        cx: &mut Context<Self>,
    ) {
        // Automatically update internal links (Files & links):
        // off means renames/moves leave every link spelling alone.
        if !self.settings.auto_update_links {
            return;
        }
        use crate::link_rewrite::LinkRename;

        // A bare `[[Old]]` may only be rewritten when no other note shares
        // the old stem; likewise the new stem's uniqueness decides whether
        // the replacement can stay bare.
        let stem_of = |path: &Path| {
            path.file_stem()
                .map(|stem| stem.to_string_lossy().to_lowercase())
                .unwrap_or_default()
        };
        let mut known_paths: Vec<PathBuf> = self
            .notes
            .iter()
            .filter_map(|note| note.path.clone())
            .collect();
        known_paths.extend(self.index.paths());
        let renames: Vec<LinkRename> = file_renames
            .iter()
            .map(|(old_path, new_path)| {
                let stem_is_unique = |stem: &str| {
                    !known_paths
                        .iter()
                        .any(|path| path != new_path && stem_of(path) == stem)
                };
                LinkRename {
                    old_path: old_path.clone(),
                    new_path: new_path.clone(),
                    old_stem_unique: stem_is_unique(&stem_of(old_path)),
                    new_stem_unique: stem_is_unique(&stem_of(new_path)),
                }
            })
            .collect();
        if renames.is_empty() {
            return;
        }

        let mut changed_files = 0usize;
        let mut changed_links = 0usize;
        let mut problems: Vec<String> = Vec::new();
        for candidate in candidates {
            // A candidate inside a moved folder now lives under the
            // folder's new path; its outgoing relative links rebase
            // from where it was.
            let remapped = roots
                .iter()
                .filter(|(old, _)| candidate.starts_with(old))
                .max_by_key(|(old, _)| old.components().count())
                .and_then(|(old, new)| candidate.strip_prefix(old).ok().map(|rest| new.join(rest)));
            let (path, moved_from) = match remapped {
                Some(path) if path != candidate => (path, Some(candidate)),
                _ => (candidate, None),
            };
            match self.rewrite_links_in_file(&path, moved_from.as_deref(), &renames, cx) {
                Ok(0) => {}
                Ok(count) => {
                    changed_files += 1;
                    changed_links += count;
                }
                Err(problem) => problems.push(problem),
            }
        }
        if !problems.is_empty() {
            self.set_status(
                format!(
                    "Moved, but some links could not be updated: {}",
                    problems.join("; ")
                ),
                true,
            );
        } else if changed_files > 0 {
            self.set_status(
                format!(
                    "Updated {changed_links} link{} in {changed_files} note{}",
                    if changed_links == 1 { "" } else { "s" },
                    if changed_files == 1 { "" } else { "s" },
                ),
                false,
            );
        }
    }

    /// Rewrite links in one candidate file; returns how many link
    /// destinations changed. See [`Self::rewrite_links_for_rename`] for the
    /// dirty/clean policy.
    pub(super) fn rewrite_links_in_file(
        &mut self,
        path: &Path,
        moved_from: Option<&Path>,
        renames: &[crate::link_rewrite::LinkRename],
        cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        use crate::link_rewrite::rewrite_links;

        let vault_root = self.vault_path.clone();
        let note = self.note_index_for_path(path);
        if let Some(note) = note {
            self.commit(note, cx);
            let dirty = self.dirty.contains(&note);
            let loaded = self.open.contains_key(&note)
                || dirty
                || !self.notes[note].source.is_empty()
                || self.notes[note].frontmatter.is_some();
            if loaded {
                // A clean buffer is only rewritten when the file on disk
                // is still the one it was loaded from; otherwise the
                // buffer is stale and writing it would lose the external
                // edit. (Dirty buffers never write here at all.)
                if !dirty
                    && let Some(baseline) = self.disk_hashes.get(path).copied()
                    && crate::watcher::disk_hash(path) != Some(baseline)
                {
                    return Err(format!(
                        "{} changed on disk; its links were left alone",
                        path.display()
                    ));
                }
                let frontmatter = self.notes[note].frontmatter.clone();
                let body = self.notes[note].source.clone();
                let new_frontmatter = frontmatter.as_deref().and_then(|raw| {
                    rewrite_links(raw, vault_root.as_deref(), path, moved_from, renames)
                });
                let new_body =
                    rewrite_links(&body, vault_root.as_deref(), path, moved_from, renames);
                let count = new_frontmatter.as_ref().map_or(0, |o| o.replacements)
                    + new_body.as_ref().map_or(0, |o| o.replacements);
                if count == 0 {
                    return Ok(0);
                }
                if dirty {
                    // Buffer only; the next save carries the rewrite.
                    if let Some(outcome) = &new_frontmatter {
                        self.notes[note].frontmatter = Some(outcome.content.clone());
                    }
                    if let Some(outcome) = &new_body {
                        self.notes[note].source = outcome.content.clone();
                        self.reload_open_document(note, &outcome.content, cx);
                    }
                    return Ok(count);
                }
                // Write first, mutate the buffer only once it lands, so a
                // failed write leaves buffer and disk in agreement.
                let full_source = frontmatter::join(
                    new_frontmatter
                        .as_ref()
                        .map(|outcome| outcome.content.as_str())
                        .or(frontmatter.as_deref()),
                    new_body
                        .as_ref()
                        .map(|outcome| outcome.content.as_str())
                        .unwrap_or(&body),
                );
                self.write_rewritten_file(path, &full_source)?;
                if let Some(outcome) = &new_frontmatter {
                    self.notes[note].frontmatter = Some(outcome.content.clone());
                }
                if let Some(outcome) = &new_body {
                    self.notes[note].source = outcome.content.clone();
                }
                self.index_note_content(note);
                if let Some(outcome) = &new_body {
                    self.reload_open_document(note, &outcome.content, cx);
                }
                return Ok(count);
            }
        }
        // Unopened (or unknown to the explorer): rewrite the file on disk
        // directly, reading its current contents so nothing is clobbered.
        let raw = match std::fs::read_to_string(path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(format!("{}: {error}", path.display())),
        };
        let Some(outcome) = rewrite_links(&raw, vault_root.as_deref(), path, moved_from, renames)
        else {
            return Ok(0);
        };
        self.write_rewritten_file(path, &outcome.content)?;
        self.index_path_from_disk(path);
        Ok(outcome.replacements)
    }

    /// Atomically write a link-rewritten file, recording the write so the
    /// watcher does not report it back as an external change.
    pub(super) fn write_rewritten_file(
        &mut self,
        path: &Path,
        contents: &str,
    ) -> Result<(), String> {
        let hash = crate::watcher::content_hash(contents.as_bytes());
        self.own_writes.record_write(path, hash);
        crate::save::atomic_write(path, contents)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        self.disk_hashes.insert(path.to_path_buf(), hash);
        // Siblings no longer have their own watcher to notice
        // this rewrite; queue it for the next flush.
        self.queue_shared_broadcast(crate::watcher::VaultChange {
            path: path.to_path_buf(),
            kind: crate::watcher::ChangeKind::Modified,
        });
        Ok(())
    }

    /// Point an open tab's document at rewritten body text. `Document::
    /// reload` does not count as an edit, so this never marks the note
    /// dirty by itself; it does reset the tab's undo history.
    pub(super) fn reload_open_document(&mut self, note: usize, body: &str, cx: &mut Context<Self>) {
        if let Some(open) = self.open.get(&note) {
            let document = open.document.clone();
            document.update(cx, |document, cx| document.reload(body, cx));
        }
        self.find_note_edited(note, cx);
        self.refresh_spellcheck(note, cx);
    }

    pub(super) fn load_vault_from_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.load_vault_from_path_with_restore(path, true, cx);
    }

    pub(super) fn load_vault_from_path_with_restore(
        &mut self,
        path: PathBuf,
        restore: bool,
        cx: &mut Context<Self>,
    ) {
        // Switching vaults replaces every note index, so dirty notes are
        // flushed first (like quit, regardless of the autosave setting).
        // If any cannot be saved the switch is aborted rather than
        // silently dropping the edits; the status bar says why.
        if !self.dirty.is_empty() || self.canvas_dirty() || self.drawing_dirty() {
            let failures = self.save_all_dirty(cx);
            if !failures.is_empty() {
                self.save_status = Some(format!(
                    "Vault not switched: {}. Save or discard those notes first.",
                    failures.join("; ")
                ));
                cx.notify();
                return;
            }
        }
        // Save the outgoing vault's workspace (tabs, bookmarks, panels)
        // into its own `.mindvault/` before replacing it, so switching
        // back restores exactly where it was left.
        if self.vault_path.is_some() {
            self.persist_state(cx);
        }
        // Per-vault state is read before the scan: the excluded-file
        // patterns decide what the scan loads at all. (Restore below
        // reuses this copy instead of reading the file twice.)
        let preloaded_state = restore.then(|| {
            crate::vault_config::load_vault_state(
                &path,
                crate::vault_config::global_state_file().as_deref(),
            )
            .0
        });
        let excluded = preloaded_state
            .as_ref()
            .map(|state| state.excluded_files.clone())
            .unwrap_or_default();
        let Some((name, folders, notes, attachments, scan_notice)) = read_vault(&path, &excluded)
        else {
            return;
        };
        // Commit any in-memory edits before switching.
        let notes_to_commit: Vec<usize> = self.open.keys().copied().collect();
        for note in notes_to_commit {
            self.commit(note, cx);
        }
        self.vault_name = name;
        self.vault_path = Some(path.clone());
        self.window_title = self.vault_name.clone();
        self.notes = notes;
        self.folders = folders;
        self.attachments = attachments;
        self.attachment_preview = None;
        self.expanded = (0..self.folders.len()).collect();
        self.clear_open(cx);
        self.tabs = Strip::new();
        self.tab_state = crate::tab_state::PaneTabState::default();
        self.tab_group_editing = None;
        self.split = None;
        self.split_editor = None;
        self.pane_close_guard_armed = false;
        self.workspaces.clear();
        self.active_workspace = None;
        self.workspace_switcher_open = false;
        self.dirty.clear();
        self.autosave.cancel_all();
        self.autosave_task = None;
        self.close_guard_armed = None;
        self.window_close_guard_armed = false;
        self.conflicts.clear();
        self.missing.clear();
        self.disk_hashes.clear();
        self.watcher_status = None;
        self.vault_truncation = scan_notice;
        self.watcher_queue.clear();
        *self.backlinks_count_cache.borrow_mut() = None;
        self.snapshot_browser = None;
        self.bookmarked.clear();
        self.bookmarks = crate::bookmarks::BookmarkStore::default();
        self.bookmark_rename = None;
        self.history.clear();
        self.history_at = 0;
        self.filter.clear();
        self.search
            .update(cx, |field, cx| field.set_content("", cx));
        self.graph = None;
        self.base_pane = None;
        self.canvas_pane = None;
        self.canvas_autosave_task = None;
        self.canvas_menu_key = None;
        self.graph_filter
            .update(cx, |field, cx| field.set_content("", cx));
        self.tree_cursor = 0;
        self.explorer_selected.clear();
        self.explorer_anchor = None;
        if let Some(id) = self.note_id(0) {
            self.tabs.open(id);
            self.ensure_open(0, cx);
            self.history.push(id);
            self.pending_focus = Some(id);
        }
        if let Some(vault_state) = &preloaded_state {
            let global = crate::vault_config::load_global();
            self.restore_persisted_state(&global, Some(vault_state), cx);
            if let Some(active) = self.active_note() {
                self.ensure_open(active, cx);
            }
        }
        // Editors opened above (before settings restore) get the final
        // vault/setting as their attachment target and base.
        self.refresh_attachment_targets(cx);
        // Leftover dirty buffers for this vault mean the previous
        // session crashed (or was killed) before saving them: put them
        // back, marked unsaved. On a mid-session vault switch this also
        // picks up a crashed session's leftovers for the target vault.
        self.apply_recovery(cx);
        // Replace any watcher for the previous vault; the generation bump
        // stops its drain loop.
        // Remember this vault in the global recent-vaults list.
        let mut recents: Vec<String> = self
            .recent_vaults
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect();
        crate::vault_config::record_recent(&mut recents, &path);
        self.recent_vaults = recents.iter().map(PathBuf::from).collect();
        self.load_quick_capture_config(&path, cx);
        self.maybe_scheduled_backup(cx);
        // Join the vault's shared model before watcher/index so
        // ownership and snapshot adoption see this window.
        self.attach_shared_vault(&path, cx);
        self.seed_shared_buffers(cx);
        self.start_watcher(path.clone(), cx);
        self.start_index_build(path.clone(), cx);
        self.refresh_git_status(cx);
        self.persist_state(cx);
        // Read-only vault: say so up front instead of letting the
        // first autosave fail mysteriously. Notes still open and
        // edits are kept in the buffer + crash recovery; saves will
        // surface their own error (with backoff) if attempted.
        if std::fs::metadata(&path)
            .map(|meta| meta.permissions().readonly())
            .unwrap_or(false)
        {
            self.show_notice(
                "This vault is read-only: notes open normally, but saves \
                 will fail until the folder is writable again. Edits are \
                 kept in the buffer and crash recovery meanwhile.",
                cx,
            );
        }
        cx.notify();
    }
}
