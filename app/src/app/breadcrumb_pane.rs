//! Obsidian-style pane header: compact back/forward arrows paired
//! with the breadcrumb path (MD 2026-12-23 — the lone 32px arrow
//! boxes were useless alone; Obsidian shows
//! `← → Academic / 7th semister / … / available codes`).
//!
//! Pure segment/history logic lives in `crate::breadcrumb`; this
//! module paints it and wires the menus.

use super::*;
use crate::app::vault_changes::{copy_path_kind, copy_path_submenu};

/// What a breadcrumb menu row does, captured by value at open.
#[derive(Clone)]
enum BreadcrumbAction {
    RevealFolder(PathBuf),
    OpenNote(usize),
    HistoryJump(usize),
    Rename(usize),
    RevealNote(usize),
    CopyPath(PathBuf),
}

impl NotesApp {
    /// Vault-relative path for breadcrumbs, if `path` is in the vault.
    pub(super) fn breadcrumb_rel(&self, path: &Path) -> Option<PathBuf> {
        self.vault_path
            .as_deref()
            .and_then(|vault| path.strip_prefix(vault).ok())
            .map(|rel| rel.to_path_buf())
    }

    /// What the breadcrumb names: the focused surface when one is
    /// up (graph/canvas/base/…), else the pane's active note, else
    /// a clean empty-tab label. Returns segments + the note they
    /// belong to (for rename/copy menus), if any.
    pub(super) fn breadcrumb_segments(
        &self,
        note: Option<usize>,
        focused: bool,
        stats: bool,
    ) -> (Vec<crate::breadcrumb::Segment>, Option<usize>) {
        use crate::breadcrumb::segments;
        if focused {
            if self.web_pane.is_some() {
                return (segments(None, "Web viewer"), None);
            }
            if let Some(pane) = &self.canvas_pane {
                return (
                    segments(self.breadcrumb_rel(&pane.path).as_deref(), &pane.name),
                    None,
                );
            }
            if let Some(pane) = &self.drawing_pane {
                return (
                    segments(self.breadcrumb_rel(&pane.path).as_deref(), &pane.name),
                    None,
                );
            }
            if let Some(pane) = &self.base_pane {
                return (
                    segments(self.breadcrumb_rel(&pane.path).as_deref(), &pane.name),
                    None,
                );
            }
            if let Some(graph) = &self.graph {
                let title = match graph.mode {
                    crate::graph_view::GraphMode::Global => "Graph view",
                    crate::graph_view::GraphMode::Local => "Local graph",
                };
                return (segments(None, title), None);
            }
            if self.mindmap.is_some() {
                return (segments(None, "Mind map"), note);
            }
            if self.history_tab_active && self.version_history.is_some() {
                return (segments(None, "Version history"), note);
            }
            if let Some(path) = &self.attachment_preview {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "Attachment".into());
                return (segments(self.breadcrumb_rel(path).as_deref(), &name), None);
            }
        }
        if stats {
            return (segments(None, "Vault statistics"), None);
        }
        if let Some(kind) = self.active_note_id().and_then(|id| self.feat_tab_kind(id)) {
            return (segments(None, kind.title()), None);
        }
        match note.and_then(|n| self.notes.get(n).map(|entry| (n, entry))) {
            Some((n, entry)) => {
                let rel = entry
                    .path
                    .as_deref()
                    .and_then(|path| self.breadcrumb_rel(path));
                (segments(rel.as_deref(), &entry.title), Some(n))
            }
            None => (segments(None, "New tab"), None),
        }
    }

    /// Open a breadcrumb menu: rows + what each row does.
    fn open_breadcrumb_menu(
        &mut self,
        key: String,
        items: Vec<menu::Item>,
        actions: Vec<BreadcrumbAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.breadcrumb_menu.open(
            key,
            Place::Below,
            items,
            move |this, path, _window, cx| {
                let Some(action) = actions.get(path[0]).cloned() else {
                    return;
                };
                match action {
                    BreadcrumbAction::RevealFolder(rel) => this.reveal_folder_in_tree(&rel, cx),
                    BreadcrumbAction::OpenNote(note) => this.show(note, cx),
                    BreadcrumbAction::HistoryJump(at) => this.history_jump(at, cx),
                    BreadcrumbAction::Rename(note) => this.start_rename_note(note, cx),
                    BreadcrumbAction::RevealNote(note) => {
                        this.left_open = true;
                        this.left_view = LeftView::Files;
                        this.reveal_note_in_tree(note);
                        cx.notify();
                    }
                    BreadcrumbAction::CopyPath(abs) => {
                        let kind = copy_path_kind(path.get(1).copied().unwrap_or(1))
                            .unwrap_or(crate::commands::CopyPath::Vault);
                        this.copy_path_text(kind, &abs, cx);
                    }
                }
            },
            window,
            cx,
        );
    }

    /// Folder segment menu: contents to jump to, reveal, copy path.
    fn breadcrumb_folder_menu(
        &mut self,
        rel: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut items = Vec::new();
        let mut actions = Vec::new();
        for (label, note, child_rel) in self.folder_children(&rel) {
            items.push(menu::Item::action(label).with_icon(if note.is_none() {
                glyph::Folder
            } else {
                glyph::FileText
            }));
            actions.push(match note {
                Some(note) => BreadcrumbAction::OpenNote(note),
                None => BreadcrumbAction::RevealFolder(child_rel),
            });
        }
        if items.is_empty() {
            items.push(menu::Item::action("Empty folder").disabled(true));
            actions.push(BreadcrumbAction::RevealFolder(rel.clone()));
        }
        items.push(menu::Item::Separator);
        actions.push(BreadcrumbAction::RevealFolder(rel.clone()));
        items.push(menu::Item::action("Reveal in file explorer").with_icon(glyph::FolderOpen));
        actions.push(BreadcrumbAction::RevealFolder(rel.clone()));
        let abs = match &self.vault_path {
            Some(vault) => vault.join(&rel),
            None => rel.clone(),
        };
        items.push(copy_path_submenu(true));
        actions.push(BreadcrumbAction::CopyPath(abs));
        let key = format!("folder:{}", rel.display());
        self.open_breadcrumb_menu(key, items, actions, window, cx);
    }

    pub(super) fn editor_nav(
        &self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let visual_second = self
            .split
            .as_ref()
            .map(|split| split.focused_second)
            .unwrap_or(false);
        self.editor_nav_pane(
            theme,
            window,
            cx,
            self.active_note(),
            visual_second,
            true,
            self.stats_tab_active(),
        )
    }
}

impl NotesApp {
    /// One compact back/forward arrow for a pane.
    #[allow(clippy::too_many_arguments)]
    fn breadcrumb_arrow(
        &self,
        theme: &Theme,
        back: bool,
        visual_second: bool,
        focused: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let painter = self.painter;
        let (trail, trail_at): (&[NoteId], usize) = if focused {
            (&self.history, self.history_at)
        } else {
            match &self.split {
                Some(split) => (&split.other_history, split.other_history_at),
                None => (&self.history, self.history_at),
            }
        };
        let destination = crate::breadcrumb::history_target(trail, trail_at, back, |id| {
            self.note_index(*id).is_some()
        })
        .and_then(|at| self.note_index(trail[at]))
        .map(|note| self.notes[note].title.clone());
        let chord = crate::commands::command(if back { "go-back" } else { "go-forward" })
            .and_then(|c| crate::commands::effective_chord(c, &self.hotkey_overrides))
            .map(|c| c.display())
            .unwrap_or_default();
        let enabled = destination.is_some();
        let label = match (&destination, back) {
            (Some(title), true) => format!("Back to {title}"),
            (Some(title), false) => format!("Forward to {title}"),
            (None, true) => "Back".to_string(),
            (None, false) => "Forward".to_string(),
        };
        let tip = format!("{label} ({chord}) — right-click for history");
        let key = format!(
            "history-{}-{}",
            if back { "back" } else { "forward" },
            usize::from(visual_second)
        );
        let menu_key = format!("history:{}", if back { "back" } else { "forward" });
        let mut button = shell::icon(
            theme,
            painter,
            key.clone(),
            if back {
                glyph::ArrowLeft
            } else {
                glyph::ArrowRight
            },
            false,
        )
        .w(px(theme::layout::WIDTH_24))
        .h(px(theme::layout::HEIGHT_24))
        .flex_none()
        .opacity(if enabled { 1.0 } else { 0.35 })
        .tooltip(move |window, cx| Tooltip::text(tip.clone(), window, cx))
        .on_secondary_press(cx.listener(
            move |this, _: &Point<gpui::Pixels>, window, cx| {
                this.focus_pane(visual_second, cx);
                let indices =
                    crate::breadcrumb::history_menu(&this.history, this.history_at, back, |id| {
                        this.note_index(*id).is_some()
                    });
                let mut items = Vec::new();
                let mut actions = Vec::new();
                for at in indices {
                    if let Some(note) = this.note_index(this.history[at]) {
                        items.push(
                            menu::Item::action(this.notes[note].title.clone())
                                .with_icon(glyph::FileText),
                        );
                        actions.push(BreadcrumbAction::HistoryJump(at));
                    }
                }
                if items.is_empty() {
                    items.push(
                        menu::Item::action(if back {
                            "No earlier notes"
                        } else {
                            "No later notes"
                        })
                        .disabled(true),
                    );
                    actions.push(BreadcrumbAction::HistoryJump(this.history_at));
                }
                this.open_breadcrumb_menu(
                    format!("history:{}", if back { "back" } else { "forward" }),
                    items,
                    actions,
                    window,
                    cx,
                );
            },
        ));
        if enabled {
            button = button.on_click(cx.listener(move |this, _, _, cx| {
                this.focus_pane(visual_second, cx);
                if back {
                    this.back(cx);
                } else {
                    this.forward(cx);
                }
            }));
        }
        gpui::div()
            .relative()
            .flex_none()
            .child(button)
            .children(self.breadcrumb_menu.render_for(
                &menu_key,
                SharedString::from(format!("{key}-menu")),
                |this: &mut NotesApp| &mut this.breadcrumb_menu,
                window,
                cx,
            ))
            .into_any_element()
    }

    /// One pane's header row, Obsidian-style: compact back/forward
    /// arrows (destination in the tooltip, history list on
    /// right-click) + the breadcrumb path, then the focused
    /// pane's view controls. The unfocused pane gets its own
    /// breadcrumb and arrows; clicking them focuses it first.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn editor_nav_pane(
        &self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
        note: Option<usize>,
        visual_second: bool,
        focused: bool,
        stats: bool,
    ) -> AnyElement {
        let (effective_left, effective_right) = self.effective_sidebars(window);
        let editor_width = f32::from(window.bounds().size.width)
            - RIBBON_WIDTH
            - effective_left.unwrap_or(0.0)
            - effective_right.unwrap_or(0.0);
        let pane_width = match &self.split {
            Some(split) if split.axis == crate::layout::SplitAxis::Right => {
                let focused_share = if split.focused_second {
                    1.0 - split.ratio
                } else {
                    split.ratio
                };
                let share = if focused {
                    focused_share
                } else {
                    1.0 - focused_share
                };
                editor_width * share
            }
            _ => editor_width,
        };
        // View controls step aside before the breadcrumb starves.
        let roomy = focused && pane_width >= 680.0;
        let painter = self.painter;
        let view_mode = self.active_view_mode();

        // ---- breadcrumb segments ------------------------------------
        let (segments, seg_note) = self.breadcrumb_segments(note, focused, stats);
        let right_controls = if !focused {
            0.0
        } else if roomy {
            6.0 * 32.0
        } else {
            3.0 * 32.0
        };
        let budget = (pane_width - 64.0 - right_controls - 24.0).max(110.0);
        let crumbs = crate::breadcrumb::collapse(&segments, budget);
        let mut crumb_row = stack::row()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .gap(px(theme::layout::space_0()));
        for (position, crumb) in crumbs.iter().enumerate() {
            if position > 0 {
                crumb_row = crumb_row.child(
                    gpui::div()
                        .flex_none()
                        .px(px(theme::layout::space_1()))
                        .text_color(theme.text_muted.opacity(0.6))
                        .text_size(crate::ui_tokens::TEXT_SMALL_PLUS)
                        .child("/"),
                );
            }
            match crumb {
                crate::breadcrumb::Crumb::Ellipsis(hidden) => {
                    let hidden: Vec<crate::breadcrumb::Segment> =
                        hidden.iter().map(|&i| segments[i].clone()).collect();
                    let tip = hidden
                        .iter()
                        .map(|s| s.label.as_str())
                        .collect::<Vec<_>>()
                        .join(" / ");
                    let seg = gpui::div()
                        .id(SharedString::from(format!(
                            "crumb-ellipsis-{}",
                            usize::from(visual_second)
                        )))
                        .relative()
                        .flex_none()
                        .px(px(theme::layout::space_5()))
                        .py(px(theme::layout::space_2()))
                        .rounded(px(Theme::control_radius()))
                        .text_color(theme.text_muted)
                        .text_size(crate::ui_tokens::TEXT_SMALL_PLUS)
                        .cursor_pointer()
                        .hover(|el| el.bg(theme.element_hover).text_color(theme.text))
                        .tooltip(move |window, cx| Tooltip::text(tip.clone(), window, cx))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.focus_pane(visual_second, cx);
                            let mut items = Vec::new();
                            let mut actions = Vec::new();
                            for seg in &hidden {
                                items.push(
                                    menu::Item::action(seg.label.clone()).with_icon(glyph::Folder),
                                );
                                actions.push(BreadcrumbAction::RevealFolder(seg.rel.clone()));
                            }
                            this.open_breadcrumb_menu(
                                "ellipsis".to_string(),
                                items,
                                actions,
                                window,
                                cx,
                            );
                        }))
                        .child("…")
                        .children(self.breadcrumb_menu.render_for(
                            &"ellipsis".to_string(),
                            "crumb-ellipsis-menu",
                            |this: &mut NotesApp| &mut this.breadcrumb_menu,
                            window,
                            cx,
                        ));
                    crumb_row = crumb_row.child(seg);
                }
                crate::breadcrumb::Crumb::Segment(index) => {
                    let segment = &segments[*index];
                    let rel = segment.rel.clone();
                    let label = segment.label.clone();
                    let current = segment.current;
                    let menu_key = if current {
                        format!("note:{}", rel.display())
                    } else {
                        format!("folder:{}", rel.display())
                    };
                    let tip = if rel.as_os_str().is_empty() {
                        label.clone()
                    } else {
                        rel.display().to_string()
                    };
                    let mut seg = gpui::div()
                        .id(SharedString::from(format!(
                            "crumb-{}-{index}",
                            usize::from(visual_second)
                        )))
                        .relative()
                        .flex_none()
                        .max_w(px(theme::layout::WIDTH_190))
                        .px(px(theme::layout::space_5()))
                        .py(px(theme::layout::space_2()))
                        .rounded(px(Theme::control_radius()))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(crate::ui_tokens::TEXT_SMALL_PLUS)
                        .text_color(if current {
                            theme.text
                        } else {
                            theme.text_muted
                        })
                        .when(current, |el| el.font_weight(gpui::FontWeight::SEMIBOLD))
                        .cursor_pointer()
                        .hover(|el| el.bg(theme.element_hover).text_color(theme.text))
                        .tooltip(move |window, cx| Tooltip::text(tip.clone(), window, cx));
                    if current {
                        if let Some(note) = seg_note {
                            let rel_menu = rel;
                            let open_menu = std::rc::Rc::new(
                                move |this: &mut NotesApp,
                                      window: &mut Window,
                                      cx: &mut Context<NotesApp>| {
                                    this.focus_pane(visual_second, cx);
                                    let abs = match &this.vault_path {
                                        Some(vault) => vault.join(&rel_menu),
                                        None => rel_menu.clone(),
                                    };
                                    let items = vec![
                                        menu::Item::action("Rename...").with_icon(glyph::Pencil),
                                        menu::Item::action("Reveal in file explorer")
                                            .with_icon(glyph::FolderOpen),
                                        menu::Item::Separator,
                                        copy_path_submenu(!rel_menu.as_os_str().is_empty()),
                                    ];
                                    let actions = vec![
                                        BreadcrumbAction::Rename(note),
                                        BreadcrumbAction::RevealNote(note),
                                        BreadcrumbAction::RevealNote(note),
                                        BreadcrumbAction::CopyPath(abs),
                                    ];
                                    this.open_breadcrumb_menu(
                                        format!("note:{}", rel_menu.display()),
                                        items,
                                        actions,
                                        window,
                                        cx,
                                    );
                                },
                            );
                            let open_click = open_menu.clone();
                            seg = seg
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    open_click(this, window, cx)
                                }))
                                .on_secondary_press(cx.listener(
                                    move |this, _: &Point<gpui::Pixels>, window, cx| {
                                        open_menu(this, window, cx)
                                    },
                                ));
                        }
                    } else {
                        let rel_click = rel.clone();
                        let rel_menu = rel;
                        seg = seg
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.focus_pane(visual_second, cx);
                                this.reveal_folder_in_tree(&rel_click, cx);
                            }))
                            .on_secondary_press(cx.listener(
                                move |this, _: &Point<gpui::Pixels>, window, cx| {
                                    this.focus_pane(visual_second, cx);
                                    this.breadcrumb_folder_menu(rel_menu.clone(), window, cx);
                                },
                            ));
                    }
                    let seg = seg.child(label).children(self.breadcrumb_menu.render_for(
                        &menu_key,
                        SharedString::from(format!(
                            "crumb-menu-{}-{index}",
                            usize::from(visual_second)
                        )),
                        |this: &mut NotesApp| &mut this.breadcrumb_menu,
                        window,
                        cx,
                    ));
                    crumb_row = crumb_row.child(seg);
                }
            }
        }

        let mut bar = shell::bar()
            .overflow_hidden()
            .h(px(theme::layout::HEIGHT_34))
            .gap(px(theme::layout::space_1()))
            .px(px(theme::layout::space_6()))
            .child(self.breadcrumb_arrow(theme, true, visual_second, focused, window, cx))
            .child(self.breadcrumb_arrow(theme, false, visual_second, focused, window, cx))
            .child(crumb_row);
        if !focused {
            return bar.into_any_element();
        }

        let more_button = ContextMenu::trigger(
            shell::icon(
                theme,
                painter,
                "editor-more",
                glyph::EllipsisVertical,
                false,
            )
            .id("editor-more")
            .tooltip(|window, cx| Tooltip::text("More options", window, cx))
            .on_click(cx.listener(|this, _, window, cx| {
                ContextMenu::toggle(
                    this,
                    |this: &mut NotesApp| &mut this.editor_menu,
                    (),
                    Place::BelowEnd,
                    |this, _, cx| {
                        (
                            this.editor_menu_items(cx),
                            move |this: &mut NotesApp, path: &[usize], window, cx| {
                                this.handle_editor_menu(path, window, cx);
                            },
                        )
                    },
                    window,
                    cx,
                );
            })),
            |this: &mut NotesApp| &mut this.editor_menu,
            (),
            cx,
        );
        let kanban_toggle = self
            .kanban_active()
            .then(|| crate::kanban::nav_toggle(self, theme, cx));
        let more = gpui::div()
            .relative()
            .child(more_button)
            .children(self.editor_menu.render_for(
                &(),
                "editor-more-menu",
                |this: &mut NotesApp| &mut this.editor_menu,
                window,
                cx,
            ));

        if roomy {
            bar = bar.child(
                shell::icon(
                    theme,
                    painter,
                    "tab-local-graph",
                    glyph::GitGraph,
                    matches!(
                        self.graph.as_ref().map(|state| state.mode),
                        Some(crate::graph_view::GraphMode::Local)
                    ),
                )
                .id("tab-local-graph")
                .tooltip(shell::command_tip(
                    "Local graph",
                    "graph-local",
                    &self.hotkey_overrides,
                ))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.open_graph(crate::graph_view::GraphMode::Local, cx)
                })),
            );
        }
        bar = bar
            .child(
                shell::icon(
                    theme,
                    painter,
                    "tab-reading",
                    glyph::BookOpen,
                    view_mode.is_reading(),
                )
                .id("tab-reading")
                .tooltip(shell::command_tip(
                    if view_mode.is_reading() {
                        "Reading view — click to edit"
                    } else {
                        "Reading view"
                    },
                    "toggle-reading-view",
                    &self.hotkey_overrides,
                ))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_reading(cx))),
            )
            .child(
                shell::icon(
                    theme,
                    painter,
                    "tab-source",
                    glyph::Code,
                    view_mode == crate::reading::ViewMode::Source,
                )
                .id("tab-source")
                .tooltip(shell::command_tip(
                    "Toggle source mode",
                    "toggle-source-mode",
                    &self.hotkey_overrides,
                ))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_source(cx))),
            );
        if roomy {
            bar = bar
                .child(
                    shell::icon(
                        theme,
                        painter,
                        "tab-mindmap",
                        glyph::Network,
                        self.mindmap.is_some(),
                    )
                    .id("tab-mindmap")
                    .tooltip(shell::command_tip(
                        "Mind map",
                        "open-mind-map",
                        &self.hotkey_overrides,
                    ))
                    .on_click(cx.listener(|this, _, _, cx| this.mindmap_toggle(cx))),
                )
                .child(
                    shell::icon(theme, painter, "tab-slides", glyph::Presentation, false)
                        .id("tab-slides")
                        .tooltip(shell::command_tip(
                            "Start presentation",
                            "start-presentation",
                            &self.hotkey_overrides,
                        ))
                        .on_click(cx.listener(|this, _, _, cx| this.slides_start(cx))),
                );
        }
        bar.children(kanban_toggle).child(more).into_any_element()
    }
}
