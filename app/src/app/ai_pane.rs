//! `NotesApp` methods: the AI panel (Wave 13) — semantic search,
//! auto-tagging suggestions, and bring-your-own-key chat.
//!
//! Three tabs, three honesty rules:
//! * **Semantic** runs entirely on-device over `crate::semantic`
//!   (TF-IDF cosine today; the module documents the swap-in API for a
//!   dense-embedding backend). No network, ever.
//! * **Tags** only ever *suggests*. Accepting writes the tag through
//!   the properties machinery like any other edit; rejecting hides the
//!   suggestion for the session. Nothing auto-applies.
//! * **Chat** is off until enabled with a key in Settings → AI
//!   (`crate::ai`); the disabled / no-key states say so instead of
//!   painting a dead input. A question sends the top retrieved note
//!   excerpts, and the panel names them.

use super::*;
use crate::ai::{AiStatus, ChatMessage};
use crate::secrets::SecretStore as _;

/// Key context for the chat input (Enter sends).
pub(super) const AI_CHAT_CONTEXT: &str = "MindVaultAiChat";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AiTab {
    Semantic,
    Chat,
    Tags,
}

/// Panel state. Session-only: chat history and rejected suggestions
/// are not persisted anywhere.
pub(super) struct AiPanelState {
    pub(super) tab: AiTab,
    pub(super) messages: Vec<ChatMessage>,
    /// Titles of the notes sent as context with the last question.
    pub(super) context_titles: Vec<String>,
    pub(super) busy: bool,
    pub(super) error: Option<String>,
    /// (note rel path, lowercased tag) suggestions rejected this session.
    pub(super) rejected: HashSet<(String, String)>,
    /// Cached keychain probe: `Ok(true)` key saved, `Ok(false)` none,
    /// `Err` store unavailable. `None` = not probed yet (a disabled
    /// panel never probes). Invalidated on save/delete/toggle.
    pub(super) key_state: std::cell::RefCell<Option<Result<bool, String>>>,
    /// Semantic index cache keyed like the search engine's sync key.
    pub(super) index_cache: std::cell::RefCell<Option<(u64, crate::semantic::SemanticIndex)>>,
}

impl Default for AiPanelState {
    fn default() -> Self {
        Self {
            tab: AiTab::Semantic,
            messages: Vec::new(),
            context_titles: Vec::new(),
            busy: false,
            error: None,
            rejected: HashSet::new(),
            key_state: std::cell::RefCell::new(None),
            index_cache: std::cell::RefCell::new(None),
        }
    }
}

impl NotesApp {
    // ---- semantic index plumbing ------------------------------------------

    /// Run `f` over the semantic index, rebuilding it when the vault
    /// changed (index revision / note count / loaded-buffer hash —
    /// the same sync key shape as ranked search).
    pub(super) fn with_semantic_index<R>(
        &self,
        f: impl FnOnce(&crate::semantic::SemanticIndex) -> R,
    ) -> R {
        let mut key = self.index.revision().wrapping_mul(0x9e37_79b9_7f4a_7c15);
        key ^= (self.notes.len() as u64).rotate_left(17);
        for note in &self.notes {
            if !note.source.is_empty() {
                for &byte in note.source.as_bytes() {
                    key = (key ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
                }
            }
        }
        let mut cache = self.ai_panel.index_cache.borrow_mut();
        let stale = cache.as_ref().is_none_or(|(cached, _)| *cached != key);
        if stale {
            let root = self.vault_path.as_deref();
            let no_tags: Vec<String> = Vec::new();
            let mut rels: Vec<String> = Vec::with_capacity(self.notes.len());
            for note in &self.notes {
                rels.push(match &note.path {
                    Some(path) => crate::search::rel_path(root, path),
                    None => note.title.clone(),
                });
            }
            let mut docs: Vec<crate::semantic::SemanticDoc<'_>> = Vec::new();
            for (index, note) in self.notes.iter().enumerate() {
                if self.path_excluded(note.path.as_deref()) {
                    continue;
                }
                let indexed = note.path.as_deref().and_then(|path| self.index.get(path));
                let loaded = self.open.contains_key(&index)
                    || !note.source.is_empty()
                    || self.dirty.contains(&index);
                match (indexed, loaded) {
                    (Some(entry), false) => docs.push(crate::semantic::SemanticDoc {
                        path: &entry.path,
                        rel_path: &rels[index],
                        title: &entry.title,
                        body: crate::semantic::BodyRef::Shared(&entry.body),
                        tags: &entry.tags,
                    }),
                    _ => docs.push(crate::semantic::SemanticDoc {
                        path: note.path.as_deref().unwrap_or(Path::new("")),
                        rel_path: &rels[index],
                        title: &note.title,
                        body: crate::semantic::BodyRef::Borrowed(&note.source),
                        tags: indexed.map(|entry| &entry.tags).unwrap_or(&no_tags),
                    }),
                }
            }
            *cache = Some((key, crate::semantic::SemanticIndex::build(&docs)));
        }
        match cache.as_ref() {
            Some((_, index)) => f(index),
            None => f(&crate::semantic::SemanticIndex::default()),
        }
    }

    // ---- AI status / settings actions --------------------------------------

    /// Current chat status, probing the keychain only when enabled
    /// and configured (and caching the probe).
    pub(super) fn ai_status(&self) -> AiStatus {
        if self.settings.ai.enabled && self.ai_panel.key_state.borrow().is_none() {
            *self.ai_panel.key_state.borrow_mut() = Some(
                crate::secrets::KeyringStore
                    .get(crate::secrets::ai_username())
                    .map(|key| key.is_some_and(|key| !key.trim().is_empty())),
            );
        }
        let key = self
            .ai_panel
            .key_state
            .borrow()
            .clone()
            .unwrap_or(Ok(false));
        crate::ai::status(&self.settings.ai, &key)
    }

    pub(super) fn toggle_ai_enabled(&mut self, cx: &mut Context<Self>) {
        self.settings.ai.enabled = !self.settings.ai.enabled;
        *self.ai_panel.key_state.borrow_mut() = None;
        self.persist_state(cx);
        cx.notify();
    }

    /// Save the key typed in Settings → AI to the OS keychain, then
    /// clear the field: the key is never shown back or kept in memory
    /// beyond the write.
    pub(super) fn save_ai_key(&mut self, cx: &mut Context<Self>) {
        let key = self.ai_key_field.read(cx).content().trim().to_string();
        if key.is_empty() {
            self.show_notice("Paste an API key first", cx);
            return;
        }
        match crate::secrets::KeyringStore.set(crate::secrets::ai_username(), &key) {
            Ok(()) => {
                *self.ai_panel.key_state.borrow_mut() = Some(Ok(true));
                self.ai_key_field
                    .update(cx, |field, cx| field.set_content("", cx));
                self.show_notice("API key saved to the OS keychain", cx);
            }
            Err(error) => self.show_notice(error, cx),
        }
        cx.notify();
    }

    pub(super) fn delete_ai_key(&mut self, cx: &mut Context<Self>) {
        match crate::secrets::KeyringStore.delete(crate::secrets::ai_username()) {
            Ok(()) => {
                *self.ai_panel.key_state.borrow_mut() = Some(Ok(false));
                self.show_notice("API key removed from the OS keychain", cx);
            }
            Err(error) => self.show_notice(error, cx),
        }
        cx.notify();
    }

    // ---- chat ---------------------------------------------------------------

    pub(super) fn on_ai_chat_send(
        &mut self,
        _: &AiChatSend,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.send_ai_chat(cx);
    }

    pub(super) fn send_ai_chat(&mut self, cx: &mut Context<Self>) {
        if self.ai_panel.busy {
            return;
        }
        let question = self.ai_chat_input.read(cx).content().trim().to_string();
        if question.is_empty() {
            return;
        }
        if self.ai_status() != AiStatus::Ready {
            // The panel already explains why; don't queue a send that
            // cannot happen.
            cx.notify();
            return;
        }
        // Retrieve: top semantic hits become the context, named in UI.
        let hits = self
            .with_semantic_index(|index| index.search(&question, crate::ai::MAX_CONTEXT_CHUNKS));
        let mut chunks = Vec::new();
        for hit in &hits {
            let body = self
                .note_index_for_path(&hit.path)
                .and_then(|note| {
                    let loaded = self.notes.get(note).map(|n| n.source.clone());
                    match loaded {
                        Some(source) if !source.is_empty() => Some(source),
                        _ => self
                            .index
                            .get(&hit.path)
                            .map(|entry| entry.body.to_string()),
                    }
                })
                .unwrap_or_default();
            chunks.push(crate::ai::chunk(&hit.title, &hit.rel_path, &body));
        }
        self.ai_panel.context_titles = hits.iter().map(|hit| hit.title.clone()).collect();
        let messages = crate::ai::build_messages(&self.ai_panel.messages, &question, &chunks);
        self.ai_panel
            .messages
            .push(ChatMessage::new("user", question));
        self.ai_panel.busy = true;
        self.ai_panel.error = None;
        self.ai_chat_input
            .update(cx, |field, cx| field.set_content("", cx));
        cx.notify();

        let settings = self.settings.ai.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    use crate::ai::ChatTransport as _;
                    let key = crate::secrets::KeyringStore
                        .get(crate::secrets::ai_username())?
                        .filter(|key| !key.trim().is_empty())
                        .ok_or_else(|| {
                            "No API key in the OS keychain. Add one in Settings → AI.".to_string()
                        })?;
                    crate::ai::CurlTransport.complete(&settings, &key, &messages)
                })
                .await;
            this.update(cx, |this, cx| {
                this.ai_panel.busy = false;
                match result {
                    Ok(reply) => this
                        .ai_panel
                        .messages
                        .push(ChatMessage::new("assistant", reply)),
                    Err(error) => this.ai_panel.error = Some(error),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn clear_ai_chat(&mut self, cx: &mut Context<Self>) {
        self.ai_panel.messages.clear();
        self.ai_panel.context_titles.clear();
        self.ai_panel.error = None;
        cx.notify();
    }

    // ---- tag suggestions ------------------------------------------------------

    /// Accept one suggestion: merge it into the note's frontmatter
    /// `tags:` through the properties machinery (an ordinary edit —
    /// dirty, autosaved, undoable via the note's history). This is
    /// the only path from suggestion to note; nothing auto-applies.
    pub(super) fn accept_tag_suggestion(&mut self, note: usize, tag: &str, cx: &mut Context<Self>) {
        self.ensure_loaded(note);
        let block = self
            .notes
            .get(note)
            .and_then(|current| current.frontmatter.clone());
        let props = crate::properties::parse(block.as_deref());
        let existing = props.iter().position(|prop| prop.key == "tags");
        let result = match existing {
            Some(index) => {
                let mut tags = match &props[index].value {
                    crate::properties::PropValue::Tags(tags)
                    | crate::properties::PropValue::List(tags) => tags.clone(),
                    crate::properties::PropValue::Text(text) => vec![text.clone()],
                    crate::properties::PropValue::Number(_)
                    | crate::properties::PropValue::Bool(_)
                    | crate::properties::PropValue::Date(_)
                    | crate::properties::PropValue::Empty
                    | crate::properties::PropValue::Raw(_) => Vec::new(),
                };
                if !tags.iter().any(|t| t.eq_ignore_ascii_case(tag)) {
                    tags.push(tag.to_string());
                }
                crate::properties::set_at(
                    block.as_deref(),
                    index,
                    &crate::properties::PropValue::Tags(tags),
                )
            }
            None => crate::properties::add(
                block.as_deref(),
                "tags",
                &crate::properties::PropValue::Tags(vec![tag.to_string()]),
            ),
        };
        match result {
            Ok(block) => {
                self.apply_property_block(note, block, cx);
                self.show_notice(format!("Tag #{tag} added"), cx);
            }
            Err(error) => self.show_notice(error, cx),
        }
        cx.notify();
    }

    pub(super) fn reject_tag_suggestion(
        &mut self,
        rel_path: &str,
        tag: &str,
        cx: &mut Context<Self>,
    ) {
        self.ai_panel
            .rejected
            .insert((rel_path.to_string(), tag.to_lowercase()));
        cx.notify();
    }

    // ---- panel painting -------------------------------------------------------

    pub(super) fn ai_panel(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let tab = self.ai_panel.tab;
        let segment =
            |id: &'static str, label: &'static str, target: AiTab, cx: &mut Context<Self>| {
                let active = tab == target;
                gpui::div()
                    .id(id)
                    .flex_1()
                    .py(px(theme::layout::space_4()))
                    .rounded(px(theme::corner::radius(6.0)))
                    .text_center()
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(if active { theme.text } else { theme.text_muted })
                    .when(active, |el| el.bg(theme.element_hover))
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.element_hover))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ai_panel.tab = target;
                        cx.notify();
                    }))
                    .child(label)
            };
        let tabs = stack::row()
            .flex_none()
            .gap(px(theme::layout::space_2()))
            .mx(px(theme::layout::space_10()))
            .mt(px(theme::layout::space_8()))
            .mb(px(theme::layout::space_6()))
            .p(px(theme::layout::space_2()))
            .rounded(px(theme::corner::radius(8.0)))
            .bg(theme.surface_raised)
            .child(segment("ai-tab-semantic", "Semantic", AiTab::Semantic, cx))
            .child(segment("ai-tab-chat", "Chat", AiTab::Chat, cx))
            .child(segment("ai-tab-tags", "Tags", AiTab::Tags, cx));

        let body = match tab {
            AiTab::Semantic => self.semantic_tab(theme, cx),
            AiTab::Chat => self.ai_chat_tab(theme, cx),
            AiTab::Tags => self.tag_suggestions_tab(theme, cx),
        };
        stack::column()
            .flex_1()
            .min_h_0()
            .child(tabs)
            .child(body)
            .into_any_element()
    }

    fn semantic_tab(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let query = self.semantic_query.read(cx).content().to_string();
        let field = stack::column()
            .flex_none()
            .px(px(theme::layout::space_10()))
            .pb(px(theme::layout::space_6()))
            .child(self.semantic_query.clone());
        if query.trim().is_empty() {
            // Empty query: related notes for the active note, so the
            // tab is useful before typing anything.
            let related = self.active_note().and_then(|note| {
                let path = self.notes.get(note)?.path.clone()?;
                let title = self.notes.get(note)?.title.clone();
                let hits = self.with_semantic_index(|index| index.related(&path, 12));
                Some((title, hits))
            });
            let mut col = stack::column().flex_1().min_h_0().child(field);
            match related {
                Some((title, hits)) if !hits.is_empty() => {
                    col = col.child(shell::hint(
                        theme,
                        format!("Related to “{title}” — or describe what you're looking for above. Runs fully on-device."),
                    ));
                    col = col.child(self.semantic_hit_list(theme, hits, cx));
                }
                _ => {
                    col = col.child(shell::hint(
                        theme,
                        "Describe what you're looking for in plain words — meaning, not just keywords. Runs fully on-device; nothing leaves the vault.",
                    ));
                }
            }
            return col.into_any_element();
        }
        let (doc_count, hits) =
            self.with_semantic_index(|index| (index.doc_count(), index.search(query.trim(), 30)));
        let mut col = stack::column().flex_1().min_h_0().child(field);
        if hits.is_empty() {
            col = col.child(
                theme
                    .empty_state(
                        glyph::Sparkles,
                        "No related notes",
                        "Try different words — this matches meaning, not exact text.",
                    )
                    .into_any_element(),
            );
        } else {
            col = col.child(shell::hint(
                theme,
                format!(
                    "{} related note{} across {doc_count} indexed, ranked by similarity. On-device only.",
                    hits.len(),
                    if hits.len() == 1 { "" } else { "s" }
                ),
            ));
            col = col.child(self.semantic_hit_list(theme, hits, cx));
        }
        col.into_any_element()
    }

    fn semantic_hit_list(
        &self,
        theme: &Theme,
        hits: Vec<crate::semantic::SemanticHit>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut list = stack::column()
            .gap(px(theme::layout::space_1()))
            .px(px(theme::layout::space_6()))
            .pb(px(theme::layout::space_6()));
        for (row, hit) in hits.into_iter().enumerate() {
            let note = self.note_index_for_path(&hit.path);
            let folder = hit
                .rel_path
                .rsplit_once('/')
                .map(|(dir, _)| dir.to_string())
                .unwrap_or_else(|| "Vault root".into());
            let pct = (hit.score * 100.0).round() as i32;
            let mut item = shell::item(theme, ("semantic", row))
                .flex_col()
                .items_start()
                .gap(px(theme::layout::space_2()))
                .px(px(theme::layout::space_8()))
                .py(px(theme::layout::space_6()))
                .child(
                    stack::row()
                        .w_full()
                        .gap(px(theme::layout::space_6()))
                        .items_center()
                        .min_w_0()
                        .child(
                            theme
                                .icon(glyph::File)
                                .size(crate::ui_tokens::icon_13())
                                .flex_none()
                                .text_color(theme.text_faint),
                        )
                        .child(
                            gpui::div()
                                .flex_1()
                                .min_w_0()
                                .text_size(crate::ui_tokens::TEXT_BODY)
                                .text_color(theme.text)
                                .child(hit.title.clone()),
                        )
                        .child(shell::text(
                            TextStyle::Caption2,
                            theme.text_faint,
                            format!("{pct}%"),
                        )),
                )
                .child(shell::text(
                    TextStyle::Caption2,
                    theme.text_faint,
                    if hit.matched_terms.is_empty() {
                        folder
                    } else {
                        format!("{folder} · {}", hit.matched_terms.join(", "))
                    },
                ));
            if !hit.snippet.is_empty() {
                item = item.child(
                    gpui::div()
                        .w_full()
                        .pl(px(theme::layout::space_19()))
                        .child(shell::text(
                            TextStyle::Caption,
                            theme.text_muted,
                            hit.snippet,
                        )),
                );
            }
            if let Some(note) = note {
                item = item.on_click(cx.listener(move |this, _, _, cx| this.show(note, cx)));
            }
            list = list.child(item);
        }
        scroll::pane("semantic-results-scroll", Axes::Vertical)
            .flex_1()
            .min_h_0()
            .child(list)
            .into_any_element()
    }

    fn ai_chat_tab(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let status = self.ai_status();
        if status != AiStatus::Ready {
            return stack::column()
                .flex_1()
                .min_h_0()
                .child(
                    theme
                        .empty_state(glyph::Sparkles, "AI chat", status.message())
                        .into_any_element(),
                )
                .child(
                    stack::row().justify_center().child(
                        theme
                            .button("Open AI settings", ButtonStyle::Secondary, None)
                            .id("ai-open-settings")
                            .tooltip(|window, cx| {
                                Tooltip::text("Settings → AI: endpoint, model, key", window, cx)
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings.open = true;
                                this.settings.tab = crate::settings::SettingsTab::Ai;
                                cx.notify();
                            })),
                    ),
                )
                .into_any_element();
        }

        let mut transcript = stack::column()
            .gap(px(theme::layout::space_8()))
            .px(px(theme::layout::space_10()))
            .py(px(theme::layout::space_8()));
        if self.ai_panel.messages.is_empty() {
            transcript = transcript.child(shell::hint(
                theme,
                format!(
                    "Ask about your vault. The most relevant notes are sent as context to {} ({}) — and named here when they are.",
                    self.settings.ai.model, self.settings.ai.endpoint
                ),
            ));
        }
        for message in &self.ai_panel.messages {
            let mine = message.role == "user";
            transcript = transcript.child(
                stack::column()
                    .gap(px(theme::layout::space_2()))
                    .child(shell::text(
                        TextStyle::Caption2,
                        theme.text_faint,
                        if mine { "You" } else { "Assistant" },
                    ))
                    .child(
                        gpui::div()
                            .text_size(crate::ui_tokens::TEXT_BODY)
                            .text_color(theme.text)
                            .child(message.content.clone()),
                    ),
            );
        }
        if !self.ai_panel.context_titles.is_empty() {
            transcript = transcript.child(shell::text(
                TextStyle::Caption2,
                theme.text_faint,
                format!("Context sent: {}", self.ai_panel.context_titles.join(", ")),
            ));
        }
        if self.ai_panel.busy {
            transcript = transcript.child(shell::hint(theme, "Waiting for the endpoint…"));
        }
        if let Some(error) = &self.ai_panel.error {
            transcript = transcript.child(shell::text(
                TextStyle::Caption,
                theme.text_muted,
                format!("Failed: {error}"),
            ));
        }

        let busy = self.ai_panel.busy;
        stack::column()
            .flex_1()
            .min_h_0()
            .child(
                scroll::pane("ai-chat-scroll", Axes::Vertical)
                    .flex_1()
                    .min_h_0()
                    .child(transcript),
            )
            .child(
                stack::row()
                    .flex_none()
                    .items_center()
                    .gap(px(theme::layout::space_4()))
                    .px(px(theme::layout::space_10()))
                    .py(px(theme::layout::space_8()))
                    .child(
                        stack::column()
                            .flex_1()
                            .min_w_0()
                            .child(self.ai_chat_input.clone()),
                    )
                    .child(
                        theme
                            .button(
                                if busy { "Sending…" } else { "Send" },
                                ButtonStyle::Prominent,
                                None,
                            )
                            .id("ai-chat-send")
                            .tooltip(|window, cx| {
                                Tooltip::text(
                                    "Send (Enter) with retrieved note context",
                                    window,
                                    cx,
                                )
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.send_ai_chat(cx))),
                    )
                    .child(
                        shell::icon(theme, self.painter, "ai-chat-clear", glyph::Trash, false)
                            .id("ai-chat-clear")
                            .tooltip(|window, cx| Tooltip::text("Clear conversation", window, cx))
                            .on_click(cx.listener(|this, _, _, cx| this.clear_ai_chat(cx))),
                    ),
            )
            .into_any_element()
    }

    fn tag_suggestions_tab(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(note) = self.active_note() else {
            return shell::hint(theme, "Open a note to see tag suggestions for it.")
                .into_any_element();
        };
        let Some(current) = self.notes.get(note) else {
            return gpui::div().into_any_element();
        };
        let title = current.title.clone();
        let rel_path = match &current.path {
            Some(path) => crate::search::rel_path(self.vault_path.as_deref(), path),
            None => title.clone(),
        };
        let suggestions = match &current.path {
            Some(path) => self.with_semantic_index(|index| index.suggest_tags(path, 12)),
            None => Vec::new(),
        };
        let rejected = &self.ai_panel.rejected;
        let suggestions: Vec<_> = suggestions
            .into_iter()
            .filter(|s| !rejected.contains(&(rel_path.clone(), s.tag.to_lowercase())))
            .collect();

        let mut col = stack::column().flex_1().min_h_0().child(shell::hint(
            theme,
            format!(
                "Tags similar notes carry, suggested for “{title}”. Nothing is applied until you accept it."
            ),
        ));
        if suggestions.is_empty() {
            col = col.child(
                theme
                    .empty_state(
                        glyph::Tag,
                        "No suggestions",
                        "Similar notes carry no tags this note is missing.",
                    )
                    .into_any_element(),
            );
            return col.into_any_element();
        }
        let mut list = stack::column()
            .gap(px(theme::layout::space_1()))
            .px(px(theme::layout::space_6()))
            .pb(px(theme::layout::space_6()));
        for (row, suggestion) in suggestions.into_iter().enumerate() {
            let pct = (suggestion.score * 100.0).round() as i32;
            let accept_tag = suggestion.tag.clone();
            let reject_tag = suggestion.tag.clone();
            let reject_rel = rel_path.clone();
            list = list.child(
                shell::item(theme, ("tag-suggestion", row))
                    .flex_col()
                    .items_start()
                    .gap(px(theme::layout::space_2()))
                    .px(px(theme::layout::space_8()))
                    .py(px(theme::layout::space_6()))
                    .child(
                        stack::row()
                            .w_full()
                            .items_center()
                            .gap(px(theme::layout::space_6()))
                            .child(
                                gpui::div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(crate::ui_tokens::TEXT_BODY)
                                    .text_color(theme.text)
                                    .child(format!("#{}", suggestion.tag)),
                            )
                            .child(shell::text(
                                TextStyle::Caption2,
                                theme.text_faint,
                                format!("{pct}%"),
                            ))
                            .child(
                                theme
                                    .button("Accept", ButtonStyle::Secondary, None)
                                    .id(("tag-accept", row))
                                    .tooltip(|window, cx| {
                                        Tooltip::text("Add this tag to the note", window, cx)
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.accept_tag_suggestion(note, &accept_tag, cx)
                                    })),
                            )
                            .child(
                                shell::icon(
                                    theme,
                                    self.painter,
                                    format!("tag-reject-{row}"),
                                    glyph::X,
                                    false,
                                )
                                .id(("tag-reject", row))
                                .tooltip(|window, cx| {
                                    Tooltip::text("Dismiss this suggestion", window, cx)
                                })
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.reject_tag_suggestion(&reject_rel, &reject_tag, cx)
                                    },
                                )),
                            ),
                    )
                    .child(shell::text(
                        TextStyle::Caption2,
                        theme.text_faint,
                        format!(
                            "Used by {} similar note{}",
                            suggestion.supporting_notes,
                            if suggestion.supporting_notes == 1 {
                                ""
                            } else {
                                "s"
                            }
                        ),
                    )),
            );
        }
        col.child(
            scroll::pane("tag-suggestions-scroll", Axes::Vertical)
                .flex_1()
                .min_h_0()
                .child(list),
        )
        .into_any_element()
    }
}

/// Settings → AI section (rendered from `settings.rs` dispatch).
pub(crate) fn render_ai_settings(
    app: &NotesApp,
    theme: &Theme,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let ai = &app.settings().ai;
    let connection_open = ai.enabled || crate::settings::disclosure_open(app, "ai-connection");
    let mut chat_rows: Vec<AnyElement> = vec![
        crate::settings::setting_row(
            theme,
            "Enable AI chat",
            "Off by default. Questions send the most relevant note excerpts to your endpoint.",
            toggle(
                theme,
                ai.enabled,
                "ai-enabled-toggle",
                cx.listener(|this, _, _, cx| this.toggle_ai_enabled(cx)),
            ),
        ),
        crate::settings::disclosure_row(
            theme,
            "ai-connection-toggle",
            "Connection",
            "Endpoint, model and API key.",
            connection_open,
            cx.listener(|this, _, _, cx| this.toggle_disclosure("ai-connection", cx)),
        ),
    ];
    if connection_open {
        chat_rows.extend([
                crate::settings::setting_row(
            theme,
            "Endpoint",
            "OpenAI-compatible base URL for your provider or local model server.",
            stack::column().w(px(theme::layout::WIDTH_320)).child(app.ai_endpoint_field.clone()).into_any_element(),
        ),
                crate::settings::setting_row(
            theme,
            "Model",
            "Model name as your endpoint knows it.",
            stack::column().w(px(theme::layout::WIDTH_320)).child(app.ai_model_field.clone()).into_any_element(),
        ),
                crate::settings::setting_row(
            theme,
            "API key",
            "Stored in the OS keychain only, and never shown back. Saving replaces any previous key.",
            stack::row()
                .items_center()
                .gap(px(theme::layout::space_6()))
                .child(stack::column().w(px(theme::layout::WIDTH_220)).child(app.ai_key_field.clone()))
                .child(
                    theme
                        .button("Save key", ButtonStyle::Secondary, None)
                        .id("ai-save-key")
                        .tooltip(|window, cx| {
                            Tooltip::text("Save the key to the OS keychain", window, cx)
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.save_ai_key(cx))),
                )
                .child(
                    theme
                        .button("Remove", ButtonStyle::Secondary, None)
                        .id("ai-delete-key")
                        .tooltip(|window, cx| {
                            Tooltip::text("Delete the saved key from the OS keychain", window, cx)
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.delete_ai_key(cx))),
                )
                .into_any_element(),
                ),
        ]);
    }
    stack::column()
        .gap(px(theme::layout::space_0()))
        .child(crate::settings::group_header(
            theme,
            "Semantic search",
            None,
            Some("Runs fully on-device: no account, no key, no network."),
        ))
        .child(crate::settings::group_card(theme, [
            crate::settings::group_text_row(
                theme,
                "Semantic search and tag suggestions are always available from the AI panel.",
            ),
        ]))
        .child(crate::settings::group_header(
            theme,
            "AI chat (bring your own key)",
            None,
            None,
        ))
        .child(crate::settings::group_card(theme, chat_rows))
        .child(crate::settings::group_footnote(
            theme,
            "The panel names what was sent with each question. Endpoint examples: https://api.openai.com/v1, or http://localhost:11434/v1 for a local model server. The API key lives in the OS keychain only \u{2014} never in the vault or settings file.",
        ))
        .into_any_element()
}

fn toggle(
    theme: &Theme,
    enabled: bool,
    id: &'static str,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    gpui::div()
        .id(id)
        .w(px(theme::layout::WIDTH_40))
        .h(px(theme::layout::HEIGHT_22))
        .rounded(px(theme::corner::radius(11.0)))
        .bg(if enabled {
            theme.accent
        } else {
            theme.surface_raised
        })
        .border_1()
        .border_color(theme.border)
        .cursor_pointer()
        .tooltip(|window, cx| Tooltip::text("Toggle AI chat", window, cx))
        .on_click(on_click)
        .child(
            gpui::div()
                .w(px(theme::layout::WIDTH_16))
                .h(px(theme::layout::HEIGHT_16))
                .mt(px(theme::layout::space_2()))
                .ml(if enabled {
                    px(theme::layout::LENGTH_20)
                } else {
                    px(theme::layout::LENGTH_2)
                })
                .rounded(px(theme::corner::radius(8.0)))
                .bg(theme.text),
        )
        .into_any_element()
}
