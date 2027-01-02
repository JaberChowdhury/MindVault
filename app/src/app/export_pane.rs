//! `NotesApp` methods: print + export formats (Wave 10).
//! The generation core and dialog live in `crate::export`; this is
//! the app-side wiring — active-note snapshot, save dialogs, notices,
//! and the write-through export settings toggles.

use super::*;
use crate::export::{self, ExportFormat, HtmlOptions, PandocFormat, PrintOutcome, SiteNote};

impl NotesApp {
    pub(crate) fn export_state(&self) -> &export::ExportDialogState {
        &self.export_dialog
    }

    pub(crate) fn open_export_dialog(&mut self, cx: &mut Context<Self>) {
        self.export_dialog.refresh_detection();
        self.export_dialog.open = true;
        self.export_dialog.error = None;
        cx.notify();
    }

    pub(crate) fn close_export_dialog(&mut self, cx: &mut Context<Self>) {
        if self.export_dialog.open {
            self.export_dialog.open = false;
            cx.notify();
        }
    }

    // ---- write-through settings (Settings -> General -> Export) ----

    pub(crate) fn toggle_export_embed_images(&mut self, cx: &mut Context<Self>) {
        self.settings.export_embed_images = !self.settings.export_embed_images;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn toggle_export_include_title(&mut self, cx: &mut Context<Self>) {
        self.settings.export_include_title = !self.settings.export_include_title;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn toggle_export_open_site(&mut self, cx: &mut Context<Self>) {
        self.settings.export_open_site = !self.settings.export_open_site;
        self.persist_state(cx);
        cx.notify();
    }

    fn html_options(&self, note_path: Option<&Path>) -> HtmlOptions {
        HtmlOptions {
            embed_images: self.settings.export_embed_images,
            include_title: self.settings.export_include_title,
            base_dir: note_path.and_then(|path| path.parent().map(PathBuf::from)),
            vault_root: self.vault_path.clone(),
            md_links_to_html: false,
        }
    }

    /// Active note snapshot for export, plugin post-processors applied
    /// to the export copy only (same rule as PDF export).
    pub(super) fn export_snapshot(
        &mut self,
        note: Option<usize>,
        cx: &mut Context<Self>,
    ) -> Option<(String, String, Option<PathBuf>)> {
        let (title, source, path) = match note {
            Some(note) => {
                let n = self.notes.get(note)?;
                (n.title.clone(), n.source.clone(), n.path.clone())
            }
            None => self.active_note_export_info()?,
        };
        let export_path = path.as_ref().map(|path| path.to_string_lossy().to_string());
        let source = self.apply_plugin_post_processors(&source, export_path.as_deref(), cx);
        Some((title, source, path))
    }

    pub(super) fn export_failed(&mut self, message: String, cx: &mut Context<Self>) {
        self.export_dialog.error = Some(message.clone());
        self.show_notice(message, cx);
    }

    pub(super) fn export_done(&mut self, message: String, cx: &mut Context<Self>) {
        self.export_dialog.status = Some(message.clone());
        self.export_dialog.error = None;
        let (title, detail, path) = crate::toast::parse_notice(&message);
        self.show_toast(crate::toast::ToastKind::Success, title, detail, path, cx);
    }

    /// Run one export format. Every palette command, menu row and
    /// dialog row lands here, so behaviour cannot drift between them.
    pub(crate) fn run_export(&mut self, format: ExportFormat, cx: &mut Context<Self>) {
        self.run_export_for(None, format, cx);
    }

    /// As `run_export`, for a specific note (explorer context menu);
    /// `None` means the active note. Site/dialog ignore the note.
    pub(crate) fn run_export_for(
        &mut self,
        note: Option<usize>,
        format: ExportFormat,
        cx: &mut Context<Self>,
    ) {
        match format {
            ExportFormat::Pdf => {
                self.close_export_dialog(cx);
                self.open_pdf_export(cx);
            }
            ExportFormat::Print => self.print_active_note(note, cx),
            ExportFormat::Html => {
                self.export_active_to_file(note, cx, "html", |title, source, opts| {
                    Ok(export::note_to_html_document(title, source, opts, None))
                })
            }
            ExportFormat::Text => {
                self.export_active_to_file(note, cx, "txt", |title, source, opts| {
                    Ok(export::markdown_to_plain_text(
                        title,
                        source,
                        opts.include_title,
                    ))
                })
            }
            ExportFormat::Docx => self.export_active_via_pandoc(note, PandocFormat::Docx, cx),
            ExportFormat::Odt => self.export_active_via_pandoc(note, PandocFormat::Odt, cx),
            ExportFormat::Site => self.export_vault_site(cx),
            ExportFormat::WebApp => self.export_vault_web_app(cx),
            ExportFormat::CopyHtml => self.copy_active_as_html(note, cx),
            ExportFormat::CopyPlain => self.copy_active_as_plain(note, cx),
        }
    }

    /// In-app save prompt for text-shaped formats (HTML, plain
    /// text): name field + folder beside the note, no OS dialog
    /// unless the user picks "Save as…" in the prompt.
    fn export_active_to_file(
        &mut self,
        note: Option<usize>,
        cx: &mut Context<Self>,
        extension: &'static str,
        render: fn(&str, &str, &HtmlOptions) -> Result<String, String>,
    ) {
        let Some((title, source, path)) = self.export_snapshot(note, cx) else {
            self.export_failed("Open a note first".to_string(), cx);
            return;
        };
        let opts = self.html_options(path.as_deref());
        let dir = path
            .as_ref()
            .and_then(|path| path.parent().map(PathBuf::from))
            .or_else(|| self.vault_path.clone())
            .unwrap_or_else(|| PathBuf::from("."));
        let default_name = format!("{}.{extension}", export::sanitize_filename(&title));
        self.open_save_prompt(
            format!("Export {title}"),
            dir,
            default_name,
            extension,
            super::file_ops::SaveAction::Text {
                title,
                source,
                opts,
                render,
            },
            cx,
        );
    }

    fn export_active_via_pandoc(
        &mut self,
        note: Option<usize>,
        format: PandocFormat,
        cx: &mut Context<Self>,
    ) {
        if export::find_program("pandoc").is_none() {
            // Honest absence: no save prompt for a conversion that
            // cannot happen, and the notice carries the install hint.
            self.export_failed(export::pandoc_missing_notice(), cx);
            return;
        }
        let Some((title, source, path)) = self.export_snapshot(note, cx) else {
            self.export_failed("Open a note first".to_string(), cx);
            return;
        };
        let opts = self.html_options(path.as_deref());
        let dir = path
            .as_ref()
            .and_then(|path| path.parent().map(PathBuf::from))
            .or_else(|| self.vault_path.clone())
            .unwrap_or_else(|| PathBuf::from("."));
        let default_name = format!(
            "{}.{}",
            export::sanitize_filename(&title),
            format.extension()
        );
        self.open_save_prompt(
            format!("Export {title}"),
            dir,
            default_name,
            format.extension(),
            super::file_ops::SaveAction::Pandoc {
                title,
                source,
                opts,
                format,
            },
            cx,
        );
    }

    fn export_vault_site(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            self.export_failed("Open a vault first to export it as a site".to_string(), cx);
            return;
        };
        // Hydrate lazy-loaded notes: unopened notes have empty
        // in-memory source and would export as blank pages.
        for note in 0..self.notes.len() {
            self.ensure_loaded(note);
        }
        let mut notes = Vec::new();
        let mut skipped = 0usize;
        for note in &self.notes {
            match &note.path {
                Some(path) => {
                    if let Ok(rel) = path.strip_prefix(&vault) {
                        notes.push(SiteNote {
                            rel_path: rel.to_string_lossy().replace('\\', "/"),
                            title: note.title.clone(),
                            source: note.full_source(),
                        });
                    } else {
                        skipped += 1;
                    }
                }
                None => skipped += 1,
            }
        }
        if notes.is_empty() {
            self.export_failed("This vault has no saved notes to export".to_string(), cx);
            return;
        }
        let vault_name = self.vault_name.clone();
        let open_after = self.settings.export_open_site;
        let opts = HtmlOptions {
            embed_images: self.settings.export_embed_images,
            include_title: self.settings.export_include_title,
            base_dir: Some(vault.clone()),
            vault_root: Some(vault),
            md_links_to_html: true,
        };
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Export site to folder".into()),
        });
        let notes = std::sync::Arc::new(notes);
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(out_dir) = paths.into_iter().next() else {
                return;
            };
            this.update(cx, |this, cx| {
                this.run_site_export(notes, vault_name, out_dir, opts, skipped, open_after, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Run the site export on a background executor with a progress
    /// toast; failure offers Retry with the same notes/folder, so
    /// fixing the cause (permissions, disk) and clicking Retry
    /// re-exports without re-picking anything.
    #[allow(clippy::too_many_arguments)]
    fn run_site_export(
        &mut self,
        notes: std::sync::Arc<Vec<SiteNote>>,
        vault_name: String,
        out_dir: PathBuf,
        opts: HtmlOptions,
        skipped: usize,
        open_after: bool,
        cx: &mut Context<Self>,
    ) {
        self.progress_toast(
            "export-site",
            "Exporting site…",
            Some(format!("{} pages", notes.len())),
            None,
            cx,
        );
        let bg_notes = notes.clone();
        let bg_name = vault_name.clone();
        let bg_dir = out_dir.clone();
        let bg_opts = opts.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    export::export_site(&bg_notes, &bg_name, &bg_dir, &bg_opts)
                })
                .await;
            this.update(cx, |this, cx| {
                this.finish_progress_toast("export-site", cx);
                match result {
                    Ok(report) => {
                        let mut message = format!(
                            "Site exported: {} pages to {}",
                            report.pages,
                            out_dir.display()
                        );
                        if report.assets_copied > 0 {
                            message.push_str(&format!(", {} images copied", report.assets_copied));
                        }
                        if report.unresolved_links > 0 {
                            message.push_str(&format!(
                                ", {} unresolved links left as text",
                                report.unresolved_links
                            ));
                        }
                        if skipped > 0 {
                            message.push_str(&format!(", {skipped} unsaved notes skipped"));
                        }
                        this.export_done(message, cx);
                        if open_after {
                            cx.open_with_system(&out_dir.join("index.html"));
                        }
                    }
                    Err(message) => {
                        this.export_dialog.error = Some(message.clone());
                        this.show_error_retry(
                            "Site export failed",
                            &message,
                            move |this, cx| {
                                this.run_site_export(
                                    notes.clone(),
                                    vault_name.clone(),
                                    out_dir.clone(),
                                    opts.clone(),
                                    skipped,
                                    open_after,
                                    cx,
                                );
                            },
                            cx,
                        );
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// Web version (Wave 12): the whole vault as one self-contained
    /// HTML file that edits/previews in the browser (see
    /// `crate::web_app` and `context/web.md`). Unsaved notes are
    /// included under their title — unlike the site export they have
    /// no page path to miss, and dropping them would lose work.
    fn export_vault_web_app(&mut self, cx: &mut Context<Self>) {
        let vault = self.vault_path.clone();
        let mut notes = Vec::new();
        for note in &self.notes {
            let path = match (&note.path, &vault) {
                (Some(path), Some(vault)) => path
                    .strip_prefix(vault)
                    .map(|rel| rel.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_else(|_| format!("{}.md", note.title)),
                _ => format!("{}.md", note.title),
            };
            notes.push(crate::web_app::WebNote {
                path,
                title: note.title.clone(),
                source: note.full_source(),
            });
        }
        if notes.is_empty() {
            self.export_failed("This vault has no notes to export".to_string(), cx);
            return;
        }
        let vault_name = self.vault_name.clone();
        let opts = HtmlOptions {
            embed_images: self.settings.export_embed_images,
            include_title: self.settings.export_include_title,
            base_dir: vault.clone(),
            vault_root: vault.clone(),
            md_links_to_html: false,
        };
        let dir = vault.unwrap_or_else(|| PathBuf::from("."));
        let default_name = format!("{}-web.html", export::sanitize_filename(&vault_name));
        self.open_save_prompt(
            "Export web app",
            dir,
            default_name,
            "html",
            super::file_ops::SaveAction::WebApp {
                vault_name,
                notes,
                opts,
            },
            cx,
        );
    }

    /// Print = PDF export + system print route. Ctrl+P stays the
    /// command palette (as in Obsidian, where print is a palette
    /// command); this is reached from the palette, menus and dialog.
    fn print_active_note(&mut self, note: Option<usize>, cx: &mut Context<Self>) {
        let Some((title, source, path)) = self.export_snapshot(note, cx) else {
            self.export_failed("Open a note first".to_string(), cx);
            return;
        };
        self.export_dialog.status = Some(format!("Preparing {title} for print…"));
        cx.notify();
        let pdf_opts = crate::pdf_export::PdfExportOptions {
            title: title.clone(),
            base_dir: path
                .as_ref()
                .and_then(|path| path.parent().map(PathBuf::from)),
            ..crate::pdf_export::PdfExportOptions::default()
        };
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_spawn(async move {
                    let bytes = crate::pdf_export::export_markdown_to_pdf(&source, &pdf_opts)?;
                    let path_var = std::env::var("PATH").unwrap_or_default();
                    Ok::<_, String>(export::print_pdf_bytes(&title, &bytes, &path_var))
                })
                .await;
            this.update(cx, |this, cx| match outcome {
                Ok(PrintOutcome::Queued { program, detail }) => {
                    let message = if detail.is_empty() {
                        format!("Sent to the printer via {}", program.display())
                    } else {
                        format!("Sent to the printer via {} ({detail})", program.display())
                    };
                    this.export_done(message, cx);
                }
                Ok(PrintOutcome::OpenedInViewer { pdf, why }) => {
                    this.export_done(
                        format!(
                            "Print: {why}, so {} was opened in your PDF viewer — \
                             print from there",
                            pdf.display()
                        ),
                        cx,
                    );
                }
                Ok(PrintOutcome::Failed(message)) => {
                    this.export_dialog.error = Some(message.clone());
                    this.show_error_retry(
                        "Print failed",
                        &message,
                        move |this, cx| this.print_active_note(note, cx),
                        cx,
                    );
                }
                Err(message) => {
                    this.export_dialog.error = Some(message.clone());
                    this.show_error_retry(
                        "Print failed",
                        &message,
                        move |this, cx| this.print_active_note(note, cx),
                        cx,
                    );
                }
            })
            .ok();
        })
        .detach();
    }

    fn copy_active_as_html(&mut self, note: Option<usize>, cx: &mut Context<Self>) {
        let Some((title, source, path)) = self.export_snapshot(note, cx) else {
            self.export_failed("Open a note first".to_string(), cx);
            return;
        };
        let opts = self.html_options(path.as_deref());
        let html = export::markdown_to_html_body(&title, &source, &opts, None, None);
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(html));
        // GPUI's clipboard has no rich-text/HTML flavor; say so
        // rather than implying formatted paste everywhere.
        self.export_done(
            "HTML copied to clipboard (source markup — the clipboard backend \
             has no rich-text flavor)"
                .to_string(),
            cx,
        );
    }

    fn copy_active_as_plain(&mut self, note: Option<usize>, cx: &mut Context<Self>) {
        let Some((title, source, _path)) = self.export_snapshot(note, cx) else {
            self.export_failed("Open a note first".to_string(), cx);
            return;
        };
        let text =
            export::markdown_to_plain_text(&title, &source, self.settings.export_include_title);
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        self.export_done("Plain text copied to clipboard".to_string(), cx);
    }
}
