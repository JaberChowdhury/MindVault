//! In-app file operations (MD, 2026-12-23): rename and save
//! happen *inside* MindVault, never through the OS file manager.
//!
//! Before this module, note/folder rename and every export called
//! `cx.prompt_for_new_path` — a native save dialog. Rename looked
//! broken (a save picker is not a rename field, and cancelling it
//! silently did nothing) and "saving a file" opened the file
//! manager. Now:
//!
//! * Rename is an inline text field — in the explorer row, or in
//!   the inline title itself (title = file name, Obsidian-style).
//!   Enter/blur commits, Esc cancels, collisions/invalid names
//!   keep the field open with the reason shown.
//! * Export/save shows a small in-app prompt: file name + the
//!   folder it lands in (beside the note / in the vault), Save,
//!   or an explicit "Save as…" for the native dialog.

use super::*;

/// Key context for the inline rename field (Enter commits, Esc
/// cancels — see `NotesApp::init` bindings).
pub(super) const FILE_RENAME_CONTEXT: &str = "MindVaultFileRename";
/// Key context for the in-app save prompt's name field.
pub(super) const SAVE_PROMPT_CONTEXT: &str = "MindVaultSavePrompt";

/// What an inline rename is renaming. `Title` renders the field in
/// the document's inline title; `Note`/`Folder` render it in the
/// explorer row. All three commit through the same machinery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FileRenameKind {
    Note(usize),
    Folder(usize),
    Title(usize),
}

pub(super) struct FileRename {
    pub(super) kind: FileRenameKind,
    pub(super) field: Entity<TextField>,
    /// Name when editing started; committing it unchanged is a
    /// quiet no-op, Esc restores it by simply closing.
    pub(super) original: String,
    pub(super) error: Option<String>,
}

/// What the save prompt writes once the user confirms a name.
pub(crate) enum SaveAction {
    /// HTML / plain-text export of one note.
    Text {
        title: String,
        source: String,
        opts: crate::export::HtmlOptions,
        render: fn(&str, &str, &crate::export::HtmlOptions) -> Result<String, String>,
    },
    /// DOCX / ODT via pandoc.
    Pandoc {
        title: String,
        source: String,
        opts: crate::export::HtmlOptions,
        format: crate::export::PandocFormat,
    },
    /// Whole-vault single-file web app.
    WebApp {
        vault_name: String,
        notes: Vec<crate::web_app::WebNote>,
        opts: crate::export::HtmlOptions,
    },
    /// Ready-made bytes (slides HTML/PDF, mind-map SVG/PNG).
    Bytes { contents: Vec<u8> },
    /// Custom-theme JSON.
    ThemeJson { json: String },
}

/// The in-app save prompt: a name field and the folder the file
/// lands in, no OS dialog unless the user picks "Save as…".
pub(super) struct SavePrompt {
    pub(super) title: String,
    pub(super) dir: PathBuf,
    pub(super) field: Entity<TextField>,
    pub(super) extension: String,
    pub(super) error: Option<String>,
    pub(super) action: SaveAction,
}

impl NotesApp {
    // ---- inline rename --------------------------------------------------

    fn start_file_rename(
        &mut self,
        kind: FileRenameKind,
        current: String,
        placeholder: &'static str,
        cx: &mut Context<Self>,
    ) {
        // Inline title (MD 2026-12-26): plain heading text, no
        // input box at rest or while editing — frameless field set
        // in the central typography's h1 metrics (reading size +
        // zoom, 1.802em semibold, 1.2 leading). Explorer rename
        // keeps its framed field.
        let is_title = matches!(kind, FileRenameKind::Title(_));
        let body_px = self.fonts.reading_size + self.fonts.zoom;
        let field = cx.new(|cx| {
            let mut field = TextField::new(cx)
                .with_placeholder(placeholder)
                .with_key_context(FILE_RENAME_CONTEXT);
            if is_title {
                field = field.with_frame(false).with_metrics(
                    theme::Metrics::new(theme::TextStyle::Title, 1.2, gpui::FontWeight::SEMIBOLD)
                        .scaled(body_px * 1.802 / 22.0),
                );
            }
            field.set_content(current.clone(), cx);
            field
        });
        self.file_rename = Some(FileRename {
            kind,
            field,
            original: current,
            error: None,
        });
        self.file_rename_focus_next = true;
        self.file_rename_armed = false;
        cx.notify();
    }

    /// Explorer menu / F2 / tab menu / palette: rename the note
    /// inline in its explorer row (the left panel opens if needed
    /// so the field is visible).
    pub(super) fn start_rename_note(&mut self, note: usize, cx: &mut Context<Self>) {
        let Some(title) = self.notes.get(note).map(|n| n.title.clone()) else {
            return;
        };
        self.left_open = true;
        self.left_view = LeftView::Files;
        self.reveal_note_in_tree(note);
        self.start_file_rename(FileRenameKind::Note(note), title, "Note name", cx);
    }

    /// Inline title click: edit the title in place; committing
    /// renames the file (title = file name).
    pub(super) fn start_rename_title(&mut self, note: usize, cx: &mut Context<Self>) {
        let Some(title) = self.notes.get(note).map(|n| n.title.clone()) else {
            return;
        };
        // The title field only paints when the inline title is on
        // and the note is not in source mode; otherwise rename in
        // the explorer row so the field is always visible.
        let mode = self
            .open
            .get(&note)
            .map(|open| open.view.mode)
            .unwrap_or_default();
        if !self.settings.inline_title || mode == crate::reading::ViewMode::Source {
            self.start_rename_note(note, cx);
            return;
        }
        self.start_file_rename(FileRenameKind::Title(note), title, "Note title", cx);
    }

    pub(super) fn start_rename_folder(&mut self, folder: usize, cx: &mut Context<Self>) {
        let Some(entry) = self.folders.get(folder) else {
            return;
        };
        if entry.path.is_some() && entry.path == self.vault_path {
            self.set_status(
                "The vault folder itself cannot be renamed here.".into(),
                true,
            );
            cx.notify();
            return;
        }
        let name = entry.name.clone();
        self.left_open = true;
        self.left_view = LeftView::Files;
        self.start_file_rename(FileRenameKind::Folder(folder), name, "Folder name", cx);
    }

    pub(super) fn cancel_file_rename(&mut self, cx: &mut Context<Self>) {
        if self.file_rename.take().is_some() {
            self.file_rename_armed = false;
            self.refocus_editor();
            cx.notify();
        }
    }

    fn rename_failed(&mut self, message: String, cx: &mut Context<Self>) {
        if let Some(rename) = &mut self.file_rename {
            rename.error = Some(message.clone());
        }
        self.set_status(message, true);
        // Keep the field focused so the user can fix the name.
        self.file_rename_focus_next = true;
        self.file_rename_armed = false;
        cx.notify();
    }

    /// Commit the inline rename. Validation/collision problems
    /// keep the field open with the reason; success closes it and
    /// reports what happened (links rewritten for notes/folders).
    pub(super) fn commit_file_rename(&mut self, cx: &mut Context<Self>) {
        let Some(rename) = self.file_rename.as_ref() else {
            return;
        };
        let kind = rename.kind;
        let raw = rename.field.read(cx).content().to_string();
        match kind {
            FileRenameKind::Note(note) | FileRenameKind::Title(note) => {
                let name = match crate::explorer_ops::validate_note_name(&raw) {
                    Ok(name) => name,
                    Err(problem) => return self.rename_failed(problem, cx),
                };
                if name == rename.original {
                    self.file_rename = None;
                    self.file_rename_armed = false;
                    self.refocus_editor();
                    cx.notify();
                    return;
                }
                let Some(old_path) = self.note_path(note) else {
                    // Naming a file-less note `name.todo` creates
                    // a board instead of a note with that title.
                    if crate::todo_format::is_todo_name(&name) {
                        self.file_rename = None;
                        self.file_rename_armed = false;
                        let dir = self
                            .notes
                            .get(note)
                            .and_then(|entry| entry.folder)
                            .and_then(|folder| self.folders.get(folder))
                            .and_then(|folder| folder.path.clone())
                            .or_else(|| self.vault_path.clone())
                            .unwrap_or_else(|| PathBuf::from("."));
                        let board_path = dir.join(&name);
                        if board_path.exists() {
                            self.set_status(
                                format!("\u{201c}{name}\u{201d} already exists here"),
                                true,
                            );
                            cx.notify();
                            return;
                        }
                        let board = crate::todo_format::TodoBoard::new(
                            crate::todo_format::todo_title_for_path(&board_path),
                        );
                        match crate::save::atomic_write_bytes(&board_path, &board.to_bytes()) {
                            Ok(()) => {
                                self.convert_note_to_board(note, board_path, cx);
                            }
                            Err(error) => {
                                self.set_status(
                                    format!("Could not create \u{201c}{name}\u{201d}: {error}"),
                                    true,
                                );
                                cx.notify();
                            }
                        }
                        return;
                    }
                    // No file yet: the title is the name.
                    if let Some(entry) = self.notes.get_mut(note) {
                        entry.title = name.clone();
                    }
                    self.file_rename = None;
                    self.file_rename_armed = false;
                    self.show_notice(format!("Renamed to \u{201c}{name}\u{201d}"), cx);
                    self.refocus_editor();
                    return;
                };
                let parent = old_path
                    .parent()
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from("."));
                // `name.todo` (any case) is a board, not
                // `name.todo.md`: keep the typed extension and
                // let the rename convert the note to a board.
                let new_path = if crate::todo_format::is_todo_name(&name) {
                    parent.join(&name)
                } else {
                    parent.join(format!("{name}.md"))
                };
                if let Some(problem) = self.rename_collision(&old_path, &new_path) {
                    return self.rename_failed(problem, cx);
                }
                self.file_rename = None;
                self.file_rename_armed = false;
                self.rename_note_to_path(note, old_path, new_path, cx);
                self.refocus_editor();
            }
            FileRenameKind::Folder(folder) => {
                let name = match crate::explorer_ops::validate_folder_name(&raw) {
                    Ok(name) => name,
                    Err(problem) => return self.rename_failed(problem, cx),
                };
                if name == rename.original {
                    self.file_rename = None;
                    self.file_rename_armed = false;
                    self.refocus_editor();
                    cx.notify();
                    return;
                }
                let entry_path = self.folders.get(folder).and_then(|f| f.path.clone());
                if let Some(old_path) = &entry_path {
                    let parent = old_path
                        .parent()
                        .map(PathBuf::from)
                        .unwrap_or_else(|| PathBuf::from("."));
                    if let Some(problem) = self.rename_collision(old_path, &parent.join(&name)) {
                        return self.rename_failed(problem, cx);
                    }
                } else {
                    let parent = self.folders.get(folder).and_then(|f| f.parent);
                    let clash = self.folders.iter().enumerate().any(|(index, other)| {
                        index != folder
                            && other.parent == parent
                            && other.name.eq_ignore_ascii_case(&name)
                    });
                    if clash {
                        return self.rename_failed(
                            format!(
                                "\u{201c}{name}\u{201d} already exists here; nothing was renamed"
                            ),
                            cx,
                        );
                    }
                }
                self.file_rename = None;
                self.file_rename_armed = false;
                match entry_path {
                    Some(old_path) => {
                        let parent = old_path
                            .parent()
                            .map(PathBuf::from)
                            .unwrap_or_else(|| PathBuf::from("."));
                        self.rename_folder_to(folder, &old_path, &parent.join(&name), cx);
                    }
                    None => self.rename_virtual_folder(folder, &name, cx),
                }
                self.refocus_editor();
            }
        }
    }

    /// `Some(reason)` when `new_path` is taken by a *different*
    /// entry. Case-only renames of the same file are allowed;
    /// a sibling differing only by case counts as taken (it would
    /// collide on case-insensitive filesystems and in wikilinks).
    fn rename_collision(&self, old_path: &Path, new_path: &Path) -> Option<String> {
        if new_path == old_path {
            return None;
        }
        let taken = |candidate: &Path| {
            candidate != old_path
                && candidate
                    .file_name()
                    .zip(new_path.file_name())
                    .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
        };
        let sibling_taken = new_path
            .parent()
            .and_then(|parent| std::fs::read_dir(parent).ok())
            .is_some_and(|entries| {
                entries
                    .filter_map(|entry| entry.ok())
                    .any(|entry| taken(&entry.path()))
            });
        if sibling_taken || (new_path.exists() && taken(new_path)) {
            let name = new_path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            return Some(format!(
                "\u{201c}{name}\u{201d} already exists here; nothing was renamed"
            ));
        }
        None
    }

    pub(super) fn commit_file_rename_action(
        &mut self,
        _: &CommitFileRename,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_file_rename(cx);
    }

    pub(super) fn cancel_file_rename_action(
        &mut self,
        _: &CancelFileRename,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_file_rename(cx);
    }

    // ---- in-app save prompt ----------------------------------------------

    /// Open the in-app save prompt. `suggested` is the file name,
    /// `dir` where it lands by default (beside the note / vault).
    pub(crate) fn open_save_prompt(
        &mut self,
        title: impl Into<String>,
        dir: PathBuf,
        suggested: String,
        extension: impl Into<String>,
        action: SaveAction,
        cx: &mut Context<Self>,
    ) {
        let field = cx.new(|cx| {
            let mut field = TextField::new(cx)
                .with_placeholder("File name")
                .with_key_context(SAVE_PROMPT_CONTEXT);
            field.set_content(suggested, cx);
            field
        });
        self.save_prompt = Some(SavePrompt {
            title: title.into(),
            dir,
            field,
            extension: extension.into(),
            error: None,
            action,
        });
        self.save_prompt_focus_next = true;
        cx.notify();
    }

    pub(super) fn cancel_save_prompt(&mut self, cx: &mut Context<Self>) {
        if self.save_prompt.take().is_some() {
            self.refocus_editor();
            cx.notify();
        }
    }

    /// "Save" in the prompt: write into the shown folder under the
    /// typed name. An existing file is never silently overwritten —
    /// the prompt stays open saying so (rename it, or Save as…).
    pub(super) fn confirm_save_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.save_prompt.as_ref() else {
            return;
        };
        let raw = prompt.field.read(cx).content().to_string();
        let path = match crate::explorer_ops::save_prompt_path(&prompt.dir, &raw, &prompt.extension)
        {
            Ok(path) => path,
            Err(problem) => {
                if let Some(prompt) = &mut self.save_prompt {
                    prompt.error = Some(problem);
                }
                cx.notify();
                return;
            }
        };
        if path.exists() {
            if let Some(prompt) = &mut self.save_prompt {
                prompt.error = Some(format!(
                    "\u{201c}{}\u{201d} already exists in that folder — pick another name, or use Save as\u{2026} to overwrite",
                    path.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default()
                ));
            }
            cx.notify();
            return;
        }
        let Some(prompt) = self.save_prompt.take() else {
            return;
        };
        self.run_save_action(prompt.action, path, cx);
    }

    /// "Save as…" — the one place the native dialog still opens,
    /// because the user explicitly asked for it.
    pub(super) fn save_prompt_as(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.save_prompt.take() else {
            return;
        };
        let suggested = prompt.field.read(cx).content().to_string();
        let extension = prompt.extension.clone();
        let receiver = cx.prompt_for_new_path(&prompt.dir, Some(&suggested));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(mut path))) = receiver.await else {
                return;
            };
            if path.extension().is_none() && !extension.is_empty() {
                path.set_extension(&extension);
            }
            this.update(cx, |this, cx| this.run_save_action(prompt.action, path, cx))
                .ok();
        })
        .detach();
    }

    fn run_save_action(&mut self, action: SaveAction, path: PathBuf, cx: &mut Context<Self>) {
        match action {
            SaveAction::Text {
                title,
                source,
                opts,
                render,
            } => {
                let result = render(&title, &source, &opts).and_then(|text| {
                    crate::save::atomic_write(&path, &text)
                        .map_err(|error| format!("could not write {}: {error}", path.display()))
                });
                match result {
                    Ok(()) => {
                        self.export_done(format!("Exported {title} to {}", path.display()), cx)
                    }
                    Err(message) => self.export_failed(message, cx),
                }
            }
            SaveAction::Pandoc {
                title,
                source,
                opts,
                format,
            } => {
                let Some(pandoc) = crate::export::find_program("pandoc") else {
                    self.export_failed(crate::export::pandoc_missing_notice(), cx);
                    return;
                };
                match crate::export::run_pandoc(&pandoc, format, &title, &source, &path, &opts) {
                    Ok(()) => self.export_done(
                        format!("Exported {title} to {} via pandoc", path.display()),
                        cx,
                    ),
                    Err(message) => self.export_failed(message, cx),
                }
            }
            SaveAction::WebApp {
                vault_name,
                notes,
                opts,
            } => {
                let count = notes.len();
                let html = crate::web_app::web_app_html(&vault_name, &notes, &opts);
                match crate::save::atomic_write(&path, &html) {
                    Ok(()) => self.export_done(
                        format!(
                            "Web app exported: {count} notes to {} — open it in any browser",
                            path.display()
                        ),
                        cx,
                    ),
                    Err(error) => self
                        .export_failed(format!("could not write {}: {error}", path.display()), cx),
                }
            }
            SaveAction::Bytes { contents } => {
                match crate::save::atomic_write_bytes(&path, &contents) {
                    Ok(()) => self.show_notice(format!("Exported to {}", path.display()), cx),
                    Err(error) => self.show_notice(format!("Export failed: {error}"), cx),
                }
            }
            SaveAction::ThemeJson { json } => match crate::save::atomic_write(&path, &json) {
                Ok(()) => {
                    self.theme_message = Some(format!("Exported theme to {}.", path.display()));
                    cx.notify();
                }
                Err(error) => {
                    self.theme_message = Some(format!("Export failed: {error}"));
                    cx.notify();
                }
            },
        }
        self.refocus_editor();
    }

    pub(super) fn confirm_save_prompt_action(
        &mut self,
        _: &ConfirmSavePrompt,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.confirm_save_prompt(cx);
    }

    pub(super) fn cancel_save_prompt_action(
        &mut self,
        _: &CancelSavePrompt,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_save_prompt(cx);
    }

    /// The save prompt card: name field, destination folder, and
    /// Save / Save as… / Cancel. Painted over everything else.
    pub(super) fn render_save_prompt(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(prompt) = self.save_prompt.as_ref() else {
            return gpui::div().into_any_element();
        };
        let hover = theme.element_hover;
        let location = match self.vault_path.as_deref() {
            Some(vault) => match prompt.dir.strip_prefix(vault) {
                Ok(rel) if rel.as_os_str().is_empty() => "Vault root".to_string(),
                Ok(rel) => format!("Vault / {}", rel.display()),
                Err(_) => prompt.dir.display().to_string(),
            },
            None => prompt.dir.display().to_string(),
        };
        let close = crate::modal::close_button(theme, self.painter, "save-prompt-close", "Cancel")
            .on_click(cx.listener(|this, _, _, cx| this.cancel_save_prompt(cx)));
        let mut body = stack::column()
            .gap(px(theme::layout::space_10()))
            .p(px(theme::layout::space_16()))
            .child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .text_color(theme.text_muted)
                    .child("File name"),
            )
            .child(prompt.field.clone())
            .child(
                stack::row()
                    .gap(px(theme::layout::space_6()))
                    .items_center()
                    .child(
                        theme
                            .icon(glyph::Folder)
                            .size(crate::ui_tokens::icon_14())
                            .text_color(theme.text_muted),
                    )
                    .child(
                        gpui::div()
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .text_color(theme.text_muted)
                            .child(location),
                    ),
            );
        if let Some(error) = &prompt.error {
            body = body.child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(theme.danger)
                    .child(error.clone()),
            );
        }
        let card = crate::modal::card(theme)
            .id("save-prompt-card")
            .key_context(super::DIALOG_CONTEXT)
            .w(px(theme::layout::WIDTH_440))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(crate::modal::topbar(theme, &prompt.title, close))
            .child(body)
            .child(
                stack::row()
                    .justify_end()
                    .gap(px(theme::layout::space_8()))
                    .px(px(theme::layout::space_16()))
                    .pb(px(theme::layout::space_16()))
                    .child(
                        gpui::div()
                            .id("save-prompt-cancel")
                            .px(px(theme::layout::space_14()))
                            .py(px(theme::layout::space_7()))
                            .rounded(px(theme::layout::RADIUS_8))
                            .border_1()
                            .border_color(theme.border)
                            .hover(move |style| style.bg(hover))
                            .cursor_pointer()
                            .text_size(crate::ui_tokens::TEXT_BODY)
                            .text_color(theme.text)
                            .child("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_save_prompt(cx))),
                    )
                    .child(
                        gpui::div()
                            .id("save-prompt-save-as")
                            .px(px(theme::layout::space_14()))
                            .py(px(theme::layout::space_7()))
                            .rounded(px(theme::layout::RADIUS_8))
                            .border_1()
                            .border_color(theme.border)
                            .hover(move |style| style.bg(hover))
                            .cursor_pointer()
                            .text_size(crate::ui_tokens::TEXT_BODY)
                            .text_color(theme.text)
                            .child("Save as\u{2026}")
                            .on_click(cx.listener(|this, _, _, cx| this.save_prompt_as(cx))),
                    )
                    .child(
                        gpui::div()
                            .id("save-prompt-save")
                            .px(px(theme::layout::space_14()))
                            .py(px(theme::layout::space_7()))
                            .rounded(px(theme::layout::RADIUS_8))
                            .bg(theme.accent)
                            .cursor_pointer()
                            .text_size(crate::ui_tokens::TEXT_BODY)
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.on_accent)
                            .child("Save")
                            .on_click(cx.listener(|this, _, _, cx| this.confirm_save_prompt(cx))),
                    ),
            );
        crate::modal::backdrop(theme, "save-prompt-overlay")
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.cancel_save_prompt(cx)),
            )
            .child(card)
            .into_any_element()
    }
}
