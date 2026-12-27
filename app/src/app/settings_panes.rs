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

    pub(crate) fn style_catalog(&self) -> &crate::user_themes::Catalog {
        &self.style_catalog
    }

    pub(crate) fn active_user_theme(&self) -> Option<&str> {
        self.active_user_theme.as_deref()
    }

    pub(crate) fn snippet_enabled(&self, id: &str) -> bool {
        self.enabled_snippets.iter().any(|enabled| enabled == id)
    }

    // ---- fonts & zoom -----------------------------------------------------
    //
    // Editor (source mode) / reading (rendered faces) / monospace
    // family + size, and the zoom adjustment `Ctrl/Cmd +/-/0`
    // moves. See `fonts.rs` for the data; every change here
    // applies live and persists write-through.

    pub(crate) fn fonts(&self) -> &crate::fonts::FontSettings {
        &self.fonts
    }

    pub(crate) fn font_picker(&self) -> Option<crate::fonts::FontSlot> {
        self.font_picker
    }

    pub(crate) fn font_filter_field(&self) -> Entity<TextField> {
        self.font_filter.clone()
    }

    /// The fonts a global state file describes: the stored
    /// settings when present; for a file written before font
    /// settings existed, sizes migrated from the custom-theme
    /// font size that used to size the document; for no file at
    /// all (fresh install), the defaults.
    pub(super) fn fonts_from_global(
        global: &crate::vault_config::GlobalState,
    ) -> crate::fonts::FontSettings {
        match &global.fonts {
            Some(fonts) => {
                let mut fonts = fonts.clone();
                fonts.sanitize();
                fonts
            }
            None if crate::vault_config::global_state_file().is_some_and(|file| file.is_file()) => {
                let mut custom = global.custom_theme.clone();
                custom.sanitize();
                crate::fonts::FontSettings::from_legacy_base(custom.font_size)
            }
            None => crate::fonts::FontSettings::default(),
        }
    }

    /// One font-settings edit from Settings → Appearance: apply
    /// live (theme faces, every open editor) and write through.
    pub(crate) fn update_fonts(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut crate::fonts::FontSettings),
    ) {
        edit(&mut self.fonts);
        self.fonts.sanitize();
        // Reinstalls the palette with the new reading/mono faces
        // and persists (the persist reads `self.fonts`).
        self.refresh_custom_theme(cx);
        self.apply_fonts(cx);
        cx.notify();
    }

    pub(crate) fn set_font_family(
        &mut self,
        slot: crate::fonts::FontSlot,
        family: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.font_picker = None;
        self.update_fonts(cx, |fonts| fonts.set_family(slot, family));
    }

    pub(crate) fn toggle_font_picker(
        &mut self,
        slot: crate::fonts::FontSlot,
        cx: &mut Context<Self>,
    ) {
        self.font_picker = if self.font_picker == Some(slot) {
            None
        } else {
            Some(slot)
        };
        if self.font_picker.is_some() {
            self.font_filter
                .update(cx, |field, cx| field.set_content(String::new(), cx));
        }
        cx.notify();
    }

    /// Zoom in/out by one 10% step (`Ctrl/Cmd +/-`, the palette
    /// commands, and the Settings stepper all land here or in the
    /// editor's own chord, whose adjustment
    /// [`Self::sync_zoom_from_editor`] then persists).
    pub(crate) fn step_zoom(&mut self, points: f32, cx: &mut Context<Self>) {
        if self.fonts.step_zoom(points) {
            self.apply_zoom(cx);
            self.persist_state(cx);
            cx.notify();
        }
    }

    /// `Ctrl/Cmd+0`: back to the configured sizes.
    pub(crate) fn reset_zoom(&mut self, cx: &mut Context<Self>) {
        if self.fonts.reset_zoom() {
            self.apply_zoom(cx);
            self.persist_state(cx);
            cx.notify();
        }
    }

    /// Push `self.fonts.zoom` into Bezel's shared editor
    /// adjustment, which is what actually resizes every document.
    pub(super) fn apply_zoom(&self, cx: &mut Context<Self>) {
        // Icons follow only the Appearance icon-size setting,
        // never zoom (MD 2026-12-24): re-stamp the user factor
        // (unchanged by zoom) so restore/settings paths that pass
        // through here stay correct.
        self.fonts.apply_icon_scale();
        // The editor chord steps in points, so hand it 10% of the
        // current effective size and a range that reaches the
        // reading size's 500% (see fonts::ZOOM_FACTOR_RANGE).
        // `sync_zoom_from_editor` re-applies after every chord, so
        // the step tracks the zoom it just moved.
        let fonts = &self.fonts;
        <App as editor::AppExt>::set_editor_text_size(
            cx,
            editor::TextSize {
                step: (fonts.effective_size(crate::fonts::FontSlot::Reading) * 0.10).max(0.4),
                min: 2.0,
                max: fonts.editor_size.max(fonts.reading_size)
                    + fonts.reading_size * (crate::fonts::ZOOM_FACTOR_RANGE.1 - 1.0),
            },
        );
        let current = <App as editor::AppExt>::editor_text_size_adjustment(cx);
        if (current - self.fonts.zoom).abs() > f32::EPSILON {
            <App as editor::AppExt>::reset_editor_text_size(cx);
            if self.fonts.zoom.abs() > f32::EPSILON {
                <App as editor::AppExt>::adjust_editor_text_size(cx, self.fonts.zoom);
            }
        }
    }

    /// The editor's own `Ctrl/Cmd +/-/0` chords move Bezel's
    /// shared adjustment directly (they are deeper than the app's
    /// command bindings, so they win while a document is focused).
    /// Adopt whatever they left there and write it through, so the
    /// zoom survives restart however it was changed. Called from
    /// render and on quit; inert before restore, where the stored
    /// zoom has not been applied yet and adopting the adjustment
    /// would clobber it.
    pub(super) fn sync_zoom_from_editor(&mut self, cx: &mut Context<Self>) {
        if !self.persist_ready || self.restoring_state {
            return;
        }
        let adjustment = <App as editor::AppExt>::editor_text_size_adjustment(cx);
        if (adjustment - self.fonts.zoom).abs() > f32::EPSILON {
            self.fonts.zoom = adjustment;
            self.fonts.sanitize();
            // A chord at the end of the range can leave the
            // adjustment past our clamp; pull it back so what
            // paints is what persists.
            self.apply_zoom(cx);
            self.persist_state(cx);
        }
    }

    /// Apply the current fonts to every open editor and the zoom
    /// adjustment. Family faces on the theme itself are stamped
    /// by `install_theme_inner`; this is the per-editor half
    /// (mode-dependent family/size, code size).
    pub(super) fn apply_fonts(&mut self, cx: &mut Context<Self>) {
        self.apply_zoom(cx);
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
            self.apply_font_to_editor(&editor, cx);
        }
    }

    /// Point one editor at the fonts for the mode it is in:
    /// source takes the editor slot, the rendered faces (block
    /// editor and live preview) the reading slot; code always
    /// takes the monospace size. Called when an
    /// editor opens, when its mode changes, and on every font
    /// settings change.
    pub(super) fn apply_font_to_editor(&self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        use crate::fonts::FontSlot;
        let fonts = self.fonts.clone();
        let system_face = Theme::of(cx).font_sans.clone();
        editor.update(cx, |editor, cx| {
            let (family, size) = match editor.mode() {
                Mode::Source => (
                    Some(
                        fonts
                            .family(FontSlot::Editor)
                            .map(|name| SharedString::from(name.to_string()))
                            .unwrap_or(system_face),
                    ),
                    fonts.editor_size,
                ),
                Mode::Blocks | Mode::LivePreview => (
                    fonts
                        .family(FontSlot::Reading)
                        .map(|name| SharedString::from(name.to_string())),
                    fonts.reading_size,
                ),
            };
            editor.set_font_family(family, cx);
            editor.set_text_size(size, cx);
            editor.set_code_text_size(Some(fonts.mono_size), cx);
            editor.set_document_typography(Some(fonts.document_typography()), cx);
        });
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

    /// Open the vault-switcher dropdown (MD 2026-12-26): an
    /// anchored popover listing recent vaults + open/add actions,
    /// NOT the Settings modal. Settings → General keeps its list.
    pub(crate) fn open_vault_switcher(&mut self, cx: &mut Context<Self>) {
        self.vault_switcher_open = !self.vault_switcher_open;
        self.vault_switcher_cursor = 0;
        self.vault_switcher_focus_next = self.vault_switcher_open;
        cx.notify();
    }

    pub(crate) fn close_vault_switcher(&mut self, cx: &mut Context<Self>) {
        if self.vault_switcher_open {
            self.vault_switcher_open = false;
            cx.notify();
        }
    }

    pub(crate) fn vault_switcher_cursor(&self) -> usize {
        self.vault_switcher_cursor
    }

    pub(crate) fn set_vault_switcher_cursor(&mut self, cursor: usize, cx: &mut Context<Self>) {
        self.vault_switcher_cursor = cursor;
        cx.notify();
    }

    /// Switch to another vault from the switcher. Reuses the normal
    /// vault-load path, which flushes dirty notes first and aborts the
    /// switch (with a status-bar reason) if any cannot be saved.
    pub(crate) fn switch_to_vault(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.vault_switcher_open = false;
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
        self.vault_switcher_open = false;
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

    /// Flip local-first AI and write it through immediately.
    /// Turning it off also drops the in-memory index so no stale
    /// rows linger; the on-disk cache stays for a later re-enable.
    pub(crate) fn toggle_local_ai(&mut self, cx: &mut Context<Self>) {
        self.settings.local_ai_enabled = !self.settings.local_ai_enabled;
        if !self.settings.local_ai_enabled {
            *self.local_ai.borrow_mut() = crate::local_ai::LocalAiCache::default();
        }
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn word_goal_field(&self) -> Entity<TextField> {
        self.word_goal_field.clone()
    }

    pub(crate) fn date_format_field(&self) -> Entity<TextField> {
        self.date_format_field.clone()
    }

    pub(crate) fn time_format_field(&self) -> Entity<TextField> {
        self.time_format_field.clone()
    }

    pub(crate) fn datetime_format_field(&self) -> Entity<TextField> {
        self.datetime_format_field.clone()
    }

    /// Settings → Editor "Emoji picker", written through immediately;
    /// the `:` source reads the setting at paint, so no editor needs
    /// telling.
    pub(crate) fn toggle_emoji_picker(&mut self, cx: &mut Context<Self>) {
        self.settings.emoji_picker_enabled = !self.settings.emoji_picker_enabled;
        self.persist_state(cx);
        cx.notify();
    }

    /// The one readable-line-length toggle: the editor menu, the
    /// command palette and Settings -> Editor all land here, so the
    /// three surfaces can never disagree. Written through at once.
    pub(crate) fn toggle_readable_line_length(&mut self, cx: &mut Context<Self>) {
        self.readable_line_length = !self.readable_line_length;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn editor_alignment(&self) -> crate::settings::EditorAlignment {
        self.settings.editor_alignment
    }

    /// Settings -> Editor alignment choice, written through at once.
    pub(crate) fn set_editor_alignment(
        &mut self,
        alignment: crate::settings::EditorAlignment,
        cx: &mut Context<Self>,
    ) {
        self.settings.editor_alignment = alignment;
        self.persist_state(cx);
        cx.notify();
    }

    /// Command-palette toggle Left <-> Centered.
    pub(crate) fn toggle_editor_alignment(&mut self, cx: &mut Context<Self>) {
        use crate::settings::EditorAlignment;
        self.settings.editor_alignment = match self.settings.editor_alignment {
            EditorAlignment::Left => EditorAlignment::Centered,
            EditorAlignment::Centered => EditorAlignment::Left,
        };
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn focus_mode(&self) -> bool {
        self.settings.focus_mode
    }

    pub(crate) fn line_numbers(&self) -> bool {
        self.settings.line_numbers
    }

    /// Flip typewriter/focus mode and write it through immediately.
    /// Every open editor follows; turning it on centres each caret.
    pub(crate) fn toggle_focus_mode(&mut self, cx: &mut Context<Self>) {
        self.settings.focus_mode = !self.settings.focus_mode;
        self.apply_editor_view_settings(cx);
        self.persist_state(cx);
        cx.notify();
    }

    /// Flip line numbers and write it through
    /// immediately. Every open editor follows.
    pub(crate) fn toggle_line_numbers(&mut self, cx: &mut Context<Self>) {
        self.settings.line_numbers = !self.settings.line_numbers;
        self.apply_editor_view_settings(cx);
        self.persist_state(cx);
        cx.notify();
    }

    /// Push focus mode + line numbers into every open editor (both
    /// panes), like the fold settings.
    pub(super) fn apply_editor_view_settings(&mut self, cx: &mut Context<Self>) {
        let (focus_mode, line_numbers) = (self.settings.focus_mode, self.settings.line_numbers);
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
            editor.update(cx, |editor, cx| {
                editor.set_focus_mode(focus_mode, cx);
                editor.set_line_numbers(line_numbers, cx);
            });
        }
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

    /// Settings → Editor "Ctrl+click opens web viewer", written
    /// through immediately.
    pub(crate) fn toggle_web_ctrl_click_viewer(&mut self, cx: &mut Context<Self>) {
        self.settings.web_ctrl_click_viewer = !self.settings.web_ctrl_click_viewer;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn toggle_link_previews(&mut self, cx: &mut Context<Self>) {
        self.settings.link_previews_enabled = !self.settings.link_previews_enabled;
        self.persist_state(cx);
        cx.notify();
    }

    /// Settings → Editor "Page preview", written through
    /// immediately. The hover builder reads the setting when the
    /// pointer rests, so no editor needs telling.
    pub(crate) fn toggle_page_preview(&mut self, cx: &mut Context<Self>) {
        self.settings.page_preview_enabled = !self.settings.page_preview_enabled;
        self.persist_state(cx);
        cx.notify();
    }

    /// Settings → Editor "Require Ctrl for page preview".
    pub(crate) fn toggle_page_preview_require_ctrl(&mut self, cx: &mut Context<Self>) {
        self.settings.page_preview_require_ctrl = !self.settings.page_preview_require_ctrl;
        self.persist_state(cx);
        cx.notify();
    }

    /// Settings → Editor "Page preview delay". Snapped to an
    /// offered choice so the stored value always paints a row.
    pub(crate) fn set_page_preview_delay(&mut self, delay_ms: u64, cx: &mut Context<Self>) {
        self.settings.page_preview_delay_ms = crate::link_intel::preview_delay_choice(delay_ms);
        self.persist_state(cx);
        cx.notify();
    }

    /// The one backlinks-in-document toggle: Settings, the editor
    /// menu and the command palette all land here, written through
    /// at once like every other toggle.
    pub(crate) fn toggle_backlinks_in_document(&mut self, cx: &mut Context<Self>) {
        self.settings.backlinks_in_document = !self.settings.backlinks_in_document;
        self.persist_state(cx);
        cx.notify();
    }

    // ---- Wave 11 settings completeness -----------------------------------
    //
    // Every setter follows the house pattern: flip the setting,
    // write through immediately, repaint. Choice setters take the
    // enum from `settings.rs` so UI, persistence and behaviour
    // cannot disagree about the values.

    pub(crate) fn settings_search_field(&self) -> Entity<TextField> {
        self.settings_search_field.clone()
    }

    pub(crate) fn settings_search_query(&self, cx: &App) -> String {
        self.settings_search_field.read(cx).content().to_string()
    }

    pub(crate) fn hotkey_filter_field(&self) -> Entity<TextField> {
        self.hotkey_filter_field.clone()
    }

    pub(crate) fn hotkey_filter_query(&self, cx: &App) -> String {
        self.hotkey_filter_field.read(cx).content().to_string()
    }

    pub(crate) fn new_notes_folder_field(&self) -> Entity<TextField> {
        self.new_notes_folder_field.clone()
    }

    pub(crate) fn canvas_folder_field(&self) -> Entity<TextField> {
        self.canvas_folder_field.clone()
    }

    /// Jump to a settings tab, clearing any search that led here.
    pub(crate) fn jump_to_setting(
        &mut self,
        tab: crate::settings::SettingsTab,
        cx: &mut Context<Self>,
    ) {
        self.settings.highlight = None;
        self.settings_search_field
            .update(cx, |field, cx| field.set_content(String::new(), cx));
        self.set_settings_tab(tab, cx);
    }

    pub(crate) fn settings_scroll_handle(&self) -> gpui::ScrollHandle {
        self.settings_scroll.clone()
    }

    pub(crate) fn settings_anchor_pending(&self) -> bool {
        self.settings_anchor_pending.replace(false)
    }

    /// Settings-search jump (MD 2026-12-26): open the tab AND
    /// scroll the exact row into view, expanding collapsed
    /// disclosure sections it may live in, with a brief highlight
    /// flash. The row's anchor canvas does the scrolling once it
    /// paints with real bounds.
    pub(crate) fn jump_to_setting_row(
        &mut self,
        tab: crate::settings::SettingsTab,
        title: &str,
        cx: &mut Context<Self>,
    ) {
        for id in ["theme-fine-tune", "plugins-registry", "plugins-secrets"] {
            self.settings.disclosures_open.insert(id.to_string());
        }
        self.settings.highlight = Some((tab, title.to_string()));
        self.settings_anchor_pending.set(true);
        self.settings_search_field
            .update(cx, |field, cx| field.set_content(String::new(), cx));
        self.set_settings_tab(tab, cx);
        // Brief flash, then clear (only if still this row).
        let title = title.to_string();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(2600))
                .await;
            this.update(cx, |this, cx| {
                if this
                    .settings
                    .highlight
                    .as_ref()
                    .is_some_and(|(_, t)| *t == title)
                {
                    this.settings.highlight = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Enter in the settings search field: jump to the first
    /// result's exact row.
    pub(crate) fn jump_to_first_settings_result(&mut self, cx: &mut Context<Self>) {
        let query = self.settings_search_query(cx);
        if let Some(entry) = crate::settings::search_entries(&query).first() {
            match entry.plugin {
                Some(id) => self.open_core_plugin_page(id, cx),
                None => self.jump_to_setting_row(entry.tab, entry.title, cx),
            }
        }
    }

    /// Settings → General language picker (Wave 14 i18n):
    /// repaint the chrome in the new language immediately,
    /// persist write-through like every other preference.
    pub(crate) fn set_locale(&mut self, locale: crate::i18n::Locale, cx: &mut Context<Self>) {
        self.settings.locale = locale;
        self.persist_state(cx);
        cx.notify();
    }

    /// About → Changelog expand/collapse (session only).
    pub(crate) fn toggle_changelog(&mut self, cx: &mut Context<Self>) {
        self.settings.show_changelog = !self.settings.show_changelog;
        cx.notify();
    }

    /// Settings disclosure group expand/collapse (session only).
    pub(crate) fn toggle_disclosure(&mut self, id: &'static str, cx: &mut Context<Self>) {
        if !self.settings.disclosures_open.remove(id) {
            self.settings.disclosures_open.insert(id.to_string());
        }
        cx.notify();
    }

    pub(crate) fn toggle_show_ribbon(&mut self, cx: &mut Context<Self>) {
        self.settings.show_ribbon = !self.settings.show_ribbon;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn toggle_show_tab_title_bar(&mut self, cx: &mut Context<Self>) {
        self.settings.show_tab_title_bar = !self.settings.show_tab_title_bar;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn set_default_view(
        &mut self,
        choice: crate::settings::DefaultView,
        cx: &mut Context<Self>,
    ) {
        self.settings.default_view = choice;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn set_default_editing_mode(
        &mut self,
        choice: crate::settings::DefaultEditingMode,
        cx: &mut Context<Self>,
    ) {
        self.settings.default_editing_mode = choice;
        // Existing tabs honour it live (MD 2026-12-24): every
        // tab currently editing — the visible one included —
        // switches to the new face immediately, editor entity
        // and font slot with it (the ModeChanged subscription
        // re-applies fonts); reading tabs keep reading, and
        // leaving them returns to the new face.
        let (_, edit_mode, _) = self.default_tab_faces();
        // `set_view_mode_for` queues focus for the active tab;
        // a Settings change must not steal focus from Settings.
        let pending_focus = self.pending_focus;
        let notes: Vec<usize> = self.open.keys().copied().collect();
        for note in notes {
            let editing = self
                .open
                .get(&note)
                .is_some_and(|open| open.view.mode.is_editing());
            if editing {
                // Also mirrors the split pane's duplicate of
                // this note and moves focus bookkeeping.
                self.set_view_mode_for(note, edit_mode, cx);
                if let Some(open) = self.open.get_mut(&note) {
                    open.view.apply_default_editing(edit_mode);
                }
            } else if let Some(open) = self.open.get_mut(&note) {
                open.view.apply_default_editing(edit_mode);
            }
        }
        // The split duplicate: already mirrored above when its
        // note switched; this covers a split face that diverged
        // (editing while its main tab reads, or vice versa).
        if let Some((_, alt)) = &mut self.split_editor
            && alt.view.apply_default_editing(edit_mode)
        {
            let editor = alt.editor.clone();
            let target = edit_mode.editor_mode();
            editor.update(cx, |editor, cx| editor.set_mode(target, cx));
        }
        self.pending_focus = pending_focus;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn toggle_inline_title(&mut self, cx: &mut Context<Self>) {
        self.settings.inline_title = !self.settings.inline_title;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn set_properties_in_document(
        &mut self,
        choice: crate::settings::PropertiesDisplay,
        cx: &mut Context<Self>,
    ) {
        self.settings.properties_in_document = choice;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn toggle_show_editing_mode_status(&mut self, cx: &mut Context<Self>) {
        self.settings.show_editing_mode_status = !self.settings.show_editing_mode_status;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn toggle_confirm_before_delete(&mut self, cx: &mut Context<Self>) {
        self.settings.confirm_before_delete = !self.settings.confirm_before_delete;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn set_delete_attachments(
        &mut self,
        choice: crate::settings::DeleteAttachments,
        cx: &mut Context<Self>,
    ) {
        self.settings.delete_attachments = choice;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn toggle_always_focus_new_tabs(&mut self, cx: &mut Context<Self>) {
        self.settings.always_focus_new_tabs = !self.settings.always_focus_new_tabs;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn set_default_file_to_open(
        &mut self,
        choice: crate::settings::DefaultFileToOpen,
        cx: &mut Context<Self>,
    ) {
        self.settings.default_file_to_open = choice;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn set_new_notes_location(
        &mut self,
        choice: crate::settings::NewNotesLocation,
        cx: &mut Context<Self>,
    ) {
        self.settings.new_notes_location = choice;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn toggle_auto_update_links(&mut self, cx: &mut Context<Self>) {
        self.settings.auto_update_links = !self.settings.auto_update_links;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn toggle_use_wikilinks(&mut self, cx: &mut Context<Self>) {
        self.settings.use_wikilinks = !self.settings.use_wikilinks;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn set_link_path_style(
        &mut self,
        choice: crate::settings::LinkPathStyle,
        cx: &mut Context<Self>,
    ) {
        self.settings.link_path_style = choice;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn toggle_notify_slow_startup(&mut self, cx: &mut Context<Self>) {
        self.settings.notify_slow_startup = !self.settings.notify_slow_startup;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn toggle_crash_reporting(&mut self, cx: &mut Context<Self>) {
        self.settings.crash_reporting = !self.settings.crash_reporting;
        crate::diagnostics::set_crash_reporting(self.settings.crash_reporting);
        self.persist_state(cx);
        self.show_notice(
            if self.settings.crash_reporting {
                "Crash reporting on: crashes append to the local crash log. Nothing is uploaded."
            } else {
                "Crash reporting off: no crash log will be written."
            },
            cx,
        );
        cx.notify();
    }

    /// Open the log folder in the system file manager (About ->
    /// Diagnostics), creating it first so the folder always exists.
    pub(crate) fn open_log_folder(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = crate::diagnostics::log_dir() else {
            self.show_notice("No config directory, so there is no log folder", cx);
            return;
        };
        if let Err(error) = std::fs::create_dir_all(&dir) {
            crate::diagnostics::error(&format!("creating log folder {}", dir.display()), &error);
            self.show_notice(format!("Could not create {}: {error}", dir.display()), cx);
            return;
        }
        cx.open_with_system(&dir);
    }

    /// Copy the diagnostics summary (no note names/contents) for a
    /// bug report the user chooses to file.
    pub(crate) fn copy_diagnostics(&mut self, cx: &mut Context<Self>) {
        let note_count = self.vault_path.as_ref().map(|_| self.notes.len());
        let report = crate::diagnostics::diagnostics_report(note_count);
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(report));
        self.show_notice("Diagnostics copied to the clipboard", cx);
    }

    pub(crate) fn toggle_canvas_snap_objects(&mut self, cx: &mut Context<Self>) {
        self.settings.canvas_snap_objects = !self.settings.canvas_snap_objects;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn set_canvas_card_names(
        &mut self,
        choice: crate::settings::CanvasCardNames,
        cx: &mut Context<Self>,
    ) {
        self.settings.canvas_card_names = choice;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn step_canvas_zoom_threshold(&mut self, delta: i16, cx: &mut Context<Self>) {
        let next = (i16::from(self.settings.canvas_zoom_threshold) + delta).clamp(0, 100);
        self.settings.canvas_zoom_threshold = next as u8;
        self.persist_state(cx);
        cx.notify();
    }

    /// Whether a built-in plugin is on. Page preview and Git keep
    /// their long-standing dedicated toggles as a second truth;
    /// the plugin switch drives those same fields so the surfaces
    /// can never disagree. Essential plugins are always on.
    pub(crate) fn core_plugin_enabled(&self, id: &str) -> bool {
        if !crate::builtin_plugins::enabled(&self.settings.core_disabled, id) {
            return false;
        }
        match id {
            "page-preview" => self.settings.page_preview_enabled,
            "git" => self.settings.git_integration_enabled,
            _ => true,
        }
    }

    /// Open a plugin's settings page inside Settings \u{2192} Core
    /// plugins (empty id = back to the list).
    pub(crate) fn open_core_plugin_page(&mut self, id: &'static str, cx: &mut Context<Self>) {
        self.settings.core_plugin_page = crate::builtin_plugins::by_id(id).map(|plugin| plugin.id);
        self.jump_to_setting(crate::settings::SettingsTab::CorePlugins, cx);
    }

    pub(crate) fn toggle_core_plugin(&mut self, id: &'static str, cx: &mut Context<Self>) {
        let Some(plugin) = crate::builtin_plugins::by_id(id) else {
            return;
        };
        if plugin.essential {
            self.show_notice(format!("{} is always on", plugin.name), cx);
            return;
        }
        let turning_on = !self.core_plugin_enabled(id);
        if turning_on {
            self.settings.core_disabled.remove(id);
        } else {
            self.settings.core_disabled.insert(id.to_string());
            self.close_plugin_surfaces(id, cx);
        }
        if turning_on && matches!(id, "task-reminders" | "study-mode") {
            self.arm_feat_timers(cx);
        }
        match id {
            "suggestions" => {
                if turning_on {
                    // Snapshot + index the vault now that it is on.
                    self.suggest_vault_loaded();
                } else {
                    self.suggest_sync_config();
                }
            }
            "page-preview" => self.settings.page_preview_enabled = turning_on,
            "git" => {
                self.settings.git_integration_enabled = turning_on;
                self.refresh_git_status(cx);
            }
            _ => {}
        }
        self.persist_state(cx);
        cx.notify();
    }

    /// Turning a plugin off closes whatever it had open, landing
    /// the sidebars back on Files/Outline instead of a dead pane.
    fn close_plugin_surfaces(&mut self, id: &str, cx: &mut Context<Self>) {
        let left = match id {
            "file-explorer" => Some(LeftView::Files),
            "search" => Some(LeftView::Search),
            "bookmarks" => Some(LeftView::Bookmarks),
            "tags" => Some(LeftView::Tags),
            "calendar" => Some(LeftView::Calendar),
            "git" => Some(LeftView::Git),
            "reports" => Some(LeftView::Reports),
            "ai" => Some(LeftView::Ai),
            _ => None,
        };
        if let Some(view) = left {
            if self.left_view == view {
                if id == "file-explorer" {
                    self.left_open = false;
                } else {
                    self.left_view = LeftView::Files;
                }
            }
        }
        let right = match id {
            "outline" => Some(RightTab::Outline),
            "backlinks" => Some(RightTab::Backlinks),
            "links" => Some(RightTab::Links),
            "related-notes" => Some(RightTab::Related),
            "properties" => Some(RightTab::Properties),
            "tasks" => Some(RightTab::Tasks),
            _ => None,
        };
        if let Some(tab) = right {
            if self.right_tab == tab {
                if id == "outline" {
                    self.right_open = false;
                } else {
                    self.right_tab = RightTab::Outline;
                }
            }
        }
        match id {
            "graph" => self.graph = None,
            "canvas" => self.canvas_pane = None,
            "drawings" => self.drawing_pane = None,
            "quick-capture" => self.capture.open = false,
            "command-palette" => self.palette_open = false,
            "workspaces" => self.workspace_switcher_open = false,
            "terminal" => self.terminal.open = false,
            "duplicate-merge" => self.close_duplicates(cx),
            "web-clipper" | "citations" | "share-note" => self.feat_web = None,
            "vault-statistics" => {
                if self.stats_tab_active() {
                    self.close_stats_tab(cx);
                }
            }
            "flashcards" => {
                if self.feat_tab_active(super::study_features::FeatTab::Flashcards) {
                    self.close_feat_tab(super::study_features::FeatTab::Flashcards, cx);
                }
            }
            "study-mode" => {
                if self.feat_tab_active(super::study_features::FeatTab::Study) {
                    self.close_feat_tab(super::study_features::FeatTab::Study, cx);
                }
            }
            // task-reminders: no surface; its timer loop sees the
            // switch off on the next tick and stops without
            // re-arming (arm_feat_timers).
            _ => {}
        }
    }

    /// Show/hide a plugin's ribbon button without disabling it.
    pub(crate) fn toggle_plugin_ribbon(&mut self, id: &'static str, cx: &mut Context<Self>) {
        // Essential icons are pinned and cannot be hidden.
        if crate::builtin_plugins::by_id(id).is_some_and(|plugin| plugin.essential) {
            return;
        }
        let key = crate::builtin_plugins::ribbon_key(id);
        let visible = crate::builtin_plugins::ribbon_visible(&self.settings.plugin_settings, id);
        self.settings.plugin_settings.insert(key, !visible);
        self.persist_state(cx);
        cx.notify();
    }

    /// Move a movable ribbon plugin one place (Settings up/down,
    /// ribbon right-click menu). Order persists per vault and
    /// the ribbon repaints in the new order immediately.
    pub(crate) fn move_core_plugin(
        &mut self,
        id: &'static str,
        delta: isize,
        cx: &mut Context<Self>,
    ) {
        if let Some(order) =
            crate::builtin_plugins::move_in_order(&self.settings.plugin_order, id, delta)
        {
            self.settings.plugin_order = order;
            self.persist_state(cx);
            cx.notify();
        }
    }

    /// Apply a ribbon/Settings drag drop of a movable plugin.
    pub(crate) fn drop_core_plugin(
        &mut self,
        drop: &ui::drag::Drop<(), &'static str>,
        cx: &mut Context<Self>,
    ) {
        if let Some(order) = crate::builtin_plugins::drop_in_order(
            &self.settings.plugin_order,
            drop.item,
            drop.after,
            drop.before,
        ) {
            self.settings.plugin_order = order;
            self.persist_state(cx);
            cx.notify();
        }
    }

    /// The Settings-list drag domain (the ribbon has its own).
    pub(crate) fn settings_plugin_drag(&self) -> ui::drag::Domain<(), &'static str> {
        self.settings_plugin_drag.clone()
    }

    /// Back to the registry default ribbon order.
    pub(crate) fn reset_plugin_order(&mut self, cx: &mut Context<Self>) {
        self.settings.plugin_order = crate::builtin_plugins::default_order();
        self.persist_state(cx);
        cx.notify();
    }

    /// A plugin settings-page row's current value. Bindings name
    /// existing `SettingsState` fields (see `builtin_plugins.rs`).
    pub(crate) fn plugin_setting(&self, _id: &str, key: &str) -> bool {
        let settings = &self.settings;
        match key {
            "search_show_context" => settings.search_show_context,
            "search_sort_title" => settings.search_sort_title,
            "canvas_snap_objects" => settings.canvas_snap_objects,
            "backlinks_in_document" => settings.backlinks_in_document,
            "page_preview_require_ctrl" => settings.page_preview_require_ctrl,
            "web_ctrl_click_viewer" => settings.web_ctrl_click_viewer,
            "link_previews_enabled" => settings.link_previews_enabled,
            "local_ai_enabled" => settings.local_ai_enabled,
            "diff_show_commits" => settings.diff_show_commits,
            "suggest_source_vault" => settings.suggest_source_vault,
            "suggest_source_dictionary" => settings.suggest_source_dictionary,
            "suggest_source_next_word" => settings.suggest_source_next_word,
            "suggest_source_spell" => settings.suggest_source_spell,
            // Study features keep their toggles in their own
            // .mindvault/*.json state (study_features.rs).
            key => self.feat_plugin_setting(key).unwrap_or(false),
        }
    }

    pub(crate) fn toggle_plugin_setting(
        &mut self,
        _id: &'static str,
        key: &'static str,
        cx: &mut Context<Self>,
    ) {
        // Study-feature toggles live in their own state files.
        if self.toggle_feat_plugin_setting(key, cx) {
            return;
        }
        let settings = &mut self.settings;
        match key {
            "search_show_context" => settings.search_show_context = !settings.search_show_context,
            "search_sort_title" => settings.search_sort_title = !settings.search_sort_title,
            "canvas_snap_objects" => settings.canvas_snap_objects = !settings.canvas_snap_objects,
            "backlinks_in_document" => {
                settings.backlinks_in_document = !settings.backlinks_in_document
            }
            "page_preview_require_ctrl" => {
                settings.page_preview_require_ctrl = !settings.page_preview_require_ctrl
            }
            "web_ctrl_click_viewer" => {
                settings.web_ctrl_click_viewer = !settings.web_ctrl_click_viewer
            }
            "link_previews_enabled" => {
                settings.link_previews_enabled = !settings.link_previews_enabled
            }
            "local_ai_enabled" => settings.local_ai_enabled = !settings.local_ai_enabled,
            "diff_show_commits" => settings.diff_show_commits = !settings.diff_show_commits,
            "suggest_source_vault" => {
                settings.suggest_source_vault = !settings.suggest_source_vault
            }
            "suggest_source_dictionary" => {
                settings.suggest_source_dictionary = !settings.suggest_source_dictionary
            }
            "suggest_source_next_word" => {
                settings.suggest_source_next_word = !settings.suggest_source_next_word
            }
            "suggest_source_spell" => {
                settings.suggest_source_spell = !settings.suggest_source_spell
            }
            _ => return,
        }
        self.persist_state(cx);
        self.suggest_sync_config();
        cx.notify();
    }

    /// The disabled built-in plugin a command belongs to, if off.
    pub(crate) fn disabled_core_plugin_for(
        &self,
        command_id: &str,
    ) -> Option<&'static crate::settings::CorePlugin> {
        crate::settings::core_plugin_for_command(command_id)
            .filter(|plugin| !self.core_plugin_enabled(plugin.id))
    }

    /// Open this vault's `.mindvault` folder in the system file
    /// manager (per-vault settings UI: the files are right there).
    pub(crate) fn open_vault_config_folder(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            self.show_notice("Open a vault first", cx);
            return;
        };
        let dir = crate::vault_config::vault_config_dir(&vault);
        if let Err(error) = std::fs::create_dir_all(&dir) {
            self.show_notice(format!("Could not create {}: {error}", dir.display()), cx);
            return;
        }
        cx.open_with_system(&dir);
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
            || self.switcher_open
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

    pub(super) fn open_help(&mut self, cx: &mut Context<Self>) {
        self.help_open = true;
        cx.notify();
    }

    pub(super) fn close_help(&mut self, cx: &mut Context<Self>) {
        if self.help_open {
            self.help_open = false;
            self.refocus_editor();
            cx.notify();
        }
    }

    pub(crate) fn open_settings(&mut self, cx: &mut Context<Self>) {
        // Standing preference: Settings lives in its own window.
        // Sites that set `settings.open` directly are caught by
        // the render interception in `app.rs` instead.
        if self.settings.settings_in_window || self.settings.in_own_window {
            self.open_settings_in_window(cx);
            return;
        }
        self.settings.open = true;
        // Land the keyboard on the nav (next frame has the window).
        self.focus_settings_next = true;
        cx.notify();
    }

    /// Open Settings in its own window (the pop-out button, and
    /// `open_settings` under the standing preference). The
    /// window renders this same entity; opening again focuses
    /// the existing window.
    pub(crate) fn open_settings_in_window(&mut self, cx: &mut Context<Self>) {
        self.settings.open = true;
        self.settings.in_own_window = true;
        crate::settings_window::open(cx.entity(), cx);
        cx.notify();
    }

    pub(crate) fn close_settings(&mut self, cx: &mut Context<Self>) {
        if self.settings.in_own_window {
            // The window's release hook clears the flags; clear
            // them here too so a close that races the first frame
            // (no registered handle yet) still settles, and the
            // release hook then no-ops.
            self.settings.in_own_window = false;
            self.settings.open = false;
            crate::settings_window::close(cx.entity_id(), cx);
            self.refocus_editor();
            cx.notify();
        } else if self.settings.open {
            self.settings.open = false;
            self.refocus_editor();
            cx.notify();
        }
        self.close_help(cx);
    }

    /// Tab/Shift+Tab inside the settings window (the modal gets
    /// this from the main window's root handlers).
    pub(crate) fn settings_focus_step(
        &mut self,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keys = self.modal_focus_keys();
        self.focus_step_in(&keys, delta, window, cx);
    }

    /// Settings → Appearance → Platform: settings in its own
    /// window. Turning it on while the modal is up moves this
    /// visit into the window; turning it off leaves an open
    /// window alone until it closes.
    pub(crate) fn toggle_settings_in_window(&mut self, cx: &mut Context<Self>) {
        self.settings.settings_in_window = !self.settings.settings_in_window;
        self.persist_state(cx);
        if self.settings.settings_in_window && self.settings.open && !self.settings.in_own_window {
            self.open_settings_in_window(cx);
        }
        cx.notify();
    }

    /// Settings → Appearance → Platform: window frame style.
    /// GPUI takes decorations at window creation, so this
    /// applies to new windows and after a restart.
    pub(crate) fn set_window_frame_style(
        &mut self,
        choice: crate::settings::WindowFrameStyle,
        cx: &mut Context<Self>,
    ) {
        if self.settings.window_frame != choice {
            self.settings.window_frame = choice;
            self.persist_state(cx);
            self.show_notice(
                "Window frame style saved; it applies to new windows and after a restart",
                cx,
            );
        }
        cx.notify();
    }

    /// Settings → Appearance: corner curvature G0-G3. Applies live
    /// to every rounded surface (theme::corner) and persists global.
    pub(crate) fn set_corner_curve(&mut self, curve: theme::CornerCurve, cx: &mut Context<Self>) {
        if self.settings.corner_curve != curve {
            self.settings.corner_curve = curve;
            theme::corner::set_current(curve);
            self.persist_state(cx);
        }
        cx.notify();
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
            crate::pdf_export::release_export_memory("PDF export dialog close");
            cx.notify();
        }
    }

    /// Open the export dialog on the Batch / Book tab.
    pub(crate) fn open_pdf_export_batch(&mut self, cx: &mut Context<Self>) {
        self.pdf_export.tab = crate::pdf_export::PdfTab::Batch;
        self.open_pdf_export(cx);
    }

    pub(crate) fn pdf_viewer_state(&self) -> Option<&crate::pdf_viewer::PdfViewerState> {
        self.pdf_viewer.as_ref()
    }

    /// Open a PDF in the in-app viewer pane at `page` (0-based).
    pub(crate) fn open_pdf_viewer(&mut self, path: PathBuf, page: usize, cx: &mut Context<Self>) {
        if !self.leave_panes(cx) {
            return;
        }
        self.base_pane = None;
        self.history_tab_active = false;
        self.pdf_viewer = Some(crate::pdf_viewer::PdfViewerState::open(
            path.clone(),
            page,
            cx,
        ));
        self.attachment_preview = Some(path);
        cx.notify();
    }

    pub(crate) fn pdf_viewer_go(&mut self, page: usize, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.pdf_viewer {
            state.go_to(page);
            let label = (state.page + 1).to_string();
            state
                .jump_field
                .update(cx, |field, cx| field.set_content(label, cx));
            cx.notify();
        }
    }

    pub(crate) fn pdf_viewer_jump(&mut self, cx: &mut Context<Self>) {
        let Some(state) = &self.pdf_viewer else {
            return;
        };
        let raw = state.jump_field.read(cx).content().to_string();
        match raw.trim().parse::<usize>() {
            Ok(page) if page >= 1 => self.pdf_viewer_go(page - 1, cx),
            _ => {
                if let Some(state) = &mut self.pdf_viewer {
                    state.notice =
                        Some(format!("Enter a page between 1 and {}.", state.page_count));
                }
                cx.notify();
            }
        }
    }

    pub(crate) fn pdf_viewer_set_zoom(
        &mut self,
        zoom: crate::pdf_viewer::Zoom,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = &mut self.pdf_viewer {
            state.set_zoom(zoom);
            cx.notify();
        }
    }

    pub(crate) fn pdf_viewer_zoom_step(&mut self, up: bool, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.pdf_viewer {
            state.zoom_step(up);
            cx.notify();
        }
    }

    pub(crate) fn pdf_viewer_toggle_thumbs(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.pdf_viewer {
            state.show_thumbs = !state.show_thumbs;
            cx.notify();
        }
    }

    pub(crate) fn pdf_viewer_toggle_text(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.pdf_viewer {
            state.show_text = !state.show_text;
            if state.show_text {
                state.ensure_texts_public();
            }
            cx.notify();
        }
    }

    pub(crate) fn pdf_viewer_copy_page(&mut self, cx: &mut Context<Self>) {
        let Some(state) = &mut self.pdf_viewer else {
            return;
        };
        let text = state.current_page_text();
        if text.trim().is_empty() {
            state.notice = Some("This page has no text layer to copy.".to_string());
        } else {
            let chars = text.chars().count();
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
            state.notice = Some(format!("Copied page text ({chars} characters)."));
        }
        cx.notify();
    }

    pub(crate) fn pdf_viewer_search(&mut self, cx: &mut Context<Self>) {
        let Some(state) = &mut self.pdf_viewer else {
            return;
        };
        let query = state.search_field.read(cx).content().to_string();
        state.run_search(query);
        cx.notify();
    }

    pub(crate) fn pdf_viewer_toggle_annotate(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.pdf_viewer {
            state.annotate_mode = !state.annotate_mode;
            state.annotate_drag = None;
            if state.annotate_mode {
                state.show_text = false;
            }
            cx.notify();
        }
    }

    /// One annotate drag move, page-relative. The first move is the
    /// drag's start (gpui starts a drag after a threshold, so the
    /// rect begins a few pixels into the gesture — honest enough for
    /// a region highlight).
    pub(crate) fn pdf_viewer_annotate_drag(&mut self, at: [f32; 2], cx: &mut Context<Self>) {
        if let Some(state) = &mut self.pdf_viewer {
            match &mut state.annotate_drag {
                Some((_, current)) => *current = at,
                None => state.annotate_drag = Some((at, at)),
            }
            cx.notify();
        }
    }

    pub(crate) fn pdf_viewer_annotate_drop(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.pdf_viewer {
            if let Some((start, current)) = state.annotate_drag.take()
                && let Some(rect) = crate::pdf_viewer::drag_rect(start, current)
            {
                state.pending_rect = Some(rect);
                state
                    .comment_field
                    .update(cx, |field, cx| field.set_content("", cx));
            }
            cx.notify();
        }
    }

    pub(crate) fn pdf_viewer_annotation_save(&mut self, cx: &mut Context<Self>) {
        let Some(state) = &mut self.pdf_viewer else {
            return;
        };
        let Some(rect) = state.pending_rect.take() else {
            return;
        };
        let comment = state.comment_field.read(cx).content().trim().to_string();
        state.annotations.push(crate::pdf_viewer::PdfAnnotation {
            page: state.page,
            rect,
            comment,
            created: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
        });
        state.annotations.sort_by_key(|a| a.page);
        state.notice = match crate::pdf_viewer::save_annotations(&state.path, &state.annotations) {
            Ok(()) => Some("Highlight saved beside the PDF.".to_string()),
            Err(error) => Some(error),
        };
        cx.notify();
    }

    pub(crate) fn pdf_viewer_annotation_cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.pdf_viewer {
            state.pending_rect = None;
            cx.notify();
        }
    }

    pub(crate) fn pdf_viewer_annotation_delete(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.pdf_viewer
            && index < state.annotations.len()
        {
            state.annotations.remove(index);
            state.notice =
                match crate::pdf_viewer::save_annotations(&state.path, &state.annotations) {
                    Ok(()) => Some("Annotation deleted.".to_string()),
                    Err(error) => Some(error),
                };
            cx.notify();
        }
    }

    /// Notes for batch/book PDF export, sorted by vault-relative
    /// path. Folder scope is the active note's folder, subfolders
    /// included; vault scope is every note with a path.
    pub(crate) fn pdf_batch_notes(
        &self,
        scope: crate::pdf_batch::BatchScope,
    ) -> Vec<crate::pdf_batch::BatchNote> {
        let vault = self.vault_path.clone();
        let folder = match scope {
            crate::pdf_batch::BatchScope::Vault => None,
            crate::pdf_batch::BatchScope::Folder => self
                .active_note()
                .and_then(|note| self.notes.get(note))
                .and_then(|note| note.path.as_ref())
                .and_then(|path| path.parent().map(Path::to_path_buf)),
        };
        if matches!(scope, crate::pdf_batch::BatchScope::Folder) && folder.is_none() {
            return Vec::new();
        }
        let mut notes: Vec<crate::pdf_batch::BatchNote> = self
            .notes
            .iter()
            .filter_map(|note| {
                let path = note.path.as_ref()?;
                if let Some(folder) = &folder
                    && !path.starts_with(folder)
                {
                    return None;
                }
                let rel_path = vault
                    .as_deref()
                    .and_then(|root| path.strip_prefix(root).ok())
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| {
                        path.file_name()
                            .map(PathBuf::from)
                            .unwrap_or_else(|| PathBuf::from(&note.title))
                    });
                Some(crate::pdf_batch::BatchNote {
                    title: note.title.clone(),
                    rel_path,
                    markdown: note.full_source(),
                    base_dir: path.parent().map(Path::to_path_buf),
                })
            })
            .collect();
        notes.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
        notes
    }

    pub(super) fn close_mermaid_viewer(&mut self, cx: &mut Context<Self>) {
        if self.mermaid_viewer.take().is_some() {
            self.mermaid_viewer_zoom = 1.0;
            self.mermaid_viewer_fit = true;
            self.mermaid_viewer_prepared = None;
            if let Some((_, _, image)) = self.mermaid_viewer_raster.take() {
                cx.drop_image(image, None);
            }
            self.mermaid_viewer_pan = gpui::Point::default();
            self.mermaid_viewer_drag = None;
            cx.notify();
        }
    }
}
