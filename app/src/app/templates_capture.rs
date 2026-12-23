//! `NotesApp` methods: templates capture.
//! Split mechanically from `app.rs` (Wave 7 architecture);
//! the methods are unchanged, only their visibility widened to
//! `pub(super)` so sibling modules and `app.rs` can call them.

use super::*;

impl NotesApp {
    // ---- templates, periodic notes, calendar -----------------------------
    //
    // Configuration lives on the app and persists per vault through
    // `persist_state` (templates folder + periodic config in
    // `.mindvault/state.json`); every settings edit writes through
    // immediately. The pure halves are `templates.rs` / `periodic.rs`
    // / `calendar_view.rs`.

    pub(crate) fn templates_field(&self) -> Entity<TextField> {
        self.templates_field.clone()
    }

    /// The templates folder as the picker/settings name it.
    pub(crate) fn templates_folder_display(&self) -> String {
        let folder = self.templates_folder.trim();
        if folder.is_empty() {
            crate::templates::DEFAULT_FOLDER.to_string()
        } else {
            folder.to_string()
        }
    }

    pub(crate) fn template_list(&self) -> Vec<crate::templates::Template> {
        match &self.vault_path {
            Some(vault) => crate::templates::list_templates(vault, &self.templates_folder),
            None => Vec::new(),
        }
    }

    pub(crate) fn periodic_config(&self) -> &crate::periodic::PeriodicConfig {
        &self.periodic
    }

    pub(crate) fn periodic_field(
        &self,
        period: crate::periodic::Period,
        kind: crate::periodic::PeriodField,
    ) -> Entity<TextField> {
        self.periodic_fields
            .iter()
            .find(|(p, k, _)| *p == period && *k == kind)
            .map(|(_, _, field)| field.clone())
            .unwrap_or_else(|| self.templates_field.clone())
    }

    pub(crate) fn toggle_period_enabled(
        &mut self,
        period: crate::periodic::Period,
        cx: &mut Context<Self>,
    ) {
        let config = self.periodic.get_mut(period);
        config.enabled = !config.enabled;
        self.persist_state(cx);
        cx.notify();
    }

    /// Push the periodic config into its settings text fields (vault
    /// restore). The config is set first, so the field-change echo
    /// compares equal and does not persist mid-restore.
    pub(super) fn sync_periodic_fields(&self, cx: &mut Context<Self>) {
        let fields: Vec<(Entity<TextField>, String)> = self
            .periodic_fields
            .iter()
            .map(|(period, kind, field)| {
                (
                    field.clone(),
                    self.periodic.get(*period).field(*kind).to_string(),
                )
            })
            .collect();
        for (field, value) in fields {
            field.update(cx, |field, cx| field.set_content(value, cx));
        }
    }

    pub(crate) fn open_template_picker(&mut self, cx: &mut Context<Self>) {
        if self.vault_path.is_none() {
            self.show_notice("Open a vault before using templates", cx);
            return;
        }
        self.template_picker_open = true;
        cx.notify();
    }

    pub(crate) fn close_template_picker(&mut self, cx: &mut Context<Self>) {
        if self.template_picker_open {
            self.template_picker_open = false;
            self.refocus_editor();
            cx.notify();
        }
    }

    pub(crate) fn open_templates_settings(&mut self, cx: &mut Context<Self>) {
        self.template_picker_open = false;
        self.settings.open = true;
        self.settings.tab = crate::settings::SettingsTab::Templates;
        self.rebuild_period_template_comboboxes(cx);
        cx.notify();
    }

    pub(crate) fn template_prompt(&self) -> Option<&crate::templater::PendingTemplate> {
        self.template_prompt.as_ref()
    }

    pub(crate) fn templater_allow_execution(&self) -> bool {
        self.templater_allow_execution
    }

    /// Toggle whether dynamic templates in this vault may run shell
    /// commands (`tp.system.command`). Written through to the vault
    /// config immediately, like every other setting.
    pub(crate) fn toggle_templater_execution(&mut self, cx: &mut Context<Self>) {
        self.templater_allow_execution = !self.templater_allow_execution;
        self.persist_state(cx);
        cx.notify();
    }

    /// Insert a template into the active note at the caret (replacing
    /// the selection), expanding core `{{…}}` variables and dynamic
    /// `<% tp.* %>` blocks (prompting when the template asks). The
    /// splice happens on the markdown source — the caret's source
    /// offset comes from the serializer, so it is exact through
    /// marks — and the document is reloaded with the result, which
    /// resets that tab's undo history (the same trade external-change
    /// reloads make). The note is marked dirty, so autosave / the
    /// unsaved guard treat it as the edit it is. `{{cursor}}` /
    /// `tp.file.cursor()` decides where the caret lands.
    pub(crate) fn insert_template(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.template_picker_open = false;
        let Some(note) = self.active_note() else {
            self.show_notice("Open a note before inserting a template", cx);
            return;
        };
        let contents = match std::fs::read_to_string(path) {
            Ok(contents) => contents,
            Err(error) => {
                self.show_notice(format!("Could not read template: {error}"), cx);
                return;
            }
        };
        let Some(open) = self.open.get(&note) else {
            self.show_notice("Open a note before inserting a template", cx);
            return;
        };
        let document = open.document.clone();
        let editor = open.editor.clone();
        let mode = editor.read(cx).mode();
        let selection = editor.read(cx).selection();
        let (source, start, end) = match mode {
            Mode::Source | Mode::LivePreview => (
                document.read(cx).source(),
                selection.anchor.offset,
                selection.head.offset,
            ),
            Mode::Blocks => {
                let marks = <App as markdown::AppExt>::marks(cx);
                let (source, offsets) = markdown::serialize_at_many(
                    document.read(cx).doc(),
                    &[selection.anchor, selection.head],
                    &marks,
                );
                let end_of_source = source.len();
                (
                    source,
                    offsets.first().copied().flatten().unwrap_or(end_of_source),
                    offsets.get(1).copied().flatten().unwrap_or(end_of_source),
                )
            }
        };
        let (low, high) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        let selected = source
            .get(low.min(source.len())..high.min(source.len()))
            .unwrap_or_default()
            .to_string();
        let title = self.note_title(note);
        let now = chrono::Local::now().naive_local();
        let context = self.note_template_context(note, &title, now, &selected);
        let name = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("template")
            .to_string();
        self.begin_template(
            contents,
            context,
            crate::templater::TemplateAction::Insert {
                note,
                source,
                start,
                end,
                name: name.clone(),
            },
            name,
            cx,
        );
    }

    /// Create a new note from a template and open it. The note is
    /// named after the template (uniquified); `{{title}}` /
    /// `tp.file.title` expand to that name. With a vault the file is
    /// written immediately, like wikilink/daily-note creation;
    /// without one it is an in-memory note, like `add_note`. A
    /// template that prompts asks before anything is created, so
    /// Insert math at the caret: a `$$…$$` block standing on its own
    /// lines, or `$…$` around the selection (placeholder `x`). The
    /// splice is on the markdown source — the caret's source offset
    /// comes from the serializer, exact through marks — through the
    /// document, so it is one undo step and the note goes dirty like
    /// a typed edit. The caret lands inside the TeX, which reveals
    /// the source for typing; clicking away typesets it.
    pub(crate) fn insert_math(&mut self, display: bool, cx: &mut Context<Self>) {
        let Some(note) = self
            .tabs
            .active()
            .copied()
            .and_then(|id| self.note_index(id))
        else {
            self.show_notice("Open a note before inserting math", cx);
            return;
        };
        let Some(open) = self.open.get(&note) else {
            self.show_notice("Open a note before inserting math", cx);
            return;
        };
        let document = open.document.clone();
        let editor = open.editor.clone();
        let mode = editor.read(cx).mode();
        let selection = editor.read(cx).selection();
        let (source, start, end) = match mode {
            Mode::Source | Mode::LivePreview => (
                document.read(cx).source(),
                selection.anchor.offset,
                selection.head.offset,
            ),
            Mode::Blocks => {
                let marks = <App as markdown::AppExt>::marks(cx);
                let (source, offsets) = markdown::serialize_at_many(
                    document.read(cx).doc(),
                    &[selection.anchor, selection.head],
                    &marks,
                );
                let end_of_source = source.len();
                (
                    source,
                    offsets.first().copied().flatten().unwrap_or(end_of_source),
                    offsets.get(1).copied().flatten().unwrap_or(end_of_source),
                )
            }
        };
        let (low, high) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        let (low, high) = (low.min(source.len()), high.min(source.len()));
        let selected = source.get(low..high).unwrap_or_default();
        let (inserted, select) = if display {
            let (inserted, caret) = crate::math::block_insertion(&source, low..high);
            (inserted, caret..caret)
        } else {
            crate::math::inline_insertion(selected)
        };
        let mut new_source = String::with_capacity(source.len() + inserted.len());
        new_source.push_str(&source[..low]);
        new_source.push_str(&inserted);
        new_source.push_str(&source[high..]);
        let revision = document.read(cx).revision();
        let edit = editor::SourceEdit {
            range: low..high,
            text: inserted,
        };
        if document
            .update(cx, |document, cx| document.apply(revision, &[edit], cx))
            .is_err()
        {
            self.show_notice("Could not insert math", cx);
            return;
        }
        // Land the caret/selection inside the TeX just spliced.
        let (from, to) = (low + select.start, low + select.end);
        let cursor_at = |offset: usize, cx: &App| match mode {
            Mode::Source | Mode::LivePreview => {
                Cursor::new(0, Part::Code, offset.min(new_source.len()))
            }
            Mode::Blocks => {
                let marks = <App as markdown::AppExt>::marks(cx);
                markdown::parse_at(&new_source, offset.min(new_source.len()), &marks).1
            }
        };
        let anchor = cursor_at(from, cx);
        let head = cursor_at(to, cx);
        editor.update(cx, |editor, cx| {
            editor.select(Selection::new(anchor, head), cx)
        });
        self.pending_focus = self.note_id(note);
        cx.notify();
    }

    /// abandoning the dialog creates nothing.
    pub(crate) fn create_note_from_template(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.template_picker_open = false;
        let contents = match std::fs::read_to_string(path) {
            Ok(contents) => contents,
            Err(error) => {
                self.show_notice(format!("Could not read template: {error}"), cx);
                return;
            }
        };
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .filter(|stem| !stem.is_empty())
            .unwrap_or("Untitled")
            .to_string();
        if crate::todo_format::is_todo_name(&stem) {
            self.show_notice(
                format!("\u{201c}{stem}\u{201d} is a todo board name; create it with New todo board instead"),
                cx,
            );
            return;
        }
        let now = chrono::Local::now().naive_local();
        let (note_path, title) = match self.vault_path.clone() {
            Some(vault) => {
                let note_path = self.unique_note_path(&vault, &stem);
                let title = note_path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or(&stem)
                    .to_string();
                (Some(note_path), title)
            }
            None => {
                let mut title = stem.clone();
                let mut n = 2;
                while self.notes.iter().any(|note| note.title == title) {
                    title = format!("{stem} {n}");
                    n += 1;
                }
                (None, title)
            }
        };
        let relative = match (&self.vault_path, &note_path) {
            (Some(vault), Some(path)) => {
                crate::vault_config::relativize(vault, path).replace('\\', "/")
            }
            _ => format!("{title}.md"),
        };
        let context = self.new_note_template_context(&title, &relative, &contents, now);
        self.begin_template(
            contents,
            context,
            crate::templater::TemplateAction::Create {
                path: note_path,
                title,
            },
            stem,
            cx,
        );
    }

    /// `tp.*` context for inserting into an existing note: its
    /// title/path/frontmatter/tags/content, file times from disk.
    pub(super) fn note_template_context(
        &self,
        note: usize,
        title: &str,
        now: chrono::NaiveDateTime,
        selection: &str,
    ) -> crate::templater::TemplateContext {
        let current = self.notes.get(note);
        let path = current.and_then(|note| note.path.clone());
        let relative_path = match (&self.vault_path, &path) {
            (Some(vault), Some(path)) => {
                crate::vault_config::relativize(vault, path).replace('\\', "/")
            }
            _ => format!("{title}.md"),
        };
        let metadata = path
            .as_deref()
            .and_then(|path| std::fs::metadata(path).ok());
        let file_time = |time: Option<std::time::SystemTime>| {
            time.map(|time| chrono::DateTime::<chrono::Local>::from(time).naive_local())
        };
        let frontmatter = current
            .map(|note| template_frontmatter(note.frontmatter.as_deref()))
            .unwrap_or_default();
        let mut tags: Vec<String> = Vec::new();
        if let Some(current) = current {
            for property in crate::properties::parse(current.frontmatter.as_deref()) {
                if let crate::properties::PropValue::Tags(items) = property.value {
                    for tag in items {
                        if !tags.iter().any(|known| known.eq_ignore_ascii_case(&tag)) {
                            tags.push(tag);
                        }
                    }
                }
            }
            let lines: Vec<&str> = current.source.lines().collect();
            for tag in crate::vault_index::extract_tags(&lines) {
                if !tags.iter().any(|known| known.eq_ignore_ascii_case(&tag)) {
                    tags.push(tag);
                }
            }
        }
        crate::templater::TemplateContext {
            title: title.to_string(),
            relative_path,
            now,
            creation: file_time(metadata.as_ref().and_then(|meta| meta.created().ok())),
            modified: file_time(metadata.as_ref().and_then(|meta| meta.modified().ok())),
            frontmatter,
            tags,
            content: current.map(|note| note.full_source()).unwrap_or_default(),
            selection: selection.to_string(),
            allow_system_commands: self.templater_allow_execution,
        }
    }

    /// `tp.*` context for a note being created from a template. The
    /// note has no file yet, so creation/modification are `now`,
    /// content is empty, and `tp.frontmatter` reads the template's
    /// own frontmatter — the properties the new note will carry.
    pub(super) fn new_note_template_context(
        &self,
        title: &str,
        relative_path: &str,
        contents: &str,
        now: chrono::NaiveDateTime,
    ) -> crate::templater::TemplateContext {
        let (block, _) = frontmatter::split(contents);
        let frontmatter = template_frontmatter(block.as_deref());
        let tags = crate::properties::parse(block.as_deref())
            .into_iter()
            .filter_map(|property| match property.value {
                crate::properties::PropValue::Tags(items) => Some(items),
                crate::properties::PropValue::Text(_)
                | crate::properties::PropValue::Number(_)
                | crate::properties::PropValue::Bool(_)
                | crate::properties::PropValue::Date(_)
                | crate::properties::PropValue::List(_)
                | crate::properties::PropValue::Empty
                | crate::properties::PropValue::Raw(_) => None,
            })
            .flatten()
            .collect();
        crate::templater::TemplateContext {
            title: title.to_string(),
            relative_path: relative_path.to_string(),
            now,
            creation: Some(now),
            modified: Some(now),
            frontmatter,
            tags,
            content: String::new(),
            selection: String::new(),
            allow_system_commands: self.templater_allow_execution,
        }
    }

    /// Expand a template for `action`, pausing on a prompt dialog
    /// when it asks a question. Templates without dynamic blocks
    /// take the plain core-variable path and never show a dialog.
    pub(super) fn begin_template(
        &mut self,
        contents: String,
        context: crate::templater::TemplateContext,
        action: crate::templater::TemplateAction,
        template_name: String,
        cx: &mut Context<Self>,
    ) {
        if self.template_prompt.is_some() {
            self.template_failed(action, "another template is waiting for an answer", cx);
            return;
        }
        let title = context.title.clone();
        let now = context.now;
        if !crate::templater::Session::has_dynamic_blocks(&contents) {
            let expanded = crate::templates::expand(&contents, &title, now);
            self.finish_template(action, expanded, cx);
            return;
        }
        let mut session = crate::templater::Session::new(contents, context);
        match session.run() {
            Ok(crate::templater::Step::Done(expanded)) => {
                let expanded = expand_core_after(expanded, &title, now);
                self.finish_template(action, expanded, cx);
            }
            Ok(crate::templater::Step::Ask(question)) => {
                self.ask_template_question(
                    session,
                    action,
                    question,
                    template_name,
                    title,
                    now,
                    cx,
                );
            }
            Err(message) => self.template_failed(action, &message, cx),
        }
    }

    pub(super) fn ask_template_question(
        &mut self,
        session: crate::templater::Session,
        action: crate::templater::TemplateAction,
        question: crate::templater::Question,
        template_name: String,
        title: String,
        now: chrono::NaiveDateTime,
        cx: &mut Context<Self>,
    ) {
        let field = make_template_prompt_field(&question, cx);
        // Filter-as-you-type for the suggester: the field changing
        // re-renders the option list.
        cx.subscribe(&field, |_, _, event, cx| {
            if let FieldEvent::Changed(_) = event {
                cx.notify();
            }
        })
        .detach();
        self.template_prompt = Some(crate::templater::PendingTemplate {
            session,
            action,
            question,
            field,
            focus_next: true,
            template_name,
            title,
            now,
        });
        cx.notify();
    }

    /// Resume a paused template with an answer (`None` = cancelled
    /// prompt, which templates see as `null` unless they asked to
    /// throw on cancel).
    pub(super) fn answer_template_question(
        &mut self,
        answer: Option<crate::templater::Value>,
        cx: &mut Context<Self>,
    ) {
        let Some(mut pending) = self.template_prompt.take() else {
            return;
        };
        pending.session.answer(answer);
        match pending.session.run() {
            Ok(crate::templater::Step::Done(expanded)) => {
                let expanded = expand_core_after(expanded, &pending.title, pending.now);
                self.finish_template(pending.action, expanded, cx);
            }
            Ok(crate::templater::Step::Ask(question)) => {
                self.ask_template_question(
                    pending.session,
                    pending.action,
                    question,
                    pending.template_name,
                    pending.title,
                    pending.now,
                    cx,
                );
            }
            Err(message) => self.template_failed(pending.action, &message, cx),
        }
    }

    pub(crate) fn submit_template_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = &self.template_prompt else {
            return;
        };
        match &pending.question {
            crate::templater::Question::Prompt { .. } => {
                let answer = pending.field.read(cx).content().to_string();
                self.answer_template_question(Some(crate::templater::Value::Str(answer)), cx);
            }
            crate::templater::Question::Suggester { .. } => {
                // Enter in the filter field chooses the first match.
                if let Some((index, _)) = pending.filtered_options(cx).first().cloned() {
                    self.choose_template_option(index, cx);
                }
            }
        }
    }

    pub(super) fn on_submit_template_prompt(
        &mut self,
        _: &SubmitTemplatePrompt,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.template_prompt.is_some() {
            self.submit_template_prompt(cx);
        }
    }

    pub(crate) fn choose_template_option(&mut self, index: usize, cx: &mut Context<Self>) {
        let value = match &self.template_prompt {
            Some(pending) => match &pending.question {
                crate::templater::Question::Suggester { values, .. } => values.get(index).cloned(),
                crate::templater::Question::Prompt { .. } => None,
            },
            None => None,
        };
        if let Some(value) = value {
            self.answer_template_question(Some(value), cx);
        }
    }

    /// The dialog's Cancel button: answer `null` and let the
    /// template decide what that means.
    pub(crate) fn cancel_template_prompt(&mut self, cx: &mut Context<Self>) {
        if self.template_prompt.is_some() {
            self.answer_template_question(None, cx);
        }
    }

    /// Esc / scrim / close button: abandon the whole template.
    /// Nothing is inserted or created — except a periodic note,
    /// which still opens as a plain note (the user asked for their
    /// daily note; only its template was abandoned).
    pub(crate) fn abort_template_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.template_prompt.take() else {
            return;
        };
        match pending.action {
            crate::templater::TemplateAction::Period { path, title } => {
                self.show_notice("Template cancelled; created a plain note", cx);
                self.open_or_create_note_at(&path, &title, None, cx);
            }
            crate::templater::TemplateAction::Insert { .. }
            | crate::templater::TemplateAction::Create { .. } => {
                self.show_notice("Template cancelled", cx);
                cx.notify();
            }
        }
    }

    /// A template error is a notice and no change — except a
    /// periodic note, which falls back to a plain heading so the
    /// daily note still opens.
    pub(super) fn template_failed(
        &mut self,
        action: crate::templater::TemplateAction,
        message: &str,
        cx: &mut Context<Self>,
    ) {
        match action {
            crate::templater::TemplateAction::Period { path, title } => {
                self.show_notice(
                    format!("Template failed ({message}); created a plain note"),
                    cx,
                );
                self.open_or_create_note_at(&path, &title, None, cx);
            }
            crate::templater::TemplateAction::Insert { .. }
            | crate::templater::TemplateAction::Create { .. } => {
                self.show_notice(format!("Template failed: {message}"), cx);
                cx.notify();
            }
        }
    }

    /// Land an expanded template on its target.
    pub(super) fn finish_template(
        &mut self,
        action: crate::templater::TemplateAction,
        expanded: crate::templates::Expanded,
        cx: &mut Context<Self>,
    ) {
        use crate::templater::TemplateAction;
        match action {
            TemplateAction::Insert {
                note,
                source,
                start,
                end,
                name,
            } => {
                let (new_source, caret) = crate::templates::splice(&source, start, end, &expanded);
                if let Some(current) = self.notes.get_mut(note) {
                    current.source = new_source.clone();
                }
                self.reload_open_document(note, &new_source, cx);
                self.place_caret(note, &new_source, caret, cx);
                self.on_note_edited(note, cx);
                self.pending_focus = self.note_id(note);
                self.show_notice(format!("Inserted template {name}"), cx);
            }
            TemplateAction::Create { path, title } => match path {
                Some(path) => {
                    self.open_or_create_note_at(&path, &title, Some(expanded), cx);
                }
                None => {
                    let (frontmatter, body) = frontmatter::split(&expanded.text);
                    let caret = expanded
                        .cursor
                        .and_then(|offset| body_cursor_offset(&expanded.text, &body, offset));
                    let id = self.notes.len();
                    self.notes.push(Note {
                        id: NoteId::next(),
                        title,
                        source: body.clone(),
                        frontmatter,
                        folder: None,
                        path: None,
                    });
                    self.show(id, cx);
                    if let Some(caret) = caret {
                        self.place_caret(id, &body, caret, cx);
                    }
                }
            },
            TemplateAction::Period { path, title } => {
                self.open_or_create_note_at(&path, &title, Some(expanded), cx);
            }
        }
    }

    /// Open (creating if needed) the `period` note for the period
    /// containing `date`. A disabled period says so instead of
    /// silently doing nothing — except through the daily-note paths
    /// (ribbon, calendar grid), which are core and always work.
    pub(crate) fn open_period_note(
        &mut self,
        period: crate::periodic::Period,
        date: chrono::NaiveDate,
        cx: &mut Context<Self>,
    ) {
        self.open_period_note_inner(period, date, false, cx);
    }

    pub(crate) fn open_period_note_current(
        &mut self,
        period: crate::periodic::Period,
        cx: &mut Context<Self>,
    ) {
        let today = chrono::Local::now().date_naive();
        self.open_period_note_inner(period, today, false, cx);
    }

    /// The calendar grid / ribbon daily-note path: always allowed.
    pub(crate) fn open_daily_for_date(&mut self, date: chrono::NaiveDate, cx: &mut Context<Self>) {
        self.open_period_note_inner(crate::periodic::Period::Daily, date, true, cx);
    }

    pub(super) fn open_period_note_inner(
        &mut self,
        period: crate::periodic::Period,
        date: chrono::NaiveDate,
        force: bool,
        cx: &mut Context<Self>,
    ) {
        use crate::periodic::Period;
        let config = self.periodic.get(period).clone();
        if !config.enabled && !force {
            self.show_notice(
                format!(
                    "{} notes are disabled in Settings → Templates",
                    period.label()
                ),
                cx,
            );
            return;
        }
        let Some(vault) = self.vault_path.clone() else {
            self.show_notice(
                format!("Open a vault before creating a {} note", period.noun()),
                cx,
            );
            return;
        };
        let candidates = self.period_note_candidates(&vault, period, &config, date);
        let Some(path) = candidates
            .iter()
            .find(|candidate| candidate.is_file())
            .cloned()
            .or_else(|| candidates.first().cloned())
        else {
            self.show_notice(
                format!(
                    "The {} note format/folder would leave the vault; check Settings → Templates",
                    period.noun()
                ),
                cx,
            );
            return;
        };
        let title = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_default()
            .to_string();
        self.last_period = Some((period, crate::periodic::period_start(period, date)));
        if period == Period::Daily {
            self.calendar.year = chrono::Datelike::year(&date);
            self.calendar.month = chrono::Datelike::month(&date);
        }
        // Template content only matters when the note is created.
        // A dynamic template may prompt first; the note is created
        // when the dialog finishes (or as a plain note if the
        // template is abandoned or fails).
        if !path.is_file()
            && let Some((contents, name)) = self.period_template(period, &config, cx)
        {
            let when = date.and_time(chrono::Local::now().time());
            let relative = crate::vault_config::relativize(&vault, &path).replace('\\', "/");
            let context = self.new_note_template_context(&title, &relative, &contents, when);
            self.begin_template(
                contents,
                context,
                crate::templater::TemplateAction::Period { path, title },
                name,
                cx,
            );
            return;
        }
        self.open_or_create_note_at(&path, &title, None, cx);
    }

    /// Where a period note may live, most-preferred first. The
    /// configured path wins; for daily notes the legacy locations
    /// (`Daily/<date>.md`, `<date>.md` at the root) are also checked
    /// so notes created before periodic config existed — or by
    /// Obsidian — are opened rather than duplicated.
    pub(super) fn period_note_candidates(
        &self,
        vault: &Path,
        period: crate::periodic::Period,
        config: &crate::periodic::PeriodConfig,
        date: chrono::NaiveDate,
    ) -> Vec<PathBuf> {
        use crate::periodic::Period;
        let mut candidates = Vec::new();
        if period == Period::Daily && config.folder.trim().is_empty() {
            // Legacy rule, unchanged from before periodic notes: the
            // Daily folder when the vault has one, else the root —
            // still honouring a custom filename format.
            let name = crate::periodic::note_name(period, config, date);
            if let Some(name) = name {
                let base = if vault.join("Daily").is_dir() {
                    vault.join("Daily")
                } else {
                    vault.to_path_buf()
                };
                let mut path = base;
                for part in name.split('/') {
                    path.push(part);
                }
                path.set_extension("md");
                candidates.push(path);
            }
        } else if let Some(path) = crate::periodic::note_path(vault, period, config, date) {
            candidates.push(path);
        }
        if period == Period::Daily {
            let title = daily_note_title(date);
            for legacy in [
                daily_note_path(vault, true, &title),
                daily_note_path(vault, false, &title),
            ] {
                if !candidates.contains(&legacy) {
                    candidates.push(legacy);
                }
            }
        }
        candidates
    }

    /// The configured template for a new period note as
    /// `(contents, display name)`, or `None` for a plain heading
    /// (no template configured). A configured template that cannot
    /// be found/read is a notice plus the plain heading, never a
    /// silent empty note.
    pub(super) fn period_template(
        &mut self,
        period: crate::periodic::Period,
        config: &crate::periodic::PeriodConfig,
        cx: &mut Context<Self>,
    ) -> Option<(String, String)> {
        let template_name = config.template.trim();
        if template_name.is_empty() {
            return None;
        }
        let vault = self.vault_path.clone()?;
        let Some(template) =
            crate::templates::find_template(&vault, &self.templates_folder, template_name)
        else {
            self.show_notice(
                format!(
                    "{} template \u{201c}{template_name}\u{201d} not found in {}; created a plain note",
                    period.label(),
                    self.templates_folder_display()
                ),
                cx,
            );
            return None;
        };
        match std::fs::read_to_string(&template.path) {
            Ok(contents) => Some((contents, template.name)),
            Err(error) => {
                self.show_notice(
                    format!("Could not read {} template: {error}", period.noun()),
                    cx,
                );
                None
            }
        }
    }

    /// Open the note at `path`, creating it first (with `expanded`
    /// content, or a plain heading) when it does not exist. Shared by
    /// template creation and periodic notes; mirrors the wikilink /
    /// daily-note creation pattern (own-write recording, index,
    /// git status, lazy load for an existing file the scan missed).
    pub(super) fn open_or_create_note_at(
        &mut self,
        path: &Path,
        title: &str,
        expanded: Option<crate::templates::Expanded>,
        cx: &mut Context<Self>,
    ) {
        // A `.todo` destination opens/creates a board, never a
        // note (periodic/template paths included).
        if crate::todo_format::is_todo_path(path) {
            if !path.is_file() {
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let board = crate::todo_format::TodoBoard::new(
                    crate::todo_format::todo_title_for_path(path),
                );
                if let Err(error) = crate::save::atomic_write_bytes(path, &board.to_bytes()) {
                    self.show_notice(format!("Could not create {title}: {error}"), cx);
                    return;
                }
            }
            self.register_todo_attachment(path);
            self.open_todo_path(path.to_path_buf(), cx);
            return;
        }
        if let Some(existing) = self.note_index_for_path(path) {
            self.show(existing, cx);
            return;
        }
        let exists = path.is_file();
        let mut caret = None;
        let (frontmatter, body) = if exists {
            (None, String::new())
        } else {
            let expanded = expanded.unwrap_or_else(|| crate::templates::Expanded {
                text: format!("# {title}\n\n"),
                cursor: None,
            });
            if let Some(parent) = path.parent()
                && let Err(error) = std::fs::create_dir_all(parent)
            {
                self.show_notice(format!("Could not create {title}: {error}"), cx);
                return;
            }
            let hash = crate::watcher::content_hash(expanded.text.as_bytes());
            self.own_writes.record_write(path, hash);
            if let Err(error) = crate::save::atomic_write(path, &expanded.text) {
                self.show_notice(format!("Could not create {title}: {error}"), cx);
                return;
            }
            self.disk_hashes.insert(path.to_path_buf(), hash);
            let (frontmatter, body) = frontmatter::split(&expanded.text);
            caret = expanded
                .cursor
                .and_then(|offset| body_cursor_offset(&expanded.text, &body, offset));
            (frontmatter, body)
        };
        let folder = self.ensure_folder_for_path(path);
        let id = self.notes.len();
        self.index_path_from_disk(path);
        self.notes.push(Note {
            id: NoteId::next(),
            title: title.to_string(),
            source: body.clone(),
            frontmatter,
            folder,
            path: Some(path.to_path_buf()),
        });
        self.refresh_git_status(cx);
        self.show(id, cx);
        if let Some(caret) = caret {
            self.place_caret(id, &body, caret, cx);
            self.pending_focus = self.note_id(id);
        }
    }

    /// Put `note`'s caret at byte `offset` into its body `source`.
    pub(super) fn place_caret(
        &mut self,
        note: usize,
        source: &str,
        offset: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.open.get(&note) else {
            return;
        };
        let editor = open.editor.clone();
        let cursor = match editor.read(cx).mode() {
            Mode::Source | Mode::LivePreview => {
                Cursor::new(0, Part::Code, offset.min(source.len()))
            }
            Mode::Blocks => {
                let marks = <App as markdown::AppExt>::marks(cx);
                markdown::parse_at(source, offset.min(source.len()), &marks).1
            }
        };
        editor.update(cx, |editor, cx| editor.select(Selection::at(cursor), cx));
    }

    pub(crate) fn calendar_state(&self) -> &crate::calendar_view::CalendarState {
        &self.calendar
    }

    pub(crate) fn calendar_jump_picker(&self) -> Entity<ui::date::Calendar> {
        self.calendar_jump.clone()
    }

    pub(crate) fn calendar_shift_month(&mut self, delta: i64, cx: &mut Context<Self>) {
        self.calendar.shift_months(delta);
        cx.notify();
    }

    pub(crate) fn calendar_go_today(&mut self, cx: &mut Context<Self>) {
        self.calendar = crate::calendar_view::CalendarState::today();
        cx.notify();
    }

    /// Whether a daily note exists for `date` (the calendar dot):
    /// any candidate location, in the explorer or on disk.
    pub(crate) fn daily_note_exists(&self, date: chrono::NaiveDate) -> bool {
        let Some(vault) = &self.vault_path else {
            return false;
        };
        let config = self.periodic.get(crate::periodic::Period::Daily);
        self.period_note_candidates(vault, crate::periodic::Period::Daily, config, date)
            .iter()
            .any(|path| path.is_file() || self.note_index_for_path(path).is_some())
    }

    /// Previous/next period note relative to the current one: the
    /// active note when its name parses as a default-format period
    /// note, else the last period note opened this session.
    pub(crate) fn period_nav(&mut self, delta: i64, cx: &mut Context<Self>) {
        let Some((period, date)) = self.current_period() else {
            self.show_notice(
                "Open a daily/weekly/monthly/quarterly/yearly note first, then step",
                cx,
            );
            return;
        };
        let Some(target) = crate::periodic::shift(period, date, delta) else {
            self.show_notice("That period is out of range", cx);
            return;
        };
        self.open_period_note_inner(period, target, true, cx);
    }

    pub(super) fn current_period(&self) -> Option<(crate::periodic::Period, chrono::NaiveDate)> {
        if let Some(note) = self.active_note()
            && let Some(found) = crate::periodic::detect_period(&self.note_title(note))
        {
            return Some(found);
        }
        self.last_period
    }

    /// Label for the calendar pane's previous/next row.
    pub(crate) fn current_period_label(&self) -> String {
        match self.current_period() {
            Some((period, date)) => {
                let config = self.periodic.get(period);
                let name = crate::periodic::note_name(period, config, date)
                    .unwrap_or_else(|| date.to_string());
                format!("{} · {name}", period.label())
            }
            None => "No period note open".to_string(),
        }
    }

    pub(crate) fn periodic_template_combobox(
        &self,
        period: crate::periodic::Period,
    ) -> Entity<ui::combobox::Combobox> {
        self.periodic_template_boxes
            .iter()
            .find(|(p, _)| *p == period)
            .map(|(_, combo)| combo.clone())
            .unwrap_or_else(|| self.periodic_template_boxes[0].1.clone())
    }

    /// (Re)build the per-period template comboboxes (Bezel
    /// `ui::combobox::Combobox`) from the templates currently in the
    /// folder. The combobox's item list is fixed at construction, so
    /// this runs on vault restore and whenever the Templates settings
    /// tab is shown. Choosing an item writes the period's template
    /// through to the vault config immediately. A configured template
    /// that is not in the folder shows as "(none)" but is left in the
    /// config untouched until the user picks something.
    pub(super) fn rebuild_period_template_comboboxes(&mut self, cx: &mut Context<Self>) {
        let templates = self.template_list();
        let mut boxes = Vec::new();
        for period in crate::periodic::Period::ALL {
            let mut names = vec![String::new()];
            names.extend(templates.iter().map(|template| template.relative.clone()));
            let items: Vec<SharedString> = std::iter::once(SharedString::from("(none)"))
                .chain(
                    templates
                        .iter()
                        .map(|template| SharedString::from(template.relative.clone())),
                )
                .collect();
            let current = self
                .periodic
                .get(period)
                .template
                .trim()
                .trim_end_matches(".md")
                .to_string();
            let selected = if current.is_empty() {
                0
            } else {
                templates
                    .iter()
                    .position(|template| {
                        template.relative.eq_ignore_ascii_case(&current)
                            || template.name.eq_ignore_ascii_case(&current)
                    })
                    .map(|index| index + 1)
                    .unwrap_or(0)
            };
            let combo = cx.new(|cx| {
                ui::combobox::Combobox::new(items, "Template", cx).with_selection(selected)
            });
            cx.subscribe(&combo, move |this, _, event, cx| {
                if let ui::combobox::ComboboxEvent::Selected(index) = event
                    && let Some(name) = names.get(*index)
                {
                    this.periodic.get_mut(period).template = name.clone();
                    this.persist_state(cx);
                    cx.notify();
                }
            })
            .detach();
            boxes.push((period, combo));
        }
        self.periodic_template_boxes = boxes;
    }

    // ---- quick capture / unique notes -----------------------------------
    //
    // The pure parts (config, format expansion, insertion, naming) live
    // in `quick_capture.rs`; what lives here is everything that must
    // respect note buffers. Capture into a target follows the same
    // rule as link rewriting: a dirty target is captured into its
    // buffer only (the next save/autosave carries it, unsaved edits
    // are never silently saved or clobbered), a clean open target is
    // written through atomically after the external-change check, and
    // a closed target is read fresh from disk, inserted into, and
    // written back atomically with the watcher told it was us.

    pub(crate) fn capture_state(&self) -> &crate::quick_capture::CaptureState {
        &self.capture
    }

    /// Every path-backed note as (path, title, vault-relative path),
    /// title-sorted — the note picker's items.
    pub(super) fn capture_note_list(&self) -> Vec<(PathBuf, String, String)> {
        let mut notes: Vec<(PathBuf, String, String)> = self
            .notes
            .iter()
            .filter_map(|note| {
                let path = note.path.clone()?;
                let relative = match self.vault_path.as_deref() {
                    Some(vault) => crate::vault_config::relativize(vault, &path),
                    None => path.to_string_lossy().to_string(),
                };
                Some((path, note.title.clone(), relative))
            })
            .collect();
        notes.sort_by_key(|a| a.1.to_lowercase());
        notes
    }

    /// Load this vault's capture config (vault open/switch). Choices
    /// are per-vault, so switching vaults swaps the whole config.
    pub(super) fn load_quick_capture_config(&mut self, vault: &Path, cx: &mut Context<Self>) {
        self.capture.config = crate::quick_capture::load_config(vault);
        self.capture.selected = 0;
        self.capture.picked_note = None;
        self.capture.error = None;
        self.capture.open = false;
        self.capture.settings_message = None;
        self.capture.sync_unique_fields(cx);
    }

    /// Write the capture config through immediately — every settings
    /// change calls this, never a deferred persist.
    pub(super) fn persist_capture_config(&self) -> Result<(), String> {
        let Some(vault) = self.vault_path.as_deref() else {
            return Err("Open a vault before configuring quick capture".to_string());
        };
        crate::quick_capture::save_config(vault, &self.capture.config)
            .map_err(|error| format!("Could not save quick-capture config: {error}"))
    }

    pub(crate) fn open_quick_capture(&mut self, cx: &mut Context<Self>) {
        if self.vault_path.is_none() {
            self.show_notice("Open a vault before capturing", cx);
            return;
        }
        // Default the picker to the active note: capturing into the
        // note you are looking at is the common case.
        if self.capture.picked_note.is_none()
            && let Some(path) = self.active_note().and_then(|note| self.note_path(note))
        {
            self.capture.picked_note = Some(path);
        }
        self.rebuild_note_picker(cx);
        self.capture.open = true;
        self.capture.error = None;
        self.capture.focus_next = true;
        cx.notify();
    }

    /// Rebuild the Bezel combobox with the vault's current notes. Its
    /// items are fixed at construction, so each dialog open builds a
    /// fresh one (preselecting the picked note) and subscribes anew;
    /// the old entity and its subscription are dropped with it.
    pub(super) fn rebuild_note_picker(&mut self, cx: &mut Context<Self>) {
        let notes = self.capture_note_list();
        let items: Vec<SharedString> = notes
            .iter()
            .map(|(_, title, relative)| {
                if relative == &format!("{title}.md") {
                    SharedString::from(title.clone())
                } else {
                    SharedString::from(format!("{title} \u{2014} {relative}"))
                }
            })
            .collect();
        let selected = self
            .capture
            .picked_note
            .as_ref()
            .and_then(|picked| notes.iter().position(|(path, _, _)| path == picked));
        self.capture.picker_paths = notes.into_iter().map(|(path, _, _)| path).collect();
        let picker = cx.new(|cx| {
            let combobox = ui::combobox::Combobox::new(items, "Pick a note\u{2026}", cx);
            match selected {
                Some(index) => combobox.with_selection(index),
                None => combobox,
            }
        });
        cx.subscribe(
            &picker,
            |this, _, event: &ui::combobox::ComboboxEvent, cx| {
                let ui::combobox::ComboboxEvent::Selected(index) = event;
                this.capture.picked_note = this.capture.picker_paths.get(*index).cloned();
                this.capture.error = None;
                cx.notify();
            },
        )
        .detach();
        self.capture.note_picker = picker;
    }

    pub(crate) fn close_quick_capture(&mut self, cx: &mut Context<Self>) {
        if self.capture.open {
            self.capture.open = false;
            self.capture.error = None;
            self.refocus_editor();
            cx.notify();
        }
    }

    pub(crate) fn select_capture_choice(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.capture.config.choices.len() {
            self.capture.selected = index;
            self.capture.error = None;
            cx.notify();
        }
    }

    pub(super) fn on_submit_capture(
        &mut self,
        _: &SubmitCapture,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.capture.open {
            self.submit_quick_capture(cx);
        }
    }

    /// Run the dialog's selected choice over its text. Failure keeps
    /// the dialog open with the text intact and the reason shown.
    pub(crate) fn submit_quick_capture(&mut self, cx: &mut Context<Self>) {
        use crate::quick_capture::{CaptureTarget, expand_format, resolve_note_path};
        let Some(choice) = self.capture.selected_choice().cloned() else {
            self.capture.error = Some("No capture choices configured".to_string());
            cx.notify();
            return;
        };
        let raw = self.capture.text.read(cx).content().to_string();
        let text = raw.trim();
        if text.is_empty() {
            self.capture.error = Some("Type something to capture first".to_string());
            cx.notify();
            return;
        }
        let Some(vault) = self.vault_path.clone() else {
            self.capture.error = Some("Open a vault before capturing".to_string());
            cx.notify();
            return;
        };
        let now = chrono::Local::now().naive_local();
        let entry = expand_format(&choice.format, text, now);
        let result = match choice.target {
            CaptureTarget::DailyNote => {
                let title = daily_note_title(now.date());
                // An existing daily note wins wherever it lives (the
                // same lookup open_daily_note does); otherwise the
                // Daily/-or-root rule decides where it is created.
                let path = self
                    .find_note(&title)
                    .and_then(|note| self.note_path(note))
                    .unwrap_or_else(|| {
                        daily_note_path(&vault, vault.join("Daily").is_dir(), &title)
                    });
                self.capture_into_path(&path, &title, &choice, &entry, cx)
            }
            CaptureTarget::InboxNote => {
                let relative = choice.target_path.as_deref().unwrap_or("Inbox.md");
                match resolve_note_path(&vault, relative) {
                    Some(path) => {
                        let title = path
                            .file_stem()
                            .and_then(|stem| stem.to_str())
                            .unwrap_or("Inbox")
                            .to_string();
                        self.capture_into_path(&path, &title, &choice, &entry, cx)
                    }
                    None => Err(format!(
                        "Inbox path \u{201c}{relative}\u{201d} is not a note inside the vault"
                    )),
                }
            }
            CaptureTarget::ExistingNote => {
                let path = match choice.target_path.as_deref() {
                    Some(relative) => resolve_note_path(&vault, relative),
                    None => self.capture.picked_note.clone(),
                };
                match path {
                    Some(path) => {
                        let title = self
                            .note_index_for_path(&path)
                            .map(|note| self.note_title(note))
                            .unwrap_or_else(|| {
                                path.file_stem()
                                    .and_then(|stem| stem.to_str())
                                    .unwrap_or("Note")
                                    .to_string()
                            });
                        self.capture_into_path(&path, &title, &choice, &entry, cx)
                    }
                    None => Err("Pick a note to capture into".to_string()),
                }
            }
            CaptureTarget::NewNote => self
                .create_note_from_capture(&choice, text, &entry, now, cx)
                .map(|note| {
                    let title = self.note_title(note);
                    self.show(note, cx);
                    format!("Captured to new note {title}")
                }),
        };
        match result {
            Ok(message) => {
                self.capture.open = false;
                self.capture.error = None;
                self.capture
                    .text
                    .update(cx, |field, cx| field.set_content("", cx));
                self.show_notice(message, cx);
            }
            Err(error) => {
                self.capture.error = Some(error);
                cx.notify();
            }
        }
    }

    /// Insert `entry` into the note at `path`, creating it (and its
    /// folders, and the configured heading) when missing. See the
    /// section comment for the open/dirty/closed rules.
    pub(super) fn capture_into_path(
        &mut self,
        path: &Path,
        title: &str,
        choice: &crate::quick_capture::CaptureChoice,
        entry: &str,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        use crate::quick_capture::insert_capture;
        let heading = choice.heading.as_deref();
        if let Some(note) = self.note_index_for_path(path) {
            let title = self.note_title(note);
            self.commit(note, cx);
            if self.dirty.contains(&note) {
                // Buffer only: the capture rides the next save with
                // the user's unsaved edits; nothing is written or
                // clobbered now. Reloading the document resets that
                // tab's undo history, as link rewriting does.
                let new_body =
                    insert_capture(&self.notes[note].source, entry, heading, choice.position);
                self.notes[note].source = new_body.clone();
                if self.open.contains_key(&note) {
                    self.reload_open_document(note, &new_body, cx);
                }
                self.on_note_edited(note, cx);
                return Ok(format!("Captured to {title}"));
            }
            if self.open.contains_key(&note) {
                // Clean and open: write through, but never over an
                // external edit made since the note was loaded.
                let baseline = self.disk_hashes.get(path).copied();
                let current = crate::watcher::disk_hash(path);
                if crate::watcher::save_decision(baseline, current, false)
                    == crate::watcher::SaveDecision::RefuseChangedOnDisk
                {
                    self.conflicts.insert(note);
                    return Err(format!(
                        "\u{201c}{title}\u{201d} changed on disk \u{2014} reload it before capturing"
                    ));
                }
                let new_body =
                    insert_capture(&self.notes[note].source, entry, heading, choice.position);
                let full = frontmatter::join(self.notes[note].frontmatter.as_deref(), &new_body);
                let previous = std::fs::read_to_string(path).ok();
                self.write_capture_file(path, &full, previous.as_deref())?;
                self.notes[note].source = new_body.clone();
                self.reload_open_document(note, &new_body, cx);
                self.conflicts.remove(&note);
                self.missing.remove(&note);
                self.index_note_content(note);
                self.refresh_git_status(cx);
                return Ok(format!("Captured to {title}"));
            }
        }
        // Closed (known or unknown to the explorer): read the file as
        // it is now so an external edit is appended to, never lost.
        let (frontmatter_block, body, previous) = match std::fs::read_to_string(path) {
            Ok(raw) => {
                let (block, body) = frontmatter::split(&raw);
                (block, body, Some(raw))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                (None, format!("# {title}\n\n"), None)
            }
            Err(error) => {
                return Err(format!("Could not read {}: {error}", path.display()));
            }
        };
        let new_body = insert_capture(&body, entry, heading, choice.position);
        let full = frontmatter::join(frontmatter_block.as_deref(), &new_body);
        if let Some(parent) = path.parent()
            && let Err(error) = std::fs::create_dir_all(parent)
        {
            return Err(format!("Could not create {}: {error}", parent.display()));
        }
        self.write_capture_file(path, &full, previous.as_deref())?;
        match self.note_index_for_path(path) {
            Some(note) => {
                self.notes[note].frontmatter = frontmatter_block;
                self.notes[note].source = new_body;
                self.missing.remove(&note);
                self.index_note_content(note);
            }
            None => {
                self.register_note_at_path(path, title, new_body, frontmatter_block);
                self.index_path_from_disk(path);
            }
        }
        self.refresh_git_status(cx);
        Ok(format!("Captured to {title}"))
    }

    /// Atomically write a capture, recording the write so the watcher
    /// does not report it back as an external change, snapshotting
    /// the version it replaces, and updating the disk baseline.
    pub(super) fn write_capture_file(
        &mut self,
        path: &Path,
        full_source: &str,
        previous: Option<&str>,
    ) -> Result<(), String> {
        let hash = crate::watcher::content_hash(full_source.as_bytes());
        self.own_writes.record_write(path, hash);
        // Snapshot before the overwrite lands (data safety).
        if let Some(previous) = previous.filter(|old| *old != full_source) {
            self.snapshot_previous_version(path, previous);
        }
        crate::save::atomic_write(path, full_source)
            .map_err(|error| format!("Could not write {}: {error}", path.display()))?;
        self.disk_hashes.insert(path.to_path_buf(), hash);
        Ok(())
    }

    /// Add a note the explorer has not seen yet (just created by a
    /// capture), returning its index.
    pub(super) fn register_note_at_path(
        &mut self,
        path: &Path,
        title: &str,
        body: String,
        frontmatter_block: Option<String>,
    ) -> usize {
        if let Some(note) = self.note_index_for_path(path) {
            return note;
        }
        let folder = self.ensure_folder_for_path(path);
        let id = self.notes.len();
        self.notes.push(Note {
            id: NoteId::next(),
            title: title.to_string(),
            source: body,
            frontmatter: frontmatter_block,
            folder,
            path: Some(path.to_path_buf()),
        });
        id
    }

    /// Create a note file that must not overwrite anything, trying
    /// collision candidates until `create_new` succeeds. `candidate`
    /// maps an attempt number to (stem, full contents).
    pub(super) fn create_note_file(
        &mut self,
        dir: &Path,
        cx: &mut Context<Self>,
        mut candidate: impl FnMut(usize) -> (String, String),
    ) -> Result<(usize, String), String> {
        if let Err(error) = std::fs::create_dir_all(dir) {
            return Err(format!("Could not create {}: {error}", dir.display()));
        }
        for attempt in 0..1000 {
            let (stem, contents) = candidate(attempt);
            // A `.todo` stem names a board, never a
            // `name.todo.md` note: capture/template text must
            // not silently become (or corrupt) a board, so
            // refuse with the board route named.
            if crate::todo_format::is_todo_name(&stem) {
                return Err(format!(
                    "\u{201c}{stem}\u{201d} is a todo board name; create it with New todo board instead"
                ));
            }
            let path = dir.join(format!("{stem}.md"));
            if self.note_index_for_path(&path).is_some() || path.exists() {
                continue;
            }
            let hash = crate::watcher::content_hash(contents.as_bytes());
            self.own_writes.record_write(&path, hash);
            match crate::quick_capture::create_new_file(&path, &contents) {
                Ok(()) => {
                    self.disk_hashes.insert(path.clone(), hash);
                    let note = self.register_note_at_path(&path, &stem, contents, None);
                    self.index_path_from_disk(&path);
                    self.refresh_git_status(cx);
                    return Ok((note, stem));
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => {
                    return Err(format!("Could not create {}: {error}", path.display()));
                }
            }
        }
        Err("Could not find a free note name".to_string())
    }

    /// The dialog's Unique note button: create a timestamp-ID note,
    /// carrying the capture text when there is any, and open it.
    pub(crate) fn capture_unique_note(&mut self, cx: &mut Context<Self>) {
        let raw = self.capture.text.read(cx).content().to_string();
        let text = raw.trim();
        let text = (!text.is_empty()).then(|| text.to_string());
        match self.create_unique_note(text, cx) {
            Ok(note) => {
                let title = self.note_title(note);
                self.capture.open = false;
                self.capture.error = None;
                self.capture
                    .text
                    .update(cx, |field, cx| field.set_content("", cx));
                self.show(note, cx);
                self.show_notice(format!("Created unique note {title}"), cx);
            }
            Err(error) => {
                self.capture.error = Some(error);
                cx.notify();
            }
        }
    }

    pub(super) fn create_unique_note(
        &mut self,
        text: Option<String>,
        cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        use crate::quick_capture::{resolve_in_vault, unique_candidate, unique_stem};
        let Some(vault) = self.vault_path.clone() else {
            return Err("Open a vault before creating a unique note".to_string());
        };
        let dir =
            resolve_in_vault(&vault, &self.capture.config.unique.folder).ok_or_else(|| {
                format!(
                    "Unique-note folder \u{201c}{}\u{201d} is outside the vault",
                    self.capture.config.unique.folder
                )
            })?;
        let base = unique_stem(
            &self.capture.config.unique.format,
            chrono::Local::now().naive_local(),
        );
        let (note, _) = self.create_note_file(&dir, cx, |attempt| {
            let stem = unique_candidate(&base, attempt);
            let contents = match &text {
                Some(text) => format!("# {stem}\n\n{text}\n"),
                None => format!("# {stem}\n\n"),
            };
            (stem, contents)
        })?;
        Ok(note)
    }

    /// A new note from capture text: first line is the title, the
    /// rest (or the formatted entry, for a non-default format) the
    /// body. Collision-safe like the unique creator.
    pub(super) fn create_note_from_capture(
        &mut self,
        choice: &crate::quick_capture::CaptureChoice,
        text: &str,
        entry: &str,
        now: chrono::NaiveDateTime,
        cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        use crate::quick_capture::{resolve_in_vault, title_candidate, title_from_capture};
        let Some(vault) = self.vault_path.clone() else {
            return Err("Open a vault before capturing".to_string());
        };
        let folder = choice.target_path.as_deref().unwrap_or("");
        let dir = resolve_in_vault(&vault, folder).ok_or_else(|| {
            format!("New-note folder \u{201c}{folder}\u{201d} is outside the vault")
        })?;
        let base = title_from_capture(text)
            .unwrap_or_else(|| format!("Capture {}", now.format("%Y-%m-%d")));
        // With the plain `{{VALUE}}` format the title line is not
        // repeated in the body; any other format's entry is the body
        // under the title heading.
        let rest: String = if choice.format.trim() == "{{VALUE}}" {
            let mut lines = text.lines();
            for line in lines.by_ref() {
                if !line.trim().is_empty() {
                    break;
                }
            }
            lines.collect::<Vec<_>>().join("\n").trim().to_string()
        } else {
            entry.trim().to_string()
        };
        let (note, _) = self.create_note_file(&dir, cx, |attempt| {
            let stem = title_candidate(&base, attempt);
            let contents = if rest.is_empty() {
                format!("# {stem}\n\n")
            } else {
                format!("# {stem}\n\n{rest}\n")
            };
            (stem, contents)
        })?;
        Ok(note)
    }

    // ---- quick-capture settings -----------------------------------------
    // Every change writes the config through immediately.

    /// Segmented-control setters for the add-choice form.
    pub(crate) fn set_capture_add_kind(
        &mut self,
        kind: crate::quick_capture::CaptureTarget,
        cx: &mut Context<Self>,
    ) {
        self.capture.add_kind = kind;
        cx.notify();
    }

    pub(crate) fn set_capture_add_position(
        &mut self,
        position: crate::quick_capture::CapturePosition,
        cx: &mut Context<Self>,
    ) {
        self.capture.add_position = position;
        cx.notify();
    }

    pub(crate) fn toggle_capture_advanced(&mut self, cx: &mut Context<Self>) {
        self.capture.settings_advanced_open = !self.capture.settings_advanced_open;
        cx.notify();
    }

    pub(crate) fn add_capture_choice(&mut self, cx: &mut Context<Self>) {
        use crate::quick_capture::{CaptureChoice, CaptureTarget};
        if self.vault_path.is_none() {
            self.capture.settings_message =
                Some("Open a vault before configuring quick capture.".to_string());
            cx.notify();
            return;
        }
        let name = self.capture.add_name.read(cx).content().trim().to_string();
        if name.is_empty() {
            self.capture.settings_message = Some("Give the choice a name first.".to_string());
            cx.notify();
            return;
        }
        let field = |entity: &Entity<TextField>| {
            let value = entity.read(cx).content().trim().to_string();
            (!value.is_empty()).then_some(value)
        };
        let target_path = field(&self.capture.add_target);
        let heading = field(&self.capture.add_heading);
        let format = field(&self.capture.add_format).unwrap_or_else(|| "{{VALUE}}".to_string());
        let kind = self.capture.add_kind;
        // Validate the target now, not at capture time.
        if let (Some(vault), Some(target)) = (self.vault_path.as_deref(), target_path.as_deref()) {
            let valid = match kind {
                CaptureTarget::InboxNote | CaptureTarget::ExistingNote => {
                    crate::quick_capture::resolve_note_path(vault, target).is_some()
                }
                CaptureTarget::NewNote => {
                    crate::quick_capture::resolve_in_vault(vault, target).is_some()
                }
                CaptureTarget::DailyNote => true,
            };
            if !valid {
                self.capture.settings_message = Some(format!(
                    "Target \u{201c}{target}\u{201d} is not inside the vault."
                ));
                cx.notify();
                return;
            }
        }
        self.capture.config.choices.push(CaptureChoice {
            name: name.clone(),
            target: kind,
            target_path,
            heading,
            format,
            position: self.capture.add_position,
        });
        self.capture.settings_message = Some(match self.persist_capture_config() {
            Ok(()) => format!("Added \u{201c}{name}\u{201d}."),
            Err(error) => error,
        });
        for entity in [
            &self.capture.add_name,
            &self.capture.add_target,
            &self.capture.add_heading,
            &self.capture.add_format,
        ] {
            entity.update(cx, |field, cx| field.set_content("", cx));
        }
        cx.notify();
    }

    pub(crate) fn delete_capture_choice(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.vault_path.is_none() {
            self.capture.settings_message =
                Some("Open a vault before configuring quick capture.".to_string());
            cx.notify();
            return;
        }
        if self.capture.config.choices.len() <= 1 {
            self.capture.settings_message = Some("Keep at least one capture choice.".to_string());
            cx.notify();
            return;
        }
        if index >= self.capture.config.choices.len() {
            return;
        }
        let removed = self.capture.config.choices.remove(index);
        if self.capture.selected >= self.capture.config.choices.len() {
            self.capture.selected = self.capture.config.choices.len() - 1;
        }
        self.capture.settings_message = Some(match self.persist_capture_config() {
            Ok(()) => format!("Deleted \u{201c}{}\u{201d}.", removed.name),
            Err(error) => error,
        });
        cx.notify();
    }

    pub(crate) fn reset_capture_choices(&mut self, cx: &mut Context<Self>) {
        if self.vault_path.is_none() {
            self.capture.settings_message =
                Some("Open a vault before configuring quick capture.".to_string());
            cx.notify();
            return;
        }
        self.capture.config.choices = crate::quick_capture::default_choices();
        self.capture.selected = 0;
        self.capture.settings_message = Some(match self.persist_capture_config() {
            Ok(()) => "Capture choices reset to defaults.".to_string(),
            Err(error) => error,
        });
        cx.notify();
    }

    pub(crate) fn save_unique_settings(&mut self, cx: &mut Context<Self>) {
        if self.vault_path.is_none() {
            self.capture.settings_message =
                Some("Open a vault before configuring quick capture.".to_string());
            cx.notify();
            return;
        }
        let format = self
            .capture
            .unique_format
            .read(cx)
            .content()
            .trim()
            .to_string();
        let folder = self
            .capture
            .unique_folder
            .read(cx)
            .content()
            .trim()
            .to_string();
        if format.is_empty() {
            self.capture.settings_message =
                Some("The unique-note format cannot be empty.".to_string());
            cx.notify();
            return;
        }
        if let Some(vault) = self.vault_path.as_deref()
            && crate::quick_capture::resolve_in_vault(vault, &folder).is_none()
        {
            self.capture.settings_message = Some(format!(
                "Folder \u{201c}{folder}\u{201d} is outside the vault."
            ));
            cx.notify();
            return;
        }
        self.capture.config.unique.format = format;
        self.capture.config.unique.folder = folder;
        self.capture.settings_message = Some(match self.persist_capture_config() {
            Ok(()) => "Unique-note settings saved.".to_string(),
            Err(error) => error,
        });
        cx.notify();
    }

    /// Unique-note fields write through on every keystroke, like the
    /// attachments-folder field; the Save button only validates and
    /// confirms. The sync flag keeps a vault-switch field sync from
    /// being read back as an edit.
    pub(super) fn unique_fields_changed(&mut self, cx: &mut Context<Self>) {
        if self.capture.syncing_unique {
            return;
        }
        let format = self.capture.unique_format.read(cx).content().to_string();
        let folder = self.capture.unique_folder.read(cx).content().to_string();
        if format == self.capture.config.unique.format
            && folder == self.capture.config.unique.folder
        {
            return;
        }
        self.capture.config.unique.format = format;
        self.capture.config.unique.folder = folder;
        if self.vault_path.is_some()
            && let Err(error) = self.persist_capture_config()
        {
            self.capture.settings_message = Some(error);
            cx.notify();
        }
    }
}
