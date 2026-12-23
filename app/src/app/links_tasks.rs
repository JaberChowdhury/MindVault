//! `NotesApp` methods: links tasks.
//! Split mechanically from `app.rs` (Wave 7 architecture);
//! the methods are unchanged, only their visibility widened to
//! `pub(super)` so sibling modules and `app.rs` can call them.

use super::*;

impl NotesApp {
    // ---- wikilinks -------------------------------------------------------

    /// Every note a wikilink can name, in explorer order: title, the
    /// vault-relative path that disambiguates a shared title, and the
    /// frontmatter aliases the index parsed.
    /// The link spelling Settings -> Files & links asks for,
    /// relative to the active note's folder.
    pub(crate) fn link_format(&self) -> crate::wikilinks::LinkFormat {
        let from_dir = self
            .active_note()
            .and_then(|note| self.notes.get(note))
            .and_then(|note| note.path.as_ref())
            .and_then(|path| {
                let vault = self.vault_path.as_deref()?;
                let relative = path.parent()?.strip_prefix(vault).ok()?;
                Some(
                    relative
                        .components()
                        .filter_map(|component| component.as_os_str().to_str())
                        .collect::<Vec<_>>()
                        .join("/"),
                )
            })
            .unwrap_or_default();
        crate::wikilinks::LinkFormat {
            wikilinks: self.settings.use_wikilinks,
            style: self.settings.link_path_style,
            from_dir,
        }
    }

    pub(crate) fn wikilink_candidates(&self) -> Vec<crate::wikilinks::Candidate> {
        self.notes
            .iter()
            .map(|note| {
                let relative = note.path.as_deref().and_then(|path| {
                    let vault = self.vault_path.as_deref()?;
                    let relative = path.strip_prefix(vault).ok()?;
                    let relative = relative.with_extension("");
                    Some(
                        relative
                            .components()
                            .filter_map(|component| component.as_os_str().to_str())
                            .collect::<Vec<_>>()
                            .join("/"),
                    )
                });
                let aliases = note
                    .path
                    .as_deref()
                    .and_then(|path| self.index.get(path))
                    .map(|entry| entry.aliases.clone())
                    .unwrap_or_default();
                crate::wikilinks::Candidate {
                    title: note.title.clone(),
                    relative,
                    aliases,
                }
            })
            .collect()
    }

    // ---- tasks (see `tasks.rs`) -------------------------------------------

    pub(crate) fn task_notice(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.show_notice(message, cx);
    }

    pub(crate) fn ensure_task_note_open(&mut self, note: usize, cx: &mut Context<Self>) {
        self.ensure_open(note, cx);
    }

    /// Replace a note's body through its editor document: one undo
    /// step, dirty/autosave/index exactly as a typed edit. `false`
    /// when the note or its document is gone.
    pub(crate) fn apply_task_source(
        &mut self,
        note: usize,
        new_source: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        self.ensure_open(note, cx);
        let Some(open) = self.open.get(&note) else {
            return false;
        };
        let document = open.document.clone();
        let (revision, current) = {
            let document = document.read(cx);
            (document.revision(), document.source())
        };
        let Some(edit) = editor::SourceEdit::between(&current, new_source) else {
            return true;
        };
        document
            .update(cx, |document, cx| document.apply(revision, &[edit], cx))
            .is_ok()
    }

    /// Open the note a task lives in (by path, else untitled title).
    pub(crate) fn open_task_note(
        &mut self,
        path: Option<&Path>,
        title: &str,
        cx: &mut Context<Self>,
    ) {
        let found = match path {
            Some(path) => self.note_index_for_path(path),
            None => self
                .notes
                .iter()
                .position(|note| note.path.is_none() && note.title == title),
        };
        match found {
            Some(note) => self.show(note, cx),
            None => self.show_notice("That task's note is no longer in the vault", cx),
        }
    }

    /// The active note and the 0-based body line the caret is on.
    pub(crate) fn active_cursor_line(&self, cx: &App) -> Option<(usize, usize)> {
        let note = self.active_note()?;
        let open = self.open.get(&note)?;
        let selection = open.editor.read(cx).selection();
        let offset = match open.editor.read(cx).mode() {
            Mode::Source | Mode::LivePreview => selection.head.offset,
            Mode::Blocks => {
                let marks = <App as markdown::AppExt>::marks(cx);
                let (_source, offsets) = markdown::serialize_at_many(
                    open.document.read(cx).doc(),
                    &[selection.head],
                    &marks,
                );
                offsets.first().copied().flatten()?
            }
        };
        let source = self.notes.get(note)?.source.clone();
        // The offset comes from the editor's serialization; clamp it to
        // a char boundary so slicing can never panic on multi-byte text.
        let mut offset = offset.min(source.len());
        while offset > 0 && !source.is_char_boundary(offset) {
            offset -= 1;
        }
        Some((note, source[..offset].matches('\n').count()))
    }

    /// A clicked wikilink: open the note it names (creating it when it does
    /// not exist yet, as Obsidian does), then jump to its heading or block.
    pub(crate) fn open_wikilink(
        &mut self,
        target: &markdown::Wikilink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let note = target.note();
        if crate::excalidraw::is_drawing_name(note) {
            // `[[Sketch.excalidraw]]`: the note behind it, opened as
            // a drawing. Resolve by title (Sketch.excalidraw) first,
            // then by vault file name.
            let candidates = self.wikilink_candidates();
            if let Some(found) = crate::wikilinks::resolve(note, &candidates) {
                self.show(found, cx);
            } else if let Some(path) = self
                .notes
                .iter()
                .filter_map(|entry| entry.path.clone())
                .find(|path| {
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| {
                            name.eq_ignore_ascii_case(&format!("{note}.md"))
                                || name.eq_ignore_ascii_case(note)
                        })
                })
            {
                self.open_drawing_path(path, cx);
            } else {
                self.show_notice(format!("No drawing in the vault matches [[{note}]]"), cx);
            }
            return;
        }
        if crate::wikilinks::is_attachment(note) {
            let page = crate::pdf_viewer::page_from_fragment(target.fragment()).unwrap_or(0);
            self.open_wikilink_attachment(note, page, cx);
            return;
        }
        if note.is_empty() {
            // `[[#heading]]` names this note.
            if let Some(active) = self.active_note() {
                self.jump_to_fragment(active, target, window, cx);
            }
            return;
        }
        let candidates = self.wikilink_candidates();
        match crate::wikilinks::resolve(note, &candidates) {
            Some(found) => {
                self.show(found, cx);
                self.jump_to_fragment(found, target, window, cx);
            }
            None => self.create_note_for_wikilink(note, cx),
        }
    }

    /// An attachment wikilink or embed header (`[[pic.png]]`,
    /// `![[report.pdf]]`): an image opens in the in-app preview, anything
    /// else in its own app, and a name no vault file answers to is a
    /// notice, not silence.
    pub(super) fn open_wikilink_attachment(
        &mut self,
        note: &str,
        page: usize,
        cx: &mut Context<Self>,
    ) {
        let base = self.active_note().and_then(|active| self.note_dir(active));
        match crate::embeds::find_attachment(self, note, base.as_deref()) {
            Some(path) if crate::attachments::classify(&path) == crate::attachments::Kind::Pdf => {
                self.open_pdf_viewer(path, page, cx);
            }
            Some(path)
                if matches!(
                    crate::attachments::classify(&path),
                    crate::attachments::Kind::Image
                        | crate::attachments::Kind::Audio
                        | crate::attachments::Kind::Video
                ) =>
            {
                self.history_tab_active = false;
                self.pdf_viewer = None;
                self.open_media_preview(path, cx);
            }
            Some(path) if crate::todo_format::is_todo_path(&path) => self.open_todo_path(path, cx),
            Some(path) if crate::attachments::classify(&path) == crate::attachments::Kind::Base => {
                self.open_base_path(path, cx)
            }
            Some(path)
                if crate::attachments::classify(&path) == crate::attachments::Kind::Canvas =>
            {
                self.open_canvas_path(path, cx)
            }
            Some(path) => self.open_path_in_default_app(&path, cx),
            None => self.show_notice(format!("No file in the vault matches [[{note}]]"), cx),
        }
    }

    /// Create the note an unresolved wikilink names and open it. A
    /// destination with folders creates them; one that would leave the
    /// vault is refused with a notice rather than written.
    pub(crate) fn create_note_for_wikilink(&mut self, note: &str, cx: &mut Context<Self>) {
        let title = note
            .trim()
            .trim_end_matches(".md")
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .trim()
            .to_string();
        let Some(vault) = self.vault_path.clone() else {
            // No vault: the note lives in memory, like `add_note`'s.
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
            return;
        };
        let Some(path) = crate::wikilinks::create_path(&vault, note) else {
            self.show_notice(format!("[[{note}]] does not name a note in this vault"), cx);
            return;
        };
        // `[[Board.todo]]` / switcher `Board.todo` creates and
        // opens a board with the basic JSON, never a note.
        if crate::todo_format::is_todo_path(&path) {
            if !path.is_file() {
                if let Some(parent) = path.parent()
                    && let Err(error) = std::fs::create_dir_all(parent)
                {
                    self.show_notice(format!("Could not create [[{note}]]: {error}"), cx);
                    return;
                }
                let board = crate::todo_format::TodoBoard::new(
                    crate::todo_format::todo_title_for_path(&path),
                );
                let bytes = board.to_bytes();
                self.own_writes
                    .record_write(&path, crate::watcher::content_hash(&bytes));
                if let Err(error) = crate::save::atomic_write_bytes(&path, &bytes) {
                    self.show_notice(format!("Could not create [[{note}]]: {error}"), cx);
                    return;
                }
            }
            self.register_todo_attachment(&path);
            self.open_todo_path(path, cx);
            return;
        }
        if let Some(existing) = self.note_index_for_path(&path) {
            self.show(existing, cx);
            return;
        }
        let exists = path.is_file();
        if !exists {
            if let Some(parent) = path.parent()
                && let Err(error) = std::fs::create_dir_all(parent)
            {
                self.show_notice(format!("Could not create [[{note}]]: {error}"), cx);
                return;
            }
            let source = format!("# {title}\n\n");
            let hash = crate::watcher::content_hash(source.as_bytes());
            self.own_writes.record_write(&path, hash);
            if let Err(error) = crate::save::atomic_write(&path, &source) {
                self.show_notice(format!("Could not create [[{note}]]: {error}"), cx);
                return;
            }
            self.disk_hashes.insert(path.clone(), hash);
        }
        let folder = self.ensure_folder_for_path(&path);
        let id = self.notes.len();
        self.index_path_from_disk(&path);
        self.notes.push(Note {
            id: NoteId::next(),
            title,
            // An existing file the scan missed is read lazily by `ensure_open`.
            source: if exists {
                String::new()
            } else {
                let stem = path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or_default();
                format!("# {stem}\n\n")
            },
            folder,
            path: Some(path),
            frontmatter: None,
        });
        self.refresh_git_status(cx);
        self.show(id, cx);
    }

    /// Scroll `note` (already shown) to the named heading — the quick
    /// switcher's `note#heading` jump. A heading that names nothing
    /// there (renamed since the snapshot) is a notice, not silence.
    pub(crate) fn jump_to_heading(
        &mut self,
        note: usize,
        heading: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let found = self
            .outline(note, cx)
            .into_iter()
            .find_map(|(block, _, text)| {
                (text.eq_ignore_ascii_case(heading)
                    || markdown::doc::slug(&text) == markdown::doc::slug(heading))
                .then_some(block)
            });
        match found {
            Some(block) => self.jump_to(block, window, cx),
            None => self.show_notice(
                format!("No heading \"{heading}\" in {}", self.note_title(note)),
                cx,
            ),
        }
    }

    /// Scroll `note` (already shown) to the heading or `^block` a wikilink
    /// names. A fragment that names nothing there is a notice, not silence.
    pub(super) fn jump_to_fragment(
        &mut self,
        note: usize,
        target: &markdown::Wikilink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(heading) = target.heading() {
            let found = self
                .outline(note, cx)
                .into_iter()
                .find_map(|(block, _, text)| {
                    (text.eq_ignore_ascii_case(heading)
                        || markdown::doc::slug(&text) == markdown::doc::slug(heading))
                    .then_some(block)
                });
            match found {
                Some(block) => self.jump_to(block, window, cx),
                None => self.show_notice(
                    format!("No heading \"{heading}\" in {}", self.note_title(note)),
                    cx,
                ),
            }
        } else if let Some(id) = target.block_id() {
            let found = self
                .open
                .get(&note)
                .and_then(|open| open.document.read(cx).doc().block_index_for_id(id));
            match found {
                Some(block) => self.jump_to(block, window, cx),
                None => {
                    self.show_notice(format!("No block ^{id} in {}", self.note_title(note)), cx)
                }
            }
        }
    }

    /// Open today's daily note, creating it first if it does not
    /// exist (template-aware; see `open_period_note_inner`). With no
    /// folder configured this keeps the classic rule: the vault's
    /// `Daily/` folder when it has one, otherwise the vault root.
    pub(super) fn find_note(&self, title: &str) -> Option<usize> {
        self.notes.iter().position(|note| note.title == title)
    }

    pub(super) fn open_daily_note(&mut self, cx: &mut Context<Self>) {
        self.open_daily_for_date(chrono::Local::now().date_naive(), cx);
    }
}
