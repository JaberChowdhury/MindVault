//! Batch / book PDF export + template presets (Wave 10), extending
//! the single-note dialog in `pdf_export.rs`.
//!
//! - **Presets** set the whole dialog (theme, page, alignment, TOC,
//!   fonts, size, margins) in one click; every value still writes
//!   through the persisted PDF state, and hand-editing afterwards
//!   just diverges from the preset.
//! - **Batch** exports every note in the active note's folder
//!   (subfolders included) or the whole vault, either as one PDF
//!   per note into a chosen folder (vault structure mirrored), or
//! - **Book mode**: one combined PDF — a generated table-of-contents
//!   page listing each note with its real start page, then every
//!   note starting on a fresh page, with PDF bookmarks per note.
//!   Notes are exported individually through the same vector-mermaid
//!   pipeline as single export, page-counted, then merged with
//!   lopdf (object renumbering + a rebuilt Pages tree, the merge
//!   shape from lopdf's own example, without its unwraps).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gpui::{AnyElement, Context, SharedString, prelude::*, px};
use theme::Theme;
use ui::stack;

use crate::app::NotesApp;
use crate::pdf_export::{Align, Orientation, PageSize, PdfExportOptions, PdfExportState};

/// A named bundle of export settings ("template preset").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    Default,
    Academic,
    Compact,
    Book,
    Presentation,
}

impl Preset {
    pub(crate) const ALL: [Self; 5] = [
        Self::Default,
        Self::Academic,
        Self::Compact,
        Self::Book,
        Self::Presentation,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Academic => "Academic",
            Self::Compact => "Compact",
            Self::Book => "Book",
            Self::Presentation => "Presentation",
        }
    }

    pub(crate) fn description(self) -> &'static str {
        match self {
            Self::Default => "A4, clean sans, comfortable margins",
            Self::Academic => "Serif, justified, TOC, wide margins",
            Self::Compact => "Small type, tight margins — fewer pages",
            Self::Book => "A5-ish book page, serif, TOC (pairs with book mode)",
            Self::Presentation => "Landscape, large type for slides/handouts",
        }
    }

    pub(crate) fn from_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|preset| preset.label() == label)
    }
}

/// Apply a preset to the dialog state (fields included).
pub(crate) fn apply_preset(state: &mut PdfExportState, preset: Preset, cx: &mut Context<NotesApp>) {
    let (theme, page, orientation, align, toc, body, code, size, leading, margins) = match preset {
        Preset::Default => (
            "default",
            PageSize::A4,
            Orientation::Portrait,
            Align::Left,
            false,
            "Noto Sans",
            "DejaVu Sans Mono",
            "11",
            "1.5",
            ("22.6", "22.6", "22.6", "22.6"),
        ),
        Preset::Academic => (
            "academic",
            PageSize::A4,
            Orientation::Portrait,
            Align::Justify,
            true,
            "Noto Serif",
            "DejaVu Sans Mono",
            "11.5",
            "1.6",
            ("25.4", "25.4", "25.4", "25.4"),
        ),
        Preset::Compact => (
            "compact",
            PageSize::A4,
            Orientation::Portrait,
            Align::Left,
            false,
            "Noto Sans",
            "DejaVu Sans Mono",
            "9.5",
            "1.35",
            ("12.7", "12.7", "12.7", "12.7"),
        ),
        Preset::Book => (
            "academic",
            PageSize::A4,
            Orientation::Portrait,
            Align::Justify,
            true,
            "Noto Serif",
            "DejaVu Sans Mono",
            "11",
            "1.55",
            ("20", "18", "20", "24"),
        ),
        Preset::Presentation => (
            "modern",
            PageSize::A4,
            Orientation::Landscape,
            Align::Left,
            false,
            "Noto Sans",
            "DejaVu Sans Mono",
            "16",
            "1.5",
            ("15", "15", "15", "15"),
        ),
    };
    state.theme = theme;
    state.page_size = page;
    state.orientation = orientation;
    state.align = align;
    state.toc = toc;
    state.body_font = body.to_string();
    state.code_font = code.to_string();
    state.batch.preset = Some(preset);
    for (field, value) in [
        (&state.font_size, size),
        (&state.line_height, leading),
        (&state.margin_top, margins.0),
        (&state.margin_right, margins.1),
        (&state.margin_bottom, margins.2),
        (&state.margin_left, margins.3),
    ] {
        field.update(cx, |field, cx| field.set_content(value.to_string(), cx));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchScope {
    Folder,
    Vault,
}

impl BatchScope {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Folder => "Current folder",
            Self::Vault => "Whole vault",
        }
    }
    pub(crate) fn from_label(label: &str) -> Option<Self> {
        [Self::Folder, Self::Vault]
            .into_iter()
            .find(|scope| scope.label() == label)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchMode {
    Separate,
    Book,
}

impl BatchMode {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Separate => "One PDF per note",
            Self::Book => "Book (combined + TOC)",
        }
    }
    pub(crate) fn from_label(label: &str) -> Option<Self> {
        [Self::Separate, Self::Book]
            .into_iter()
            .find(|mode| mode.label() == label)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct BatchState {
    pub(crate) scope: BatchScope,
    pub(crate) mode: BatchMode,
    pub(crate) preset: Option<Preset>,
}

impl Default for BatchState {
    fn default() -> Self {
        Self {
            scope: BatchScope::Folder,
            mode: BatchMode::Book,
            preset: None,
        }
    }
}

/// One note queued for batch export.
#[derive(Clone, Debug)]
pub(crate) struct BatchNote {
    pub(crate) title: String,
    /// Vault-relative path, for mirroring structure + TOC labels.
    pub(crate) rel_path: PathBuf,
    pub(crate) markdown: String,
    pub(crate) base_dir: Option<PathBuf>,
}

/// Outcome of a batch run, for the dialog status line.
#[derive(Debug, Default)]
pub(crate) struct BatchReport {
    pub(crate) written: Vec<PathBuf>,
    pub(crate) failures: Vec<String>,
    pub(crate) pages: usize,
}

impl BatchReport {
    pub(crate) fn summary(&self) -> String {
        let mut out = format!(
            "Exported {} PDF{} ({} page{})",
            self.written.len(),
            if self.written.len() == 1 { "" } else { "s" },
            self.pages,
            if self.pages == 1 { "" } else { "s" }
        );
        if let Some(first) = self.written.first() {
            out.push_str(&format!(" — {}", first.display()));
        }
        if !self.failures.is_empty() {
            out.push_str(&format!(
                ". {} failed: {}",
                self.failures.len(),
                self.failures.join("; ")
            ));
        }
        out
    }
}

fn options_for(base: &PdfExportOptions, note: &BatchNote) -> PdfExportOptions {
    PdfExportOptions {
        theme: base.theme,
        page_size: base.page_size,
        orientation: base.orientation,
        align: base.align,
        toc: base.toc,
        body_font: base.body_font.clone(),
        code_font: base.code_font.clone(),
        title: note.title.clone(),
        author: base.author.clone(),
        subject: base.subject.clone(),
        font_size: base.font_size,
        line_height: base.line_height,
        margins_mm: base.margins_mm,
        base_dir: note.base_dir.clone(),
        florilegium: base.florilegium.clone(),
        watermark: base.watermark.clone(),
        page_numbers: base.page_numbers.clone(),
        background: base.background.clone(),
        security: None,
    }
}

fn page_count(bytes: &[u8]) -> Result<usize, String> {
    let doc = lopdf::Document::load_mem(bytes).map_err(|e| e.to_string())?;
    Ok(doc.get_pages().len())
}

/// The generated contents page: title, then each note with the page
/// it starts on (computed from the real exports, so it is exact).
pub(crate) fn toc_markdown(title: &str, entries: &[(String, usize)]) -> String {
    let mut out = format!("# {title}\n\n## Contents\n\n");
    for (name, page) in entries {
        out.push_str(&format!("- {name} — page {page}\n"));
    }
    out
}

/// Merge already-exported PDFs into one, with a bookmark per part.
/// Returns the merged bytes; part start pages are the caller's to
/// track from page counts.
pub(crate) fn merge_pdfs(parts: &[(String, Vec<u8>)]) -> Result<Vec<u8>, String> {
    if parts.is_empty() {
        return Err("Nothing to merge.".to_string());
    }
    if parts.len() == 1 {
        return Ok(parts[0].1.clone());
    }
    let mut document = lopdf::Document::with_version("1.5");
    let mut max_id = 1u32;
    let mut documents_pages: BTreeMap<lopdf::ObjectId, lopdf::Object> = BTreeMap::new();
    let mut documents_objects: BTreeMap<lopdf::ObjectId, lopdf::Object> = BTreeMap::new();
    // Page ids in reading order (BTreeMap alone would sort by id,
    // which after renumbering is part order but not page order
    // within a part — keep the explicit order).
    let mut page_order: Vec<lopdf::ObjectId> = Vec::new();
    let mut bookmarks: Vec<(String, lopdf::ObjectId)> = Vec::new();

    for (title, bytes) in parts {
        let mut doc =
            lopdf::Document::load_mem(bytes).map_err(|e| format!("Merging “{title}”: {e}"))?;
        doc.renumber_objects_with(max_id);
        max_id = doc.max_id + 1;
        let pages = doc.get_pages();
        let mut first_page = None;
        for (_, object_id) in pages {
            if first_page.is_none() {
                first_page = Some(object_id);
            }
            page_order.push(object_id);
            if let Ok(object) = doc.get_object(object_id) {
                documents_pages.insert(object_id, object.clone());
            }
        }
        documents_objects.extend(doc.objects);
        if let Some(first) = first_page {
            bookmarks.push((title.clone(), first));
        }
    }

    let mut catalog_object: Option<(lopdf::ObjectId, lopdf::Object)> = None;
    let mut pages_object: Option<(lopdf::ObjectId, lopdf::Object)> = None;
    for (object_id, object) in documents_objects {
        match object.type_name().unwrap_or(b"") {
            b"Catalog" => {
                catalog_object = Some((catalog_object.map_or(object_id, |(id, _)| id), object));
            }
            b"Pages" => {
                if let Ok(dictionary) = object.as_dict() {
                    let mut dictionary = dictionary.clone();
                    if let Some((_, old)) = &pages_object
                        && let Ok(old_dictionary) = old.as_dict()
                    {
                        dictionary.extend(old_dictionary);
                    }
                    pages_object = Some((
                        pages_object.map_or(object_id, |(id, _)| id),
                        lopdf::Object::Dictionary(dictionary),
                    ));
                }
            }
            b"Page" | b"Outlines" | b"Outline" => {}
            _ => {
                document.objects.insert(object_id, object);
            }
        }
    }
    let (pages_id, pages_object) =
        pages_object.ok_or_else(|| "Merged PDF has no Pages tree.".to_string())?;
    let (catalog_id, catalog_object) =
        catalog_object.ok_or_else(|| "Merged PDF has no Catalog.".to_string())?;

    for page_id in &page_order {
        if let Some(object) = documents_pages.get(page_id) {
            let mut dictionary = object.as_dict().map_err(|e| e.to_string())?.clone();
            dictionary.set("Parent", pages_id);
            document
                .objects
                .insert(*page_id, lopdf::Object::Dictionary(dictionary));
        }
    }
    let mut pages_dict = pages_object.as_dict().map_err(|e| e.to_string())?.clone();
    pages_dict.set(
        "Kids",
        page_order
            .iter()
            .map(|id| lopdf::Object::Reference(*id))
            .collect::<Vec<_>>(),
    );
    pages_dict.set("Count", page_order.len() as i64);
    document
        .objects
        .insert(pages_id, lopdf::Object::Dictionary(pages_dict));

    let mut catalog_dict = catalog_object.as_dict().map_err(|e| e.to_string())?.clone();
    catalog_dict.set("Pages", pages_id);
    catalog_dict.remove(b"Outlines");
    catalog_dict.remove(b"PageMode");
    document
        .objects
        .insert(catalog_id, lopdf::Object::Dictionary(catalog_dict));
    document.trailer.set("Root", catalog_id);
    document.max_id = document.objects.keys().map(|id| id.0).max().unwrap_or(0);

    for (title, first_page) in bookmarks {
        document.add_bookmark(
            lopdf::Bookmark::new(title, [0.0, 0.0, 0.0], 0, first_page),
            None,
        );
    }
    if let Some(outline_id) = document.build_outline() {
        if let Ok(catalog) = document.get_dictionary_mut(catalog_id) {
            catalog.set("Outlines", outline_id);
            catalog.set("PageMode", "UseOutlines");
        }
    }
    document.compress();
    let mut out = Vec::new();
    document
        .save_to(&mut out)
        .map_err(|e| format!("Saving merged PDF: {e}"))?;
    if !out.starts_with(b"%PDF") {
        return Err("Merged PDF did not serialize as a PDF.".to_string());
    }
    Ok(out)
}

/// Book mode core: export every note, build the TOC page with exact
/// start pages, merge. Synchronous; callers run it in background.
pub(crate) fn build_book(
    title: &str,
    notes: &[BatchNote],
    base: &PdfExportOptions,
) -> Result<(Vec<u8>, BatchReport), String> {
    if notes.is_empty() {
        return Err("No notes in scope to export.".to_string());
    }
    let mut report = BatchReport::default();
    let mut exported: Vec<(String, Vec<u8>, usize)> = Vec::new();
    for note in notes {
        match crate::pdf_export::export_markdown_to_pdf(&note.markdown, &options_for(base, note)) {
            Ok(bytes) => match page_count(&bytes) {
                Ok(pages) => exported.push((note.title.clone(), bytes, pages.max(1))),
                Err(error) => report.failures.push(format!("{}: {error}", note.title)),
            },
            Err(error) => report.failures.push(format!("{}: {error}", note.title)),
        }
    }
    if exported.is_empty() {
        return Err(format!(
            "Every note failed to export: {}",
            report.failures.join("; ")
        ));
    }
    // TOC page first: its own page count shifts every start page.
    // Export it once with placeholder numbers to measure, then again
    // with the real ones (same line count, so the count is stable).
    let measure_entries: Vec<(String, usize)> = exported
        .iter()
        .map(|(name, _, _)| (name.clone(), 1))
        .collect();
    let toc_opts = PdfExportOptions {
        title: title.to_string(),
        toc: false,
        ..options_for(
            base,
            &BatchNote {
                title: title.to_string(),
                rel_path: PathBuf::from("Contents.md"),
                markdown: String::new(),
                base_dir: None,
            },
        )
    };
    let toc_measure = crate::pdf_export::export_markdown_to_pdf(
        &toc_markdown(title, &measure_entries),
        &toc_opts,
    )?;
    let toc_pages = page_count(&toc_measure)?.max(1);
    let mut start = toc_pages + 1;
    let mut entries: Vec<(String, usize)> = Vec::new();
    for (name, _, pages) in &exported {
        entries.push((name.clone(), start));
        start += pages;
    }
    let toc_bytes =
        crate::pdf_export::export_markdown_to_pdf(&toc_markdown(title, &entries), &toc_opts)?;
    report.pages = toc_pages + exported.iter().map(|(_, _, pages)| pages).sum::<usize>();
    let mut parts: Vec<(String, Vec<u8>)> = vec![("Contents".to_string(), toc_bytes)];
    parts.extend(exported.into_iter().map(|(name, bytes, _)| (name, bytes)));
    let merged = merge_pdfs(&parts)?;
    let merged = match &base.security {
        Some(sec) if sec.enabled => crate::pdf_security::encrypt_pdf(merged, sec)?,
        _ => merged,
    };
    Ok((merged, report))
}

/// Separate-files core: one PDF per note under `dir`, mirroring the
/// vault-relative folders. Existing files are overwritten (the user
/// picked the folder for exactly this).
pub(crate) fn export_separate(
    notes: &[BatchNote],
    dir: &Path,
    base: &PdfExportOptions,
) -> BatchReport {
    let mut report = BatchReport::default();
    for note in notes {
        let mut rel = note.rel_path.clone();
        rel.set_extension("pdf");
        let target = dir.join(&rel);
        let result =
            crate::pdf_export::export_markdown_to_pdf(&note.markdown, &options_for(base, note))
                .and_then(|bytes| match &base.security {
                    Some(sec) if sec.enabled => crate::pdf_security::encrypt_pdf(bytes, sec),
                    _ => Ok(bytes),
                })
                .and_then(|bytes| {
                    let pages = page_count(&bytes).unwrap_or(1);
                    if let Some(parent) = target.parent() {
                        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                    }
                    crate::save::atomic_write_bytes(&target, &bytes).map_err(|e| e.to_string())?;
                    Ok(pages)
                });
        match result {
            Ok(pages) => {
                report.pages += pages;
                report.written.push(target);
            }
            Err(error) => report.failures.push(format!("{}: {error}", note.title)),
        }
    }
    report
}

/// Snapshot the dialog's current settings as export options.
pub(crate) fn dialog_options(state: &PdfExportState, cx: &Context<NotesApp>) -> PdfExportOptions {
    let parse = |field: &gpui::Entity<ui::input::TextField>, default: f32| {
        field
            .read(cx)
            .content()
            .trim()
            .parse::<f32>()
            .unwrap_or(default)
    };
    PdfExportOptions {
        theme: state.theme,
        page_size: state.page_size,
        orientation: state.orientation,
        align: state.align,
        toc: state.toc,
        body_font: state.body_font.clone(),
        code_font: state.code_font.clone(),
        title: state.title.read(cx).content().to_string(),
        author: state.author.read(cx).content().to_string(),
        subject: state.subject.read(cx).content().to_string(),
        font_size: parse(&state.font_size, 11.0),
        line_height: parse(&state.line_height, 1.5),
        margins_mm: (
            parse(&state.margin_top, 22.6),
            parse(&state.margin_right, 22.6),
            parse(&state.margin_bottom, 22.6),
            parse(&state.margin_left, 22.6),
        ),
        base_dir: None,
        florilegium: Some(state.florilegium.clone()),
        watermark: Some(state.watermark.clone()),
        page_numbers: Some(state.page_numbers.clone()),
        background: Some(state.background.clone()),
        security: Some({
            let mut sec = state.security.clone();
            sec.user_password = state.security_user.read(cx).content().to_string();
            sec.owner_password = state.security_owner.read(cx).content().to_string();
            sec
        }),
    }
}

/// Run the batch/book export from the dialog: pick a destination,
/// export in the background, report in the dialog status line.
pub(crate) fn run_batch(app: &mut NotesApp, cx: &mut Context<NotesApp>) {
    let state = app.pdf_export_state();
    let scope = state.batch.scope;
    let mode = state.batch.mode;
    let base = dialog_options(state, cx);
    if let Some(sec) = &base.security
        && let Err(err) = sec.validate(&state.security_confirm.read(cx).content())
    {
        let st = app.pdf_export_state_mut();
        st.error = Some(err);
        st.tab = crate::pdf_export::PdfTab::Security;
        cx.notify();
        return;
    }
    let notes = app.pdf_batch_notes(scope);
    if notes.is_empty() {
        let st = app.pdf_export_state_mut();
        st.error = Some(match scope {
            BatchScope::Folder => {
                "No notes in the current folder (open a note there first).".to_string()
            }
            BatchScope::Vault => "No notes in this vault to export.".to_string(),
        });
        cx.notify();
        return;
    }
    let book_title = if base.title.trim().is_empty() {
        {
            let name = app.vault_name().trim().to_string();
            if name.is_empty() {
                "Vault".to_string()
            } else {
                name
            }
        }
    } else {
        base.title.clone()
    };
    let vault_dir = app
        .vault_path()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let st = app.pdf_export_state_mut();
    st.exporting = true;
    st.progress = 5;
    st.progress_label = "Preparing…".to_string();
    st.error = None;
    st.status = None;
    cx.notify();

    match mode {
        BatchMode::Book => {
            // In-app destination: the book lands in the vault
            // root under a free name — no OS dialog (MD 2026-12-23).
            let suggested = format!("{}.pdf", sanitize_book_name(&book_title));
            let path =
                crate::explorer_ops::unique_save_path(&vault_dir, &suggested, |p| p.exists());
            cx.spawn(async move |this, cx| {
                this.update(cx, |this, cx| {
                    let st = this.pdf_export_state_mut();
                    st.progress = 20;
                    st.progress_label = format!("Exporting {} notes into a book…", notes.len());
                    cx.notify();
                })
                .ok();
                let job = cx.background_executor().spawn(async move {
                    build_book(&book_title, &notes, &base).and_then(|(bytes, mut report)| {
                        crate::save::atomic_write_bytes(&path, &bytes)
                            .map_err(|e| e.to_string())?;
                        report.written.push(path);
                        Ok(report)
                    })
                });
                let result = job.await;
                this.update(cx, |this, cx| finish(this, Some(result), cx))
                    .ok();
            })
            .detach();
        }
        BatchMode::Separate => {
            // In-app destination: a fresh "PDF export" folder in
            // the vault — no OS folder picker.
            let dir =
                crate::explorer_ops::unique_save_path(&vault_dir, "PDF export", |p| p.exists());
            cx.spawn(async move |this, cx| {
                this.update(cx, |this, cx| {
                    let st = this.pdf_export_state_mut();
                    st.progress = 20;
                    st.progress_label = format!("Exporting {} notes…", notes.len());
                    cx.notify();
                })
                .ok();
                let job = cx
                    .background_executor()
                    .spawn(async move { export_separate(&notes, &dir, &base) });
                let report = job.await;
                let result = if report.written.is_empty() {
                    Err(report.summary())
                } else {
                    Ok(report)
                };
                this.update(cx, |this, cx| finish(this, Some(result), cx))
                    .ok();
            })
            .detach();
        }
    }
}

fn finish(
    app: &mut NotesApp,
    result: Option<Result<BatchReport, String>>,
    cx: &mut Context<NotesApp>,
) {
    let st = app.pdf_export_state_mut();
    st.exporting = false;
    st.progress = 0;
    st.progress_label.clear();
    match result {
        None => {
            st.status = Some("Batch export cancelled.".to_string());
        }
        Some(Ok(report)) => {
            st.error = None;
            st.status = Some(report.summary());
        }
        Some(Err(error)) => {
            st.status = None;
            st.error = Some(error);
        }
    }
    cx.notify();
    crate::pdf_export::release_export_memory("PDF batch export");
}

fn sanitize_book_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').to_string();
    if cleaned.is_empty() {
        "Book".to_string()
    } else {
        cleaned
    }
}

fn chip(theme: &Theme, label: &str, active: bool) -> gpui::Div {
    let (bg, border, text) = if active {
        (theme.accent, theme.accent, gpui::white())
    } else {
        (theme.surface, theme.border, theme.text_muted)
    };
    gpui::div()
        .px(px(theme::layout::space_10()))
        .py(px(theme::layout::space_5()))
        .rounded(px(theme::corner::radius(7.0)))
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_size(crate::ui_tokens::TEXT_SMALL)
        .text_color(text)
        .cursor_pointer()
        .child(label.to_string())
}

fn section(theme: &Theme, title: &str) -> gpui::Div {
    gpui::div()
        .text_size(crate::ui_tokens::TEXT_LABEL)
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.text_faint)
        .child(title.to_uppercase())
}

/// Preset chips (shared by the Style and Batch tabs).
pub(crate) fn preset_row(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let active = app.pdf_export_state().batch.preset;
    let mut row = stack::row().gap(px(theme::layout::space_6())).flex_wrap();
    for preset in Preset::ALL {
        row = row.child(
            chip(theme, preset.label(), active == Some(preset))
                .id(SharedString::from(format!("pdf-preset-{}", preset.label())))
                .on_click(cx.listener(move |this, _, _, cx| {
                    apply_preset(this.pdf_export_state_mut(), preset, cx);
                    this.persist_state(cx);
                    cx.notify();
                })),
        );
    }
    stack::column()
        .gap(px(theme::layout::space_6()))
        .child(section(theme, "Template preset"))
        .child(row)
        .child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_muted)
                .child(
                    active
                        .map(|preset| preset.description())
                        .unwrap_or("One click sets theme, page, fonts and margins."),
                ),
        )
        .into_any_element()
}

/// The Batch / Book tab content.
pub(crate) fn render_batch_tab(
    app: &NotesApp,
    theme: &Theme,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let state = app.pdf_export_state();
    let scope = state.batch.scope;
    let mode = state.batch.mode;
    let folder_notes = app.pdf_batch_notes(BatchScope::Folder).len();
    let vault_notes = app.pdf_batch_notes(BatchScope::Vault).len();

    let mut scope_row = stack::row().gap(px(theme::layout::space_6())).flex_wrap();
    for candidate in [BatchScope::Folder, BatchScope::Vault] {
        let count = match candidate {
            BatchScope::Folder => folder_notes,
            BatchScope::Vault => vault_notes,
        };
        scope_row = scope_row.child(
            chip(
                theme,
                &format!("{} ({count})", candidate.label()),
                scope == candidate,
            )
            .id(SharedString::from(format!(
                "pdf-batch-scope-{}",
                candidate.label()
            )))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.pdf_export_state_mut().batch.scope = candidate;
                this.persist_state(cx);
                cx.notify();
            })),
        );
    }
    let mut mode_row = stack::row().gap(px(theme::layout::space_6())).flex_wrap();
    for candidate in [BatchMode::Separate, BatchMode::Book] {
        mode_row = mode_row.child(
            chip(theme, candidate.label(), mode == candidate)
                .id(SharedString::from(format!(
                    "pdf-batch-mode-{}",
                    candidate.label()
                )))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pdf_export_state_mut().batch.mode = candidate;
                    this.persist_state(cx);
                    cx.notify();
                })),
        );
    }

    let preview: Vec<String> = app
        .pdf_batch_notes(scope)
        .iter()
        .take(12)
        .map(|note| note.rel_path.display().to_string())
        .collect();
    let total = match scope {
        BatchScope::Folder => folder_notes,
        BatchScope::Vault => vault_notes,
    };
    let mut list = stack::column().gap(px(theme::layout::space_2()));
    for path in &preview {
        list = list.child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(path.clone()),
        );
    }
    if total > preview.len() {
        list = list.child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_faint)
                .child(format!("… and {} more", total - preview.len())),
        );
    }
    if total == 0 {
        list = list.child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child("No notes in this scope yet."),
        );
    }

    stack::column()
        .gap(px(theme::layout::space_14()))
        .child(preset_row(app, theme, cx))
        .child(
            stack::column()
                .gap(px(theme::layout::space_6()))
                .child(section(theme, "Scope"))
                .child(scope_row)
                .child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_LABEL)
                        .text_color(theme.text_muted)
                        .child("Current folder includes its subfolders."),
                ),
        )
        .child(
            stack::column()
                .gap(px(theme::layout::space_6()))
                .child(section(theme, "Output"))
                .child(mode_row)
                .child(gpui::div().text_size(crate::ui_tokens::TEXT_LABEL).text_color(theme.text_muted).child(
                    match mode {
                        BatchMode::Separate => {
                            "One PDF per note in a folder you pick; vault folders are mirrored."
                        }
                        BatchMode::Book => {
                            "One combined PDF: contents page with real start pages, each note on a fresh page, PDF bookmarks per note."
                        }
                    },
                )),
        )
        .child(
            stack::column()
                .gap(px(theme::layout::space_6()))
                .child(section(theme, &format!("Notes ({total})")))
                .child(list),
        )
        .into_any_element()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn note(title: &str, rel: &str, body: &str) -> BatchNote {
        BatchNote {
            title: title.to_string(),
            rel_path: PathBuf::from(rel),
            markdown: body.to_string(),
            base_dir: None,
        }
    }

    #[test]
    fn toc_markdown_lists_start_pages() {
        let toc = toc_markdown("My Vault", &[("Alpha".into(), 2), ("Beta".into(), 5)]);
        assert!(toc.contains("# My Vault"));
        assert!(toc.contains("- Alpha — page 2"));
        assert!(toc.contains("- Beta — page 5"));
    }

    #[test]
    fn merge_combines_pages_and_bookmarks() {
        let one = crate::pdf_export::export_markdown_to_pdf(
            "# One\n\nFirst part.\n",
            &PdfExportOptions::default(),
        )
        .expect("one");
        let two = crate::pdf_export::export_markdown_to_pdf(
            "# Two\n\nSecond part.\n",
            &PdfExportOptions::default(),
        )
        .expect("two");
        let merged = merge_pdfs(&[
            ("One".to_string(), one.clone()),
            ("Two".to_string(), two.clone()),
        ])
        .expect("merge");
        assert!(merged.starts_with(b"%PDF"));
        let expected = page_count(&one).expect("count") + page_count(&two).expect("count");
        assert_eq!(page_count(&merged).expect("merged count"), expected);
        let text = lopdf::Document::load_mem(&merged)
            .expect("parse merged")
            .extract_text(&[1, 2])
            .unwrap_or_default();
        assert!(text.contains("First") || text.contains("One"), "{text}");
        assert!(merge_pdfs(&[]).is_err());
    }

    #[test]
    fn build_book_has_contents_page_and_all_notes() {
        let notes = vec![
            note("Alpha", "Alpha.md", "# Alpha\n\nAlpha body text.\n"),
            note("Beta", "sub/Beta.md", "# Beta\n\nBeta body text.\n"),
        ];
        let (bytes, report) =
            build_book("Test Book", &notes, &PdfExportOptions::default()).expect("book");
        assert!(bytes.starts_with(b"%PDF"));
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        // Contents + at least one page per note.
        assert!(report.pages >= 3, "pages {}", report.pages);
        assert_eq!(page_count(&bytes).expect("count"), report.pages);
        let doc = lopdf::Document::load_mem(&bytes).expect("parse");
        let first = doc.extract_text(&[1]).unwrap_or_default();
        assert!(first.contains("Contents"), "{first}");
        assert!(first.contains("Alpha"), "{first}");
        let all = doc
            .extract_text(&(1..=report.pages as u32).collect::<Vec<_>>())
            .unwrap_or_default();
        assert!(all.contains("Alpha body"), "{all}");
        assert!(all.contains("Beta body"), "{all}");
    }

    #[test]
    fn export_separate_mirrors_folders() {
        let dir = std::env::temp_dir().join(format!("mv-pdfbatch-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let notes = vec![
            note("Alpha", "Alpha.md", "# Alpha\n\nBody.\n"),
            note("Beta", "sub/Beta.md", "# Beta\n\nBody.\n"),
        ];
        let report = export_separate(&notes, &dir, &PdfExportOptions::default());
        assert_eq!(report.written.len(), 2, "{:?}", report.failures);
        assert!(dir.join("Alpha.pdf").is_file());
        assert!(dir.join("sub/Beta.pdf").is_file());
        assert!(report.summary().contains("Exported 2 PDFs"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn preset_labels_round_trip() {
        for preset in Preset::ALL {
            assert_eq!(Preset::from_label(preset.label()), Some(preset));
        }
        assert_eq!(
            BatchScope::from_label("Whole vault"),
            Some(BatchScope::Vault)
        );
        assert_eq!(
            BatchMode::from_label("Book (combined + TOC)"),
            Some(BatchMode::Book)
        );
    }
}
