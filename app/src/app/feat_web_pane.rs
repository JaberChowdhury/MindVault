//! `NotesApp` methods: the optional web features — web clipper,
//! citation manager, share-one-note. Pure logic lives in
//! `crates/feat-clipper`, `crates/feat-citation`, `crates/feat-share`;
//! this file is the thin wiring: one modal shell, background fetches,
//! toasts. Each feature is a toggleable built-in plugin
//! (`web-clipper` / `citations` / `share-note`); command gating in
//! `run_command` refuses when off, and the URI route checks too.
//! See `docs/feat-web.md` for limits (no JS rendering, gist expiry
//! is enforced by MindVault's sweep since gists never expire
//! server-side, bookmarklet rides `mindvault://clip`).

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
    /// Chosen gist expiry for the next upload.
    expiry: feat_share::Expiry,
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
            FeatWebKind::Share => ("", "GitHub access key — stored securely on this device"),
            FeatWebKind::LinkBucket => ("https://…", ""),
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
            expiry: feat_share::Expiry::Days(7),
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
        let busy = kind == "links-busy";
        let kind = match kind {
            "citation" => FeatWebKind::Citation,
            "share" => FeatWebKind::Share,
            "links" | "links-busy" => FeatWebKind::LinkBucket,
            _ => FeatWebKind::Clip,
        };
        self.open_feat_web(kind, seed, None, cx);
        if busy {
            self.feat_web_set(Some("Fetching link data…".into()), None, true, cx);
        }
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

    /// Second click: Paste reads the clipboard link, fills the
    /// field and saves it straight away.
    fn link_bucket_paste(&mut self, cx: &mut Context<Self>) {
        let Some(modal) = &self.feat_web else { return };
        if modal.busy {
            return;
        }
        let clip = cx
            .read_from_clipboard()
            .and_then(|item| item.text().as_deref().map(str::to_string))
            .unwrap_or_default();
        let clip = clip.trim().to_string();
        if feat_clipper::validate_url(&clip).is_err() {
            self.feat_web_set(
                None,
                Some("Clipboard doesn't hold a link — copy one, then Paste".into()),
                false,
                cx,
            );
            return;
        }
        if let Some(modal) = &self.feat_web {
            modal
                .field
                .update(cx, |field, cx| field.set_content(clip, cx));
        }
        self.link_bucket_submit(cx);
    }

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
            self.feat_web_set(
                None,
                Some("Open a vault before saving links".into()),
                false,
                cx,
            );
            return;
        };
        if let Some(existing) = feat_links::find_duplicate(&vault, &url) {
            self.feat_web = None;
            self.show_notice(
                format!("Already in your link bucket: {}", existing.title),
                cx,
            );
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
                // Modal stays open showing fetch progress; a
                // progress toast mirrors it if MD closes the modal.
                self.feat_web_set(Some("Fetching link data…".into()), None, true, cx);
                self.progress_toast(
                    "link-fetch",
                    "Fetching link data…",
                    Some(url.clone()),
                    None,
                    cx,
                );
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
                this.finish_progress_toast("link-fetch", cx);
                if this
                    .feat_web
                    .as_ref()
                    .is_some_and(|m| m.kind == FeatWebKind::LinkBucket && m.busy)
                {
                    this.feat_web = None;
                }
                for outcome in outcomes {
                    match outcome {
                        Ok(processed) if processed.fallback => {
                            // Retry bypasses the automatic backoff
                            // (make_due) so the button visibly
                            // re-fetches now, not in a minute.
                            this.show_error_retry(
                                "Link fetch failed",
                                &format!(
                                    "{} — the link was saved and will also retry automatically.",
                                    processed.error.as_deref().unwrap_or("network error")
                                ),
                                |this, cx| {
                                    if let Some(vault) = this.vault_path.clone() {
                                        let now = std::time::SystemTime::now()
                                            .duration_since(std::time::UNIX_EPOCH)
                                            .map(|d| d.as_secs())
                                            .unwrap_or(0);
                                        feat_links::make_due(&vault, now);
                                    }
                                    this.progress_toast(
                                        "link-fetch",
                                        "Fetching link data…",
                                        None,
                                        None,
                                        cx,
                                    );
                                    this.process_link_queue(cx);
                                },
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
                        Err(message) => this.show_error_retry(
                            "Link fetch failed",
                            &message,
                            |this, cx| {
                                if let Some(vault) = this.vault_path.clone() {
                                    let now = std::time::SystemTime::now()
                                        .duration_since(std::time::UNIX_EPOCH)
                                        .map(|d| d.as_secs())
                                        .unwrap_or(0);
                                    feat_links::make_due(&vault, now);
                                }
                                this.process_link_queue(cx);
                            },
                            cx,
                        ),
                    }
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
        let expiry = self
            .feat_web
            .as_ref()
            .map(|modal| modal.expiry)
            .unwrap_or(feat_share::Expiry::Never);
        let now = unix_now();
        let expires_at = expiry.expires_at(now);
        let description = feat_share::share_description(&title, expiry, expires_at);
        let record_title = title.clone();
        self.feat_web_set(Some("Uploading secret gist…".into()), None, true, cx);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    feat_share::upload_gist(&token, &filename, &description, &html, false)
                })
                .await;
            this.update(cx, |this, cx| match result {
                Ok(gist) => {
                    this.record_share(feat_share::ShareRecord {
                        gist_id: gist.id.clone(),
                        html_url: gist.html_url.clone(),
                        title: record_title,
                        created_at: now,
                        expires_at,
                    });
                    if let Some(modal) = &mut this.feat_web {
                        modal.gist_id = Some(gist.id);
                        modal.gist_url = Some(gist.html_url.clone());
                    }
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(gist.html_url.clone()));
                    this.feat_web_set(
                        Some(format!(
                            "Secret gist created and link copied: {} (anyone with the link can read it; {})",
                            gist.html_url,
                            match expires_at {
                                Some(at) => format!(
                                    "MindVault deletes it after {}",
                                    feat_share::format_unix_utc(at)
                                ),
                                None => "it never expires — delete to revoke".to_string(),
                            }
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
        let revoke_id = gist_id.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { feat_share::delete_gist(&token, &gist_id) })
                .await;
            this.update(cx, |this, cx| match result {
                Ok(()) => {
                    this.forget_share(&revoke_id);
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

    fn load_share_registry(&self) -> feat_share::ShareRegistry {
        let Some(path) = self.share_state_path() else {
            return feat_share::ShareRegistry::default();
        };
        std::fs::read_to_string(path)
            .map(|raw| feat_share::ShareRegistry::from_json(&raw))
            .unwrap_or_default()
    }

    fn save_share_registry(&self, registry: &feat_share::ShareRegistry) {
        let Some(path) = self.share_state_path() else {
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, registry.to_json());
    }

    fn load_share_state(&self) -> (Option<String>, Option<String>) {
        let registry = self.load_share_registry();
        match registry.latest() {
            Some(record) => (Some(record.gist_id.clone()), Some(record.html_url.clone())),
            None => (None, None),
        }
    }

    fn record_share(&self, record: feat_share::ShareRecord) {
        let mut registry = self.load_share_registry();
        registry.add(record);
        self.save_share_registry(&registry);
    }

    fn forget_share(&self, gist_id: &str) {
        let mut registry = self.load_share_registry();
        registry.remove(gist_id);
        self.save_share_registry(&registry);
    }

    fn cycle_share_expiry(&mut self, cx: &mut Context<Self>) {
        if let Some(modal) = &mut self.feat_web {
            modal.expiry = modal.expiry.next();
        }
        cx.notify();
    }

    /// Delete expired shared gists for this vault. Runs on vault
    /// open and hourly (see `arm_feat_timers`); needs the keychain
    /// token, without which records stay for a later sweep.
    pub(crate) fn sweep_expired_shares(&mut self, cx: &mut Context<Self>) {
        if self.vault_path.is_none() {
            return;
        }
        let registry = self.load_share_registry();
        let expired = registry.expired(unix_now());
        if expired.is_empty() {
            return;
        }
        let Ok(token) = self.share_token() else {
            return;
        };
        let vault = self.vault_path.clone();
        cx.spawn(async move |this, cx| {
            let deleted = cx
                .background_spawn(async move {
                    let mut registry = registry;
                    let deleted = feat_share::sweep_expired(&mut registry, unix_now(), |id| {
                        feat_share::delete_gist(&token, id)
                    });
                    (registry, deleted)
                })
                .await;
            this.update(cx, |this, cx| {
                if this.vault_path == vault {
                    let (registry, deleted) = deleted;
                    if !deleted.is_empty() {
                        this.save_share_registry(&registry);
                        this.show_notice(
                            format!("Deleted {} expired shared gist(s)", deleted.len()),
                            cx,
                        );
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    // ---- render ---------------------------------------------------------------

    pub(super) fn render_feat_web(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(modal) = &self.feat_web else {
            return gpui::div().into_any_element();
        };
        // Link bucket (MD): paste-only modal, like a drag-drop file
        // dialog — big dashed dropzone, icon, field, Save. No history.
        if modal.kind == FeatWebKind::LinkBucket {
            let close = crate::modal::close_button(theme, self.painter, "feat-web-close", "Close")
                .on_click(cx.listener(|this, _, _, cx| this.close_feat_web(cx)));
            let mut dropzone = stack::column()
                .items_center()
                .justify_center()
                .gap(px(theme::layout::space_10()))
                .w_full()
                .py(px(theme::layout::space_28()))
                .px(px(theme::layout::space_24()))
                .rounded(px(theme::corner::radius(12.0)))
                .border_1()
                .border_dashed()
                .border_color(theme.border_strong)
                .bg(theme.surface_card)
                .child(
                    ui::icons::icon(glyph::BookmarkPlus)
                        .size(px(theme::layout::SIZE_44))
                        .text_color(theme.accent),
                )
                .child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_TITLE_SM)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child("Paste a link"),
                )
                .child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .text_color(theme.text_muted)
                        .child("Saved to links/ to read later"),
                )
                .child(gpui::div().w_full().child(modal.field.clone()));
            if modal.busy {
                dropzone = dropzone
                    .child(
                        gpui::div()
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .text_color(theme.text_muted)
                            .child(
                                modal
                                    .status
                                    .clone()
                                    .unwrap_or_else(|| "Fetching link data…".into()),
                            ),
                    )
                    .child(
                        gpui::div()
                            .w_full()
                            .h(px(theme::layout::HEIGHT_4))
                            .rounded(px(theme::layout::RADIUS_2))
                            .bg(theme.element_hover)
                            .child(
                                gpui::div()
                                    .h_full()
                                    .w(px(theme::layout::WIDTH_160))
                                    .rounded(px(theme::layout::RADIUS_2))
                                    .bg(theme.accent),
                            ),
                    );
            }
            if let Some(error) = &modal.error {
                dropzone = dropzone.child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .text_color(theme.danger)
                        .child(error.clone()),
                );
            }
            let hover = theme.element_hover;
            let card = crate::modal::card(theme)
                .id("feat-web-card")
                .key_context(FEAT_WEB_CONTEXT)
                .w(px(theme::layout::WIDTH_520))
                .max_w_full()
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(crate::modal::topbar(theme, "Save link", close))
                .child(
                    stack::column()
                        .p(px(theme::layout::space_16()))
                        .child(dropzone),
                )
                .child(
                    stack::row()
                        .justify_end()
                        .gap(px(theme::layout::space_8()))
                        .px(px(theme::layout::space_16()))
                        .pb(px(theme::layout::space_16()))
                        .child(
                            gpui::div()
                                .id("feat-web-cancel")
                                .px(px(theme::layout::space_14()))
                                .py(px(theme::layout::space_7()))
                                .rounded(px(theme::corner::radius(8.0)))
                                .cursor_pointer()
                                .text_size(crate::ui_tokens::TEXT_BODY)
                                .border_1()
                                .border_color(theme.border)
                                .hover(move |style| style.bg(hover))
                                .text_color(theme.text)
                                .child("Cancel")
                                .on_click(cx.listener(|this, _, _, cx| this.close_feat_web(cx))),
                        )
                        .child(
                            gpui::div()
                                .id("feat-web-confirm")
                                .px(px(theme::layout::space_14()))
                                .py(px(theme::layout::space_7()))
                                .rounded(px(theme::corner::radius(8.0)))
                                .cursor_pointer()
                                .text_size(crate::ui_tokens::TEXT_BODY)
                                .border_1()
                                .border_color(theme.border)
                                .text_color(theme.text)
                                .child(if modal.busy { "Fetching…" } else { "Save" })
                                .on_click(cx.listener(|this, _, _, cx| this.feat_web_confirm(cx))),
                        )
                        .child(
                            stack::row()
                                .id("feat-web-paste")
                                .items_center()
                                .gap(px(theme::layout::space_6()))
                                .px(px(theme::layout::space_14()))
                                .py(px(theme::layout::space_7()))
                                .rounded(px(theme::corner::radius(8.0)))
                                .cursor_pointer()
                                .text_size(crate::ui_tokens::TEXT_BODY)
                                .bg(theme.accent)
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(theme.on_accent)
                                .child(
                                    ui::icons::icon(glyph::ClipboardList)
                                        .size(crate::ui_tokens::icon_14())
                                        .text_color(theme.on_accent),
                                )
                                .child("Paste link")
                                .on_click(cx.listener(|this, _, _, cx| this.link_bucket_paste(cx))),
                        ),
                );
            return crate::modal::backdrop(theme, "feat-web-overlay")
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.close_feat_web(cx)),
                )
                .child(card)
                .into_any_element();
        }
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
                "Paste a link and save it to read later, with its title and text ready in your vault.",
                "Save link",
            ),
            FeatWebKind::Share => (
                "Share note",
                "Share this note as a single web page, or copy it as HTML.",
                "Upload gist",
            ),
        };
        let hover = theme.element_hover;
        let close = crate::modal::close_button(theme, self.painter, "feat-web-close", "Close")
            .on_click(cx.listener(|this, _, _, cx| this.close_feat_web(cx)));
        let mut body = stack::column()
            .gap(px(theme::layout::space_10()))
            .p(px(theme::layout::space_16()))
            .child(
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
                        "Your access key is saved securely. Anyone with a shared link can read it until it expires or you delete it."
                    } else {
                        "No access key saved yet. Without one, you can still copy the page."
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
            body = body.child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .text_color(theme.text_faint)
                    .child(format!(
                        "{}. MindVault deletes the gist when it expires (checked on                          vault open and hourly while running).",
                        modal.expiry.label()
                    )),
            );
        } else {
            body = body.child(modal.field.clone());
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
                .px(px(theme::layout::space_14()))
                .py(px(theme::layout::space_7()))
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
            .gap(px(theme::layout::space_8()))
            .px(px(theme::layout::space_16()))
            .pb(px(theme::layout::space_16()))
            .child(
                button("feat-web-cancel", "Cancel", false)
                    .on_click(cx.listener(|this, _, _, cx| this.close_feat_web(cx))),
            );
        if modal.kind == FeatWebKind::Share {
            actions = actions
                .child(
                    button("feat-web-expiry", modal.expiry.label(), false)
                        .on_click(cx.listener(|this, _, _, cx| this.cycle_share_expiry(cx))),
                )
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
            .w(px(theme::layout::WIDTH_520))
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

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
