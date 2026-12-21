//! `NotesApp` methods: vault-wide search & replace (see
//! `crate::vault_replace` for the pure half, the dialog, and the
//! data-safety contract). This is the wiring that has to respect the
//! live buffers: dirty notes are edited in place and stay dirty,
//! clean open notes are edited and saved through the ordinary save
//! path, closed notes are rewritten on disk atomically — each only
//! after the preview's hash re-verifies and a pre-replace snapshot
//! lands in file recovery.

use super::*;

use crate::vault_replace::{
    FilePreview, MAX_PREVIEW_FILES, MAX_PREVIEW_MATCHES, Region, VaultReplaceState,
    apply_to_closed_file, apply_to_text, preview_file, selected_body_edits, snapshot_before,
};

impl NotesApp {
    pub(crate) fn vault_replace_state(&self) -> &VaultReplaceState {
        &self.vault_replace
    }

    /// Open the dialog. The find bar's query seeds an empty find
    /// field (the usual path: find in one note, then fix the vault).
    pub(crate) fn open_vault_replace(&mut self, cx: &mut Context<Self>) {
        if self.vault_path.is_none() {
            self.show_notice("Open a vault first", cx);
            return;
        }
        if self.vault_replace.query.read(cx).content().is_empty() {
            let seed = self.find.query.read(cx).content().to_string();
            if !seed.is_empty() {
                self.vault_replace
                    .query
                    .update(cx, |field, cx| field.set_content(seed, cx));
            }
        }
        self.vault_replace.open = true;
        self.vault_replace.focus_next = true;
        cx.notify();
    }

    pub(crate) fn close_vault_replace(&mut self, cx: &mut Context<Self>) {
        if self.vault_replace.open {
            self.vault_replace.open = false;
            cx.notify();
        }
    }

    /// A dialog field changed: the preview no longer describes the
    /// fields on screen, so it goes. Apply can only run on a preview
    /// computed from exactly what is shown.
    pub(crate) fn vault_replace_fields_changed(&mut self, cx: &mut Context<Self>) {
        if !self.vault_replace.previewed {
            return;
        }
        // Only a real divergence discards the preview: the change
        // echo of seeding the fields (find-bar query, screenshot
        // hook) arrives after the preview it seeded.
        let current = (
            self.vault_replace.query.read(cx).content().to_string(),
            self.vault_replace
                .replacement
                .read(cx)
                .content()
                .to_string(),
            self.vault_replace.filter.read(cx).content().to_string(),
            self.vault_replace.options,
        );
        if self.vault_replace.previewed_for.as_ref() != Some(&current) {
            self.vault_replace.invalidate();
            cx.notify();
        }
    }

    pub(crate) fn toggle_vault_replace_option(&mut self, option: &str, cx: &mut Context<Self>) {
        let options = &mut self.vault_replace.options;
        match option {
            "case" => options.find.case_sensitive = !options.find.case_sensitive,
            "regex" => options.find.regex = !options.find.regex,
            "word" => options.find.whole_word = !options.find.whole_word,
            "frontmatter" => options.include_frontmatter = !options.include_frontmatter,
            "code" => options.include_code = !options.include_code,
            _ => return,
        }
        self.vault_replace.invalidate();
        cx.notify();
    }

    pub(crate) fn toggle_vault_replace_file(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(file) = self.vault_replace.preview.get_mut(index)
            && file.blocked.is_none()
        {
            file.included = !file.included;
            cx.notify();
        }
    }

    pub(crate) fn toggle_vault_replace_match(
        &mut self,
        file_index: usize,
        match_index: usize,
        cx: &mut Context<Self>,
    ) {
        if let Some(file) = self.vault_replace.preview.get_mut(file_index)
            && file.blocked.is_none()
            && file.included
            && let Some(m) = file.matches.get_mut(match_index)
        {
            m.included = !m.included;
            cx.notify();
        }
    }

    pub(crate) fn set_vault_replace_all(&mut self, included: bool, cx: &mut Context<Self>) {
        for file in &mut self.vault_replace.preview {
            if file.blocked.is_some() {
                continue;
            }
            file.included = included;
            for m in &mut file.matches {
                m.included = included;
            }
        }
        cx.notify();
    }

    /// Enter in a dialog field refreshes the preview; Escape closes.
    pub(crate) fn on_vault_replace_confirm(
        &mut self,
        _: &crate::vault_replace::VaultReplaceConfirm,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.refresh_vault_replace_preview(cx);
    }

    pub(crate) fn on_vault_replace_dismiss(
        &mut self,
        _: &crate::vault_replace::VaultReplaceDismiss,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_vault_replace(cx);
    }

    /// Scan the vault and build the preview. Candidates are the
    /// explorer's path-backed notes union the vault index's paths
    /// (a note the scan capped out of the explorer is still in the
    /// index, and must not silently escape a vault-wide replace).
    /// Open/dirty notes preview from their live buffer; everything
    /// else is read fresh from disk — the index's possibly truncated
    /// bodies are never a rewrite source. Writes nothing.
    pub(crate) fn refresh_vault_replace_preview(&mut self, cx: &mut Context<Self>) {
        self.vault_replace.message = None;
        self.refresh_vault_replace_preview_inner(cx);
    }

    fn refresh_vault_replace_preview_inner(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            self.vault_replace.error = Some("Open a vault first".to_string());
            cx.notify();
            return;
        };
        let query = self.vault_replace.query.read(cx).content().to_string();
        let replacement = self
            .vault_replace
            .replacement
            .read(cx)
            .content()
            .to_string();
        let filter_text = self.vault_replace.filter.read(cx).content().to_string();
        let options = self.vault_replace.options;

        self.vault_replace.invalidate();
        if query.is_empty() {
            self.vault_replace.error = Some("Type text to find first".to_string());
            cx.notify();
            return;
        }
        // Surface a bad regex before scanning the vault for it.
        if let Err(error) =
            crate::find_replace::replacements("", &query, &replacement, options.find)
        {
            self.vault_replace.error = Some(error);
            cx.notify();
            return;
        }
        let filter = if filter_text.trim().is_empty() {
            None
        } else {
            match crate::search::parse_query(filter_text.trim()) {
                Ok(parsed) => Some(parsed),
                Err(error) => {
                    self.vault_replace.error = Some(format!("File filter: {error}"));
                    cx.notify();
                    return;
                }
            }
        };

        // Candidate paths, deduplicated, in a stable order.
        let mut candidates: std::collections::BTreeMap<PathBuf, Option<usize>> =
            std::collections::BTreeMap::new();
        for (index, note) in self.notes.iter().enumerate() {
            if let Some(path) = &note.path {
                candidates.insert(path.clone(), Some(index));
            }
        }
        for path in self.index.paths() {
            candidates.entry(path).or_insert(None);
        }

        let no_strings: Vec<String> = Vec::new();
        let no_headings: Vec<(u8, String)> = Vec::new();
        let mut preview: Vec<FilePreview> = Vec::new();
        let mut scanned = 0usize;
        let mut total_matches = 0usize;
        let mut truncated = false;
        let mut skipped: Vec<String> = Vec::new();
        let mut skipped_total = 0usize;
        let note_skipped = |skipped: &mut Vec<String>, total: &mut usize, message: String| {
            *total += 1;
            if skipped.len() < 5 {
                skipped.push(message);
            }
        };

        for (path, note) in candidates {
            if preview.len() >= MAX_PREVIEW_FILES || total_matches >= MAX_PREVIEW_MATCHES {
                truncated = true;
                break;
            }
            let rel_path = crate::search::rel_path(Some(&vault), &path);
            let open = note.is_some_and(|note| self.open.contains_key(&note));
            let dirty = note.is_some_and(|note| self.dirty.contains(&note));
            let blocked = if path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(".excalidraw.md"))
            {
                // The markdown face carries the drawing JSON; a text
                // replace could corrupt the drawing. Left alone.
                Some("drawing file — left alone".to_string())
            } else {
                note.and_then(|note| {
                    if self.conflicts.contains(&note) {
                        Some(
                            "changed on disk since it was opened — resolve the conflict first"
                                .to_string(),
                        )
                    } else if self.missing.contains(&note) {
                        Some("file is missing on disk — left alone".to_string())
                    } else {
                        None
                    }
                })
            };

            // The text the preview (and later the hash check) is
            // about: the live buffer for open/dirty notes, fresh
            // disk bytes for everything else.
            let (frontmatter, body) = if open || dirty {
                let Some(note) = note else { continue };
                self.commit(note, cx);
                (
                    self.notes[note].frontmatter.clone(),
                    self.notes[note].source.clone(),
                )
            } else {
                match std::fs::read_to_string(&path) {
                    Ok(raw) => {
                        if raw.len() > crate::recovery::MAX_SNAPSHOT_BYTES {
                            note_skipped(
                                &mut skipped,
                                &mut skipped_total,
                                format!("{rel_path} (too large to snapshot)"),
                            );
                            continue;
                        }
                        crate::frontmatter::split(&raw)
                    }
                    Err(error) => {
                        note_skipped(
                            &mut skipped,
                            &mut skipped_total,
                            format!("{rel_path} ({error})"),
                        );
                        continue;
                    }
                }
            };

            scanned += 1;
            // A buffer too large to snapshot cannot be replaced
            // safely; show it blocked rather than failing at Apply.
            let blocked = blocked.or_else(|| {
                let size = frontmatter.as_deref().map_or(0, str::len) + body.len();
                (size > crate::recovery::MAX_SNAPSHOT_BYTES)
                    .then(|| "too large to snapshot — left alone".to_string())
            });

            if let Some(filter) = &filter {
                let indexed = self.index.get(&path);
                let title = note
                    .and_then(|note| self.notes.get(note))
                    .map(|note| note.title.clone())
                    .or_else(|| indexed.map(|entry| entry.title.clone()))
                    .unwrap_or_default();
                let doc = crate::search::DocRef {
                    path: &path,
                    rel_path: &rel_path,
                    title: &title,
                    body: &body,
                    frontmatter: frontmatter.as_deref(),
                    aliases: indexed.map(|e| &e.aliases).unwrap_or(&no_strings),
                    tags: indexed.map(|e| &e.tags).unwrap_or(&no_strings),
                    headings: indexed.map(|e| &e.headings).unwrap_or(&no_headings),
                    kind: crate::search::DocKind::Note,
                };
                if !filter.matches_doc(&doc) {
                    continue;
                }
            }

            match preview_file(
                path,
                rel_path.clone(),
                note,
                open,
                dirty,
                blocked,
                frontmatter.as_deref(),
                &body,
                &query,
                &replacement,
                options,
            ) {
                Ok(Some(file)) => {
                    total_matches += file.matches.len();
                    preview.push(file);
                }
                Ok(None) => {}
                Err(error) => {
                    self.vault_replace.error = Some(error);
                    cx.notify();
                    return;
                }
            }
        }

        // Most matches first, then path — the files that matter are
        // at the top of a long preview.
        preview.sort_by(|a, b| {
            b.matches
                .len()
                .cmp(&a.matches.len())
                .then_with(|| a.rel_path.cmp(&b.rel_path))
        });

        self.vault_replace.preview = preview;
        self.vault_replace.previewed = true;
        self.vault_replace.previewed_for = Some((query, replacement, filter_text, options));
        self.vault_replace.scanned = scanned;
        self.vault_replace.truncated = truncated;
        self.vault_replace.skipped = skipped;
        self.vault_replace.skipped_total = skipped_total;
        cx.notify();
    }

    /// Replace exactly the confirmed matches. Every file is
    /// re-verified against its preview hash and snapshotted before
    /// it changes (see `crate::vault_replace` module docs); a file
    /// that fails any check is skipped with a reason, never
    /// half-replaced. The dialog stays open with the outcome and a
    /// fresh preview, so what remains is what is shown.
    pub(crate) fn apply_vault_replace(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        let query = self.vault_replace.query.read(cx).content().to_string();
        let replacement = self
            .vault_replace
            .replacement
            .read(cx)
            .content()
            .to_string();
        let options = self.vault_replace.options;
        // The fields must still be exactly what was previewed: a
        // keystroke whose change event has not landed yet must not
        // smuggle a different replacement into a confirmed preview.
        let filter_text = self.vault_replace.filter.read(cx).content().to_string();
        if self.vault_replace.previewed_for
            != Some((query.clone(), replacement.clone(), filter_text, options))
        {
            self.vault_replace.invalidate();
            self.vault_replace.error =
                Some("The fields changed since the preview — preview again".to_string());
            cx.notify();
            return;
        }
        let files = std::mem::take(&mut self.vault_replace.preview);
        self.vault_replace.previewed = false;

        let mut replaced = 0usize;
        let mut written_files = 0usize;
        let mut buffer_files = 0usize;
        let mut problems: Vec<String> = Vec::new();

        for file in &files {
            if file.selected_count() == 0 {
                continue;
            }
            match self.apply_vault_replace_file(&vault, file, &query, &replacement, options, cx) {
                Ok((count, written)) => {
                    replaced += count;
                    if written {
                        written_files += 1;
                    } else {
                        buffer_files += 1;
                    }
                }
                Err(problem) => problems.push(problem),
            }
        }

        if written_files > 0 {
            self.refresh_git_status(cx);
        }
        self.schedule_recovery_sync(cx);

        let mut message = format!(
            "Replaced {replaced} match{} in {} file{}",
            if replaced == 1 { "" } else { "es" },
            written_files + buffer_files,
            if written_files + buffer_files == 1 {
                ""
            } else {
                "s"
            },
        );
        if written_files > 0 {
            message.push_str(&format!(" ({written_files} written to disk"));
            if buffer_files > 0 {
                message.push_str(&format!(
                    ", {buffer_files} edited in unsaved buffers — save to keep)"
                ));
            } else {
                message.push(')');
            }
        } else if buffer_files > 0 {
            message.push_str(" (edited in unsaved buffers — save to keep)");
        }
        message.push_str(
            ". A snapshot of every changed file was taken first: restore one from \
             File recovery, or undo in an open note (Ctrl/Cmd+Z).",
        );
        if !problems.is_empty() {
            message.push_str(&format!(
                " {} skipped: {}",
                problems.len(),
                problems.join("; ")
            ));
        }
        self.vault_replace.message = Some(message);
        // Fresh preview of what remains (a replacement can itself
        // match the query; the user sees that rather than guessing).
        self.refresh_vault_replace_preview_inner(cx);
    }

    /// One confirmed file. `Ok((count, written_to_disk))`.
    fn apply_vault_replace_file(
        &mut self,
        vault: &Path,
        file: &FilePreview,
        query: &str,
        replacement: &str,
        options: crate::vault_replace::ReplaceOptions,
        cx: &mut Context<Self>,
    ) -> Result<(usize, bool), String> {
        // Re-resolve by path, never by the preview's index: notes
        // can shift under a watcher event while the dialog is open,
        // and editing the wrong buffer is the one unforgivable bug
        // here. The hash check below is the second lock.
        let note = self
            .note_index_for_path(&file.path)
            .filter(|note| self.notes.get(*note).is_some());
        let open = note.is_some_and(|note| self.open.contains_key(&note));
        let dirty = note.is_some_and(|note| self.dirty.contains(&note));

        if !open && !dirty {
            // Closed: the pure path re-reads, hash-verifies,
            // snapshots and atomically writes. Bookkeeping after.
            let count = apply_to_closed_file(vault, file, query, replacement, options)?;
            if count > 0 {
                if let Ok(raw) = std::fs::read_to_string(&file.path) {
                    let hash = crate::watcher::content_hash(raw.as_bytes());
                    self.own_writes.record_write(&file.path, hash);
                    self.disk_hashes.insert(file.path.clone(), hash);
                }
                self.index_path_from_disk(&file.path);
                if let Some(note) = note {
                    // Any resident copy is stale now; disk is truth.
                    self.evict_closed_source(note);
                }
            }
            return Ok((count, true));
        }

        let Some(note) = note else {
            return Err(format!("{}: note is no longer open", file.rel_path));
        };
        if self.conflicts.contains(&note) {
            return Err(format!("{}: changed on disk — left alone", file.rel_path));
        }
        if self.missing.contains(&note) {
            return Err(format!("{}: file is missing — left alone", file.rel_path));
        }
        self.commit(note, cx);
        let frontmatter = self.notes[note].frontmatter.clone();
        let body = self.notes[note].source.clone();
        let full = frontmatter::join(frontmatter.as_deref(), &body);
        if crate::watcher::content_hash(full.as_bytes()) != file.source_hash {
            return Err(format!(
                "{} changed since the preview — left alone; refresh the preview",
                file.rel_path
            ));
        }
        // Snapshot the exact buffer being replaced (for a dirty note
        // that is the unsaved text — the version a restore should
        // bring back).
        snapshot_before(vault, file, &full)?;

        // Body edits through the document: one undo step, and the
        // edit subscription syncs the buffer + marks it dirty.
        let edits = selected_body_edits(file);
        let mut count = 0usize;
        if !edits.is_empty() {
            let Some(open_note) = self.open.get(&note) else {
                return Err(format!("{}: note is no longer open", file.rel_path));
            };
            let document = open_note.document.clone();
            let revision = document.read(cx).revision();
            let source_edits: Vec<editor::SourceEdit> = edits
                .iter()
                .map(|(range, text)| editor::SourceEdit::new(range.clone(), text.clone()))
                .collect();
            document
                .update(cx, |document, cx| {
                    document.apply(revision, &source_edits, cx)
                })
                .map_err(|error| format!("{}: replace failed ({error:?})", file.rel_path))?;
            count += edits.len();
            self.commit(note, cx);
        }
        // Frontmatter has no document; it is replaced in the note's
        // stored block (only reachable when the user included it).
        let frontmatter_selected = file
            .matches
            .iter()
            .filter(|m| m.included && m.region == Region::Frontmatter)
            .count();
        if frontmatter_selected > 0 {
            let (new_frontmatter, _, frontmatter_count) =
                apply_to_text(frontmatter.as_deref(), "", &frontmatter_only(file));
            self.notes[note].frontmatter = new_frontmatter;
            count += frontmatter_count;
            if edits.is_empty() {
                // No document edit fired the subscription; mark the
                // buffer dirty the ordinary way.
                self.on_note_edited(note, cx);
            }
        }
        if count == 0 {
            return Ok((0, false));
        }
        self.find_note_edited(note, cx);
        self.refresh_spellcheck(note, cx);

        if dirty {
            // Never write a dirty buffer behind the user's back: it
            // stays dirty and the next save carries the replacement.
            self.dirty.insert(note);
            self.schedule_recovery_sync(cx);
            return Ok((count, false));
        }
        // Clean open note: save through the ordinary path (conflict
        // check, atomic write, watcher bookkeeping, index).
        match self.save_note(note, cx) {
            Ok(()) => Ok((count, true)),
            Err(error) => Err(format!(
                "{}: replaced in the buffer but not saved ({error})",
                file.rel_path
            )),
        }
    }
}

/// A copy of `file` carrying only its frontmatter matches, for
/// [`apply_to_text`] on the stored block alone.
fn frontmatter_only(file: &FilePreview) -> FilePreview {
    let mut copy = file.clone();
    copy.matches.retain(|m| m.region == Region::Frontmatter);
    copy
}
