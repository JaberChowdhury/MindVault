//! `NotesApp` methods: the optional web features — web clipper,
//! citation manager, share-one-note. Pure logic lives in
//! `crates/feat-clipper`, `crates/feat-citation`, `crates/feat-share`;
//! this file is the thin wiring: one modal shell, background fetches,
//! toasts. Each feature is a toggleable built-in plugin
//! (`web-clipper` / `citations` / `share-note`); command gating in
//! `run_command` refuses when off, and the URI route checks too.
//! See `docs/feat-web.md` for limits (no JS rendering, gists have no
//! expiry, bookmarklet rides `mindvault://clip` — no localhost server).

use super::*;
use crate::secrets::SecretStore as _;

pub(crate) const FEAT_WEB_CONTEXT: &str = "MindVaultFeatWeb";

gpui::actions!(mindvault_feat_web, [FeatWebConfirm, FeatWebDismiss]);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FeatWebKind {
    Clip,
    Citation,
    Share,
    LinkBucket,
}

pub(super) struct FeatWebModal {
    kind: FeatWebKind,
    field: Entity<TextField>,
    token_field: Entity<TextField>,
    status: Option<String>,
    error: Option<String>,
    busy: bool,
    /// Last gist for this vault (from `.mindvault/share.json`).
    gist_id: Option<String>,
    gist_url: Option<String>,
    token_saved: bool,
    /// Recent saved links shown under the bucket input.
    links: Vec<feat_links::LinkEntry>,
    queued: usize,
}

impl NotesApp {
    fn open_feat_web(
        &mut self,
        kind: FeatWebKind,
        seed: &str,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let (placeholder, token_placeholder) = match kind {
            FeatWebKind::Clip => ("https://example.com/article", ""),
            FeatWebKind::Citation => ("DOI, arXiv id, ISBN or URL — e.g. 10.1038/…", ""),
            FeatWebKind::Share => ("", "GitHub token (gist scope) — stored in OS keychain"),
            FeatWebKind::LinkBucket => ("Paste a link to read later — https://…", ""),
        };
        let field = cx.new(|cx| {
            TextField::new(cx)
                .with_placeholder(placeholder)
                .with_key_context(FEAT_WEB_CONTEXT)
        });
        if !seed.is_empty() {
            field.update(cx, |field, cx| field.set_content(seed.to_string(), cx));
        }
        let token_field = cx.new(|cx| {
            TextField::new(cx)
                .with_placeholder(token_placeholder)
                .with_secure(true)
                .with_key_context(FEAT_WEB_CONTEXT)
        });
        let (gist_id, gist_url) = self.load_share_state();
        let token_saved = crate::secrets::KeyringStore
            .get(crate::secrets::share_username())
            .map(|value| value.is_some())
            .unwrap_or(false);
        self.feat_web = Some(FeatWebModal {
            kind,
            field,
            token_field,
            status: None,
            error: None,
            busy: false,
            gist_id,
            gist_url,
            token_saved,
            links: self
                .vault_path
                .as_ref()
                .map(|vault| feat_links::scan_links(vault))
                .unwrap_or_default(),
            queued: self
                .vault_path
                .as_ref()
                .map(|vault| feat_links::load_queue(vault).entries.len())
                .unwrap_or(0),
        });
        if let (Some(modal), Some(window)) = (&self.feat_web, window) {
            let focus = if kind == FeatWebKind::Share {
                &modal.token_field
            } else {
                &modal.field
            };
            let handle = focus.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        }
        cx.notify();
    }

    pub(super) fn shot_open_feat_web(&mut self, kind: &str, seed: &str, cx: &mut Context<Self>) {
        let kind = match kind {
            "citation" => FeatWebKind::Citation,
            "share" => FeatWebKind::Share,
            "links" => FeatWebKind::LinkBucket,
            _ => FeatWebKind::Clip,
        };
        self.open_feat_web(kind, seed, None, cx);
    }

    pub(crate) fn open_clip_url(
        &mut self,
        seed: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_feat_web(FeatWebKind::Clip, seed, Some(window), cx);
    }

    pub(crate) fn open_link_bucket(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Two clicks: the button, then Save — seed from clipboard
        // when it already holds a URL.
        let seed = cx
            .read_from_clipboard()
            .and_then(|item| item.text().as_deref().map(str::to_string))
            .filter(|text| feat_clipper::validate_url(text.trim()).is_ok())
            .unwrap_or_default();
        self.open_feat_web(FeatWebKind::LinkBucket, seed.trim(), Some(window), cx);
        self.process_link_queue(cx);
    }

    pub(crate) fn open_link_index(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            self.show_notice("Open a vault first", cx);
            return;
        };
        match feat_links::write_index(&vault) {
            Ok(path) => self.open_path(&path, cx),
            Err(message) => self.show_notice(message, cx),
        }
    }

    pub(crate) fn open_citation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_note().is_none() {
            self.show_notice("Open a note first — the citation inserts at the caret", cx);
            return;
        }
        self.open_feat_web(FeatWebKind::Citation, "", Some(window), cx);
    }

    pub(crate) fn open_share_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_note().is_none() {
            self.show_notice("Open a note first", cx);
            return;
        }
        self.open_feat_web(FeatWebKind::Share, "", Some(window), cx);
    }

    pub(super) fn close_feat_web(&mut self, cx: &mut Context<Self>) {
        if self.feat_web.take().is_some() {
            cx.notify();
        }
    }

    fn feat_web_set(
        &mut self,
        status: Option<String>,
        error: Option<String>,
        busy: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(modal) = &mut self.feat_web {
            modal.status = status;
            modal.error = error;
            modal.busy = busy;
        }
        cx.notify();
    }

    pub(super) fn feat_web_confirm(&mut self, cx: &mut Context<Self>) {
        let Some(modal) = &self.feat_web else { return };
        if modal.busy {
            return;
        }
        match modal.kind {
            FeatWebKind::Clip => self.clip_submit(cx),
            FeatWebKind::Citation => self.citation_submit(cx),
            FeatWebKind::Share => self.share_upload(cx),
            FeatWebKind::LinkBucket => self.link_bucket_submit(cx),
        }
    }

    // ---- web clipper ----------------------------------------------------

    fn clip_submit(&mut self, cx: &mut Context<Self>) {
        let Some(modal) = &self.feat_web else { return };
        let input = modal.field.read(cx).content().to_string();
        let url = match feat_clipper::validate_url(&input) {
            Ok(url) => url,
            Err(message) => {
                self.feat_web_set(None, Some(message), false, cx);
                return;
            }
        };
        let Some(vault) = self.vault_path.clone() else {
            self.feat_web_set(None, Some("Open a vault before clipping".into()), false, cx);
            return;
        };
        let attachments = crate::attachments::effective_folder(&self.settings.attachments_folder);
        self.feat_web_set(Some(format!("Clipping {url}…")), None, true, cx);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let fetched = feat_clipper::fetch(&url, feat_clipper::MAX_PAGE_BYTES)?;
                    if !fetched.content_type.is_empty()
                        && !fetched.content_type.contains("html")
                        && !fetched.content_type.contains("text/plain")
                    {
                        return Err(format!(
                            "That URL is {} — only web pages can be clipped",
                            fetched.content_type
                        ));
                    }
                    let article = feat_clipper::extract(&fetched.final_url, &fetched.text());
                    // Images land in the attachments folder; failures
                    // keep the remote URL (never fail the clip).
                    let dir = vault.join(&attachments);
                    let downloaded = feat_clipper::download_images(&article, &dir);
                    let prefix = attachments.to_string_lossy().replace('\\', "/");
                    let rewrites = downloaded
                        .into_iter()
                        .map(|(remote, name)| {
                            let local = if prefix.is_empty() {
                                name
                            } else {
                                format!("{prefix}/{name}")
                            };
                            (remote, local)
                        })
                        .collect();
                    let clipped = chrono::Local::now().format("%Y-%m-%d").to_string();
                    let contents = feat_clipper::clip_markdown(
                        &article,
                        &fetched.final_url,
                        &clipped,
                        &rewrites,
                    );
                    Ok::<_, String>((vault, article.title, contents))
                })
                .await;
            this.update(cx, |this, cx| match result {
                Ok((vault, title, contents)) => {
                    let stem = clip_stem(&title);
                    let created = this.create_note_file(&vault, cx, |attempt| {
                        let name = if attempt == 0 {
                            stem.clone()
                        } else {
                            format!("{stem} {}", attempt + 1)
                        };
                        (name, contents.clone())
                    });
                    match created {
                        Ok((note, title)) => {
                            this.feat_web = None;
                            this.show(note, cx);
                            this.show_notice(format!("Clipped as {title}"), cx);
                        }
                        Err(message) => this.feat_web_set(None, Some(message), false, cx),
                    }
                }
                Err(message) => this.feat_web_set(None, Some(message), false, cx),
            })
            .ok();
        })
        .detach();
    }


    // ---- link bucket ------------------------------------------------------

    fn link_bucket_submit(&mut self, cx: &mut Context<Self>) {
        let Some(modal) = &self.feat_web else { return };
        let input = modal.field.read(cx).content().to_string();
        let url = match feat_clipper::validate_url(&input) {
            Ok(url) => url,
            Err(message) => {
                self.feat_web_set(None, Some(message), false, cx);
                return;
            }
        };
        let Some(vault) = self.vault_path.clone() else {
            self.feat_web_set(None, Some("Open a vault before saving links".into()), false, cx);
            return;
        };
        if let Some(existing) = feat_links::find_duplicate(&vault, &url) {
            self.feat_web = None;
            self.show_notice(format!("Already in your link bucket: {}", existing.title), cx);
            self.open_path(&existing.path, cx);
            return;
        }
        let date = chrono::Local::now().format("%Y-%m-%d").to_string();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        match feat_links::enqueue(&vault, &url, &date, now) {
            Ok(_) => {
                // Two clicks done: close now, fetch in background.
                self.feat_web = None;
                self.show_notice("Saving link to your bucket…", cx);
                self.process_link_queue(cx);
            }
            Err(message) => self.feat_web_set(None, Some(message), false, cx),
        }
    }

    /// Drain due queue entries in the background; failures keep
    /// their link-only note and retry with backoff (a timer
    /// re-arms while entries remain). Safe to call repeatedly.
    pub(crate) fn process_link_queue(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        if feat_links::load_queue(&vault).entries.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let vault_bg = vault.clone();
            let outcomes = cx
                .background_spawn(async move {
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    feat_links::process_due(&vault_bg, now)
                })
                .await;
            let remaining = feat_links::load_queue(&vault).entries.len();
            this.update(cx, |this, cx| {
                for outcome in outcomes {
                    match outcome {
                        Ok(processed) if processed.fallback => {
                            this.show_notice(
                                format!(
                                    "Link saved; fetch failed ({}), will retry automatically",
                                    processed.error.as_deref().unwrap_or("network error")
                                ),
                                cx,
                            );
                        }
                        Ok(processed) => {
                            this.show_toast(
                                crate::toast::ToastKind::Success,
                                format!("Saved to link bucket: {}", processed.title),
                                Some("In links/ — unread".into()),
                                Some(processed.path),
                                cx,
                            );
                        }
                        Err(message) => this.show_notice(message, cx),
                    }
                }
                if let Some(modal) = &mut this.feat_web
                    && modal.kind == FeatWebKind::LinkBucket
                {
                    modal.links = feat_links::scan_links(&vault);
                    modal.queued = remaining;
                }
                cx.notify();
            })
            .ok();
            if remaining > 0 {
                // Re-check after the shortest backoff; entries not
                // yet due are skipped by process_due.
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(65))
                    .await;
                this.update(cx, |this, cx| this.process_link_queue(cx)).ok();
            }
        })
        .detach();
    }

    fn link_bucket_set_status(
        &mut self,
        path: PathBuf,
        status: feat_links::Status,
        cx: &mut Context<Self>,
    ) {
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        match feat_links::update_status(&vault, &path, status) {
            Ok(()) => {
                if let Some(modal) = &mut self.feat_web {
                    modal.links = feat_links::scan_links(&vault);
                }
                cx.notify();
            }
            Err(message) => self.show_notice(message, cx),
        }
    }

    fn link_bucket_open(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.feat_web = None;
        self.open_path(&path, cx);
    }

    pub(crate) fn copy_clip_bookmarklet(&mut self, cx: &mut Context<Self>) {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
            feat_clipper::bookmarklet_js().to_string(),
        ));
        self.show_notice(
            "Bookmarklet copied — save it as a browser bookmark; clicking it clips the page via mindvault://clip",
            cx,
        );
    }

    // ---- citations --------------------------------------------------------

    fn citation_submit(&mut self, cx: &mut Context<Self>) {
        let Some(modal) = &self.feat_web else { return };
        let input = modal.field.read(cx).content().to_string();
        let identifier = match feat_citation::parse_identifier(&input) {
            Ok(identifier) => identifier,
            Err(message) => {
                self.feat_web_set(None, Some(message), false, cx);
                return;
            }
        };
        let Some(vault) = self.vault_path.clone() else {
            self.feat_web_set(None, Some("Open a vault first".into()), false, cx);
            return;
        };
        self.feat_web_set(
            Some(format!("Looking up {}…", identifier.label())),
            None,
            true,
            cx,
        );
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let reference = match &identifier {
                        feat_citation::Identifier::Url(url) => {
                            // No metadata API for bare URLs: read the
                            // page title through the SSRF-guarded
                            // clipper fetch, honestly a @misc entry.
                            let title = feat_clipper::fetch(url, feat_clipper::MAX_PAGE_BYTES)
                                .ok()
                                .map(|fetched| {
                                    feat_clipper::extract(&fetched.final_url, &fetched.text()).title
                                });
                            let year = chrono::Local::now().format("%Y").to_string().parse().ok();
                            feat_citation::reference_from_url(url, title.as_deref(), year)
                        }
                        feat_citation::Identifier::Doi(_)
                        | feat_citation::Identifier::Arxiv(_)
                        | feat_citation::Identifier::Isbn(_) => {
                            feat_citation::fetch_reference(&identifier)?
                        }
                    };
                    let bib_path = vault.join("references.bib");
                    let existing = std::fs::read_to_string(&bib_path).unwrap_or_default();
                    let (bib, citekey, added) = feat_citation::append_bib(&existing, &reference);
                    if added {
                        std::fs::write(&bib_path, &bib)
                            .map_err(|error| format!("Could not write references.bib: {error}"))?;
                    }
                    Ok::<_, String>((citekey, reference.title, added))
                })
                .await;
            this.update(cx, |this, cx| match result {
                Ok((citekey, title, added)) => {
                    this.feat_web = None;
                    let insert = format!("[@{citekey}]");
                    let len = insert.len();
                    this.insert_text_at_caret(&insert, len..len, cx);
                    this.show_notice(
                        if added {
                            format!("Cited {title} as [@{citekey}] (added to references.bib)")
                        } else {
                            format!("Already in references.bib as [@{citekey}]")
                        },
                        cx,
                    );
                }
                Err(message) => this.feat_web_set(None, Some(message), false, cx),
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn insert_reference_list(&mut self, cx: &mut Context<Self>) {
        let Some((_, source, _)) = self.active_note_export_info() else {
            self.show_notice("Open a note first", cx);
            return;
        };
        let bib = self
            .vault_path
            .as_ref()
            .map(|vault| std::fs::read_to_string(vault.join("references.bib")).unwrap_or_default())
            .unwrap_or_default();
        let list = feat_citation::reference_list(&source, &bib);
        let insert = format!("\n\n{list}");
        let len = insert.len();
        self.insert_text_at_caret(&insert, len..len, cx);
    }

    // ---- share one note -----------------------------------------------------

    fn standalone_html(&mut self, cx: &mut Context<Self>) -> Option<(String, String, usize)> {
        let (title, source, path) = self.export_snapshot(None, cx)?;
        let opts = crate::export::HtmlOptions {
            embed_images: true,
            include_title: self.settings.export_include_title,
            base_dir: path
                .as_ref()
                .and_then(|path| path.parent().map(PathBuf::from)),
            vault_root: self.vault_path.clone(),
            md_links_to_html: false,
        };
        let document = crate::export::note_to_html_document(&title, &source, &opts, None);
        let standalone = feat_share::make_standalone(&document);
        Some((title, standalone.html, standalone.removed))
    }

    fn share_copy_html(&mut self, cx: &mut Context<Self>) {
        match self.standalone_html(cx) {
            Some((_, html, removed)) => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(html));
                self.feat_web_set(
                    Some(if removed > 0 {
                        format!("Standalone HTML copied ({removed} external resource(s) removed)")
                    } else {
                        "Standalone HTML copied — no external resources".into()
                    }),
                    None,
                    false,
                    cx,
                );
            }
            None => self.feat_web_set(None, Some("Open a note first".into()), false, cx),
        }
    }

    fn share_save_token(&mut self, cx: &mut Context<Self>) {
        let Some(modal) = &self.feat_web else { return };
        let token = modal.token_field.read(cx).content().trim().to_string();
        if token.is_empty() {
            self.feat_web_set(None, Some("Paste a GitHub token first".into()), false, cx);
            return;
        }
        match crate::secrets::KeyringStore.set(crate::secrets::share_username(), &token) {
            Ok(()) => {
                if let Some(modal) = &mut self.feat_web {
                    modal.token_saved = true;
                    let field = modal.token_field.clone();
                    field.update(cx, |field, cx| field.set_content("", cx));
                }
                self.feat_web_set(
                    Some("Token saved in the OS keychain (never in the vault)".into()),
                    None,
                    false,
                    cx,
                );
            }
            Err(message) => self.feat_web_set(None, Some(message), false, cx),
        }
    }

    fn share_token(&self) -> Result<String, String> {
        crate::secrets::KeyringStore
            .get(crate::secrets::share_username())?
            .ok_or_else(|| "Save a GitHub token first (gist scope)".to_string())
    }

    fn share_upload(&mut self, cx: &mut Context<Self>) {
        let token = match self.share_token() {
            Ok(token) => token,
            Err(message) => {
                self.feat_web_set(None, Some(message), false, cx);
                return;
            }
        };
        let Some((title, html, _)) = self.standalone_html(cx) else {
            self.feat_web_set(None, Some("Open a note first".into()), false, cx);
            return;
        };
        let filename = format!("{}.html", clip_stem(&title));
        let description = format!("Shared from MindVault: {title}");
        self.feat_web_set(Some("Uploading secret gist…".into()), None, true, cx);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    feat_share::upload_gist(&token, &filename, &description, &html, false)
                })
                .await;
            this.update(cx, |this, cx| match result {
                Ok(gist) => {
                    this.save_share_state(&gist.id, &gist.html_url);
                    if let Some(modal) = &mut this.feat_web {
                        modal.gist_id = Some(gist.id);
                        modal.gist_url = Some(gist.html_url.clone());
                    }
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(gist.html_url.clone()));
                    this.feat_web_set(
                        Some(format!(
                            "Secret gist created and link copied: {} (anyone with the link can read it; gists do not expire — delete to revoke)",
                            gist.html_url
                        )),
                        None,
                        false,
                        cx,
                    );
                }
                Err(message) => this.feat_web_set(None, Some(message), false, cx),
            })
            .ok();
        })
        .detach();
    }

    fn share_copy_link(&mut self, cx: &mut Context<Self>) {
        let url = self
            .feat_web
            .as_ref()
            .and_then(|modal| modal.gist_url.clone());
        match url {
            Some(url) => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(url));
                self.show_notice("Share link copied", cx);
            }
            None => self.feat_web_set(
                None,
                Some("No gist yet — upload first, or copy the HTML".into()),
                false,
                cx,
            ),
        }
    }

    fn share_revoke(&mut self, cx: &mut Context<Self>) {
        let gist_id = self
            .feat_web
            .as_ref()
            .and_then(|modal| modal.gist_id.clone());
        let Some(gist_id) = gist_id else {
            self.feat_web_set(None, Some("No gist to revoke".into()), false, cx);
            return;
        };
        let token = match self.share_token() {
            Ok(token) => token,
            Err(message) => {
                self.feat_web_set(None, Some(message), false, cx);
                return;
            }
        };
        self.feat_web_set(Some("Deleting gist…".into()), None, true, cx);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { feat_share::delete_gist(&token, &gist_id) })
                .await;
            this.update(cx, |this, cx| match result {
                Ok(()) => {
                    this.save_share_state("", "");
                    if let Some(modal) = &mut this.feat_web {
                        modal.gist_id = None;
                        modal.gist_url = None;
                    }
                    this.feat_web_set(Some("Gist deleted — link revoked".into()), None, false, cx);
                }
                Err(message) => this.feat_web_set(None, Some(message), false, cx),
            })
            .ok();
        })
        .detach();
    }

    fn share_state_path(&self) -> Option<PathBuf> {
        self.vault_path
            .as_ref()
            .map(|vault| vault.join(".mindvault").join("share.json"))
    }

    fn load_share_state(&self) -> (Option<String>, Option<String>) {
        let Some(path) = self.share_state_path() else {
            return (None, None);
        };
        let Ok(text) = std::fs::read_to_string(path) else {
            return (None, None);
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
            return (None, None);
        };
        let get = |key: &str| {
            value
                .get(key)
                .and_then(|value| value.as_str())
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        };
        (get("gist_id"), get("html_url"))
    }

    fn save_share_state(&self, gist_id: &str, html_url: &str) {
        let Some(path) = self.share_state_path() else {
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let value = serde_json::json!({ "gist_id": gist_id, "html_url": html_url });
        let _ = std::fs::write(path, value.to_string());
    }

    // ---- render ---------------------------------------------------------------

    pub(super) fn render_feat_web(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(modal) = &self.feat_web else {
            return gpui::div().into_any_element();
        };
        let (title, blurb, primary) = match modal.kind {
            FeatWebKind::Clip => (
                "Clip URL",
                "Fetch a page and save it as a note with its source. Private/local addresses are refused; images download into attachments.",
                "Clip",
            ),
            FeatWebKind::Citation => (
                "Insert citation",
                "Look up a DOI, arXiv id, ISBN or URL, add it to references.bib and insert [@citekey] at the caret.",
                "Insert",
            ),
            FeatWebKind::LinkBucket => (
                "Save link",
                "Paste a link and hit Save — it is fetched in the background into links/ with title, description and readable text, ready to read later. Offline? It queues and retries; the link itself is never lost.",
                "Save link",
            ),
            FeatWebKind::Share => (
                "Share note",
                "One standalone HTML file, no external resources. Upload as a secret (unlisted) gist with your GitHub token, or just copy the HTML.",
                "Upload gist",
            ),
        };
        let hover = theme.element_hover;
        let close = crate::modal::close_button(theme, self.painter, "feat-web-close", "Close")
            .on_click(cx.listener(|this, _, _, cx| this.close_feat_web(cx)));
        let mut body = stack::column().gap(px(10.0)).p(px(16.0)).child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(blurb),
        );
        if modal.kind == FeatWebKind::Share {
            body = body.child(modal.token_field.clone()).child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .text_color(theme.text_faint)
                    .child(if modal.token_saved {
                        "A token is saved in the OS keychain. Gists do not expire — delete to revoke."
                    } else {
                        "No token saved yet. Without one, sharing is copy-the-HTML only."
                    }),
            );
            if let Some(url) = &modal.gist_url {
                body = body.child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .text_color(theme.accent)
                        .child(url.clone()),
                );
            }
        } else {
            body = body.child(modal.field.clone());
        }
        if modal.kind == FeatWebKind::LinkBucket {
            if modal.queued > 0 {
                body = body.child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_LABEL)
                        .text_color(theme.text_faint)
                        .child(format!("{} link(s) queued / retrying", modal.queued)),
                );
            }
            for entry in modal.links.iter().take(8) {
                let path = entry.path.clone();
                let path_read = entry.path.clone();
                let path_archive = entry.path.clone();
                let status_label = entry.status.as_str();
                body = body.child(
                    stack::row()
                        .gap(px(8.0))
                        .items_center()
                        .child(
                            gpui::div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(crate::ui_tokens::TEXT_SMALL)
                                .text_color(theme.text)
                                .child(format!("{}  ·  {}  ·  {}", entry.date, entry.title, status_label)),
                        )
                        .child(
                            gpui::div()
                                .id(SharedString::from(format!("link-open-{}", entry.path.display())))
                                .cursor_pointer()
                                .text_size(crate::ui_tokens::TEXT_LABEL)
                                .text_color(theme.accent)
                                .child("Open")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.link_bucket_open(path.clone(), cx)
                                })),
                        )
                        .when(entry.status != feat_links::Status::Read, |row| {
                            row.child(
                                gpui::div()
                                    .id(SharedString::from(format!("link-read-{}", entry.path.display())))
                                    .cursor_pointer()
                                    .text_size(crate::ui_tokens::TEXT_LABEL)
                                    .text_color(theme.text_muted)
                                    .child("Mark read")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.link_bucket_set_status(
                                            path_read.clone(),
                                            feat_links::Status::Read,
                                            cx,
                                        )
                                    })),
                            )
                        })
                        .when(entry.status != feat_links::Status::Archived, |row| {
                            row.child(
                                gpui::div()
                                    .id(SharedString::from(format!("link-archive-{}", entry.path.display())))
                                    .cursor_pointer()
                                    .text_size(crate::ui_tokens::TEXT_LABEL)
                                    .text_color(theme.text_muted)
                                    .child("Archive")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.link_bucket_set_status(
                                            path_archive.clone(),
                                            feat_links::Status::Archived,
                                            cx,
                                        )
                                    })),
                            )
                        }),
                );
            }
        }
        if let Some(status) = &modal.status {
            body = body.child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(theme.text_muted)
                    .child(status.clone()),
            );
        }
        if let Some(error) = &modal.error {
            body = body.child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(theme.danger)
                    .child(error.clone()),
            );
        }
        let button = |id: &'static str, label: &'static str, primary: bool| {
            let base = gpui::div()
                .id(id)
                .px(px(14.0))
                .py(px(7.0))
                .rounded(px(theme::corner::radius(8.0)))
                .cursor_pointer()
                .text_size(crate::ui_tokens::TEXT_BODY)
                .child(label);
            if primary {
                base.bg(theme.accent)
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.on_accent)
            } else {
                base.border_1()
                    .border_color(theme.border)
                    .hover(move |style| style.bg(hover))
                    .text_color(theme.text)
            }
        };
        let mut actions = stack::row()
            .justify_end()
            .gap(px(8.0))
            .px(px(16.0))
            .pb(px(16.0))
            .child(
                button("feat-web-cancel", "Cancel", false)
                    .on_click(cx.listener(|this, _, _, cx| this.close_feat_web(cx))),
            );
        if modal.kind == FeatWebKind::Share {
            actions = actions
                .child(
                    button("feat-web-copy-html", "Copy HTML", false)
                        .on_click(cx.listener(|this, _, _, cx| this.share_copy_html(cx))),
                )
                .child(
                    button("feat-web-save-token", "Save token", false)
                        .on_click(cx.listener(|this, _, _, cx| this.share_save_token(cx))),
                );
            if modal.gist_url.is_some() {
                actions = actions
                    .child(
                        button("feat-web-copy-link", "Copy link", false)
                            .on_click(cx.listener(|this, _, _, cx| this.share_copy_link(cx))),
                    )
                    .child(
                        button("feat-web-revoke", "Delete gist", false)
                            .on_click(cx.listener(|this, _, _, cx| this.share_revoke(cx))),
                    );
            }
        }
        if modal.kind == FeatWebKind::LinkBucket {
            actions = actions.child(
                button("feat-web-open-bucket", "Open bucket", false).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.feat_web = None;
                        this.open_link_index(cx);
                    },
                )),
            );
        }
        actions = actions.child(
            button(
                "feat-web-confirm",
                if modal.busy { "Working…" } else { primary },
                true,
            )
            .on_click(cx.listener(|this, _, _, cx| this.feat_web_confirm(cx))),
        );
        let card = crate::modal::card(theme)
            .id("feat-web-card")
            .key_context(FEAT_WEB_CONTEXT)
            .w(px(520.0))
            .max_w_full()
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(crate::modal::topbar(theme, title, close))
            .child(body)
            .child(actions);
        crate::modal::backdrop(theme, "feat-web-overlay")
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_feat_web(cx)),
            )
            .child(card)
            .into_any_element()
    }
}

/// Filename stem for a clip/share title (same rules as web viewer's).
fn clip_stem(title: &str) -> String {
    let cleaned: String = title
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '#' => '-',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').trim();
    let stem: String = cleaned.chars().take(80).collect();
    let stem = stem.trim().to_string();
    if stem.is_empty() {
        "Clipped page".to_string()
    } else {
        stem
    }
}
