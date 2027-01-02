//! `NotesApp` methods: the reader-mode web viewer pane and the link
//! preview store behind bookmark/hover cards.
//!
//! The pure half (fetch, extract, cache) is `crate::web`; the
//! decision — reader extraction, not an embedded browser, because
//! bezel-browser is Linux-disabled — is `context/web-viewer-decision.md`.
//! The pane replaces the editor area like the graph/canvas panes and
//! carries its own back/forward history; it is not a tab-strip tab
//! (tabs are notes), which the decision doc records as a gap.

use std::collections::{HashMap, HashSet};

use super::*;
use crate::bookmarks::BookmarkTarget;
use crate::web::{self, Article, Block, CacheEntry, LinkPreview, Span};

/// The address field's key context: Enter navigates, Escape closes
/// the pane, only while the field holds the keyboard.
pub(crate) const WEB_ADDRESS_CONTEXT: &str = "MindVaultWebAddress";

gpui::actions!(mindvault_web, [WebAddressConfirm, WebAddressDismiss]);

enum WebState {
    /// Opened with no URL yet: the address field is the invitation.
    Empty,
    Loading {
        url: String,
    },
    Ready {
        article: Box<Article>,
        final_url: String,
        /// Painted from the vault cache; Reload refetches.
        cached: bool,
    },
    Error {
        url: String,
        message: String,
    },
}

pub(super) struct WebPane {
    history: Vec<String>,
    at: usize,
    state: WebState,
    address: Entity<TextField>,
    /// Bumped per load; a fetch landing after a newer navigation is
    /// dropped instead of painting over it.
    generation: u64,
}

impl WebPane {
    fn current_url(&self) -> Option<&str> {
        self.history.get(self.at).map(String::as_str)
    }
}

/// Link preview metadata: cache entries, the fetch queue behind the
/// cards, and this session's failures (a dead host is not retried on
/// every repaint). Behind a `RefCell` because `Links::preview` is
/// asked at paint, through a shared borrow of the app.
#[derive(Default)]
pub(super) struct PreviewStore {
    entries: HashMap<String, CacheEntry>,
    pending: Vec<String>,
    in_flight: HashSet<String>,
    failed: HashSet<String>,
    /// The vault whose cache directory was preloaded, so switching
    /// vaults re-preloads and cards stay offline-first per vault.
    preloaded_for: Option<PathBuf>,
}

impl PreviewStore {
    /// The preview to paint for `url`, queueing a fetch when it is
    /// missing or stale. Returns whether a fetch was newly queued
    /// (the caller then schedules a drain — paint cannot).
    fn preview_for(&mut self, url: &str, fetch_enabled: bool) -> (Option<LinkPreview>, bool) {
        let fresh = self.entries.get(url).is_some_and(|entry| {
            web::now_secs().saturating_sub(entry.fetched_at) < web::PREVIEW_STALE_SECS
        });
        let mut queued = false;
        if fetch_enabled
            && !fresh
            && !self.in_flight.contains(url)
            && !self.failed.contains(url)
            && !self.pending.iter().any(|pending| pending == url)
        {
            self.pending.push(url.to_string());
            queued = true;
        }
        (
            self.entries.get(url).map(|entry| entry.preview.clone()),
            queued,
        )
    }
}

impl NotesApp {
    // ---- opening / navigating -------------------------------------------

    /// Open the reader pane, navigating to `url` when given. With no
    /// URL and no existing pane, the address field takes focus.
    pub(crate) fn open_web_viewer(
        &mut self,
        url: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.leave_panes(cx) {
            return;
        }
        self.graph = None;
        self.base_pane = None;
        self.attachment_preview = None;
        self.history_tab_active = false;
        if self.web_pane.is_none() {
            let address = cx.new(|cx| {
                TextField::new(cx).with_placeholder("Enter a web address — example.com/post")
            });
            self.web_pane = Some(WebPane {
                history: Vec::new(),
                at: 0,
                state: WebState::Empty,
                address,
                generation: 0,
            });
        }
        match url {
            Some(url) => self.web_navigate(url, cx),
            None => {
                if let Some(pane) = &self.web_pane {
                    let handle = pane.address.read(cx).focus_handle(cx);
                    window.focus(&handle, cx);
                }
                cx.notify();
            }
        }
    }

    pub(super) fn close_web_viewer(&mut self, cx: &mut Context<Self>) {
        if self.web_pane.take().is_some() {
            cx.notify();
        }
    }

    fn web_navigate(&mut self, url: String, cx: &mut Context<Self>) {
        let Some(pane) = &mut self.web_pane else {
            return;
        };
        if pane.current_url() != Some(url.as_str()) {
            pane.history
                .truncate(pane.at + usize::from(!pane.history.is_empty()));
            pane.history.push(url);
            pane.at = pane.history.len() - 1;
        }
        self.web_load(false, cx);
    }

    fn web_back(&mut self, cx: &mut Context<Self>) {
        if let Some(pane) = &mut self.web_pane
            && pane.at > 0
        {
            pane.at -= 1;
            self.web_load(false, cx);
        }
    }

    fn web_forward(&mut self, cx: &mut Context<Self>) {
        if let Some(pane) = &mut self.web_pane
            && pane.at + 1 < pane.history.len()
        {
            pane.at += 1;
            self.web_load(false, cx);
        }
    }

    fn web_reload(&mut self, cx: &mut Context<Self>) {
        self.web_load(true, cx);
    }

    /// Paint `url` from the vault cache when an article is cached
    /// (offline-first, marked as such), else fetch in the background.
    /// `force` is Reload: always refetch, keeping the cached article
    /// on screen if the fetch fails.
    fn web_load(&mut self, force: bool, cx: &mut Context<Self>) {
        let Some(pane) = &mut self.web_pane else {
            return;
        };
        let Some(url) = pane.current_url().map(str::to_string) else {
            return;
        };
        pane.generation += 1;
        let generation = pane.generation;
        pane.address
            .update(cx, |field, cx| field.set_content(url.clone(), cx));
        let cached = self
            .web_previews
            .borrow()
            .entries
            .get(&url)
            .and_then(|entry| entry.article.clone().map(|a| (a, entry.final_url.clone())));
        if !force && let Some((article, final_url)) = cached {
            if let Some(pane) = &mut self.web_pane {
                pane.state = WebState::Ready {
                    article: Box::new(article),
                    final_url,
                    cached: true,
                };
            }
            cx.notify();
            return;
        }
        if cached.is_none()
            && let Some(pane) = &mut self.web_pane
        {
            pane.state = WebState::Loading { url: url.clone() };
        }
        cx.notify();
        let cache_dir = self.vault_path.as_deref().map(web::cache_dir);
        cx.spawn(async move |this, cx| {
            let fetch_url = url.clone();
            let result: Result<CacheEntry, String> = cx
                .background_spawn(async move {
                    // A cache file the preload has not merged yet
                    // still counts: check disk before the network.
                    if !force
                        && let Some(dir) = &cache_dir
                        && let Some(entry) = web::cache_load(dir, &fetch_url)
                        && entry.article.is_some()
                    {
                        return Ok(entry);
                    }
                    let fetched = web::fetch(&fetch_url)?;
                    let article = web::extract_article(&fetched.final_url, &fetched.html);
                    let entry = CacheEntry {
                        url: fetch_url.clone(),
                        final_url: fetched.final_url,
                        fetched_at: web::now_secs(),
                        preview: article.preview(),
                        article: Some(article),
                    };
                    if let Some(dir) = &cache_dir {
                        web::cache_store(dir, &entry);
                    }
                    Ok(entry)
                })
                .await;
            this.update(cx, |this, cx| {
                let Some(pane) = &mut this.web_pane else {
                    return;
                };
                if pane.generation != generation {
                    return;
                }
                match result {
                    Ok(entry) => {
                        let article = entry.article.clone();
                        this.web_previews
                            .borrow_mut()
                            .entries
                            .insert(entry.url.clone(), entry.clone());
                        if let Some(pane) = &mut this.web_pane
                            && let Some(article) = article
                        {
                            pane.state = WebState::Ready {
                                article: Box::new(article),
                                final_url: entry.final_url,
                                cached: false,
                            };
                        }
                    }
                    Err(message) => {
                        // A failed reload keeps the cached article;
                        // a failed first load says what happened.
                        let showing_cached = matches!(
                            this.web_pane.as_ref().map(|pane| &pane.state),
                            Some(WebState::Ready { .. })
                        );
                        if showing_cached {
                            this.show_notice(format!("Reload failed: {message}"), cx);
                        } else if let Some(pane) = &mut this.web_pane {
                            pane.state = WebState::Error {
                                url: url.clone(),
                                message,
                            };
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn web_address_confirm(&mut self, cx: &mut Context<Self>) {
        let Some(pane) = &self.web_pane else {
            return;
        };
        let input = pane.address.read(cx).content().to_string();
        match web::normalize_url(&input) {
            Some(url) => self.web_navigate(url, cx),
            None => self.show_notice(format!("Not a web address: {}", input.trim()), cx),
        }
    }

    /// An in-article link: plain click navigates the reader,
    /// Ctrl/Cmd+click goes to the system browser (the inverse of
    /// notes, where plain click is the browser's — documented in
    /// `context/web-viewer-decision.md`).
    fn web_follow_link(&mut self, url: String, external: bool, cx: &mut Context<Self>) {
        if external {
            cx.open_url(&url);
        } else {
            self.web_navigate(url, cx);
        }
    }

    /// Save the article as a clipping note in the vault root and
    /// open it. Frontmatter names the source (see `web::Article`).
    pub(crate) fn web_save_clip(&mut self, cx: &mut Context<Self>) {
        let Some(pane) = &self.web_pane else {
            self.show_notice("Open the web viewer first", cx);
            return;
        };
        let WebState::Ready {
            article, final_url, ..
        } = &pane.state
        else {
            self.show_notice("Nothing to clip yet — wait for the page to load", cx);
            return;
        };
        let Some(vault) = self.vault_path.clone() else {
            self.show_notice("Open a vault before clipping a page", cx);
            return;
        };
        let clipped = chrono::Local::now().format("%Y-%m-%d").to_string();
        let contents = article.clip_markdown(final_url, &clipped);
        let stem = clip_stem(&article.title);
        let created = self.create_note_file(&vault, cx, |attempt| {
            let name = if attempt == 0 {
                stem.clone()
            } else {
                format!("{stem} {}", attempt + 1)
            };
            (name, contents.clone())
        });
        match created {
            Ok((note, title)) => {
                self.web_pane = None;
                self.show(note, cx);
                self.show_notice(format!("Clipped as {title}"), cx);
            }
            Err(error) => self.show_notice(error, cx),
        }
    }

    fn web_toggle_bookmark(&mut self, cx: &mut Context<Self>) {
        let Some(url) = self
            .web_pane
            .as_ref()
            .and_then(|pane| pane.current_url().map(str::to_string))
        else {
            return;
        };
        let added = self
            .bookmarks
            .toggle_target(BookmarkTarget::Url { url: url.clone() });
        self.bookmarks_changed(cx);
        self.show_notice(
            if added {
                format!("Bookmarked {}", web::host_of(&url))
            } else {
                format!("Removed bookmark {}", web::host_of(&url))
            },
            cx,
        );
    }

    fn web_bookmarked(&self, url: &str) -> bool {
        self.bookmarks.iter().any(|bookmark| {
            bookmark.target
                == BookmarkTarget::Url {
                    url: url.to_string(),
                }
        })
    }

    // ---- link previews ----------------------------------------------------

    /// What a bookmark/hover card paints for `url` (the host half of
    /// bezel-markdown's `Links::preview`). Asked at paint through a
    /// shared borrow; queueing is interior, and the drain is
    /// scheduled by the caller when a fetch was newly queued.
    pub(crate) fn link_preview(&self, url: &str) -> (Option<markdown::Preview>, bool) {
        if !web::is_web_url(url) {
            return (None, false);
        }
        let (preview, queued) = self
            .web_previews
            .borrow_mut()
            .preview_for(url, self.settings.link_previews_enabled);
        let preview = preview.map(|preview| markdown::Preview {
            title: preview.title.map(SharedString::from),
            description: preview.description.map(SharedString::from),
            image: preview.image.map(SharedString::from),
            icon: preview.icon.map(SharedString::from),
            label: preview.site_name.map(SharedString::from),
            glyph: None,
        });
        (preview, queued)
    }

    /// The cached preview title for a web bookmark row, if fetched.
    pub(super) fn web_bookmark_title(&self, url: &str) -> Option<String> {
        let (preview, _) = self.link_preview(url);
        preview.and_then(|preview| preview.title.map(|title| title.to_string()))
    }

    /// Start queued preview fetches (bounded concurrency) and
    /// preload the vault cache once per vault. Called from the root
    /// render and after each fetch lands; cheap when idle.
    pub(crate) fn drain_web_preview_queue(&mut self, cx: &mut Context<Self>) {
        if self.web_previews.borrow().preloaded_for != self.vault_path {
            let vault = self.vault_path.clone();
            self.web_previews.borrow_mut().preloaded_for = vault.clone();
            if let Some(vault) = vault {
                cx.spawn(async move |this, cx| {
                    let dir = web::cache_dir(&vault);
                    let entries = cx
                        .background_spawn(async move { web::cache_preload(&dir) })
                        .await;
                    this.update(cx, |this, cx| {
                        let mut store = this.web_previews.borrow_mut();
                        for (url, entry) in entries {
                            store.entries.entry(url).or_insert(entry);
                        }
                        drop(store);
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
        }
        loop {
            let next = {
                let mut store = self.web_previews.borrow_mut();
                if store.in_flight.len() >= web::MAX_PREVIEW_FETCHES {
                    None
                } else {
                    store.pending.pop().inspect(|url| {
                        store.in_flight.insert(url.clone());
                    })
                }
            };
            let Some(url) = next else {
                break;
            };
            let cache_dir = self.vault_path.as_deref().map(web::cache_dir);
            cx.spawn(async move |this, cx| {
                let fetch_url = url.clone();
                let result: Result<CacheEntry, String> = cx
                    .background_spawn(async move {
                        // Offline-first: a cache file beats the network
                        // even when the preload has not merged it yet.
                        if let Some(dir) = &cache_dir
                            && let Some(entry) = web::cache_load(dir, &fetch_url)
                            && web::now_secs().saturating_sub(entry.fetched_at)
                                < web::PREVIEW_STALE_SECS
                        {
                            return Ok(entry);
                        }
                        let fetched = web::fetch(&fetch_url)?;
                        let preview = web::preview_from_html(&fetched.final_url, &fetched.html);
                        // Keep a previously extracted article: a
                        // preview refresh must not evict the reader's
                        // offline copy.
                        let article = cache_dir
                            .as_deref()
                            .and_then(|dir| web::cache_load(dir, &fetch_url))
                            .and_then(|entry| entry.article);
                        let entry = CacheEntry {
                            url: fetch_url.clone(),
                            final_url: fetched.final_url,
                            fetched_at: web::now_secs(),
                            preview,
                            article,
                        };
                        if let Some(dir) = &cache_dir {
                            web::cache_store(dir, &entry);
                        }
                        Ok(entry)
                    })
                    .await;
                this.update(cx, |this, cx| {
                    {
                        let mut store = this.web_previews.borrow_mut();
                        store.in_flight.remove(&url);
                        match result {
                            Ok(entry) => {
                                store.entries.insert(url.clone(), entry);
                            }
                            Err(_) => {
                                store.failed.insert(url.clone());
                            }
                        }
                    }
                    this.drain_web_preview_queue(cx);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    // ---- paint ------------------------------------------------------------

    pub(super) fn render_web_pane(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(pane) = &self.web_pane else {
            return gpui::div().into_any_element();
        };
        let current = pane.current_url().map(str::to_string);
        let can_back = pane.at > 0;
        let can_forward = pane.at + 1 < pane.history.len();
        let bookmarked = current
            .as_deref()
            .is_some_and(|url| self.web_bookmarked(url));
        let ready = matches!(pane.state, WebState::Ready { .. });
        let external = current.clone();
        let toolbar = shell::bar()
            .h(px(theme::layout::HEIGHT_40))
            .gap(px(theme::layout::space_2()))
            .px(px(theme::layout::space_6()))
            .child(
                shell::icon(theme, self.painter, "web-back", glyph::ArrowLeft, false)
                    .id("web-back")
                    .tooltip(|window, cx| Tooltip::text("Back", window, cx))
                    .when(can_back, |button| {
                        button.on_click(cx.listener(|this, _, _, cx| this.web_back(cx)))
                    })
                    .when(!can_back, |button| button.opacity(0.35)),
            )
            .child(
                shell::icon(theme, self.painter, "web-forward", glyph::ArrowRight, false)
                    .id("web-forward")
                    .tooltip(|window, cx| Tooltip::text("Forward", window, cx))
                    .when(can_forward, |button| {
                        button.on_click(cx.listener(|this, _, _, cx| this.web_forward(cx)))
                    })
                    .when(!can_forward, |button| button.opacity(0.35)),
            )
            .child(
                shell::icon(theme, self.painter, "web-reload", glyph::RefreshCw, false)
                    .id("web-reload")
                    .tooltip(|window, cx| {
                        Tooltip::text("Reload (refetch, ignoring the cached copy)", window, cx)
                    })
                    .when(current.is_some(), |button| {
                        button.on_click(cx.listener(|this, _, _, cx| this.web_reload(cx)))
                    })
                    .when(current.is_none(), |button| button.opacity(0.35)),
            )
            .child(
                gpui::div()
                    .flex_1()
                    .min_w_0()
                    .key_context(WEB_ADDRESS_CONTEXT)
                    .child(pane.address.clone()),
            )
            .child(
                shell::icon(
                    theme,
                    self.painter,
                    "web-bookmark",
                    if bookmarked {
                        glyph::BookmarkCheck
                    } else {
                        glyph::BookmarkPlus
                    },
                    bookmarked,
                )
                .id("web-bookmark")
                .tooltip(|window, cx| Tooltip::text("Bookmark this page", window, cx))
                .when(current.is_some(), |button| {
                    button.on_click(cx.listener(|this, _, _, cx| this.web_toggle_bookmark(cx)))
                })
                .when(current.is_none(), |button| button.opacity(0.35)),
            )
            .child(
                theme
                    .button("Save as note", ButtonStyle::Secondary, None)
                    .id("web-save-clip")
                    .when(ready, |button| {
                        button.on_click(cx.listener(|this, _, _, cx| this.web_save_clip(cx)))
                    })
                    .when(!ready, |button| button.opacity(0.45)),
            )
            .child(
                theme
                    .button("Open in browser", ButtonStyle::Secondary, None)
                    .id("web-open-external")
                    .when_some(external, |button, url| {
                        button.on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url)))
                    }),
            )
            .child(
                shell::icon(theme, self.painter, "web-close", glyph::X, false)
                    .id("web-close")
                    .tooltip(|window, cx| Tooltip::text("Close web viewer", window, cx))
                    .on_click(cx.listener(|this, _, _, cx| this.close_web_viewer(cx))),
            );
        let body: AnyElement = match &pane.state {
            WebState::Empty => stack::column()
                .flex_1()
                .items_center()
                .justify_center()
                .child(theme.empty_state(
                    glyph::Globe,
                    "Web viewer (reader)",
                    "Type an address above, or Ctrl+click a web link in a note. \
                     Pages are extracted to readable text — no JavaScript, forms \
                     or logins; \"Open in browser\" is always there for the real page.",
                ))
                .into_any_element(),
            WebState::Loading { url } => stack::column()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(theme::layout::space_6()))
                .child(shell::text(
                    TextStyle::Callout,
                    theme.text_muted,
                    format!("Fetching {}…", web::host_of(url)),
                ))
                .into_any_element(),
            WebState::Error { url, message } => {
                let retry = url.clone();
                stack::column()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap(px(theme::layout::space_10()))
                    .child(theme.empty_state(
                        glyph::Globe,
                        "Could not read this page",
                        message.clone(),
                    ))
                    .child(
                        theme
                            .button("Try again", ButtonStyle::Secondary, None)
                            .id("web-retry")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.web_navigate(retry.clone(), cx)
                            })),
                    )
                    .into_any_element()
            }
            WebState::Ready {
                article,
                final_url,
                cached,
            } => self.render_web_article(theme, article, final_url, *cached, cx),
        };
        shell::page(theme)
            .child(toolbar)
            .child(body)
            .into_any_element()
    }

    fn render_web_article(
        &self,
        theme: &Theme,
        article: &Article,
        final_url: &str,
        cached: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut column = stack::column()
            .max_w(px(theme::layout::WIDTH_760))
            .mx_auto()
            .w_full()
            .px(px(theme::layout::space_28()))
            .py(px(theme::layout::space_24()))
            .gap(px(theme::layout::space_12()));
        column = column.child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_DISPLAY)
                .line_height(px(theme::layout::TEXT_34))
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(theme.text)
                .child(article.title.clone()),
        );
        let mut meta_line = Vec::new();
        if let Some(byline) = &article.byline {
            meta_line.push(format!("By {byline}"));
        }
        if let Some(site) = &article.site_name {
            meta_line.push(site.clone());
        }
        meta_line.push(web::host_of(final_url).to_string());
        if cached {
            meta_line.push("cached copy — Reload to refetch".to_string());
        }
        column = column.child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(meta_line.join(" · ")),
        );
        if let Some(image) = &article.image {
            column = column.child(web_image(image, &article.title));
        }
        if article.blocks.is_empty() {
            column = column.child(shell::text(
                TextStyle::Callout,
                theme.text_muted,
                "No readable text could be extracted from this page. \
                 It may need JavaScript — open it in your browser instead.",
            ));
        }
        for (ix, block) in article.blocks.iter().enumerate() {
            column = column.child(self.render_web_block(theme, ix, block, cx));
        }
        column = column.child(
            gpui::div()
                .pt(px(theme::layout::space_12()))
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_faint)
                .child(format!("Source: {final_url}")),
        );
        scroll::pane("web-viewer-scroll", Axes::Vertical)
            .flex_1()
            .min_h_0()
            .child(column)
            .into_any_element()
    }

    fn render_web_block(
        &self,
        theme: &Theme,
        ix: usize,
        block: &Block,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match block {
            Block::Heading { level, spans } => {
                let (size, leading) = match level {
                    1 => (24.0, 30.0),
                    2 => (20.0, 26.0),
                    3 => (17.0, 23.0),
                    _ => (15.0, 21.0),
                };
                gpui::div()
                    .pt(px(theme::layout::space_8()))
                    .font_weight(gpui::FontWeight::BOLD)
                    .child(self.web_spans(theme, ix, spans, size, leading, cx))
                    .into_any_element()
            }
            Block::Paragraph { spans } => self
                .web_spans(theme, ix, spans, 15.0, 24.0, cx)
                .into_any_element(),
            Block::Quote { spans } => gpui::div()
                .border_l_2()
                .border_color(theme.accent)
                .pl(px(theme::layout::space_14()))
                .text_color(theme.text_muted)
                .child(self.web_spans(theme, ix, spans, 15.0, 24.0, cx))
                .into_any_element(),
            Block::ListItem { ordered, spans } => stack::row()
                .gap(px(theme::layout::space_8()))
                .items_start()
                .child(
                    gpui::div()
                        .flex_none()
                        .w(px(theme::layout::WIDTH_18))
                        .text_size(crate::ui_tokens::TEXT_HEADLINE)
                        .line_height(px(theme::layout::TEXT_24))
                        .text_color(theme.text_muted)
                        .child(if *ordered { "1." } else { "•" }),
                )
                .child(
                    gpui::div()
                        .flex_1()
                        .min_w_0()
                        .child(self.web_spans(theme, ix, spans, 15.0, 24.0, cx)),
                )
                .into_any_element(),
            Block::Code { text } => gpui::div()
                .rounded(px(theme::corner::radius(6.0)))
                .bg(theme.surface_card)
                .border_1()
                .border_color(theme.border)
                .p(px(theme::layout::space_12()))
                .text_size(crate::ui_tokens::TEXT_SMALL_PLUS)
                .line_height(px(theme::layout::TEXT_18))
                .text_color(theme.text)
                .child(text.clone())
                .into_any_element(),
            Block::Image { src, alt } => web_image(src, alt),
            Block::Rule => gpui::div()
                .h(px(theme::layout::HEIGHT_1))
                .w_full()
                .bg(theme.border)
                .into_any_element(),
        }
    }

    /// Inline spans as one styled, clickable text: links navigate
    /// the reader (Ctrl/Cmd+click: system browser), emphasis paints
    /// as emphasis. The press modifiers are captured on mouse-down,
    /// since `InteractiveText` clicks do not carry them.
    fn web_spans(
        &self,
        theme: &Theme,
        ix: usize,
        spans: &[Span],
        size: f32,
        leading: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut text = String::new();
        let mut highlights: Vec<(std::ops::Range<usize>, gpui::HighlightStyle)> = Vec::new();
        let mut links: Vec<(std::ops::Range<usize>, String)> = Vec::new();
        for span in spans {
            let start = text.len();
            text.push_str(span.text());
            let range = start..text.len();
            match span {
                Span::Text { .. } => {}
                Span::Link { url, .. } => {
                    highlights.push((
                        range.clone(),
                        gpui::HighlightStyle {
                            color: Some(theme.accent),
                            underline: Some(gpui::UnderlineStyle {
                                color: Some(theme.accent),
                                thickness: px(theme::layout::LENGTH_1),
                                wavy: false,
                            }),
                            ..Default::default()
                        },
                    ));
                    links.push((range, url.clone()));
                }
                Span::Strong { .. } => highlights.push((
                    range,
                    gpui::HighlightStyle {
                        font_weight: Some(gpui::FontWeight::BOLD),
                        ..Default::default()
                    },
                )),
                Span::Em { .. } => highlights.push((
                    range,
                    gpui::HighlightStyle {
                        font_style: Some(gpui::FontStyle::Italic),
                        ..Default::default()
                    },
                )),
                Span::Code { .. } => highlights.push((
                    range,
                    gpui::HighlightStyle {
                        background_color: Some(theme.element_hover),
                        ..Default::default()
                    },
                )),
            }
        }
        let styled = gpui::StyledText::new(text).with_highlights(highlights);
        let ranges: Vec<std::ops::Range<usize>> =
            links.iter().map(|(range, _)| range.clone()).collect();
        let urls: Vec<String> = links.into_iter().map(|(_, url)| url).collect();
        let press_modifiers = std::rc::Rc::new(std::cell::Cell::new(gpui::Modifiers::default()));
        let press = press_modifiers.clone();
        let handle = cx.entity().downgrade();
        let interactive =
            gpui::InteractiveText::new(gpui::ElementId::named_usize("web-block", ix), styled)
                .on_click(ranges, move |clicked, _window, cx| {
                    if let Some(url) = urls.get(clicked) {
                        let modifiers = press_modifiers.get();
                        let external = modifiers.control || modifiers.platform;
                        let url = url.clone();
                        handle
                            .update(cx, |this, cx| this.web_follow_link(url, external, cx))
                            .ok();
                    }
                });
        gpui::div()
            .w_full()
            .min_w_0()
            .text_size(px(size))
            .line_height(px(leading))
            .text_color(theme.text)
            .on_mouse_down(gpui::MouseButton::Left, move |event, _, _| {
                press.set(event.modifiers);
            })
            .child(interactive)
            .into_any_element()
    }
}

/// A remote image with an honest fallback: the alt text (or host)
/// when gpui cannot load or decode it.
fn web_image(src: &str, alt: &str) -> AnyElement {
    let fallback = if alt.trim().is_empty() {
        web::host_of(src).to_string()
    } else {
        alt.to_string()
    };
    gpui::div()
        .w_full()
        .flex()
        .justify_center()
        .child(
            gpui::img(SharedString::from(src.to_string()))
                .max_w(px(theme::layout::WIDTH_704))
                .object_fit(gpui::ObjectFit::Contain)
                .with_fallback(move || {
                    gpui::div()
                        .px(px(theme::layout::space_10()))
                        .py(px(theme::layout::space_6()))
                        .text_size(crate::ui_tokens::TEXT_LABEL)
                        .child(format!("[image: {fallback}]"))
                        .into_any_element()
                }),
        )
        .into_any_element()
}

/// A filesystem-safe note stem from an article title.
fn clip_stem(title: &str) -> String {
    let cleaned: String = title
        .chars()
        .map(|ch| {
            if matches!(
                ch,
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '#'
            ) {
                ' '
            } else {
                ch
            }
        })
        .collect();
    let stem: String = cleaned
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(80)
        .collect();
    let stem = stem.trim().trim_end_matches('.').to_string();
    if stem.is_empty() {
        "Web clipping".to_string()
    } else {
        stem
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn clip_stem_sanitizes_titles() {
        assert_eq!(clip_stem("A/B: C? \"D\""), "A B C D");
        assert_eq!(clip_stem("   "), "Web clipping");
        assert_eq!(clip_stem("Reader Mode, Honestly"), "Reader Mode, Honestly");
    }

    #[test]
    fn preview_store_queues_once_and_respects_the_toggle() {
        let mut store = PreviewStore::default();
        let (preview, queued) = store.preview_for("https://example.com/a", true);
        assert!(preview.is_none() && queued);
        let (_, queued) = store.preview_for("https://example.com/a", true);
        assert!(!queued, "already pending");
        let (_, queued) = store.preview_for("https://example.com/b", false);
        assert!(!queued, "fetching disabled");
        store.failed.insert("https://example.com/c".to_string());
        let (_, queued) = store.preview_for("https://example.com/c", true);
        assert!(!queued, "failed this session");
    }
}

impl NotesApp {
    /// SHOT_WEB_VIEWER=1: the reader pane seeded with the fixture
    /// article run through the real extractor (no network), for the
    /// Wave 10 screenshot. In-memory only.
    pub(super) fn seed_web_viewer_shot(&mut self, cx: &mut Context<Self>) {
        let article = web::extract_article(web::FIXTURE_URL, web::FIXTURE_HTML);
        self.web_previews.borrow_mut().entries.insert(
            web::FIXTURE_URL.to_string(),
            CacheEntry {
                url: web::FIXTURE_URL.to_string(),
                final_url: web::FIXTURE_URL.to_string(),
                fetched_at: web::now_secs(),
                preview: article.preview(),
                article: Some(article.clone()),
            },
        );
        let address = cx.new(|cx| {
            let mut field =
                TextField::new(cx).with_placeholder("Enter a web address — example.com/post");
            field.set_content(web::FIXTURE_URL, cx);
            field
        });
        self.web_pane = Some(WebPane {
            history: vec![
                "https://example.com/".to_string(),
                web::FIXTURE_URL.to_string(),
            ],
            at: 1,
            state: WebState::Ready {
                article: Box::new(article),
                final_url: web::FIXTURE_URL.to_string(),
                cached: false,
            },
            address,
            generation: 0,
        });
    }

    /// SHOT_LINK_CARD=1: a note whose bookmark block paints enriched
    /// from a seeded preview (the fixture page's metadata), for the
    /// Wave 10 screenshot. In-memory only; no fetch is queued
    /// because the seeded entry is fresh.
    pub(super) fn seed_link_card_shot(&mut self, cx: &mut Context<Self>) {
        let preview = web::preview_from_html(web::FIXTURE_URL, web::FIXTURE_HTML);
        self.web_previews.borrow_mut().entries.insert(
            web::FIXTURE_URL.to_string(),
            CacheEntry {
                url: web::FIXTURE_URL.to_string(),
                final_url: web::FIXTURE_URL.to_string(),
                fetched_at: web::now_secs(),
                preview,
                article: None,
            },
        );
        let title = "Reading list".to_string();
        let source = format!(
            "# {title}\n\nSaved for the weekend — the reader-mode piece:\n\n<{}>\n\n\
             Ctrl+click the card (or the link) to read it in the web viewer; \
             plain click opens the browser.\n",
            web::FIXTURE_URL
        );
        let note = self.notes.len();
        self.notes.push(Note {
            id: NoteId::next(),
            title,
            source,
            frontmatter: None,
            folder: None,
            path: None,
        });
        self.show(note, cx);
    }
}
