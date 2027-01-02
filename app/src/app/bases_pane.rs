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
            .and_then(|folder| self.folder_dir(folder))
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
            .px(px(theme::layout::space_16()))
            .py(px(theme::layout::space_8()))
            .text_size(crate::ui_tokens::TEXT_LABEL)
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
            px(theme::layout::LENGTH_64),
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
                                    .mx(px(theme::layout::space_8()))
                                    .my(px(theme::layout::space_2()))
                                    .h(px(theme::layout::HEIGHT_60))
                                    .rounded(px(theme::corner::radius(8.0)))
                                    .px(px(theme::layout::space_10()))
                                    .py(px(theme::layout::space_8()))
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
                                    .flex()
                                    .gap(px(theme::layout::space_10()))
                                    .child(
                                        stack::column()
                                            .items_center()
                                            .pt(px(theme::layout::space_4()))
                                            .child(
                                                gpui::div()
                                                    .w(px(theme::layout::WIDTH_9))
                                                    .h(px(theme::layout::HEIGHT_9))
                                                    .rounded_full()
                                                    .bg(if selected {
                                                        theme.accent
                                                    } else {
                                                        theme.text_faint
                                                    }),
                                            )
                                            .child(
                                                gpui::div()
                                                    .w(px(theme::layout::WIDTH_2))
                                                    .flex_1()
                                                    .bg(theme.border_faint),
                                            ),
                                    )
                                    .child(
                                        stack::column()
                                            .flex_1()
                                            .min_w_0()
                                            .gap(px(theme::layout::space_3()))
                                            .child(
                                                gpui::div()
                                                    .text_color(theme.text)
                                                    .text_size(crate::ui_tokens::TEXT_BODY)
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .whitespace_nowrap()
                                                    .overflow_hidden()
                                                    .text_ellipsis()
                                                    .child(commit.summary.clone()),
                                            )
                                            .child(
                                                gpui::div()
                                                    .flex()
                                                    .gap(px(theme::layout::space_8()))
                                                    .text_color(theme.text_muted)
                                                    .text_size(crate::ui_tokens::TEXT_LABEL)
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
                    .px(px(theme::layout::space_16()))
                    .py(px(theme::layout::space_6()))
                    .text_size(crate::ui_tokens::TEXT_SMALL)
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
                    gpui::div()
                        .px(px(theme::layout::space_16()))
                        .py(px(theme::layout::space_6()))
                        .child(
                            self.tab_press(
                                theme,
                                "vh-init-repo",
                                theme
                                    .button(
                                        "Initialise repository",
                                        ui::widgets::ButtonStyle::Prominent,
                                        None,
                                    )
                                    .id("vh-init-repo"),
                                cx,
                                |this, _window, cx| this.git_init_repo(cx),
                            ),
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
                    .px(px(theme::layout::space_16()))
                    .py(px(theme::layout::space_10()))
                    .flex()
                    .items_center()
                    .gap(px(theme::layout::space_10()))
                    .child(
                        gpui::div()
                            .text_size(crate::ui_tokens::TEXT_LABEL)
                            .text_color(theme.text_faint)
                            .child(format!(
                                "Showing newest {} of {total} commits",
                                state.commits.len()
                            )),
                    )
                    .child(self.tab_press(
                        theme,
                        "vh-load-more",
                        shell::diff_chip(
                            theme,
                            "vh-load-more",
                            if state.loading_more {
                                "Loading…"
                            } else {
                                "Load older commits"
                            },
                            "Load older commits for this file",
                            false,
                        ),
                        cx,
                        |this, _window, cx| this.load_more_history_commits(cx),
                    )),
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
        let pane = state.pane;
        let show_commits = state.show_commits && pane != HistoryPane::Blame;
        let additions = state.additions;
        let deletions = state.deletions;
        let title = state.title.clone();
        let path = state.path.display().to_string();
        let selected_commit = state.selected.and_then(|i| state.commits.get(i));

        let wrap_chip = self.tab_press(
            theme,
            "diff-wrap",
            shell::diff_wrap_chip(theme, self.settings.diff_wrap),
            cx,
            |this, _window, cx| this.toggle_diff_wrap(cx),
        );
        let mode_btn =
            |label: &'static str, m: DiffViewMode, theme: &Theme, cx: &mut Context<Self>| {
                let active = mode == m;
                self.tab_press(
                    theme,
                    &format!("vh-mode-{label}"),
                    shell::diff_chip(
                        theme,
                        format!("vh-mode-{label}"),
                        label,
                        if m == DiffViewMode::Split {
                            "Split diff"
                        } else {
                            "Unified diff"
                        },
                        active,
                    )
                    .role(gpui::Role::RadioButton)
                    .aria_label(format!("{label} diff"))
                    .aria_selected(active),
                    cx,
                    move |this, _window, cx| this.toggle_version_history_mode(m, cx),
                )
            };

        let commits_toggle = self.tab_press(
            theme,
            "vh-toggle-commits",
            shell::diff_chip(
                theme,
                "vh-toggle-commits",
                if show_commits {
                    "Hide commits"
                } else {
                    "Show commits"
                },
                "Show or hide the commit list",
                show_commits,
            )
            .role(gpui::Role::Switch)
            .aria_label("Show commits")
            .aria_toggled(if show_commits {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            }),
            cx,
            |this, _window, cx| this.toggle_version_history_commits(cx),
        );

        let pane_chip = |target: HistoryPane, cx: &mut Context<Self>| {
            let active = pane == target;
            self.tab_press(
                theme,
                &format!("vh-pane-{}", target.label()),
                shell::diff_chip(
                    theme,
                    format!("vh-pane-{}", target.label()),
                    target.label(),
                    match target {
                        HistoryPane::Diff => "Per-commit diff",
                        HistoryPane::Preview => "Rendered note at this commit",
                        HistoryPane::TimeMachine => {
                            "Scrub through this note's history (read-only preview)"
                        }
                        HistoryPane::Blame => "Who last touched each line",
                    },
                    active,
                )
                .role(gpui::Role::RadioButton)
                .aria_label(target.label())
                .aria_selected(active),
                cx,
                move |this, _window, cx| this.set_history_pane(target, cx),
            )
        };

        let header = gpui::div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(theme::layout::space_10()))
            .px(px(theme::layout::space_20()))
            .py(px(theme::layout::space_14()))
            .border_b_1()
            .border_color(theme.border_faint)
            .bg(theme.content_bg())
            .child(
                self.tab_press(
                    theme,
                    "vh-back",
                    shell::icon(theme, self.painter, "vh-back", glyph::ChevronLeft, false)
                        .id("vh-back")
                        .tooltip(|window, cx| Tooltip::text("Back to note", window, cx)),
                    cx,
                    |this, _window, cx| this.close_version_history(cx),
                ),
            )
            .child(
                stack::column()
                    .flex_1()
                    .min_w_0()
                    .gap(px(theme::layout::space_2()))
                    .child(
                        stack::row()
                            .items_center()
                            .gap(px(theme::layout::space_10()))
                            .child(
                                gpui::div()
                                    .text_color(theme.text)
                                    .text_size(crate::ui_tokens::TEXT_SUBHEAD)
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(format!(
                                        "{} \u{2014} {title}",
                                        match pane {
                                            HistoryPane::Diff => "Version history",
                                            HistoryPane::Preview => "Preview",
                                            HistoryPane::TimeMachine => "Time machine",
                                            HistoryPane::Blame => "Blame",
                                        }
                                    )),
                            )
                            .child(
                                gpui::div()
                                    .text_size(crate::ui_tokens::TEXT_SMALL)
                                    .text_color(theme.success)
                                    .child(format!("+{additions}")),
                            )
                            .child(
                                gpui::div()
                                    .text_size(crate::ui_tokens::TEXT_SMALL)
                                    .text_color(theme.danger)
                                    .child(format!("-{deletions}")),
                            ),
                    )
                    .child(
                        gpui::div()
                            .text_size(crate::ui_tokens::TEXT_LABEL)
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
            .child(self.tab_press(
                theme,
                "vh-restore-version",
                shell::diff_chip(
                    theme,
                    "vh-restore-version",
                    "Restore this version",
                    "Restore this version (current text is snapshotted first)",
                    false,
                ),
                cx,
                |this, _window, cx| this.request_restore_history_version(cx),
            ))
            .child(
                gpui::div()
                    .flex()
                    .items_center()
                    .gap(px(theme::layout::space_6()))
                    .child(pane_chip(HistoryPane::Diff, cx))
                    .child(pane_chip(HistoryPane::Preview, cx))
                    .child(pane_chip(HistoryPane::TimeMachine, cx))
                    .child(pane_chip(HistoryPane::Blame, cx)),
            )
            .when(pane != HistoryPane::Blame, |header| {
                header.child(commits_toggle)
            })
            .when(pane == HistoryPane::Diff, |header| {
                header.child(wrap_chip).child(
                    gpui::div()
                        .flex()
                        .items_center()
                        .gap(px(theme::layout::space_6()))
                        .child(mode_btn("Split", DiffViewMode::Split, theme, cx))
                        .child(mode_btn("Unified", DiffViewMode::Unified, theme, cx)),
                )
            });

        let query = state.search.read(cx).content().to_string();
        let matches = diff_view::search_match_rows(&state.display, &query);
        let current = matches
            .get(state.search_current.min(matches.len().saturating_sub(1)))
            .copied();
        let diff_content = diff_view::render_rows_search(
            theme,
            &state.display,
            true, // history always soft-wraps: notes are prose, not code
            Some(&query),
            current,
        );
        let toolbar = shell::diff_toolbar(
            theme,
            self,
            shell::DiffTools {
                prefix: "vh-diff",
                match_label: shell::diff_match_label(&query, matches.len(), state.search_current),
                context: state.context,
                copy_label: selected_commit.map(|commit| commit.short_hash.clone()),
            },
            state.search.clone(),
            cx,
            Self::step_history_search,
            Self::expand_history_context,
            Self::copy_history_hash,
        );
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
                            .px(px(theme::layout::space_14()))
                            .py(px(theme::layout::space_8()))
                            .border_b_1()
                            .border_color(theme.border_faint)
                            .bg(theme.sidebar_bg())
                            .child(
                                gpui::div()
                                    .text_size(crate::ui_tokens::TEXT_LABEL)
                                    .text_color(theme.text_muted)
                                    .child(match selected_commit {
                                        Some(commit) => format!(
                                            "{} \u{b7} compared with its parent \u{b7} +{additions} \u{2212}{deletions}",
                                            commit.short_hash
                                        ),
                                        None => "Select a commit".to_string(),
                                    }),
                            )
                            .child(
                                gpui::div()
                                    .text_size(crate::ui_tokens::TEXT_LABEL)
                                    .text_color(theme.text_faint)
                                    .child(match mode {
                                        DiffViewMode::Split => "Split",
                                        DiffViewMode::Unified => "Unified",
                                    }),
                            ),
                    )
                    .child(toolbar)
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
                    .w(px(theme::layout::WIDTH_340))
                    .min_w(px(theme::layout::WIDTH_240))
                    .max_w(px(theme::layout::WIDTH_420))
                    .h_full()
                    .min_h_0()
                    .border_r_1()
                    .border_color(theme.border_faint)
                    .overflow_hidden()
                    .child(self.render_commit_list(theme, state, cx)),
            );
        }
        body = body.child(match pane {
            HistoryPane::Diff => diff_pane.into_any_element(),
            HistoryPane::Preview => self.render_history_preview_pane(theme, state, _window, cx),
            HistoryPane::TimeMachine => self.render_time_machine_pane(theme, state, cx),
            HistoryPane::Blame => self.render_blame_pane(theme, state, cx),
        });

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

    /// Rendered preview: the note at the selected commit, painted
    /// as markdown (headings/lists/Bengali prose readable), not raw
    /// diff lines. Read-only; Restore in the header.
    fn render_history_preview_pane(
        &self,
        theme: &Theme,
        state: &VersionHistoryState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body: AnyElement = if state.preview_loading && state.preview.is_none() {
            gpui::div()
                .px(px(theme::layout::space_24()))
                .py(px(theme::layout::space_20()))
                .text_color(theme.text_muted)
                .child("Loading this version\u{2026}")
                .into_any_element()
        } else if let Some(text) = &state.preview {
            let doc = markdown::parse(text);
            gpui::div()
                .px(px(theme::layout::space_32()))
                .py(px(theme::layout::space_24()))
                .child(markdown::render_with(
                    &doc,
                    markdown::Editing {
                        caption: markdown::Caption::Hidden,
                        copy: markdown::CopyButton::Hidden,
                        text_color: Some(theme.text),
                        ..markdown::Editing::default()
                    },
                    window,
                    cx,
                ))
                .into_any_element()
        } else {
            gpui::div()
                .px(px(theme::layout::space_24()))
                .py(px(theme::layout::space_20()))
                .text_color(theme.text_muted)
                .child("Select a commit to preview the note as it was.")
                .into_any_element()
        };
        gpui::div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(
                scroll::pane("vh-preview-scroll", Axes::Vertical)
                    .size_full()
                    .child(
                        gpui::div()
                            .max_w(px(theme::layout::WIDTH_820))
                            .mx_auto()
                            .child(body),
                    ),
            )
            .into_any_element()
    }

    /// Time machine: scrub slider (oldest left, newest right) over
    /// the loaded commits + a read-only preview of the note exactly
    /// as it was at the selected commit. Restore (header) re-reads
    /// the full version and snapshots the current text first.
    fn render_time_machine_pane(
        &self,
        theme: &Theme,
        state: &VersionHistoryState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use ui::widgets::{Controls as _, SliderDrag, slider_fraction};
        let total = state.commits.len();
        let selected = state.selected.unwrap_or(0);
        let fraction = if total > 1 {
            1.0 - selected as f32 / (total - 1) as f32
        } else {
            1.0
        };
        let commit_label = match state.commits.get(selected) {
            Some(commit) => format!(
                "Version {} of {total}  \u{b7}  {}  \u{b7}  {}  \u{b7}  {}  \u{b7}  {}",
                total - selected,
                commit.date,
                commit.author,
                commit.short_hash,
                commit.summary
            ),
            None => {
                if state.loading {
                    "Scanning git history\u{2026}".to_string()
                } else if state.is_repo == Some(false) {
                    "This vault is not a git repository, so there is no history to scrub."
                        .to_string()
                } else {
                    "No commits for this file yet \u{2014} commit it from the Git panel and its history will appear here."
                        .to_string()
                }
            }
        };
        let step_btn = |id: &'static str, label: &'static str, delta: isize| {
            gpui::div()
                .id(id)
                .role(gpui::Role::Button)
                .aria_label(label)
                .px(px(theme::layout::space_10()))
                .py(px(theme::layout::space_5()))
                .rounded(px(theme::corner::radius(6.0)))
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .cursor_pointer()
                .bg(theme.surface_raised)
                .text_color(theme.text_muted)
                .hover(|s| s.bg(theme.element_hover))
                .on_click(cx.listener(move |this, _, _, cx| this.step_time_machine(delta, cx)))
                .child(label)
        };
        let slider_id: gpui::ElementId = "vh-time-machine-scrub".into();
        let scrub = theme
            .slider(fraction.clamp(0.0, 1.0))
            .id(slider_id.clone())
            .flex_1()
            .on_drag(SliderDrag(slider_id), |_, _, _, cx| cx.new(|_| gpui::Empty))
            .on_drag_move(cx.listener(
                move |this, event: &gpui::DragMoveEvent<SliderDrag>, _, cx| {
                    let Some(fraction) = slider_fraction(event, "vh-time-machine-scrub", cx) else {
                        return;
                    };
                    this.scrub_time_machine(fraction, cx);
                },
            ));
        let preview_text = if state.preview_loading && state.preview.is_none() {
            "Loading this version\u{2026}".to_string()
        } else {
            state.preview.clone().unwrap_or_default()
        };
        let total_lines = preview_text.lines().count();
        let shown_lines = total_lines.min(3000);
        let mut lines = stack::column()
            .px(px(theme::layout::space_14()))
            .py(px(theme::layout::space_10()));
        for (index, line) in preview_text.lines().take(shown_lines).enumerate() {
            lines = lines.child(
                stack::row()
                    .gap(px(theme::layout::space_12()))
                    .child(
                        gpui::div()
                            .w(px(theme::layout::WIDTH_44))
                            .flex_none()
                            .text_size(crate::ui_tokens::TEXT_LABEL)
                            .text_color(theme.text_faint)
                            .child(format!("{}", index + 1)),
                    )
                    .child(
                        gpui::div()
                            .flex_1()
                            .min_w_0()
                            .text_size(crate::ui_tokens::TEXT_SMALL_PLUS)
                            .text_color(theme.text)
                            .child(if line.is_empty() {
                                " ".to_string()
                            } else {
                                line.to_string()
                            }),
                    ),
            );
        }
        if total_lines > shown_lines {
            lines = lines.child(
                gpui::div()
                    .pt(px(theme::layout::space_8()))
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .text_color(theme.text_faint)
                    .child(format!(
                        "Preview truncated: showing {shown_lines} of {total_lines} lines. Restore still uses the full version."
                    )),
            );
        }
        gpui::div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(
                stack::column()
                    .size_full()
                    .child(
                        stack::column()
                            .gap(px(theme::layout::space_8()))
                            .px(px(theme::layout::space_14()))
                            .py(px(theme::layout::space_10()))
                            .border_b_1()
                            .border_color(theme.border_faint)
                            .bg(theme.sidebar_bg())
                            .child(
                                stack::row()
                                    .items_center()
                                    .gap(px(theme::layout::space_10()))
                                    .child(
                                        gpui::div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(crate::ui_tokens::TEXT_SMALL)
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(theme.text)
                                            .child(commit_label),
                                    )
                                    .child(
                                        gpui::div()
                                            .flex_none()
                                            .px(px(theme::layout::space_8()))
                                            .py(px(theme::layout::space_3()))
                                            .rounded(px(theme::corner::radius(6.0)))
                                            .bg(theme.surface_raised)
                                            .text_size(crate::ui_tokens::TEXT_LABEL)
                                            .text_color(theme.text_muted)
                                            .child("Read-only preview"),
                                    ),
                            )
                            .child(
                                stack::row()
                                    .items_center()
                                    .gap(px(theme::layout::space_10()))
                                    .child(step_btn("vh-tm-older", "\u{2190} Older", 1))
                                    .child(
                                        gpui::div()
                                            .text_size(crate::ui_tokens::TEXT_LABEL)
                                            .text_color(theme.text_faint)
                                            .child("Oldest"),
                                    )
                                    .child(scrub)
                                    .child(
                                        gpui::div()
                                            .text_size(crate::ui_tokens::TEXT_LABEL)
                                            .text_color(theme.text_faint)
                                            .child("Newest"),
                                    )
                                    .child(step_btn("vh-tm-newer", "Newer \u{2192}", -1)),
                            ),
                    )
                    .child(
                        scroll::pane("vh-time-machine-scroll", Axes::Both)
                            .flex_1()
                            .min_h_0()
                            .child(gpui::div().min_w_full().child(lines)),
                    ),
            )
            .into_any_element()
    }

    /// Blame: one row per line, author/date/commit gutter (repeated
    /// only when the commit changes), click a row to jump to that
    /// commit's diff. Virtualised for long notes.
    fn render_blame_pane(
        &self,
        theme: &Theme,
        state: &VersionHistoryState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if state.blame_loading {
            return gpui::div()
                .flex_1()
                .p(px(theme::layout::space_16()))
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child("Running git blame\u{2026}")
                .into_any_element();
        }
        if let Some(error) = &state.blame_error {
            return gpui::div()
                .flex_1()
                .p(px(theme::layout::space_16()))
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.danger)
                .child(error.clone())
                .into_any_element();
        }
        if state.blame.is_empty() {
            return gpui::div()
                .flex_1()
                .p(px(theme::layout::space_16()))
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(
                    "No blame yet \u{2014} this file has no committed lines (untracked, empty, or not in a git repository).",
                )
                .into_any_element();
        }
        let view = cx.entity().downgrade();
        let list = ui::list::virtual_list(
            "vh-blame",
            state.blame.len(),
            px(theme::layout::LENGTH_24),
            &state.blame_scroll,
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
                            let line = state.blame.get(i)?;
                            // Gutter repeats only when the commit
                            // changes, so a run of lines by one
                            // author reads as one block.
                            let first_of_block = i == 0
                                || state
                                    .blame
                                    .get(i - 1)
                                    .is_none_or(|prev| prev.hash != line.hash);
                            let hash = line.hash.clone();
                            let gutter = if !first_of_block {
                                String::new()
                            } else if line.uncommitted {
                                line.author.clone()
                            } else {
                                format!("{}  {}  {}", line.author, line.date, line.short_hash)
                            };
                            Some(
                                stack::row()
                                    .id(("vh-blame-row", i))
                                    .role(gpui::Role::Button)
                                    .aria_label(format!(
                                        "Line {}: {} ({})",
                                        line.line_no, line.author, line.summary
                                    ))
                                    .items_center()
                                    .gap(px(theme::layout::space_12()))
                                    .px(px(theme::layout::space_14()))
                                    .h(px(theme::layout::HEIGHT_24))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(theme.element_hover))
                                    .tooltip({
                                        let tip = if line.uncommitted {
                                            "Not committed yet".to_string()
                                        } else {
                                            format!(
                                                "{} \u{b7} {} \u{b7} {}",
                                                line.short_hash, line.summary, line.date
                                            )
                                        };
                                        move |window, cx| Tooltip::text(tip.clone(), window, cx)
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.blame_jump_to_commit(hash.clone(), cx)
                                    }))
                                    .child(
                                        gpui::div()
                                            .w(px(theme::layout::WIDTH_250))
                                            .flex_none()
                                            .truncate()
                                            .text_size(crate::ui_tokens::TEXT_LABEL)
                                            .text_color(if line.uncommitted {
                                                theme.warning
                                            } else {
                                                theme.text_muted
                                            })
                                            .child(gutter),
                                    )
                                    .child(
                                        gpui::div()
                                            .w(px(theme::layout::WIDTH_44))
                                            .flex_none()
                                            .text_size(crate::ui_tokens::TEXT_LABEL)
                                            .text_color(theme.text_faint)
                                            .child(format!("{}", line.line_no)),
                                    )
                                    .child(
                                        gpui::div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(crate::ui_tokens::TEXT_SMALL_PLUS)
                                            .text_color(theme.text)
                                            .child(if line.content.is_empty() {
                                                " ".to_string()
                                            } else {
                                                line.content.clone()
                                            }),
                                    )
                                    .into_any_element(),
                            )
                        })
                        .collect::<Vec<_>>()
                })
            },
        );
        let truncated = state.blame.len() >= crate::git::MAX_BLAME_LINES;
        stack::column()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(
                gpui::div()
                    .px(px(theme::layout::space_14()))
                    .py(px(theme::layout::space_8()))
                    .border_b_1()
                    .border_color(theme.border_faint)
                    .bg(theme.sidebar_bg())
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .text_color(theme.text_muted)
                    .child(format!(
                        "{} lines blamed{} \u{b7} click a line to see its commit",
                        state.blame.len(),
                        if truncated {
                            " (truncated for performance)"
                        } else {
                            ""
                        }
                    )),
            )
            .child(gpui::div().relative().flex_1().min_h_0().child(list))
            .into_any_element()
    }

    /// Expanded mermaid viewer. Reuses the markdown fence's own diagram
    /// renderer (`prepare`/`raster`) at the viewer's zoom — the old code
    /// called the PDF `png()` path every frame: fixed 2.5x raster,
    /// flattened onto white (dark-theme labels faint on white), PNG
    /// encode+decode per frame, upscaled past its pixels when zooming.
    /// Expanded viewer keys: +/− zoom, 0 refits. Esc is the modal stack's.
    pub(super) fn mermaid_viewer_keystroke(
        &mut self,
        keystroke: &gpui::Keystroke,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.mermaid_viewer.is_none() || keystroke.modifiers.control || keystroke.modifiers.alt {
            return false;
        }
        // Zoom from the last explicit level (fit scale lives in paint).
        let current = self.mermaid_viewer_zoom;
        match keystroke.key.as_str() {
            "+" | "=" => {
                self.mermaid_viewer_fit = false;
                self.mermaid_viewer_zoom = (current * 1.25).clamp(0.1, 8.0);
            }
            "-" => {
                self.mermaid_viewer_fit = false;
                self.mermaid_viewer_zoom = (current / 1.25).clamp(0.1, 8.0);
            }
            "0" => {
                self.mermaid_viewer_fit = true;
                self.mermaid_viewer_pan = gpui::Point::default();
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    pub(super) fn render_mermaid_viewer(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use markdown::fence::mermaid::DiagramBackground;
        use std::hash::{Hash, Hasher};

        let Some(code) = self.mermaid_viewer.clone() else {
            return gpui::div().into_any_element();
        };
        let background = self.mermaid_viewer_bg;

        // Draw once per (source, background, theme); rasterize once per
        // quantized scale bucket. Pan/zoom within a bucket reuses both.
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        (code.as_str(), background, self.theme_name).hash(&mut hasher);
        let key = hasher.finish();
        if self
            .mermaid_viewer_prepared
            .as_ref()
            .is_none_or(|(at, _)| *at != key)
        {
            self.mermaid_viewer_prepared =
                markdown::fence::mermaid::prepare(&code, 14.0, theme, background)
                    .map(|prepared| (key, prepared));
            if let Some((_, _, image)) = self.mermaid_viewer_raster.take() {
                cx.drop_image(image, Some(window));
            }
        }
        let Some((_, prepared)) = &self.mermaid_viewer_prepared else {
            return gpui::div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(theme.scrim())
                .occlude()
                .text_color(theme.danger)
                .child("Could not render diagram.")
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.close_mermaid_viewer(cx)),
                )
                .into_any_element();
        };
        let natural = prepared.natural();

        // Fit-to-window by default (the diagram used to sit tiny in a huge
        // empty modal); explicit zoom leaves fit. Card is capped at
        // 1500x940 inside 24px backdrop padding, header ~57px.
        let viewport = window.viewport_size();
        let body_w = (f32::from(viewport.width) - 48.0).min(1500.0);
        let body_h = (f32::from(viewport.height) - 48.0).min(940.0) - 57.0;
        let fit_scale = {
            let ratio =
                ((body_w - 48.0) / natural.0.max(1.0)).min((body_h - 48.0) / natural.1.max(1.0));
            if ratio > 0.0 {
                ratio.clamp(0.05, 4.0)
            } else {
                1.0
            }
        };
        let zoom = if self.mermaid_viewer_fit {
            fit_scale
        } else {
            self.mermaid_viewer_zoom.clamp(0.1, 8.0)
        };

        let want_scale =
            markdown::fence::mermaid::raster_scale(zoom, window.scale_factor(), natural);
        let cached = self
            .mermaid_viewer_raster
            .as_ref()
            .filter(|(at_key, at_scale, _)| *at_key == key && *at_scale == want_scale)
            .map(|(_, _, image)| image.clone());
        let image = match cached {
            Some(image) => Some(image),
            None => {
                let raster = self
                    .mermaid_viewer_prepared
                    .as_ref()
                    .and_then(|(_, prepared)| prepared.raster(zoom, window.scale_factor()));
                match raster {
                    Some(raster) => {
                        if let Some((_, _, old)) = self.mermaid_viewer_raster.replace((
                            key,
                            raster.scale,
                            raster.image.clone(),
                        )) {
                            cx.drop_image(old, Some(window));
                        }
                        Some(raster.image)
                    }
                    None => None,
                }
            }
        };
        let content: AnyElement = match image {
            Some(image) => gpui::img(gpui::ImageSource::Render(image))
                .w(gpui::px(natural.0 * zoom))
                .h(gpui::px(natural.1 * zoom))
                .into_any_element(),
            None => gpui::div()
                .text_color(theme.danger)
                .child("Could not render diagram.")
                .into_any_element(),
        };

        let zoom_label = format!("{}%", (zoom * 100.0).round() as i32);
        let button = |id: &'static str, label: &'static str| {
            let theme = theme.clone();
            gpui::div()
                .id(id)
                .px(gpui::px(theme::layout::LENGTH_10))
                .py(gpui::px(theme::layout::LENGTH_5))
                .rounded(gpui::px(theme::corner::radius(8.0)))
                .hover(|s| s.bg(theme.element_hover))
                .cursor_pointer()
                .text_color(theme.text_muted)
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .child(label)
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };
        let zoom_to = |factor: f32, current: f32| {
            cx.listener(move |this, _, _, cx| {
                this.mermaid_viewer_fit = false;
                this.mermaid_viewer_zoom = (current * factor).clamp(0.1, 8.0);
                cx.notify();
            })
        };

        // Background segmented control: Theme / Transparent / White / Dark.
        let mut background_control = stack::row()
            .items_center()
            .gap(gpui::px(theme::layout::LENGTH_2))
            .p(gpui::px(theme::layout::LENGTH_2))
            .rounded(gpui::px(theme::layout::LENGTH_9))
            .bg(theme.surface_overlay);
        for mode in DiagramBackground::ALL {
            let selected = mode == background;
            let theme = theme.clone();
            background_control = background_control.child(
                gpui::div()
                    .id(gpui::ElementId::named_usize(
                        "mermaid-viewer-bg",
                        mode as usize,
                    ))
                    .px(gpui::px(theme::layout::LENGTH_9))
                    .py(gpui::px(theme::layout::LENGTH_4))
                    .rounded(gpui::px(theme::layout::LENGTH_7))
                    .cursor_pointer()
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(if selected {
                        theme.text
                    } else {
                        theme.text_muted
                    })
                    .when(selected, |el| el.bg(theme.element_active))
                    .hover(|s| s.bg(theme.element_hover))
                    .child(mode.label())
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.mermaid_viewer_bg = mode;
                        this.persist_state(cx);
                        cx.notify();
                    })),
            );
        }

        let backdrop = gpui::div()
            .id("mermaid-viewer-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .p(gpui::px(theme::layout::LENGTH_24))
            .bg(theme.scrim())
            .occlude()
            .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_mermaid_viewer(cx)),
            );

        let pan = self.mermaid_viewer_pan;
        let dragging = self.mermaid_viewer_drag.is_some();
        let dark = background.is_dark(theme);
        let body_bg: AnyElement = match background {
            DiagramBackground::Transparent => {
                // Checkerboard, dark greys under a dark palette / light
                // greys under a light one, so labels stay readable.
                let (a, b) = if dark {
                    (
                        gpui::hsla(0.0, 0.0, 0.16, 1.0),
                        gpui::hsla(0.0, 0.0, 0.22, 1.0),
                    )
                } else {
                    (
                        gpui::hsla(0.0, 0.0, 0.92, 1.0),
                        gpui::hsla(0.0, 0.0, 0.80, 1.0),
                    )
                };
                gpui::canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let cell = 16.0;
                        let cols = (f32::from(bounds.size.width) / cell).ceil() as i32;
                        let rows = (f32::from(bounds.size.height) / cell).ceil() as i32;
                        for row in 0..rows {
                            for col in 0..cols {
                                window.paint_quad(gpui::quad(
                                    gpui::Bounds {
                                        origin: gpui::point(
                                            bounds.origin.x + gpui::px(col as f32 * cell),
                                            bounds.origin.y + gpui::px(row as f32 * cell),
                                        ),
                                        size: gpui::size(gpui::px(cell), gpui::px(cell)),
                                    },
                                    gpui::px(theme::layout::LENGTH_0),
                                    if (row + col) % 2 == 0 { a } else { b },
                                    gpui::px(theme::layout::LENGTH_0),
                                    gpui::transparent_black(),
                                    gpui::BorderStyle::default(),
                                ));
                            }
                        }
                    },
                )
                .absolute()
                .inset_0()
                .into_any_element()
            }
            DiagramBackground::White => gpui::div()
                .absolute()
                .inset_0()
                .bg(gpui::white())
                .into_any_element(),
            DiagramBackground::Dark => gpui::div()
                .absolute()
                .inset_0()
                .bg(gpui::hsla(0.0, 0.0, 30.0 / 255.0, 1.0))
                .into_any_element(),
            DiagramBackground::Theme => gpui::div().absolute().inset_0().into_any_element(),
        };

        let card = gpui::div()
            .id("mermaid-viewer-card")
            .max_w(gpui::px(theme::layout::LENGTH_1500))
            .max_h(gpui::px(theme::layout::LENGTH_940))
            .w_full()
            .h_full()
            .rounded(gpui::px(theme::corner::radius(14.0)))
            .border_1()
            .border_color(theme.border)
            .bg(theme.modal_bg())
            .shadow(theme::hig::Elevation::Dialog.shadows())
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
                            .px(gpui::px(theme::layout::LENGTH_16))
                            .py(gpui::px(theme::layout::LENGTH_10))
                            .border_b_1()
                            .border_color(theme.border)
                            .child(
                                gpui::div()
                                    .text_size(crate::ui_tokens::TEXT_BODY)
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme.text)
                                    .child("Mermaid diagram"),
                            )
                            .child(
                                stack::row()
                                    .items_center()
                                    .gap(gpui::px(theme::layout::LENGTH_4))
                                    .child(background_control)
                                    .child(
                                        button("mermaid-viewer-zoom-out", "−")
                                            .on_click(zoom_to(1.0 / 1.25, zoom)),
                                    )
                                    .child(
                                        gpui::div()
                                            .min_w(gpui::px(theme::layout::LENGTH_52))
                                            .text_center()
                                            .text_size(crate::ui_tokens::TEXT_SMALL)
                                            .text_color(theme.text_muted)
                                            .child(zoom_label),
                                    )
                                    .child(
                                        button("mermaid-viewer-zoom-in", "+")
                                            .on_click(zoom_to(1.25, zoom)),
                                    )
                                    .child(button("mermaid-viewer-zoom-reset", "Fit").on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.mermaid_viewer_fit = true;
                                            this.mermaid_viewer_pan = gpui::Point::default();
                                            cx.notify();
                                        }),
                                    ))
                                    .child(button("mermaid-viewer-copy-svg", "Copy SVG").on_click(
                                        cx.listener(|this, _, _, cx| {
                                            if let Some((_, prepared)) =
                                                &this.mermaid_viewer_prepared
                                            {
                                                cx.write_to_clipboard(
                                                    gpui::ClipboardItem::new_string(
                                                        prepared.svg_text(),
                                                    ),
                                                );
                                                this.set_status(
                                                    "Diagram SVG copied".to_string(),
                                                    false,
                                                );
                                            }
                                            cx.notify();
                                        }),
                                    ))
                                    .child(button("mermaid-viewer-save-png", "Save PNG").on_click(
                                        cx.listener(|this, _, window, cx| {
                                            let Some((_, prepared)) = &this.mermaid_viewer_prepared
                                            else {
                                                return;
                                            };
                                            let scale = markdown::fence::mermaid::raster_scale(
                                                if this.mermaid_viewer_fit {
                                                    2.0
                                                } else {
                                                    this.mermaid_viewer_zoom
                                                },
                                                window.scale_factor(),
                                                prepared.natural(),
                                            );
                                            let Some(bytes) = prepared.png(scale) else {
                                                return;
                                            };
                                            let dir = this
                                                .vault_path
                                                .clone()
                                                .or_else(crate::platform::home_dir)
                                                .unwrap_or_else(|| PathBuf::from("."));
                                            let receiver =
                                                cx.prompt_for_new_path(&dir, Some("diagram.png"));
                                            cx.spawn(async move |this, cx| {
                                                if let Ok(Ok(Some(path))) = receiver.await
                                                    && crate::save::atomic_write_bytes(
                                                        &path, &bytes,
                                                    )
                                                    .is_ok()
                                                {
                                                    let _ = this.update(cx, |this, cx| {
                                                        this.set_status(
                                                            "Diagram PNG saved".to_string(),
                                                            false,
                                                        );
                                                        cx.notify();
                                                    });
                                                }
                                            })
                                            .detach();
                                        }),
                                    ))
                                    .child(button("mermaid-viewer-edit", "Edit").on_click(
                                        cx.listener(|this, _, _, cx| this.edit_viewed_diagram(cx)),
                                    ))
                                    .child(button("mermaid-viewer-close", "✕").on_click(
                                        cx.listener(|this, _, _, cx| this.close_mermaid_viewer(cx)),
                                    )),
                            ),
                    )
                    .child(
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
                            .on_scroll(cx.listener(
                                move |this, event: &gpui::ScrollEvent, _, cx| {
                                    cx.stop_propagation();
                                    let delta =
                                        event.delta.pixel_delta(gpui::px(theme::layout::LENGTH_16));
                                    let y: f32 = delta.y.into();
                                    if y.abs() > 0.0 {
                                        let factor = if y > 0.0 { 1.08 } else { 1.0 / 1.08 };
                                        this.mermaid_viewer_fit = false;
                                        this.mermaid_viewer_zoom = (zoom * factor).clamp(0.1, 8.0);
                                        cx.notify();
                                    }
                                },
                            ))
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
                            .child(body_bg)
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
                            ),
                    ),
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
        if self.vault_switcher_open {
            self.close_vault_switcher(cx);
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
        if self.mcp_log.is_some() {
            self.close_mcp_log(cx);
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
        if self.updater.pill_open {
            self.updater.pill_open = false;
            self.updater.show_notes = false;
            cx.notify();
            return;
        }
        self.close_settings(cx);
    }
}
