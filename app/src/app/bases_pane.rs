//! `NotesApp` methods: bases pane.
//! Split mechanically from `app.rs` (Wave 7 architecture);
//! the methods are unchanged, only their visibility widened to
//! `pub(super)` so sibling modules and `app.rs` can call them.

use super::*;

impl NotesApp {
    // ---- bases ------------------------------------------------------------
    //
    // A `.base` file open in the editor area (see `bases.rs`). Like the
    // canvas it replaces the editor rather than taking a tab, but view
    // edits (sort, group, limit, add/delete view) write through to the
    // YAML at once, so there is no dirty guard on the way out — the
    // file on disk is always the view on screen.

    pub(crate) fn base_pane(&self) -> Option<&crate::bases::BasePane> {
        self.base_pane.as_ref()
    }

    /// Palette "New base": an `Untitled.base` in the vault root, opened.
    pub(crate) fn create_base(&mut self, cx: &mut Context<Self>) {
        self.create_base_in(None, cx);
    }

    /// Palette "Open base": the first base in the vault (the explorer
    /// opens any specific one), creating one when the vault has none.
    pub(crate) fn open_base_command(&mut self, cx: &mut Context<Self>) {
        if self.base_pane.is_some() {
            cx.notify();
            return;
        }
        let mut bases: Vec<PathBuf> = self
            .attachments
            .iter()
            .filter(|a| a.kind == crate::attachments::Kind::Base)
            .map(|a| a.path.clone())
            .collect();
        bases.sort();
        match bases.into_iter().next() {
            Some(path) => self.open_base_path(path, cx),
            None => self.create_base(cx),
        }
    }

    pub(super) fn create_base_in(&mut self, folder: Option<usize>, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            self.show_notice("Open a vault to create a base", cx);
            return;
        };
        if !self.leave_panes(cx) {
            return;
        }
        let dir = folder
            .and_then(|folder| self.folders.get(folder))
            .and_then(|folder| folder.path.clone())
            .unwrap_or_else(|| vault.clone());
        let taken: Vec<String> = std::fs::read_dir(&dir)
            .map(|entries| {
                entries
                    .filter_map(|entry| entry.ok())
                    .filter_map(|entry| entry.file_name().into_string().ok())
                    .collect()
            })
            .unwrap_or_default();
        let name = crate::bases::new_base_name(taken.iter().map(String::as_str));
        let path = dir.join(&name);
        let text = crate::bases::default_base_text();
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
                kind: crate::attachments::Kind::Base,
            });
        }
        self.refresh_git_status(cx);
        self.open_base_path(path, cx);
    }

    /// Open `path` as the base pane. A file that cannot be read is
    /// refused; one whose YAML does not parse opens showing the error
    /// and refuses edits, so nothing overwrites it.
    pub(crate) fn open_base_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self
            .base_pane
            .as_ref()
            .is_some_and(|pane| pane.path == path)
        {
            self.graph = None;
            self.attachment_preview = None;
            cx.notify();
            return;
        }
        if !self.leave_panes(cx) {
            return;
        }
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("Base")
            .to_string();
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) => {
                self.show_notice(format!("Could not open {name}: {error}"), cx);
                return;
            }
        };
        self.base_pane = Some(crate::bases::BasePane::new(path, name, &text));
        self.graph = None;
        self.attachment_preview = None;
        self.history_tab_active = false;
        cx.notify();
    }

    pub(crate) fn base_close(&mut self, cx: &mut Context<Self>) {
        if self.base_pane.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn base_switch_view(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(pane) = &mut self.base_pane
            && index < pane.base.views.len()
        {
            pane.active_view = index;
            cx.notify();
        }
    }

    /// Add a table/cards view copying the active view's columns, switch
    /// to it, and write the file (write-through, like every view edit).
    pub(crate) fn base_add_view(&mut self, kind: &str, cx: &mut Context<Self>) {
        let Some(pane) = &mut self.base_pane else {
            return;
        };
        if pane.parse_error.is_some() {
            return;
        }
        let order = pane
            .view()
            .map(|view| view.order.clone())
            .unwrap_or_else(|| vec!["file.name".to_string()]);
        let label = if kind == "cards" { "Cards" } else { "Table" };
        let mut name = label.to_string();
        let mut n = 2usize;
        while pane.base.views.iter().any(|view| view.name == name) {
            name = format!("{label} {n}");
            n += 1;
        }
        pane.base.views.push(crate::bases::View {
            kind: kind.to_string(),
            name,
            order,
            sort: Vec::new(),
            group_by: None,
            limit: None,
            filters: None,
            extra: Vec::new(),
        });
        pane.active_view = pane.base.views.len() - 1;
        self.base_write_through(cx);
    }

    pub(crate) fn base_delete_view(&mut self, cx: &mut Context<Self>) {
        let Some(pane) = &mut self.base_pane else {
            return;
        };
        if pane.parse_error.is_some() || pane.base.views.len() <= 1 {
            return;
        }
        pane.base.views.remove(pane.active_view);
        pane.active_view = pane.active_view.min(pane.base.views.len() - 1);
        self.base_write_through(cx);
    }

    /// A heading click: sort by that column, flipping direction when
    /// it is already the sort column (`ui::table::next_sort`
    /// semantics), persisted into the view's YAML.
    pub(crate) fn base_toggle_sort(&mut self, column: String, cx: &mut Context<Self>) {
        let Some(pane) = &mut self.base_pane else {
            return;
        };
        if pane.parse_error.is_some() {
            return;
        }
        let Some(view) = pane.base.views.get_mut(pane.active_view) else {
            return;
        };
        let ascending = match view.sort.first() {
            Some(spec) if spec.property == column => !spec.ascending,
            _ => true,
        };
        view.sort = vec![crate::bases::SortSpec {
            property: column,
            ascending,
            extra: Vec::new(),
        }];
        self.base_write_through(cx);
    }

    /// Cycle group-by through none and the view's columns.
    pub(crate) fn base_cycle_group(&mut self, cx: &mut Context<Self>) {
        let Some(pane) = &mut self.base_pane else {
            return;
        };
        if pane.parse_error.is_some() {
            return;
        }
        let Some(view) = pane.base.views.get_mut(pane.active_view) else {
            return;
        };
        let choices: Vec<Option<String>> = std::iter::once(None)
            .chain(
                view.order
                    .iter()
                    .filter(|column| column.as_str() != "file.name")
                    .cloned()
                    .map(Some),
            )
            .collect();
        let current = view.group_by.as_ref().map(|spec| spec.property.clone());
        let at = choices
            .iter()
            .position(|choice| *choice == current)
            .unwrap_or(0);
        let next = choices[(at + 1) % choices.len()].clone();
        view.group_by = next.map(|property| crate::bases::SortSpec {
            property,
            ascending: true,
            extra: Vec::new(),
        });
        self.base_write_through(cx);
    }

    /// Cycle the row limit: none, 10, 25, 50, 100.
    pub(crate) fn base_cycle_limit(&mut self, cx: &mut Context<Self>) {
        let Some(pane) = &mut self.base_pane else {
            return;
        };
        if pane.parse_error.is_some() {
            return;
        }
        let Some(view) = pane.base.views.get_mut(pane.active_view) else {
            return;
        };
        view.limit = match view.limit {
            None => Some(10),
            Some(10) => Some(25),
            Some(25) => Some(50),
            Some(50) => Some(100),
            Some(_) => None,
        };
        self.base_write_through(cx);
    }

    /// Write the open base back to its file after a view edit,
    /// refusing to silently overwrite an external edit (the canvas
    /// save's rule). The in-memory view stays as edited either way;
    /// the notice says why it did not land.
    pub(super) fn base_write_through(&mut self, cx: &mut Context<Self>) {
        let Some(pane) = &mut self.base_pane else {
            return;
        };
        pane.version = pane.version.wrapping_add(1);
        let (path, name, text, baseline) = (
            pane.path.clone(),
            pane.name.clone(),
            pane.base.to_text(),
            pane.disk_hash,
        );
        let current = crate::watcher::disk_hash(&path);
        if crate::watcher::save_decision(baseline, current, false)
            == crate::watcher::SaveDecision::RefuseChangedOnDisk
        {
            self.show_notice(
                format!(
                    "'{name}' changed on disk — view edit not saved; reopen the base to reload it"
                ),
                cx,
            );
            cx.notify();
            return;
        }
        let hash = crate::watcher::content_hash(text.as_bytes());
        self.own_writes.record_write(&path, hash);
        match crate::save::atomic_write(&path, &text) {
            Ok(()) => {
                if let Some(pane) = &mut self.base_pane
                    && pane.path == path
                {
                    pane.disk_hash = Some(hash);
                }
                self.refresh_git_status(cx);
            }
            Err(error) => {
                self.show_notice(format!("Could not save '{name}': {error}"), cx);
            }
        }
        cx.notify();
    }

    /// A row/card click: open that note (leaving the base behind).
    pub(crate) fn base_open_note(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        match self
            .notes
            .iter()
            .position(|note| note.path.as_ref() == Some(&path))
        {
            Some(note) => self.show(note, cx),
            None => self.show_notice(format!("{} is no longer in the vault", path.display()), cx),
        }
    }

    /// Add a card of `kind` at the middle of the view. A note card
    /// points at the active note (the explorer's notes are the picker
    /// Obsidian shows; here the active note plus drag-and-drop cover
    /// it without a modal). Text and link cards open for typing.
    pub(crate) fn canvas_add_card(
        &mut self,
        kind: crate::canvas_pane::CardKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::canvas_pane::CardKind;
        let file = match kind {
            CardKind::File => {
                let Some(vault) = self.vault_path.clone() else {
                    self.show_notice("Open a vault to add a note card", cx);
                    return;
                };
                let Some(path) = self.active_note_path() else {
                    self.show_notice(
                        "Open a note first — the note card points at the active note",
                        cx,
                    );
                    return;
                };
                Some(crate::canvas_pane::file_card_value(&vault, &path))
            }
            CardKind::Text | CardKind::Link | CardKind::Group => None,
        };
        let Some(pane) = &self.canvas_pane else {
            return;
        };
        let view = pane.view.clone();
        let added = view.update(cx, |view, cx| {
            view.update_editor(cx, |editor| {
                let node = crate::canvas_pane::make_card(
                    kind,
                    editor.canvas().mint(),
                    editor.center(),
                    file,
                );
                let id = node.id.clone();
                editor.submit([canvas::Change::AddNode { node, index: None }]);
                editor.select(Some(id.clone()));
                id
            })
        });
        if matches!(kind, CardKind::Text | CardKind::Link) {
            view.update(cx, |view, cx| view.edit_added(Some(added), window, cx));
        } else {
            self.focus_canvas_next = true;
        }
        cx.notify();
    }

    pub(crate) fn canvas_delete_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(pane) = &self.canvas_pane {
            let view = pane.view.clone();
            view.update(cx, |view, cx| {
                view.update_editor(cx, canvas::CanvasEditor::remove_selected);
            });
            self.focus_canvas_next = true;
            cx.notify();
        }
    }

    pub(crate) fn canvas_fit(&mut self, cx: &mut Context<Self>) {
        if let Some(pane) = &self.canvas_pane {
            let view = pane.view.clone();
            view.update(cx, |view, cx| {
                view.update_editor(cx, canvas::CanvasEditor::fit);
            });
            cx.notify();
        }
    }

    /// Files dropped on the board become file cards where they landed
    /// (vault-relative when they live in the vault).
    pub(super) fn canvas_drop_files(
        &mut self,
        at: gpui::Point<f32>,
        paths: &[PathBuf],
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = &self.canvas_pane else {
            return;
        };
        let vault = self.vault_path.clone().unwrap_or_default();
        let view = pane.view.clone();
        let at = (at.x.round() as i64, at.y.round() as i64);
        view.update(cx, |view, cx| {
            view.update_editor(cx, |editor| {
                let ids = editor.canvas().mint_n(paths.len());
                let mut changes = Vec::new();
                for (offset, (path, id)) in paths.iter().zip(ids).enumerate() {
                    let step = i64::try_from(offset).unwrap_or(0) * 24;
                    changes.push(canvas::Change::AddNode {
                        node: crate::canvas_pane::make_card(
                            crate::canvas_pane::CardKind::File,
                            id,
                            (at.0 + step, at.1 + step),
                            Some(crate::canvas_pane::file_card_value(&vault, path)),
                        ),
                        index: None,
                    });
                }
                editor.submit(changes);
            });
        });
        cx.notify();
    }

    /// A file card was double-clicked: open what it points at — a note
    /// in its tab, another canvas in the pane, an image as a preview,
    /// anything else in the default app.
    pub(super) fn open_canvas_file_card(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(pane) = &self.canvas_pane else {
            return;
        };
        let file = pane
            .view
            .read(cx)
            .editor()
            .canvas()
            .node(id)
            .and_then(|node| node.file.clone());
        let Some(file) = file else {
            return;
        };
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        let Some(target) = crate::canvas_pane::file_card_target(&vault, &file) else {
            self.show_notice(format!("'{file}' points outside the vault"), cx);
            return;
        };
        if crate::canvas_pane::is_canvas_path(&target) {
            self.open_canvas_path(target, cx);
        } else if crate::bases::is_base_path(&target) {
            self.open_base_path(target, cx);
        } else if let Some(note) = self.note_index_for_path(&target) {
            self.show(note, cx);
        } else if crate::attachments::classify(&target) == crate::attachments::Kind::Pdf
            && target.is_file()
        {
            self.open_pdf_viewer(target, 0, cx);
        } else if matches!(
            crate::attachments::classify(&target),
            crate::attachments::Kind::Image
                | crate::attachments::Kind::Audio
                | crate::attachments::Kind::Video
        ) && target.is_file()
        {
            if self.leave_panes(cx) {
                self.open_media_preview(target, cx);
            }
        } else if target.is_file() {
            self.open_path_in_default_app(&target, cx);
        } else {
            self.show_notice(format!("'{file}' was not found in this vault"), cx);
        }
    }

    /// Open the board's context menu (deferred from the event, which
    /// carries no window). Called from `render`.
    pub(super) fn open_pending_canvas_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((position, at, item)) = self.pending_canvas_menu.take() else {
            return;
        };
        if self.canvas_pane.is_none() {
            return;
        }
        use canvas::Item;
        let items = match &item {
            None => vec![
                menu::Item::action("Add text card").with_icon(glyph::SquarePen),
                menu::Item::action("Add link card").with_icon(glyph::Link2),
                menu::Item::action("Add group").with_icon(glyph::SquareDashed),
                menu::Item::Separator,
                menu::Item::action("Fit view").with_icon(glyph::Square),
            ],
            Some(Item::Node(_)) => vec![
                menu::Item::action("Open").with_icon(glyph::ExternalLink),
                menu::Item::action("Edit").with_icon(glyph::Pencil),
                menu::Item::Separator,
                menu::Item::action("Duplicate").with_icon(glyph::CopyPlus),
                menu::Item::action("Delete")
                    .with_icon(glyph::Trash)
                    .danger(),
                menu::Item::Separator,
                menu::Item::action("Fit view").with_icon(glyph::Square),
            ],
            Some(Item::Edge(_)) => vec![
                menu::Item::action("Delete edge")
                    .with_icon(glyph::Trash)
                    .danger(),
                menu::Item::Separator,
                menu::Item::action("Fit view").with_icon(glyph::Square),
            ],
        };
        let key = CanvasMenuKey {
            at: (at.x.round() as i64, at.y.round() as i64),
            item: item.clone(),
        };
        self.canvas_menu_key = Some(key.clone());
        let at = key.at;
        self.canvas_menu.open(
            key,
            Place::At(position),
            items,
            move |this, path, window, cx| {
                this.handle_canvas_menu(item.as_ref(), at, path, window, cx);
            },
            window,
            cx,
        );
    }

    pub(super) fn handle_canvas_menu(
        &mut self,
        item: Option<&canvas::Item>,
        at: (i64, i64),
        path: &[usize],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::canvas_pane::CardKind;
        use canvas::Item;
        let Some(&index) = path.first() else {
            return;
        };
        match (item, index) {
            (None, 0) => self.canvas_add_card_at(CardKind::Text, at, window, cx),
            (None, 1) => self.canvas_add_card_at(CardKind::Link, at, window, cx),
            (None, 2) => self.canvas_add_card_at(CardKind::Group, at, window, cx),
            (None, 4) => self.canvas_fit(cx),
            (Some(Item::Node(id)), 0) => {
                let id = id.clone();
                if let Some(pane) = &self.canvas_pane {
                    let view = pane.view.clone();
                    view.update(cx, |view, cx| {
                        view.open_node(&id, window, cx);
                    });
                }
            }
            (Some(Item::Node(_)), 1) => {
                if let Some(pane) = &self.canvas_pane {
                    let view = pane.view.clone();
                    view.update(cx, |view, cx| view.edit_selected(window, cx));
                }
            }
            (Some(Item::Node(_)), 3) => {
                if let Some(pane) = &self.canvas_pane {
                    let view = pane.view.clone();
                    view.update(cx, |view, cx| {
                        view.update_editor(cx, canvas::CanvasEditor::duplicate);
                    });
                }
            }
            (Some(Item::Node(_)), 4) | (Some(Item::Edge(_)), 0) => {
                self.canvas_delete_selected(cx);
            }
            (Some(Item::Node(_)), 6) | (Some(Item::Edge(_)), 2) => self.canvas_fit(cx),
            _ => {}
        }
    }

    /// A card added from the context menu, where the press landed.
    pub(super) fn canvas_add_card_at(
        &mut self,
        kind: crate::canvas_pane::CardKind,
        at: (i64, i64),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = &self.canvas_pane else {
            return;
        };
        let view = pane.view.clone();
        let added = view.update(cx, |view, cx| {
            view.update_editor(cx, |editor| {
                let node = crate::canvas_pane::make_card(kind, editor.canvas().mint(), at, None);
                let id = node.id.clone();
                editor.submit([canvas::Change::AddNode { node, index: None }]);
                editor.select(Some(id.clone()));
                id
            })
        });
        view.update(cx, |view, cx| view.edit_added(Some(added), window, cx));
        cx.notify();
    }

    pub(super) fn render_commit_list(
        &self,
        theme: &Theme,
        state: &VersionHistoryState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Virtualised: only on-screen commit rows are built, so
        // paging in thousands of commits stays flat. Rows are a
        // fixed height (summary ellipsised) as uniform_list needs.
        let header = gpui::div()
            .px(px(16.0))
            .py(px(8.0))
            .text_size(px(11.0))
            .text_color(if state.loading {
                theme.accent
            } else {
                theme.text_muted
            })
            .child(state.progress_label.clone());
        let view = cx.entity().downgrade();
        let list = ui::list::virtual_list(
            "vh-commits",
            state.commits.len(),
            px(56.0),
            &state.commit_scroll,
            move |range, _window, cx| {
                let Some(view) = view.upgrade() else {
                    return Vec::new();
                };
                view.update(cx, |this, cx| {
                    let theme = Theme::of(cx).clone();
                    let Some(state) = this.version_history.as_ref() else {
                        return Vec::new();
                    };
                    range
                        .filter_map(|i| {
                            let commit = state.commits.get(i)?;
                            let selected = state.selected == Some(i);
                            Some(
                                gpui::div()
                                    .id(("vh-commit", i))
                                    .role(gpui::Role::Button)
                                    .aria_label(format!(
                                        "Commit {}: {}",
                                        commit.short_hash, commit.summary
                                    ))
                                    .aria_selected(selected)
                                    .mx(px(8.0))
                                    .my(px(2.0))
                                    .h(px(52.0))
                                    .rounded(px(8.0))
                                    .px(px(10.0))
                                    .py(px(8.0))
                                    .cursor_pointer()
                                    .border_1()
                                    .border_color(if selected {
                                        theme.border
                                    } else {
                                        gpui::transparent_black()
                                    })
                                    .when(selected, |d| d.bg(theme.card_selected_bg()))
                                    .when(!selected, |d| d.hover(|s| s.bg(theme.element_hover)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.select_version_history_commit(i, cx)
                                    }))
                                    .child(
                                        stack::column()
                                            .gap(px(3.0))
                                            .child(
                                                gpui::div()
                                                    .text_color(theme.text)
                                                    .text_size(px(13.0))
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .whitespace_nowrap()
                                                    .overflow_hidden()
                                                    .text_ellipsis()
                                                    .child(commit.summary.clone()),
                                            )
                                            .child(
                                                gpui::div()
                                                    .flex()
                                                    .gap(px(8.0))
                                                    .text_color(theme.text_muted)
                                                    .text_size(px(11.0))
                                                    .whitespace_nowrap()
                                                    .overflow_hidden()
                                                    .child(commit.short_hash.clone())
                                                    .child("•")
                                                    .child(commit.author.clone())
                                                    .child("•")
                                                    .child(commit.date.clone()),
                                            ),
                                    ),
                            )
                        })
                        .collect::<Vec<_>>()
                })
            },
        );
        let mut column = stack::column().h_full().min_h_0().child(header);
        if state.commits.is_empty() && !state.loading {
            let not_repo = state.is_repo == Some(false);
            column = column.child(
                gpui::div()
                    .px(px(16.0))
                    .py(px(6.0))
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child(if not_repo {
                        "This vault is not a git repository, so there is no version history yet."
                    } else {
                        "No commits for this file yet."
                    }),
            );
            if not_repo {
                // CTA, not just an explanation (scenario audit): init
                // here, history re-scans on success.
                column = column.child(
                    gpui::div().px(px(16.0)).py(px(6.0)).child(
                        theme
                            .button(
                                "Initialise repository",
                                ui::widgets::ButtonStyle::Prominent,
                                None,
                            )
                            .id("vh-init-repo")
                            .on_click(cx.listener(|this, _, _, cx| this.git_init_repo(cx))),
                    ),
                );
            }
        }
        column = column.child(gpui::div().relative().flex_1().min_h_0().child(list));
        if let Some(total) = state.total_commits
            && total > state.commits.len()
        {
            column = column.child(
                gpui::div()
                    .px(px(16.0))
                    .py(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        gpui::div()
                            .text_size(px(11.0))
                            .text_color(theme.text_faint)
                            .child(format!(
                                "Showing newest {} of {total} commits",
                                state.commits.len()
                            )),
                    )
                    .child(
                        gpui::div()
                            .id("vh-load-more")
                            .role(gpui::Role::Button)
                            .aria_label("Load older commits")
                            .px(px(10.0))
                            .py(px(5.0))
                            .rounded(px(6.0))
                            .text_size(px(11.0))
                            .cursor_pointer()
                            .bg(theme.surface_raised)
                            .text_color(theme.text_muted)
                            .hover(|s| s.bg(theme.element_hover))
                            .on_click(
                                cx.listener(|this, _, _, cx| this.load_more_history_commits(cx)),
                            )
                            .child(if state.loading_more {
                                "Loading…"
                            } else {
                                "Load older commits"
                            }),
                    ),
            );
        }
        column.into_any_element()
    }

    pub(super) fn render_version_history(
        &self,
        theme: &Theme,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(state) = &self.version_history else {
            return gpui::div().into_any_element();
        };

        let mode = state.mode;
        let show_commits = state.show_commits;
        let additions = state.additions;
        let deletions = state.deletions;
        let title = state.title.clone();
        let path = state.path.display().to_string();
        let selected_commit = state.selected.and_then(|i| state.commits.get(i));

        let wrap_chip = shell::diff_wrap_chip(theme, self.settings.diff_wrap, cx);
        let mode_btn = |label: &'static str, m: DiffViewMode, theme: &Theme| {
            let active = mode == m;
            gpui::div()
                .id(SharedString::from(format!("vh-mode-{label}")))
                .role(gpui::Role::RadioButton)
                .aria_label(format!("{label} diff"))
                .aria_selected(active)
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(6.0))
                .text_size(px(11.0))
                .cursor_pointer()
                .bg(if active {
                    theme.accent
                } else {
                    theme.surface_raised
                })
                .text_color(if active {
                    theme.on_accent
                } else {
                    theme.text_muted
                })
                .hover(|s| {
                    s.bg(if active {
                        theme.accent
                    } else {
                        theme.element_hover
                    })
                })
                .on_click(
                    cx.listener(move |this, _, _, cx| this.toggle_version_history_mode(m, cx)),
                )
                .child(label)
        };

        let commits_toggle = {
            let active = show_commits;
            gpui::div()
                .id("vh-toggle-commits")
                .role(gpui::Role::Switch)
                .aria_label("Show commits")
                .aria_toggled(if active {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(6.0))
                .text_size(px(11.0))
                .cursor_pointer()
                .bg(if active {
                    theme.surface_raised
                } else {
                    theme.element_hover
                })
                .text_color(theme.text_muted)
                .hover(|s| s.bg(theme.element_hover))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_version_history_commits(cx)))
                .child(if show_commits {
                    "Hide commits"
                } else {
                    "Show commits"
                })
        };

        let header = gpui::div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .px(px(14.0))
            .py(px(10.0))
            .border_b_1()
            .border_color(theme.border_faint)
            .bg(theme.content_bg())
            .child(
                shell::icon(theme, self.painter, "vh-back", glyph::ChevronLeft, false)
                    .id("vh-back")
                    .tooltip(|window, cx| Tooltip::text("Back to note", window, cx))
                    .on_click(cx.listener(|this, _, _, cx| this.close_version_history(cx))),
            )
            .child(
                stack::column()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.0))
                    .child(
                        stack::row()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                gpui::div()
                                    .text_color(theme.text)
                                    .text_size(px(14.0))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(format!("Version history — {title}")),
                            )
                            .child(
                                gpui::div()
                                    .text_size(px(12.0))
                                    .text_color(theme.success)
                                    .child(format!("+{additions}")),
                            )
                            .child(
                                gpui::div()
                                    .text_size(px(12.0))
                                    .text_color(theme.danger)
                                    .child(format!("-{deletions}")),
                            ),
                    )
                    .child(
                        gpui::div()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(if let Some(commit) = selected_commit {
                                format!("{}  •  {}  •  {}", path, commit.short_hash, commit.summary)
                            } else {
                                path
                            }),
                    ),
            )
            .child(
                gpui::div()
                    .id("vh-restore-version")
                    .role(gpui::Role::Button)
                    .aria_label("Restore this version")
                    .px(px(10.0))
                    .py(px(5.0))
                    .rounded(px(6.0))
                    .text_size(px(11.0))
                    .cursor_pointer()
                    .bg(theme.surface_raised)
                    .text_color(theme.text_muted)
                    .hover(|s| s.bg(theme.element_hover))
                    .tooltip(|window, cx| {
                        Tooltip::text(
                            "Restore this version (current text is snapshotted first)",
                            window,
                            cx,
                        )
                    })
                    .on_click(
                        cx.listener(|this, _, _, cx| this.request_restore_history_version(cx)),
                    )
                    .child("Restore this version"),
            )
            .child(commits_toggle)
            .child(wrap_chip)
            .child(
                gpui::div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(mode_btn("Split", DiffViewMode::Split, theme))
                    .child(mode_btn("Unified", DiffViewMode::Unified, theme)),
            );

        let diff_content = diff_view::render_rows(theme, &state.display, self.settings.diff_wrap);
        let diff_pane = gpui::div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(
                stack::column()
                    .size_full()
                    .child(
                        gpui::div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(14.0))
                            .py(px(8.0))
                            .border_b_1()
                            .border_color(theme.border_faint)
                            .bg(theme.sidebar_bg())
                            .child(
                                gpui::div()
                                    .text_size(px(11.0))
                                    .text_color(theme.text_muted)
                                    .child(match mode {
                                        DiffViewMode::Split => "Split diff",
                                        DiffViewMode::Unified => "Unified diff",
                                    }),
                            )
                            .child(
                                gpui::div()
                                    .text_size(px(11.0))
                                    .text_color(theme.text_faint)
                                    .child(format!("{} rows", state.display.len())),
                            ),
                    )
                    .child(
                        scroll::pane("vh-diff-scroll", Axes::Both)
                            .flex_1()
                            .min_h_0()
                            .child(gpui::div().min_w_full().child(diff_content)),
                    ),
            );

        let mut body = gpui::div()
            .flex()
            .flex_row()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden();

        if show_commits {
            body = body.child(
                gpui::div()
                    .w(px(340.0))
                    .min_w(px(240.0))
                    .max_w(px(420.0))
                    .h_full()
                    .min_h_0()
                    .border_r_1()
                    .border_color(theme.border_faint)
                    .overflow_hidden()
                    .child(self.render_commit_list(theme, state, cx)),
            );
        }
        body = body.child(diff_pane);

        // Full-panel view (like a note/editor panel), not a modal overlay.
        gpui::div()
            .id("version-history-panel")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .min_h_0()
            .overflow_hidden()
            .bg(theme.content_bg())
            .child(header)
            .child(body)
            .into_any_element()
    }

    pub(super) fn render_mermaid_viewer(
        &mut self,
        theme: &Theme,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(code) = self.mermaid_viewer.clone() else {
            return gpui::div().into_any_element();
        };

        let zoom = self.mermaid_viewer_zoom.clamp(0.25, 6.0);
        let png = markdown::fence::mermaid::png(&code, 14.0, theme, 2.5);
        let content: AnyElement = if let Some(bytes) = png {
            if let Ok(decoded) = image::load_from_memory(&bytes) {
                let rgba = decoded.to_rgba8();
                let (w, h) = rgba.dimensions();
                // png() rendered at 2.5x SVG pixels; display at a readable base size.
                let base_w = w as f32 / 2.5;
                let base_h = h as f32 / 2.5;
                let frame = image::Frame::new(rgba);
                let render = std::sync::Arc::new(gpui::RenderImage::new(vec![frame]));
                gpui::img(gpui::ImageSource::Render(render))
                    .w(gpui::px(base_w * zoom))
                    .h(gpui::px(base_h * zoom))
                    .max_w(gpui::px(base_w * zoom))
                    .max_h(gpui::px(base_h * zoom))
                    .into_any_element()
            } else {
                gpui::div()
                    .text_color(theme.text_muted)
                    .child("Could not render diagram.")
                    .into_any_element()
            }
        } else {
            gpui::div()
                .text_color(theme.danger)
                .child("Could not render diagram.")
                .into_any_element()
        };

        let zoom_label = format!("{}%", (zoom * 100.0).round() as i32);
        let make_zoom_btn = |id: &'static str, label: &'static str, next: f32| {
            let theme = theme.clone();
            gpui::div()
                .id(id)
                .px(gpui::px(10.0))
                .py(gpui::px(5.0))
                .rounded(gpui::px(8.0))
                .hover(|s| s.bg(theme.element_hover))
                .cursor_pointer()
                .text_color(theme.text_muted)
                .text_size(gpui::px(12.0))
                .child(label)
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.mermaid_viewer_zoom = next.clamp(0.25, 6.0);
                    cx.notify();
                }))
        };

        let backdrop = gpui::div()
            .id("mermaid-viewer-backdrop")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .p(gpui::px(24.0))
            .bg(theme.scrim())
            // Block page scroll/interaction behind the modal.
            .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_mermaid_viewer(cx)),
            );

        let card = gpui::div()
            .id("mermaid-viewer-card")
            .max_w(gpui::px(1500.0))
            .max_h(gpui::px(940.0))
            .w_full()
            .h_full()
            .rounded(gpui::px(14.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_overlay)
            .overflow_hidden()
            .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                gpui::div()
                    .flex()
                    .flex_col()
                    .size_full()
                    .child(
                        stack::row()
                            .items_center()
                            .justify_between()
                            .px(gpui::px(16.0))
                            .py(gpui::px(10.0))
                            .border_b_1()
                            .border_color(theme.border)
                            .child(
                                gpui::div()
                                    .text_size(gpui::px(13.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme.text)
                                    .child("Mermaid diagram"),
                            )
                            .child(
                                stack::row()
                                    .items_center()
                                    .gap(gpui::px(4.0))
                                    .child(make_zoom_btn(
                                        "mermaid-viewer-zoom-out",
                                        "−",
                                        (zoom / 1.2).max(0.25),
                                    ))
                                    .child(
                                        gpui::div()
                                            .min_w(gpui::px(52.0))
                                            .text_center()
                                            .text_size(gpui::px(12.0))
                                            .text_color(theme.text_muted)
                                            .child(zoom_label),
                                    )
                                    .child(make_zoom_btn(
                                        "mermaid-viewer-zoom-in",
                                        "+",
                                        (zoom * 1.2).min(6.0),
                                    ))
                                    .child({
                                        let theme = theme.clone();
                                        gpui::div()
                                            .id("mermaid-viewer-zoom-reset")
                                            .px(gpui::px(10.0))
                                            .py(gpui::px(5.0))
                                            .rounded(gpui::px(8.0))
                                            .hover(|s| s.bg(theme.element_hover))
                                            .cursor_pointer()
                                            .text_color(theme.text_muted)
                                            .text_size(gpui::px(12.0))
                                            .child("Reset")
                                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.mermaid_viewer_zoom = 1.0;
                                                this.mermaid_viewer_pan = gpui::Point::default();
                                                cx.notify();
                                            }))
                                    })
                                    .child(
                                        gpui::div()
                                            .id("mermaid-viewer-edit")
                                            .ml(gpui::px(8.0))
                                            .px(gpui::px(10.0))
                                            .py(gpui::px(5.0))
                                            .rounded(gpui::px(8.0))
                                            .hover(|s| s.bg(theme.element_hover))
                                            .cursor_pointer()
                                            .text_color(theme.text_muted)
                                            .text_size(gpui::px(12.0))
                                            .child("Edit")
                                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.edit_viewed_diagram(cx)
                                            })),
                                    )
                                    .child(
                                        gpui::div()
                                            .id("mermaid-viewer-close")
                                            .ml(gpui::px(8.0))
                                            .px(gpui::px(10.0))
                                            .py(gpui::px(5.0))
                                            .rounded(gpui::px(8.0))
                                            .hover(|s| s.bg(theme.element_hover))
                                            .cursor_pointer()
                                            .text_color(theme.text_muted)
                                            .child("Close")
                                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.close_mermaid_viewer(cx)
                                            })),
                                    ),
                            ),
                    )
                    .child({
                        let pan = self.mermaid_viewer_pan;
                        let dragging = self.mermaid_viewer_drag.is_some();
                        gpui::div()
                            .id("mermaid-viewer-body")
                            .flex_1()
                            .min_h_0()
                            .relative()
                            .overflow_hidden()
                            .cursor(if dragging {
                                gpui::CursorStyle::ClosedHand
                            } else {
                                gpui::CursorStyle::OpenHand
                            })
                            .on_scroll(cx.listener(|this, event: &gpui::ScrollEvent, _, cx| {
                                cx.stop_propagation();
                                let delta = event.delta.pixel_delta(gpui::px(16.0));
                                let y: f32 = delta.y.into();
                                if y.abs() > 0.0 {
                                    let factor = if y > 0.0 { 1.08 } else { 1.0 / 1.08 };
                                    this.mermaid_viewer_zoom =
                                        (this.mermaid_viewer_zoom * factor).clamp(0.25, 6.0);
                                    cx.notify();
                                }
                            }))
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.mermaid_viewer_drag =
                                        Some((event.position, this.mermaid_viewer_pan));
                                    cx.notify();
                                }),
                            )
                            .on_mouse_move(cx.listener(
                                |this, event: &gpui::MouseMoveEvent, _, cx| {
                                    let Some((from, pan)) = this.mermaid_viewer_drag else {
                                        return;
                                    };
                                    if !event.dragging() {
                                        return;
                                    }
                                    this.mermaid_viewer_pan = pan + (event.position - from);
                                    cx.notify();
                                },
                            ))
                            .on_mouse_up(
                                gpui::MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    if this.mermaid_viewer_drag.take().is_some() {
                                        cx.notify();
                                    }
                                }),
                            )
                            .on_mouse_up_out(
                                gpui::MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    if this.mermaid_viewer_drag.take().is_some() {
                                        cx.notify();
                                    }
                                }),
                            )
                            .child(
                                gpui::div()
                                    .absolute()
                                    .inset_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .overflow_hidden()
                                    .child(
                                        gpui::div()
                                            .relative()
                                            .left(pan.x)
                                            .top(pan.y)
                                            .child(content),
                                    ),
                            )
                    }),
            );

        backdrop.child(card).into_any_element()
    }

    pub(crate) fn set_settings_tab(
        &mut self,
        tab: crate::settings::SettingsTab,
        cx: &mut Context<Self>,
    ) {
        self.settings.tab = tab;
        if tab == crate::settings::SettingsTab::Templates {
            // Refresh the template comboboxes from the folder as it is now.
            self.rebuild_period_template_comboboxes(cx);
        }
        cx.notify();
    }

    pub(super) fn on_open_settings(
        &mut self,
        _: &OpenSettings,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_settings(cx);
    }

    pub(super) fn on_close_settings(
        &mut self,
        _: &CloseSettings,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Escape dismisses the topmost dialog first, in reverse
        // paint order (see the overlay stack in `Render::render`).
        // Every overlay that can be up is listed: an Esc that fell
        // through to Settings (or nowhere) while a dialog was up was
        // the Wave 11 keyboard audit's most common dead end.
        if self.icon_target.is_some() {
            self.close_icon_picker(cx);
            return;
        }
        if self.tab_group_editing.is_some() {
            self.close_tab_group_editor(cx);
            return;
        }
        if self.workspace_switcher_open {
            self.close_workspace_switcher(cx);
            return;
        }
        if self.task_dialog.is_some() {
            self.close_task_dialog(cx);
            return;
        }
        if self.vault_replace.open {
            self.close_vault_replace(cx);
            return;
        }
        if self.capture.open {
            self.close_quick_capture(cx);
            return;
        }
        if self.template_prompt.is_some() {
            self.abort_template_prompt(cx);
            return;
        }
        if self.template_picker_open {
            self.close_template_picker(cx);
            return;
        }
        if self.switcher_open {
            self.close_switcher(cx);
            return;
        }
        if self.palette_open {
            self.close_palette(cx);
            return;
        }
        if self.snapshot_browser.is_some() {
            self.close_snapshot_browser(cx);
            return;
        }
        if self.sync_escape(cx) {
            return;
        }
        if self.git_escape(cx) {
            return;
        }
        if self.tag_rename.is_some() {
            self.tag_rename = None;
            self.refocus_editor();
            cx.notify();
            return;
        }
        if self.pending_delete.is_some() {
            self.cancel_delete(cx);
            return;
        }
        if self.help_open {
            self.close_help(cx);
            return;
        }
        if self.diagram_editor.is_some() {
            self.close_diagram_editor(cx);
            return;
        }
        if self.import_wizard.is_some() {
            self.close_import_wizard(cx);
            return;
        }
        if self.mermaid_viewer.is_some() {
            self.close_mermaid_viewer(cx);
            return;
        }
        if self.export_dialog.open {
            self.close_export_dialog(cx);
            return;
        }
        if self.pdf_export.open {
            self.close_pdf_export(cx);
            return;
        }
        if self.find_is_open() {
            self.close_find(cx);
            return;
        }
        if self.graph.is_some() && !self.settings.open {
            self.graph_close(cx);
            return;
        }
        self.close_settings(cx);
    }
}
