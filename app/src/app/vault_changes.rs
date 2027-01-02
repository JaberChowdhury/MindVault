//! `NotesApp` methods: vault changes.
//! Split mechanically from `app.rs` (Wave 7 architecture);
//! the methods are unchanged, only their visibility widened to
//! `pub(super)` so sibling modules and `app.rs` can call them.

use super::*;

impl NotesApp {
    // ---- external changes ------------------------------------------------

    /// Start (or replace) the filesystem watcher for `root` and spawn the
    /// loop that drains its debounced batches into the GPUI update cycle.
    pub(super) fn start_watcher(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        // One watcher per vault (Wave 13): a sibling window that
        // already owns it broadcasts external changes to us, so
        // starting another would only duplicate work and report
        // sibling saves back as "external" edits.
        if let Some(hub) = &self.shared_vault
            && hub.path() == root
            && !hub.claim_watcher(self.window_id)
        {
            self.watcher = None;
            self.watcher_generation += 1;
            return;
        }
        self.watcher_generation += 1;
        let generation = self.watcher_generation;
        self.watcher = None;
        match crate::watcher::VaultWatcher::start(&root, self.own_writes.clone()) {
            Ok(watcher) => {
                self.watcher = Some(watcher);
                cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(300))
                            .await;
                        let keep = this
                            .update(cx, |this, cx| {
                                if this.watcher_generation != generation {
                                    return false;
                                }
                                this.drain_watcher(cx);
                                true
                            })
                            .unwrap_or(false);
                        if !keep {
                            break;
                        }
                    }
                })
                .detach();
            }
            Err(error) => {
                // Release the claim so the next window on this
                // vault can try to watch it.
                if let Some(hub) = &self.shared_vault {
                    hub.release_watcher(self.window_id);
                }
                self.watcher_status = Some(format!("File watching unavailable: {error}"));
            }
        }
    }

    pub(super) fn drain_watcher(&mut self, cx: &mut Context<Self>) {
        // The watcher tracks `.md` notes and `.todo` boards;
        // the open board also polls its own hash on this tick
        // (clean: reload, modal open: conflict banner).
        self.todo_check_external(cx);
        if let Some(watcher) = &self.watcher {
            while let Some(batch) = watcher.try_recv_batch() {
                self.watcher_queue.extend(batch);
            }
        }
        if self.watcher_queue.is_empty() {
            return;
        }
        // Coalesce queued duplicates by path (latest kind wins,
        // first position kept): a storm that touches one file
        // repeatedly across debounce windows re-indexes it once.
        // Bounded slice per 300ms tick so a 1k-file storm spreads
        // over ticks instead of one long UI freeze; each change
        // re-reads/re-parses its note on this thread.
        const MAX_CHANGES_PER_TICK: usize = 250;
        let mut seen: HashMap<PathBuf, usize> = HashMap::new();
        let mut coalesced: Vec<crate::watcher::VaultChange> = Vec::new();
        for change in self.watcher_queue.drain(..) {
            match seen.get(&change.path) {
                Some(&slot) => coalesced[slot].kind = change.kind,
                None => {
                    seen.insert(change.path.clone(), coalesced.len());
                    coalesced.push(change);
                }
            }
        }
        let mut changed = false;
        let mut rest = coalesced.into_iter();
        let mut applied: Vec<crate::watcher::VaultChange> = Vec::new();
        for change in rest.by_ref().take(MAX_CHANGES_PER_TICK) {
            changed |= self.handle_external_change(change.clone(), cx);
            applied.push(change);
        }
        // The watcher owner speaks for the vault: siblings apply
        // the same changes now instead of watching redundantly.
        for change in applied {
            self.broadcast_shared_change(change, cx);
        }
        self.flush_shared_broadcasts(cx);
        self.watcher_queue.extend(rest);
        if changed {
            // Git status + state persist are per-drain costs (git
            // status alone measured 124ms on a 10k-untracked repo);
            // run them once the storm has fully drained, not per
            // slice.
            if self.watcher_queue.is_empty() {
                self.refresh_git_status(cx);
                self.persist_state(cx);
            }
            cx.notify();
        }
    }

    pub(crate) fn note_index_for_path(&self, path: &Path) -> Option<usize> {
        self.notes
            .iter()
            .position(|n| n.path.as_deref() == Some(path))
    }

    /// Folder index for `path`'s parent, creating explorer folders for any
    /// directories the vault scan has not seen (e.g. a new subfolder).
    pub(super) fn ensure_folder_for_path(&mut self, path: &Path) -> Option<usize> {
        let vault = self.vault_path.clone()?;
        let relative = path.parent()?.strip_prefix(&vault).ok()?.to_path_buf();
        let mut current: Option<usize> = None;
        let mut current_path = vault;
        for component in relative.components() {
            let std::path::Component::Normal(name) = component else {
                return current;
            };
            current_path.push(name);
            if let Some(index) = self
                .folders
                .iter()
                .position(|f| f.path.as_deref() == Some(current_path.as_path()))
            {
                current = Some(index);
            } else {
                self.folders.push(Folder {
                    name: name.to_string_lossy().to_string(),
                    path: Some(current_path.clone()),
                    parent: current,
                });
                current = Some(self.folders.len() - 1);
                if let Some(index) = current {
                    self.expanded.insert(index);
                }
            }
        }
        current
    }

    /// Apply one debounced external change. Returns whether anything the
    /// user can see changed. A dirty note is never overwritten and its file
    /// is never written here: that becomes a conflict for the user to
    /// resolve from the banner.
    pub(super) fn handle_external_change(
        &mut self,
        change: crate::watcher::VaultChange,
        cx: &mut Context<Self>,
    ) -> bool {
        use crate::watcher::{ChangeAction, ChangeKind, NoteState, decide_action};

        // `.todo` boards are never notes: external board changes
        // update the attachment/board tab only, and a rename
        // across the `.md` <-> `.todo` boundary converts the
        // entry instead of leaving a board in the note editor
        // (or a note behind a board tab).
        if crate::todo_format::is_todo_path(&change.path) {
            match &change.kind {
                ChangeKind::Removed => {
                    let before = self.attachments.len();
                    self.attachments.retain(|a| a.path != change.path);
                    // The board tab stays; its pane surfaces the
                    // missing file instead of silently vanishing.
                    return self.attachments.len() != before;
                }
                ChangeKind::Renamed { from } => {
                    if let Some(note) = self.note_index_for_path(from) {
                        // note.md -> board.todo, externally.
                        self.disk_hashes.remove(from);
                        self.convert_note_to_board(note, change.path.clone(), cx);
                        return true;
                    }
                    if crate::todo_format::is_todo_path(from) {
                        // board.todo -> renamed.todo: move the
                        // attachment, tab mapping and loaded pane.
                        if self.attachments.iter().any(|a| &a.path == from) {
                            let folder = self.ensure_folder_for_path(&change.path);
                            if let Some(existing) =
                                self.attachments.iter_mut().find(|a| &a.path == from)
                            {
                                existing.path = change.path.clone();
                                existing.name = change
                                    .path
                                    .file_name()
                                    .map(|name| name.to_string_lossy().to_string())
                                    .unwrap_or_else(|| existing.name.clone());
                                existing.folder = folder;
                            }
                        } else {
                            self.register_todo_attachment(&change.path);
                        }
                        for (_, path) in self.todo_tabs.iter_mut() {
                            if path == from {
                                *path = change.path.clone();
                            }
                        }
                        if let Some(pane) = &mut self.todo_pane
                            && &pane.path == from
                        {
                            pane.path = change.path.clone();
                            pane.name = change
                                .path
                                .file_name()
                                .map(|name| name.to_string_lossy().to_string())
                                .unwrap_or_else(|| pane.name.clone());
                        }
                        return true;
                    }
                    self.register_todo_attachment(&change.path);
                    return true;
                }
                ChangeKind::Created | ChangeKind::Modified => {
                    if !change.path.is_file() || self.path_excluded(Some(&change.path)) {
                        return false;
                    }
                    let known = self.attachments.iter().any(|a| a.path == change.path);
                    self.register_todo_attachment(&change.path);
                    // An open board reloads via its own hash poll.
                    return !known;
                }
            }
        }
        if let ChangeKind::Renamed { from } = &change.kind
            && crate::todo_format::is_todo_path(from)
        {
            // board.todo -> note.md, externally: drop the board
            // attachment/tab, then fall through to the normal
            // created-note handling below.
            self.attachments.retain(|a| &a.path != from);
            let stale: Vec<NoteId> = self
                .todo_tabs
                .iter()
                .filter(|(_, path)| path == from)
                .map(|(id, _)| *id)
                .collect();
            for id in stale {
                self.tabs.close(&id);
                self.todo_tabs.retain(|(tab, _)| *tab != id);
            }
            if self
                .todo_pane
                .as_ref()
                .is_some_and(|pane| &pane.path == from)
            {
                self.todo_pane = None;
            }
        }

        if let ChangeKind::Renamed { from } = &change.kind {
            if let Some(note) = self.note_index_for_path(from) {
                let link_candidates = self.link_rewrite_candidates(from);
                if let Some(hash) = self.disk_hashes.remove(from) {
                    self.disk_hashes.insert(change.path.clone(), hash);
                }
                self.notes[note].title = change
                    .path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or(&self.notes[note].title)
                    .to_string();
                self.notes[note].path = Some(change.path.clone());
                self.notes[note].folder = self.ensure_folder_for_path(&change.path);
                self.refresh_editor_base(note, cx);
                self.folds_renamed(from, &change.path);
                self.bookmarks_rewritten(from, &change.path);
                self.missing.remove(&note);
                self.index_rename_path(from, &change.path);
                // A rename done outside the app gets the same link
                // rewriting as one done inside it (our own renames are
                // suppressed by `own_writes`, so this cannot double-fire).
                // A sibling's broadcast rename was already rewritten
                // by the originating window; rewriting again here
                // would churn dirty buffers for no change.
                if !self.applying_shared_change {
                    self.rewrite_links_for_rename(link_candidates, from, &change.path, cx);
                }
                return true;
            }
        }

        let note = self.note_index_for_path(&change.path);
        let state = NoteState {
            known: note.is_some(),
            dirty: note.is_some_and(|n| self.dirty.contains(&n)),
            open: note.is_some_and(|n| self.open.contains_key(&n)),
        };
        match decide_action(&change, state) {
            ChangeAction::Reload => note.is_some_and(|n| self.reload_note_from_disk(n, cx, false)),
            ChangeAction::Conflict => {
                let Some(note) = note else { return false };
                // A touch that left the bytes identical is not a conflict.
                if crate::watcher::disk_hash(&change.path)
                    == self.disk_hashes.get(&change.path).copied()
                {
                    return false;
                }
                self.conflicts.insert(note);
                // The index tracks what is on disk; the unsaved buffer is
                // covered by the in-memory search/backlink fallback, and
                // keeping mine re-indexes on save.
                self.index_path_from_disk(&change.path);
                self.watcher_status = Some(format!(
                    "\u{201c}{}\u{201d} changed on disk; your unsaved edits are kept.",
                    self.notes[note].title
                ));
                true
            }
            ChangeAction::MarkMissing => {
                let Some(note) = note else { return false };
                self.conflicts.remove(&note);
                self.missing.insert(note);
                self.index_remove_path(&change.path);
                self.watcher_status = Some(format!(
                    "\u{201c}{}\u{201d} was deleted or moved on disk; your buffer is kept.",
                    self.notes[note].title
                ));
                true
            }
            ChangeAction::RemoveFromExplorer => {
                let Some(note) = note else { return false };
                self.disk_hashes.remove(&change.path);
                self.delete_note(note, cx);
                true
            }
            ChangeAction::AddToExplorer => {
                if !change.path.is_file() || self.path_excluded(Some(&change.path)) {
                    return false;
                }
                let folder = self.ensure_folder_for_path(&change.path);
                if let Some(hash) = crate::watcher::disk_hash(&change.path) {
                    self.disk_hashes.insert(change.path.clone(), hash);
                }
                self.index_path_from_disk(&change.path);
                self.notes.push(Note {
                    id: NoteId::next(),
                    title: change
                        .path
                        .file_stem()
                        .and_then(|stem| stem.to_str())
                        .unwrap_or("Untitled")
                        .to_string(),
                    source: String::new(),
                    frontmatter: None,
                    folder,
                    path: Some(change.path),
                });
                true
            }
            ChangeAction::UpdatePath | ChangeAction::Ignore => false,
        }
    }

    /// Reload a note from disk. With `discard_dirty` this is the conflict
    /// banner's reload action; without it, a file whose bytes match the
    /// baseline is left alone (a bare touch).
    pub(super) fn reload_note_from_disk(
        &mut self,
        note: usize,
        cx: &mut Context<Self>,
        discard_dirty: bool,
    ) -> bool {
        let Some(path) = self.notes.get(note).and_then(|n| n.path.clone()) else {
            return false;
        };
        let Ok(raw) = std::fs::read_to_string(&path) else {
            self.missing.insert(note);
            return true;
        };
        let hash = crate::watcher::content_hash(raw.as_bytes());
        if !discard_dirty && self.disk_hashes.get(&path) == Some(&hash) {
            return self.missing.remove(&note);
        }
        self.index_path_from_disk(&path);
        self.disk_hashes.insert(path, hash);
        let (frontmatter, body) = frontmatter::split(&raw);
        self.notes[note].frontmatter = frontmatter;
        self.notes[note].source = body;
        self.dirty.remove(&note);
        self.conflicts.remove(&note);
        self.missing.remove(&note);
        if self.drop_open(note, cx).is_some() {
            self.ensure_open(note, cx);
            if self.active_note() == Some(note) {
                self.pending_focus = self.note_id(note);
            }
        }
        // Discarding the dirty buffer (conflict reload) must also drop
        // its crash-recovery entry.
        self.schedule_recovery_sync(cx);
        true
    }

    /// Write a note to its file, refusing to silently overwrite an external
    /// edit: if the bytes on disk differ from the baseline this note was
    /// loaded/saved at, the save is refused and the note is flagged as a
    /// conflict unless `force` (the banner's keep-mine action).
    pub(super) fn write_note_to_disk(
        &mut self,
        note: usize,
        force: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        use crate::watcher::{SaveDecision, save_decision};
        self.commit(note, cx);
        let Some(path) = self.notes.get(note).and_then(|n| n.path.clone()) else {
            return false;
        };
        let baseline = self.disk_hashes.get(&path).copied();
        let current = crate::watcher::disk_hash(&path);
        if save_decision(baseline, current, force) == SaveDecision::RefuseChangedOnDisk {
            self.conflicts.insert(note);
            self.watcher_status = Some(format!(
                "\u{201c}{}\u{201d} changed on disk \u{2014} save refused so neither version is lost.",
                self.notes[note].title
            ));
            cx.notify();
            return false;
        }
        self.ensure_loaded(note);
        let source = self.notes[note].full_source();
        let hash = crate::watcher::content_hash(source.as_bytes());
        self.own_writes.record_write(&path, hash);
        // Snapshot-before-overwrite + atomic write (data-safety
        // guarantee): on the keep-mine path the external edit is
        // snapshotted before it is overwritten.
        match crate::data_safety::save_preserving_previous(
            self.vault_path.as_deref(),
            &path,
            &source,
        ) {
            Ok(saved) => {
                if let Some(error) = saved.snapshot_error {
                    self.push_notice(format!(
                        "Saved, but the previous version could not be snapshotted: {error}"
                    ));
                }
                self.disk_hashes.insert(path.clone(), hash);
                self.dirty.remove(&note);
                self.autosave.cancel(note);
                self.index_note_content(note);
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
                self.save_error = None;
                self.save_status = None;
                self.schedule_recovery_sync(cx);
                true
            }
            Err(error) => {
                self.watcher_status = Some(format!(
                    "Could not save \u{201c}{}\u{201d}: {error}",
                    self.notes[note].title
                ));
                cx.notify();
                false
            }
        }
    }

    /// Banner over the editor for a conflicted or missing active note, with
    /// the two resolutions. Neither side is touched until one is picked.
    pub(super) fn conflict_banner(
        &self,
        theme: &Theme,
        note: usize,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let title = self.notes.get(note)?.title.clone();
        let bar = stack::row()
            .flex_none()
            .w_full()
            .items_center()
            .gap(px(theme::layout::space_8()))
            .px(px(theme::layout::space_12()))
            .py(px(theme::layout::space_8()))
            .bg(theme.surface_raised)
            .border_b_1()
            .border_color(theme.warning);
        if self.conflicts.contains(&note) {
            Some(
                bar.child(
                    shell::text(
                        TextStyle::Callout,
                        theme.warning,
                        format!(
                            "\u{201c}{title}\u{201d} changed on disk while you have unsaved edits. Neither version has been overwritten."
                        ),
                    )
                    .flex_1(),
                )
                .child(
                    theme
                        .button("Reload from disk", ButtonStyle::Secondary, None)
                        .id("conflict-reload")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.reload_note_from_disk(note, cx, true);
                            this.watcher_status = None;
                            cx.notify();
                        })),
                )
                .child(
                    theme
                        .button("Keep mine (overwrite)", ButtonStyle::Prominent, None)
                        .id("conflict-keep-mine")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.write_note_to_disk(note, true, cx) {
                                this.watcher_status = None;
                                this.refresh_git_status(cx);
                            }
                            cx.notify();
                        })),
                )
                .into_any_element(),
            )
        } else if self.git_status_for_note(note).map(|(status, _)| status)
            == Some(crate::git::GitFileStatus::Conflict)
            || self
                .notes
                .get(note)
                .is_some_and(|n| crate::git::has_conflict_markers(&n.source))
        {
            // Git merge conflict: markers render mangled in live
            // preview, so say what they are and route to the Git
            // panel instead of letting edits corrupt the merge.
            Some(
                bar.child(
                    shell::text(
                        TextStyle::Callout,
                        theme.danger,
                        format!(
                            "\u{201c}{title}\u{201d} has unresolved git merge conflicts. \
                             Resolve the \u{3c}\u{3c}\u{3c}\u{3c}\u{3c}\u{3c}\u{3c} / \
                             \u{3e}\u{3e}\u{3e}\u{3e}\u{3e}\u{3e}\u{3e} sections, then stage it."
                        ),
                    )
                    .flex_1(),
                )
                .child(
                    theme
                        .button("Open Git panel", ButtonStyle::Prominent, None)
                        .id("git-conflict-open-panel")
                        .on_click(cx.listener(|this, _, _, cx| this.show_git_panel(cx))),
                )
                .into_any_element(),
            )
        } else if self.missing.contains(&note) {
            Some(
                bar.child(
                    shell::text(
                        TextStyle::Callout,
                        theme.warning,
                        format!(
                            "\u{201c}{title}\u{201d} was deleted or moved on disk. Your buffer is kept."
                        ),
                    )
                    .flex_1(),
                )
                .child(
                    theme
                        .button("Recreate file", ButtonStyle::Prominent, None)
                        .id("missing-recreate")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.write_note_to_disk(note, true, cx) {
                                this.watcher_status = None;
                                this.refresh_git_status(cx);
                            }
                            cx.notify();
                        })),
                )
                .child(
                    theme
                        .button("Close tab", ButtonStyle::Secondary, None)
                        .id("missing-close")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.close(note, cx);
                        })),
                )
                .into_any_element(),
            )
        } else {
            None
        }
    }

    pub(super) fn reveal_in_file_manager(&self, path: &Path, cx: &App) {
        cx.reveal_path(path);
    }

    /// Write-through entry point for settings surfaces outside this
    /// module (PDF export dialog): every change persists immediately.
    pub(crate) fn persist_settings(&self, cx: &App) {
        self.persist_state(cx);
    }

    pub(crate) fn persist_state(&self, cx: &App) {
        use crate::settings::Choice as _;
        // Never write before the saved state has been restored, and
        // never write half-restored state back during restore: both
        // would stamp defaults over the user's real settings (the
        // startup default-theme install used to do exactly that).
        if !self.persist_ready || self.restoring_state {
            return;
        }
        // A screenshot theme override (SHOT_THEME/SHOT_APPEARANCE)
        // is in-memory only: never stamp it over the real settings.
        if crate::themes::shot_override().is_some() {
            return;
        }
        // The SHOT_USER_THEMES seed enables an in-memory theme;
        // never stamp it (or its snippets) over real settings.
        if std::env::var_os("SHOT_ZOOM").is_some() {
            return;
        }
        if std::env::var_os("SHOT_USER_THEMES").is_some() {
            return;
        }
        // Vault-scoped paths are stored vault-relative so the config in
        // `<vault>/.mindvault/` travels with the vault folder.
        let relativize = |path: &Path| match self.vault_path.as_deref() {
            Some(vault) => crate::vault_config::relativize(vault, path),
            None => path.to_string_lossy().to_string(),
        };
        let expanded = self
            .folders
            .iter()
            .enumerate()
            .filter(|(i, _)| self.expanded.contains(i))
            .filter_map(|(_, f)| f.path.as_deref().map(&relativize))
            .collect();
        // Legacy mirror: file bookmarks only, for downgrade compat.
        let bookmarked = self.bookmarks.file_paths();
        let active_note = self
            .active_note()
            .and_then(|i| self.notes.get(i))
            .and_then(|n| n.path.as_deref().map(&relativize));
        let open_tabs = self
            .tabs
            .tabs()
            .iter()
            .filter_map(|id| self.note_index(*id))
            .filter_map(|i| self.notes.get(i))
            .filter_map(|n| n.path.as_deref().map(&relativize))
            .collect::<Vec<_>>();
        let pdf = crate::vault_config::PersistedPdfState {
            theme: Some(self.pdf_export.theme.to_string()),
            page_size: Some(self.pdf_export.page_size.label().to_string()),
            orientation: Some(self.pdf_export.orientation.label().to_string()),
            align: Some(self.pdf_export.align.label().to_string()),
            toc: self.pdf_export.toc,
            body_font: Some(self.pdf_export.body_font.clone()),
            code_font: Some(self.pdf_export.code_font.clone()),
            font_size: Some(self.pdf_export.font_size.read(cx).content().to_string()),
            line_height: Some(self.pdf_export.line_height.read(cx).content().to_string()),
            margin_top: Some(self.pdf_export.margin_top.read(cx).content().to_string()),
            margin_right: Some(self.pdf_export.margin_right.read(cx).content().to_string()),
            margin_bottom: Some(self.pdf_export.margin_bottom.read(cx).content().to_string()),
            margin_left: Some(self.pdf_export.margin_left.read(cx).content().to_string()),
            preset: self
                .pdf_export
                .batch
                .preset
                .map(|preset| preset.label().to_string()),
            batch_scope: Some(self.pdf_export.batch.scope.label().to_string()),
            batch_mode: Some(self.pdf_export.batch.mode.label().to_string()),
            florilegium: Some(self.pdf_export.florilegium.encode()),
            watermark: Some(self.pdf_export.watermark.encode()),
            page_numbers: Some(self.pdf_export.page_numbers.encode()),
            background: Some(self.pdf_export.background.encode()),
        };
        // Global: app-level prefs + last vault + recent vaults.
        crate::vault_config::save_global(&crate::vault_config::GlobalState {
            vault_path: self
                .vault_path
                .as_ref()
                .map(|p| p.to_string_lossy().to_string()),
            recent_vaults: self
                .recent_vaults
                .iter()
                .map(|p| p.to_string_lossy().to_string())
                .collect(),
            readable_line_length: self.readable_line_length,
            editor_alignment: crate::settings::Choice::id(self.settings.editor_alignment)
                .to_string(),
            editor_defaults_version: crate::vault_config::EDITOR_DEFAULTS_VERSION,
            focus_mode: self.settings.focus_mode,
            line_numbers: self.settings.line_numbers,
            vim_enabled: self.settings.vim_enabled,
            render_math: self.settings.render_math,
            fold_heading: self.settings.fold_heading,
            fold_indent: self.settings.fold_indent,
            show_indent_guides: self.settings.show_indent_guides,
            show_stats: self.settings.show_stats,
            search_show_context: self.settings.search_show_context,
            search_sort_title: self.settings.search_sort_title,
            local_ai_enabled: self.settings.local_ai_enabled,
            indent_use_tabs: self.settings.indent_use_tabs,
            indent_tab_width: self.settings.indent_tab_width,
            auto_pair: self.settings.auto_pair,
            strict_line_breaks: self.settings.strict_line_breaks,
            page_preview_enabled: self.settings.page_preview_enabled,
            page_preview_require_ctrl: self.settings.page_preview_require_ctrl,
            page_preview_delay_ms: self.settings.page_preview_delay_ms,
            backlinks_in_document: self.settings.backlinks_in_document,
            web_ctrl_click_viewer: self.settings.web_ctrl_click_viewer,
            link_previews_enabled: self.settings.link_previews_enabled,
            export_embed_images: self.settings.export_embed_images,
            export_include_title: self.settings.export_include_title,
            export_open_site: self.settings.export_open_site,
            publish_theme: self.settings.publish_theme.id().to_string(),
            publish_scope: self.settings.publish_scope.id().to_string(),
            publish_open_preview: self.settings.publish_open_preview,
            spellcheck_enabled: self.settings.spellcheck_enabled,
            suggest_min_chars: self.settings.suggest_min_chars,
            suggest_opacity: self.settings.suggest_opacity,
            suggest_source_vault: self.settings.suggest_source_vault,
            suggest_source_dictionary: self.settings.suggest_source_dictionary,
            suggest_source_next_word: self.settings.suggest_source_next_word,
            suggest_source_spell: self.settings.suggest_source_spell,
            spellcheck_dictionary: self.settings.spellcheck_dictionary.id().to_string(),
            word_goal: self.settings.word_goal,
            date_format: self.settings.date_format.clone(),
            time_format: self.settings.time_format.clone(),
            datetime_format: self.settings.datetime_format.clone(),
            emoji_picker_enabled: self.settings.emoji_picker_enabled,
            glass_opacity: self.settings.glass_opacity,
            corner_curve: self.settings.corner_curve.id().to_string(),
            theme_name: Some(self.theme_name.to_string()),
            autosave_enabled: self.settings.autosave_enabled,
            git_integration_enabled: self.settings.git_integration_enabled,
            diff_view_mode: self.settings.diff_view_mode.clone(),
            diff_show_commits: self.settings.diff_show_commits,
            diff_wrap: self.settings.diff_wrap,
            reduce_motion: self.settings.reduce_motion,
            use_system_accent: self.settings.use_system_accent,
            custom_icon: self.settings.custom_icon.clone(),
            settings_in_window: self.settings.settings_in_window,
            window_frame: self.settings.window_frame.id().to_string(),
            whichkey_hints: self.settings.whichkey_hints,
            pdf,
            hotkey_overrides: self.hotkey_overrides.clone(),
            hotkey_profiles: self.hotkey_profiles.clone(),
            active_hotkey_profile: self.active_hotkey_profile.clone(),
            pinned_commands: self.commander.ribbon.clone(),
            commander: self.commander.clone(),
            formatting_toolbar: self.formatting_toolbar,
            custom_theme: self.custom_theme.clone(),
            saved_themes: self.saved_themes.clone(),
            active_custom_theme: self.active_custom_theme.clone(),
            active_user_theme: self.active_user_theme.clone(),
            enabled_snippets: self.enabled_snippets.clone(),
            fonts: Some(self.fonts.clone()),
            show_ribbon: self.settings.show_ribbon,
            show_tab_title_bar: self.settings.show_tab_title_bar,
            default_view: self.settings.default_view.id().to_string(),
            default_editing_mode: self.settings.default_editing_mode.id().to_string(),
            inline_title: self.settings.inline_title,
            properties_in_document: self.settings.properties_in_document.id().to_string(),
            show_editing_mode_status: self.settings.show_editing_mode_status,
            use_wikilinks: self.settings.use_wikilinks,
            link_path_style: self.settings.link_path_style.id().to_string(),
            notify_slow_startup: self.settings.notify_slow_startup,
            auto_update_check: self.settings.auto_update_check,
            update_source: self.settings.update_source.id().to_string(),
            update_custom_url: self.settings.update_custom_url.clone(),
            update_frequency: self.settings.update_frequency.id().to_string(),
            update_last_checked: self.settings.update_last_checked,
            update_last_result: self.settings.update_last_result.clone(),
            update_etag: self.settings.update_etag.clone(),
            update_cached_feed: self.settings.update_cached_feed.clone(),
            crash_reporting: self.settings.crash_reporting,
            locale: self.settings.locale.id().to_string(),
            core_disabled: self.settings.core_disabled.iter().cloned().collect(),
            canvas_snap_objects: self.settings.canvas_snap_objects,
            canvas_card_names: self.settings.canvas_card_names.id().to_string(),
            canvas_zoom_threshold: self.settings.canvas_zoom_threshold,
            lan_device_name: self.settings.lan_device_name.clone(),
            ai_enabled: self.settings.ai.enabled,
            ai_endpoint: self.settings.ai.endpoint.clone(),
            ai_model: self.settings.ai.model.clone(),
            mermaid_background: self.mermaid_viewer_bg.as_str().to_string(),
        });
        // Vault-scoped: workspace + panel state into `<vault>/.mindvault/`.
        if let Some(vault) = self.vault_path.as_deref() {
            crate::vault_config::save_vault_state(
                vault,
                &crate::vault_config::VaultState {
                    vault_path: None,
                    expanded,
                    bookmarked,
                    bookmarks: self.bookmarks.clone(),
                    active_note,
                    open_tabs,
                    left_open: self.left_open,
                    left_width: self.left_width,
                    left_view: Some(self.left_view_name().into()),
                    right_open: self.right_open,
                    right_width: self.right_width,
                    right_tab: Some(self.right_tab_name().into()),
                    sort_alpha: self.explorer_sort != crate::explorer_ops::SortMode::Manual,
                    explorer_sort: Some(self.explorer_sort.id().to_string()),
                    explorer_mode: Some(self.explorer_mode.id().to_string()),
                    explorer_manual_order: self.explorer_manual_order.clone(),
                    show_unsupported_files: self.show_unsupported_files,
                    auto_reveal_active_file: self.auto_reveal_active_file,
                    excluded_files: self.excluded_files.clone(),
                    attachments_folder: Some(self.settings.attachments_folder.clone()),
                    drawings_folder: Some(self.settings.drawings_folder.clone()),
                    templates_folder: Some(self.templates_folder.clone()),
                    templater_allow_execution: self.templater_allow_execution,
                    periodic: self.periodic.clone(),
                    // Live layout auto-saved on every change, plus
                    // this vault's named workspaces.
                    layout: Some(self.capture_layout(&relativize)),
                    workspaces: self.workspaces.clone(),
                    active_workspace: self.active_workspace.clone(),
                    mcp: crate::vault_config::McpSettings {
                        enabled: self.settings.mcp_enabled,
                        allow_write: self.settings.mcp_allow_write,
                        allow_destructive: self.settings.mcp_allow_destructive,
                        allow_admin: self.settings.mcp_allow_admin,
                        token_hash: self.settings.mcp_token_hash.clone(),
                    },
                    graph: self.graph_settings.clone(),
                    visual: self.visual_settings.clone(),
                    file_icons: self.file_icons.clone(),
                    git_auto_commit: self.settings.git_auto_commit.clone(),
                    sync: self.settings.sync.clone(),
                    lan_sync_enabled: self.settings.lan_sync_enabled,
                    terminal_open: self.terminal.open,
                    terminal_height: self.terminal.height,
                    linter: self.linter.clone(),
                    plugins: self.plugin_settings.clone(),
                    folds: self.note_folds.clone(),
                    spellcheck_ignored: self.spellcheck_ignored.clone(),
                    recent_files: self.recent_files.iter().map(|p| relativize(p)).collect(),
                    confirm_before_delete: self.settings.confirm_before_delete,
                    delete_attachments: self.settings.delete_attachments.id().to_string(),
                    always_focus_new_tabs: self.settings.always_focus_new_tabs,
                    default_file_to_open: self.settings.default_file_to_open.id().to_string(),
                    new_notes_location: self.settings.new_notes_location.id().to_string(),
                    new_notes_folder: self.settings.new_notes_folder.clone(),
                    canvas_folder: self.settings.canvas_folder.clone(),
                    auto_update_links: self.settings.auto_update_links,
                    core_disabled: Some(self.settings.core_disabled.iter().cloned().collect()),
                    plugin_settings: self.settings.plugin_settings.clone(),
                    plugin_order: crate::builtin_plugins::sanitize_order(
                        &self.settings.plugin_order,
                    ),
                },
            );
        }
    }

    /// Tab-list dropdown, reference #20's order: stack/bookmark/
    /// close-all first, then pane actions, then the open tabs
    /// (active checked, pinned/group marked by icon + suffix).
    pub(super) fn tabs_menu_items(&self) -> Vec<menu::Item> {
        let count = self.tabs.tabs().len();
        let split = self.split.is_some();
        let active_pinned = self
            .tabs
            .active()
            .is_some_and(|id| self.tab_state.is_pinned(*id));
        let all_pinned = count > 0
            && self
                .tabs
                .tabs()
                .iter()
                .all(|id| self.tab_state.is_pinned(*id));
        let key = |item: menu::Item, id: &str| {
            crate::commands::menu_keystroke(item, id, &self.hotkey_overrides)
        };
        let mut items = vec![
            key(
                menu::Item::action("Stacked tabs")
                    .with_icon(glyph::Layers)
                    .checked(self.tab_state.stacked),
                "toggle-stacked-tabs",
            ),
            menu::Item::action(format!(
                "Bookmark {} tab{}",
                count,
                if count == 1 { "" } else { "s" }
            ))
            .with_icon(glyph::Bookmark)
            .disabled(count == 0),
            key(
                menu::Item::action("Close all")
                    .with_icon(glyph::X)
                    .disabled(count == 0 || all_pinned)
                    .with_tooltip(if all_pinned {
                        "Every tab is pinned — unpin to close"
                    } else {
                        "Close every tab (pinned tabs stay)"
                    }),
                "close-all-tabs",
            ),
            menu::Item::Separator,
            key(
                menu::Item::action("Split right").with_icon(glyph::PanelRight),
                "split-right",
            ),
            key(
                menu::Item::action("Split down").with_icon(glyph::PanelBottom),
                "split-down",
            ),
            menu::Item::action("Focus other pane")
                .with_icon(glyph::ArrowRightLeft)
                .disabled(!split),
            menu::Item::action("Close pane")
                .with_icon(glyph::X)
                .disabled(!split),
            menu::Item::action(if active_pinned {
                "Unpin active tab"
            } else {
                "Pin active tab"
            })
            .with_icon(if active_pinned {
                glyph::PinOff
            } else {
                glyph::Pin
            })
            .disabled(count == 0),
            menu::Item::Separator,
        ];
        for &id in self.tabs.tabs() {
            let active = self.tabs.active() == Some(&id);
            let pinned = self.tab_state.is_pinned(id);
            let mut title = self
                .note_index(id)
                .and_then(|note| self.notes.get(note))
                .map(|n| n.title.clone())
                .unwrap_or_else(|| "Untitled".to_string());
            if let Some(group) = self.tab_state.group_of(id) {
                title.push_str(&format!(" — {}", group.name));
            }
            items.push(
                menu::Item::action(title)
                    .with_icon(if pinned { glyph::Pin } else { glyph::FileText })
                    .checked(active),
            );
        }
        if count == 0 {
            items.push(menu::Item::action("No open tabs").disabled(true));
        }
        items
    }

    pub(super) fn handle_tabs_menu(&mut self, path: &[usize], cx: &mut Context<Self>) {
        let Some(index) = path.first().copied() else {
            return;
        };
        match index {
            0 => self.toggle_stacked_tabs(cx),
            1 => self.bookmark_all_tabs(cx),
            // Close all (both panes, pinned tabs kept)
            2 => self.close_all_tabs(cx),
            4 => self.split_pane(crate::layout::SplitAxis::Right, cx),
            5 => self.split_pane(crate::layout::SplitAxis::Down, cx),
            6 => self.focus_other_pane(cx),
            7 => self.close_pane(cx),
            8 => self.toggle_pin_active_tab(cx),
            i if i >= 10 => {
                let tab_index = i - 10;
                if let Some(note) = self
                    .tabs
                    .tabs()
                    .get(tab_index)
                    .copied()
                    .and_then(|id| self.note_index(id))
                {
                    self.show(note, cx);
                }
            }
            _ => {}
        }
    }

    /// The note ⋮ menu, in reference #16's order and grouping:
    /// view, split/window, file, find, copy path, history/linked,
    /// system, delete, create, tabs, view toggles, print & export.
    /// Shortcuts print the effective chord; rows that cannot act
    /// are disabled with the reason, never enabled-and-mute.
    pub(super) fn editor_menu_items(&self, _cx: &App) -> Vec<menu::Item> {
        let has_note = self.active_note().is_some();
        let has_path = self
            .active_note()
            .and_then(|n| self.notes.get(n))
            .and_then(|n| n.path.as_ref())
            .is_some();
        let bookmarked = self
            .active_note_id()
            .is_some_and(|id| self.bookmarked.contains(&id));
        let view_mode = self.active_view_mode();
        let split = self.split.is_some();
        let key = |item: menu::Item, id: &str| {
            crate::commands::menu_keystroke(item, id, &self.hotkey_overrides)
        };
        let gated = |item: menu::Item, ok: bool, why: &'static str| {
            if ok {
                item
            } else {
                item.disabled(true).with_tooltip(why)
            }
        };
        let note = |item: menu::Item| gated(item, has_note, "Open a note first");
        let saved = |item: menu::Item| gated(item, has_path, "Save the note first");
        vec![
            // View + Create are submenus so the whole menu fits the
            // window at its natural height, no scroll area (MD
            // 2026-12-22).
            menu::Item::submenu(
                "View",
                vec![
                    key(
                        menu::Item::action("Backlinks in document")
                            .with_icon(glyph::Link2)
                            .checked(self.settings.backlinks_in_document),
                        "toggle-backlinks-in-document",
                    ),
                    key(
                        note(
                            menu::Item::action("Reading view")
                                .with_icon(glyph::BookOpen)
                                .checked(view_mode == crate::reading::ViewMode::Reading),
                        ),
                        "toggle-reading-view",
                    ),
                    key(
                        note(
                            menu::Item::action("Block editor")
                                .with_icon(glyph::LayoutGrid)
                                .checked(view_mode == crate::reading::ViewMode::Blocks),
                        ),
                        "block-editor",
                    ),
                    key(
                        note(
                            menu::Item::action("Live preview")
                                .with_icon(glyph::SquarePen)
                                .checked(view_mode == crate::reading::ViewMode::LivePreview),
                        ),
                        "live-preview",
                    ),
                    key(
                        note(
                            menu::Item::action("Source mode")
                                .with_icon(glyph::Code)
                                .checked(view_mode == crate::reading::ViewMode::Source),
                        ),
                        "toggle-source-mode",
                    ),
                    key(
                        menu::Item::action("Formatting toolbar")
                            .with_icon(glyph::Pilcrow)
                            .checked(self.formatting_toolbar),
                        "toggle-formatting-toolbar",
                    ),
                ],
            )
            .with_icon(glyph::Eye),
            menu::Item::Separator,
            key(
                menu::Item::action("Split right").with_icon(glyph::PanelRight),
                "split-right",
            ),
            key(
                menu::Item::action("Split down").with_icon(glyph::PanelBottom),
                "split-down",
            ),
            note(menu::Item::action("Open in new window").with_icon(glyph::ExternalLink)),
            gated(
                menu::Item::action("Focus other pane").with_icon(glyph::ArrowRightLeft),
                split,
                "Split the pane first",
            ),
            gated(
                menu::Item::action("Close pane").with_icon(glyph::X),
                split,
                "Only one pane is open",
            ),
            menu::Item::Separator,
            key(
                note(menu::Item::action("Rename...").with_icon(glyph::Pencil)),
                "rename-note",
            ),
            saved(menu::Item::action("Move file to...").with_icon(glyph::FolderInput)),
            key(
                note(
                    menu::Item::action("Bookmark")
                        .with_icon(glyph::Bookmark)
                        .checked(bookmarked),
                ),
                "toggle-bookmark",
            ),
            saved(menu::Item::action("Merge entire file with...").with_icon(glyph::Merge)),
            note(menu::Item::action("Add file property").with_icon(glyph::Plus)),
            key(
                note(menu::Item::action("Export to PDF...").with_icon(glyph::FileDown)),
                "export-pdf",
            ),
            menu::Item::Separator,
            key(
                note(menu::Item::action("Find...").with_icon(glyph::Search)),
                "find-in-note",
            ),
            key(
                note(menu::Item::action("Replace...").with_icon(glyph::Replace)),
                "replace-in-note",
            ),
            menu::Item::Separator,
            copy_path_submenu(has_path),
            note(menu::Item::action("Copy markdown to clipboard").with_icon(glyph::Copy)),
            menu::Item::Separator,
            key(
                saved(menu::Item::action("Open version history").with_icon(glyph::Clock)),
                "version-history",
            ),
            saved(menu::Item::action("File recovery (snapshots)...").with_icon(glyph::RotateCcw)),
            menu::Item::submenu(
                "Open linked view",
                vec![
                    menu::Item::action("Backlinks").with_icon(glyph::Link2),
                    menu::Item::action("Outgoing links").with_icon(glyph::ArrowRight),
                    menu::Item::action("Outline").with_icon(glyph::ListTree),
                    menu::Item::action("Properties").with_icon(glyph::List),
                ],
            )
            .with_icon(glyph::PanelRight),
            menu::Item::Separator,
            saved(menu::Item::action("Open in default app").with_icon(glyph::AppWindow)),
            saved(menu::Item::action("Show in system explorer").with_icon(glyph::FolderOpen)),
            note(menu::Item::action("Reveal file in navigation").with_icon(glyph::FolderSearch)),
            menu::Item::Separator,
            key(
                note(
                    menu::Item::action("Delete file")
                        .with_icon(glyph::Trash)
                        .danger(),
                ),
                "delete-note",
            ),
            menu::Item::Separator,
            menu::Item::submenu(
                "Create",
                vec![
                    key(
                        menu::Item::action("New drawing").with_icon(glyph::Pencil),
                        "new-drawing",
                    ),
                    note(menu::Item::action("Insert template...").with_icon(glyph::CopyPlus)),
                    menu::Item::action("New note from template...").with_icon(glyph::FilePlus),
                    key(
                        menu::Item::action("Open daily note").with_icon(glyph::CalendarDays),
                        "daily-note",
                    ),
                    menu::Item::action("Previous period note").with_icon(glyph::ChevronLeft),
                    menu::Item::action("Next period note").with_icon(glyph::ChevronRight),
                ],
            )
            .with_icon(glyph::Plus),
            menu::Item::Separator,
            note(
                menu::Item::action(
                    if self
                        .active_note_id()
                        .is_some_and(|id| self.tab_state.is_pinned(id))
                    {
                        "Unpin tab"
                    } else {
                        "Pin tab"
                    },
                )
                .with_icon(glyph::Pin),
            ),
            menu::Item::action("Stacked tabs")
                .with_icon(glyph::Layers)
                .checked(self.tab_state.stacked),
            note(menu::Item::action("Add tab to new group").with_icon(glyph::Group)),
            menu::Item::Separator,
            menu::Item::action("Readable line length")
                .with_icon(glyph::TextWrap)
                .checked(self.readable_line_length),
            menu::Item::action("Typewriter / focus mode")
                .with_icon(glyph::Focus)
                .checked(self.settings.focus_mode),
            menu::Item::action("Line numbers")
                .with_icon(glyph::ListOrdered)
                .checked(self.settings.line_numbers),
            menu::Item::Separator,
            menu::Item::submenu(
                "Print & export",
                vec![
                    menu::Item::action("Print note...").with_icon(glyph::Printer),
                    menu::Item::action("Print & export...").with_icon(glyph::Share),
                    menu::Item::action("Export to HTML...").with_icon(glyph::FileCode),
                    menu::Item::action("Export vault as static site...").with_icon(glyph::Globe),
                    menu::Item::action("Export to DOCX (pandoc)...").with_icon(glyph::FileText),
                    menu::Item::action("Export to ODT (pandoc)...").with_icon(glyph::FileText),
                    menu::Item::action("Export as plain text...").with_icon(glyph::FileText),
                    menu::Item::action("Copy as HTML").with_icon(glyph::Copy),
                    menu::Item::action("Copy as plain text").with_icon(glyph::Copy),
                ],
            )
            .with_icon(glyph::Share),
        ]
    }

    pub(super) fn handle_editor_menu(
        &mut self,
        path: &[usize],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Index map mirrors editor_menu_items (see its grouping).
        match path {
            [0, sub] => match sub {
                0 => self.toggle_backlinks_in_document(cx),
                1 => self.set_view_mode(crate::reading::ViewMode::Reading, cx),
                2 => self.set_view_mode(crate::reading::ViewMode::Blocks, cx),
                3 => self.set_view_mode(crate::reading::ViewMode::LivePreview, cx),
                4 => self.set_view_mode(crate::reading::ViewMode::Source, cx),
                _ => self.toggle_formatting_toolbar(cx),
            },
            [31, sub] => match sub {
                0 => self.create_drawing(cx),
                // The picker offers both Insert and New note per template.
                1 | 2 => self.open_template_picker(cx),
                3 => self.open_daily_note(cx),
                4 => self.period_nav(-1, cx),
                _ => self.period_nav(1, cx),
            },
            [18, sub] => {
                if let (Some(note), Some(kind)) = (self.active_note(), copy_path_kind(*sub)) {
                    self.copy_path_variant(note, kind, cx);
                }
            }
            [23, sub] => {
                let tab = match sub {
                    0 => RightTab::Backlinks,
                    1 => RightTab::Links,
                    2 => RightTab::Outline,
                    _ => RightTab::Properties,
                };
                self.show_in_right(tab, cx);
            }
            [41, sub] => match sub {
                0 => self.run_export(crate::export::ExportFormat::Print, cx),
                1 => self.open_export_dialog(cx),
                2 => self.run_export(crate::export::ExportFormat::Html, cx),
                3 => self.run_export(crate::export::ExportFormat::Site, cx),
                4 => self.run_export(crate::export::ExportFormat::Docx, cx),
                5 => self.run_export(crate::export::ExportFormat::Odt, cx),
                6 => self.run_export(crate::export::ExportFormat::Text, cx),
                7 => self.run_export(crate::export::ExportFormat::CopyHtml, cx),
                _ => self.run_export(crate::export::ExportFormat::CopyPlain, cx),
            },
            [index] => match index {
                2 => self.split_pane(crate::layout::SplitAxis::Right, cx),
                3 => self.split_pane(crate::layout::SplitAxis::Down, cx),
                4 => {
                    if let Some(note) = self.active_note() {
                        self.open_note_in_new_window(note, window, cx);
                    }
                }
                5 => self.focus_other_pane(cx),
                6 => self.close_pane(cx),
                8 => {
                    if let Some(note) = self.active_note() {
                        self.start_rename_note(note, cx);
                    }
                }
                9 => {
                    if let Some(note) = self.active_note() {
                        self.move_note_to_folder_picker(note, window, cx);
                    }
                }
                10 => {
                    if let Some(note) = self.active_note() {
                        self.toggle_bookmark(note, cx);
                    }
                }
                11 => {
                    if let Some(note) = self.active_note() {
                        self.merge_note_with_picker(note, window, cx);
                    }
                }
                12 => self.start_add_property(cx),
                13 => self.open_pdf_export(cx),
                15 => self.open_find(false, cx),
                16 => self.open_find(true, cx),
                19 => {
                    if let Some(note) = self.active_note() {
                        self.copy_markdown_to_clipboard(note, cx);
                    }
                }
                21 => {
                    if let Some(note) = self.active_note() {
                        self.open_version_history_for_note(note, cx);
                    }
                }
                22 => {
                    if let Some(note) = self.active_note() {
                        self.open_snapshot_browser(note, cx);
                    }
                }
                25 => {
                    if let Some(note) = self.active_note() {
                        self.open_note_in_default_app(note, cx);
                    }
                }
                26 => {
                    if let Some(note) = self.active_note() {
                        self.reveal_note_in_system_explorer(note, cx);
                    }
                }
                27 => {
                    self.left_open = true;
                    self.left_view = LeftView::Files;
                    if let Some(note) = self.active_note() {
                        self.reveal_note_in_tree(note);
                    }
                    self.persist_state(cx);
                    cx.notify();
                }
                29 => {
                    if let Some(note) = self.active_note() {
                        self.request_delete_note(note, cx);
                    }
                }
                33 => self.toggle_pin_active_tab(cx),
                34 => self.toggle_stacked_tabs(cx),
                35 => {
                    if let Some(note) = self.active_note() {
                        if let Some(id) = self.note_id(note) {
                            self.new_group_for_tab_id(id, cx);
                        }
                    }
                }
                37 => self.toggle_readable_line_length(cx),
                38 => self.toggle_focus_mode(cx),
                39 => self.toggle_line_numbers(cx),
                _ => {}
            },
            _ => {}
        }
    }

    pub(super) fn reveal_note_in_tree(&mut self, note: usize) {
        let mut folder = self.notes.get(note).and_then(|n| n.folder);
        while let Some(f) = folder {
            self.expanded.insert(f);
            folder = self.folders.get(f).and_then(|f| f.parent);
        }
        let rows = self.tree_rows();
        if let Some(index) = rows
            .iter()
            .position(|r| matches!(r.kind, TreeKind::Note(n) if n == note))
        {
            self.tree_cursor = index;
            self.file_list_scroll
                .scroll_to_item(index, gpui::ScrollStrategy::Nearest);
        }
    }

    pub(super) fn restore_persisted_state(
        &mut self,
        global: &crate::vault_config::GlobalState,
        vault_state: Option<&crate::vault_config::VaultState>,
        cx: &mut Context<Self>,
    ) {
        self.restoring_state = true;
        // App-level preferences come from the global state file.
        self.readable_line_length = global.readable_line_length;
        self.mermaid_viewer_bg =
            markdown::fence::mermaid::DiagramBackground::from_str(&global.mermaid_background);
        self.settings.editor_alignment = crate::settings::Choice::from_id(&global.editor_alignment);
        self.settings.focus_mode = global.focus_mode;
        self.settings.line_numbers = global.line_numbers;
        self.apply_editor_view_settings(cx);
        self.settings.vim_enabled = global.vim_enabled;
        self.apply_vim_to_editors(cx);
        self.settings.render_math = global.render_math;
        self.settings.fold_heading = global.fold_heading;
        self.settings.fold_indent = global.fold_indent;
        self.settings.show_indent_guides = global.show_indent_guides;
        <App as markdown::AppExt>::set_math_rendering(cx, global.render_math);
        self.settings.show_stats = global.show_stats;
        self.settings.search_show_context = global.search_show_context;
        self.settings.search_sort_title = global.search_sort_title;
        self.settings.local_ai_enabled = global.local_ai_enabled;
        self.settings.indent_use_tabs = global.indent_use_tabs;
        self.settings.indent_tab_width = global.indent_tab_width.clamp(1, 8);
        self.settings.auto_pair = global.auto_pair;
        self.settings.strict_line_breaks = global.strict_line_breaks;
        self.settings.page_preview_enabled = global.page_preview_enabled;
        self.settings.page_preview_require_ctrl = global.page_preview_require_ctrl;
        self.settings.page_preview_delay_ms =
            crate::link_intel::preview_delay_choice(global.page_preview_delay_ms);
        self.settings.backlinks_in_document = global.backlinks_in_document;
        self.settings.web_ctrl_click_viewer = global.web_ctrl_click_viewer;
        self.settings.link_previews_enabled = global.link_previews_enabled;
        self.settings.export_embed_images = global.export_embed_images;
        self.settings.export_include_title = global.export_include_title;
        self.settings.export_open_site = global.export_open_site;
        self.settings.publish_theme = crate::export::SiteTheme::from_id(&global.publish_theme);
        self.settings.publish_scope = crate::publish::PublishScope::from_id(&global.publish_scope);
        self.settings.publish_open_preview = global.publish_open_preview;
        <App as markdown::AppExt>::set_parse_options(
            cx,
            markdown::ParseOptions {
                strict_line_breaks: global.strict_line_breaks,
            },
        );
        self.apply_indent_settings(cx);
        self.settings.spellcheck_enabled = global.spellcheck_enabled;
        self.settings.spellcheck_dictionary =
            crate::spellcheck::DictionaryKind::from_id(&global.spellcheck_dictionary);
        self.settings.word_goal = global.word_goal;
        self.settings.date_format = global.date_format.clone();
        self.settings.time_format = global.time_format.clone();
        self.settings.datetime_format = global.datetime_format.clone();
        self.settings.emoji_picker_enabled = global.emoji_picker_enabled;
        self.settings.suggest_min_chars = global.suggest_min_chars.clamp(1, 8);
        self.settings.suggest_opacity = global.suggest_opacity.clamp(10, 100);
        self.settings.suggest_source_vault = global.suggest_source_vault;
        self.settings.suggest_source_dictionary = global.suggest_source_dictionary;
        self.settings.suggest_source_next_word = global.suggest_source_next_word;
        self.settings.suggest_source_spell = global.suggest_source_spell;
        self.settings.show_ribbon = global.show_ribbon;
        self.settings.show_tab_title_bar = global.show_tab_title_bar;
        self.settings.default_view = crate::settings::Choice::from_id(&global.default_view);
        self.settings.default_editing_mode =
            crate::settings::Choice::from_id(&global.default_editing_mode);
        self.settings.inline_title = global.inline_title;
        self.settings.properties_in_document =
            crate::settings::Choice::from_id(&global.properties_in_document);
        self.settings.show_editing_mode_status = global.show_editing_mode_status;
        self.settings.use_wikilinks = global.use_wikilinks;
        self.settings.link_path_style = crate::settings::Choice::from_id(&global.link_path_style);
        self.settings.notify_slow_startup = global.notify_slow_startup;
        self.settings.auto_update_check = global.auto_update_check;
        self.settings.update_source = crate::settings::Choice::from_id(&global.update_source);
        self.settings.update_custom_url = global.update_custom_url.clone();
        self.settings.update_frequency = crate::settings::Choice::from_id(&global.update_frequency);
        self.settings.update_last_checked = global.update_last_checked;
        self.settings.update_last_result = global.update_last_result.clone();
        self.settings.update_etag = global.update_etag.clone();
        self.settings.update_cached_feed = global.update_cached_feed.clone();
        self.update_custom_url_field.update(cx, |field, cx| {
            field.set_content(global.update_custom_url.clone(), cx)
        });
        self.settings.crash_reporting = global.crash_reporting;
        crate::diagnostics::set_crash_reporting(global.crash_reporting);
        self.settings.locale = crate::i18n::Locale::from_id(&global.locale);
        // Legacy global list seeds vaults that predate per-vault
        // plugin choices; the vault's own list (below) wins.
        self.settings.core_disabled =
            crate::builtin_plugins::sanitize_disabled(global.core_disabled.iter().cloned());
        self.settings.plugin_settings = std::collections::BTreeMap::new();
        self.settings.plugin_order = Vec::new();
        self.settings.canvas_snap_objects = global.canvas_snap_objects;
        self.settings.canvas_card_names =
            crate::settings::Choice::from_id(&global.canvas_card_names);
        self.settings.canvas_zoom_threshold = global.canvas_zoom_threshold.min(100);
        if !global.lan_device_name.trim().is_empty() {
            self.settings.lan_device_name = global.lan_device_name.clone();
        }
        let lan_device_name = self.settings.lan_device_name.clone();
        self.lan_device_name_field
            .update(cx, |field, cx| field.set_content(lan_device_name, cx));
        self.settings.ai = crate::ai::AiSettings {
            enabled: global.ai_enabled,
            endpoint: global.ai_endpoint.clone(),
            model: global.ai_model.clone(),
        };
        // Settings fields mirror the restored values (key field stays
        // empty: the key is never read back into the UI).
        let ai_endpoint = global.ai_endpoint.clone();
        self.ai_endpoint_field
            .update(cx, |field, cx| field.set_content(ai_endpoint, cx));
        let ai_model = global.ai_model.clone();
        self.ai_model_field
            .update(cx, |field, cx| field.set_content(ai_model, cx));
        // Writing settings fields mirror the restored values; setting
        // the settings first makes each field-change echo a no-op.
        let word_goal = if global.word_goal == 0 {
            String::new()
        } else {
            global.word_goal.to_string()
        };
        self.word_goal_field
            .update(cx, |field, cx| field.set_content(word_goal, cx));
        let date_format = global.date_format.clone();
        self.date_format_field
            .update(cx, |field, cx| field.set_content(date_format, cx));
        let time_format = global.time_format.clone();
        self.time_format_field
            .update(cx, |field, cx| field.set_content(time_format, cx));
        let datetime_format = global.datetime_format.clone();
        self.datetime_format_field
            .update(cx, |field, cx| field.set_content(datetime_format, cx));
        self.spellcheck = None;
        self.settings.glass_opacity = global.glass_opacity.clamp(0, 100);
        self.settings.corner_curve = theme::CornerCurve::from_id(&global.corner_curve);
        theme::corner::set_current(self.settings.corner_curve);
        self.settings.autosave_enabled = global.autosave_enabled;
        self.autosave.set_enabled(global.autosave_enabled);
        self.settings.git_integration_enabled = global.git_integration_enabled;
        self.settings.diff_view_mode = global.diff_view_mode.clone();
        self.settings.diff_show_commits = global.diff_show_commits;
        self.settings.diff_wrap = global.diff_wrap;
        self.settings.reduce_motion = global.reduce_motion;
        self.settings.use_system_accent = global.use_system_accent;
        self.settings.custom_icon = global.custom_icon.clone();
        self.settings.settings_in_window = global.settings_in_window;
        self.settings.window_frame = crate::settings::Choice::from_id(&global.window_frame);
        self.settings.whichkey_hints = global.whichkey_hints;
        <App as motion::AppExt>::set_reduced_motion(cx, global.reduce_motion);
        self.hotkey_overrides = crate::commands::clean_overrides(&global.hotkey_overrides);
        self.hotkey_profiles = crate::obsidian_import::clean_profiles(&global.hotkey_profiles);
        self.active_hotkey_profile = global.active_hotkey_profile.clone().filter(|name| {
            self.hotkey_profiles
                .iter()
                .any(|profile| &profile.name == name)
        });
        // Commander: migrate legacy ribbon pins when no Commander
        // state was saved yet, then clean against the registry.
        self.commander = global.commander.clone();
        if self.commander.is_empty() && !global.pinned_commands.is_empty() {
            self.commander.ribbon = crate::commands::clean_pinned(&global.pinned_commands);
        }
        self.commander.clean();
        self.formatting_toolbar = global.formatting_toolbar;
        self.custom_theme = global.custom_theme.clone();
        self.custom_theme.sanitize();
        self.saved_themes = global.saved_themes.clone();
        for saved in &mut self.saved_themes {
            saved.sanitize();
        }
        self.active_custom_theme = global.active_custom_theme.clone();
        self.active_user_theme = global.active_user_theme.clone();
        self.enabled_snippets = global.enabled_snippets.clone();
        // User themes + snippets for this vault (and global): scan
        // before the install below so the active file theme and
        // enabled snippets layer onto the restored palette, and
        // start watching the folders for live reload. An active
        // file theme re-applies from disk here, so edits made while
        // the app was closed take effect on launch.
        self.reload_style_catalog(cx, false);
        self.start_style_watcher(cx);
        // Fonts before the theme install below, so the palette is
        // stamped with the restored reading/mono faces and the
        // zoom adjustment lands with it. Legacy files migrate
        // from the custom-theme size (see `fonts_from_global`).
        self.fonts = Self::fonts_from_global(global);
        if let Some(active) = self.active_custom_theme.clone() {
            self.theme_name_field
                .update(cx, |field, cx| field.set_content(active, cx));
        }
        // Install (family + custom overrides + radius + font size)
        // without persisting: restore must not write state back
        // over the file it is still reading other fields from.
        let theme_name = global
            .theme_name
            .as_deref()
            .filter(|name| crate::themes::find_def(name).is_some())
            .map(str::to_string)
            .unwrap_or_else(|| self.theme_name.to_string());
        self.install_theme_inner(&theme_name, cx, false);
        self.sync_theme_pickers(cx);

        // PDF export settings
        if let Some(v) = global.pdf.theme.as_deref() {
            self.pdf_export.theme = match v {
                "default" => "default",
                "github" => "github",
                "academic" => "academic",
                "minimal" => "minimal",
                "compact" => "compact",
                "modern" => "modern",
                _ => self.pdf_export.theme,
            };
        }
        if let Some(v) = global.pdf.page_size.as_deref() {
            if let Some(ps) = crate::pdf_export::PageSize::ALL
                .into_iter()
                .find(|p| p.label() == v)
            {
                self.pdf_export.page_size = ps;
            }
        }
        if let Some(v) = global.pdf.orientation.as_deref() {
            if let Some(o) = crate::pdf_export::Orientation::ALL
                .into_iter()
                .find(|p| p.label() == v)
            {
                self.pdf_export.orientation = o;
            }
        }
        if let Some(v) = global.pdf.align.as_deref() {
            if let Some(a) = crate::pdf_export::Align::ALL
                .into_iter()
                .find(|p| p.label() == v)
            {
                self.pdf_export.align = a;
            }
        }
        self.pdf_export.toc = global.pdf.toc;
        if let Some(v) = &global.pdf.body_font {
            if !v.trim().is_empty() {
                self.pdf_export.body_font = v.clone();
            }
        }
        if let Some(v) = &global.pdf.code_font {
            if !v.trim().is_empty() {
                self.pdf_export.code_font = v.clone();
            }
        }
        if let Some(preset) = global
            .pdf
            .preset
            .as_deref()
            .and_then(crate::pdf_batch::Preset::from_label)
        {
            self.pdf_export.batch.preset = Some(preset);
        }
        if let Some(scope) = global
            .pdf
            .batch_scope
            .as_deref()
            .and_then(crate::pdf_batch::BatchScope::from_label)
        {
            self.pdf_export.batch.scope = scope;
        }
        if let Some(mode) = global
            .pdf
            .batch_mode
            .as_deref()
            .and_then(crate::pdf_batch::BatchMode::from_label)
        {
            self.pdf_export.batch.mode = mode;
        }
        if let Some(fl) = global
            .pdf
            .florilegium
            .as_deref()
            .and_then(crate::pdf_florilegium::FlorilegiumSettings::decode)
        {
            self.pdf_export.florilegium = fl;
        }
        if let Some(wm) = global
            .pdf
            .watermark
            .as_deref()
            .and_then(crate::pdf_watermark::WatermarkSettings::decode)
        {
            self.pdf_export.watermark = wm;
        }
        if let Some(pn) = global
            .pdf
            .page_numbers
            .as_deref()
            .and_then(crate::pdf_watermark::PageNumberSettings::decode)
        {
            self.pdf_export.page_numbers = pn;
        }
        if let Some(bg) = global
            .pdf
            .background
            .as_deref()
            .and_then(crate::pdf_watermark::BackgroundSettings::decode)
        {
            self.pdf_export.background = bg;
        }
        let wm_text = self.pdf_export.watermark.text.clone();
        self.pdf_export
            .watermark_text
            .update(cx, |f, cx| f.set_content(wm_text, cx));
        let pdf = &mut self.pdf_export;
        if let Some(v) = &global.pdf.font_size {
            pdf.font_size
                .update(cx, |f, cx| f.set_content(v.clone(), cx));
        }
        if let Some(v) = &global.pdf.line_height {
            pdf.line_height
                .update(cx, |f, cx| f.set_content(v.clone(), cx));
        }
        if let Some(v) = &global.pdf.margin_top {
            pdf.margin_top
                .update(cx, |f, cx| f.set_content(v.clone(), cx));
        }
        if let Some(v) = &global.pdf.margin_right {
            pdf.margin_right
                .update(cx, |f, cx| f.set_content(v.clone(), cx));
        }
        if let Some(v) = &global.pdf.margin_bottom {
            pdf.margin_bottom
                .update(cx, |f, cx| f.set_content(v.clone(), cx));
        }
        if let Some(v) = &global.pdf.margin_left {
            pdf.margin_left
                .update(cx, |f, cx| f.set_content(v.clone(), cx));
        }

        // Workspace + panel state come from this vault's own
        // `.mindvault/state.json` (already migrated from the legacy
        // global file on first open, same-vault only). Stored paths
        // are vault-relative; legacy absolute paths still resolve.
        let Some(state) = vault_state else {
            // No vault (or no vault state): MCP capabilities are off,
            // never carried over from a previously open vault.
            self.settings.mcp_enabled = false;
            self.settings.mcp_allow_write = false;
            self.settings.mcp_allow_destructive = false;
            self.settings.mcp_allow_admin = false;
            self.settings.mcp_token_hash = None;
            self.settings.mcp_token_shown = None;
            self.linter = crate::linter::LinterConfig::default();
            // No vault: its ignore list never carries over.
            self.spellcheck_ignored.clear();
            self.recent_files.clear();
            self.settings.git_auto_commit = crate::git::GitAutoCommitSettings::default();
            self.settings.sync = crate::sync::SyncSettings::default();
            self.settings.lan_sync_enabled = false;
            self.settings.confirm_before_delete = true;
            self.settings.delete_attachments = crate::settings::DeleteAttachments::default();
            self.settings.always_focus_new_tabs = true;
            self.settings.default_file_to_open = crate::settings::DefaultFileToOpen::default();
            self.settings.new_notes_location = crate::settings::NewNotesLocation::default();
            self.settings.new_notes_folder.clear();
            self.settings.canvas_folder.clear();
            self.settings.auto_update_links = true;
            self.graph_settings = crate::graph::GraphSettings::default();
            self.visual_settings = crate::visual::VisualSettings::default();
            self.explorer_sort = crate::explorer_ops::SortMode::default();
            self.explorer_mode = crate::explorer_ops::ExplorerMode::default();
            self.navigator_folder = None;
            self.explorer_manual_order.clear();
            self.show_unsupported_files = true;
            self.auto_reveal_active_file = false;
            self.excluded_files.clear();
            self.excluded_field
                .update(cx, |field, cx| field.set_content("", cx));
            self.restoring_state = false;
            self.persist_ready = true;
            self.split = None;
            self.split_editor = None;
            self.tab_state = crate::tab_state::PaneTabState::default();
            self.tab_group_editing = None;
            self.workspaces.clear();
            self.active_workspace = None;
            self.file_icons.clear();
            self.note_folds.clear();
            self.icon_target = None;
            self.terminal.open = false;
            // No vault state: plugin decisions never carry over from
            // a previously open vault.
            self.plugin_settings = crate::plugins::PluginVaultSettings::default();
            self.reload_plugins(cx);
            self.refresh_git_status(cx);
            if std::env::var("SHOT_PDF_FLORILEGIUM").as_deref() == Ok("off") {
                self.pdf_export.turn_off_decorations();
                self.pdf_export.tab = crate::pdf_export::PdfTab::Florilegium;
                self.open_pdf_export(cx);
            }
            // SHOT_PDF_WATERMARK=<preset-id|1> opens Export PDF on the
            // Watermark & Pages tab seeded for screenshots.
            if let Some(raw) = std::env::var_os("SHOT_PDF_WATERMARK") {
                if raw.to_str() == Some("off") {
                    self.pdf_export.turn_off_decorations();
                    self.pdf_export.page_numbers.enabled = false;
                    self.pdf_export.tab = crate::pdf_export::PdfTab::Watermark;
                    self.open_pdf_export(cx);
                    self.arm_git_auto_commit_timer(cx);
                    self.reset_sync_status();
                    self.sync_fields_from_settings(cx);
                    self.arm_sync_timers(cx);
                    return;
                }
                self.pdf_export.watermark.enabled = true;
                self.pdf_export.page_numbers.enabled = true;
                self.pdf_export.page_numbers.format =
                    crate::pdf_watermark::PageNumFormat::NumberOfTotal;
                if let Some(preset) = raw.to_str().and_then(|s| {
                    crate::pdf_watermark::BackgroundPreset::ALL
                        .into_iter()
                        .find(|p| p.id() == s)
                }) {
                    self.pdf_export.background.preset = preset;
                } else {
                    self.pdf_export.background.preset =
                        crate::pdf_watermark::BackgroundPreset::Lined;
                }
                self.pdf_export.tab = crate::pdf_export::PdfTab::Watermark;
                self.open_pdf_export(cx);
            }
            self.arm_git_auto_commit_timer(cx);
            self.reset_sync_status();
            self.arm_sync_timers(cx);
            // No vault: LAN sync stops, never carries over.
            self.sync_lan_sync_state(cx);
            return;
        };
        self.file_icons = state.file_icons.clone();
        crate::iconize::sanitize(&mut self.file_icons);
        self.note_folds = state.folds.clone();
        crate::folding::sanitize(&mut self.note_folds);
        self.icon_target = None;
        self.terminal.open = state.terminal_open;
        self.terminal.height = state.terminal_height.clamp(120.0, 720.0);
        self.workspaces = state
            .workspaces
            .iter()
            .map(|workspace| crate::layout::Workspace {
                name: workspace.name.clone(),
                layout: workspace.layout.clone().sanitized(),
            })
            .collect();
        self.active_workspace = state.active_workspace.clone();
        self.settings.mcp_enabled = state.mcp.enabled;
        self.settings.mcp_allow_write = state.mcp.allow_write;
        self.settings.mcp_allow_destructive = state.mcp.allow_destructive;
        self.settings.mcp_allow_admin = state.mcp.allow_admin;
        self.settings.mcp_token_hash = state.mcp.token_hash.clone();
        self.settings.mcp_token_shown = None;
        self.linter = state.linter.clone();
        self.linter.sanitize();
        self.spellcheck_ignored = crate::spellcheck::sanitize_ignored(&state.spellcheck_ignored);
        // Quick-switcher recents, resolved against the vault; capped
        // and deduplicated so a hand-edited state file cannot grow
        // the list without bound.
        self.recent_files = match self.vault_path.as_deref() {
            Some(vault) => {
                let mut recents: Vec<PathBuf> = Vec::new();
                for stored in &state.recent_files {
                    let path = crate::vault_config::resolve_stored_path(vault, stored);
                    if !recents.contains(&path) {
                        recents.push(path);
                    }
                    if recents.len() >= crate::switcher::MAX_RECENT_FILES {
                        break;
                    }
                }
                recents
            }
            None => Vec::new(),
        };
        self.settings.git_auto_commit = state.git_auto_commit.clone().sanitized();
        self.settings.sync = state.sync.clone().sanitized();
        self.settings.lan_sync_enabled = state.lan_sync_enabled;
        self.plugin_settings = state.plugins.clone();
        self.left_open = state.left_open;
        self.left_width = state.left_width.clamp(SIDEBAR_MIN, SIDEBAR_MAX);
        self.right_open = state.right_open;
        self.right_width = state.right_width.clamp(SIDEBAR_MIN, SIDEBAR_MAX);
        self.snap_sidebar_anims();
        self.explorer_sort = crate::explorer_ops::SortMode::from_id(state.explorer_sort.as_deref());
        self.explorer_mode =
            crate::explorer_ops::ExplorerMode::from_id(state.explorer_mode.as_deref());
        self.navigator_folder = None;
        self.explorer_manual_order = state.explorer_manual_order.clone();
        self.show_unsupported_files = state.show_unsupported_files;
        self.auto_reveal_active_file = state.auto_reveal_active_file;
        self.excluded_files = state.excluded_files.clone();
        let excluded_text = self.excluded_files.join(", ");
        self.excluded_field
            .update(cx, |field, cx| field.set_content(excluded_text, cx));
        self.attachments_folder = state.attachments_folder.clone();
        // The settings text field mirrors the vault-scoped value;
        // setting the setting first makes the field-change echo a no-op.
        let attachments_folder = state
            .attachments_folder
            .clone()
            .unwrap_or_else(|| crate::attachments::DEFAULT_FOLDER.to_string());
        self.settings.attachments_folder = attachments_folder.clone();
        self.attachments_field
            .update(cx, |field, cx| field.set_content(attachments_folder, cx));
        let drawings_folder = state
            .drawings_folder
            .clone()
            .unwrap_or_else(|| crate::excalidraw::DEFAULT_FOLDER.to_string());
        self.settings.drawings_folder = drawings_folder.clone();
        self.drawings_field
            .update(cx, |field, cx| field.set_content(drawings_folder, cx));
        // Files & links behaviour for this vault.
        self.settings.confirm_before_delete = state.confirm_before_delete;
        self.settings.delete_attachments =
            crate::settings::Choice::from_id(&state.delete_attachments);
        self.settings.always_focus_new_tabs = state.always_focus_new_tabs;
        self.settings.default_file_to_open =
            crate::settings::Choice::from_id(&state.default_file_to_open);
        self.settings.new_notes_location =
            crate::settings::Choice::from_id(&state.new_notes_location);
        self.settings.new_notes_folder = state.new_notes_folder.clone();
        let new_notes_folder = state.new_notes_folder.clone();
        self.new_notes_folder_field
            .update(cx, |field, cx| field.set_content(new_notes_folder, cx));
        self.settings.canvas_folder = state.canvas_folder.clone();
        let canvas_folder = state.canvas_folder.clone();
        self.canvas_folder_field
            .update(cx, |field, cx| field.set_content(canvas_folder, cx));
        self.settings.auto_update_links = state.auto_update_links;
        if let Some(disabled) = &state.core_disabled {
            self.settings.core_disabled =
                crate::builtin_plugins::sanitize_disabled(disabled.iter().cloned());
        }
        self.settings.plugin_settings =
            crate::builtin_plugins::sanitize_settings(&state.plugin_settings);
        self.settings.plugin_order = crate::builtin_plugins::sanitize_order(&state.plugin_order);
        // Ghost suggestions index this vault's notes and load its
        // learned rejections; skipped while the plugin is off.
        self.suggest_vault_loaded();
        // Templates folder + periodic config, same echo-safe pattern:
        // config first, then the fields that mirror it.
        self.templates_folder = state
            .templates_folder
            .clone()
            .unwrap_or_else(|| crate::templates::DEFAULT_FOLDER.to_string());
        let templates_folder = self.templates_folder.clone();
        self.templates_field
            .update(cx, |field, cx| field.set_content(templates_folder, cx));
        self.templater_allow_execution = state.templater_allow_execution;
        self.template_prompt = None;
        self.periodic = state.periodic.clone();
        self.graph_settings = state.graph.clone().sanitized();
        if let Some(graph) = &mut self.graph {
            graph.settings = self.graph_settings.clone();
        }
        self.visual_settings = state.visual.clone();
        self.sync_periodic_fields(cx);
        self.rebuild_period_template_comboboxes(cx);
        self.left_view = match state.left_view.as_deref() {
            Some("search") => LeftView::Search,
            Some("bookmarks") => LeftView::Bookmarks,
            Some("tags") => LeftView::Tags,
            Some("calendar") => LeftView::Calendar,
            Some("git") => LeftView::Git,
            Some("reports") => LeftView::Reports,
            Some("ai") => LeftView::Ai,
            _ => LeftView::Files,
        };
        self.right_tab = match state.right_tab.as_deref() {
            Some("backlinks") => RightTab::Backlinks,
            Some("links") => RightTab::Links,
            Some("related") => RightTab::Related,
            Some("properties") => RightTab::Properties,
            Some("tasks") => RightTab::Tasks,
            _ => RightTab::Outline,
        };

        if let Some(vault) = self.vault_path.clone() {
            let resolve = |stored: &str| crate::vault_config::resolve_stored_path(&vault, stored);
            let expanded: Vec<PathBuf> = state.expanded.iter().map(|p| resolve(p)).collect();
            self.expanded.clear();
            for (i, folder) in self.folders.iter().enumerate() {
                if folder
                    .path
                    .as_ref()
                    .is_some_and(|path| expanded.contains(path))
                {
                    self.expanded.insert(i);
                }
            }

            // Bookmarks++ store (legacy paths already migrated into
            // it by `load_vault_state`); the note-id set is derived.
            self.bookmarks = state.bookmarks.clone();
            self.bookmark_rename = None;
            self.sync_bookmarked_set();

            // Restore open tabs in order.
            if !state.open_tabs.is_empty() {
                self.tabs = Strip::new();
                self.clear_open(cx);
                self.dirty.clear();
                self.autosave.cancel_all();
                self.history.clear();
                self.history_at = 0;
                for tab_path in &state.open_tabs {
                    let resolved = resolve(tab_path);
                    if let Some((i, _)) = self
                        .notes
                        .iter()
                        .enumerate()
                        .find(|(_, n)| n.path.as_deref() == Some(resolved.as_path()))
                    {
                        self.ensure_open(i, cx);
                        if let Some(id) = self.note_id(i) {
                            self.tabs.open(id);
                        }
                    }
                }
            }

            if let Some(active) = state.active_note.as_deref().map(resolve) {
                if let Some((i, _)) = self
                    .notes
                    .iter()
                    .enumerate()
                    .find(|(_, n)| n.path.as_deref() == Some(active.as_path()))
                    && let Some(id) = self.note_id(i)
                {
                    self.tabs.open(id);
                    self.ensure_open(i, cx);
                    self.history.clear();
                    self.history.push(id);
                    self.history_at = 0;
                    self.pending_focus = Some(id);
                }
            } else if let Some(active) = self.active_note() {
                self.ensure_open(active, cx);
                self.pending_focus = self.active_note_id();
            }

            // Split panes + sidebars from the auto-saved layout,
            // when present; older state files restore via the
            // legacy open_tabs/active_note path above.
            if let Some(layout) = &state.layout {
                self.apply_layout(layout, cx);
            } else {
                self.split = None;
                self.split_editor = None;
                self.tab_state = crate::tab_state::PaneTabState::default();
            }
        }

        self.restoring_state = false;
        self.persist_ready = true;
        // Default file to open (Files & links): land on a fresh
        // tab, keeping the restored session's tabs behind it. The
        // untitled tab has no file, so it never persists into the
        // saved session.
        if self.settings.default_file_to_open == crate::settings::DefaultFileToOpen::NewTab {
            self.add_note(cx);
        }
        // Plugins load last: onload sees the restored vault, and any
        // settings data it writes persists through the normal path.
        self.reload_plugins(cx);
        self.refresh_git_status(cx);
        // Shot hook re-apply: vault restore lands after the startup
        // hook and would otherwise close/replace the seeded modal.
        if let Some(raw) = std::env::var_os("SHOT_PDF_FLORILEGIUM") {
            if raw.to_str() == Some("off") {
                self.pdf_export.turn_off_decorations();
                self.pdf_export.tab = crate::pdf_export::PdfTab::Florilegium;
                self.open_pdf_export(cx);
                self.arm_git_auto_commit_timer(cx);
                self.reset_sync_status();
                self.sync_fields_from_settings(cx);
                self.arm_sync_timers(cx);
                if self.left_view == LeftView::Git {
                    self.refresh_git_panel(cx);
                }
                return;
            }
            if let Some(fl) = raw
                .to_str()
                .and_then(crate::pdf_florilegium::FlorilegiumSettings::decode)
            {
                self.pdf_export.florilegium = fl;
            }
            self.pdf_export.florilegium.enabled = true;
            self.pdf_export.tab = crate::pdf_export::PdfTab::Florilegium;
            self.open_pdf_export(cx);
        }
        if std::env::var("SHOT_PDF_WATERMARK").as_deref() == Ok("off") {
            self.pdf_export.turn_off_decorations();
            self.pdf_export.page_numbers.enabled = false;
            self.pdf_export.tab = crate::pdf_export::PdfTab::Watermark;
            self.open_pdf_export(cx);
        }
        self.arm_git_auto_commit_timer(cx);
        self.reset_sync_status();
        self.sync_fields_from_settings(cx);
        self.arm_sync_timers(cx);
        // Serve this vault over LAN if it was enabled for it.
        self.sync_lan_sync_state(cx);
        if self.left_view == LeftView::Git {
            self.refresh_git_panel(cx);
        }
    }

    // ---- explorer upgrades (Wave 9) -----------------------------------

    pub(crate) fn explorer_sort(&self) -> crate::explorer_ops::SortMode {
        self.explorer_sort
    }

    pub(crate) fn show_unsupported_files(&self) -> bool {
        self.show_unsupported_files
    }

    pub(crate) fn auto_reveal_active_file(&self) -> bool {
        self.auto_reveal_active_file
    }

    pub(crate) fn excluded_field(&self) -> Entity<TextField> {
        self.excluded_field.clone()
    }

    pub(crate) fn set_explorer_sort(
        &mut self,
        mode: crate::explorer_ops::SortMode,
        cx: &mut Context<Self>,
    ) {
        if self.explorer_sort != mode {
            self.explorer_sort = mode;
            self.persist_state(cx);
            cx.notify();
        }
    }

    pub(crate) fn cycle_explorer_sort(&mut self, cx: &mut Context<Self>) {
        self.set_explorer_sort(self.explorer_sort.next(), cx);
    }

    pub(crate) fn explorer_mode(&self) -> crate::explorer_ops::ExplorerMode {
        self.explorer_mode
    }

    /// Switch explorer presentation; writes through immediately
    /// (per vault), like the sort mode.
    pub(crate) fn set_explorer_mode(
        &mut self,
        mode: crate::explorer_ops::ExplorerMode,
        cx: &mut Context<Self>,
    ) {
        if self.explorer_mode != mode {
            self.explorer_mode = mode;
            self.left_open = true;
            self.left_view = LeftView::Files;
            self.persist_state(cx);
            cx.notify();
        }
    }

    pub(crate) fn toggle_explorer_mode(&mut self, cx: &mut Context<Self>) {
        self.set_explorer_mode(self.explorer_mode.toggled(), cx);
    }

    pub(crate) fn toggle_show_unsupported_files(&mut self, cx: &mut Context<Self>) {
        self.show_unsupported_files = !self.show_unsupported_files;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn toggle_auto_reveal_active_file(&mut self, cx: &mut Context<Self>) {
        self.auto_reveal_active_file = !self.auto_reveal_active_file;
        if self.auto_reveal_active_file
            && let Some(note) = self.active_note()
        {
            self.reveal_note_in_tree(note);
        }
        self.persist_state(cx);
        cx.notify();
    }

    /// Adopt new excluded patterns: write through, purge the index,
    /// and debounce a rescan+index rebuild so files that stop being
    /// excluded come back without reopening the vault. Explorer and
    /// search filter live in the meantime, so exclusion itself is
    /// immediate.
    pub(super) fn set_excluded_files(&mut self, patterns: Vec<String>, cx: &mut Context<Self>) {
        self.excluded_files = patterns;
        self.index.set_excluded(self.excluded_files.clone());
        self.persist_state(cx);
        cx.notify();
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        self.excluded_rescan_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(600))
                .await;
            this.update(cx, |this, cx| {
                if this.vault_path.as_deref() == Some(vault.as_path()) {
                    this.rescan_missing_entries(&vault);
                    this.start_index_build(vault.clone(), cx);
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// Append explorer entries a fresh scan sees that memory does not
    /// (files un-excluded, or created while excluded). Append-only:
    /// existing note/folder indices — tabs, editors, selection — are
    /// never renumbered by a rescan.
    pub(super) fn rescan_missing_entries(&mut self, vault: &Path) {
        let Some((_, folders, notes, attachments, _)) = read_vault(vault, &self.excluded_files)
        else {
            return;
        };
        // Folders first, mapping scanned index -> live index by path.
        let mut folder_map: HashMap<usize, usize> = HashMap::new();
        for (scanned, folder) in folders.iter().enumerate() {
            if let Some(path) = &folder.path
                && let Some(live) = self
                    .folders
                    .iter()
                    .position(|f| f.path.as_deref() == Some(path.as_path()))
            {
                folder_map.insert(scanned, live);
            }
        }
        for (scanned, folder) in folders.into_iter().enumerate() {
            if folder_map.contains_key(&scanned) {
                continue;
            }
            let parent = folder
                .parent
                .and_then(|parent| folder_map.get(&parent).copied());
            folder_map.insert(scanned, self.folders.len());
            self.folders.push(Folder {
                name: folder.name,
                path: folder.path,
                parent,
            });
        }
        for mut note in notes {
            if note
                .path
                .as_ref()
                .is_some_and(|path| self.notes.iter().any(|n| n.path.as_ref() == Some(path)))
            {
                continue;
            }
            note.folder = note
                .folder
                .and_then(|folder| folder_map.get(&folder).copied());
            self.notes.push(note);
        }
        for mut attachment in attachments {
            if self.attachments.iter().any(|a| a.path == attachment.path) {
                continue;
            }
            attachment.folder = attachment
                .folder
                .and_then(|folder| folder_map.get(&folder).copied());
            self.attachments.push(attachment);
        }
    }

    /// The folder note for `folder` (`<Folder>.md`, else `index.md`,
    /// else `_index.md` inside it), if one exists.
    pub(super) fn folder_note(&self, folder: usize) -> Option<usize> {
        let name = &self.folders.get(folder)?.name;
        let titles: Vec<&str> = self
            .notes
            .iter()
            .filter(|note| note.folder == Some(folder))
            .map(|note| note.title.as_str())
            .collect();
        let title = crate::explorer_ops::folder_note_title(name, &titles)?;
        self.notes
            .iter()
            .position(|note| note.folder == Some(folder) && note.title == title)
    }

    /// Create (or open) the folder note: `<Folder>/<Folder>.md`.
    pub(super) fn create_folder_note(&mut self, folder: usize, cx: &mut Context<Self>) {
        if let Some(note) = self.folder_note(folder) {
            self.show(note, cx);
            return;
        }
        let Some(entry) = self.folders.get(folder) else {
            return;
        };
        let name = entry.name.clone();
        let Some(dir) = entry.path.clone() else {
            self.set_status(
                format!(
                    "\u{201c}{name}\u{201d} is not a folder on disk yet, so it cannot hold a folder note"
                ),
                true,
            );
            cx.notify();
            return;
        };
        let path = dir.join(crate::explorer_ops::folder_note_file_name(&name));
        if path.exists() {
            self.set_status(
                format!("\u{201c}{}\u{201d} already exists", path.display()),
                true,
            );
            cx.notify();
            return;
        }
        let source = format!("# {name}\n\n");
        let hash = crate::watcher::content_hash(source.as_bytes());
        self.own_writes.record_write(&path, hash);
        if !self.apply_save_result(&path, crate::save::atomic_write(&path, &source)) {
            cx.notify();
            return;
        }
        self.disk_hashes.insert(path.clone(), hash);
        let note = self.notes.len();
        self.notes.push(Note {
            id: NoteId::next(),
            title: name,
            source,
            frontmatter: None,
            folder: Some(folder),
            path: Some(path),
        });
        self.expanded.insert(folder);
        self.index_note_content(note);
        self.refresh_git_status(cx);
        self.show(note, cx);
    }

    /// Paths of the current multi-selection, in selection order.
    /// Pathless entries (unsaved notes, virtual folders) have no path
    /// to move/trash and are skipped by bulk file operations.
    pub(super) fn selected_paths(&self) -> Vec<PathBuf> {
        let Some(vault) = self.vault_path.as_deref() else {
            return Vec::new();
        };
        self.explorer_selected
            .iter()
            .filter(|key| !key.contains(':') || vault.join(key).exists())
            .map(|key| vault.join(key))
            .filter(|path| path.exists())
            .collect()
    }

    /// Bookmark every selected note (add-only; the menu says so).
    pub(super) fn bookmark_selected(&mut self, cx: &mut Context<Self>) {
        let paths = self.selected_paths();
        let mut added = 0usize;
        for note in &self.notes {
            if note.path.as_ref().is_some_and(|path| paths.contains(path))
                && self.bookmarked.insert(note.id)
            {
                added += 1;
            }
        }
        self.set_status(
            format!(
                "Bookmarked {added} note{}",
                if added == 1 { "" } else { "s" }
            ),
            false,
        );
        self.persist_state(cx);
        cx.notify();
    }

    /// Ask before trashing the whole multi-selection.
    pub(super) fn request_delete_selected(&mut self, cx: &mut Context<Self>) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            self.set_status("Nothing selected to delete".into(), true);
            cx.notify();
            return;
        }
        self.pending_delete = Some(PendingDelete {
            kind: PendingDeleteKind::Bulk,
            name: format!("{} selected items", paths.len()),
            path: None,
            bulk_paths: paths.clone(),
            attachments: self.orphan_attachments_for(&paths),
            delete_attachments: self.settings.delete_attachments
                != crate::settings::DeleteAttachments::Never,
        });
        if !self.settings.confirm_before_delete {
            self.confirm_delete(cx);
            return;
        }
        cx.notify();
    }

    /// Move the multi-selection into a folder chosen by picker
    /// (the drag-and-drop path calls `move_paths_to_dir` directly).
    pub(super) fn move_selected_to_folder_picker(&mut self, cx: &mut Context<Self>) {
        let sources = self.selected_paths();
        if sources.is_empty() {
            self.set_status("Nothing selected to move".into(), true);
            cx.notify();
            return;
        }
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Move selected to folder".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(dest_dir) = paths.into_iter().next() else {
                return;
            };
            this.update(cx, |this, cx| {
                this.move_paths_to_dir(sources, dest_dir, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Move one entry into a folder chosen by picker.
    pub(super) fn move_entry_to_folder_picker(&mut self, source: PathBuf, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Move to folder".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(dest_dir) = paths.into_iter().next() else {
                return;
            };
            this.update(cx, |this, cx| {
                this.move_paths_to_dir(vec![source], dest_dir, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Move files/folders into `dest_dir` (drag-and-drop and bulk
    /// move). Conflicts are reported and left in place, never
    /// overwritten; links to moved notes/attachments are rewritten
    /// via `link_rewrite`, including links inside a moved folder.
    pub(super) fn move_paths_to_dir(
        &mut self,
        sources: Vec<PathBuf>,
        dest_dir: PathBuf,
        cx: &mut Context<Self>,
    ) {
        if self.path_excluded(Some(&dest_dir)) {
            self.set_status(
                "That folder is excluded in this vault; moving files there would hide them".into(),
                true,
            );
            cx.notify();
            return;
        }
        let (planned, problems) =
            crate::explorer_ops::plan_moves(&sources, &dest_dir, |path| path.exists());
        if planned.is_empty() {
            self.set_status(
                if problems.is_empty() {
                    "Already in that folder; nothing moved".to_string()
                } else {
                    problems.join("; ")
                },
                !problems.is_empty(),
            );
            cx.notify();
            return;
        }

        self.execute_planned_moves(planned, problems, dest_dir, None, cx);
    }

    /// Execute planned moves/renames: dirty buffers commit first,
    /// links/embeds rewrite vault-wide, tabs/bookmarks/index/
    /// snapshots/manual-order/selection follow by prefix remap.
    /// `summary_override` replaces the "Moved N items to …" status
    /// (folder rename). Conflicts were filtered by the planner;
    /// failures here are reported, never overwritten.
    pub(super) fn execute_planned_moves(
        &mut self,
        planned: Vec<crate::explorer_ops::PlannedMove>,
        mut problems: Vec<String>,
        dest_dir: PathBuf,
        summary_override: Option<String>,
        cx: &mut Context<Self>,
    ) {
        // Every file that will move (for link rewriting + index),
        // gathered while the old paths still resolve. Known explorer
        // entries only: excluded files inside a moved folder keep
        // their links as-is, like the rest of the excluded world.
        let mut file_renames: Vec<(PathBuf, PathBuf)> = Vec::new();
        for plan in &planned {
            let mut collect = |old: &Path| {
                if old.starts_with(&plan.source)
                    && let Ok(rest) = old.strip_prefix(&plan.source)
                {
                    file_renames.push((old.to_path_buf(), plan.destination.join(rest)));
                }
            };
            for note in &self.notes {
                if let Some(path) = &note.path {
                    collect(path);
                }
            }
            for attachment in &self.attachments {
                collect(&attachment.path);
            }
        }
        file_renames.sort();
        file_renames.dedup();
        let mut candidates: Vec<PathBuf> = Vec::new();
        for (old, _) in &file_renames {
            for candidate in self.link_rewrite_candidates(old) {
                if !candidates.contains(&candidate) {
                    candidates.push(candidate);
                }
            }
        }
        // Commit dirty buffers under the sources before they move.
        let dirty_notes: Vec<usize> = self
            .notes
            .iter()
            .enumerate()
            .filter(|(_, note)| {
                note.path
                    .as_ref()
                    .is_some_and(|path| planned.iter().any(|plan| path.starts_with(&plan.source)))
            })
            .map(|(index, _)| index)
            .collect();
        for note in dirty_notes {
            self.commit(note, cx);
        }

        let mut moved_roots: Vec<(PathBuf, PathBuf)> = Vec::new();
        for plan in &planned {
            self.own_writes.record_rename(
                &plan.source,
                &plan.destination,
                self.disk_hashes.get(&plan.source).copied(),
            );
            let renamed = std::fs::rename(&plan.source, &plan.destination).or_else(|_| {
                // Cross-device fallback for files; folders on another
                // device are reported, not half-copied.
                if plan.source.is_file() {
                    std::fs::copy(&plan.source, &plan.destination)
                        .and_then(|_| std::fs::remove_file(&plan.source))
                } else {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::CrossesDevices,
                        "folder is on another device",
                    ))
                }
            });
            match renamed {
                Ok(()) => moved_roots.push((plan.source.clone(), plan.destination.clone())),
                Err(error) => problems.push(format!(
                    "Could not move \u{201c}{}\u{201d}: {error}",
                    plan.source
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default()
                )),
            }
        }
        if moved_roots.is_empty() {
            self.set_status(problems.join("; "), true);
            cx.notify();
            return;
        }
        let moved_files: Vec<(PathBuf, PathBuf)> = file_renames
            .into_iter()
            .filter(|(old, _)| moved_roots.iter().any(|(root, _)| old.starts_with(root)))
            .collect();

        // Remap in-memory paths by prefix; parent links follow the
        // destination folder for the moved roots.
        let remap = |path: &Path| -> Option<PathBuf> {
            moved_roots
                .iter()
                .filter(|(old, _)| path.starts_with(old))
                .max_by_key(|(old, _)| old.components().count())
                .and_then(|(old, new)| path.strip_prefix(old).ok().map(|rest| new.join(rest)))
        };
        let dest_folder = self
            .folders
            .iter()
            .position(|folder| folder.path.as_deref() == Some(dest_dir.as_path()));
        for folder in &mut self.folders {
            if let Some(path) = folder.path.clone()
                && let Some(new_path) = remap(&path)
            {
                let is_root = moved_roots.iter().any(|(old, _)| *old == path);
                if is_root && let Some(name) = new_path.file_name() {
                    folder.name = name.to_string_lossy().into_owned();
                }
                folder.path = Some(new_path);
                if is_root {
                    folder.parent = dest_folder;
                }
            }
        }
        let mut moved_notes: Vec<usize> = Vec::new();
        for (index, note) in self.notes.iter_mut().enumerate() {
            if let Some(path) = note.path.clone()
                && let Some(new_path) = remap(&path)
            {
                note.path = Some(new_path);
                moved_notes.push(index);
            }
        }
        for note in &moved_notes {
            let path = self.notes[*note].path.clone();
            if let Some(path) = path {
                self.notes[*note].folder = self.folder_for_path(&path);
                self.missing.remove(note);
                self.refresh_editor_base(*note, cx);
            }
        }
        for attachment in &mut self.attachments {
            if let Some(new_path) = remap(&attachment.path) {
                let is_root = moved_roots.iter().any(|(old, _)| *old == attachment.path);
                if is_root && let Some(name) = new_path.file_name() {
                    attachment.name = name.to_string_lossy().into_owned();
                }
                attachment.path = new_path;
                if is_root {
                    attachment.folder = dest_folder;
                }
            }
        }
        if let Some(preview) = self.attachment_preview.clone()
            && let Some(new_path) = remap(&preview)
        {
            if let Some(pane) = &mut self.media_pane
                && pane.path == preview
            {
                pane.path = new_path.clone();
            }
            self.attachment_preview = Some(new_path);
        }
        self.disk_hashes = std::mem::take(&mut self.disk_hashes)
            .into_iter()
            .map(|(path, hash)| (remap(&path).unwrap_or(path), hash))
            .collect();
        for (old, new) in &moved_files {
            self.index_rename_path(old, new);
            self.move_note_snapshots(old, new);
        }
        for (old, new) in &moved_roots {
            self.folds_renamed(old, new);
            self.icon_renamed(old, new);
            self.bookmarks_rewritten(old, new);
        }
        // Manual order + selection keys follow the move.
        if let Some(vault) = self.vault_path.clone() {
            let remap_key = |key: &str| -> String {
                let path = vault.join(key);
                remap(&path)
                    .and_then(|new| crate::explorer_ops::rel_key(&vault, &new))
                    .unwrap_or_else(|| key.to_string())
            };
            self.explorer_manual_order = self
                .explorer_manual_order
                .iter()
                .map(|key| remap_key(key))
                .collect();
            self.explorer_selected = self
                .explorer_selected
                .iter()
                .map(|key| remap_key(key))
                .collect();
            self.explorer_anchor = self.explorer_anchor.as_deref().map(remap_key);
        }
        if let Some(folder) = dest_folder {
            self.expanded.insert(folder);
        }
        self.rewrite_links_for_moves(candidates, &moved_roots, &moved_files, cx);
        let summary = summary_override.unwrap_or_else(|| {
            format!(
                "Moved {} item{} to \u{201c}{}\u{201d}",
                moved_roots.len(),
                if moved_roots.len() == 1 { "" } else { "s" },
                dest_dir
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| dest_dir.display().to_string())
            )
        });
        // Link rewriting may have set its own status; only replace it
        // when there are move problems to report alongside.
        if !problems.is_empty() {
            self.set_status(format!("{summary}; {}", problems.join("; ")), true);
        } else {
            self.set_status(summary, false);
        }
        self.schedule_recovery_sync(cx);
        self.refresh_git_status(cx);
        self.persist_state(cx);
        for (old, new) in moved_files {
            self.broadcast_shared_change(
                crate::watcher::VaultChange {
                    path: new,
                    kind: crate::watcher::ChangeKind::Renamed { from: old },
                },
                cx,
            );
        }
        cx.notify();
    }

    /// A drag from the explorer landed on a row: onto a folder moves
    /// the dragged entries into it; onto a file in manual sort (same
    /// folder, same group, single entry) reorders before it; onto a
    /// file otherwise moves into that file's folder.
    pub(super) fn explorer_drop(
        &mut self,
        target: TreeKind,
        sources: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        if sources.is_empty() {
            return;
        }
        match target {
            TreeKind::Folder(folder) => {
                let Some(dest) = self.folders.get(folder).and_then(|f| f.path.clone()) else {
                    self.set_status(
                        "That folder is not on disk yet, so files cannot be moved into it".into(),
                        true,
                    );
                    cx.notify();
                    return;
                };
                self.move_paths_to_dir(sources, dest, cx);
            }
            TreeKind::Note(_) | TreeKind::Attachment(_) => {
                let target_path = match target {
                    TreeKind::Note(note) => self.note_path(note),
                    TreeKind::Attachment(index) => {
                        self.attachments.get(index).map(|a| a.path.clone())
                    }
                    TreeKind::Folder(_) => None,
                };
                let Some(target_path) = target_path else {
                    return;
                };
                if self.explorer_sort == crate::explorer_ops::SortMode::Manual
                    && sources.len() == 1
                    && sources[0].parent() == target_path.parent()
                    && sources[0] != target_path
                {
                    let source_kind = if let Some(note) = self.note_index_for_path(&sources[0]) {
                        Some(TreeKind::Note(note))
                    } else if let Some(index) =
                        self.attachments.iter().position(|a| a.path == sources[0])
                    {
                        Some(TreeKind::Attachment(index))
                    } else if let Some(folder) = self
                        .folders
                        .iter()
                        .position(|f| f.path.as_deref() == Some(sources[0].as_path()))
                    {
                        Some(TreeKind::Folder(folder))
                    } else {
                        None
                    };
                    if let Some(source_kind) = source_kind
                        && std::mem::discriminant(&source_kind) == std::mem::discriminant(&target)
                    {
                        let before = self.entry_key(target);
                        self.manual_reorder_entry(source_kind, &before, cx);
                        return;
                    }
                }
                if let Some(dest) = target_path.parent().map(Path::to_path_buf) {
                    self.move_paths_to_dir(sources, dest, cx);
                }
            }
        }
    }

    /// Files dragged in from outside the app onto an explorer row:
    /// copy them into that folder (a file row means its folder), the
    /// way Obsidian imports a drop. Copies, never moves — the
    /// originals stay where the file manager had them.
    pub(super) fn explorer_drop_external(
        &mut self,
        target: TreeKind,
        paths: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let dest = match target {
            TreeKind::Folder(folder) => self.folders.get(folder).and_then(|f| f.path.clone()),
            TreeKind::Note(note) => self
                .note_path(note)
                .and_then(|path| path.parent().map(Path::to_path_buf)),
            TreeKind::Attachment(index) => self
                .attachments
                .get(index)
                .and_then(|a| a.path.parent().map(Path::to_path_buf)),
        };
        match dest {
            Some(dest) => self.copy_external_to_dir(paths, dest, cx),
            None => {
                self.set_status(
                    "That folder is not on disk yet, so files cannot be copied into it".into(),
                    true,
                );
                cx.notify();
            }
        }
    }

    /// Copy external files into `dest_dir` (uniquified, size-capped —
    /// the attachment store's rules). Folders are reported, not
    /// recursed into: a dropped folder tree is an import, and the
    /// import wizard is the tool for that. The vault watcher lists
    /// the copies; the status line says what landed.
    pub(super) fn copy_external_to_dir(
        &mut self,
        paths: Vec<PathBuf>,
        dest_dir: PathBuf,
        cx: &mut Context<Self>,
    ) {
        if self.path_excluded(Some(&dest_dir)) {
            self.set_status(
                "That folder is excluded in this vault; copying files there would hide them".into(),
                true,
            );
            cx.notify();
            return;
        }
        let mut copied = 0usize;
        let mut problems: Vec<String> = Vec::new();
        for path in &paths {
            if path.is_dir() {
                problems.push(format!(
                    "{} is a folder — use the import wizard for folder trees",
                    path.file_name().and_then(|n| n.to_str()).unwrap_or("that")
                ));
                continue;
            }
            if path.parent() == Some(dest_dir.as_path()) {
                continue;
            }
            match crate::attachments::store_file(&dest_dir, path) {
                Ok(_) => copied += 1,
                Err(error) => problems.push(format!(
                    "{}: {error}",
                    path.file_name().and_then(|n| n.to_str()).unwrap_or("file")
                )),
            }
        }
        let folder = dest_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("vault")
            .to_string();
        self.set_status(
            if copied > 0 && problems.is_empty() {
                format!(
                    "Copied {copied} file{} into {folder}",
                    if copied == 1 { "" } else { "s" }
                )
            } else if copied > 0 {
                format!("Copied {copied} into {folder}; {}", problems.join("; "))
            } else if problems.is_empty() {
                "Already in that folder; nothing copied".to_string()
            } else {
                problems.join("; ")
            },
            copied == 0 && !problems.is_empty(),
        );
        cx.notify();
    }

    /// Sibling keys of an entry (same parent, same explorer group),
    /// in current visible order — the manual-order neighbourhood.
    pub(super) fn sibling_keys(&self, kind: TreeKind) -> Vec<String> {
        let parent = match kind {
            TreeKind::Folder(folder) => self.folders.get(folder).and_then(|f| f.parent),
            TreeKind::Note(note) => self.notes.get(note).and_then(|n| n.folder),
            TreeKind::Attachment(index) => self.attachments.get(index).and_then(|a| a.folder),
        };
        self.tree_rows()
            .iter()
            .filter(|row| {
                let row_parent = match row.kind {
                    TreeKind::Folder(folder) => self.folders.get(folder).and_then(|f| f.parent),
                    TreeKind::Note(note) => self.notes.get(note).and_then(|n| n.folder),
                    TreeKind::Attachment(index) => {
                        self.attachments.get(index).and_then(|a| a.folder)
                    }
                };
                row_parent == parent
                    && std::mem::discriminant(&row.kind) == std::mem::discriminant(&kind)
            })
            .map(|row| self.entry_key(row.kind))
            .collect()
    }

    /// Manual-order step for one entry (context menu), switching to
    /// manual sort so the result is what the user sees.
    pub(super) fn manual_step_entry(&mut self, kind: TreeKind, down: bool, cx: &mut Context<Self>) {
        let siblings = self.sibling_keys(kind);
        let key = self.entry_key(kind);
        self.explorer_manual_order =
            crate::explorer_ops::manual_step(&self.explorer_manual_order, &siblings, &key, down);
        self.explorer_sort = crate::explorer_ops::SortMode::Manual;
        self.persist_state(cx);
        cx.notify();
    }

    /// Manual-order drag: `key` lands immediately before `before_key`
    /// among its siblings, switching to manual sort.
    pub(super) fn manual_reorder_entry(
        &mut self,
        kind: TreeKind,
        before_key: &str,
        cx: &mut Context<Self>,
    ) {
        let siblings = self.sibling_keys(kind);
        let key = self.entry_key(kind);
        self.explorer_manual_order = crate::explorer_ops::manual_reorder(
            &self.explorer_manual_order,
            &siblings,
            &key,
            Some(before_key),
        );
        self.explorer_sort = crate::explorer_ops::SortMode::Manual;
        self.persist_state(cx);
        cx.notify();
    }

    /// The Wave 9 rows appended to an explorer menu, in order. The
    /// handler resolves `index - base_len` through this same list.
    pub(super) fn explorer_menu_extras(&self, key: ExplorerMenu) -> Vec<ExplorerExtra> {
        let mut extras = Vec::new();
        match key {
            ExplorerMenu::Folder(_) => {
                extras.push(ExplorerExtra::FolderNote);
                extras.push(ExplorerExtra::MoveEntryTo);
            }
            ExplorerMenu::Attachment(_) => {
                extras.push(ExplorerExtra::MoveEntryTo);
                extras.push(ExplorerExtra::DeleteEntry);
            }
            ExplorerMenu::Note(_) => {}
        }
        let entry_key = self.entry_key(match key {
            ExplorerMenu::Folder(folder) => TreeKind::Folder(folder),
            ExplorerMenu::Note(note) => TreeKind::Note(note),
            ExplorerMenu::Attachment(index) => TreeKind::Attachment(index),
        });
        if self.explorer_selected.len() > 1 && self.explorer_selected.contains(&entry_key) {
            extras.push(ExplorerExtra::BookmarkSelected);
            extras.push(ExplorerExtra::MoveSelectedTo);
            extras.push(ExplorerExtra::DeleteSelected);
        }
        extras.push(ExplorerExtra::ManualUp);
        extras.push(ExplorerExtra::ManualDown);
        extras
    }

    pub(super) fn explorer_menu_items(&self, key: ExplorerMenu) -> Vec<menu::Item> {
        let mut items = match key {
            ExplorerMenu::Note(_note) => {
                vec![
                    menu::Item::action("Open in new tab").with_icon(glyph::Plus),
                    menu::Item::action("Open to the right").with_icon(glyph::PanelRight),
                    menu::Item::action("Open in new window").with_icon(glyph::ExternalLink),
                    menu::Item::Separator,
                    menu::Item::action("New drawing").with_icon(glyph::Pencil),
                    menu::Item::Separator,
                    menu::Item::action("Make a copy").with_icon(glyph::CopyPlus),
                    menu::Item::action("Move file to...").with_icon(glyph::FolderInput),
                    menu::Item::action("Bookmark")
                        .with_icon(glyph::Bookmark)
                        .checked(
                            self.note_id(_note)
                                .is_some_and(|id| self.bookmarked.contains(&id)),
                        ),
                    menu::Item::action("Merge entire file with...").with_icon(glyph::Merge),
                    menu::Item::action("Copy markdown to clipboard").with_icon(glyph::Copy),
                    menu::Item::Separator,
                    copy_path_submenu(
                        self.notes
                            .get(_note)
                            .and_then(|n| n.path.as_ref())
                            .is_some(),
                    ),
                    menu::Item::action("Open version history").with_icon(glyph::Clock),
                    menu::Item::action("File recovery (snapshots)...").with_icon(glyph::RotateCcw),
                    menu::Item::Separator,
                    menu::Item::action("Open in default app").with_icon(glyph::AppWindow),
                    menu::Item::action("Show in system explorer").with_icon(glyph::FolderOpen),
                    menu::Item::Separator,
                    menu::Item::action("Rename...").with_icon(glyph::Pencil),
                    menu::Item::action("Delete")
                        .with_icon(glyph::Trash)
                        .danger(),
                    menu::Item::Separator,
                    menu::Item::action("Set icon...").with_icon(glyph::Sparkles),
                    menu::Item::action("Remove icon")
                        .with_icon(glyph::X)
                        .disabled(
                            !self.has_own_icon(
                                self.notes.get(_note).and_then(|n| n.path.as_deref()),
                            ),
                        ),
                    menu::Item::Separator,
                    // Exports grouped under one submenu row (MD
                    // 2026-12-22) so the file menu itself stays
                    // short enough to take its natural height.
                    menu::Item::submenu(
                        "Export",
                        vec![
                            menu::Item::action("Print note...").with_icon(glyph::Printer),
                            menu::Item::action("Print & export...").with_icon(glyph::Share),
                            menu::Item::action("Export to HTML...").with_icon(glyph::FileCode),
                            menu::Item::action("Export to PDF...").with_icon(glyph::FileDown),
                            menu::Item::action("Export to DOCX (pandoc)...")
                                .with_icon(glyph::FileText),
                            menu::Item::action("Export to ODT (pandoc)...")
                                .with_icon(glyph::FileText),
                            menu::Item::action("Export as plain text...")
                                .with_icon(glyph::FileText),
                            menu::Item::action("Copy as HTML").with_icon(glyph::Copy),
                            menu::Item::action("Copy as plain text").with_icon(glyph::Copy),
                        ],
                    )
                    .with_icon(glyph::Share),
                ]
            }
            ExplorerMenu::Attachment(index) => {
                let is_image = self
                    .attachments
                    .get(index)
                    .is_some_and(|a| a.kind == crate::attachments::Kind::Image);
                let is_canvas = self
                    .attachments
                    .get(index)
                    .is_some_and(|a| a.kind == crate::attachments::Kind::Canvas);
                let is_base = self
                    .attachments
                    .get(index)
                    .is_some_and(|a| a.kind == crate::attachments::Kind::Base);
                let is_todo = self
                    .attachments
                    .get(index)
                    .is_some_and(|a| a.kind == crate::attachments::Kind::Todo);
                let mut items = Vec::new();
                if is_image {
                    items.push(menu::Item::action("Preview").with_icon(glyph::Image));
                }
                if is_canvas {
                    items.push(menu::Item::action("Open canvas").with_icon(glyph::SquareDashed));
                }
                if is_base {
                    items.push(menu::Item::action("Open base").with_icon(glyph::Table));
                }
                if is_todo {
                    items.push(menu::Item::action("Open todo board").with_icon(glyph::ListTodo));
                }
                items.push(menu::Item::action("Open in default app").with_icon(glyph::AppWindow));
                items.push(menu::Item::Separator);
                items.push(menu::Item::action("Copy markdown link").with_icon(glyph::Link2));
                items.push(copy_path_submenu(true));
                items.push(
                    menu::Item::action("Show in system explorer").with_icon(glyph::FolderOpen),
                );
                items.push(
                    menu::Item::action("Bookmark")
                        .with_icon(glyph::Bookmark)
                        .checked(self.attachments.get(index).is_some_and(|a| {
                            self.bookmarks
                                .contains_file(&self.bookmark_rel_path(&a.path))
                        })),
                );
                items.push(menu::Item::Separator);
                items.push(menu::Item::action("Set icon...").with_icon(glyph::Sparkles));
                items.push(
                    menu::Item::action("Remove icon")
                        .with_icon(glyph::X)
                        .disabled(
                            !self.has_own_icon(
                                self.attachments.get(index).map(|a| a.path.as_path()),
                            ),
                        ),
                );
                items
            }
            ExplorerMenu::Folder(folder) => {
                let expanded = self.expanded.contains(&folder);
                let mut items = vec![
                    menu::Item::action(if expanded { "Collapse" } else { "Expand" }).with_icon(
                        if expanded {
                            glyph::ChevronDown
                        } else {
                            glyph::ChevronRight
                        },
                    ),
                ];
                if self
                    .folders
                    .get(folder)
                    .and_then(|f| f.path.as_ref())
                    .is_some()
                {
                    items.push(menu::Item::Separator);
                    items.push(
                        menu::Item::action("Reveal in file manager").with_icon(glyph::FolderOpen),
                    );
                    items.push(copy_path_submenu(true));
                    items.push(
                        menu::Item::action("Bookmark folder")
                            .with_icon(glyph::Bookmark)
                            .checked(
                                self.folders
                                    .get(folder)
                                    .and_then(|f| f.path.as_ref())
                                    .is_some_and(|path| {
                                        self.bookmarks
                                            .contains_folder(&self.bookmark_rel_path(path))
                                    }),
                            ),
                    );
                }
                items.push(menu::Item::Separator);
                items.push(menu::Item::action("New note").with_icon(glyph::FilePlus));
                items.push(menu::Item::action("New folder").with_icon(glyph::FolderPlus));
                items.push(menu::Item::action("New canvas").with_icon(glyph::SquareDashed));
                items.push(menu::Item::action("New base").with_icon(glyph::Table));
                items.push(menu::Item::action("New todo board").with_icon(glyph::ListTodo));
                items.push(menu::Item::Separator);
                items.push(menu::Item::action("Open vault...").with_icon(glyph::Folder));
                items.push(menu::Item::Separator);
                items.push(crate::commands::menu_keystroke(
                    menu::Item::action("Rename...").with_icon(glyph::Pencil),
                    "rename-folder",
                    &self.hotkey_overrides,
                ));
                items.push(
                    menu::Item::action("Delete")
                        .with_icon(glyph::Trash)
                        .danger(),
                );
                items.push(menu::Item::Separator);
                items.push(menu::Item::action("Set icon...").with_icon(glyph::Sparkles));
                items.push(
                    menu::Item::action("Remove icon")
                        .with_icon(glyph::X)
                        .disabled(!self.has_own_icon(
                            self.folders.get(folder).and_then(|f| f.path.as_deref()),
                        )),
                );
                items
            }
        };
        let extras = self.explorer_menu_extras(key);
        if !extras.is_empty() {
            items.push(menu::Item::Separator);
            for extra in extras {
                items.push(match extra {
                    ExplorerExtra::FolderNote => {
                        let exists = match key {
                            ExplorerMenu::Folder(folder) => self.folder_note(folder).is_some(),
                            ExplorerMenu::Note(_) | ExplorerMenu::Attachment(_) => false,
                        };
                        menu::Item::action(if exists {
                            "Open folder note"
                        } else {
                            "Create folder note"
                        })
                        .with_icon(glyph::FileText)
                    }
                    ExplorerExtra::MoveEntryTo => {
                        menu::Item::action("Move to folder...").with_icon(glyph::FolderInput)
                    }
                    ExplorerExtra::DeleteEntry => menu::Item::action("Delete")
                        .with_icon(glyph::Trash)
                        .danger(),
                    ExplorerExtra::BookmarkSelected => menu::Item::action(format!(
                        "Bookmark {} selected notes",
                        self.explorer_selected.len()
                    ))
                    .with_icon(glyph::Bookmark),
                    ExplorerExtra::MoveSelectedTo => menu::Item::action(format!(
                        "Move {} selected to...",
                        self.explorer_selected.len()
                    ))
                    .with_icon(glyph::FolderInput),
                    ExplorerExtra::DeleteSelected => menu::Item::action(format!(
                        "Delete {} selected",
                        self.explorer_selected.len()
                    ))
                    .with_icon(glyph::Trash)
                    .danger(),
                    ExplorerExtra::ManualUp => {
                        menu::Item::action("Move up in manual order").with_icon(glyph::ChevronUp)
                    }
                    ExplorerExtra::ManualDown => menu::Item::action("Move down in manual order")
                        .with_icon(glyph::ChevronDown),
                });
            }
        }
        items
    }

    pub(super) fn handle_explorer_menu(
        &mut self,
        key: ExplorerMenu,
        path: &[usize],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(&index) = path.first() else {
            return;
        };
        // Export submenu (note row 25): the second path element
        // picks the format; exports act on this note, not the
        // active tab.
        if let (ExplorerMenu::Note(note), Some(&sub)) = (key, path.get(1))
            && index == 25
        {
            match sub {
                0 => self.run_export_for(Some(note), crate::export::ExportFormat::Print, cx),
                1 => self.open_export_dialog(cx),
                2 => self.run_export_for(Some(note), crate::export::ExportFormat::Html, cx),
                3 => {
                    self.show(note, cx);
                    self.open_pdf_export(cx);
                }
                4 => self.run_export_for(Some(note), crate::export::ExportFormat::Docx, cx),
                5 => self.run_export_for(Some(note), crate::export::ExportFormat::Odt, cx),
                6 => self.run_export_for(Some(note), crate::export::ExportFormat::Text, cx),
                7 => self.run_export_for(Some(note), crate::export::ExportFormat::CopyHtml, cx),
                _ => self.run_export_for(Some(note), crate::export::ExportFormat::CopyPlain, cx),
            }
            return;
        }
        // Copy path submenu (reference #18): the second path
        // element picks the spelling, for every entry kind.
        if let Some(&sub) = path.get(1) {
            let copy_row = match key {
                ExplorerMenu::Note(_) => Some(12),
                ExplorerMenu::Attachment(attachment) => self.attachments.get(attachment).map(|a| {
                    usize::from(matches!(
                        a.kind,
                        crate::attachments::Kind::Image
                            | crate::attachments::Kind::Canvas
                            | crate::attachments::Kind::Base
                    )) + 3
                }),
                ExplorerMenu::Folder(folder) => self
                    .folders
                    .get(folder)
                    .and_then(|f| f.path.as_ref())
                    .map(|_| 3),
            };
            if copy_row == Some(index)
                && let Some(kind) = copy_path_kind(sub)
            {
                let entry_path = match key {
                    ExplorerMenu::Note(note) => self.note_path(note),
                    ExplorerMenu::Attachment(attachment) => {
                        self.attachments.get(attachment).map(|a| a.path.clone())
                    }
                    ExplorerMenu::Folder(folder) => {
                        self.folders.get(folder).and_then(|f| f.path.clone())
                    }
                };
                match entry_path {
                    Some(entry_path) => self.copy_path_text(kind, &entry_path, cx),
                    None => self.show_notice("Save the note first — it has no path yet", cx),
                }
            }
            return;
        }
        // Wave 9 rows live after a separator past the classic rows.
        let extras = self.explorer_menu_extras(key);
        let base_len = self
            .explorer_menu_items(key)
            .len()
            .saturating_sub(extras.len() + 1);
        if index > base_len
            && let Some(extra) = extras.get(index - base_len - 1).copied()
        {
            let kind = match key {
                ExplorerMenu::Folder(folder) => TreeKind::Folder(folder),
                ExplorerMenu::Note(note) => TreeKind::Note(note),
                ExplorerMenu::Attachment(index) => TreeKind::Attachment(index),
            };
            match extra {
                ExplorerExtra::FolderNote => {
                    if let ExplorerMenu::Folder(folder) = key {
                        self.create_folder_note(folder, cx);
                    }
                }
                ExplorerExtra::MoveEntryTo => {
                    let entry_path = match kind {
                        TreeKind::Folder(folder) => {
                            self.folders.get(folder).and_then(|f| f.path.clone())
                        }
                        TreeKind::Note(note) => self.note_path(note),
                        TreeKind::Attachment(index) => {
                            self.attachments.get(index).map(|a| a.path.clone())
                        }
                    };
                    if let Some(entry_path) = entry_path {
                        self.move_entry_to_folder_picker(entry_path, cx);
                    } else {
                        self.set_status("That entry has no file to move yet".into(), true);
                        cx.notify();
                    }
                }
                ExplorerExtra::DeleteEntry => {
                    if let ExplorerMenu::Attachment(index) = key
                        && let Some(attachment) = self.attachments.get(index)
                    {
                        let path = attachment.path.clone();
                        self.pending_delete = Some(PendingDelete {
                            kind: PendingDeleteKind::Bulk,
                            name: attachment.name.clone(),
                            path: None,
                            bulk_paths: vec![path],
                            attachments: Vec::new(),
                            delete_attachments: false,
                        });
                        if !self.settings.confirm_before_delete {
                            self.confirm_delete(cx);
                            return;
                        }
                        cx.notify();
                    }
                }
                ExplorerExtra::BookmarkSelected => self.bookmark_selected(cx),
                ExplorerExtra::MoveSelectedTo => self.move_selected_to_folder_picker(cx),
                ExplorerExtra::DeleteSelected => self.request_delete_selected(cx),
                ExplorerExtra::ManualUp => self.manual_step_entry(kind, false, cx),
                ExplorerExtra::ManualDown => self.manual_step_entry(kind, true, cx),
            }
            return;
        }
        match key {
            ExplorerMenu::Note(note) => {
                // Menu order (see explorer_menu_items):
                // 0 Open in new tab, 1 Open to the right, 2 Open in new window,
                // 3 sep, 4 New drawing, 5 sep, 6 Make a copy,
                // 7 Move file to..., 8 Bookmark, 9 Merge entire file with...,
                // 10 Copy markdown to clipboard, 11 sep, 12 Copy path ▸,
                // 13 Open version history, 14 File recovery (snapshots)...,
                // 15 sep, 16 Open in default app, 17 Show in system explorer,
                // 18 sep, 19 Rename..., 20 Delete
                match index {
                    0 => self.open_note_new_tab(note, cx),
                    1 => self.open_note_to_right(note, cx),
                    2 => self.open_note_in_new_window(note, window, cx),
                    4 => self.create_drawing(cx),
                    6 => self.duplicate_note(note, cx),
                    7 => self.move_note_to_folder_picker(note, window, cx),
                    8 => self.toggle_bookmark(note, cx),
                    9 => self.merge_note_with_picker(note, window, cx),
                    10 => self.copy_markdown_to_clipboard(note, cx),
                    13 => self.open_version_history_for_note(note, cx),
                    14 => self.open_snapshot_browser(note, cx),
                    16 => self.open_note_in_default_app(note, cx),
                    17 => self.reveal_note_in_system_explorer(note, cx),
                    19 => self.start_rename_note(note, cx),
                    20 => self.request_delete_note(note, cx),
                    22 => {
                        let path = self.note_path(note);
                        let label = self.note_title(note);
                        self.open_icon_picker(path.as_deref(), label, false, window, cx);
                    }
                    23 => {
                        let path = self.note_path(note);
                        self.remove_icon_for_path(path.as_deref(), cx);
                    }
                    // 24 is the separator, 25 the Export submenu
                    // (handled above, via its second path element).
                    _ => {}
                }
            }
            ExplorerMenu::Attachment(attachment_index) => {
                // Menu order (see explorer_menu_items): images get a
                // leading Preview row, shifting the rest by one. `index`
                // is the menu row, `attachment_index` the file.
                let Some(attachment) = self.attachments.get(attachment_index) else {
                    return;
                };
                let path = attachment.path.clone();
                let is_image = attachment.kind == crate::attachments::Kind::Image;
                let is_canvas = attachment.kind == crate::attachments::Kind::Canvas;
                let is_base = attachment.kind == crate::attachments::Kind::Base;
                let is_todo = attachment.kind == crate::attachments::Kind::Todo;
                let shift = usize::from(is_image || is_canvas || is_base || is_todo);
                match index {
                    0 if is_image || is_canvas || is_base || is_todo => {
                        self.open_attachment(attachment_index, cx)
                    }
                    i if i == shift => self.open_path_in_default_app(&path, cx),
                    i if i == shift + 2 => {
                        // Link relative to the active note (or vault root),
                        // so it can be pasted straight into that note.
                        let from = self
                            .active_note()
                            .and_then(|note| self.note_dir(note))
                            .or_else(|| self.vault_path.clone());
                        let link = from
                            .as_deref()
                            .and_then(|from| crate::attachments::relative_link(from, &path))
                            .unwrap_or_else(|| path.display().to_string());
                        let name = path
                            .file_name()
                            .and_then(|name| name.to_str())
                            .unwrap_or("attachment");
                        let markdown = if is_image {
                            format!("![{name}]({link})")
                        } else {
                            format!("[{name}]({link})")
                        };
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(markdown));
                        self.show_notice("Markdown link copied to clipboard", cx);
                    }
                    i if i == shift + 4 => self.reveal_in_file_manager(&path, cx),
                    i if i == shift + 5 => self.bookmark_attachment(attachment_index, cx),
                    i if i == shift + 7 => {
                        let label = path
                            .file_name()
                            .and_then(|name| name.to_str())
                            .unwrap_or("attachment")
                            .to_string();
                        self.open_icon_picker(Some(&path), label, false, window, cx);
                    }
                    i if i == shift + 8 => {
                        self.remove_icon_for_path(Some(&path), cx);
                    }
                    _ => {}
                }
            }
            ExplorerMenu::Folder(folder) => {
                let has_path = self
                    .folders
                    .get(folder)
                    .and_then(|f| f.path.as_ref())
                    .is_some();
                // [Expand, sep, (Reveal, Copy, Bookmark, sep,) New note,
                // New folder, New canvas, New base, New todo board, sep,
                // Open vault, sep, Rename, Delete, sep, Set/Remove icon]
                // Create actions land inside this folder.
                match (index, has_path) {
                    (0, _) => self.toggle_folder(folder, cx),
                    (2, true) => {
                        if let Some(path) = self.folders.get(folder).and_then(|f| f.path.clone()) {
                            self.reveal_in_file_manager(&path, cx);
                        }
                    }
                    (4, true) => self.bookmark_folder(folder, cx),
                    (2, false) | (6, true) => self.add_note_in(Some(folder), cx),
                    (3, false) | (7, true) => self.add_folder_in(Some(folder), cx),
                    (4, false) | (8, true) => self.create_canvas_in(Some(folder), cx),
                    (5, false) | (9, true) => self.create_base_in(Some(folder), cx),
                    (6, false) | (10, true) => self.create_todo_in(Some(folder), cx),
                    (8, false) | (12, true) => self.open_vault_picker(window, cx),
                    (10, false) | (14, true) => self.start_rename_folder(folder, cx),
                    (11, false) | (15, true) => self.request_delete_folder(folder, cx),
                    (13, false) | (17, true) => {
                        let path = self.folders.get(folder).and_then(|f| f.path.clone());
                        let label = self
                            .folders
                            .get(folder)
                            .map(|f| f.name.clone())
                            .unwrap_or_else(|| "Folder".to_string());
                        self.open_icon_picker(path.as_deref(), label, true, window, cx);
                    }
                    (14, false) | (18, true) => {
                        let path = self.folders.get(folder).and_then(|f| f.path.clone());
                        self.remove_icon_for_path(path.as_deref(), cx);
                    }
                    _ => {}
                }
            }
        }
    }

    pub(super) fn note_path(&self, note: usize) -> Option<PathBuf> {
        self.notes.get(note).and_then(|n| n.path.clone())
    }

    pub(super) fn note_title(&self, note: usize) -> String {
        self.notes
            .get(note)
            .map(|n| n.title.clone())
            .unwrap_or_else(|| "Untitled".into())
    }

    /// Obsidian's "Open to the right": the note opens in the right
    /// pane, splitting first when there is only one pane.
    pub(crate) fn open_note_to_right(&mut self, note: usize, cx: &mut Context<Self>) {
        match &self.split {
            None => self.split_pane(crate::layout::SplitAxis::Right, cx),
            Some(split) if !split.focused_second => self.focus_pane(true, cx),
            Some(_) => {}
        }
        self.show(note, cx);
    }

    /// The "Open new window" command: the active note in a fresh
    /// window, or an empty window on the same vault.
    pub(super) fn open_new_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.active_note() {
            Some(note) => self.open_note_in_new_window(note, window, cx),
            None => self.open_window_with(None, cx),
        }
    }

    pub(super) fn open_note_in_new_window(
        &mut self,
        note: usize,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let note_path = self.note_path(note);
        self.open_window_with(note_path, cx);
    }

    fn open_window_with(&mut self, note_path: Option<PathBuf>, cx: &mut Context<Self>) {
        let vault = self.vault_path.clone();
        let bounds = gpui::Bounds::centered(
            None,
            gpui::size(
                px(theme::layout::LENGTH_1200),
                px(theme::layout::LENGTH_800),
            ),
            cx,
        );
        // Window frame style (Settings → Appearance → Platform):
        // decided at creation, like the main window's.
        let frame = crate::settings_window::frame_options(self.settings.window_frame, "MindVault");
        let client_frame = frame.client_frame;
        let window_background = crate::settings_window::window_background(client_frame, cx);
        cx.open_window(
            gpui::WindowOptions {
                // Same launcher identity as the main window (see
                // uri::APP_ID) so extra windows group under the
                // MindVault dock icon instead of appearing separate.
                app_id: Some(crate::uri::APP_ID.to_string()),
                window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
                window_decorations: frame.window_decorations,
                titlebar: frame.titlebar,
                window_background,
                ..Default::default()
            },
            move |window, cx| {
                theme::appearance::observe_window(window, cx).detach();
                window.request_a11y_tree(true);
                let view = cx.new(|cx| {
                    let mut app = NotesApp::new(cx);
                    if let Some(vault) = vault.clone() {
                        app.load_vault_from_path(vault, cx);
                    }
                    if let Some(path) = note_path.clone() {
                        if let Some((i, _)) = app
                            .notes
                            .iter()
                            .enumerate()
                            .find(|(_, n)| n.path.as_ref() == Some(&path))
                        {
                            app.show(i, cx);
                        }
                    }
                    app
                });
                crate::settings_window::sync_window_background(window, client_frame, cx);
                view
            },
        )
        .detach_and_log_err(cx);
    }

    pub(super) fn copy_note_path(&mut self, note: usize, cx: &mut Context<Self>) {
        self.copy_path_variant(note, crate::commands::CopyPath::System, cx);
    }

    pub(super) fn open_note_in_default_app(&mut self, note: usize, cx: &mut Context<Self>) {
        if let Some(path) = self.note_path(note) {
            // open_with_system reports nothing back; log the attempt
            // so "nothing happened" is at least traceable.
            crate::diagnostics::info(&format!("opening {} with the system app", path.display()));
            cx.open_with_system(&path);
        }
    }

    pub(super) fn reveal_note_in_system_explorer(&mut self, note: usize, cx: &mut Context<Self>) {
        if let Some(path) = self.note_path(note) {
            self.reveal_in_file_manager(&path, cx);
        }
    }

    pub(super) fn copy_markdown_to_clipboard(&mut self, note: usize, cx: &mut Context<Self>) {
        // There is no publish service; the menu item says what this does:
        // save the latest content to disk when possible, then copy the
        // markdown to the clipboard.
        self.commit(note, cx);
        self.ensure_loaded(note);
        let full_source = self.notes[note].full_source();
        if self.note_path(note).is_some() {
            self.write_note_to_disk(note, false, cx);
        }
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(full_source));
        self.persist_state(cx);
        self.show_notice("Markdown copied to clipboard", cx);
    }

    pub(super) fn unique_note_path(&self, dir: &Path, stem: &str) -> PathBuf {
        let mut candidate = dir.join(format!("{stem}.md"));
        let mut n = 2usize;
        while candidate.exists()
            || self
                .notes
                .iter()
                .any(|n| n.path.as_ref() == Some(&candidate))
        {
            candidate = dir.join(format!("{stem} {n}.md"));
            n += 1;
        }
        candidate
    }

    pub(super) fn duplicate_note(&mut self, note: usize, cx: &mut Context<Self>) {
        self.commit(note, cx);
        self.ensure_loaded(note);
        let source = self.notes[note].source.clone();
        let note_frontmatter = self.notes[note].frontmatter.clone();
        let full_source = self.notes[note].full_source();
        let title = self.note_title(note);
        let folder = self.notes[note].folder;
        let (new_title, new_path) = if let Some(path) = self.note_path(note) {
            let dir = path.parent().unwrap_or_else(|| Path::new("."));
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or(&title);
            let copy_stem = format!("{stem} copy");
            let new_path = self.unique_note_path(dir, &copy_stem);
            let new_title = new_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&copy_stem)
                .to_string();
            let hash = crate::watcher::content_hash(full_source.as_bytes());
            self.own_writes.record_write(&new_path, hash);
            if self.apply_save_result(
                &new_path,
                crate::save::atomic_write(&new_path, &full_source),
            ) {
                self.disk_hashes.insert(new_path.clone(), hash);
                (new_title, Some(new_path))
            } else {
                (format!("{title} copy"), None)
            }
        } else {
            (format!("{title} copy"), None)
        };

        let id = self.notes.len();
        self.notes.push(Note {
            id: NoteId::next(),
            title: new_title,
            source,
            frontmatter: note_frontmatter,
            folder,
            path: new_path,
        });
        self.index_note_content(id);
        self.show(id, cx);
    }

    pub(super) fn move_note_to_folder_picker(
        &mut self,
        note: usize,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.note_path(note) else {
            return;
        };
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Move file to folder".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(dest_dir) = paths.into_iter().next() else {
                return;
            };
            this.update(cx, |this, cx| {
                this.move_note_to_dir(note, path, dest_dir, cx);
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn move_note_to_dir(
        &mut self,
        note: usize,
        old_path: PathBuf,
        dest_dir: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let Some(file_name) = old_path.file_name() else {
            return;
        };
        let new_path = dest_dir.join(file_name);
        if new_path == old_path {
            return;
        }
        if new_path.exists() {
            // Never overwrite: the destination file is someone's note.
            self.set_status(
                format!(
                    "\u{201c}{}\u{201d} already exists in that folder; nothing was moved",
                    file_name.to_string_lossy()
                ),
                true,
            );
            cx.notify();
            return;
        }
        // Gather link-rewrite candidates while the index still knows the
        // note by its old name/path.
        let link_candidates = self.link_rewrite_candidates(&old_path);
        self.commit(note, cx);
        self.own_writes.record_rename(
            &old_path,
            &new_path,
            self.disk_hashes.get(&old_path).copied(),
        );
        if std::fs::rename(&old_path, &new_path).is_err() {
            // Cross-device fallback.
            if std::fs::copy(&old_path, &new_path).is_ok() {
                if let Err(error) = std::fs::remove_file(&old_path) {
                    self.set_status(
                        format!(
                            "Moved to {}, but the old copy at {} could not be removed: {error}",
                            new_path.display(),
                            old_path.display()
                        ),
                        true,
                    );
                }
            } else {
                return;
            }
        }
        if let Some(hash) = self.disk_hashes.remove(&old_path) {
            self.disk_hashes.insert(new_path.clone(), hash);
        }
        self.missing.remove(&note);
        self.notes[note].path = Some(new_path.clone());
        self.notes[note].title = new_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&self.notes[note].title)
            .to_string();
        // Re-map folder if destination is inside a known vault folder.
        self.notes[note].folder = self.folder_for_path(&new_path);
        self.refresh_editor_base(note, cx);
        self.folds_renamed(&old_path, &new_path);
        self.bookmarks_rewritten(&old_path, &new_path);
        self.icon_renamed(&old_path, &new_path);
        self.index_rename_path(&old_path, &new_path);
        self.move_note_snapshots(&old_path, &new_path);
        self.rewrite_links_for_rename(link_candidates, &old_path, &new_path, cx);
        self.schedule_recovery_sync(cx);
        self.refresh_git_status(cx);
        self.persist_state(cx);
        self.broadcast_shared_change(
            crate::watcher::VaultChange {
                path: new_path,
                kind: crate::watcher::ChangeKind::Renamed { from: old_path },
            },
            cx,
        );
        cx.notify();
    }

    pub(super) fn folder_for_path(&self, path: &Path) -> Option<usize> {
        let parent = path.parent()?;
        self.folders
            .iter()
            .enumerate()
            .filter_map(|(i, f)| {
                let fp = f.path.as_ref()?;
                if parent == fp { Some(i) } else { None }
            })
            .next_back()
    }

    pub(super) fn merge_note_with_picker(
        &mut self,
        note: usize,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit(note, cx);
        self.ensure_loaded(note);
        // Append the body only: the target keeps its own frontmatter at
        // the top of the file, and the source note itself is kept, so
        // its properties are not lost.
        let source = self.notes[note].source.clone();
        let title = self.note_title(note);
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Merge entire file with...".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(target) = paths.into_iter().next() else {
                return;
            };
            this.update(cx, |this, cx| {
                let mut merged = std::fs::read_to_string(&target).unwrap_or_default();
                if !merged.ends_with('\n') && !merged.is_empty() {
                    merged.push('\n');
                }
                merged.push_str("\n\n");
                merged.push_str(&source);
                let merged_hash = crate::watcher::content_hash(merged.as_bytes());
                this.own_writes.record_write(&target, merged_hash);
                if this.apply_save_result(&target, crate::save::atomic_write(&target, &merged)) {
                    this.disk_hashes.insert(target.clone(), merged_hash);
                    // If target is an open/known note, refresh it.
                    if let Some((i, _)) = this
                        .notes
                        .iter()
                        .enumerate()
                        .find(|(_, n)| n.path.as_ref() == Some(&target))
                    {
                        this.conflicts.remove(&i);
                        this.missing.remove(&i);
                        let (merged_frontmatter, merged_body) = frontmatter::split(&merged);
                        this.notes[i].frontmatter = merged_frontmatter;
                        this.notes[i].source = merged_body;
                        this.index_note_content(i);
                        if this.open.contains_key(&i) {
                            // Recreate the open document/editor to reflect merged content.
                            this.drop_open(i, cx);
                            this.dirty.remove(&i);
                            this.ensure_open(i, cx);
                            this.pending_focus = this.note_id(i);
                        }
                    } else {
                        // Add merged target as note if it's markdown.
                        let name = target
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("Merged note")
                            .to_string();
                        let folder = this.folder_for_path(&target);
                        let id = this.notes.len();
                        let (merged_frontmatter, merged_body) = frontmatter::split(&merged);
                        this.notes.push(Note {
                            id: NoteId::next(),
                            title: name,
                            source: merged_body,
                            frontmatter: merged_frontmatter,
                            folder,
                            path: Some(target),
                        });
                        this.index_note_content(id);
                        this.show(id, cx);
                    }
                }
                // Keep source note; user asked for merge action, not delete.
                let _ = title;
                this.persist_state(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn rename_virtual_folder(
        &mut self,
        folder: usize,
        raw_name: &str,
        cx: &mut Context<Self>,
    ) {
        let name = match crate::explorer_ops::validate_folder_name(raw_name) {
            Ok(name) => name,
            Err(problem) => {
                self.set_status(problem, true);
                cx.notify();
                return;
            }
        };
        let parent = self.folders.get(folder).and_then(|f| f.parent);
        if self
            .folders
            .iter()
            .enumerate()
            .any(|(i, f)| i != folder && f.parent == parent && f.name.eq_ignore_ascii_case(&name))
        {
            self.set_status(
                format!("\u{201c}{name}\u{201d} already exists here; nothing was renamed"),
                true,
            );
            cx.notify();
            return;
        }
        if let Some(entry) = self.folders.get_mut(folder) {
            entry.name = name.clone();
        }
        self.set_status(format!("Renamed folder to \u{201c}{name}\u{201d}"), false);
        self.persist_state(cx);
        cx.notify();
    }

    /// Execute a folder rename to `new_path` (same parent = rename;
    /// a different parent picked in the dialog = move + rename).
    /// Collision/validation first; then the shared move engine
    /// rewrites wikilinks/embeds/attachment paths vault-wide and
    /// remaps tabs, bookmarks, index, snapshots and state. A folder
    /// note named after the old folder follows to the new name.
    pub(super) fn rename_folder_to(
        &mut self,
        folder: usize,
        old_path: &Path,
        new_path: &Path,
        cx: &mut Context<Self>,
    ) {
        // Stale dialog guard: only rename the folder it named.
        if self.folders.get(folder).and_then(|f| f.path.as_deref()) != Some(old_path) {
            self.set_status(
                "That folder changed while the dialog was open; nothing was renamed.".into(),
                true,
            );
            cx.notify();
            return;
        }
        let Some(raw_name) = new_path.file_name().and_then(|n| n.to_str()) else {
            self.set_status("Folder name cannot be empty".into(), true);
            cx.notify();
            return;
        };
        let name = match crate::explorer_ops::validate_folder_name(raw_name) {
            Ok(name) => name,
            Err(problem) => {
                self.set_status(problem, true);
                cx.notify();
                return;
            }
        };
        let dest_dir = new_path
            .parent()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        if self.path_excluded(Some(&dest_dir)) {
            self.set_status(
                "That folder is excluded in this vault; renaming there would hide it".into(),
                true,
            );
            cx.notify();
            return;
        }
        let destination = dest_dir.join(&name);
        // Case-only rename on a case-insensitive filesystem reports
        // exists() for itself; allow it through the planner by
        // treating the source as free.
        let plan = crate::explorer_ops::plan_folder_rename(old_path, &name, |path| {
            path != old_path && path.exists()
        });
        let mut plan = match plan {
            Ok(plan) => plan,
            Err(problem) => {
                self.set_status(problem, true);
                cx.notify();
                return;
            }
        };
        plan.destination = destination.clone();
        let old_name = self
            .folders
            .get(folder)
            .map(|f| f.name.clone())
            .unwrap_or_default();
        self.execute_planned_moves(
            vec![plan],
            Vec::new(),
            dest_dir,
            Some(format!(
                "Renamed folder \u{201c}{old_name}\u{201d} to \u{201c}{name}\u{201d}"
            )),
            cx,
        );
        // Folder note `<Old>.md` follows the folder name.
        if destination.is_dir() {
            let old_note = destination.join(format!("{old_name}.md"));
            let new_note = destination.join(format!("{name}.md"));
            if old_note.is_file() && !new_note.exists() {
                if let Some(note) = self.note_index_for_path(&old_note) {
                    self.rename_note_to_path(note, old_note, new_note, cx);
                }
            }
        }
    }

    /// F2 / `rename-folder` command: rename the single selected
    /// explorer entry inline (folder or note); with no selection,
    /// the active note's title. Never an OS dialog.
    pub(super) fn rename_selected_folder(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.explorer_selected.len() == 1 {
            let key = self.explorer_selected.iter().next().cloned();
            if let Some(key) = key {
                if let Some(vault) = self.vault_path.clone() {
                    let path = vault.join(&key);
                    if let Some(folder) = self
                        .folders
                        .iter()
                        .position(|f| f.path.as_deref() == Some(path.as_path()))
                    {
                        self.start_rename_folder(folder, cx);
                        return;
                    }
                    if let Some(note) = self.note_index_for_path(&path) {
                        self.start_rename_note(note, cx);
                        return;
                    }
                }
            }
        }
        match self.active_note() {
            Some(note) => self.start_rename_title(note, cx),
            None => self.show_notice("Select a file or folder in the explorer first", cx),
        }
    }

    pub(super) fn rename_note_to_path(
        &mut self,
        note: usize,
        old_path: PathBuf,
        mut new_path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        if new_path.extension().is_none() {
            new_path.set_extension("md");
        }
        if new_path == old_path {
            return;
        }
        // Case-only rename: the destination "exists" because it is
        // the same file on a case-insensitive filesystem.
        let case_only = old_path
            .file_name()
            .zip(new_path.file_name())
            .is_some_and(|(a, b)| a != b && a.eq_ignore_ascii_case(b))
            && old_path.parent() == new_path.parent();
        if new_path.exists() && !case_only {
            self.set_status(
                format!(
                    "\u{201c}{}\u{201d} already exists; nothing was renamed",
                    new_path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default()
                ),
                true,
            );
            cx.notify();
            return;
        }
        let link_candidates = self.link_rewrite_candidates(&old_path);
        self.commit(note, cx);
        self.ensure_loaded(note);
        let source = self.notes[note].full_source();
        self.own_writes.record_rename(
            &old_path,
            &new_path,
            Some(crate::watcher::content_hash(source.as_bytes())),
        );
        // Ensure content exists at destination.
        if std::fs::rename(&old_path, &new_path).is_err() {
            if !self.apply_save_result(&new_path, crate::save::atomic_write(&new_path, &source)) {
                cx.notify();
                return;
            }
            if let Err(error) = std::fs::remove_file(&old_path) {
                self.set_status(
                    format!(
                        "Renamed to {}, but the old copy at {} could not be removed: {error}",
                        new_path.display(),
                        old_path.display()
                    ),
                    true,
                );
            }
        }
        self.disk_hashes.remove(&old_path);
        if let Some(hash) = crate::watcher::disk_hash(&new_path) {
            self.disk_hashes.insert(new_path.clone(), hash);
        }
        // Renaming to `.todo` converts the note into a board:
        // it leaves the note collections and opens as a board
        // tab. A brand-new note's placeholder heading (or blank
        // content) becomes the basic board on open; real
        // markdown content is left untouched and surfaces as
        // the corrupt-board error view with its `.bak` copy.
        if crate::todo_format::is_todo_path(&new_path) {
            let old_stem = old_path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or_default();
            let trimmed = source.trim();
            if trimmed.is_empty() || trimmed == format!("# {old_stem}") {
                let _ = crate::save::atomic_write(&new_path, "");
            }
            let title = crate::todo_format::todo_title_for_path(&new_path);
            self.convert_note_to_board(note, new_path.clone(), cx);
            self.schedule_recovery_sync(cx);
            self.refresh_git_status(cx);
            self.persist_state(cx);
            self.show_notice(format!("\u{201c}{title}\u{201d} is now a todo board"), cx);
            self.broadcast_shared_change(
                crate::watcher::VaultChange {
                    path: new_path,
                    kind: crate::watcher::ChangeKind::Renamed { from: old_path },
                },
                cx,
            );
            cx.notify();
            return;
        }
        self.missing.remove(&note);
        self.notes[note].path = Some(new_path.clone());
        self.notes[note].title = new_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&self.notes[note].title)
            .to_string();
        self.notes[note].folder = self.folder_for_path(&new_path);
        self.refresh_editor_base(note, cx);
        self.folds_renamed(&old_path, &new_path);
        self.bookmarks_rewritten(&old_path, &new_path);
        self.index_rename_path(&old_path, &new_path);
        self.move_note_snapshots(&old_path, &new_path);
        self.rewrite_links_for_rename(link_candidates, &old_path, &new_path, cx);
        // A brand-new note's body is just "# Untitled": keep that
        // placeholder heading in step with the name the user just
        // gave it. A real heading is never rewritten by a rename.
        let old_title = old_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();
        let new_title = self.notes[note].title.clone();
        let placeholder = format!("# {old_title}");
        let body = self.notes[note].source.clone();
        if let Some(rest) = body.strip_prefix(&placeholder)
            && rest.trim().is_empty()
        {
            let updated = format!("# {new_title}{rest}");
            if let Some(open) = self.open.get(&note) {
                let document = open.document.clone();
                let (revision, current) = {
                    let document = document.read(cx);
                    (document.revision(), document.source())
                };
                if let Some(edit) = editor::SourceEdit::between(&current, &updated) {
                    let _ =
                        document.update(cx, |document, cx| document.apply(revision, &[edit], cx));
                }
            }
            self.notes[note].source = updated;
            // Write the renamed placeholder through so disk, tab
            // and title agree immediately.
            let full = self.notes[note].full_source();
            if self.apply_save_result(&new_path, crate::save::atomic_write(&new_path, &full)) {
                self.dirty.remove(&note);
            }
        }
        self.schedule_recovery_sync(cx);
        self.refresh_git_status(cx);
        self.persist_state(cx);
        self.show_notice(
            format!("Renamed to \u{201c}{new_title}\u{201d} — links updated"),
            cx,
        );
        self.broadcast_shared_change(
            crate::watcher::VaultChange {
                path: new_path,
                kind: crate::watcher::ChangeKind::Renamed { from: old_path },
            },
            cx,
        );
        cx.notify();
    }

    // ---- delete: confirm first, then the OS trash ------------------------

    pub(super) fn set_status(&mut self, message: String, is_error: bool) {
        // Every error the status bar shows is also in the log file
        // (Settings -> About -> Diagnostics), so a bug report can
        // show what the user saw.
        if is_error {
            crate::diagnostics::error("status bar", &message);
        }
        self.toasts.push(crate::toast::Toast {
            id: 0,
            kind: if is_error {
                crate::toast::ToastKind::Error
            } else {
                crate::toast::ToastKind::Success
            },
            title: crate::toast::parse_notice(&message).0,
            detail: crate::toast::parse_notice(&message).1,
            path: crate::toast::parse_notice(&message).2,
            created_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
            progress: None,
        });
    }

    /// Ask before deleting a note. Every delete entry point (explorer and
    /// editor context menus) lands here; nothing is removed until the
    /// dialog's Delete button calls [`Self::confirm_delete`].
    /// Attachments only `deleting` notes reference, under the
    /// Delete attachments policy. Never means the list is empty
    /// and nothing is asked or touched.
    pub(super) fn orphan_attachments_for(&self, deleting: &[PathBuf]) -> Vec<PathBuf> {
        if self.settings.delete_attachments == crate::settings::DeleteAttachments::Never {
            return Vec::new();
        }
        let Some(vault) = self.vault_path.as_deref() else {
            return Vec::new();
        };
        let references: Vec<(PathBuf, Vec<String>)> = self
            .index
            .entries()
            .map(|entry| {
                (
                    entry.path.clone(),
                    entry.links.iter().map(|link| link.target.clone()).collect(),
                )
            })
            .collect();
        let attachments: Vec<PathBuf> = self.attachments.iter().map(|a| a.path.clone()).collect();
        crate::attachments::orphan_attachments(vault, deleting, &references, &attachments)
    }

    pub(super) fn request_delete_note(&mut self, note: usize, cx: &mut Context<Self>) {
        let Some(entry) = self.notes.get(note) else {
            return;
        };
        let deleting: Vec<PathBuf> = entry.path.clone().into_iter().collect();
        self.pending_delete = Some(PendingDelete {
            kind: PendingDeleteKind::Note(note),
            name: entry.title.clone(),
            path: entry.path.clone(),
            bulk_paths: Vec::new(),
            attachments: self.orphan_attachments_for(&deleting),
            delete_attachments: self.settings.delete_attachments
                != crate::settings::DeleteAttachments::Never,
        });
        if !self.settings.confirm_before_delete {
            self.confirm_delete(cx);
            return;
        }
        cx.notify();
    }

    pub(super) fn request_delete_folder(&mut self, folder: usize, cx: &mut Context<Self>) {
        let Some(entry) = self.folders.get(folder) else {
            return;
        };
        if entry.path.is_some() && entry.path == self.vault_path {
            self.set_status("The vault folder itself cannot be deleted.".into(), true);
            cx.notify();
            return;
        }
        let (_, notes) = self.folder_subtree(folder);
        let deleting: Vec<PathBuf> = notes
            .iter()
            .filter_map(|note| self.notes.get(*note))
            .filter_map(|note| note.path.clone())
            .collect();
        self.pending_delete = Some(PendingDelete {
            kind: PendingDeleteKind::Folder(folder),
            name: entry.name.clone(),
            path: entry.path.clone(),
            bulk_paths: Vec::new(),
            attachments: self.orphan_attachments_for(&deleting),
            delete_attachments: self.settings.delete_attachments
                != crate::settings::DeleteAttachments::Never,
        });
        if !self.settings.confirm_before_delete {
            self.confirm_delete(cx);
            return;
        }
        cx.notify();
    }

    pub(super) fn cancel_delete(&mut self, cx: &mut Context<Self>) {
        if self.pending_delete.take().is_some() {
            self.refocus_editor();
            cx.notify();
        }
    }

    pub(super) fn confirm_delete(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_delete.take() else {
            return;
        };
        // Indices may have shifted while the dialog was up; only delete the
        // exact note/folder the dialog named.
        let still_same = match pending.kind {
            PendingDeleteKind::Note(note) => self
                .notes
                .get(note)
                .is_some_and(|n| n.path == pending.path && n.title == pending.name),
            PendingDeleteKind::Folder(folder) => self
                .folders
                .get(folder)
                .is_some_and(|f| f.path == pending.path && f.name == pending.name),
            // Bulk paths are re-resolved by path below; a vanished
            // path is skipped, never redirected.
            PendingDeleteKind::Bulk => true,
        };
        if !still_same {
            self.set_status(
                format!(
                    "\u{201c}{}\u{201d} changed while the dialog was open; nothing was deleted.",
                    pending.name
                ),
                true,
            );
            cx.notify();
            return;
        }
        match pending.kind {
            PendingDeleteKind::Note(note) => self.delete_note(note, cx),
            PendingDeleteKind::Folder(folder) => {
                self.delete_folder(folder, cx);
                self.snapshot_browser = None;
                self.schedule_recovery_sync(cx);
            }
            PendingDeleteKind::Bulk => self.delete_bulk(pending.bulk_paths.clone(), cx),
        }
        // Delete-attachments policy: orphan attachments go to the
        // same trash, named in the status so it is never silent.
        if pending.delete_attachments && !pending.attachments.is_empty() {
            let mut trashed = 0usize;
            for path in &pending.attachments {
                if !path.exists() {
                    continue;
                }
                self.own_writes.record_removal(path);
                if crate::trash::move_to_trash(path).is_ok() {
                    trashed += 1;
                    self.attachments.retain(|a| &a.path != path);
                    if self.attachment_preview.as_ref() == Some(path) {
                        self.attachment_preview = None;
                    }
                }
            }
            if trashed > 0 {
                self.set_status(
                    format!(
                        "Moved \u{201c}{}\u{201d} and {trashed} attachment{} only it used to the trash",
                        pending.name,
                        if trashed == 1 { "" } else { "s" }
                    ),
                    false,
                );
                self.refresh_git_status(cx);
                self.persist_state(cx);
                cx.notify();
            }
        }
    }

    /// The Ask policy's checkbox in the delete dialog.
    pub(super) fn toggle_pending_delete_attachments(&mut self, cx: &mut Context<Self>) {
        if let Some(pending) = &mut self.pending_delete {
            pending.delete_attachments = !pending.delete_attachments;
            cx.notify();
        }
    }

    /// Trash every path in a confirmed multi-selection delete.
    /// Deepest paths first, each re-resolved by path because indices
    /// shift as entries are removed; anything inside a selected
    /// folder goes with the folder.
    pub(super) fn delete_bulk(&mut self, mut paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        paths.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
        let mut deleted = 0usize;
        let mut problems: Vec<String> = Vec::new();
        for path in paths {
            if !path.exists() {
                continue;
            }
            if let Some(note) = self.note_index_for_path(&path) {
                self.delete_note(note, cx);
                deleted += 1;
            } else if let Some(folder) = self
                .folders
                .iter()
                .position(|folder| folder.path.as_deref() == Some(path.as_path()))
            {
                self.delete_folder(folder, cx);
                deleted += 1;
            } else if let Some(index) = self
                .attachments
                .iter()
                .position(|attachment| attachment.path == path)
            {
                self.own_writes.record_removal(&path);
                match crate::trash::move_to_trash(&path) {
                    Ok(()) => {
                        self.attachments.remove(index);
                        if self.attachment_preview.as_ref() == Some(&path) {
                            self.attachment_preview = None;
                        }
                        deleted += 1;
                    }
                    Err(error) => problems.push(format!(
                        "Could not move \u{201c}{}\u{201d} to the trash: {error}",
                        path.file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_default()
                    )),
                }
            } else {
                // On disk but unknown to the explorer (excluded or
                // unsupported-hidden): still trash exactly what was
                // selected, nothing else.
                self.own_writes.record_removal(&path);
                match crate::trash::move_to_trash(&path) {
                    Ok(()) => deleted += 1,
                    Err(error) => problems.push(format!("{}: {error}", path.display())),
                }
            }
        }
        self.explorer_selected.clear();
        self.explorer_anchor = None;
        self.snapshot_browser = None;
        self.schedule_recovery_sync(cx);
        if problems.is_empty() {
            self.set_status(
                format!(
                    "Moved {deleted} item{} to the trash",
                    if deleted == 1 { "" } else { "s" }
                ),
                false,
            );
        } else {
            self.set_status(
                format!(
                    "Moved {deleted} item(s) to the trash; {}",
                    problems.join("; ")
                ),
                true,
            );
        }
        self.refresh_git_status(cx);
        self.persist_state(cx);
        cx.notify();
    }

    /// The folder indices under `folder` (itself included) and the notes in
    /// any of them.
    pub(super) fn folder_subtree(&self, folder: usize) -> (HashSet<usize>, HashSet<usize>) {
        let mut folders = HashSet::new();
        let mut stack = vec![folder];
        while let Some(current) = stack.pop() {
            if !folders.insert(current) {
                continue;
            }
            for (index, entry) in self.folders.iter().enumerate() {
                if entry.parent == Some(current) {
                    stack.push(index);
                }
            }
        }
        let notes = self
            .notes
            .iter()
            .enumerate()
            .filter(|(_, note)| note.folder.is_some_and(|f| folders.contains(&f)))
            .map(|(index, _)| index)
            .collect();
        (folders, notes)
    }

    /// Delete a confirmed note: move its file to the OS trash (never a
    /// permanent delete), then close its tab and drop it from the vault.
    /// On any failure the note is kept and the error lands in the status bar.
    /// Drop a note from every in-memory collection (tabs, open
    /// editors, history, index, index-keyed sets) without
    /// touching its file. Shared by delete (file trashed by the
    /// caller) and note -> `.todo` board conversion (file
    /// renamed by the caller, then opened as a board).
    pub(super) fn remove_note_entry(&mut self, note: usize, cx: &mut Context<Self>) {
        if note >= self.notes.len() {
            return;
        }
        let path = self.note_path(note);
        if let Some(path) = path.as_ref() {
            self.index_remove_path(path);
        }
        // Tabs, history and bookmarks name the note by id: prune the
        // id and every survivor is untouched. (This used to rebuild
        // all three collections with shifted indices.)
        let id = self.notes[note].id;
        self.tabs.close(&id);
        self.prune_other_pane(&HashSet::from([id]));
        self.drop_open(note, cx);
        self.dirty.remove(&note);
        self.bookmarked.remove(&id);
        self.history.retain(|held| *held != id);
        if self.history.is_empty() {
            self.history_at = 0;
        } else {
            self.history_at = self.history_at.min(self.history.len() - 1);
        }
        if self.close_guard_armed == Some(id) {
            self.close_guard_armed = None;
        }
        if self
            .split_editor
            .as_ref()
            .is_some_and(|(cached, _)| *cached == id)
        {
            self.split_editor = None;
        }
        if self.pending_focus == Some(id) {
            self.pending_focus = self.tabs.active().copied();
        }

        // Remove the note. The remaining index-keyed collections
        // (open editors, dirty/conflict/missing/lint sets, autosave
        // deadlines) still renumber — they are the next NoteId
        // migration step (see `crate::note_id`).
        self.notes.remove(note);
        let shift = |n: usize| {
            if n == note {
                None
            } else if n > note {
                Some(n - 1)
            } else {
                Some(n)
            }
        };
        self.open = std::mem::take(&mut self.open)
            .into_iter()
            .filter_map(|(k, v)| shift(k).map(|k| (k, v)))
            .collect();
        for set in [
            &mut self.dirty,
            &mut self.conflicts,
            &mut self.missing,
            &mut self.lint_suppressed,
        ] {
            *set = set.iter().copied().filter_map(shift).collect();
        }
        self.autosave.shift_after_removal(note);
        if self.tree_cursor >= self.notes.len() && !self.notes.is_empty() {
            self.tree_cursor = self.notes.len() - 1;
        }
        if let Some(active) = self.tabs.active().copied() {
            self.pending_focus = Some(active);
        }
        // Indices shifted: a snapshot dialog naming a note index would
        // now point at a different note. Its snapshots stay on disk.
        self.snapshot_browser = None;
    }

    /// Register (or refresh) a `.todo` file as a board attachment
    /// in the explorer, so it shows with the board icon and
    /// opens as a board tab — never as a note.
    pub(super) fn register_todo_attachment(&mut self, path: &Path) {
        let folder = self.ensure_folder_for_path(path);
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| "Board.todo".to_string());
        if let Some(existing) = self.attachments.iter_mut().find(|a| a.path == path) {
            existing.name = name;
            existing.folder = folder;
            existing.kind = crate::attachments::Kind::Todo;
        } else {
            self.attachments.push(AttachmentFile {
                name,
                path: path.to_path_buf(),
                folder,
                kind: crate::attachments::Kind::Todo,
            });
        }
    }

    /// A note whose file now lives at a `.todo` path (renamed in
    /// the app or externally) becomes a board: drop the note
    /// entry, register the board attachment, and open the board
    /// tab. Empty content auto-inits on open; non-empty markdown
    /// surfaces as the corrupt-board error view, untouched.
    pub(super) fn convert_note_to_board(
        &mut self,
        note: usize,
        board_path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let was_open = self
            .notes
            .get(note)
            .is_some_and(|entry| self.tabs.contains(&entry.id));
        self.remove_note_entry(note, cx);
        self.register_todo_attachment(&board_path);
        if was_open {
            self.open_todo_path(board_path, cx);
        }
        cx.notify();
    }

    pub(super) fn delete_note(&mut self, note: usize, cx: &mut Context<Self>) {
        if note >= self.notes.len() {
            return;
        }
        let title = self.notes[note].title.clone();
        let path = self.note_path(note);
        let had_path = path.is_some();
        self.commit(note, cx);
        if let Some(path) = path.as_ref() {
            // Write unsaved changes first so the trashed copy is the latest
            // version, not the stale one already on disk.
            if self.dirty.contains(&note) {
                self.ensure_loaded(note);
                if let Err(error) = crate::save::atomic_write(path, &self.notes[note].full_source())
                {
                    self.set_status(
                        format!(
                            "Could not save \u{201c}{title}\u{201d} before deleting it: {error}"
                        ),
                        true,
                    );
                    cx.notify();
                    return;
                }
                self.dirty.remove(&note);
            }
            self.own_writes.record_removal(path);
            self.disk_hashes.remove(path);
            // Already gone (external delete via watcher): nothing to trash.
            if std::fs::symlink_metadata(path).is_ok()
                && let Err(error) = crate::trash::move_to_trash(path)
            {
                self.set_status(
                    format!("Could not move \u{201c}{title}\u{201d} to the trash: {error}"),
                    true,
                );
                cx.notify();
                return;
            }
        }
        self.remove_note_entry(note, cx);
        self.set_status(
            if had_path {
                format!("Moved \u{201c}{title}\u{201d} to the trash")
            } else {
                format!("Discarded \u{201c}{title}\u{201d}")
            },
            false,
        );
        self.schedule_recovery_sync(cx);
        self.refresh_git_status(cx);
        self.persist_state(cx);
        if let Some(path) = path {
            self.clear_shared_buffer(&path);
            self.broadcast_shared_change(
                crate::watcher::VaultChange {
                    path,
                    kind: crate::watcher::ChangeKind::Removed,
                },
                cx,
            );
        }
        cx.notify();
    }

    /// Delete a confirmed folder. A folder on disk is trashed whole, with
    /// every note and subfolder in it; a virtual folder (no path) is only
    /// removed from the explorer and its children move up to its parent.
    /// On any failure nothing is removed and the error lands in the status bar.
    pub(super) fn delete_folder(&mut self, folder: usize, cx: &mut Context<Self>) {
        let Some(entry) = self.folders.get(folder) else {
            return;
        };
        let name = entry.name.clone();
        let path = entry.path.clone();
        let parent = entry.parent;
        if path.is_some() && path == self.vault_path {
            self.set_status("The vault folder itself cannot be deleted.".into(), true);
            cx.notify();
            return;
        }
        let (removed_folders, removed_notes) = if path.is_some() {
            self.folder_subtree(folder)
        } else {
            (HashSet::from([folder]), HashSet::new())
        };
        if let Some(path) = path.as_ref() {
            // Save dirty notes in the subtree so their trashed copies are
            // the latest versions.
            for &note in &removed_notes {
                if !self.dirty.contains(&note) {
                    continue;
                }
                self.commit(note, cx);
                if let Some(note_path) = self.note_path(note) {
                    self.ensure_loaded(note);
                    if let Err(error) =
                        crate::save::atomic_write(&note_path, &self.notes[note].full_source())
                    {
                        self.set_status(
                            format!(
                                "Could not save \u{201c}{}\u{201d} before deleting the folder: {error}",
                                self.notes[note].title
                            ),
                            true,
                        );
                        cx.notify();
                        return;
                    }
                }
            }
            self.own_writes.record_removal(path);
            self.disk_hashes.retain(|p, _| !p.starts_with(path));
            if self.index_building {
                // Reconciled from disk when the build lands (the files
                // will be gone, so their entries drop out).
                for &note in &removed_notes {
                    if let Some(note_path) = self.note_path(note) {
                        self.index_pending.insert(note_path);
                    }
                }
            }
            self.index.remove_prefix(path);
            if let Err(error) = crate::trash::move_to_trash(path) {
                self.set_status(
                    format!("Could not move folder \u{201c}{name}\u{201d} to the trash: {error}"),
                    true,
                );
                cx.notify();
                return;
            }
        } else {
            for child in &mut self.folders {
                if child.parent == Some(folder) {
                    child.parent = parent;
                }
            }
            for note in &mut self.notes {
                if note.folder == Some(folder) {
                    note.folder = parent;
                }
            }
            for attachment in &mut self.attachments {
                if attachment.folder == Some(folder) {
                    attachment.folder = parent;
                }
            }
        }
        // Sibling windows settle each trashed note (the watcher
        // owner suppresses its own removal, so without this the
        // folder would linger in other windows).
        let removed_paths: Vec<PathBuf> = removed_notes
            .iter()
            .filter_map(|note| self.note_path(*note))
            .collect();
        self.remove_notes_and_folders(&removed_notes, &removed_folders);
        for removed_path in removed_paths {
            self.clear_shared_buffer(&removed_path);
            self.broadcast_shared_change(
                crate::watcher::VaultChange {
                    path: removed_path,
                    kind: crate::watcher::ChangeKind::Removed,
                },
                cx,
            );
        }
        self.set_status(
            if path.is_some() {
                format!("Moved folder \u{201c}{name}\u{201d} to the trash")
            } else {
                format!("Removed folder \u{201c}{name}\u{201d}")
            },
            false,
        );
        self.refresh_git_status(cx);
        self.persist_state(cx);
        cx.notify();
    }

    /// Drop the given notes/folders and remap every index that pointed at
    /// the survivors (tabs, open editors, history, expansion, focus).
    pub(super) fn remove_notes_and_folders(
        &mut self,
        removed_notes: &HashSet<usize>,
        removed_folders: &HashSet<usize>,
    ) {
        let note_map: HashMap<usize, usize> = (0..self.notes.len())
            .filter(|index| !removed_notes.contains(index))
            .enumerate()
            .map(|(new, old)| (old, new))
            .collect();
        let folder_map: HashMap<usize, usize> = (0..self.folders.len())
            .filter(|index| !removed_folders.contains(index))
            .enumerate()
            .map(|(new, old)| (old, new))
            .collect();

        // Ids of the removed notes, captured before the vec is
        // rebuilt: tab/history/bookmark pruning is by id, so
        // survivors need no remapping at all.
        let removed_ids: HashSet<NoteId> = removed_notes
            .iter()
            .filter_map(|old| self.notes.get(*old))
            .map(|note| note.id)
            .collect();
        let mut notes = Vec::new();
        for (old, mut note) in std::mem::take(&mut self.notes).into_iter().enumerate() {
            if removed_notes.contains(&old) {
                continue;
            }
            note.folder = note.folder.and_then(|f| folder_map.get(&f).copied());
            notes.push(note);
        }
        self.notes = notes;

        let mut folders = Vec::new();
        for (old, mut folder) in std::mem::take(&mut self.folders).into_iter().enumerate() {
            if removed_folders.contains(&old) {
                continue;
            }
            folder.parent = folder.parent.and_then(|f| folder_map.get(&f).copied());
            folders.push(folder);
        }
        self.folders = folders;

        self.attachments.retain(|attachment| {
            attachment
                .folder
                .is_none_or(|folder| !removed_folders.contains(&folder))
        });
        for attachment in &mut self.attachments {
            attachment.folder = attachment.folder.and_then(|f| folder_map.get(&f).copied());
        }
        if let Some(preview) = &self.attachment_preview {
            if !self.attachments.iter().any(|a| &a.path == preview) {
                self.attachment_preview = None;
            }
        }

        // Prune deleted ids from both panes; survivors keep their
        // tabs exactly as they were.
        for id in &removed_ids {
            self.tabs.close(id);
        }
        self.prune_other_pane(&removed_ids);

        // Index-keyed collections still renumber (next NoteId
        // migration step; see `crate::note_id`). Conflicts, missing,
        // lint suppression, autosave and the close guard were not
        // remapped here before — a folder delete left them pointing
        // at whichever notes inherited the indices.
        self.open = std::mem::take(&mut self.open)
            .into_iter()
            .filter_map(|(note, open)| note_map.get(&note).map(|&new| (new, open)))
            .collect();
        for set in [
            &mut self.dirty,
            &mut self.conflicts,
            &mut self.missing,
            &mut self.lint_suppressed,
        ] {
            *set = set
                .iter()
                .filter_map(|note| note_map.get(note).copied())
                .collect();
        }
        self.autosave.remap(&|note| note_map.get(&note).copied());
        if self
            .close_guard_armed
            .is_some_and(|id| removed_ids.contains(&id))
        {
            self.close_guard_armed = None;
        }
        self.bookmarked.retain(|id| !removed_ids.contains(id));
        self.history.retain(|id| !removed_ids.contains(id));
        self.history_at = if self.history.is_empty() {
            0
        } else {
            self.history_at.min(self.history.len() - 1)
        };
        self.expanded = self
            .expanded
            .iter()
            .filter_map(|folder| folder_map.get(folder).copied())
            .collect();
        if self
            .pending_focus
            .is_some_and(|id| removed_ids.contains(&id))
        {
            self.pending_focus = self.tabs.active().copied();
        }
        let history_note = self
            .version_history
            .as_ref()
            .map(|history| note_map.get(&history._note).copied());
        match history_note {
            Some(Some(new)) => {
                if let Some(history) = self.version_history.as_mut() {
                    history._note = new;
                }
            }
            Some(None) => {
                self.version_history = None;
                self.history_tab_active = false;
            }
            None => {}
        }
        if self.tree_cursor >= self.notes.len() && !self.notes.is_empty() {
            self.tree_cursor = self.notes.len() - 1;
        }
    }

    /// The delete-confirmation modal, styled after the settings overlay:
    /// scrim, dialog card, Cancel / Delete. Backdrop click and Escape
    /// (via `on_close_settings`) cancel.
    pub(super) fn render_delete_confirm(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(pending) = self.pending_delete.as_ref() else {
            return gpui::div().into_any_element();
        };
        let (title, body, confirm_label) = match pending.kind {
            PendingDeleteKind::Note(note) => {
                let mut body = if pending.path.is_some() {
                    format!(
                        "\u{201c}{}\u{201d} will be moved to the trash. You can restore it from there until the trash is emptied.",
                        pending.name
                    )
                } else {
                    format!(
                        "\u{201c}{}\u{201d} has not been saved to a file yet. It will be discarded.",
                        pending.name
                    )
                };
                if self.dirty.contains(&note) {
                    body.push_str(
                        " It has unsaved changes; the latest version will be written to the file first, so the trashed copy is current.",
                    );
                }
                ("Delete note?", body, "Delete")
            }
            PendingDeleteKind::Folder(folder) => {
                if pending.path.is_some() {
                    let (_, notes) = self.folder_subtree(folder);
                    let contents = match notes.len() {
                        0 => "It contains no notes.".to_string(),
                        1 => "It contains 1 note.".to_string(),
                        count => format!("It contains {count} notes."),
                    };
                    (
                        "Delete folder?",
                        format!(
                            "\u{201c}{}\u{201d} and everything in it will be moved to the trash. {contents} You can restore it from there until the trash is emptied.",
                            pending.name
                        ),
                        "Delete",
                    )
                } else {
                    (
                        "Remove folder?",
                        format!(
                            "\u{201c}{}\u{201d} is not a folder on disk. It will be removed from the explorer, and anything in it will move to its parent.",
                            pending.name
                        ),
                        "Remove",
                    )
                }
            }
            PendingDeleteKind::Bulk => (
                "Delete selected items?",
                format!(
                    "{} will be moved to the trash, folders with everything in them. You can restore them from there until the trash is emptied.",
                    pending.name
                ),
                "Delete",
            ),
        };
        let hover = theme.element_hover;
        let danger = theme.danger;
        let danger_hover = theme.danger_muted;
        let card = gpui::div()
            .id("delete-confirm-card")
            .key_context(super::DIALOG_CONTEXT)
            .w(px(theme::layout::WIDTH_420))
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
                    .child(title),
            )
            .child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_BODY)
                    .text_color(theme.text_muted)
                    .child(body),
            )
            .when(!pending.attachments.is_empty(), |card| {
                let count = pending.attachments.len();
                let names = pending
                    .attachments
                    .iter()
                    .filter_map(|path| path.file_name())
                    .map(|name| name.to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join(", ");
                let ask = self.settings.delete_attachments
                    == crate::settings::DeleteAttachments::Ask;
                let checked = pending.delete_attachments;
                card.child(
                    gpui::div()
                        .id("delete-attachments-row")
                        .flex()
                        .items_start()
                        .gap(px(theme::layout::space_8()))
                        .px(px(theme::layout::space_10()))
                        .py(px(theme::layout::space_8()))
                        .rounded(px(theme::corner::radius(8.0)))
                        .bg(theme.surface_raised)
                        .border_1()
                        .border_color(theme.border_faint)
                        .when(ask, |row| {
                            row.cursor_pointer().on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.toggle_pending_delete_attachments(cx)
                                },
                            ))
                        })
                        .child(
                            gpui::div()
                                .text_size(crate::ui_tokens::TEXT_BODY)
                                .text_color(if checked {
                                    theme.accent
                                } else {
                                    theme.text_faint
                                })
                                .child(if checked { "\u{2611}" } else { "\u{2610}" }),
                        )
                        .child(
                            gpui::div()
                                .text_size(crate::ui_tokens::TEXT_SMALL)
                                .text_color(theme.text_muted)
                                .child(format!(
                                    "Also move {count} attachment{} only used here to the trash ({names}). {}",
                                    if count == 1 { "" } else { "s" },
                                    if ask {
                                        "Files & links \u{2192} Delete attachments asks each time."
                                    } else {
                                        "Files & links \u{2192} Delete attachments is set to always."
                                    }
                                )),
                        ),
                )
            })
            .child(
                stack::row()
                    .justify_end()
                    .gap(px(theme::layout::space_8()))
                    .child(
                        ui::focus::focusable(
                            theme,
                            &self.key_focus_handle("delete-cancel", cx),
                            gpui::div()
                                .id("delete-confirm-cancel")
                                .px(px(theme::layout::space_14()))
                                .py(px(theme::layout::space_7()))
                                .rounded(px(theme::corner::radius(8.0)))
                                .border_1()
                                .border_color(theme.border)
                                .hover(move |style| style.bg(hover))
                                .cursor_pointer()
                                .text_size(crate::ui_tokens::TEXT_BODY)
                                .text_color(theme.text)
                                .child("Cancel")
                                .on_click(cx.listener(|this, _, _, cx| this.cancel_delete(cx))),
                        )
                        .on_action(cx.listener(
                            |this, _: &ui::focus::Activate, _, cx| this.cancel_delete(cx),
                        )),
                    )
                    .child(
                        ui::focus::focusable(
                            theme,
                            &self.key_focus_handle("delete-confirm", cx),
                            gpui::div()
                                .id("delete-confirm-delete")
                                .border_1()
                                .border_color(gpui::transparent_black())
                                .px(px(theme::layout::space_14()))
                                .py(px(theme::layout::space_7()))
                                .rounded(px(theme::corner::radius(8.0)))
                                .bg(danger)
                                .hover(move |style| style.bg(danger_hover))
                                .cursor_pointer()
                                .text_size(crate::ui_tokens::TEXT_BODY)
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(theme.on_accent)
                                .child(confirm_label)
                                .on_click(cx.listener(|this, _, _, cx| this.confirm_delete(cx))),
                        )
                        .on_action(cx.listener(
                            |this, _: &ui::focus::Activate, _, cx| this.confirm_delete(cx),
                        )),
                    ),
            );
        gpui::div()
            .id("delete-confirm-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.scrim())
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.cancel_delete(cx)),
            )
            .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(card)
            .into_any_element()
    }

    /// MCP master switch for the open vault. Written through to
    /// `<vault>/.mindvault/state.json` immediately; a running
    /// `mindvault-mcp` re-reads it on every request, so turning this
    /// off revokes connected clients without a restart.
    pub(crate) fn toggle_mcp_enabled(&mut self, cx: &mut Context<Self>) {
        self.settings.mcp_enabled = !self.settings.mcp_enabled;
        self.persist_state(cx);
        cx.notify();
    }

    /// MCP write capability for the open vault (see
    /// `toggle_mcp_enabled`); write-through like every setting.
    pub(crate) fn toggle_mcp_allow_write(&mut self, cx: &mut Context<Self>) {
        self.settings.mcp_allow_write = !self.settings.mcp_allow_write;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn toggle_mcp_allow_destructive(&mut self, cx: &mut Context<Self>) {
        self.settings.mcp_allow_destructive = !self.settings.mcp_allow_destructive;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn toggle_mcp_allow_admin(&mut self, cx: &mut Context<Self>) {
        self.settings.mcp_allow_admin = !self.settings.mcp_allow_admin;
        self.persist_state(cx);
        cx.notify();
    }

    /// Generate a fresh MCP access token: only its SHA-256 persists;
    /// the plaintext is shown once in Settings (and copied) so the
    /// user can put it in the client config as MINDVAULT_MCP_TOKEN.
    pub(crate) fn generate_mcp_token(&mut self, cx: &mut Context<Self>) {
        let token = crate::mcp::generate_token();
        self.settings.mcp_token_hash = Some(crate::sync::sha256_hex(token.as_bytes()));
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(token.clone()));
        self.settings.mcp_token_shown = Some(token);
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn clear_mcp_token(&mut self, cx: &mut Context<Self>) {
        self.settings.mcp_token_hash = None;
        self.settings.mcp_token_shown = None;
        self.persist_state(cx);
        cx.notify();
    }
}

/// Reference #18's Copy path submenu, shared by the note,
/// explorer, attachment and folder menus. Disabled (with the
/// reason on the parent row's tooltip slot — submenus take no
/// tooltip, so the label says it) when the file has no path yet.
pub(super) fn copy_path_submenu(has_path: bool) -> menu::Item {
    menu::Item::submenu(
        if has_path {
            "Copy path"
        } else {
            "Copy path (save first)"
        },
        vec![
            menu::Item::action("as MindVault URL").with_icon(glyph::Link2),
            menu::Item::action("from vault folder").with_icon(glyph::Folder),
            menu::Item::action("from system root").with_icon(glyph::HardDrive),
        ],
    )
    .with_icon(glyph::Copy)
    .disabled(!has_path)
}

/// Submenu row -> variant, in `copy_path_submenu` order.
pub(super) fn copy_path_kind(sub: usize) -> Option<crate::commands::CopyPath> {
    match sub {
        0 => Some(crate::commands::CopyPath::AppUrl),
        1 => Some(crate::commands::CopyPath::Vault),
        2 => Some(crate::commands::CopyPath::System),
        _ => None,
    }
}
