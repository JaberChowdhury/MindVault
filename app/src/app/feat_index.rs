//! Index features wiring: OCR search, related + suggested
//! wikilinks, duplicate merge. Pure logic lives in the
//! `feat-ocr` / `feat-related` / `feat-duplicates` crates; this
//! module is the thin app half — background scan, panels, writes.
//!
//! Toggle contract (builtin_plugins registry): each feature is a
//! core plugin, on by default. Off ⇒ its commands refuse (registry
//! gating), its pane/overlay closes (`close_plugin_surfaces`), and
//! no background work runs: the OCR scan is only ever started from
//! `maybe_start_ocr_scan`, which checks the switch first, and the
//! related/duplicates computations happen only while their surface
//! is painted/open.

use super::*;

use std::cell::RefCell;
use std::collections::HashSet;

pub(super) struct FeatIndexState {
    /// OCR cache + which vault it was loaded for (paint reads it).
    ocr_cache: RefCell<feat_ocr::OcrCache>,
    ocr_loaded_for: RefCell<Option<PathBuf>>,
    /// Probed once: `None` = not probed, `Some(None)` = absent.
    tesseract: RefCell<Option<Option<PathBuf>>>,
    ocr_scanning: bool,
    /// Attachment-set fingerprint last scanned (per vault).
    ocr_scanned: Option<(PathBuf, u64, usize)>,
    /// Link-suggestion rejects + vault they belong to.
    decisions: RefCell<feat_related::Decisions>,
    decisions_loaded_for: RefCell<Option<PathBuf>>,
    /// Paint caches: suggestions keyed by (fingerprint, note),
    /// OCR hits keyed by (query, cache size). Panels repaint per
    /// keystroke; neither computation may run per frame.
    suggestions_cache: RefCell<Option<(u64, usize, Vec<feat_related::Suggestion>)>>,
    ocr_hits_cache: RefCell<Option<(String, usize, Vec<feat_ocr::Hit>)>>,
    /// Duplicates overlay.
    /// OCR model download confirm armed / in flight.
    ocr_confirm_download: bool,
    ocr_downloading: bool,
    dup_open: bool,
    dup_pairs: Vec<feat_duplicates::Pair>,
    dup_selected: usize,
    dup_confirm: bool,
}

impl Default for FeatIndexState {
    fn default() -> Self {
        Self {
            ocr_cache: RefCell::new(feat_ocr::OcrCache::default()),
            ocr_loaded_for: RefCell::new(None),
            tesseract: RefCell::new(None),
            ocr_scanning: false,
            ocr_scanned: None,
            decisions: RefCell::new(feat_related::Decisions::default()),
            decisions_loaded_for: RefCell::new(None),
            suggestions_cache: RefCell::new(None),
            ocr_hits_cache: RefCell::new(None),
            ocr_confirm_download: false,
            ocr_downloading: false,
            dup_open: false,
            dup_pairs: Vec::new(),
            dup_selected: 0,
            dup_confirm: false,
        }
    }
}

/// Cap on files OCR'd per background pass; the rest queue next
/// time (v0.0.11 hotfix: 200 -> 20, the render-triggered scan is
/// a suspect in the Windows crash ~3s after vault open).
const OCR_BATCH: usize = 20;
/// Skip absurd attachments rather than hashing/OCRing them.
const OCR_MAX_BYTES: u64 = 32 * 1024 * 1024;
/// Cap on total extracted text kept per scan pass, so a vault
/// full of PDFs/images cannot spike memory (or the cache file)
/// in one pass; the rest is picked up by a later manual scan.
const OCR_MAX_EXTRACTED_BYTES: usize = 16 * 1024 * 1024;
/// Refuse to load a cache file bigger than this into memory.
const OCR_MAX_CACHE_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// Streaming twin of `feat_ocr::content_hash` (FNV-1a + length,
/// same format): hashing must not read a 32 MiB attachment whole.
fn hash_file(path: &Path) -> Option<String> {
    use std::io::Read as _;
    let mut file = std::fs::File::open(path).ok()?;
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut len: u64 = 0;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buf).ok()?;
        if read == 0 {
            break;
        }
        len += read as u64;
        for &byte in &buf[..read] {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    Some(format!("{hash:016x}-{len}"))
}

impl NotesApp {
    // ---- shared helpers ---------------------------------------------------

    fn feat_note_key(&self, note: usize) -> String {
        match self.notes.get(note).and_then(|entry| entry.path.as_deref()) {
            Some(path) => crate::search::rel_path(self.vault_path.as_deref(), path),
            None => format!(
                "untitled:{note}:{}",
                self.notes
                    .get(note)
                    .map_or("", |entry| entry.title.as_str())
            ),
        }
    }

    /// Note body for indexing: live buffer when open/dirty, else the
    /// vault index copy (never a disk read on a paint path).
    fn feat_note_body(&self, note: usize) -> String {
        let Some(entry) = self.notes.get(note) else {
            return String::new();
        };
        let live = self.open.contains_key(&note)
            || self.dirty.contains(&note)
            || entry.path.is_none()
            || !entry.source.is_empty();
        if live {
            entry.source.clone()
        } else if let Some(indexed) = entry.path.as_deref().and_then(|path| self.index.get(path)) {
            indexed.body.to_string()
        } else {
            entry.source.clone()
        }
    }

    fn feat_related_docs(&self) -> Vec<feat_related::Doc> {
        (0..self.notes.len())
            .filter(|&note| !self.path_excluded(self.notes[note].path.as_deref()))
            .map(|note| feat_related::Doc {
                key: self.feat_note_key(note),
                title: self.notes[note].title.clone(),
                aliases: self.note_aliases(note),
                body: self.feat_note_body(note),
            })
            .collect()
    }

    // ---- OCR search ---------------------------------------------------------

    fn tesseract_path(&self) -> Option<PathBuf> {
        let mut probed = self.feat_index.tesseract.borrow_mut();
        if probed.is_none() {
            let path_var = std::env::var("PATH").unwrap_or_default();
            *probed = Some(feat_ocr::find_tesseract(&path_var, |candidate| {
                candidate.is_file()
            }));
        }
        probed.clone().flatten()
    }

    /// Honest Settings line for the OCR plugin page.
    pub(crate) fn ocr_status_line(&self) -> String {
        if !self.core_plugin_enabled("ocr-search") {
            return "Off — no scanning, no OCR hits in search.".to_string();
        }
        if cfg!(windows) {
            return concat!(
                "Automatic OCR scanning is off on Windows ",
                "(v0.0.11 hotfix, pending crash investigation); ",
                "run the scan-attachments command from the ",
                "command palette to scan manually."
            )
            .to_string();
        }
        let models_dir = feat_ocr::engine::cache_dir();
        let models_ready = feat_ocr::engine::is_installed(&models_dir);
        match feat_ocr::choose_engine(self.tesseract_path().is_some(), models_ready) {
            feat_ocr::EngineChoice::Tesseract => format!(
                "tesseract found ({}). Image attachments are OCR'd in the \
                 background and cached by content hash in \
                 .mindvault/{}; PDFs contribute their embedded text \
                 layer, and scanned PDFs with no text layer are not \
                 OCR'd (no page rendering).",
                self.tesseract_path()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default(),
                feat_ocr::CACHE_FILE
            ),
            feat_ocr::EngineChoice::BuiltIn => format!(
                "Built-in OCR engine ready (models in {}). Image \
                 attachments are OCR'd locally in the background and \
                 cached by content hash in .mindvault/{}; PDFs \
                 contribute their embedded text layer. The built-in \
                 model reads Latin script; install tesseract for \
                 other languages.",
                models_dir.display(),
                feat_ocr::CACHE_FILE
            ),
            feat_ocr::EngineChoice::None => feat_ocr::INSTALL_HINT.to_string(),
        }
    }

    pub(crate) fn ocr_models_ready(&self) -> bool {
        feat_ocr::engine::is_installed(&feat_ocr::engine::cache_dir())
    }

    pub(crate) fn ocr_download_label(&self) -> String {
        let dir = feat_ocr::engine::cache_dir();
        if self.feat_index.ocr_downloading {
            "Downloading OCR models…".to_string()
        } else if self.ocr_models_ready() {
            "Delete OCR models".to_string()
        } else if self.feat_index.ocr_confirm_download {
            format!(
                "Download OCR models ({})",
                feat_ocr::engine::human_size(feat_ocr::engine::download_size(&dir))
            )
        } else {
            "Download OCR models…".to_string()
        }
    }

    /// Two-step confirm, then one-time model download (curl,
    /// SHA-256 verified by feat-ocr) — the voice-model pattern.
    /// Clicking again when installed deletes the models.
    pub(crate) fn download_ocr_models(&mut self, cx: &mut Context<Self>) {
        let dir = feat_ocr::engine::cache_dir();
        if self.ocr_models_ready() {
            match feat_ocr::engine::remove_models(&dir) {
                Ok(()) => self.show_notice("OCR models deleted", cx),
                Err(message) => self.show_notice(message, cx),
            }
            cx.notify();
            return;
        }
        if self.feat_index.ocr_downloading {
            return;
        }
        if !self.feat_index.ocr_confirm_download {
            self.feat_index.ocr_confirm_download = true;
            self.show_notice(
                format!(
                    "Download the built-in OCR models ({}, one time, runs locally)? Click again to confirm.",
                    feat_ocr::engine::human_size(feat_ocr::engine::download_size(&dir))
                ),
                cx,
            );
            cx.notify();
            return;
        }
        self.feat_index.ocr_confirm_download = false;
        self.feat_index.ocr_downloading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    std::fs::create_dir_all(&dir)
                        .map_err(|e| format!("create {}: {e}", dir.display()))?;
                    for manifest in feat_ocr::engine::MODELS {
                        if feat_ocr::engine::installed_path(&dir, &manifest).is_file() {
                            continue;
                        }
                        let part = dir.join(format!("{}.part", manifest.file_name));
                        let status = crate::platform::hidden_command("curl")
                            .args(["-fL", "--output"])
                            .arg(&part)
                            .arg(manifest.url)
                            .status()
                            .map_err(|e| format!("could not run curl: {e}"))?;
                        if !status.success() {
                            let _ = std::fs::remove_file(&part);
                            return Err(format!(
                                "{} download failed (curl {status})",
                                manifest.name
                            ));
                        }
                        feat_ocr::engine::install_download(&dir, &manifest, &part)?;
                    }
                    Ok::<(), String>(())
                })
                .await;
            this.update(cx, |this, cx| {
                this.feat_index.ocr_downloading = false;
                match result {
                    Ok(()) => {
                        this.show_notice("OCR models downloaded — built-in OCR is ready", cx);
                        this.feat_index.ocr_scanned = None;
                        this.maybe_start_ocr_scan(cx, true);
                    }
                    Err(message) => this.show_notice(format!("OCR download failed: {message}"), cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn load_ocr_cache(&self) {
        if *self.feat_index.ocr_loaded_for.borrow() == self.vault_path {
            return;
        }
        let cache = match self.vault_path.as_deref() {
            Some(vault) => {
                let path = vault.join(".mindvault").join(feat_ocr::CACHE_FILE);
                match std::fs::metadata(&path) {
                    Ok(meta) if meta.len() > OCR_MAX_CACHE_FILE_BYTES => {
                        crate::diagnostics::warn(
                            "ocr cache too large, ignoring",
                            &format!("{} bytes", meta.len()),
                        );
                        feat_ocr::OcrCache::default()
                    }
                    _ => std::fs::read_to_string(&path)
                        .map(|raw| feat_ocr::OcrCache::from_json(&raw))
                        .unwrap_or_default(),
                }
            }
            None => feat_ocr::OcrCache::default(),
        };
        *self.feat_index.ocr_cache.borrow_mut() = cache;
        *self.feat_index.ocr_loaded_for.borrow_mut() = self.vault_path.clone();
    }

    /// Start the background attachment scan when OCR search is on
    /// and the attachment set changed since the last pass. Called
    /// from render (cheap fingerprint check) and the scan command;
    /// a no-op when the plugin is off — zero cost, no process.
    pub(super) fn maybe_start_ocr_scan(&mut self, cx: &mut Context<Self>, force: bool) {
        // Screenshot runs seed in-memory vaults over a restored
        // real one; never scan/write cache from a shot.
        static SHOT_RUN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *SHOT_RUN.get_or_init(|| {
            std::env::vars_os().any(|(key, _)| key.to_string_lossy().starts_with("SHOT_"))
        }) {
            return;
        }
        if crate::diagnostics::safe_mode() {
            return;
        }
        // v0.0.11 hotfix: no automatic (render-triggered) OCR
        // scan on Windows until the ~3s-after-vault-open crash
        // is proven elsewhere. The manual scan command passes
        // force=true and still works.
        if cfg!(windows) && !force {
            static LOGGED: std::sync::Once = std::sync::Once::new();
            LOGGED.call_once(|| {
                crate::diagnostics::info(
                    "ocr auto-scan skipped on Windows (hotfix); manual scan still available",
                );
            });
            return;
        }
        if !self.core_plugin_enabled("ocr-search") || self.feat_index.ocr_scanning {
            return;
        }
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        // Cheap per-frame gate: same vault + same attachment count
        // as the last pass means no fingerprint walk at all. A
        // same-count rename is picked up by the scan command.
        if !force
            && self
                .feat_index
                .ocr_scanned
                .as_ref()
                .is_some_and(|(scanned_vault, _, len)| {
                    scanned_vault == &vault && *len == self.attachments.len()
                })
        {
            return;
        }
        let mut fingerprint = self.attachments.len() as u64;
        for attachment in &self.attachments {
            fingerprint = fingerprint
                .wrapping_mul(0x0000_0100_0000_01b3)
                .wrapping_add(crate::watcher::content_hash(
                    attachment.path.as_os_str().as_encoded_bytes(),
                ));
        }
        if !force
            && self.feat_index.ocr_scanned.as_ref()
                == Some(&(vault.clone(), fingerprint, self.attachments.len()))
        {
            return;
        }
        self.feat_index.ocr_scanned = Some((vault.clone(), fingerprint, self.attachments.len()));
        self.load_ocr_cache();
        let tesseract = self.tesseract_path();
        let attachments: Vec<PathBuf> = self
            .attachments
            .iter()
            .filter(|attachment| {
                (feat_ocr::is_ocr_image(&attachment.path) || feat_ocr::is_pdf(&attachment.path))
                    && !self.path_excluded(Some(&attachment.path))
            })
            .map(|attachment| attachment.path.clone())
            .collect();
        if attachments.is_empty() {
            return;
        }
        // Move (never clone) the cache into the scan: cloning
        // duplicated every cached text on each pass. Search
        // hits are empty while a scan runs; the cache is
        // restored on completion, and the on-disk copy covers
        // a vault switch mid-scan (load_ocr_cache re-reads).
        let mut cached = std::mem::take(&mut *self.feat_index.ocr_cache.borrow_mut());
        self.feat_index.ocr_scanning = true;
        crate::diagnostics::info(&format!(
            "ocr scan start: {} attachment(s), force={force}, tesseract={}",
            attachments.len(),
            tesseract.is_some()
        ));
        cx.spawn(async move |this, cx| {
            let vault_bg = vault.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let started = std::time::Instant::now();
                    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        scan_attachments(&vault_bg, &attachments, tesseract.as_deref(), &mut cached)
                    }));
                    let (added, extracted) = match outcome {
                        Ok(stats) => stats,
                        Err(_) => {
                            crate::diagnostics::error(
                                "ocr scan panicked; cache kept, scan aborted",
                                &"catch_unwind",
                            );
                            (0, 0)
                        }
                    };
                    crate::diagnostics::info(&format!(
                        "ocr scan finish: added={added} extracted={extracted}B entries={} in {:?}",
                        cached.entries.len(),
                        started.elapsed()
                    ));
                    (cached, added)
                })
                .await;
            this.update(cx, |this, cx| {
                this.feat_index.ocr_scanning = false;
                if this.vault_path.as_deref() == Some(vault.as_path()) {
                    let (cache, added) = result;
                    *this.feat_index.ocr_cache.borrow_mut() = cache;
                    if added > 0 {
                        this.show_notice(
                            format!("OCR search: indexed text from {added} attachment(s)"),
                            cx,
                        );
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn scan_ocr_command(&mut self, cx: &mut Context<Self>) {
        if crate::diagnostics::safe_mode() {
            self.show_notice("OCR scan is disabled in safe mode", cx);
            return;
        }
        if self.tesseract_path().is_none() && !self.ocr_models_ready() {
            self.show_notice(feat_ocr::INSTALL_HINT, cx);
        }
        self.maybe_start_ocr_scan(cx, true);
        if self.feat_index.ocr_scanning {
            self.show_notice("Scanning attachments for OCR search…", cx);
        }
    }

    /// OCR hits for the search panel: snippet rows under the note
    /// results, click opens the image/PDF. Empty when the plugin is
    /// off or nothing is cached — the panel is unchanged then.
    pub(super) fn ocr_search_section(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.core_plugin_enabled("ocr-search") || self.filter.trim().is_empty() {
            return None;
        }
        self.load_ocr_cache();
        let query = self.filter.trim().to_string();
        let cache_len = self.feat_index.ocr_cache.borrow().entries.len();
        let cached_hits = match &*self.feat_index.ocr_hits_cache.borrow() {
            Some((cached_query, cached_len, hits))
                if *cached_query == query && *cached_len == cache_len =>
            {
                Some(hits.clone())
            }
            _ => None,
        };
        let hits = match cached_hits {
            Some(hits) => hits,
            None => {
                let hits = self.feat_index.ocr_cache.borrow().search(&query, 20);
                *self.feat_index.ocr_hits_cache.borrow_mut() =
                    Some((query, cache_len, hits.clone()));
                hits
            }
        };
        if hits.is_empty() {
            return None;
        }
        let vault = self.vault_path.clone()?;
        let mut column = stack::column()
            .gap(px(theme::layout::space_1()))
            .pt(px(theme::layout::space_8()))
            .child(
                shell::text(
                    TextStyle::Caption2,
                    theme.text_faint,
                    format!("In attachments (OCR / PDF text) · {}", hits.len()),
                )
                .px(px(theme::layout::space_8())),
            );
        for (row, hit) in hits.into_iter().enumerate() {
            let path = vault.join(&hit.path);
            let name = hit.path.rsplit('/').next().unwrap_or(&hit.path).to_string();
            let kind = match hit.source {
                feat_ocr::Source::Ocr => "OCR",
                feat_ocr::Source::PdfText => "PDF text",
            };
            column = column.child(
                shell::item(theme, ("ocr-hit", row))
                    .flex_col()
                    .items_start()
                    .gap(px(theme::layout::space_2()))
                    .px(px(theme::layout::space_8()))
                    .py(px(theme::layout::space_6()))
                    .child(
                        stack::row()
                            .gap(px(theme::layout::space_6()))
                            .items_center()
                            .min_w_0()
                            .child(
                                theme
                                    .icon(glyph::FileImage)
                                    .size(crate::ui_tokens::icon_13())
                                    .flex_none()
                                    .text_color(theme.text_faint),
                            )
                            .child(shell::line(theme, name))
                            .child(
                                shell::text(TextStyle::Caption2, theme.accent, kind.to_string())
                                    .flex_none(),
                            ),
                    )
                    .child(
                        gpui::div()
                            .w_full()
                            .pl(px(theme::layout::space_19()))
                            .child(shell::text(
                                TextStyle::Caption,
                                theme.text_muted,
                                hit.snippet,
                            )),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(index) = this.attachments.iter().position(|a| a.path == path) {
                            this.open_attachment(index, cx);
                        } else if feat_ocr::is_pdf(&path) {
                            this.open_pdf_viewer(path.clone(), 0, cx);
                        }
                    })),
            );
        }
        Some(column.into_any_element())
    }

    // ---- related + suggested wikilinks -------------------------------------

    fn load_decisions(&self) {
        if *self.feat_index.decisions_loaded_for.borrow() == self.vault_path {
            return;
        }
        let decisions = match self.vault_path.as_deref() {
            Some(vault) => {
                std::fs::read_to_string(vault.join(".mindvault").join("link-suggestions.json"))
                    .map(|raw| feat_related::Decisions::from_json(&raw))
                    .unwrap_or_default()
            }
            None => feat_related::Decisions::default(),
        };
        *self.feat_index.decisions.borrow_mut() = decisions;
        *self.feat_index.decisions_loaded_for.borrow_mut() = self.vault_path.clone();
    }

    fn save_decisions(&self) {
        if let Some(vault) = self.vault_path.as_deref() {
            let dir = vault.join(".mindvault");
            if std::fs::create_dir_all(&dir).is_ok() {
                let _ = crate::save::atomic_write(
                    &dir.join("link-suggestions.json"),
                    &self.feat_index.decisions.borrow().to_json(),
                );
            }
        }
    }

    /// Suggested-wikilinks section appended to the Related panel.
    /// Mentions are only offered; accept inserts the link as an
    /// ordinary edit, reject persists. Never auto-edits.
    pub(super) fn link_suggestions_section(
        &self,
        note: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !self.core_plugin_enabled("related-notes") {
            return gpui::div().into_any_element();
        }
        self.load_decisions();
        // Fingerprint like related_data: index revision covers
        // saved notes/aliases, live buffers hash in directly.
        let mut fingerprint = self.index.revision();
        for (at, entry) in self.notes.iter().enumerate() {
            fingerprint = fingerprint
                .wrapping_mul(0x0000_0100_0000_01b3)
                .wrapping_add(crate::watcher::content_hash(entry.title.as_bytes()));
            if self.open.contains_key(&at) || self.dirty.contains(&at) || entry.path.is_none() {
                fingerprint =
                    fingerprint.wrapping_add(crate::watcher::content_hash(entry.source.as_bytes()));
            }
        }
        fingerprint =
            fingerprint.wrapping_add(self.feat_index.decisions.borrow().rejected.len() as u64);
        let cached_rows = match &*self.feat_index.suggestions_cache.borrow() {
            Some((cached_fp, cached_note, rows))
                if *cached_fp == fingerprint && *cached_note == note =>
            {
                Some(rows.clone())
            }
            _ => None,
        };
        let suggestions = match cached_rows {
            Some(rows) => rows,
            None => {
                let docs = self.feat_related_docs();
                let Some(source) = docs.iter().find(|doc| doc.key == self.feat_note_key(note))
                else {
                    return gpui::div().into_any_element();
                };
                let rows = feat_related::suggestions(
                    source,
                    &docs,
                    &self.feat_index.decisions.borrow(),
                    12,
                );
                *self.feat_index.suggestions_cache.borrow_mut() =
                    Some((fingerprint, note, rows.clone()));
                rows
            }
        };
        let mut column = stack::column()
            .gap(px(theme::layout::space_1()))
            .pt(px(theme::layout::space_10()))
            .child(
                stack::row()
                    .items_center()
                    .gap(px(theme::layout::space_6()))
                    .px(px(theme::layout::space_6()))
                    .pb(px(theme::layout::space_2()))
                    .child(
                        theme
                            .icon(glyph::Link2)
                            .size(crate::ui_tokens::icon_14())
                            .text_color(theme.accent),
                    )
                    .child(shell::text(
                        TextStyle::Callout,
                        theme.text,
                        "Suggested links".to_string(),
                    ))
                    .child(shell::text(
                        TextStyle::Caption,
                        theme.text_faint,
                        format!("{}", suggestions.len()),
                    )),
            );
        if suggestions.is_empty() {
            return column
                .child(shell::hint(
                    theme,
                    "No unlinked mentions of other notes here. Suggestions \
                     are only ever offered — nothing is linked for you.",
                ))
                .into_any_element();
        }
        for (row, suggestion) in suggestions.into_iter().enumerate() {
            let accept = suggestion.clone();
            let reject = suggestion.clone();
            column = column.child(
                stack::row()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap(px(theme::layout::space_4()))
                    .pl(px(theme::layout::space_6()))
                    .pr(px(theme::layout::space_6()))
                    .py(px(theme::layout::space_3()))
                    .child(
                        stack::column()
                            .flex_1()
                            .min_w_0()
                            .gap(px(theme::layout::space_1()))
                            .child(shell::line(theme, format!("“{}”", suggestion.mention)))
                            .child(
                                shell::text(
                                    TextStyle::Caption,
                                    theme.text_muted,
                                    format!("→ [[{}]]", suggestion.target_title),
                                )
                                .truncate(),
                            ),
                    )
                    .child(
                        theme
                            .button("Link", ButtonStyle::Secondary, None)
                            .id(("suggestion-accept", row))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.accept_link_suggestion(note, &accept, cx)
                            })),
                    )
                    .child(
                        theme
                            .button("Dismiss", ButtonStyle::Ghost, None)
                            .id(("suggestion-reject", row))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.load_decisions();
                                this.feat_index.decisions.borrow_mut().reject(&reject);
                                this.save_decisions();
                                cx.notify();
                            })),
                    ),
            );
        }
        column.into_any_element()
    }

    fn accept_link_suggestion(
        &mut self,
        note: usize,
        suggestion: &feat_related::Suggestion,
        cx: &mut Context<Self>,
    ) {
        self.commit(note, cx);
        self.ensure_loaded(note);
        let Some(body) = self.notes.get(note).map(|entry| entry.source.clone()) else {
            return;
        };
        match feat_related::apply_suggestion(&body, suggestion) {
            Some(new_body) => {
                self.notes[note].source = new_body.clone();
                self.reload_open_document(note, &new_body, cx);
                self.on_note_edited(note, cx);
                self.show_notice(
                    format!(
                        "Linked “{}” to [[{}]]",
                        suggestion.mention, suggestion.target_title
                    ),
                    cx,
                );
            }
            None => self.show_notice(
                "That mention changed since the list was built; nothing was edited.",
                cx,
            ),
        }
        cx.notify();
    }

    // ---- duplicate merge ------------------------------------------------------

    pub(super) fn open_duplicates(&mut self, cx: &mut Context<Self>) {
        let docs: Vec<feat_duplicates::Doc> = self
            .feat_related_docs()
            .into_iter()
            .map(|doc| feat_duplicates::Doc {
                key: doc.key,
                title: doc.title,
                body: doc.body,
            })
            .collect();
        self.feat_index.dup_pairs = feat_duplicates::find_pairs(&docs, 0.5, 100);
        self.feat_index.dup_selected = 0;
        self.feat_index.dup_confirm = false;
        self.feat_index.dup_open = true;
        cx.notify();
    }

    pub(super) fn close_duplicates(&mut self, cx: &mut Context<Self>) {
        self.feat_index.dup_open = false;
        self.feat_index.dup_confirm = false;
        cx.notify();
    }

    pub(super) fn duplicates_open(&self) -> bool {
        self.feat_index.dup_open && self.core_plugin_enabled("duplicate-merge")
    }

    fn note_index_for_key(&self, key: &str) -> Option<usize> {
        (0..self.notes.len()).find(|&note| self.feat_note_key(note) == key)
    }

    /// Apply the confirmed merge: undo manifest first, then
    /// survivor + link rewrites, loser to the OS trash.
    fn apply_duplicate_merge(&mut self, cx: &mut Context<Self>) {
        let Some(pair) = self
            .feat_index
            .dup_pairs
            .get(self.feat_index.dup_selected)
            .cloned()
        else {
            return;
        };
        let (Some(survivor), Some(loser)) = (
            self.note_index_for_key(&pair.a_key),
            self.note_index_for_key(&pair.b_key),
        ) else {
            self.show_notice("One of those notes is gone; reopen duplicates.", cx);
            return;
        };
        // Real bodies from disk/live buffers, never the (possibly
        // truncated) index copy, for everything the plan touches:
        // a first plan over index bodies names the rewrite set,
        // then only those notes (plus the pair) are loaded and the
        // plan is rebuilt over their true bodies. Other notes keep
        // index bodies, so a link past the index's 1 MiB body cap
        // in an untouched note would be missed — the undo manifest
        // still covers everything that was changed.
        let index_docs: Vec<feat_duplicates::Doc> = self
            .feat_related_docs()
            .into_iter()
            .map(|doc| feat_duplicates::Doc {
                key: doc.key,
                title: doc.title,
                body: doc.body,
            })
            .collect();
        let Some(first_plan) = feat_duplicates::merge_plan(&index_docs, &pair.a_key, &pair.b_key)
        else {
            self.show_notice("Could not build a merge plan for that pair.", cx);
            return;
        };
        let mut touched: Vec<usize> = vec![survivor, loser];
        for rewrite in &first_plan.rewrites {
            if let Some(note) = self.note_index_for_key(&rewrite.key) {
                touched.push(note);
            }
        }
        for note in touched {
            self.commit(note, cx);
            self.ensure_loaded(note);
        }
        let docs: Vec<feat_duplicates::Doc> = (0..self.notes.len())
            .map(|note| feat_duplicates::Doc {
                key: self.feat_note_key(note),
                title: self.notes[note].title.clone(),
                body: if self.notes[note].source.is_empty()
                    && !self.open.contains_key(&note)
                    && !self.dirty.contains(&note)
                {
                    self.feat_note_body(note)
                } else {
                    self.notes[note].source.clone()
                },
            })
            .collect();
        let Some(plan) = feat_duplicates::merge_plan(&docs, &pair.a_key, &pair.b_key) else {
            self.show_notice("Could not build a merge plan for that pair.", cx);
            return;
        };
        // Undo manifest before anything changes.
        let Some(vault) = self.vault_path.clone() else {
            self.show_notice("Open a vault first.", cx);
            return;
        };
        let undo_dir = vault.join(".mindvault").join("merge-undo");
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        if std::fs::create_dir_all(&undo_dir).is_err()
            || crate::save::atomic_write(
                &undo_dir.join(format!("{stamp}.json")),
                &plan.undo.to_json(),
            )
            .is_err()
        {
            self.show_error(
                "Merge stopped: could not write the undo manifest",
                &"nothing was changed",
                cx,
            );
            return;
        }
        // Survivor gains the merged body (ordinary dirty edit when
        // open/unsaved, direct write otherwise — the linkify path).
        self.write_note_body(survivor, &plan.merged_body, cx);
        for rewrite in &plan.rewrites {
            if let Some(note) = self.note_index_for_key(&rewrite.key) {
                self.write_note_body(note, &rewrite.rewritten, cx);
            }
        }
        let loser_title = self.notes[loser].title.clone();
        let survivor_title = self.notes[survivor].title.clone();
        self.feat_index.dup_open = false;
        self.feat_index.dup_confirm = false;
        // Loser to the OS trash via the ordinary delete path
        // (saves first, recoverable, removes the entry).
        self.delete_note(loser, cx);
        self.show_toast(
            crate::toast::ToastKind::Success,
            format!("Merged “{loser_title}” into “{survivor_title}”"),
            Some(format!(
                "Links rewritten; “{loser_title}” is in the trash. Undo manifest: .mindvault/merge-undo/{stamp}.json"
            )),
            None,
            cx,
        );
        cx.notify();
    }

    /// Write a note body: dirty-buffer edit when open/dirty,
    /// atomic file write (frontmatter preserved) otherwise.
    fn write_note_body(&mut self, note: usize, body: &str, cx: &mut Context<Self>) {
        let dirty = self.dirty.contains(&note);
        let path = self.notes[note].path.clone();
        if dirty || path.is_none() {
            self.notes[note].source = body.to_string();
            self.reload_open_document(note, body, cx);
            self.on_note_edited(note, cx);
        } else if let Some(path) = path {
            let full = frontmatter::join(self.notes[note].frontmatter.as_deref(), body);
            if let Some(previous) = std::fs::read_to_string(&path)
                .ok()
                .filter(|old| *old != full)
            {
                self.snapshot_previous_version(&path, &previous);
            }
            match self.write_rewritten_file(&path, &full) {
                Ok(()) => {
                    self.notes[note].source = body.to_string();
                    self.index_note_content(note);
                    self.reload_open_document(note, body, cx);
                }
                Err(error) => {
                    self.show_notice(format!("Could not write {}: {error}", path.display()), cx)
                }
            }
        }
    }

    pub(super) fn render_duplicates(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let pairs = self.feat_index.dup_pairs.clone();
        let selected = self
            .feat_index
            .dup_selected
            .min(pairs.len().saturating_sub(1));
        let mut list = stack::column().gap(px(theme::layout::space_4())).w_full();
        if pairs.is_empty() {
            list = list.child(shell::hint(
                theme,
                "No near-duplicates found (≥50% shared phrasing). \
                 Same-topic notes with different wording are Related, not duplicates.",
            ));
        }
        for (row, pair) in pairs.iter().enumerate() {
            let active = row == selected;
            list = list.child(
                shell::item(theme, ("dup-pair", row))
                    .flex_col()
                    .items_start()
                    .gap(px(theme::layout::space_2()))
                    .px(px(theme::layout::space_10()))
                    .py(px(theme::layout::space_8()))
                    .when(active, |item| item.bg(theme.element_hover))
                    .child(shell::line(
                        theme,
                        format!("{} ↔ {}", pair.a_title, pair.b_title),
                    ))
                    .child(shell::text(
                        TextStyle::Caption,
                        theme.accent,
                        format!("{}% similar", (pair.similarity * 100.0).round() as i32),
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.feat_index.dup_selected = row;
                        this.feat_index.dup_confirm = false;
                        cx.notify();
                    })),
            );
        }
        // Side-by-side preview of the selected pair.
        let preview: AnyElement = match pairs.get(selected) {
            Some(pair) => {
                let body_of = |key: &str| {
                    self.note_index_for_key(key)
                        .map(|note| self.feat_note_body(note))
                        .unwrap_or_default()
                };
                let a_body = body_of(&pair.a_key);
                let b_body = body_of(&pair.b_key);
                let diff = feat_duplicates::diff_summary(&a_body, &b_body);
                let pane = |title: &str, body: &str, only: &[String]| {
                    stack::column()
                        .flex_1()
                        .min_w_0()
                        .gap(px(theme::layout::space_4()))
                        .p(px(theme::layout::space_10()))
                        .rounded(px(theme::corner::radius(8.0)))
                        .bg(theme.surface)
                        .border_1()
                        .border_color(theme.border_faint)
                        .child(shell::text(
                            TextStyle::Callout,
                            theme.text,
                            title.to_string(),
                        ))
                        .child(
                            gpui::div()
                                .h(px(theme::layout::HEIGHT_220))
                                .overflow_hidden()
                                .text_size(crate::ui_tokens::TEXT_CAPTION)
                                .text_color(theme.text_muted)
                                .child(body.lines().take(28).collect::<Vec<_>>().join("\n")),
                        )
                        .child(shell::text(
                            TextStyle::Caption2,
                            theme.text_faint,
                            format!("{} line(s) only here", only.len()),
                        ))
                };
                stack::column()
                    .flex_1()
                    .min_w_0()
                    .gap(px(theme::layout::space_8()))
                    .child(
                        stack::row()
                            .gap(px(theme::layout::space_8()))
                            .child(pane(&pair.a_title, &a_body, &diff.only_a))
                            .child(pane(&pair.b_title, &b_body, &diff.only_b)),
                    )
                    .child(shell::hint(
                        theme,
                        format!(
                            "{} shared line(s). Merging keeps “{}” (gaining the other's \
                             unique lines), rewrites links to “{}”, sends it to the \
                             trash, and writes an undo manifest first.",
                            diff.common_lines, pair.a_title, pair.b_title
                        ),
                    ))
                    .into_any_element()
            }
            None => gpui::div().flex_1().into_any_element(),
        };
        let confirm = self.feat_index.dup_confirm;
        gpui::div()
            .id("duplicates-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(theme::layout::space_64()))
            .bg(theme.scrim())
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_duplicates(cx)),
            )
            .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(
                stack::column()
                    .w(px(theme::layout::WIDTH_920))
                    .max_w(px(theme::layout::WIDTH_960))
                    .gap(px(theme::layout::space_10()))
                    .p(px(theme::layout::space_16()))
                    .rounded(px(theme::corner::radius(12.0)))
                    .bg(theme.surface_raised)
                    .border_1()
                    .border_color(theme.border_faint)
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        stack::row()
                            .w_full()
                            .items_center()
                            .gap(px(theme::layout::space_8()))
                            .child(
                                theme
                                    .icon(glyph::Copy)
                                    .size(crate::ui_tokens::icon_15())
                                    .text_color(theme.accent),
                            )
                            .child(
                                gpui::div()
                                    .flex_1()
                                    .text_size(crate::ui_tokens::TEXT_HEADLINE)
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.text)
                                    .child("Duplicate notes"),
                            )
                            .child(
                                shell::icon(
                                    theme,
                                    self.painter,
                                    "duplicates-close",
                                    glyph::X,
                                    false,
                                )
                                .id("duplicates-close")
                                .tooltip(|window, cx| Tooltip::text("Close", window, cx))
                                .on_click(cx.listener(|this, _, _, cx| this.close_duplicates(cx))),
                            ),
                    )
                    .child(
                        stack::row()
                            .gap(px(theme::layout::space_12()))
                            .items_start()
                            .child(
                                scroll::pane("duplicates-list", Axes::Vertical)
                                    .w(px(theme::layout::WIDTH_280))
                                    .h(px(theme::layout::HEIGHT_430))
                                    .flex_none()
                                    .child(list),
                            )
                            .child(preview),
                    )
                    .when(!pairs.is_empty(), |col| {
                        col.child(
                            stack::row()
                                .w_full()
                                .items_center()
                                .gap(px(theme::layout::space_8()))
                                .child(shell::spacer())
                                .when(confirm, |row| {
                                    row.child(shell::text(
                                        TextStyle::Caption,
                                        theme.danger,
                                        "Merge and trash the second note?".to_string(),
                                    ))
                                })
                                .child(
                                    theme
                                        .button("Cancel", ButtonStyle::Ghost, None)
                                        .id("duplicates-cancel")
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.close_duplicates(cx)),
                                        ),
                                )
                                .child(
                                    theme
                                        .button(
                                            if confirm { "Confirm merge" } else { "Merge…" },
                                            ButtonStyle::Prominent,
                                            None,
                                        )
                                        .id("duplicates-merge")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if this.feat_index.dup_confirm {
                                                this.apply_duplicate_merge(cx);
                                            } else {
                                                this.feat_index.dup_confirm = true;
                                                cx.notify();
                                            }
                                        })),
                                ),
                        )
                    }),
            )
            .into_any_element()
    }
}

/// Background half of the OCR scan: hash attachments, reuse the
/// cache, OCR what's new (tesseract) / extract PDF text layers,
/// persist the cache. Returns the cache + how many files gained
/// text this pass.
fn scan_attachments(
    vault: &Path,
    attachments: &[PathBuf],
    tesseract: Option<&Path>,
    cache: &mut feat_ocr::OcrCache,
) -> (usize, usize) {
    let mut queue = feat_ocr::Queue::new();
    let mut live: HashSet<String> = HashSet::new();
    for path in attachments {
        let rel = crate::search::rel_path(Some(vault), path);
        live.insert(rel);
        let Ok(meta) = std::fs::metadata(path) else {
            continue;
        };
        if !meta.is_file() || meta.len() > OCR_MAX_BYTES {
            continue;
        }
        let Some(hash) = hash_file(path) else {
            continue;
        };
        if let Some(entry) = cache.entries.get_mut(&hash) {
            entry.path = crate::search::rel_path(Some(vault), path);
            continue;
        }
        queue.push(feat_ocr::Job {
            path: path.clone(),
            hash,
        });
    }
    cache.retain_paths(&live);
    // Built-in engine, loaded once per batch when tesseract is
    // absent but the models are downloaded.
    let builtin = if tesseract.is_none() {
        feat_ocr::BuiltInEngine::load(&feat_ocr::engine::cache_dir()).ok()
    } else {
        None
    };
    let mut added = 0usize;
    let mut done = 0usize;
    let mut extracted_total = 0usize;
    while let Some(job) = queue.pop() {
        if done >= OCR_BATCH || extracted_total >= OCR_MAX_EXTRACTED_BYTES {
            break;
        }
        done += 1;
        let rel = crate::search::rel_path(Some(vault), &job.path);
        // One pathological file must not abort (or crash) the
        // whole pass: catch per job, cache an empty entry so
        // it is not retried every launch.
        let extracted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if feat_ocr::is_pdf(&job.path) {
                // Embedded text layer via the existing extractor.
                // A scanned PDF yields nothing here and is
                // honestly not OCR'd (no page rasterisation).
                Some((
                    crate::pdf_text::extract(&job.path).unwrap_or_default(),
                    feat_ocr::Source::PdfText,
                ))
            } else if let Some(engine) = &builtin {
                match engine.ocr_image(&job.path) {
                    Ok(text) => Some((text, feat_ocr::Source::Ocr)),
                    Err(_) => None,
                }
            } else if let Some(binary) = tesseract {
                let output = crate::platform::hidden_command(binary)
                    .arg(&job.path)
                    .arg("stdout")
                    .output();
                match output {
                    Ok(output) if output.status.success() => Some((
                        feat_ocr::parse_tesseract_text(&String::from_utf8_lossy(&output.stdout)),
                        feat_ocr::Source::Ocr,
                    )),
                    _ => None,
                }
            } else {
                None
            }
        }));
        let (mut text, source) = match extracted {
            Ok(Some(pair)) => pair,
            Ok(None) => continue,
            Err(_) => {
                crate::diagnostics::error(
                    "ocr extraction panicked for one attachment; caching empty",
                    &rel,
                );
                (
                    String::new(),
                    if feat_ocr::is_pdf(&job.path) {
                        feat_ocr::Source::PdfText
                    } else {
                        feat_ocr::Source::Ocr
                    },
                )
            }
        };
        // Enforce the per-pass extracted-bytes cap.
        let remaining = OCR_MAX_EXTRACTED_BYTES.saturating_sub(extracted_total);
        if text.len() > remaining {
            let mut cut = remaining;
            while cut > 0 && !text.is_char_boundary(cut) {
                cut -= 1;
            }
            text.truncate(cut);
        }
        extracted_total += text.len();
        if !text.trim().is_empty() {
            added += 1;
        }
        // Cache empties too: re-OCRing a blank image every launch
        // is the waste the hash cache exists to prevent.
        cache.insert(
            job.hash,
            feat_ocr::CachedText {
                path: rel,
                text,
                source,
            },
        );
    }
    let dir = vault.join(".mindvault");
    if std::fs::create_dir_all(&dir).is_ok() {
        let _ = crate::save::atomic_write(&dir.join(feat_ocr::CACHE_FILE), &cache.to_json());
    }
    (added, extracted_total)
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn scan_attachments_ocrs_once_and_caches_by_hash() {
        let vault =
            std::env::temp_dir().join(format!("mindvault-feat-index-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&vault);
        std::fs::create_dir_all(vault.join("attachments")).unwrap();
        let image = vault.join("attachments").join("scan.png");
        std::fs::write(&image, b"fake-png-bytes").unwrap();
        // Fake tesseract: prints fixed text like the real binary.
        let fake = vault.join("tesseract");
        std::fs::write(&fake, "#!/bin/sh\necho 'Invoice total 42'\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();

        // Streaming hash matches the crate's whole-bytes hash.
        assert_eq!(
            hash_file(&image).unwrap(),
            feat_ocr::content_hash(b"fake-png-bytes")
        );
        let mut cache = feat_ocr::OcrCache::default();
        let (added, extracted) = scan_attachments(
            &vault,
            std::slice::from_ref(&image),
            Some(&fake),
            &mut cache,
        );
        assert!(extracted > 0 && extracted <= OCR_MAX_EXTRACTED_BYTES);
        assert_eq!(added, 1);
        let hits = cache.search("invoice", 10);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, "attachments/scan.png");
        // Cache file landed where the app loads it from.
        let raw =
            std::fs::read_to_string(vault.join(".mindvault").join(feat_ocr::CACHE_FILE)).unwrap();
        assert_eq!(feat_ocr::OcrCache::from_json(&raw), cache);
        // Second pass: hash hit, nothing re-OCR'd.
        let (added, _) = scan_attachments(&vault, &[image], Some(&fake), &mut cache);
        assert_eq!(added, 0);
        let _ = std::fs::remove_dir_all(&vault);
    }
}
