//! `NotesApp` methods: Publish dialog wiring + `mindvault://` URI
//! routing (Wave 12). The pure cores live in `crate::publish` and
//! `crate::uri`; this is the app-side glue — selection snapshot,
//! folder picker, preview server, and applying a parsed URI to the
//! live shell (open/search/daily/new, x-callback results).

use super::*;
use crate::export::{HtmlOptions, SiteNote, SiteOptions};
use crate::publish::{self, PublishScope};
use crate::uri::{self, UriAction, UriRequest};

impl NotesApp {
    pub(crate) fn publish_state(&self) -> &publish::PublishDialogState {
        &self.publish_dialog
    }

    /// (vault-relative path, title, `publish:` flag) for every saved
    /// note, sorted — the publish checklist.
    pub(crate) fn publish_candidates(&self) -> Vec<(String, String, Option<bool>)> {
        let Some(vault) = self.vault_path.as_deref() else {
            return Vec::new();
        };
        let mut candidates: Vec<(String, String, Option<bool>)> = self
            .notes
            .iter()
            .filter_map(|note| {
                let path = note.path.as_ref()?;
                let rel = path.strip_prefix(vault).ok()?;
                Some((
                    rel.to_string_lossy().replace('\\', "/"),
                    note.title.clone(),
                    publish::publish_flag(&note.full_source()),
                ))
            })
            .collect();
        candidates.sort();
        candidates
    }

    pub(crate) fn open_publish_dialog(&mut self, cx: &mut Context<Self>) {
        // Notes are lazy-loaded (empty source until opened); the
        // checklist count and `publish:` flags need real frontmatter,
        // and publishing needs real bodies — hydrate up front.
        for note in 0..self.notes.len() {
            self.ensure_loaded(note);
        }
        // Folder scope starts at the active note's folder; the
        // selection starts with the active note ticked.
        if let Some(vault) = self.vault_path.clone()
            && let Some(note) = self.active_note().and_then(|note| self.notes.get(note))
            && let Some(path) = &note.path
            && let Ok(rel) = path.strip_prefix(&vault)
        {
            let rel = rel.to_string_lossy().replace('\\', "/");
            self.publish_dialog.folder = rel
                .rsplit_once('/')
                .map(|(folder, _)| folder.to_string())
                .unwrap_or_default();
            self.publish_dialog.selected.insert(rel);
        }
        self.publish_dialog.open = true;
        self.publish_dialog.error = None;
        cx.notify();
    }

    pub(crate) fn close_publish_dialog(&mut self, cx: &mut Context<Self>) {
        if self.publish_dialog.open {
            self.publish_dialog.open = false;
            cx.notify();
        }
    }

    // ---- write-through publish settings ----

    pub(crate) fn cycle_publish_scope(&mut self, cx: &mut Context<Self>) {
        self.settings.publish_scope = self.settings.publish_scope.next();
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn cycle_publish_theme(&mut self, cx: &mut Context<Self>) {
        self.settings.publish_theme = self.settings.publish_theme.next();
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn toggle_publish_open_preview(&mut self, cx: &mut Context<Self>) {
        self.settings.publish_open_preview = !self.settings.publish_open_preview;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn toggle_publish_selected(&mut self, rel: &str, cx: &mut Context<Self>) {
        if !self.publish_dialog.selected.remove(rel) {
            self.publish_dialog.selected.insert(rel.to_string());
        }
        // Ticking a note implies the Selected scope.
        if self.settings.publish_scope != PublishScope::Selected {
            self.settings.publish_scope = PublishScope::Selected;
            self.persist_state(cx);
        }
        cx.notify();
    }

    fn publish_failed(&mut self, message: String, cx: &mut Context<Self>) {
        self.publish_dialog.error = Some(message.clone());
        self.show_notice(message, cx);
    }

    /// Publish the current selection to a folder the user picks.
    pub(crate) fn run_publish(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            self.publish_failed("Open a vault first to publish it".to_string(), cx);
            return;
        };
        // Hydrate lazy-loaded notes so unopened notes publish their
        // real body (and `publish: false` is honoured).
        for note in 0..self.notes.len() {
            self.ensure_loaded(note);
        }
        let mut notes = Vec::new();
        for note in &self.notes {
            if let Some(path) = &note.path
                && let Ok(rel) = path.strip_prefix(&vault)
            {
                notes.push(SiteNote {
                    rel_path: rel.to_string_lossy().replace('\\', "/"),
                    title: note.title.clone(),
                    source: note.full_source(),
                });
            }
        }
        let (notes, skipped) = publish::select_notes(
            notes,
            self.settings.publish_scope,
            &self.publish_dialog.folder,
            &self.publish_dialog.selected,
            false,
        );
        if notes.is_empty() {
            self.publish_failed(
                "Nothing selected to publish (check scope / publish: false frontmatter)"
                    .to_string(),
                cx,
            );
            return;
        }
        let title = self.vault_name.clone();
        let html = HtmlOptions {
            embed_images: self.settings.export_embed_images,
            include_title: self.settings.export_include_title,
            base_dir: Some(vault.clone()),
            vault_root: Some(vault),
            md_links_to_html: true,
        };
        let site = SiteOptions {
            theme: self.settings.publish_theme,
            ..SiteOptions::default()
        };
        let open_preview = self.settings.publish_open_preview;
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Publish site to folder".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(out_dir) = paths.into_iter().next() else {
                return;
            };
            let result = publish::publish_site(&notes, &title, &out_dir, &html, &site);
            this.update(cx, |this, cx| match result {
                Ok(report) => {
                    let mut message = format!(
                        "Published {} pages ({} links) to {}",
                        report.pages,
                        report.edges,
                        out_dir.display()
                    );
                    if skipped > 0 {
                        message.push_str(&format!(", {skipped} notes not included"));
                    }
                    if report.unresolved_links > 0 {
                        message.push_str(&format!(
                            ", {} unresolved links left as text",
                            report.unresolved_links
                        ));
                    }
                    this.publish_dialog.status = Some(message.clone());
                    this.publish_dialog.error = None;
                    this.publish_dialog.last_output = Some(out_dir.clone());
                    this.show_notice(message, cx);
                    if open_preview {
                        this.start_publish_preview(&out_dir, cx);
                    }
                }
                Err(message) => this.publish_failed(message, cx),
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn preview_last_publish(&mut self, cx: &mut Context<Self>) {
        match self.publish_dialog.last_output.clone() {
            Some(out_dir) => self.start_publish_preview(&out_dir, cx),
            None => self.publish_failed(
                "Publish once first — preview serves the published folder".to_string(),
                cx,
            ),
        }
    }

    fn start_publish_preview(&mut self, out_dir: &Path, cx: &mut Context<Self>) {
        match publish::start_preview(out_dir, 0) {
            Ok(server) => {
                self.publish_dialog.preview_url = Some(server.url.clone());
                self.publish_dialog.error = None;
                cx.open_url(&server.url);
                self.show_notice(format!("Publish preview at {}", server.url), cx);
            }
            Err(message) => self.publish_failed(message, cx),
        }
        cx.notify();
    }

    // ---- mindvault:// routing ---------------------------------------------

    /// Apply a URI that arrived on argv / SHOT_URI once a window
    /// exists (called from render; routing needs the window for
    /// heading jumps and search focus).
    pub(crate) fn apply_pending_uri(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(raw) = uri::take_pending_uri() {
            self.route_uri(&raw, window, cx);
        }
        for request in crate::single_instance::take_requests() {
            self.handle_open_request(request, window, cx);
        }
    }

    /// A request forwarded by a second launch / `mindvault open`
    /// (see `single_instance`): bring this window forward, then
    /// route the URI when one was handed over.
    pub fn handle_open_request(
        &mut self,
        request: crate::single_instance::OpenRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::single_instance::OpenRequest;
        if matches!(request, OpenRequest::Ping) {
            return;
        }
        window.activate_window();
        match request {
            OpenRequest::Focus | OpenRequest::Ping => {}
            OpenRequest::Uri { uri } => self.route_uri(&uri, window, cx),
            OpenRequest::Command { id } => self.run_command(&id, window, cx),
            OpenRequest::OpenNote {
                vault,
                path,
                new_tab,
                split,
                mode,
                heading,
            } => {
                if self.vault_path.as_deref() != Some(std::path::Path::new(&vault)) {
                    self.load_vault_from_path(PathBuf::from(&vault), cx);
                }
                if let Some(board) = self.resolve_uri_todo(&path) {
                    self.register_todo_attachment(&board);
                    self.open_todo_path(board, cx);
                } else {
                    match self.resolve_uri_note(&path) {
                        Some(note) => {
                            if let Some(split) = split.as_deref() {
                                let axis = if split == "down" {
                                    crate::layout::SplitAxis::Down
                                } else {
                                    crate::layout::SplitAxis::Right
                                };
                                self.split_pane(axis, cx);
                                self.show(note, cx);
                            } else if new_tab {
                                self.open_note_new_tab(note, cx);
                            } else {
                                self.show(note, cx);
                            }
                            if let Some(mode) = mode.as_deref() {
                                // "block" is the block editor, which this
                                // build paints as live preview until the
                                // block-mode branch lands; the other three
                                // map exactly.
                                let mode = match mode {
                                    "reading" => crate::reading::ViewMode::Reading,
                                    "source" => crate::reading::ViewMode::Source,
                                    _ => crate::reading::ViewMode::LivePreview,
                                };
                                self.set_view_mode(mode, cx);
                            }
                            if let Some(heading) = heading.as_deref() {
                                self.jump_to_heading(note, heading, window, cx);
                            }
                        }
                        None => self.show_notice(
                            format!("MCP: no note \u{201c}{path}\u{201d} in this vault"),
                            cx,
                        ),
                    }
                }
            }
        }
        cx.notify();
    }

    /// Route one `mindvault://` URI. Every outcome is a notice;
    /// x-success / x-error callbacks fire with result parameters.
    pub(crate) fn route_uri(&mut self, raw: &str, window: &mut Window, cx: &mut Context<Self>) {
        let request = match uri::parse_uri(raw) {
            Ok(request) => request,
            Err(message) => {
                self.show_notice(format!("URI ignored: {message}"), cx);
                return;
            }
        };
        match self.route_uri_inner(&request, window, cx) {
            Ok(result_file) => {
                if let Some(success) = &request.x_success {
                    let results: Vec<(&str, &str)> = result_file
                        .as_deref()
                        .map(|file| vec![("file", file)])
                        .unwrap_or_default();
                    cx.open_url(&uri::callback_url(success, &results));
                }
            }
            Err(message) => {
                self.show_notice(message.clone(), cx);
                if let Some(error) = &request.x_error {
                    cx.open_url(&uri::callback_url(
                        error,
                        &[("errorCode", "1"), ("errorMessage", &message)],
                    ));
                }
            }
        }
    }

    /// Returns the vault-relative file the route landed on, when any.
    fn route_uri_inner(
        &mut self,
        request: &UriRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Option<String>, String> {
        self.ensure_uri_vault(request.vault(), cx)?;
        match &request.action {
            UriAction::Open {
                file,
                heading,
                block,
                new_tab,
                ..
            } => {
                if let Some(board) = self.resolve_uri_todo(file) {
                    let rel = board
                        .strip_prefix(self.vault_path.as_deref().unwrap_or(&board))
                        .map(|rel| rel.to_string_lossy().replace('\\', "/"))
                        .ok();
                    self.register_todo_attachment(&board);
                    self.open_todo_path(board, cx);
                    return Ok(rel);
                }
                let note = self
                    .resolve_uri_note(file)
                    .ok_or_else(|| format!("URI: no note “{file}” in this vault"))?;
                if *new_tab {
                    self.open_note_new_tab(note, cx);
                } else {
                    self.show(note, cx);
                }
                if let Some(heading) = heading {
                    self.jump_to_heading(note, heading, window, cx);
                } else if let Some(block) = block {
                    let found = self
                        .open
                        .get(&note)
                        .and_then(|open| open.document.read(cx).doc().block_index_for_id(block));
                    match found {
                        Some(index) => self.jump_to(index, window, cx),
                        None => {
                            return Err(format!(
                                "URI: no block ^{block} in {}",
                                self.note_title(note)
                            ));
                        }
                    }
                }
                Ok(self.note_rel_path(note))
            }
            UriAction::Vault { .. } => Ok(None),
            UriAction::Search { query, .. } => {
                self.filter = query.clone();
                self.search_cursor = 0;
                let query = query.clone();
                self.search
                    .update(cx, |field, cx| field.set_content(query, cx));
                self.focus_search(window, cx);
                Ok(None)
            }
            UriAction::Daily { date, .. } => {
                let date = match date {
                    Some(date) => chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
                        .map_err(|_| format!("URI: bad date “{date}”"))?,
                    None => chrono::Local::now().date_naive(),
                };
                self.open_daily_for_date(date, cx);
                Ok(self.active_note().and_then(|note| self.note_rel_path(note)))
            }
            UriAction::New {
                name,
                folder,
                content,
                append,
                ..
            } => self.uri_new_note(name, folder.as_deref(), content.as_deref(), *append, cx),
            UriAction::Clip { url, .. } => {
                if !self.core_plugin_enabled("web-clipper") {
                    return Err(
                        "Web clipper is off (Settings → Core plugins)".to_string(),
                    );
                }
                // Prefill and let the user confirm: a URI must not
                // fetch silently.
                self.open_clip_url(url, window, cx);
                Ok(None)
            }
        }
    }

    /// Switch vaults when the URI names one: current vault name, a
    /// recent vault's folder name, or an absolute path. An unknown
    /// name is an honest error, never a silent wrong-vault open.
    fn ensure_uri_vault(
        &mut self,
        vault: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let Some(vault) = vault.filter(|vault| !vault.trim().is_empty()) else {
            return if self.vault_path.is_some() {
                Ok(())
            } else {
                Err("URI: no vault is open and the URI names none".to_string())
            };
        };
        if self.vault_name.eq_ignore_ascii_case(vault) && self.vault_path.is_some() {
            return Ok(());
        }
        let as_path = PathBuf::from(vault);
        let candidate = if as_path.is_absolute() && as_path.is_dir() {
            Some(as_path)
        } else {
            self.recent_vaults
                .iter()
                .find(|path| {
                    path.file_name()
                        .map(|name| name.to_string_lossy().eq_ignore_ascii_case(vault))
                        .unwrap_or(false)
                })
                .cloned()
        };
        match candidate {
            Some(path) => {
                self.load_vault_from_path(path, cx);
                if self.vault_path.is_some() {
                    Ok(())
                } else {
                    Err(format!("URI: could not open vault “{vault}”"))
                }
            }
            None => Err(format!(
                "URI: vault “{vault}” is not the open vault or a recent one"
            )),
        }
    }

    /// A `file=` naming a `.todo` board (vault-relative, or a
    /// bare board file name): its path, when it exists. Boards
    /// open as board tabs through every URI/single-instance
    /// route, never as notes.
    fn resolve_uri_todo(&self, file: &str) -> Option<PathBuf> {
        if !crate::todo_format::is_todo_name(file) {
            return None;
        }
        let vault = self.vault_path.as_deref()?;
        let wanted = file.trim().trim_start_matches('/');
        let direct = vault.join(wanted);
        if direct.is_file() {
            return Some(direct);
        }
        let mut matches = self
            .attachments
            .iter()
            .filter(|a| a.name.eq_ignore_ascii_case(wanted))
            .map(|a| a.path.clone());
        match (matches.next(), matches.next()) {
            (Some(path), None) => Some(path),
            _ => None,
        }
    }

    /// Resolve `file=` : vault-relative path (`.md` optional), then
    /// unique title. Ambiguous titles do not guess.
    fn resolve_uri_note(&self, file: &str) -> Option<usize> {
        let vault = self.vault_path.as_deref()?;
        let wanted = file.trim().trim_start_matches('/');
        let with_ext = if wanted.to_lowercase().ends_with(".md") {
            wanted.to_string()
        } else {
            format!("{wanted}.md")
        };
        if let Some(note) = self.note_index_for_path(&vault.join(&with_ext)) {
            return Some(note);
        }
        let title = wanted
            .rsplit('/')
            .next()
            .unwrap_or(wanted)
            .trim_end_matches(".md");
        let mut matches = self
            .notes
            .iter()
            .enumerate()
            .filter(|(_, note)| note.title.eq_ignore_ascii_case(title));
        match (matches.next(), matches.next()) {
            (Some((note, _)), None) => Some(note),
            _ => None,
        }
    }

    fn note_rel_path(&self, note: usize) -> Option<String> {
        let vault = self.vault_path.as_deref()?;
        let path = self.notes.get(note)?.path.as_ref()?;
        path.strip_prefix(vault)
            .ok()
            .map(|rel| rel.to_string_lossy().replace('\\', "/"))
    }

    fn uri_new_note(
        &mut self,
        name: &str,
        folder: Option<&str>,
        content: Option<&str>,
        append: bool,
        cx: &mut Context<Self>,
    ) -> Result<Option<String>, String> {
        let vault = self
            .vault_path
            .clone()
            .ok_or_else(|| "URI: no vault is open".to_string())?;
        // `name` may itself carry folders; `folder` prefixes it.
        let rel = match folder {
            Some(folder) => format!("{}/{}", folder.trim_matches('/'), name),
            None => name.to_string(),
        };
        let rel = rel.trim_end_matches(".md").to_string();
        let (dir_rel, stem) = match rel.rsplit_once('/') {
            Some((dir, stem)) => (dir.to_string(), stem.to_string()),
            None => (String::new(), rel.clone()),
        };
        let stem = crate::quick_capture::sanitize_stem(&stem, 200);
        if stem.is_empty() {
            return Err(format!("URI: “{name}” has no usable filename characters"));
        }
        let dir = if dir_rel.is_empty() {
            vault
        } else {
            crate::quick_capture::resolve_in_vault(&vault, &dir_rel)
                .ok_or_else(|| format!("URI: folder “{dir_rel}” is outside the vault"))?
        };
        // `name=Board.todo` creates/opens a board with the
        // basic JSON, never `Board.todo.md`.
        if crate::todo_format::is_todo_name(&stem) {
            if content.is_some_and(|text| !text.trim().is_empty()) || append {
                return Err(
                    "URI: a .todo board is created with the default columns; content/append do not apply"
                        .to_string(),
                );
            }
            let path = dir.join(&stem);
            if !path.exists() {
                std::fs::create_dir_all(&dir)
                    .map_err(|error| format!("URI: could not create {}: {error}", dir.display()))?;
                let board = crate::todo_format::TodoBoard::new(
                    crate::todo_format::todo_title_for_path(&path),
                );
                crate::save::atomic_write_bytes(&path, &board.to_bytes())
                    .map_err(|error| format!("URI: could not write {}: {error}", path.display()))?;
            }
            let rel = if dir_rel.is_empty() {
                stem
            } else {
                format!("{dir_rel}/{stem}")
            };
            self.register_todo_attachment(&path);
            self.open_todo_path(path, cx);
            return Ok(Some(rel));
        }
        let path = dir.join(format!("{stem}.md"));
        if path.exists() {
            if !append {
                return Err(format!(
                    "URI: “{rel}.md” already exists (add append=true to append)"
                ));
            }
            let existing = std::fs::read_to_string(&path)
                .map_err(|error| format!("URI: could not read {}: {error}", path.display()))?;
            let addition = content.unwrap_or_default();
            let joined = if existing.ends_with('\n') || existing.is_empty() {
                format!("{existing}{addition}\n")
            } else {
                format!("{existing}\n{addition}\n")
            };
            crate::save::atomic_write(&path, &joined)
                .map_err(|error| format!("URI: could not write {}: {error}", path.display()))?;
            if let Some(note) = self.note_index_for_path(&path) {
                self.show(note, cx);
                return Ok(self.note_rel_path(note));
            }
            return Ok(Some(format!("{rel}.md")));
        }
        let contents = match content {
            Some(content) if !content.trim().is_empty() => {
                if content.trim_start().starts_with('#') {
                    format!("{}\n", content.trim_end())
                } else {
                    format!("# {stem}\n\n{}\n", content.trim())
                }
            }
            _ => format!("# {stem}\n\n"),
        };
        let stem_owned = stem.clone();
        let (note, _) = self.create_note_file(&dir, cx, |attempt| {
            if attempt == 0 {
                (stem_owned.clone(), contents.clone())
            } else {
                (format!("{stem_owned} {attempt}"), contents.clone())
            }
        })?;
        self.show(note, cx);
        self.show_notice(format!("Created {stem} from URI"), cx);
        Ok(self.note_rel_path(note))
    }
}
