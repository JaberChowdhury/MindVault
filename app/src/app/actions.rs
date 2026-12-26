//! `NotesApp` methods: actions.
//! Split mechanically from `app.rs` (Wave 7 architecture);
//! the methods are unchanged, only their visibility widened to
//! `pub(super)` so sibling modules and `app.rs` can call them.

use super::*;

impl NotesApp {
    // ---- actions ---------------------------------------------------------

    pub(super) fn toggle_left(
        &mut self,
        _: &ToggleLeftSidebar,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.left_open = !self.left_open;
        self.persist_state(cx);
        cx.notify();
    }

    pub(super) fn toggle_right(
        &mut self,
        _: &ToggleRightSidebar,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.right_open = !self.right_open;
        self.persist_state(cx);
        cx.notify();
    }

    pub(super) fn new_note(&mut self, _: &NewNote, _: &mut Window, cx: &mut Context<Self>) {
        self.add_note(cx);
    }

    pub(super) fn close_note(&mut self, _: &CloseNote, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(note) = self.active_note() {
            self.close(note, cx);
        }
    }

    pub(super) fn quick_switch(
        &mut self,
        _: &QuickSwitch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_switcher(window, cx);
    }

    pub(super) fn toggle_source_action(
        &mut self,
        _: &ToggleSource,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_source(cx);
    }

    pub(super) fn save(&mut self, _: &SaveNote, _: &mut Window, cx: &mut Context<Self>) {
        // Keep the dirty dot and say why on failure: a failed manual save
        // used to look exactly like a successful one (see `save_active`).
        self.save_active(cx);
    }

    pub(super) fn open_search_result(
        &mut self,
        _: &OpenSearchResult,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.filter.trim().is_empty() {
            return;
        }
        let Ok(results) = self.search_results() else {
            return;
        };
        let Some((_, target)) =
            results.get(self.search_cursor.min(results.len().saturating_sub(1)))
        else {
            return;
        };
        let target = target.clone();
        self.filter.clear();
        self.search_cursor = 0;
        self.search
            .update(cx, |field, cx| field.set_content("", cx));
        self.open_search_target(target, cx);
    }

    pub(super) fn search_next_result(
        &mut self,
        _: &SearchNextResult,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let count = self.search_results().map(|r| r.len()).unwrap_or(0);
        if count > 0 {
            self.search_cursor = (self.search_cursor + 1).min(count - 1);
            cx.notify();
        }
    }

    pub(super) fn search_previous_result(
        &mut self,
        _: &SearchPreviousResult,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search_cursor = self.search_cursor.saturating_sub(1);
        cx.notify();
    }

    pub(super) fn open_search_target(&mut self, target: SearchTarget, cx: &mut Context<Self>) {
        match target {
            SearchTarget::Note(note) => self.show(note, cx),
            SearchTarget::Pdf(path) => self.open_pdf_viewer(path, 0, cx),
        }
    }

    // ---- back and forward ------------------------------------------------

    /// The focused pane's back/forward trail. Each pane owns one
    /// (the unfocused pane's swaps in on focus), entries are note
    /// ids, and the tab's own editor state carries caret/scroll/
    /// mode — so landing back on a tab restores where you were.
    pub(super) fn history_destination(&self, back: bool) -> Option<(usize, String)> {
        let at = crate::breadcrumb::history_target(&self.history, self.history_at, back, |id| {
            self.note_index(*id).is_some()
        })?;
        let note = self.note_index(self.history[at])?;
        Some((at, self.notes[note].title.clone()))
    }

    pub(super) fn back(&mut self, cx: &mut Context<Self>) {
        if let Some((at, _)) = self.history_destination(true) {
            self.history_jump(at, cx);
        }
    }

    pub(super) fn forward(&mut self, cx: &mut Context<Self>) {
        if let Some((at, _)) = self.history_destination(false) {
            self.history_jump(at, cx);
        }
    }

    /// Jump straight to a history entry (dropdown pick).
    pub(super) fn history_jump(&mut self, at: usize, cx: &mut Context<Self>) {
        let Some(note) = self
            .history
            .get(at)
            .copied()
            .and_then(|id| self.note_index(id))
        else {
            return;
        };
        self.history_at = at;
        self.activate(note, cx);
    }

    /// Breadcrumb folder click: open the explorer on that folder —
    /// expand the chain, select it, scroll it into view.
    pub(super) fn reveal_folder_in_tree(&mut self, rel: &Path, cx: &mut Context<Self>) {
        let abs = match &self.vault_path {
            Some(vault) => vault.join(rel),
            None => rel.to_path_buf(),
        };
        let Some(folder) = self
            .folders
            .iter()
            .position(|f| f.path.as_deref() == Some(abs.as_path()))
        else {
            return;
        };
        self.left_open = true;
        self.left_view = LeftView::Files;
        let mut chain = Some(folder);
        while let Some(f) = chain {
            self.expanded.insert(f);
            chain = self.folders.get(f).and_then(|f| f.parent);
        }
        let rows = self.tree_rows();
        if let Some(index) = rows
            .iter()
            .position(|r| matches!(r.kind, TreeKind::Folder(f) if f == folder))
        {
            self.tree_cursor = index;
            self.file_list_scroll
                .scroll_to_item(index, gpui::ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    /// Direct children of a vault-relative folder, for the
    /// breadcrumb segment menu: (label, note index or folder rel).
    pub(super) fn folder_children(&self, rel: &Path) -> Vec<(String, Option<usize>, PathBuf)> {
        let abs = match &self.vault_path {
            Some(vault) => vault.join(rel),
            None => rel.to_path_buf(),
        };
        let folder = self
            .folders
            .iter()
            .position(|f| f.path.as_deref() == Some(abs.as_path()));
        let mut out: Vec<(String, Option<usize>, PathBuf)> = Vec::new();
        for (i, f) in self.folders.iter().enumerate() {
            if f.parent == folder && Some(i) != folder {
                let child_rel = match f.path.as_deref().and_then(|p| {
                    self.vault_path
                        .as_deref()
                        .and_then(|v| p.strip_prefix(v).ok())
                }) {
                    Some(r) => r.to_path_buf(),
                    None => rel.join(&f.name),
                };
                out.push((format!("{}/", f.name), None, child_rel));
            }
        }
        for (i, note) in self.notes.iter().enumerate() {
            if note.folder == folder {
                out.push((note.title.clone(), Some(i), rel.to_path_buf()));
            }
        }
        out.sort_by_key(|a| a.0.to_lowercase());
        out.truncate(30);
        out
    }

    // ---- queries ---------------------------------------------------------

    /// The stable id of the note at `index`, if there is one.
    pub(crate) fn note_id(&self, index: usize) -> Option<NoteId> {
        self.notes.get(index).map(|note| note.id)
    }

    /// Resolve a stable id to the note's current index. `None` when
    /// the note is gone (deleted, or from a previous vault) — callers
    /// prune such ids rather than landing on a different note, which
    /// is what a stale Vec index used to do.
    pub(crate) fn note_index(&self, id: NoteId) -> Option<usize> {
        if let Some(&index) = self.note_id_index.borrow().get(&id)
            && self.notes.get(index).is_some_and(|note| note.id == id)
        {
            return Some(index);
        }
        let index = self.notes.iter().position(|note| note.id == id)?;
        self.note_id_index.borrow_mut().insert(id, index);
        Some(index)
    }

    /// The active tab's note id, unresolved.
    pub(crate) fn active_note_id(&self) -> Option<NoteId> {
        self.tabs.active().copied()
    }

    pub(crate) fn active_note(&self) -> Option<usize> {
        self.active_note_id().and_then(|id| self.note_index(id))
    }

    pub(crate) fn active_note_export_info(
        &self,
    ) -> Option<(String, String, Option<std::path::PathBuf>)> {
        let note = self.active_note()?;
        let n = self.notes.get(note)?;
        // Body only: frontmatter is metadata, not PDF document content.
        Some((n.title.clone(), n.source.clone(), n.path.clone()))
    }

    pub(super) fn active_open(&self) -> Option<&OpenNote> {
        self.open.get(&self.active_note()?)
    }

    pub(super) fn window_title_text(&self) -> String {
        if self.stats_tab_active() {
            return format!("Vault statistics — {}", self.vault_name);
        }
        if let Some(kind) = self.active_note_id().and_then(|id| self.feat_tab_kind(id)) {
            return format!("{} — {}", kind.title(), self.vault_name);
        }
        match self.active_note() {
            Some(note) => format!("{} — {}", self.notes[note].title, self.vault_name),
            None => "MindVault".into(),
        }
    }

    /// Whether a note matches the explorer's filter needle (the
    /// file-tree filter, not the search panel): in-memory title/source
    /// for open notes, the vault index for everything on disk.
    pub(super) fn matches(&self, note: &Note, needle: &str) -> bool {
        needle.is_empty()
            || crate::vault_index::contains_lower(&note.title, needle)
            || crate::vault_index::contains_lower(&note.source, needle)
            || note
                .path
                .as_deref()
                .is_some_and(|path| self.index.matches_path(path, needle))
    }

    /// Ranked search over the whole vault (see `search.rs`): BM25 +
    /// Obsidian operators over the vault index, in-memory buffers for
    /// open/unsaved notes (so live edits are findable before save),
    /// and extracted PDF text. The engine syncs incrementally — the
    /// sync key folds in the vault index revision, so watcher/save
    /// updates re-tokenise only the notes that changed, and the
    /// persisted index in `.mindvault/` is refreshed on change.
    pub(super) fn search_results(&self) -> Result<Vec<(crate::search::Hit, SearchTarget)>, String> {
        let query = crate::search::parse_query(self.filter.trim())?;
        let root = self.vault_path.as_deref();
        let no_strings: Vec<String> = Vec::new();
        let no_headings: Vec<(u8, String)> = Vec::new();
        let mut rels: Vec<String> = Vec::new();
        let mut pdf_titles: Vec<String> = Vec::new();
        let mut targets: HashMap<String, SearchTarget> = HashMap::new();
        for (index, note) in self.notes.iter().enumerate() {
            let rel = match &note.path {
                Some(path) => crate::search::rel_path(root, path),
                None => note.title.clone(),
            };
            // Excluded files are left out of search, index or not.
            if !self.path_excluded(note.path.as_deref()) {
                targets.insert(rel.clone(), SearchTarget::Note(index));
            }
            rels.push(rel);
        }
        let pdf_attachments: Vec<usize> = self
            .attachments
            .iter()
            .enumerate()
            .filter(|(_, a)| {
                a.kind == crate::attachments::Kind::Pdf && !self.path_excluded(Some(&a.path))
            })
            .map(|(index, _)| index)
            .collect();
        for &index in &pdf_attachments {
            let attachment = &self.attachments[index];
            let rel = crate::search::rel_path(root, &attachment.path);
            targets.insert(rel.clone(), SearchTarget::Pdf(attachment.path.clone()));
            rels.push(rel);
            pdf_titles.push(
                attachment
                    .path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or("PDF")
                    .to_string(),
            );
        }
        let mut docs: Vec<crate::search::DocRef<'_>> = Vec::new();
        for (index, note) in self.notes.iter().enumerate() {
            if self.path_excluded(note.path.as_deref()) {
                continue;
            }
            let indexed = note.path.as_deref().and_then(|path| self.index.get(path));
            let loaded = self.open.contains_key(&index)
                || !note.source.is_empty()
                || self.dirty.contains(&index);
            match (indexed, loaded) {
                (Some(entry), false) => {
                    docs.push(crate::search::DocRef::from_indexed(entry, &rels[index]));
                }
                _ => {
                    // Open/unsaved (or index still building): the
                    // in-memory buffer is the truth; aliases/tags/
                    // headings still come from the index when present.
                    docs.push(crate::search::DocRef {
                        path: note.path.as_deref().unwrap_or(Path::new("")),
                        rel_path: &rels[index],
                        title: &note.title,
                        body: &note.source,
                        frontmatter: note.frontmatter.as_deref(),
                        aliases: indexed.map(|e| &e.aliases).unwrap_or(&no_strings),
                        tags: indexed.map(|e| &e.tags).unwrap_or(&no_strings),
                        headings: indexed.map(|e| &e.headings).unwrap_or(&no_headings),
                        kind: crate::search::DocKind::Note,
                    });
                }
            }
        }
        for (slot, &index) in pdf_attachments.iter().enumerate() {
            let attachment = &self.attachments[index];
            docs.push(crate::search::DocRef {
                path: &attachment.path,
                rel_path: &rels[self.notes.len() + slot],
                title: &pdf_titles[slot],
                body: "",
                frontmatter: None,
                aliases: &no_strings,
                tags: &no_strings,
                headings: &no_headings,
                kind: crate::search::DocKind::Pdf,
            });
        }
        // Sync key: vault index revision (watcher/saves), document
        // counts, and a hash of loaded buffers (unsaved edits).
        let mut key = self.index.revision().wrapping_mul(0x9e37_79b9_7f4a_7c15);
        key ^= (self.notes.len() as u64).rotate_left(17);
        key ^= (pdf_attachments.len() as u64).rotate_left(41);
        for note in &self.notes {
            if !note.source.is_empty() {
                for &byte in note.source.as_bytes() {
                    key = (key ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
                }
            }
        }
        let sort = if self.settings.search_sort_title {
            crate::search::SortMode::Title
        } else {
            crate::search::SortMode::Relevance
        };
        let mut engine = self.search_engine.borrow_mut();
        engine.sync(key, root, &docs, true);
        let hits = engine.search(&query, &docs, sort, 200);
        drop(engine);
        Ok(hits
            .into_iter()
            .filter_map(|hit| {
                targets
                    .get(&hit.rel_path)
                    .cloned()
                    .map(|target| (hit, target))
            })
            .collect())
    }

    /// Notes linking to `note`. The vault index resolves wikilink and
    /// markdown-link targets (title, stem, frontmatter alias, or
    /// vault-relative path, case-insensitive) across every note on
    /// disk, opened or not; the in-memory scan remains as a fallback
    /// for unsaved edits and notes with no file yet.
    pub(super) fn backlinks(&self, note: usize) -> Vec<usize> {
        let Some(target) = self.notes.get(note) else {
            return Vec::new();
        };
        // One path->index map per call: a linear scan per result
        // is O(results x notes) — a hub note at 10k notes paid a
        // million path compares.
        let by_path: HashMap<&Path, usize> = self
            .notes
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| entry.path.as_deref().map(|path| (path, index)))
            .collect();
        let mut found: HashSet<usize> = self
            .index
            .backlinks(&target.title, target.path.as_deref())
            .iter()
            .filter_map(|path| by_path.get(path.as_path()).copied())
            .filter(|index| *index != note)
            .collect();
        let title = &target.title;
        let markers = [
            format!("[[{title}]]"),
            format!("[[{title}|"),
            format!("[[{title}#"),
            format!("[[{title}^"),
        ];
        for (index, other) in self.notes.iter().enumerate() {
            if index != note
                && !other.source.is_empty()
                && markers.iter().any(|marker| other.source.contains(marker))
            {
                found.insert(index);
            }
        }
        let mut out: Vec<usize> = found.into_iter().collect();
        out.sort_unstable();
        out
    }

    pub(super) fn outline(&self, note: usize, cx: &App) -> Vec<(usize, u8, String)> {
        let Some(open) = self.open.get(&note) else {
            return Vec::new();
        };
        let document = open.document.read(cx);
        // In a text-buffer mode the document is one fence; the outline
        // reads the source as parsed, whose block indices
        // `jump_to` resolves back into the buffer.
        let parsed;
        let blocks = if open.editor.read(cx).is_text_buffer() {
            parsed = markdown::parse(&document.source());
            &parsed.blocks
        } else {
            &document.doc().blocks
        };
        blocks
            .iter()
            .enumerate()
            .filter_map(|(index, block)| {
                if let markdown::BlockKind::Heading { level, text } = &block.kind {
                    Some((index, *level, text.text.clone()))
                } else {
                    None
                }
            })
            .collect()
    }
}
