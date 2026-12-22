//! `NotesApp` methods: canvas drawings.
//! Split mechanically from `app.rs` (Wave 7 architecture);
//! the methods are unchanged, only their visibility widened to
//! `pub(super)` so sibling modules and `app.rs` can call them.

use super::*;

impl NotesApp {
    // ---- canvas -----------------------------------------------------------
    //
    // A `.canvas` file open in the editor area (see `canvas_pane.rs` for
    // the pane and the JSON Canvas helpers; the board itself is
    // `bezel-canvas`). Like the graph and the attachment preview it
    // replaces the editor rather than taking a tab — tabs are note
    // indices — but unlike them it holds unsaved work, so every way out
    // of it (a note, the graph, another canvas, a vault switch, the
    // window) goes through the same dirty guard a note tab does.

    pub(crate) fn canvas_pane(&self) -> Option<&crate::canvas_pane::CanvasPane> {
        self.canvas_pane.as_ref()
    }

    pub(super) fn canvas_dirty(&self) -> bool {
        self.canvas_pane.as_ref().is_some_and(|pane| pane.dirty)
    }

    /// The canvas context menu, rendered over the board. The key is the
    /// press that opened it, so a second right-click replaces the menu.
    pub(crate) fn canvas_menu_element(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let key = self.canvas_menu_key.clone()?;
        self.canvas_menu.render_for(
            &key,
            "canvas-context-menu",
            |this: &mut NotesApp| &mut this.canvas_menu,
            window,
            cx,
        )
    }

    /// Ribbon / palette "New canvas": an `Untitled.canvas` in the vault
    /// root, opened for editing (Obsidian's ribbon behaviour).
    pub(crate) fn create_canvas(&mut self, cx: &mut Context<Self>) {
        self.create_canvas_in(None, cx);
    }

    /// Palette "Open canvas": the first canvas in the vault (the
    /// explorer opens any specific one), creating one when the vault
    /// has none yet.
    pub(crate) fn open_canvas_command(&mut self, cx: &mut Context<Self>) {
        if self.canvas_pane.is_some() {
            cx.notify();
            return;
        }
        let mut canvases: Vec<PathBuf> = self
            .attachments
            .iter()
            .filter(|a| a.kind == crate::attachments::Kind::Canvas)
            .map(|a| a.path.clone())
            .collect();
        canvases.sort();
        match canvases.into_iter().next() {
            Some(path) => self.open_canvas_path(path, cx),
            None => self.create_canvas(cx),
        }
    }

    pub(super) fn create_canvas_in(&mut self, folder: Option<usize>, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            self.show_notice("Open a vault to create a canvas", cx);
            return;
        };
        if !self.leave_panes(cx) {
            return;
        }
        let dir = folder
            .and_then(|folder| self.folders.get(folder))
            .and_then(|folder| folder.path.clone())
            .unwrap_or_else(|| {
                // Default location for new canvas files (Canvas tab).
                let configured = self.settings.canvas_folder.trim();
                if configured.is_empty() {
                    vault.clone()
                } else {
                    crate::quick_capture::resolve_in_vault(&vault, configured)
                        .unwrap_or_else(|| vault.clone())
                }
            });
        let taken: Vec<String> = std::fs::read_dir(&dir)
            .map(|entries| {
                entries
                    .filter_map(|entry| entry.ok())
                    .filter_map(|entry| entry.file_name().into_string().ok())
                    .collect()
            })
            .unwrap_or_default();
        let name = crate::canvas_pane::new_canvas_name(taken.iter().map(String::as_str));
        let path = dir.join(&name);
        let text = crate::canvas_pane::serialize_canvas(&canvas::Canvas::default());
        let hash = crate::watcher::content_hash(text.as_bytes());
        self.own_writes.record_write(&path, hash);
        if let Err(error) = crate::save::atomic_write(&path, &text) {
            self.show_notice(format!("Could not create {name}: {error}"), cx);
            return;
        }
        if !self.attachments.iter().any(|a| a.path == path) {
            let folder = self.ensure_folder_for_path(&path);
            self.attachments.push(AttachmentFile {
                name,
                path: path.clone(),
                folder,
                kind: crate::attachments::Kind::Canvas,
            });
        }
        self.refresh_git_status(cx);
        self.open_canvas_path(path, cx);
    }

    /// Open `path` as the canvas pane. A file that cannot be read or
    /// parsed is refused with the reason, never opened blank over the
    /// top of its contents.
    pub(crate) fn open_canvas_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self
            .canvas_pane
            .as_ref()
            .is_some_and(|pane| pane.path == path)
        {
            self.graph = None;
            self.base_pane = None;
            self.attachment_preview = None;
            self.focus_canvas_next = true;
            cx.notify();
            return;
        }
        if !self.leave_panes(cx) {
            return;
        }
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("Canvas")
            .to_string();
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) => {
                self.show_notice(format!("Could not open {name}: {error}"), cx);
                return;
            }
        };
        let board = match crate::canvas_pane::parse_canvas(&text) {
            Ok(board) => board,
            Err(error) => {
                self.show_notice(
                    format!("{name} is {error} — it was not opened, so nothing overwrites it"),
                    cx,
                );
                return;
            }
        };
        let saved_text = crate::canvas_pane::serialize_canvas(&board);
        let root = self
            .vault_path
            .clone()
            .or_else(|| path.parent().map(Path::to_path_buf))
            .unwrap_or_default();
        let show_card_names =
            self.settings.canvas_card_names == crate::settings::CanvasCardNames::Always;
        let zoom_threshold = self.settings.canvas_zoom_threshold;
        let snap_reach = if self.settings.canvas_snap_objects {
            canvas::Options::default().snap_reach
        } else {
            0.0
        };
        let view = cx.new(|cx| {
            canvas::CanvasView::new(board, canvas::layout::FREE, cx)
                .with_kinds(crate::canvas_pane::kinds(
                    &root,
                    show_card_names,
                    zoom_threshold,
                ))
                .with_options(canvas::Options {
                    external_drops: true,
                    snap_reach,
                    ..canvas::Options::default()
                })
        });
        view.update(cx, |view, cx| {
            view.update_editor(cx, |editor| editor.open_with(canvas::Opening::Fit));
        });
        cx.subscribe(&view, |this, _view, event: &canvas::CanvasEvent, cx| {
            this.on_canvas_event(event, cx);
        })
        .detach();
        self.canvas_pane = Some(crate::canvas_pane::CanvasPane {
            disk_hash: crate::watcher::disk_hash(&path),
            path,
            name,
            view,
            dirty: false,
            saved_text,
            close_guard_armed: false,
            generation: 0,
        });
        self.graph = None;
        self.base_pane = None;
        self.attachment_preview = None;
        self.history_tab_active = false;
        self.focus_canvas_next = true;
        cx.notify();
    }

    /// What the board reports. `Changed` is the dirty/autosave signal;
    /// `OpenRequested` is a file card's double-click; the context menu
    /// is deferred to the next render, which has the window it needs.
    pub(super) fn on_canvas_event(&mut self, event: &canvas::CanvasEvent, cx: &mut Context<Self>) {
        use canvas::CanvasEvent;
        match event {
            CanvasEvent::Changed(_) => self.on_canvas_edited(cx),
            CanvasEvent::OpenRequested { id } => self.open_canvas_file_card(id, cx),
            CanvasEvent::ContextMenu { position, at, item } => {
                self.pending_canvas_menu = Some((*position, *at, item.clone()));
                cx.notify();
            }
            CanvasEvent::FilesDropped { at, paths } => {
                self.canvas_drop_files(*at, paths, cx);
            }
            // Selection, edit requests (no external-control kinds here)
            // and connection requests (the default tool connects in
            // place) need nothing from the host.
            CanvasEvent::Selected(_)
            | CanvasEvent::EdgeSelected(_)
            | CanvasEvent::EditRequested { .. }
            | CanvasEvent::ConnectionRequested { .. } => {}
        }
    }

    /// The board changed: dirty is "no longer serializes to what was
    /// saved", so undoing back to the saved board is clean again and
    /// the view's measured-height write-backs do not dirty a file that
    /// was only opened.
    pub(super) fn on_canvas_edited(&mut self, cx: &mut Context<Self>) {
        let Some(pane) = &mut self.canvas_pane else {
            return;
        };
        pane.generation = pane.generation.wrapping_add(1);
        pane.close_guard_armed = false;
        self.window_close_guard_armed = false;
        self.discard_on_quit = false;
        let dirty = crate::canvas_pane::boards_differ(&pane.current_text(cx), &pane.saved_text);
        if let Some(pane) = &mut self.canvas_pane {
            pane.dirty = dirty;
        }
        if dirty {
            self.schedule_canvas_autosave(cx);
        }
        cx.notify();
    }

    /// Arm the debounced canvas save (the notes' quiet period), when
    /// autosave is on. Replacing the task cancels the previous timer;
    /// the generation check covers one already running.
    pub(super) fn schedule_canvas_autosave(&mut self, cx: &mut Context<Self>) {
        if !self.autosave.enabled() {
            return;
        }
        let Some(generation) = self.canvas_pane.as_ref().map(|pane| pane.generation) else {
            return;
        };
        self.canvas_autosave_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(crate::autosave::DEFAULT_DELAY)
                .await;
            this.update(cx, |this, cx| {
                let current = this
                    .canvas_pane
                    .as_ref()
                    .is_some_and(|pane| pane.generation == generation && pane.dirty);
                if current {
                    this.canvas_save_now(cx);
                }
            })
            .ok();
        }));
    }

    /// Write the open canvas to its file, atomically, refusing to
    /// silently overwrite an external edit made since it was opened
    /// (the note save's rule). Returns whether it landed.
    pub(crate) fn canvas_save_now(&mut self, cx: &mut Context<Self>) -> bool {
        match self.save_canvas(cx) {
            Ok(()) => {
                self.save_status = None;
                self.refresh_git_status(cx);
                cx.notify();
                true
            }
            Err(error) => {
                self.save_status = Some(error);
                cx.notify();
                false
            }
        }
    }

    pub(super) fn save_canvas(&mut self, cx: &App) -> Result<(), String> {
        let Some(pane) = &self.canvas_pane else {
            return Ok(());
        };
        if !pane.dirty {
            return Ok(());
        }
        let (path, name, text, baseline) = (
            pane.path.clone(),
            pane.name.clone(),
            pane.current_text(cx),
            pane.disk_hash,
        );
        let current = crate::watcher::disk_hash(&path);
        if crate::watcher::save_decision(baseline, current, false)
            == crate::watcher::SaveDecision::RefuseChangedOnDisk
        {
            return Err(format!(
                "'{name}' changed on disk \u{2014} save refused so neither version is lost"
            ));
        }
        let hash = crate::watcher::content_hash(text.as_bytes());
        self.own_writes.record_write(&path, hash);
        crate::save::atomic_write(&path, &text)
            .map_err(|error| format!("Could not save '{name}': {error}"))?;
        if let Some(pane) = &mut self.canvas_pane
            && pane.path == path
        {
            pane.saved_text = text;
            pane.disk_hash = Some(hash);
            pane.dirty = false;
            pane.close_guard_armed = false;
        }
        Ok(())
    }

    /// May the canvas pane go away? The note-tab guard, for one board:
    /// clean closes at once; dirty with autosave on saves first and a
    /// failure blocks; dirty with autosave off blocks once. Either
    /// block arms the discard, so leaving again throws the edits away
    /// deliberately rather than losing them silently.
    pub(super) fn leave_canvas(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(pane) = &self.canvas_pane else {
            return true;
        };
        if !pane.dirty || pane.close_guard_armed {
            self.canvas_pane = None;
            self.canvas_autosave_task = None;
            self.canvas_menu_key = None;
            return true;
        }
        let name = pane.name.clone();
        if self.autosave.enabled() {
            match self.save_canvas(cx) {
                Ok(()) => {
                    self.refresh_git_status(cx);
                    self.canvas_pane = None;
                    self.canvas_autosave_task = None;
                    self.canvas_menu_key = None;
                    true
                }
                Err(error) => {
                    if let Some(pane) = &mut self.canvas_pane {
                        pane.close_guard_armed = true;
                    }
                    self.save_status = Some(format!(
                        "{error}. Leave the canvas again to discard the unsaved changes."
                    ));
                    cx.notify();
                    false
                }
            }
        } else {
            if let Some(pane) = &mut self.canvas_pane {
                pane.close_guard_armed = true;
            }
            self.save_status = Some(format!(
                "'{name}' has unsaved changes (autosave is off). Save first, or leave the canvas again to discard them."
            ));
            cx.notify();
            false
        }
    }

    /// The pane's close button: the guarded leave, reported.
    pub(crate) fn canvas_close(&mut self, cx: &mut Context<Self>) -> bool {
        let left = self.leave_panes(cx);
        if left {
            cx.notify();
        }
        left
    }

    // ---- drawings (Excalidraw) -------------------------------------------
    //
    // A `.excalidraw.md` file open in the editor area (see
    // `excalidraw.rs`). Same host contract as the canvas: replaces the
    // editor, holds unsaved work, every way out goes through the dirty
    // guard (`leave_panes` covers both boards).

    pub(crate) fn drawing_pane(&self) -> Option<&crate::excalidraw::DrawingPane> {
        self.drawing_pane.as_ref()
    }

    pub(super) fn drawing_dirty(&self) -> bool {
        self.drawing_pane.as_ref().is_some_and(|pane| pane.dirty)
    }

    /// May both editor-area boards go away? Each clears itself when
    /// it may; a dirty one blocks (and arms its discard) as notes do.
    pub(super) fn leave_panes(&mut self, cx: &mut Context<Self>) -> bool {
        self.leave_canvas(cx) && self.leave_drawing(cx)
    }

    /// Ribbon / palette "New drawing": a `Drawing.excalidraw.md` in
    /// the drawings folder (Settings, per vault), opened for editing
    /// — the Obsidian Excalidraw plugin's ribbon behaviour.
    pub(crate) fn create_drawing(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            self.show_notice("Open a vault to create a drawing", cx);
            return;
        };
        if !self.leave_panes(cx) {
            return;
        }
        let folder = crate::attachments::sanitize_folder(&self.settings.drawings_folder)
            .unwrap_or_else(|| PathBuf::from(crate::excalidraw::DEFAULT_FOLDER));
        let dir = vault.join(&folder);
        if let Err(error) = std::fs::create_dir_all(&dir) {
            self.show_notice(format!("Could not create the drawings folder: {error}"), cx);
            return;
        }
        let taken: Vec<String> = std::fs::read_dir(&dir)
            .map(|entries| {
                entries
                    .filter_map(|entry| entry.ok())
                    .filter_map(|entry| entry.file_name().into_string().ok())
                    .collect()
            })
            .unwrap_or_default();
        let name = crate::excalidraw::new_drawing_name(taken.iter().map(String::as_str));
        let path = dir.join(&name);
        let text = crate::excalidraw::new_drawing_text();
        let hash = crate::watcher::content_hash(text.as_bytes());
        self.own_writes.record_write(&path, hash);
        if let Err(error) = crate::save::atomic_write(&path, &text) {
            self.show_notice(format!("Could not create {name}: {error}"), cx);
            return;
        }
        // The new file is a note in the vault list too; register it so
        // the explorer and wikilinks see it without a rescan.
        if self.note_index_for_path(&path).is_none() {
            let folder = self.ensure_folder_for_path(&path);
            let title = name.strip_suffix(".md").unwrap_or(&name).to_string();
            self.notes.push(Note {
                id: NoteId::next(),
                title,
                source: String::new(),
                frontmatter: None,
                folder,
                path: Some(path.clone()),
            });
        }
        self.refresh_git_status(cx);
        self.open_drawing_path(path, cx);
    }

    /// Palette "Open drawing": the first drawing in the vault (the
    /// explorer opens any specific one), creating one when the vault
    /// has none yet.
    pub(crate) fn open_drawing_command(&mut self, cx: &mut Context<Self>) {
        if self.drawing_pane.is_some() {
            cx.notify();
            return;
        }
        let mut drawings: Vec<PathBuf> = self
            .notes
            .iter()
            .filter_map(|note| note.path.clone())
            .filter(|path| crate::excalidraw::is_drawing_path(path))
            .collect();
        drawings.sort();
        match drawings.into_iter().next() {
            Some(path) => self.open_drawing_path(path, cx),
            None => self.create_drawing(cx),
        }
    }

    /// Open `path` as the drawing pane. A file that cannot be read or
    /// parsed is refused with the reason, never opened blank over the
    /// top of its contents.
    pub(crate) fn open_drawing_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self
            .drawing_pane
            .as_ref()
            .is_some_and(|pane| pane.path == path)
        {
            self.graph = None;
            self.base_pane = None;
            self.attachment_preview = None;
            self.focus_drawing_next = true;
            cx.notify();
            return;
        }
        if !self.leave_panes(cx) {
            return;
        }
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("Drawing")
            .to_string();
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) => {
                self.show_notice(format!("Could not open {name}: {error}"), cx);
                return;
            }
        };
        let drawing = match crate::excalidraw::parse_drawing(&text) {
            Ok(drawing) => drawing,
            Err(error) => {
                self.show_notice(
                    format!("{name}: {error} — it was not opened, so nothing overwrites it"),
                    cx,
                );
                return;
            }
        };
        let saved_text = drawing.serialize();
        let text_field = cx.new(|cx| TextField::new(cx).with_placeholder("Text"));
        cx.subscribe(&text_field, |this, field, event, cx| {
            if let FieldEvent::Changed(_) = event {
                let value = field.read(cx).content().to_string();
                this.drawing_text_changed(value, cx);
            }
        })
        .detach();
        self.drawing_pane = Some(crate::excalidraw::DrawingPane {
            disk_hash: crate::watcher::disk_hash(&path),
            path,
            name,
            drawing,
            dirty: false,
            saved_text,
            close_guard_armed: false,
            generation: 0,
            tool: crate::excalidraw::Tool::Select,
            selected: None,
            camera: std::rc::Rc::new(std::cell::Cell::new((0.0, 0.0, 1.0))),
            fitted: std::rc::Rc::new(std::cell::Cell::new(false)),
            drag: None,
            bounds: std::rc::Rc::new(std::cell::Cell::new(None)),
            focus: cx.focus_handle(),
            editing_text: None,
            text_field,
            undo: Vec::new(),
            redo: Vec::new(),
            counter: 0,
            locked: false,
            menu_open: false,
            space_pan: false,
        });
        self.graph = None;
        self.base_pane = None;
        self.attachment_preview = None;
        self.history_tab_active = false;
        self.focus_drawing_next = true;
        // Fit once the board has a size; the first frame lays it out,
        // the timer lands after. (A fit before layout would use a
        // zero box and centre on nothing.)
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(60))
                .await;
            this.update(cx, |this, cx| {
                if let Some(pane) = &mut this.drawing_pane {
                    pane.fit();
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// The scene changed: dirty is "no longer serializes to what was
    /// saved", exactly the canvas rule.
    pub(super) fn on_drawing_edited(&mut self, cx: &mut Context<Self>) {
        let Some(pane) = &mut self.drawing_pane else {
            return;
        };
        pane.generation = pane.generation.wrapping_add(1);
        pane.close_guard_armed = false;
        self.window_close_guard_armed = false;
        self.discard_on_quit = false;
        pane.dirty = pane.current_text() != pane.saved_text;
        if pane.dirty {
            self.schedule_drawing_autosave(cx);
        }
        cx.notify();
    }

    pub(super) fn schedule_drawing_autosave(&mut self, cx: &mut Context<Self>) {
        if !self.autosave.enabled() {
            return;
        }
        let Some(generation) = self.drawing_pane.as_ref().map(|pane| pane.generation) else {
            return;
        };
        self.drawing_autosave_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(crate::autosave::DEFAULT_DELAY)
                .await;
            this.update(cx, |this, cx| {
                let current = this
                    .drawing_pane
                    .as_ref()
                    .is_some_and(|pane| pane.generation == generation && pane.dirty);
                if current {
                    this.drawing_save_now(cx);
                }
            })
            .ok();
        }));
    }

    pub(crate) fn drawing_save_now(&mut self, cx: &mut Context<Self>) -> bool {
        match self.save_drawing(cx) {
            Ok(()) => {
                self.save_status = None;
                self.refresh_git_status(cx);
                cx.notify();
                true
            }
            Err(error) => {
                self.save_status = Some(error);
                cx.notify();
                false
            }
        }
    }

    pub(super) fn save_drawing(&mut self, _cx: &App) -> Result<(), String> {
        let Some(pane) = &self.drawing_pane else {
            return Ok(());
        };
        if !pane.dirty {
            return Ok(());
        }
        let (path, name, text, baseline) = (
            pane.path.clone(),
            pane.name.clone(),
            pane.current_text(),
            pane.disk_hash,
        );
        let current = crate::watcher::disk_hash(&path);
        if crate::watcher::save_decision(baseline, current, false)
            == crate::watcher::SaveDecision::RefuseChangedOnDisk
        {
            return Err(format!(
                "'{name}' changed on disk \u{2014} save refused so neither version is lost"
            ));
        }
        let hash = crate::watcher::content_hash(text.as_bytes());
        self.own_writes.record_write(&path, hash);
        crate::save::atomic_write(&path, &text)
            .map_err(|error| format!("Could not save '{name}': {error}"))?;
        if let Some(pane) = &mut self.drawing_pane
            && pane.path == path
        {
            pane.saved_text = text;
            pane.disk_hash = Some(hash);
            pane.dirty = false;
            pane.close_guard_armed = false;
        }
        Ok(())
    }

    /// May the drawing pane go away? The canvas guard, for one scene.
    pub(super) fn leave_drawing(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(pane) = &self.drawing_pane else {
            return true;
        };
        if !pane.dirty || pane.close_guard_armed {
            self.drawing_pane = None;
            self.drawing_autosave_task = None;
            return true;
        }
        let name = pane.name.clone();
        if self.autosave.enabled() {
            match self.save_drawing(cx) {
                Ok(()) => {
                    self.refresh_git_status(cx);
                    self.drawing_pane = None;
                    self.drawing_autosave_task = None;
                    true
                }
                Err(error) => {
                    if let Some(pane) = &mut self.drawing_pane {
                        pane.close_guard_armed = true;
                    }
                    self.save_status = Some(format!(
                        "{error}. Leave the drawing again to discard the unsaved changes."
                    ));
                    cx.notify();
                    false
                }
            }
        } else {
            if let Some(pane) = &mut self.drawing_pane {
                pane.close_guard_armed = true;
            }
            self.save_status = Some(format!(
                "'{name}' has unsaved changes (autosave is off). Save first, or leave the drawing again to discard them."
            ));
            cx.notify();
            false
        }
    }

    pub(crate) fn drawing_close(&mut self, cx: &mut Context<Self>) -> bool {
        let left = self.leave_drawing(cx);
        if left {
            cx.notify();
        }
        left
    }

    /// The pane's Markdown button: the same file, markdown face.
    pub(crate) fn drawing_open_markdown(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.drawing_pane.as_ref().map(|pane| pane.path.clone()) else {
            return;
        };
        if !self.leave_drawing(cx) {
            return;
        }
        match self.note_index_for_path(&path) {
            Some(note) => {
                self.drawing_markdown_bypass = true;
                self.show(note, cx);
            }
            None => self.show_notice("This drawing is not in the vault note list", cx),
        }
    }

    /// Export the open drawing beside itself: `Sketch.excalidraw.svg`
    /// / `.png`, through excalidraw-render.
    pub(crate) fn drawing_export(&mut self, png: bool, cx: &mut Context<Self>) {
        let Some(pane) = &self.drawing_pane else {
            self.show_notice("Open a drawing first", cx);
            return;
        };
        let scene = pane.drawing.scene_json();
        let stem = pane
            .name
            .strip_suffix(".md")
            .unwrap_or(&pane.name)
            .to_string();
        let target = pane
            .path
            .with_file_name(format!("{stem}.{}", if png { "png" } else { "svg" }));
        let bytes = if png {
            crate::excalidraw::export_png(&scene)
        } else {
            crate::excalidraw::export_svg(&scene)
        };
        match bytes.and_then(|bytes| {
            crate::save::atomic_write_bytes(&target, &bytes)
                .map_err(|error| format!("Could not write {}: {error}", target.display()))
        }) {
            Ok(()) => {
                self.refresh_git_status(cx);
                self.show_notice(
                    format!(
                        "Exported {}",
                        target
                            .file_name()
                            .and_then(|name| name.to_str())
                            .unwrap_or("drawing")
                    ),
                    cx,
                );
            }
            Err(error) => self.show_notice(error, cx),
        }
    }

    pub(crate) fn drawing_set_tool(
        &mut self,
        tool: crate::excalidraw::Tool,
        cx: &mut Context<Self>,
    ) {
        if let Some(pane) = &mut self.drawing_pane {
            pane.tool = tool;
            cx.notify();
        }
    }

    pub(crate) fn drawing_fit(&mut self, cx: &mut Context<Self>) {
        if let Some(pane) = &mut self.drawing_pane {
            pane.fit();
            cx.notify();
        }
    }

    pub(crate) fn drawing_undo(&mut self, cx: &mut Context<Self>) {
        if let Some(pane) = &mut self.drawing_pane
            && pane.undo()
        {
            self.on_drawing_edited(cx);
        }
    }

    pub(crate) fn drawing_redo(&mut self, cx: &mut Context<Self>) {
        if let Some(pane) = &mut self.drawing_pane
            && pane.redo()
        {
            self.on_drawing_edited(cx);
        }
    }

    pub(crate) fn drawing_delete_selected(&mut self, cx: &mut Context<Self>) {
        let Some(pane) = &mut self.drawing_pane else {
            return;
        };
        let Some(selected) = pane.selected.clone() else {
            return;
        };
        pane.push_undo();
        for element in pane.drawing.elements_mut() {
            if crate::excalidraw::el_str(element, "id") == Some(selected.as_str())
                && let Some(object) = element.as_object_mut()
            {
                object.insert("isDeleted".into(), serde_json::json!(true));
                crate::excalidraw::bump_version(object);
            }
        }
        pane.selected = None;
        self.on_drawing_edited(cx);
    }

    /// Topmost live element under a scene point, if any.
    pub(super) fn drawing_hit(&self, point: (f32, f32)) -> Option<String> {
        let pane = self.drawing_pane.as_ref()?;
        let slack = 6.0 / pane.camera.get().2;
        pane.drawing
            .elements()
            .iter()
            .rev()
            .find(|element| crate::excalidraw::el_hit(element, point, slack))
            .and_then(|element| crate::excalidraw::el_str(element, "id").map(str::to_string))
    }

    pub(crate) fn drawing_mouse_down(
        &mut self,
        event: &gpui::MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::excalidraw::{Drag, Tool};
        let (tool, point) = {
            let Some(pane) = &mut self.drawing_pane else {
                return;
            };
            window.focus(&pane.focus.clone(), cx);
            cx.stop_propagation();
            (pane.tool, pane.to_scene(event.position))
        };
        if event.button == gpui::MouseButton::Middle
            || tool == Tool::Hand
            || self
                .drawing_pane
                .as_ref()
                .is_some_and(|pane| pane.space_pan)
        {
            if let Some(pane) = &mut self.drawing_pane {
                pane.drag = Some(Drag::Pan {
                    last: (f32::from(event.position.x), f32::from(event.position.y)),
                });
            }
            return;
        }
        match tool {
            Tool::Select => {
                if event.click_count >= 2 {
                    // Double-click: text edits, anything else selects.
                    if let Some(id) = self.drawing_hit(point) {
                        let is_text = self.drawing_pane.as_ref().is_some_and(|pane| {
                            pane.drawing.elements().iter().any(|element| {
                                crate::excalidraw::el_str(element, "id") == Some(id.as_str())
                                    && crate::excalidraw::el_kind(element) == "text"
                            })
                        });
                        if is_text {
                            self.drawing_begin_text(id, window, cx);
                            return;
                        }
                    }
                }
                match self.drawing_hit(point) {
                    Some(id) => {
                        if let Some(pane) = &mut self.drawing_pane {
                            pane.selected = Some(id.clone());
                            pane.push_undo();
                            pane.drag = Some(Drag::Move { id, last: point });
                        }
                    }
                    None => {
                        if let Some(pane) = &mut self.drawing_pane {
                            pane.selected = None;
                            pane.drag = Some(Drag::Pan {
                                last: (f32::from(event.position.x), f32::from(event.position.y)),
                            });
                        }
                    }
                }
            }
            Tool::Eraser => {
                if let Some(pane) = &mut self.drawing_pane {
                    pane.push_undo();
                    pane.drag = Some(Drag::Erase);
                }
                self.drawing_erase_at(point, cx);
            }
            Tool::Text => {
                let id = {
                    let Some(pane) = &mut self.drawing_pane else {
                        return;
                    };
                    pane.push_undo();
                    pane.counter += 1;
                    let id = crate::excalidraw::mint_id(pane.counter);
                    if let Some(element) = crate::excalidraw::make_element(
                        &pane.drawing.scene,
                        Tool::Text,
                        id.clone(),
                        point,
                        point,
                        None,
                        pane.counter,
                    ) {
                        pane.drawing.elements_mut().push(element);
                    }
                    pane.selected = Some(id.clone());
                    id
                };
                self.on_drawing_edited(cx);
                self.drawing_begin_text(id, window, cx);
            }
            tool @ (Tool::Hand
            | Tool::Rectangle
            | Tool::Diamond
            | Tool::Ellipse
            | Tool::Arrow
            | Tool::Line
            | Tool::Freedraw
            | Tool::Frame) => {
                if let Some(pane) = &mut self.drawing_pane {
                    pane.drag = Some(Drag::Draw {
                        start: point,
                        current: point,
                        points: vec![point],
                    });
                    let _ = tool;
                }
            }
        }
        cx.notify();
    }

    pub(super) fn drawing_erase_at(&mut self, point: (f32, f32), cx: &mut Context<Self>) {
        let Some(id) = self.drawing_hit(point) else {
            return;
        };
        if let Some(pane) = &mut self.drawing_pane {
            for element in pane.drawing.elements_mut() {
                if crate::excalidraw::el_str(element, "id") == Some(id.as_str())
                    && let Some(object) = element.as_object_mut()
                {
                    object.insert("isDeleted".into(), serde_json::json!(true));
                    crate::excalidraw::bump_version(object);
                }
            }
            if pane.selected.as_deref() == Some(id.as_str()) {
                pane.selected = None;
            }
        }
        self.on_drawing_edited(cx);
    }

    pub(crate) fn drawing_mouse_move(
        &mut self,
        event: &gpui::MouseMoveEvent,
        cx: &mut Context<Self>,
    ) {
        use crate::excalidraw::Drag;
        let (drag, point) = {
            let Some(pane) = &mut self.drawing_pane else {
                return;
            };
            let Some(drag) = pane.drag.clone() else {
                return;
            };
            (drag, pane.to_scene(event.position))
        };
        if matches!(drag, Drag::Erase) {
            self.drawing_erase_at(point, cx);
            return;
        }
        let Some(pane) = &mut self.drawing_pane else {
            return;
        };
        match drag {
            Drag::Pan { last } => {
                let now = (f32::from(event.position.x), f32::from(event.position.y));
                let (pan_x, pan_y, zoom) = pane.camera.get();
                pane.camera.set((
                    pan_x - (now.0 - last.0) / zoom,
                    pan_y - (now.1 - last.1) / zoom,
                    zoom,
                ));
                pane.drag = Some(Drag::Pan { last: now });
                cx.notify();
            }
            Drag::Move { id, last } => {
                let (dx, dy) = (point.0 - last.0, point.1 - last.1);
                if dx != 0.0 || dy != 0.0 {
                    for element in pane.drawing.elements_mut() {
                        if crate::excalidraw::el_str(element, "id") == Some(id.as_str()) {
                            crate::excalidraw::move_element(element, dx, dy);
                        }
                    }
                    pane.drag = Some(Drag::Move { id, last: point });
                    self.on_drawing_edited(cx);
                }
            }
            Drag::Draw {
                start, mut points, ..
            } => {
                if pane.tool == crate::excalidraw::Tool::Freedraw {
                    let far = points.last().is_none_or(|last| {
                        (point.0 - last.0).powi(2) + (point.1 - last.1).powi(2) > 4.0
                    });
                    if far {
                        points.push(point);
                    }
                }
                pane.drag = Some(Drag::Draw {
                    start,
                    current: point,
                    points,
                });
                cx.notify();
            }
            Drag::Erase => {}
        }
    }

    pub(crate) fn drawing_mouse_up(&mut self, event: &gpui::MouseUpEvent, cx: &mut Context<Self>) {
        use crate::excalidraw::{Drag, Tool};
        let Some(pane) = &mut self.drawing_pane else {
            return;
        };
        let Some(drag) = pane.drag.take() else {
            return;
        };
        if let Drag::Draw {
            start,
            current,
            points,
        } = drag
        {
            let tool = pane.tool;
            let dragged = (current.0 - start.0).abs() > 2.0 || (current.1 - start.1).abs() > 2.0;
            if dragged || tool == Tool::Freedraw && points.len() > 1 {
                pane.push_undo();
                pane.counter += 1;
                let id = crate::excalidraw::mint_id(pane.counter);
                let stroke = (tool == Tool::Freedraw).then_some(points.as_slice());
                if let Some(element) = crate::excalidraw::make_element(
                    &pane.drawing.scene,
                    tool,
                    id.clone(),
                    start,
                    current,
                    stroke,
                    pane.counter,
                ) {
                    pane.drawing.elements_mut().push(element);
                    pane.selected = Some(id);
                }
                if !pane.locked {
                    pane.tool = Tool::Select;
                }
                self.on_drawing_edited(cx);
                return;
            }
        }
        cx.notify();
        let _ = event;
    }

    pub(crate) fn drawing_scroll(&mut self, event: &gpui::ScrollEvent, cx: &mut Context<Self>) {
        let Some(pane) = &mut self.drawing_pane else {
            return;
        };
        cx.stop_propagation();
        let delta = event.delta.pixel_delta(px(16.0));
        let y: f32 = delta.y.into();
        if y == 0.0 {
            return;
        }
        // Zoom about the pointer: the scene point under it stays put.
        let before = pane.to_scene(event.position);
        let factor = if y > 0.0 { 1.1 } else { 1.0 / 1.1 };
        let (pan_x, pan_y, zoom) = pane.camera.get();
        pane.camera
            .set((pan_x, pan_y, (zoom * factor).clamp(0.05, 8.0)));
        let after = pane.to_scene(event.position);
        let (pan_x, pan_y, zoom) = pane.camera.get();
        pane.camera
            .set((pan_x + before.0 - after.0, pan_y + before.1 - after.1, zoom));
        cx.notify();
    }

    pub(crate) fn drawing_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::excalidraw::Tool;
        if self.drawing_pane.is_none() {
            return;
        }
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        if key == "space" {
            if let Some(pane) = &mut self.drawing_pane {
                pane.space_pan = true;
            }
            cx.stop_propagation();
            return;
        }
        if modifiers.control || modifiers.platform {
            match key {
                "z" if modifiers.shift => self.drawing_redo(cx),
                "z" => self.drawing_undo(cx),
                "y" => self.drawing_redo(cx),
                "s" => {
                    self.drawing_save_now(cx);
                }
                _ => return,
            }
            cx.stop_propagation();
            return;
        }
        match key {
            "delete" | "backspace" => self.drawing_delete_selected(cx),
            "escape" => {
                if let Some(pane) = &mut self.drawing_pane {
                    pane.selected = None;
                    pane.tool = Tool::Select;
                }
                cx.notify();
            }
            "enter" => {
                if let Some(id) = self
                    .drawing_pane
                    .as_ref()
                    .and_then(|pane| pane.selected.clone())
                {
                    self.drawing_begin_text(id, window, cx);
                }
            }
            _ => {
                if let Some(tool) = Tool::from_key(key) {
                    self.drawing_set_tool(tool, cx);
                } else {
                    return;
                }
            }
        }
        cx.stop_propagation();
    }

    pub(super) fn drawing_begin_text(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = &mut self.drawing_pane else {
            return;
        };
        let text = pane
            .drawing
            .elements()
            .iter()
            .find(|element| crate::excalidraw::el_str(element, "id") == Some(id.as_str()))
            .and_then(|element| crate::excalidraw::el_str(element, "text"))
            .unwrap_or_default()
            .to_string();
        pane.editing_text = Some(id);
        let field = pane.text_field.clone();
        field.update(cx, |field, cx| {
            field.set_content(text, cx);
            let end = field.content().len();
            field.select(0..end, cx);
        });
        let handle = field.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    pub(super) fn drawing_text_changed(&mut self, value: String, cx: &mut Context<Self>) {
        let Some(pane) = &mut self.drawing_pane else {
            return;
        };
        let Some(id) = pane.editing_text.clone() else {
            return;
        };
        for element in pane.drawing.elements_mut() {
            if crate::excalidraw::el_str(element, "id") == Some(id.as_str())
                && let Some(object) = element.as_object_mut()
            {
                object.insert("text".into(), serde_json::json!(value));
                object.insert("originalText".into(), serde_json::json!(value));
                // Rough auto-size: Excalidraw remeasures on load, and
                // our painter wraps by lines, so an estimate suffices.
                let lines = value.lines().count().max(1) as f32;
                let widest = value
                    .lines()
                    .map(|line| line.chars().count())
                    .max()
                    .unwrap_or(0);
                object.insert(
                    "width".into(),
                    serde_json::json!((widest as f32 * 11.0).max(40.0)),
                );
                object.insert("height".into(), serde_json::json!(lines * 25.0));
                crate::excalidraw::bump_version(object);
            }
        }
        self.on_drawing_edited(cx);
    }

    pub(crate) fn drawing_toggle_lock(&mut self, cx: &mut Context<Self>) {
        if let Some(pane) = &mut self.drawing_pane {
            pane.locked = !pane.locked;
            cx.notify();
        }
    }

    pub(crate) fn drawing_toggle_menu(&mut self, cx: &mut Context<Self>) {
        if let Some(pane) = &mut self.drawing_pane {
            pane.menu_open = !pane.menu_open;
            cx.notify();
        }
    }

    /// Image insert: an image element needs a file in the scene's
    /// `files` map; until the picker lands, say so rather than
    /// dropping a broken placeholder into the drawing.
    pub(crate) fn drawing_insert_image(&mut self, cx: &mut Context<Self>) {
        self.show_notice(
            "Insert image is not wired yet — embed the drawing or paste into a note",
            cx,
        );
    }

    /// Fullscreen canvas: both sidebars away (or back).
    pub(crate) fn drawing_toggle_fullscreen(&mut self, cx: &mut Context<Self>) {
        let show = !(self.left_open || self.right_open);
        self.left_open = show;
        self.right_open = show;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn drawing_toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.right_open = !self.right_open;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn drawing_key_up(&mut self, event: &gpui::KeyUpEvent, cx: &mut Context<Self>) {
        if event.keystroke.key == "space"
            && let Some(pane) = &mut self.drawing_pane
        {
            pane.space_pan = false;
            cx.notify();
        }
    }

    pub(crate) fn drawing_finish_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane) = &mut self.drawing_pane {
            pane.editing_text = None;
            pane.tool = crate::excalidraw::Tool::Select;
            let handle = pane.focus.clone();
            window.focus(&handle, cx);
        }
        cx.notify();
    }
}
