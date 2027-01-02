//! `NotesApp` methods: import wizard + Mermaid diagram editor
//! (Wave 10). The conversion logic lives in `crate::importer` and
//! `crate::mermaid_editor` (pure, fixture-tested); this module is
//! the overlay UI: pick a source, dry-run preview under a conflict
//! policy, confirm, watch progress, read the report — and for
//! diagrams, source beside a live bezel-mermaid preview with the
//! error line washed, SVG/PNG export and the template gallery.

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::importer::{ConflictPolicy, ImportPlan, ImportReport, PreviewEntry, SourceKind};

/// Import wizard state, present while the overlay is open (and kept
/// while an import runs in the background, so progress/report have
/// somewhere to land even if the user closes and reopens it).
pub(super) struct ImportWizard {
    /// Explicit source kind; `None` = auto-detect from the path.
    kind: Option<SourceKind>,
    source_field: Entity<TextField>,
    dest_field: Entity<TextField>,
    policy: ConflictPolicy,
    plan: Option<ImportPlan>,
    preview: Vec<PreviewEntry>,
    error: Option<String>,
    report: Option<ImportReport>,
    /// `(done, total)` while applying, shared with the worker.
    progress: Option<std::sync::Arc<(AtomicUsize, AtomicUsize)>>,
    focus_next: bool,
}

/// Mermaid diagram editor state.
pub(super) struct DiagramEditor {
    source_field: Entity<TextField>,
    gallery_open: bool,
    message: Option<String>,
    /// Preview cache: `(source, theme name, raster, natural size)`.
    /// Same fence renderer as inline/expanded — no white-flattened PNG.
    cached_png: Option<(
        String,
        String,
        Option<std::sync::Arc<gpui::RenderImage>>,
        (f32, f32),
    )>,
    focus_next: bool,
}

impl NotesApp {
    // ---- import wizard ---------------------------------------------------

    pub(super) fn open_import_wizard(&mut self, cx: &mut Context<Self>) {
        if self.vault_path.is_none() {
            self.show_notice("Open a vault before importing", cx);
            return;
        }
        if self.import_wizard.is_none() {
            let source_field = cx.new(|cx| {
                TextField::new(cx)
                    .with_placeholder("Path to the export (folder, .zip, .enex, .json, .bib…)")
            });
            let dest_field = cx.new(|cx| {
                let mut field =
                    TextField::new(cx).with_placeholder("Destination folder in the vault");
                field.set_content("Imported", cx);
                field
            });
            self.import_wizard = Some(ImportWizard {
                kind: None,
                source_field,
                dest_field,
                policy: ConflictPolicy::default(),
                plan: None,
                preview: Vec::new(),
                error: None,
                report: None,
                progress: None,
                focus_next: true,
            });
        }
        cx.notify();
    }

    pub(super) fn close_import_wizard(&mut self, cx: &mut Context<Self>) {
        // An import already running keeps going in the background;
        // its report lands in the notice + a reopened wizard.
        self.import_wizard = None;
        cx.notify();
    }

    fn import_pick_source(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            multiple: false,
            prompt: Some("Choose the export to import".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            this.update(cx, |this, cx| {
                if let Some(wizard) = &this.import_wizard {
                    let field = wizard.source_field.clone();
                    field.update(cx, |field, cx| {
                        field.set_content(path.to_string_lossy().into_owned(), cx)
                    });
                }
                this.import_refresh_plan(cx);
            })
            .ok();
        })
        .detach();
    }

    /// (Re)plan from the wizard's current fields: the dry-run.
    /// Reads the source, writes nothing.
    pub(super) fn import_refresh_plan(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        let Some(wizard) = &mut self.import_wizard else {
            return;
        };
        let source = wizard.source_field.read(cx).content().trim().to_string();
        let dest = wizard.dest_field.read(cx).content().trim().to_string();
        wizard.report = None;
        if source.is_empty() {
            wizard.plan = None;
            wizard.preview = Vec::new();
            wizard.error = None;
            cx.notify();
            return;
        }
        let dest_folder = PathBuf::from(if dest.is_empty() { "Imported" } else { &dest });
        match crate::importer::plan_from_path(Path::new(&source), wizard.kind, &dest_folder) {
            Ok(plan) => {
                wizard.preview = crate::importer::preview(&plan, &vault, wizard.policy);
                wizard.plan = Some(plan);
                wizard.error = None;
            }
            Err(error) => {
                wizard.plan = None;
                wizard.preview = Vec::new();
                wizard.error = Some(error);
            }
        }
        cx.notify();
    }

    fn import_set_policy(&mut self, policy: ConflictPolicy, cx: &mut Context<Self>) {
        if let Some(wizard) = &mut self.import_wizard {
            wizard.policy = policy;
        }
        // Preview depends on policy; replan against the same source.
        self.import_refresh_plan(cx);
    }

    fn import_set_kind(&mut self, kind: Option<SourceKind>, cx: &mut Context<Self>) {
        if let Some(wizard) = &mut self.import_wizard {
            wizard.kind = kind;
        }
        self.import_refresh_plan(cx);
    }

    /// Confirm: apply the previewed plan on the background executor,
    /// progress shared back to the wizard, report on completion.
    /// Never overwrites — `importer::apply` creates with
    /// `create_new` under the chosen conflict policy.
    fn import_confirm(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        let Some(wizard) = &mut self.import_wizard else {
            return;
        };
        if wizard.progress.is_some() {
            return;
        }
        let Some(plan) = wizard.plan.take() else {
            return;
        };
        let policy = wizard.policy;
        let progress =
            std::sync::Arc::new((AtomicUsize::new(0), AtomicUsize::new(plan.items.len())));
        wizard.progress = Some(progress.clone());
        wizard.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let worker_progress = progress.clone();
            let vault_for_work = vault.clone();
            let report = cx
                .background_executor()
                .spawn(async move {
                    crate::importer::apply(&plan, &vault_for_work, policy, &mut |done, total, _| {
                        worker_progress.0.store(done, Ordering::Relaxed);
                        worker_progress.1.store(total, Ordering::Relaxed);
                    })
                })
                .await;
            this.update(cx, |this, cx| {
                let summary = report.summary();
                if let Some(wizard) = &mut this.import_wizard {
                    wizard.progress = None;
                    wizard.report = Some(report);
                    wizard.preview = Vec::new();
                }
                // New notes/folders appear without renumbering tabs;
                // the watcher + index pick the files up from disk.
                if this.vault_path.as_deref() == Some(vault.as_path()) {
                    this.rescan_missing_entries(&vault);
                }
                this.show_notice(format!("Import finished: {summary}"), cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        // Progress poller: repaint while the worker runs.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                let running = this
                    .update(cx, |this, cx| {
                        let running = this
                            .import_wizard
                            .as_ref()
                            .is_some_and(|w| w.progress.is_some());
                        if running {
                            cx.notify();
                        }
                        running
                    })
                    .unwrap_or(false);
                if !running {
                    break;
                }
            }
        })
        .detach();
    }

    // ---- Mermaid diagram editor -------------------------------------------

    /// Open the diagram editor, seeded with `source` (a fence's code,
    /// a gallery template, or the flowchart starter).
    pub(super) fn open_diagram_editor(&mut self, source: &str, cx: &mut Context<Self>) {
        let source = source.to_string();
        match &self.diagram_editor {
            Some(editor) => {
                let field = editor.source_field.clone();
                field.update(cx, |field, cx| field.set_content(source, cx));
            }
            None => {
                let field = cx.new(|cx| {
                    let mut field = TextField::new(cx)
                        .with_placeholder("flowchart TD\n    A --> B")
                        .with_shape(ui::input::Shape::Fill);
                    field.set_content(source, cx);
                    field
                });
                // Live preview + error-line wash on every edit.
                cx.subscribe(&field, |this, field, event, cx| {
                    if let FieldEvent::Changed(_) = event {
                        let text = field.read(cx).content().to_string();
                        if let Err(error) = crate::mermaid_editor::validate(&text)
                            && error.line > 0
                        {
                            if let Some(range) = line_range(&text, error.line) {
                                field.update(cx, |field, cx| field.set_matches(vec![range], cx));
                            }
                        } else {
                            field.update(cx, |field, cx| field.set_matches(Vec::new(), cx));
                        }
                        if let Some(editor) = &mut this.diagram_editor {
                            editor.cached_png = None;
                            editor.message = None;
                        }
                        cx.notify();
                    }
                })
                .detach();
                self.diagram_editor = Some(DiagramEditor {
                    source_field: field,
                    gallery_open: false,
                    message: None,
                    cached_png: None,
                    focus_next: true,
                });
            }
        }
        cx.notify();
    }

    pub(super) fn close_diagram_editor(&mut self, cx: &mut Context<Self>) {
        self.diagram_editor = None;
        cx.notify();
    }

    fn diagram_source(&self, cx: &App) -> String {
        self.diagram_editor
            .as_ref()
            .map(|editor| editor.source_field.read(cx).content().to_string())
            .unwrap_or_default()
    }

    /// Insert the current diagram as a ```mermaid fence at the caret.
    fn diagram_insert(&mut self, cx: &mut Context<Self>) {
        let source = self.diagram_source(cx);
        if let Err(error) = crate::mermaid_editor::validate(&source) {
            if let Some(editor) = &mut self.diagram_editor {
                editor.message = Some(format!("Fix the diagram first: {}", error.summary()));
            }
            cx.notify();
            return;
        }
        let fenced = crate::mermaid_editor::fenced(&source);
        let len = fenced.len();
        self.close_diagram_editor(cx);
        self.insert_text_at_caret(&fenced, len..len, cx);
    }

    /// Export the current diagram as SVG or PNG via a save prompt.
    /// Rendered by bezel-mermaid through the fence renderer, so the
    /// export matches the preview pixel-for-pixel (PNG) / node-for-
    /// node (SVG).
    fn diagram_export(&mut self, png: bool, cx: &mut Context<Self>) {
        let source = self.diagram_source(cx);
        if let Err(error) = crate::mermaid_editor::validate(&source) {
            if let Some(editor) = &mut self.diagram_editor {
                editor.message = Some(format!("Fix the diagram first: {}", error.summary()));
            }
            cx.notify();
            return;
        }
        let theme = Theme::of(cx).clone();
        let background = self.mermaid_viewer_bg;
        let prepared = markdown::fence::mermaid::prepare(&source, 14.0, &theme, background);
        let bytes: Option<Vec<u8>> = match (png, prepared) {
            (true, Some(prepared)) => prepared.png(2.5),
            (false, Some(prepared)) => Some(prepared.svg_text().into_bytes()),
            _ => None,
        };
        let Some(bytes) = bytes else {
            if let Some(editor) = &mut self.diagram_editor {
                editor.message = Some("Could not render the diagram for export.".to_string());
            }
            cx.notify();
            return;
        };
        let dir = self
            .vault_path
            .clone()
            .or_else(crate::platform::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        let suggested = if png { "diagram.png" } else { "diagram.svg" };
        self.open_save_prompt(
            "Export diagram",
            dir,
            suggested.to_string(),
            if png { "png" } else { "svg" },
            super::file_ops::SaveAction::Bytes { contents: bytes },
            cx,
        );
    }

    fn diagram_load_template(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(template) = crate::mermaid_editor::TEMPLATES.get(index) else {
            return;
        };
        if let Some(editor) = &self.diagram_editor {
            let field = editor.source_field.clone();
            let source = template.source.to_string();
            field.update(cx, |field, cx| field.set_content(source, cx));
        }
        if let Some(editor) = &mut self.diagram_editor {
            editor.cached_png = None;
            editor.message = Some(format!(
                "{} template loaded — edit, then Insert.",
                template.title
            ));
        }
        cx.notify();
    }
}

/// Byte range of 1-based `line` in `text`, for the error wash.
fn line_range(text: &str, line: usize) -> Option<std::ops::Range<usize>> {
    let mut start = 0;
    for (ix, part) in text.split_inclusive('\n').enumerate() {
        if ix + 1 == line {
            return Some(start..start + part.trim_end_matches('\n').len());
        }
        start += part.len();
    }
    None
}

// ---- rendering --------------------------------------------------------------

fn pane_button(
    theme: &Theme,
    id: String,
    label: String,
    primary: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let style = if primary {
        ButtonStyle::Prominent
    } else {
        ButtonStyle::Secondary
    };
    theme
        .button(label, style, None)
        .id(SharedString::from(id))
        .on_click(on_click)
        .into_any_element()
}

fn chip(
    theme: &Theme,
    id: String,
    label: String,
    active: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let hover = theme.element_hover;
    gpui::div()
        .id(SharedString::from(id))
        .px(px(theme::layout::space_10()))
        .py(px(theme::layout::space_5()))
        .rounded(px(theme::corner::radius(999.0)))
        .border_1()
        .border_color(if active { theme.accent } else { theme.border })
        .bg(if active {
            theme.element_hover
        } else {
            theme.surface_overlay
        })
        .hover(move |style| style.bg(hover))
        .cursor_pointer()
        .text_size(crate::ui_tokens::TEXT_SMALL)
        .text_color(if active { theme.text } else { theme.text_muted })
        .child(label)
        .on_click(on_click)
        .into_any_element()
}

fn overlay_card(
    theme: &Theme,
    id: &'static str,
    width: f32,
    height: f32,
) -> gpui::Stateful<gpui::Div> {
    gpui::div()
        .id(id)
        .w(px(width))
        .h(px(height))
        .max_w(px(theme::layout::WIDTH_1500))
        .rounded(px(theme::corner::radius(14.0)))
        .border_1()
        .border_color(theme.border_strong)
        .bg(theme.modal_bg())
        .shadow(theme::hig::Elevation::Dialog.shadows())
        .overflow_hidden()
        .flex()
        .flex_col()
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

fn overlay_backdrop(
    theme: &Theme,
    id: &'static str,
    card: gpui::Stateful<gpui::Div>,
    on_close: impl Fn(&mut NotesApp, &mut Context<NotesApp>) + 'static,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    gpui::div()
        .id(id)
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .p(px(theme::layout::space_24()))
        .bg(theme.scrim())
        .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(move |this, _, _, cx| on_close(this, cx)),
        )
        .child(card)
        .into_any_element()
}

fn header_row(
    theme: &Theme,
    title: &str,
    subtitle: String,
    close_id: &'static str,
    on_close: impl Fn(&mut NotesApp, &mut Context<NotesApp>) + 'static,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let hover = theme.element_hover;
    stack::row()
        .items_start()
        .gap(px(theme::layout::space_8()))
        .px(px(theme::layout::space_16()))
        .py(px(theme::layout::space_12()))
        .border_b_1()
        .border_color(theme.border)
        .child(
            stack::column()
                .flex_1()
                .min_w_0()
                .gap(px(theme::layout::space_1()))
                .child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_HEADLINE)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(title.to_string()),
                )
                .child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .text_color(theme.text_muted)
                        .child(subtitle),
                ),
        )
        .child(
            gpui::div()
                .id(close_id)
                .px(px(theme::layout::space_6()))
                .py(px(theme::layout::space_4()))
                .rounded(px(theme::corner::radius(6.0)))
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .on_click(cx.listener(move |this, _, _, cx| on_close(this, cx)))
                .child(
                    ui::icons::icon(glyph::X)
                        .size(crate::ui_tokens::icon_14())
                        .text_color(theme.text_muted),
                ),
        )
        .into_any_element()
}

impl NotesApp {
    pub(super) fn render_import_wizard(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(wizard) = &mut self.import_wizard
            && wizard.focus_next
        {
            wizard.focus_next = false;
            let handle = wizard.source_field.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        }
        let Some(wizard) = &self.import_wizard else {
            return gpui::div().into_any_element();
        };
        let running = wizard.progress.is_some();
        let progress = wizard
            .progress
            .as_ref()
            .map(|p| (p.0.load(Ordering::Relaxed), p.1.load(Ordering::Relaxed)));

        // Source-kind chips: Auto + every importer.
        let mut kind_chips = stack::row().flex_wrap().gap(px(theme::layout::space_6()));
        kind_chips = kind_chips.child(chip(
            theme,
            "import-kind-auto".to_string(),
            "Auto-detect".to_string(),
            wizard.kind.is_none(),
            cx.listener(|this, _, _, cx| this.import_set_kind(None, cx)),
        ));
        for kind in SourceKind::ALL {
            kind_chips = kind_chips.child(chip(
                theme,
                format!("import-kind-{}", kind.label()),
                kind.label().to_string(),
                wizard.kind == Some(kind),
                cx.listener(move |this, _, _, cx| this.import_set_kind(Some(kind), cx)),
            ));
        }
        let hint = wizard
            .kind
            .map(|kind| kind.hint().to_string())
            .unwrap_or_else(|| "MindVault detects the source app from the export".to_string());

        let mut policy_chips = stack::row().gap(px(theme::layout::space_6()));
        for policy in [ConflictPolicy::Rename, ConflictPolicy::Skip] {
            policy_chips = policy_chips.child(chip(
                theme,
                format!("import-policy-{}", policy.label()),
                policy.label().to_string(),
                wizard.policy == policy,
                cx.listener(move |this, _, _, cx| this.import_set_policy(policy, cx)),
            ));
        }

        // Preview / report body.
        let mut body = stack::column().gap(px(theme::layout::space_4()));
        if let Some(error) = &wizard.error {
            body = body.child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(theme.danger)
                    .child(error.clone()),
            );
        }
        if let Some(report) = &wizard.report {
            body = body.child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_BODY)
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(format!("Import report — {}", report.summary())),
            );
            for (from, to) in report.renamed.iter().take(50) {
                body = body.child(preview_row(
                    theme,
                    format!("renamed  {}  →  {}", from.display(), to.display()),
                    theme.text_muted,
                ));
            }
            for skipped in report.skipped.iter().take(50) {
                body = body.child(preview_row(
                    theme,
                    format!("skipped  {}", skipped.display()),
                    theme.text_muted,
                ));
            }
            for (path, error) in report.failed.iter().take(50) {
                body = body.child(preview_row(
                    theme,
                    format!("failed  {}: {error}", path.display()),
                    theme.danger,
                ));
            }
            for warning in report.warnings.iter().take(50) {
                body = body.child(preview_row(theme, warning.clone(), theme.text_muted));
            }
        } else if let Some(plan) = &wizard.plan {
            let creates = wizard
                .preview
                .iter()
                .filter(|e| e.action == crate::importer::PreviewAction::Create)
                .count();
            let conflicts = wizard.preview.len() - creates;
            body = body.child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_BODY)
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(format!(
                        "{} from {}: {} notes, {} files total ({:.1} MB) → {}/ — {creates} new, {conflicts} conflict(s). Nothing is written until you confirm; existing files are never overwritten.",
                        plan.source.label(),
                        plan.source_label,
                        plan.note_count(),
                        plan.items.len(),
                        plan.total_bytes() as f64 / 1_000_000.0,
                        plan.dest_folder.display(),
                    )),
            );
            for entry in wizard.preview.iter().take(200) {
                let (label, color) = match &entry.action {
                    crate::importer::PreviewAction::Create => (
                        format!(
                            "create  {}  ({}, {} B)",
                            entry.rel_path.display(),
                            entry.kind,
                            entry.bytes
                        ),
                        theme.text,
                    ),
                    crate::importer::PreviewAction::SkipConflict => (
                        format!("skip (exists)  {}", entry.rel_path.display()),
                        theme.text_muted,
                    ),
                    crate::importer::PreviewAction::RenameTo(to) => (
                        format!("rename  {}  →  {}", entry.rel_path.display(), to.display()),
                        theme.text_muted,
                    ),
                };
                body = body.child(preview_row(theme, label, color));
            }
            if wizard.preview.len() > 200 {
                body = body.child(preview_row(
                    theme,
                    format!("… and {} more", wizard.preview.len() - 200),
                    theme.text_muted,
                ));
            }
            for warning in plan.warnings.iter().take(50) {
                body = body.child(preview_row(theme, warning.clone(), theme.text_muted));
            }
        } else if wizard.error.is_none() {
            body = body.child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(theme.text_muted)
                    .child("Choose an export to see a dry-run preview. Notion, Evernote, Bear, Roam, Google Keep, Zotero and plain markdown folders are supported."),
            );
        }

        let confirm_label = if running {
            match progress {
                Some((done, total)) => format!("Importing {done}/{total}…"),
                None => "Importing…".to_string(),
            }
        } else {
            "Import".to_string()
        };
        let can_confirm = wizard.plan.is_some() && !running;

        let card = overlay_card(theme, "import-wizard-card", 920.0, 760.0)
            .child(header_row(
                theme,
                "Import notes",
                "Dry-run first — existing notes are never overwritten".to_string(),
                "import-wizard-close",
                |this, cx| this.close_import_wizard(cx),
                cx,
            ))
            .child(
                stack::column()
                    .flex_1()
                    .min_h_0()
                    .gap(px(theme::layout::space_10()))
                    .px(px(theme::layout::space_16()))
                    .py(px(theme::layout::space_12()))
                    .child(kind_chips)
                    .child(
                        gpui::div()
                            .text_size(crate::ui_tokens::TEXT_LABEL)
                            .text_color(theme.text_faint)
                            .child(hint),
                    )
                    .child(
                        stack::row()
                            .items_center()
                            .gap(px(theme::layout::space_8()))
                            .child(
                                gpui::div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(wizard.source_field.clone()),
                            )
                            .child(pane_button(
                                theme,
                                "import-choose".to_string(),
                                "Choose…".to_string(),
                                false,
                                cx.listener(|this, _, _, cx| this.import_pick_source(cx)),
                            ))
                            .child(pane_button(
                                theme,
                                "import-preview".to_string(),
                                "Preview".to_string(),
                                false,
                                cx.listener(|this, _, _, cx| this.import_refresh_plan(cx)),
                            )),
                    )
                    .child(
                        stack::row()
                            .items_center()
                            .gap(px(theme::layout::space_8()))
                            .child(
                                gpui::div()
                                    .text_size(crate::ui_tokens::TEXT_SMALL)
                                    .text_color(theme.text_muted)
                                    .child("Destination folder"),
                            )
                            .child(
                                gpui::div()
                                    .w(px(theme::layout::WIDTH_220))
                                    .child(wizard.dest_field.clone()),
                            )
                            .child(
                                gpui::div()
                                    .text_size(crate::ui_tokens::TEXT_SMALL)
                                    .text_color(theme.text_muted)
                                    .child("On conflict"),
                            )
                            .child(policy_chips),
                    )
                    .child(
                        scroll::pane("import-wizard-body", Axes::Vertical)
                            .flex_1()
                            .min_h_0()
                            .child(body),
                    )
                    .when_some(progress, |col, (done, total)| {
                        let fraction = if total == 0 {
                            0.0
                        } else {
                            done as f32 / total as f32
                        };
                        col.child(
                            gpui::div()
                                .h(px(theme::layout::HEIGHT_6))
                                .rounded(px(theme::corner::radius(3.0)))
                                .bg(theme.element_hover)
                                .child(
                                    gpui::div()
                                        .h_full()
                                        .w(gpui::relative(fraction.clamp(0.0, 1.0)))
                                        .rounded(px(theme::corner::radius(3.0)))
                                        .bg(theme.accent),
                                ),
                        )
                    })
                    .child(
                        stack::row()
                            .items_center()
                            .gap(px(theme::layout::space_8()))
                            .child(gpui::div().flex_1())
                            .child(pane_button(
                                theme,
                                "import-cancel".to_string(),
                                "Close".to_string(),
                                false,
                                cx.listener(|this, _, _, cx| this.close_import_wizard(cx)),
                            ))
                            .when(can_confirm, |row| {
                                row.child(pane_button(
                                    theme,
                                    "import-confirm".to_string(),
                                    confirm_label.clone(),
                                    true,
                                    cx.listener(|this, _, _, cx| this.import_confirm(cx)),
                                ))
                            })
                            .when(!can_confirm, |row| {
                                row.child(
                                    gpui::div()
                                        .text_size(crate::ui_tokens::TEXT_SMALL)
                                        .text_color(theme.text_faint)
                                        .child(confirm_label),
                                )
                            }),
                    ),
            );
        overlay_backdrop(
            theme,
            "import-wizard-backdrop",
            card,
            |this, cx| this.close_import_wizard(cx),
            cx,
        )
    }

    pub(super) fn render_diagram_editor(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(editor) = &mut self.diagram_editor
            && editor.focus_next
        {
            editor.focus_next = false;
            let handle = editor.source_field.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        }
        let Some(editor) = &self.diagram_editor else {
            return gpui::div().into_any_element();
        };
        let source = editor.source_field.read(cx).content().to_string();
        let validation = crate::mermaid_editor::validate(&source);
        let (status, status_color) = match &validation {
            Ok(kind) => (
                format!("Valid {kind} diagram — live preview"),
                theme.text_muted,
            ),
            Err(error) => (error.summary(), theme.danger),
        };

        // Live preview, cached per source+theme (rendering is ms-scale
        // but paint runs every frame). Supersampled raster from the
        // markdown fence renderer, theme background — the old preview
        // flattened a dark palette onto white. Preview follows
        // document zoom: raster and display size scale with it
        // (bucketed in the cache key so zoom ticks reuse a raster).
        let preview_zoom = self.fonts.zoom_factor();
        let bucket = (preview_zoom * 2.0).ceil() / 2.0;
        let theme_key = format!("{}@{bucket}", self.theme_name);
        let cached = match &self.diagram_editor {
            Some(editor) => match &editor.cached_png {
                Some((cached_source, cached_theme, image, natural))
                    if cached_source == &source && cached_theme == &theme_key =>
                {
                    Some((image.clone(), *natural))
                }
                _ => None,
            },
            None => None,
        };
        let (image, natural) = match cached {
            Some(hit) => hit,
            None => {
                let drawn = if validation.is_ok() {
                    markdown::fence::mermaid::prepare(
                        &source,
                        14.0,
                        theme,
                        markdown::fence::mermaid::DiagramBackground::Theme,
                    )
                    .and_then(|prepared| {
                        let natural = prepared.natural();
                        prepared
                            .raster(preview_zoom, window.scale_factor())
                            .map(|raster| (raster.image, natural))
                    })
                } else {
                    None
                };
                let (image, natural) = match drawn {
                    Some((image, natural)) => (Some(image), natural),
                    None => (None, (0.0, 0.0)),
                };
                if let Some(editor) = &mut self.diagram_editor {
                    editor.cached_png = Some((source.clone(), theme_key, image.clone(), natural));
                }
                (image, natural)
            }
        };
        // Fit the whole diagram inside the preview pane: the card is
        // 1240x820 clamped to the window (24px backdrop padding), the
        // preview is half the remaining width (less the 220px gallery
        // when open) minus pane padding, and the height left after
        // header/footer. Explicit fitted size + overflow clip, so a
        // large diagram can never overlap the source pane or spill
        // past the card edge (MD bug, v0.0.7).
        let gallery_open_early = self
            .diagram_editor
            .as_ref()
            .is_some_and(|editor| editor.gallery_open);
        let viewport = window.viewport_size();
        let card_w = (viewport.width.as_f32() - 48.0).clamp(320.0, 1240.0);
        let card_h = (viewport.height.as_f32() - 48.0).clamp(320.0, 820.0);
        let avail_w =
            ((card_w - if gallery_open_early { 220.0 } else { 0.0 }) / 2.0 - 24.0).max(50.0);
        let avail_h = (card_h - 170.0).max(50.0);
        let (fit_w, fit_h) = fit_preview(natural, (avail_w, avail_h), preview_zoom);
        let preview: AnyElement = match image {
            Some(render) => gpui::div()
                .flex()
                .items_center()
                .justify_center()
                .size_full()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .child(
                    gpui::img(gpui::ImageSource::Render(render))
                        .w(px(fit_w))
                        .h(px(fit_h))
                        .object_fit(gpui::ObjectFit::Contain),
                )
                .into_any_element(),
            None => preview_placeholder(
                theme,
                if validation.is_ok() {
                    "Could not render diagram."
                } else {
                    "Fix the error to see the preview."
                },
            ),
        };

        let gallery_open = self
            .diagram_editor
            .as_ref()
            .is_some_and(|editor| editor.gallery_open);
        let message = self
            .diagram_editor
            .as_ref()
            .and_then(|editor| editor.message.clone());
        let source_field = self
            .diagram_editor
            .as_ref()
            .map(|editor| editor.source_field.clone());

        let mut main = stack::row()
            .items_stretch()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .gap(px(theme::layout::space_0()));
        main = main
            .child(
                stack::column()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .gap(px(theme::layout::space_8()))
                    .p(px(theme::layout::space_12()))
                    .child(
                        gpui::div()
                            .text_size(crate::ui_tokens::TEXT_LABEL)
                            .text_color(theme.text_faint)
                            .child("MERMAID SOURCE"),
                    )
                    .child(gpui::div().flex_1().min_h_0().children(source_field))
                    .child(
                        gpui::div()
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .text_color(status_color)
                            .child(status),
                    ),
            )
            .child(
                gpui::div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .border_l_1()
                    .border_color(theme.border)
                    .overflow_hidden()
                    .bg(theme.bg)
                    .p(px(theme::layout::space_12()))
                    .child(preview),
            );
        if gallery_open {
            let mut gallery = stack::column()
                .gap(px(theme::layout::space_2()))
                .p(px(theme::layout::space_8()));
            gallery = gallery.child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .text_color(theme.text_faint)
                    .child("DIAGRAM GALLERY — CLICK TO LOAD"),
            );
            for (index, template) in crate::mermaid_editor::TEMPLATES.iter().enumerate() {
                let hover = theme.element_hover;
                gallery =
                    gallery.child(
                        gpui::div()
                            .id(SharedString::from(format!("diagram-template-{index}")))
                            .px(px(theme::layout::space_8()))
                            .py(px(theme::layout::space_6()))
                            .rounded(px(theme::corner::radius(6.0)))
                            .cursor_pointer()
                            .hover(move |style| style.bg(hover))
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .text_color(theme.text)
                            .child(format!("{} · {}", template.title, template.kind.name()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.diagram_load_template(index, cx)
                            })),
                    );
            }
            main = main.child(
                gpui::div()
                    .w(px(theme::layout::WIDTH_220))
                    .h_full()
                    .min_h_0()
                    .overflow_hidden()
                    .border_l_1()
                    .border_color(theme.border)
                    .bg(theme.surface)
                    .child(
                        scroll::pane("diagram-gallery", Axes::Vertical)
                            .h_full()
                            .child(gallery),
                    ),
            );
        }

        let card = overlay_card(theme, "diagram-editor-card", 1240.0, 820.0)
            .child(header_row(
                theme,
                "Mermaid diagram editor",
                "Source and live preview — rendered natively, offline".to_string(),
                "diagram-editor-close",
                |this, cx| this.close_diagram_editor(cx),
                cx,
            ))
            .child(main)
            .child(
                stack::row()
                    .items_center()
                    .gap(px(theme::layout::space_8()))
                    .px(px(theme::layout::space_16()))
                    .py(px(theme::layout::space_12()))
                    .border_t_1()
                    .border_color(theme.border)
                    .child(pane_button(
                        theme,
                        "diagram-gallery-toggle".to_string(),
                        if gallery_open {
                            "Hide gallery".to_string()
                        } else {
                            "Diagram gallery".to_string()
                        },
                        false,
                        cx.listener(|this, _, _, cx| {
                            if let Some(editor) = &mut this.diagram_editor {
                                editor.gallery_open = !editor.gallery_open;
                            }
                            cx.notify();
                        }),
                    ))
                    .child(pane_button(
                        theme,
                        "diagram-export-svg".to_string(),
                        "Export SVG".to_string(),
                        false,
                        cx.listener(|this, _, _, cx| this.diagram_export(false, cx)),
                    ))
                    .child(pane_button(
                        theme,
                        "diagram-export-png".to_string(),
                        "Export PNG".to_string(),
                        false,
                        cx.listener(|this, _, _, cx| this.diagram_export(true, cx)),
                    ))
                    .child(
                        gpui::div()
                            .flex_1()
                            .min_w_0()
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .text_color(theme.text_muted)
                            .children(message),
                    )
                    .child(pane_button(
                        theme,
                        "diagram-editor-cancel".to_string(),
                        "Close".to_string(),
                        false,
                        cx.listener(|this, _, _, cx| this.close_diagram_editor(cx)),
                    ))
                    .child(pane_button(
                        theme,
                        "diagram-insert".to_string(),
                        "Insert into note".to_string(),
                        true,
                        cx.listener(|this, _, _, cx| this.diagram_insert(cx)),
                    )),
            );
        overlay_backdrop(
            theme,
            "diagram-editor-backdrop",
            card,
            |this, cx| this.close_diagram_editor(cx),
            cx,
        )
    }
}

fn preview_row(theme: &Theme, label: String, color: gpui::Hsla) -> AnyElement {
    let _ = theme;
    gpui::div()
        .text_size(crate::ui_tokens::TEXT_SMALL)
        .text_color(color)
        .child(label)
        .into_any_element()
}

fn preview_placeholder(theme: &Theme, label: &str) -> AnyElement {
    gpui::div()
        .flex()
        .items_center()
        .justify_center()
        .size_full()
        .text_size(crate::ui_tokens::TEXT_BODY)
        .text_color(theme.text_muted)
        .child(label.to_string())
        .into_any_element()
}

impl NotesApp {
    /// SHOT_IMPORT=<path> seed: source field + dry-run preview.
    pub(super) fn seed_import_source(&mut self, source: &str, cx: &mut Context<Self>) {
        if let Some(wizard) = &self.import_wizard {
            let field = wizard.source_field.clone();
            let source = source.to_string();
            field.update(cx, |field, cx| field.set_content(source, cx));
        }
        self.import_refresh_plan(cx);
    }

    /// SHOT_MERMAID_EDITOR seed: gallery open beside the preview.
    pub(super) fn seed_diagram_gallery(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.diagram_editor {
            editor.gallery_open = true;
        }
        cx.notify();
    }
}

impl NotesApp {
    /// Export commands: export the editor's diagram, or open the
    /// editor first when it is closed (nothing to export yet).
    pub(super) fn diagram_export_command(&mut self, png: bool, cx: &mut Context<Self>) {
        if self.diagram_editor.is_some() {
            self.diagram_export(png, cx);
        } else {
            self.open_diagram_editor(crate::mermaid_editor::TEMPLATES[0].source, cx);
            self.show_notice("Edit the diagram, then export it as SVG/PNG", cx);
        }
    }

    /// Viewer → editor: edit the viewed fence's source live.
    pub(super) fn edit_viewed_diagram(&mut self, cx: &mut Context<Self>) {
        if let Some(code) = self.mermaid_viewer.clone() {
            self.close_mermaid_viewer(cx);
            self.open_diagram_editor(&code, cx);
        }
    }
}

/// Scale a diagram's natural size to fit `avail` (never distorting),
/// multiplied by document zoom. At zoom 1 the result always fits.
fn fit_preview(natural: (f32, f32), avail: (f32, f32), zoom: f32) -> (f32, f32) {
    if natural.0 <= 0.0 || natural.1 <= 0.0 {
        return (1.0, 1.0);
    }
    let zoom = zoom.max(0.1);
    let scale = ((avail.0 / natural.0).min(avail.1 / natural.1) * zoom).min(zoom);
    ((natural.0 * scale).max(1.0), (natural.1 * scale).max(1.0))
}

#[cfg(test)]
mod fit_tests {
    use super::fit_preview;

    #[test]
    fn large_diagram_fits_pane() {
        // MD's flowchart: natural far wider/taller than the pane.
        let (w, h) = fit_preview((2400.0, 1800.0), (560.0, 620.0), 1.0);
        assert!(w <= 560.0 && h <= 620.0, "{w}x{h}");
        assert!((w / h - 2400.0 / 1800.0).abs() < 0.01);
    }

    #[test]
    fn small_diagram_keeps_natural_size() {
        let (w, h) = fit_preview((200.0, 100.0), (560.0, 620.0), 1.0);
        assert!((w - 200.0).abs() < 0.1 && (h - 100.0).abs() < 0.1);
    }
}
