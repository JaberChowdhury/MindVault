//! `NotesApp` methods: settings panes.
//! Split mechanically from `app.rs` (Wave 7 architecture);
//! the methods are unchanged, only their visibility widened to
//! `pub(super)` so sibling modules and `app.rs` can call them.

use super::*;

impl NotesApp {
    // ---- settings --------------------------------------------------------

    pub(crate) fn painter(&self) -> Painter {
        self.painter
    }

    pub(crate) fn settings(&self) -> &crate::settings::SettingsState {
        &self.settings
    }

    pub(crate) fn settings_mut(&mut self) -> &mut crate::settings::SettingsState {
        &mut self.settings
    }

    pub(crate) fn theme_name(&self) -> &'static str {
        self.theme_name
    }

    pub(crate) fn custom_theme(&self) -> &crate::themes::CustomTheme {
        &self.custom_theme
    }

    pub(crate) fn saved_themes(&self) -> &[crate::themes::CustomTheme] {
        &self.saved_themes
    }

    pub(crate) fn active_custom_theme(&self) -> Option<&str> {
        self.active_custom_theme.as_deref()
    }

    pub(crate) fn theme_message(&self) -> Option<&str> {
        self.theme_message.as_deref()
    }

    pub(crate) fn theme_name_field(&self) -> Entity<TextField> {
        self.theme_name_field.clone()
    }

    pub(crate) fn theme_picker(
        &self,
        slot: crate::themes::ColorSlot,
    ) -> Entity<ui::color::ColorPicker> {
        self.theme_pickers[slot as usize].clone()
    }

    pub(crate) fn theme_open_slot(&self) -> Option<crate::themes::ColorSlot> {
        self.theme_open_slot
    }

    pub(crate) fn vault_name(&self) -> &str {
        &self.vault_name
    }

    pub(crate) fn vault_path(&self) -> Option<&Path> {
        self.vault_path.as_deref()
    }

    pub(crate) fn recent_vaults(&self) -> &[PathBuf] {
        &self.recent_vaults
    }

    /// Open the vault switcher (Settings → General, vault list).
    pub(crate) fn open_vault_switcher(&mut self, cx: &mut Context<Self>) {
        self.settings.open = true;
        self.settings.tab = crate::settings::SettingsTab::General;
        cx.notify();
    }

    /// Switch to another vault from the switcher. Reuses the normal
    /// vault-load path, which flushes dirty notes first and aborts the
    /// switch (with a status-bar reason) if any cannot be saved.
    pub(crate) fn switch_to_vault(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.vault_path.as_deref() == Some(path.as_path()) {
            self.settings.open = false;
            cx.notify();
            return;
        }
        if !path.is_dir() {
            self.show_notice(
                format!("Vault folder no longer exists: {}", path.display()),
                cx,
            );
            return;
        }
        self.settings.open = false;
        self.load_vault_from_path(path, cx);
    }

    /// Open the folder picker to add/switch to another vault.
    pub(crate) fn open_another_vault(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.open = false;
        self.open_vault_picker(window, cx);
    }

    /// Forget a recent vault (the folder itself is untouched).
    pub(crate) fn remove_recent_vault(&mut self, path: &Path, cx: &mut Context<Self>) {
        let mut recents: Vec<String> = self
            .recent_vaults
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect();
        crate::vault_config::remove_recent(&mut recents, path);
        self.recent_vaults = recents.iter().map(PathBuf::from).collect();
        self.persist_state(cx);
        cx.notify();
    }

    // ---- leak-check harness (examples/leak_check.rs) -------------------
    // Doc-hidden and only used by the harness; they drive the real
    // show/close paths so the numbers are the real app paths, not a model.

    #[doc(hidden)]
    pub fn leak_check_open_all(&mut self, cx: &mut Context<Self>) {
        for note in 0..self.notes.len() {
            self.show(note, cx);
        }
    }

    #[doc(hidden)]
    pub fn leak_check_close_all(&mut self, cx: &mut Context<Self>) {
        let tabs: Vec<NoteId> = self.tabs.tabs().to_vec();
        for id in tabs {
            if let Some(note) = self.note_index(id) {
                self.close(note, cx);
            }
        }
    }

    /// One soak cycle (examples/leak_check.rs `--soak-minutes` /
    /// `--cycles`): open a rotating window of notes as tabs, toggle a
    /// marker line in the active note through the real document-edit
    /// path (undo step + dirty + autosave-on-close), run a search,
    /// close the oldest tabs back down, and every tenth cycle leave
    /// the global graph open so the harness's next draw paints it
    /// (the following cycle's `show` leaves it, as navigation does).
    /// Content oscillates instead of growing, so retained-source
    /// growth over a soak is the app's, not the fixture's.
    #[doc(hidden)]
    pub fn leak_check_cycle(&mut self, cycle: usize, cx: &mut Context<Self>) {
        if self.notes.is_empty() {
            return;
        }
        let count = self.notes.len();
        for k in 0..3 {
            self.show((cycle * 3 + k) % count, cx);
        }
        if let Some(note) = self.active_note()
            && let Some(open) = self.open.get(&note)
        {
            let document = open.document.clone();
            let (revision, current) = {
                let document = document.read(cx);
                (document.revision(), document.source())
            };
            const MARKER: &str = "\nsoak-marker\n";
            let next = match current.strip_suffix(MARKER) {
                Some(stripped) => stripped.to_string(),
                None => format!("{current}{MARKER}"),
            };
            if let Some(edit) = editor::SourceEdit::between(&current, &next) {
                let _ = document.update(cx, |document, cx| document.apply(revision, &[edit], cx));
            }
        }
        // Search through the real engine path (sync + query), rotating
        // terms so result sets differ per cycle.
        const TERMS: [&str; 4] = ["quick", "vault index", "tag:perf", "Note"];
        self.filter = TERMS[cycle % TERMS.len()].to_string();
        let _ = self.search_results();
        self.filter.clear();
        // Tab churn: keep at most six tabs, closing oldest first
        // (dirty ones save on close, autosave being on).
        while self.tabs.tabs().len() > 6 {
            let Some(&oldest) = self
                .tabs
                .tabs()
                .iter()
                .find(|&&id| Some(id) != self.active_note_id())
            else {
                break;
            };
            let before = self.tabs.tabs().len();
            if let Some(note) = self.note_index(oldest) {
                self.close(note, cx);
            }
            if self.tabs.tabs().len() >= before {
                break; // close was guarded; do not spin
            }
        }
        if cycle % 10 == 9 {
            self.open_graph(crate::graph_view::GraphMode::Global, cx);
        }
    }

    #[doc(hidden)]
    pub fn leak_check_counts(&self, cx: &App) -> crate::perf::LeakCheckCounts {
        crate::perf::LeakCheckCounts {
            notes: self.notes.len(),
            open: self.open.len(),
            tabs: self.tabs.tabs().len(),
            retained_source_bytes: self
                .notes
                .iter()
                .enumerate()
                .filter(|(index, _)| !self.open.contains_key(index))
                .map(|(_, note)| {
                    note.source.len() + note.frontmatter.as_deref().map_or(0, str::len)
                })
                .sum(),
            history: self.history.len(),
            attachment_targets: crate::attachments::target_count(cx),
            undo_depth: self
                .open
                .values()
                .map(|open| {
                    let (undo, redo) = open.document.read(cx).undo_depth();
                    undo + redo
                })
                .sum(),
            disk_hashes: self.disk_hashes.len(),
            icon_cache: self.icon_cache.borrow().len(),
        }
    }

    pub(crate) fn readable_line_length(&self) -> bool {
        self.readable_line_length
    }

    pub(crate) fn render_math(&self) -> bool {
        self.settings.render_math
    }

    /// Flip math typesetting and write it through immediately, like
    /// every other toggle; the markdown renderer reads the installed
    /// global, so the open note repaints at once.
    pub(crate) fn toggle_render_math(&mut self, cx: &mut Context<Self>) {
        self.settings.render_math = !self.settings.render_math;
        <App as markdown::AppExt>::set_math_rendering(cx, self.settings.render_math);
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn toggle_readable_line_length(&mut self, cx: &mut Context<Self>) {
        self.readable_line_length = !self.readable_line_length;
        self.persist_state(cx);
        cx.notify();
    }

    /// The fold settings every editor paints with, from the Settings
    /// toggles.
    pub(super) fn fold_settings(&self) -> editor::FoldSettings {
        editor::FoldSettings {
            options: markdown::FoldOptions {
                heading: self.settings.fold_heading,
                indent: self.settings.fold_indent,
            },
            indent_guides: self.settings.show_indent_guides,
        }
    }

    /// Push the fold settings into every open editor (both panes).
    pub(super) fn apply_fold_settings(&mut self, cx: &mut Context<Self>) {
        let settings = self.fold_settings();
        let editors: Vec<Entity<Editor>> = self
            .open
            .values()
            .map(|open| open.editor.clone())
            .chain(
                self.split_editor
                    .iter()
                    .map(|(_, open)| open.editor.clone()),
            )
            .collect();
        for editor in editors {
            editor.update(cx, |editor, cx| editor.set_fold_settings(settings, cx));
        }
    }

    /// Settings → Editor "Fold heading", written through immediately
    /// like every other toggle, and applied to open editors at once.
    pub(crate) fn toggle_fold_heading(&mut self, cx: &mut Context<Self>) {
        self.settings.fold_heading = !self.settings.fold_heading;
        self.apply_fold_settings(cx);
        self.persist_state(cx);
        cx.notify();
    }

    /// Settings → Editor "Fold indent".
    pub(crate) fn toggle_fold_indent(&mut self, cx: &mut Context<Self>) {
        self.settings.fold_indent = !self.settings.fold_indent;
        self.apply_fold_settings(cx);
        self.persist_state(cx);
        cx.notify();
    }

    /// Settings → Editor "Show indentation guides".
    pub(crate) fn toggle_indent_guides(&mut self, cx: &mut Context<Self>) {
        self.settings.show_indent_guides = !self.settings.show_indent_guides;
        self.apply_fold_settings(cx);
        self.persist_state(cx);
        cx.notify();
    }

    /// The indent settings every editor types with, from the
    /// Settings toggles.
    pub(super) fn indent_settings(&self) -> editor::IndentSettings {
        editor::IndentSettings {
            use_tabs: self.settings.indent_use_tabs,
            tab_width: self.settings.indent_tab_width,
            auto_pair: self.settings.auto_pair,
            strict_line_breaks: self.settings.strict_line_breaks,
        }
    }

    /// Push the indent settings into every open editor (both
    /// panes). A strict-line-breaks change re-reads each open
    /// note under the new reading.
    pub(super) fn apply_indent_settings(&mut self, cx: &mut Context<Self>) {
        let settings = self.indent_settings();
        let editors: Vec<Entity<Editor>> = self
            .open
            .values()
            .map(|open| open.editor.clone())
            .chain(
                self.split_editor
                    .iter()
                    .map(|(_, open)| open.editor.clone()),
            )
            .collect();
        for editor in editors {
            editor.update(cx, |editor, cx| editor.set_indent_settings(settings, cx));
        }
    }

    /// Settings → Editor "Indent using tabs", written through.
    pub(crate) fn toggle_indent_use_tabs(&mut self, cx: &mut Context<Self>) {
        self.settings.indent_use_tabs = !self.settings.indent_use_tabs;
        self.apply_indent_settings(cx);
        self.persist_state(cx);
        cx.notify();
    }

    /// Settings → Editor "Tab size".
    pub(crate) fn set_indent_tab_width(&mut self, width: u8, cx: &mut Context<Self>) {
        self.settings.indent_tab_width = width.clamp(1, 8);
        self.apply_indent_settings(cx);
        self.persist_state(cx);
        cx.notify();
    }

    /// Settings → Editor "Auto pair brackets / markdown syntax".
    pub(crate) fn toggle_auto_pair(&mut self, cx: &mut Context<Self>) {
        self.settings.auto_pair = !self.settings.auto_pair;
        self.apply_indent_settings(cx);
        self.persist_state(cx);
        cx.notify();
    }

    /// Settings → Editor "Strict line breaks". The installed
    /// dialect moves with it, so notes opened afterwards read the
    /// same way the open ones were just re-read.
    pub(crate) fn toggle_strict_line_breaks(&mut self, cx: &mut Context<Self>) {
        self.settings.strict_line_breaks = !self.settings.strict_line_breaks;
        <App as markdown::AppExt>::set_parse_options(
            cx,
            markdown::ParseOptions {
                strict_line_breaks: self.settings.strict_line_breaks,
            },
        );
        self.apply_indent_settings(cx);
        self.persist_state(cx);
        cx.notify();
    }

    /// A note's folds changed in its editor: capture them into the
    /// per-note map and write through. Notes without a file have
    /// nowhere to persist to; their folds live in the editor only.
    pub(super) fn note_folds_changed(
        &mut self,
        note: usize,
        editor: &Entity<Editor>,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.notes.get(note).and_then(|note| note.path.clone()) else {
            return;
        };
        let folds = crate::folding::capture(editor.read(cx));
        let key = match self.vault_path.as_deref() {
            Some(vault) => crate::vault_config::relativize(vault, &path),
            None => path.to_string_lossy().to_string(),
        };
        if folds.is_empty() {
            self.note_folds.remove(&key);
        } else {
            self.note_folds.insert(key, folds);
        }
        self.persist_state(cx);
    }

    /// The persisted folds for a note, by vault-relative path (legacy
    /// absolute keys still resolve).
    pub(super) fn persisted_folds(&self, note: usize) -> Vec<crate::folding::PersistedFold> {
        let Some(path) = self.notes.get(note).and_then(|note| note.path.as_deref()) else {
            return Vec::new();
        };
        let relative = match self.vault_path.as_deref() {
            Some(vault) => crate::vault_config::relativize(vault, path),
            None => path.to_string_lossy().to_string(),
        };
        self.note_folds
            .get(&relative)
            .or_else(|| self.note_folds.get(&path.to_string_lossy().to_string()))
            .cloned()
            .unwrap_or_default()
    }

    /// Follow a note/folder rename so its folds move with it.
    pub(super) fn folds_renamed(&mut self, from: &Path, to: &Path) {
        let Some(vault) = self.vault_path.as_deref() else {
            return;
        };
        let from = crate::vault_config::relativize(vault, from);
        let to = crate::vault_config::relativize(vault, to);
        crate::folding::rename_prefix(&mut self.note_folds, &from, &to);
    }

    /// Run a fold command on the active editor, Obsidian's five:
    /// toggle / fold all / unfold all / fold more / fold less.
    pub(super) fn fold_command(&mut self, command: &str, cx: &mut Context<Self>) {
        let Some(open) = self.active_open() else {
            self.show_notice("Open a note first", cx);
            return;
        };
        let editor = open.editor.clone();
        editor.update(cx, |editor, cx| match command {
            "toggle-fold" => {
                editor.toggle_fold(cx);
            }
            "fold-all" => editor.fold_all(cx),
            "unfold-all" => editor.unfold_all(cx),
            "fold-more" => {
                editor.fold_more(cx);
            }
            "fold-less" => {
                editor.fold_less(cx);
            }
            _ => {}
        });
        cx.notify();
    }

    pub(crate) fn vim_enabled(&self) -> bool {
        self.settings.vim_enabled
    }

    /// Flip vim modal editing and write it through to the global
    /// state immediately, like every other editor toggle. Every open
    /// editor follows; enabling starts each in normal mode.
    pub(crate) fn toggle_vim_mode(&mut self, cx: &mut Context<Self>) {
        self.settings.vim_enabled = !self.settings.vim_enabled;
        self.apply_vim_to_editors(cx);
        self.persist_state(cx);
        cx.notify();
    }

    pub(super) fn apply_vim_to_editors(&mut self, cx: &mut Context<Self>) {
        let enabled = self.settings.vim_enabled;
        let editors: Vec<Entity<Editor>> = self
            .open
            .values()
            .map(|open| open.editor.clone())
            .chain(
                self.split_editor
                    .iter()
                    .map(|(_, open)| open.editor.clone()),
            )
            .collect();
        for editor in editors {
            editor.update(cx, |editor, cx| editor.set_vim_enabled(enabled, cx));
        }
    }

    /// A new editor joins the vim setting and reports mode changes
    /// back, so the status-bar indicator follows the focused editor.
    pub(super) fn wire_editor_vim(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        let enabled = self.settings.vim_enabled;
        editor.update(cx, |editor, cx| editor.set_vim_enabled(enabled, cx));
        cx.subscribe(editor, |_this, _editor, event: &EditorEvent, cx| {
            if matches!(event, EditorEvent::VimStateChanged) {
                cx.notify();
            }
        })
        .detach();
    }

    /// Whether a host dialog owns the keyboard right now, so vim
    /// must not consume keys (above all Esc) meant for it. Dialogs
    /// that take focus already starve the editor; this covers the
    /// ones that leave focus where it was (settings, help, …) and
    /// hotkey capture.
    pub(super) fn vim_modal_open(&self) -> bool {
        self.capturing_command.is_some()
            || self.settings.open
            || self.palette_open
            || self.capture.open
            || self.find_is_open()
            || self.template_picker_open
            || self.template_prompt.is_some()
            || self.pending_delete.is_some()
            || self.help_open
            || self.pdf_export.open
            || self.snapshot_browser.is_some()
            || self.version_history.is_some()
            || self.mermaid_viewer.is_some()
            || self.workspace_switcher_open
            || self.task_dialog.is_some()
            || self.graph.is_some()
    }

    /// Flip the developer performance overlay and write it through
    /// to the global state immediately, like every other toggle.
    pub(crate) fn toggle_stats(&mut self, cx: &mut Context<Self>) {
        self.settings.show_stats = !self.settings.show_stats;
        self.persist_state(cx);
        cx.notify();
    }

    /// Search panel: snippet context on/off, written through.
    pub(crate) fn toggle_search_context(&mut self, cx: &mut Context<Self>) {
        self.settings.search_show_context = !self.settings.search_show_context;
        self.persist_state(cx);
        cx.notify();
    }

    /// Search panel: relevance vs title sort, written through.
    pub(crate) fn toggle_search_sort(&mut self, cx: &mut Context<Self>) {
        self.settings.search_sort_title = !self.settings.search_sort_title;
        self.persist_state(cx);
        cx.notify();
    }

    /// Hand the keyboard back to the active editor tab.
    pub(crate) fn refocus_editor(&mut self) {
        self.pending_focus = self.tabs.active().copied();
    }

    /// In-memory Iconize seed for the headless screenshot: a few
    /// coloured icons across folders/notes/attachments, plus one
    /// inheriting folder. Never persisted.
    pub(super) fn seed_iconize_shot(&mut self) {
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        let seed = [
            ("rocket", Some("#e5484d"), true),
            ("star", Some("#ffb224"), false),
            ("heart", Some("#d6409f"), false),
            ("leaf", Some("#46a758"), false),
            ("music", Some("#8e4ec6"), false),
            ("camera", Some("#0090ff"), false),
        ];
        let mut paths: Vec<PathBuf> = Vec::new();
        paths.extend(
            self.folders
                .iter()
                .filter_map(|folder| folder.path.clone())
                .take(2),
        );
        paths.extend(
            self.notes
                .iter()
                .filter_map(|note| note.path.clone())
                .take(4),
        );
        paths.extend(
            self.attachments
                .iter()
                .map(|attachment| attachment.path.clone())
                .take(1),
        );
        // Expand the seeded folders so inherited icons show.
        for (index, folder) in self.folders.iter().enumerate() {
            if folder
                .path
                .as_ref()
                .is_some_and(|path| paths.contains(path))
            {
                self.expanded.insert(index);
            }
        }
        for (path, (icon, color, inherit)) in paths.iter().zip(seed) {
            if let Some(rel) = crate::iconize::rel_key(&vault, path) {
                self.file_icons.insert(
                    rel,
                    crate::iconize::IconEntry {
                        icon: Some(icon.to_string()),
                        color: color.map(str::to_string),
                        inherit,
                    },
                );
            }
        }
    }

    /// Show an honest status message in the status bar.
    pub(crate) fn show_notice(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.notice = Some(message.into());
        cx.notify();
    }

    pub(super) fn open_help(&mut self, cx: &mut Context<Self>) {
        self.help_open = true;
        cx.notify();
    }

    pub(super) fn close_help(&mut self, cx: &mut Context<Self>) {
        if self.help_open {
            self.help_open = false;
            cx.notify();
        }
    }

    pub(crate) fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.settings.open = true;
        cx.notify();
    }

    pub(crate) fn close_settings(&mut self, cx: &mut Context<Self>) {
        if self.settings.open {
            self.settings.open = false;
            cx.notify();
        }
        self.close_help(cx);
    }

    pub(crate) fn pdf_export_state(&self) -> &crate::pdf_export::PdfExportState {
        &self.pdf_export
    }

    pub(crate) fn pdf_export_state_mut(&mut self) -> &mut crate::pdf_export::PdfExportState {
        &mut self.pdf_export
    }

    pub(crate) fn open_pdf_export(&mut self, cx: &mut Context<Self>) {
        self.pdf_export.open = true;
        self.pdf_export.error = None;
        self.pdf_export.status = None;
        cx.notify();
    }

    pub(crate) fn close_pdf_export(&mut self, cx: &mut Context<Self>) {
        if self.pdf_export.open && !self.pdf_export.exporting {
            self.pdf_export.open = false;
            self.pdf_export.picking_body_font = false;
            self.pdf_export.picking_code_font = false;
            cx.notify();
        }
    }

    pub(super) fn close_mermaid_viewer(&mut self, cx: &mut Context<Self>) {
        if self.mermaid_viewer.take().is_some() {
            self.mermaid_viewer_zoom = 1.0;
            self.mermaid_viewer_pan = gpui::Point::default();
            self.mermaid_viewer_drag = None;
            cx.notify();
        }
    }
}
