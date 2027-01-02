//! `NotesApp` methods: inspector.
//! Split mechanically from `app.rs` (Wave 7 architecture);
//! the methods are unchanged, only their visibility widened to
//! `pub(super)` so sibling modules and `app.rs` can call them.

use super::*;

impl NotesApp {
    // ---- links pane -------------------------------------------------------
    //
    // Outgoing links of the current note (grouped, unresolved ones
    // offering creation) and unlinked mentions of it elsewhere, each
    // with a one-click linkify. The pure half is `crate::links_pane`;
    // this is the data assembly, the painting (the inspector's
    // existing scroll pane and shell rows, as the backlinks/tags
    // panes use), and the writes.

    /// `#tag` rows for the editor's tag menu: the vault's tags from
    /// the same per-note lists the Tags pane paints, ranked by
    /// `crate::links_pane::tag_suggestions`.
    pub(crate) fn tag_suggestions(&self, query: &str) -> Vec<editor::TagSuggestion> {
        let mut per_note = self.note_tags();
        // The tag being typed is already in the active note's live
        // text, so its own list holds the partial (`#proj` while
        // typing toward `#project`): drop that one entry, or the
        // menu would offer the partial itself as the top row.
        let partial = query.trim().trim_start_matches('#');
        if !partial.is_empty()
            && let Some(active) = self.active_note()
            && let Some(tags) = per_note.get_mut(active)
        {
            tags.retain(|tag| !tag.eq_ignore_ascii_case(partial));
        }
        crate::links_pane::tag_suggestions(query, &per_note, 50)
            .into_iter()
            .map(|row| editor::TagSuggestion {
                label: format!("#{}", row.tag).into(),
                description: Some(
                    if row.count == 1 {
                        "1 note".to_string()
                    } else {
                        format!("{} notes", row.count)
                    }
                    .into(),
                ),
                tag: row.tag,
            })
            .collect()
    }

    /// A note's frontmatter aliases: the index's parse, plus the
    /// live frontmatter's, so an unsaved alias counts too.
    pub(super) fn note_aliases(&self, note: usize) -> Vec<String> {
        let mut aliases: Vec<String> = Vec::new();
        if let Some(current) = self.notes.get(note) {
            if let Some(path) = &current.path
                && let Some(entry) = self.index.get(path)
            {
                aliases.extend(entry.aliases.iter().cloned());
            }
            if let Some(raw) = &current.frontmatter {
                aliases.extend(crate::vault_index::parse_frontmatter_fields(raw).1);
            }
        }
        aliases
    }

    /// The Links pane's rows for `note`, from the cache when nothing
    /// they depend on has moved (see [`LinksCacheKey`]).
    pub(super) fn links_data(&self, note: usize) -> LinksData {
        let Some(current) = self.notes.get(note) else {
            return LinksData::default();
        };
        let key = LinksCacheKey {
            note,
            title: current.title.clone(),
            aliases: self.note_aliases(note),
            source_hash: crate::watcher::content_hash(current.source.as_bytes()),
            index_revision: self.index.revision(),
            index_building: self.index_building,
            notes: self
                .notes
                .iter()
                .map(|note| (note.title.clone(), note.path.clone()))
                .collect(),
            live: self
                .notes
                .iter()
                .enumerate()
                .filter(|(index, note)| {
                    self.open.contains_key(index)
                        || self.dirty.contains(index)
                        || note.path.is_none()
                })
                .map(|(index, note)| (index, crate::watcher::content_hash(note.source.as_bytes())))
                .collect(),
        };
        if let Some(cache) = self.links_cache.borrow().as_ref()
            && cache.key == key
        {
            return cache.data.clone();
        }
        let data = self.compute_links_data(note, &key.aliases);
        *self.links_cache.borrow_mut() = Some(LinksCache {
            key,
            data: data.clone(),
        });
        data
    }

    pub(super) fn compute_links_data(&self, note: usize, aliases: &[String]) -> LinksData {
        use crate::links_pane;

        let Some(current) = self.notes.get(note) else {
            return LinksData::default();
        };
        let candidates = self.wikilink_candidates();
        let current_dir = candidates
            .get(note)
            .and_then(|candidate| candidate.relative.as_deref())
            .map(|relative| {
                relative
                    .rsplit_once('/')
                    .map_or("", |(dir, _)| dir)
                    .to_string()
            });
        let outgoing = links_pane::outgoing(&current.source, &candidates, current_dir.as_deref());

        // Unlinked mentions: the index's bodies for notes at rest,
        // live buffers for open/dirty/file-less ones — the same
        // override rule search and the Tags pane use.
        let names = links_pane::mention_names(&current.title, aliases);
        let mut mentions: Vec<MentionRow> = Vec::new();
        for (index, other) in self.notes.iter().enumerate() {
            if index == note {
                continue;
            }
            let live = self.open.contains_key(&index)
                || self.dirty.contains(&index)
                || other.path.is_none();
            let body: &str = if live {
                &other.source
            } else if let Some(entry) = other.path.as_deref().and_then(|path| self.index.get(path))
            {
                &entry.body
            } else if !other.source.is_empty() {
                &other.source
            } else {
                continue;
            };
            mentions.extend(
                links_pane::find_mentions(body, &names)
                    .into_iter()
                    .map(|mention| MentionRow {
                        source: index,
                        mention,
                    }),
            );
        }
        mentions.sort_by(|a, b| {
            self.notes[a.source]
                .title
                .to_lowercase()
                .cmp(&self.notes[b.source].title.to_lowercase())
                .then_with(|| a.mention.start.cmp(&b.mention.start))
        });
        let mentions_total = mentions.len();
        // A pane, not a report: cap the rows painted per frame. The
        // total is shown, and linkifying works through the list.
        mentions.truncate(200);
        LinksData {
            outgoing,
            mentions,
            mentions_total,
        }
    }

    // ---- related notes (local-first AI) ---------------------------------
    //
    // On-device hashing TF-IDF embeddings (`crate::local_ai`): the
    // index syncs incrementally when this pane paints — only notes
    // whose content hash moved are re-embedded, bodies of unchanged
    // notes are never cloned — and persists to
    // `<vault>/.mindvault/local-ai-index.json` when it changes.
    // The fingerprint gates the whole sync so repaints are free.

    /// Stable index key for a note: vault-relative path when it has
    /// one (survives the vault moving), else a session key.
    fn local_ai_key(&self, note: usize) -> String {
        match self.notes.get(note).and_then(|note| note.path.as_deref()) {
            Some(path) => match self
                .vault_path
                .as_deref()
                .and_then(|vault| path.strip_prefix(vault).ok())
            {
                Some(relative) => relative.to_string_lossy().replace('\\', "/"),
                None => path.to_string_lossy().to_string(),
            },
            None => format!(
                "untitled:{note}:{}",
                self.notes.get(note).map_or("", |note| note.title.as_str())
            ),
        }
    }

    /// Related rows for `note` plus `(indexed notes, persist error)`.
    /// Syncs/persists the embedding index first when anything it
    /// depends on moved since the last paint.
    pub(super) fn related_data(
        &self,
        note: usize,
    ) -> (
        Vec<(usize, crate::local_ai::Related)>,
        usize,
        Option<String>,
    ) {
        use crate::local_ai;

        // Safe mode: no embedding sync/cloning at all (v0.0.11
        // crash-hardening; see `crate::suggest::safe_mode`).
        if crate::suggest::safe_mode() {
            return (Vec::new(), 0, None);
        }

        // Fingerprint: index revision (saved notes), note identity,
        // and the exact live buffers the index has not seen — the
        // same contract as the Links/Tags caches.
        let mut fingerprint =
            fingerprint_usize(0xcbf2_9ce4_8422_2325, self.index.revision() as usize);
        fingerprint = fingerprint_bytes(
            fingerprint,
            self.vault_path
                .as_deref()
                .map_or(&[][..], |path| path.as_os_str().as_encoded_bytes()),
        );
        for (at, entry) in self.notes.iter().enumerate() {
            fingerprint = fingerprint_bytes(fingerprint, entry.title.as_bytes());
            if let Some(path) = &entry.path {
                fingerprint = fingerprint_bytes(fingerprint, path.as_os_str().as_encoded_bytes());
            }
            let live =
                self.open.contains_key(&at) || self.dirty.contains(&at) || entry.path.is_none();
            if live {
                fingerprint = fingerprint_usize(
                    fingerprint,
                    crate::watcher::content_hash(entry.source.as_bytes()) as usize,
                );
            }
        }

        let mut cache = self.local_ai.borrow_mut();
        if cache.fingerprint != fingerprint {
            // First paint for this vault: seed from the persisted
            // index so unchanged notes are not re-embedded.
            if cache.loaded_for != self.vault_path {
                cache.index = match self.vault_path.as_deref() {
                    Some(vault) => {
                        local_ai::EmbeddingIndex::load(&local_ai::EmbeddingIndex::index_path(vault))
                    }
                    None => local_ai::EmbeddingIndex::new(),
                };
                cache.loaded_for.clone_from(&self.vault_path);
            }
            let mut inputs: Vec<local_ai::SyncDoc> = Vec::with_capacity(self.notes.len());
            let mut key_to_note = HashMap::new();
            // Clone caps (v0.0.11 crash-hardening): this sync runs
            // on the UI thread at paint time. Per-body cap matches
            // the embedder's own truncation, so embeddings are
            // unchanged; the total cap bounds one sync's cloned
            // bytes — deferred docs keep their old/absent row and
            // are picked up by a later sync.
            const MAX_RELATED_BODY_BYTES: usize = 256 * 1024;
            const MAX_RELATED_CLONE_BYTES: usize = 64 * 1024 * 1024;
            let mut cloned_bytes = 0usize;
            let mut deferred = 0usize;
            for (at, entry) in self.notes.iter().enumerate() {
                let key = self.local_ai_key(at);
                key_to_note.insert(key.clone(), at);
                let live =
                    self.open.contains_key(&at) || self.dirty.contains(&at) || entry.path.is_none();
                let body: &str = if live {
                    &entry.source
                } else if let Some(indexed) =
                    entry.path.as_deref().and_then(|path| self.index.get(path))
                {
                    &indexed.body
                } else {
                    &entry.source
                };
                let body = if body.len() > MAX_RELATED_BODY_BYTES {
                    let mut end = MAX_RELATED_BODY_BYTES;
                    while end > 0 && !body.is_char_boundary(end) {
                        end -= 1;
                    }
                    &body[..end]
                } else {
                    body
                };
                let hash = local_ai::input_hash(&entry.title, body);
                // Clone the body only when it actually changed.
                let changed = cache.index.hash_of(&key) != Some(hash);
                let body = if changed && cloned_bytes + body.len() <= MAX_RELATED_CLONE_BYTES {
                    cloned_bytes += body.len();
                    Some(body.to_string())
                } else {
                    if changed {
                        deferred += 1;
                    }
                    None
                };
                inputs.push(local_ai::SyncDoc {
                    key,
                    title: entry.title.clone(),
                    hash,
                    body,
                });
            }
            if deferred > 0 {
                crate::diagnostics::warn(
                    "related-notes sync deferred docs past clone cap",
                    &format!("{deferred} docs deferred, {cloned_bytes} bytes cloned"),
                );
            }
            let stats = cache.index.sync_hashed(&inputs);
            cache.key_to_note = key_to_note;
            cache.fingerprint = fingerprint;
            cache.rows = None;
            if stats.added + stats.updated + stats.removed > 0
                && let Some(vault) = self.vault_path.as_deref()
            {
                let path = local_ai::EmbeddingIndex::index_path(vault);
                cache.persist_error = cache
                    .index
                    .save(&path)
                    .err()
                    .map(|error| format!("Could not cache the local AI index: {error}"));
            }
        }
        let indexed = cache.index.len();
        let persist_error = cache.persist_error.clone();
        if let Some((cached_note, cached_fingerprint, rows)) = &cache.rows
            && *cached_note == note
            && *cached_fingerprint == fingerprint
        {
            return (rows.clone(), indexed, persist_error);
        }
        let key = self.local_ai_key(note);
        let rows: Vec<(usize, local_ai::Related)> = cache
            .index
            .related(&key, 12, 0.05)
            .into_iter()
            .filter_map(|row| {
                cache
                    .key_to_note
                    .get(&row.key)
                    .copied()
                    .filter(|at| *at != note)
                    .map(|at| (at, row))
            })
            .collect();
        cache.rows = Some((note, fingerprint, rows.clone()));
        (rows, indexed, persist_error)
    }

    pub(super) fn related_panel(
        &self,
        note: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut column = stack::column().gap(px(theme::layout::space_1()));
        if !self.core_plugin_enabled("related-notes") {
            return column
                .child(shell::hint(
                    theme,
                    "Related notes are off. Enable them in Settings → Core plugins.",
                ))
                .into_any_element();
        }
        column = column.child(
            stack::row()
                .items_center()
                .gap(px(theme::layout::space_6()))
                .px(px(theme::layout::space_6()))
                .pt(px(theme::layout::space_8()))
                .pb(px(theme::layout::space_2()))
                .child(
                    theme
                        .icon(glyph::Sparkles)
                        .size(crate::ui_tokens::icon_14())
                        .text_color(theme.accent),
                )
                .child(shell::text(
                    TextStyle::Callout,
                    theme.text,
                    "Related notes".to_string(),
                )),
        );
        if !self.settings.local_ai_enabled {
            column = column.child(self.link_suggestions_section(note, theme, cx));
            return column
                .child(shell::hint(
                    theme,
                    "Local AI is off. Turn it on to embed this vault on-device \
                     and find notes related to the open one — no cloud, no account.",
                ))
                .child(
                    stack::row().px(px(theme::layout::space_10())).child(
                        theme
                            .button("Enable local AI", ButtonStyle::Secondary, None)
                            .id("related-enable")
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_local_ai(cx))),
                    ),
                )
                .into_any_element();
        }
        let (rows, indexed, persist_error) = self.related_data(note);
        column = column.child(shell::hint(
            theme,
            format!(
                "On-device TF-IDF embeddings · {indexed} notes indexed · \
                 nothing leaves this machine. Matches shared words, not meaning."
            ),
        ));
        if self.index_building {
            column = column.child(shell::hint(
                theme,
                "Indexing the vault — related notes may be incomplete.",
            ));
        }
        if let Some(error) = persist_error {
            column = column.child(shell::hint(theme, error));
        }
        if rows.is_empty() {
            column = column.child(shell::hint(
                theme,
                if indexed <= 1 {
                    "Add more notes to the vault and related ones will appear here."
                } else {
                    "No notes share enough vocabulary with this one yet."
                },
            ));
        }
        for (row, (at, related)) in rows.iter().enumerate() {
            let at = *at;
            let percent = (related.score * 100.0).round() as i32;
            let mut item = shell::item(theme, ("related", row))
                .h(px(shell::TREE_ROW))
                .w_full()
                .min_w_0()
                .gap(px(theme::layout::space_6()))
                .pl(px(theme::layout::space_6()))
                .pr(px(theme::layout::space_10()))
                .child(
                    theme
                        .icon(glyph::FileText)
                        .size(crate::ui_tokens::icon_14())
                        .text_color(theme.text_muted),
                )
                .child(shell::line(theme, related.title.clone()))
                .child(
                    shell::text(TextStyle::Caption, theme.accent, format!("{percent}%"))
                        .flex_none(),
                );
            if !related.shared_terms.is_empty() {
                item = item.tooltip({
                    let terms = related.shared_terms.join(", ");
                    move |window, cx| Tooltip::text(format!("Shared terms: {terms}"), window, cx)
                });
            }
            column =
                column.child(item.on_click(cx.listener(move |this, _, _, cx| this.show(at, cx))));
            if !related.shared_terms.is_empty() {
                column = column.child(
                    stack::row()
                        .w_full()
                        .min_w_0()
                        .pl(px(theme::layout::space_26()))
                        .pr(px(theme::layout::space_10()))
                        .pb(px(theme::layout::space_3()))
                        .child(
                            shell::text(
                                TextStyle::Caption,
                                theme.text_muted,
                                related.shared_terms.join(" · "),
                            )
                            .flex_1()
                            .min_w_0()
                            .truncate(),
                        ),
                );
            }
        }
        column = column.child(self.link_suggestions_section(note, theme, cx));
        column.into_any_element()
    }

    pub(super) fn links_panel(
        &self,
        note: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::links_pane::OutgoingKind;

        let data = self.links_data(note);
        let header = |label: &str, count: usize| {
            stack::row()
                .items_center()
                .gap(px(theme::layout::space_6()))
                .px(px(theme::layout::space_6()))
                .pt(px(theme::layout::space_8()))
                .pb(px(theme::layout::space_4()))
                .child(shell::text(
                    TextStyle::Callout,
                    theme.text,
                    label.to_string(),
                ))
                .child(shell::text(
                    TextStyle::Caption,
                    theme.text_faint,
                    format!("{count}"),
                ))
        };
        let mut column = stack::column().gap(px(theme::layout::space_1()));

        if self.index_building {
            column = column.child(shell::hint(
                theme,
                "Indexing the vault — unlinked mentions may be incomplete.",
            ));
        }

        // Outgoing links, grouped by destination.
        column = column.child(header(
            "Outgoing links",
            data.outgoing.iter().map(|group| group.count).sum(),
        ));
        if data.outgoing.is_empty() {
            column = column.child(shell::hint(theme, "This note links nowhere yet."));
        }
        for (row, group) in data.outgoing.iter().enumerate() {
            let group = group.clone();
            let icon = match group.kind {
                OutgoingKind::Note(_) => glyph::FileText,
                OutgoingKind::Unresolved => glyph::FilePlus,
                OutgoingKind::Attachment => glyph::File,
                OutgoingKind::External => glyph::ExternalLink,
                OutgoingKind::SelfLink => glyph::Link2,
            };
            let detail = match group.kind {
                OutgoingKind::Unresolved => Some("Not created yet".to_string()),
                OutgoingKind::Attachment => Some("Attachment".to_string()),
                _ if !group.fragments.is_empty() => Some(
                    group
                        .fragments
                        .iter()
                        .map(|fragment| {
                            if fragment.starts_with('^') {
                                fragment.clone()
                            } else {
                                format!("#{fragment}")
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(", "),
                ),
                OutgoingKind::Note(_) | OutgoingKind::External | OutgoingKind::SelfLink => None,
            };
            let tooltip = group
                .destination
                .clone()
                .unwrap_or_else(|| group.target.clone());
            let mut item = shell::item(theme, ("outgoing", row))
                .h(px(shell::TREE_ROW))
                .gap(px(theme::layout::space_6()))
                .px(px(theme::layout::space_6()))
                .child(
                    theme
                        .icon(icon)
                        .size(crate::ui_tokens::icon_14())
                        .text_color(if group.kind == OutgoingKind::Unresolved {
                            theme.text_faint
                        } else {
                            theme.text_muted
                        }),
                )
                .child(shell::line(theme, group.label.clone()));
            if let Some(detail) = detail {
                item = item
                    .child(shell::text(TextStyle::Caption, theme.text_muted, detail).flex_none());
            }
            if group.count > 1 {
                item = item.child(
                    shell::text(
                        TextStyle::Caption,
                        theme.text_muted,
                        format!("{}", group.count),
                    )
                    .flex_none(),
                );
            }
            if group.kind == OutgoingKind::Unresolved {
                item =
                    item.child(shell::text(TextStyle::Caption, theme.accent, "Create").flex_none());
            }
            column = column.child(
                item.tooltip(move |window, cx| Tooltip::text(tooltip.clone(), window, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_outgoing(&group, window, cx)
                    })),
            );
        }

        // Unlinked mentions, grouped by the note holding them.
        column = column.child(header("Unlinked mentions", data.mentions_total));
        if data.mentions.is_empty() {
            column = column.child(shell::hint(theme, "No unlinked mentions of this note."));
        }
        let mut last_source: Option<usize> = None;
        for (row, mention_row) in data.mentions.iter().enumerate() {
            let source = mention_row.source;
            if last_source != Some(source) {
                last_source = Some(source);
                let count = data
                    .mentions
                    .iter()
                    .filter(|other| other.source == source)
                    .count();
                column = column.child(
                    shell::item(theme, ("mention-source", source))
                        .h(px(shell::TREE_ROW))
                        .gap(px(theme::layout::space_6()))
                        .px(px(theme::layout::space_6()))
                        .child(
                            theme
                                .icon(glyph::FileText)
                                .size(crate::ui_tokens::icon_14())
                                .text_color(theme.text_muted),
                        )
                        .child(shell::line(theme, self.notes[source].title.clone()))
                        .child(shell::text(
                            TextStyle::Caption,
                            theme.text_faint,
                            format!("{count}"),
                        ))
                        .on_click(cx.listener(move |this, _, _, cx| this.show(source, cx))),
                );
            }
            let mention = mention_row.mention.clone();
            let matched = mention.matched.clone();
            let start = mention.start;
            let source_title = self.notes[source].title.clone();
            column = column.child(
                stack::row()
                    .items_center()
                    .gap(px(theme::layout::space_4()))
                    .pl(px(theme::layout::space_20()))
                    .pr(px(theme::layout::space_2()))
                    .child(
                        shell::item(theme, ("mention", row))
                            .flex_1()
                            .min_w_0()
                            .h(px(shell::TREE_ROW))
                            .px(px(theme::layout::space_6()))
                            .child(shell::line(theme, mention.context.clone()))
                            .tooltip(move |window, cx| {
                                Tooltip::text(
                                    format!("Line {} in {source_title}", mention.line),
                                    window,
                                    cx,
                                )
                            })
                            .on_click(cx.listener(move |this, _, _, cx| this.show(source, cx))),
                    )
                    .child(
                        theme
                            .button("Link", ButtonStyle::Secondary, None)
                            .id(("mention-link", row))
                            .tooltip(|window, cx| {
                                Tooltip::text("Turn this mention into a link", window, cx)
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.linkify_mention(note, source, start, matched.clone(), cx)
                            })),
                    ),
            );
        }
        if data.mentions_total > data.mentions.len() {
            column = column.child(shell::hint(
                theme,
                format!(
                    "Showing the first {} of {} mentions.",
                    data.mentions.len(),
                    data.mentions_total
                ),
            ));
        }
        column.into_any_element()
    }

    /// A click on an outgoing row: open the note (landing on its
    /// fragment), create the unresolved note, open the attachment or
    /// the web destination — the same paths a clicked wikilink takes.
    pub(super) fn open_outgoing(
        &mut self,
        group: &crate::links_pane::OutgoingGroup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::links_pane::OutgoingKind;
        match group.kind {
            OutgoingKind::Note(index) => match &group.destination {
                Some(destination) => {
                    let target = markdown::Wikilink::new(destination.clone());
                    self.open_wikilink(&target, window, cx);
                }
                None => self.show(index, cx),
            },
            OutgoingKind::SelfLink => {
                if let Some(destination) = &group.destination {
                    let target = markdown::Wikilink::new(destination.clone());
                    self.open_wikilink(&target, window, cx);
                }
            }
            OutgoingKind::Unresolved => self.create_note_for_wikilink(&group.target, cx),
            OutgoingKind::Attachment => self.open_wikilink_attachment(&group.target, 0, cx),
            OutgoingKind::External => {
                cx.open_url(group.destination.as_deref().unwrap_or(&group.target))
            }
        }
    }

    /// Turn one unlinked mention in `source_note` into a wikilink to
    /// `target_note`. The occurrence is re-found in the note's
    /// current text first — if it moved or changed since the list
    /// was built, nothing is edited and the list refreshes.
    ///
    /// The write follows the rename-rewrite policy: a dirty buffer
    /// is edited in place and left dirty (autosave/recovery armed,
    /// nothing silently saved); a clean note is rewritten atomically
    /// with its previous version snapshotted, frontmatter verbatim;
    /// an unopened note is read from disk, rewritten in its body
    /// only, and written back the same way. A clean buffer whose
    /// file changed on disk since load is refused, not overwritten.
    pub(super) fn linkify_mention(
        &mut self,
        target_note: usize,
        source_note: usize,
        start: usize,
        matched: String,
        cx: &mut Context<Self>,
    ) {
        use crate::links_pane;

        if target_note == source_note
            || self.notes.get(target_note).is_none()
            || self.notes.get(source_note).is_none()
        {
            return;
        }
        let names = links_pane::mention_names(
            &self.notes[target_note].title.clone(),
            &self.note_aliases(target_note),
        );
        let candidates = self.wikilink_candidates();
        let target = crate::wikilinks::target_for(target_note, &candidates);
        let source_title = self.notes[source_note].title.clone();
        // Re-find and rewrite one occurrence in `body`.
        let rewrite = |body: &str| -> Option<String> {
            let mention = links_pane::find_mentions(body, &names)
                .into_iter()
                .find(|mention| mention.start == start && mention.matched == matched)?;
            links_pane::linkify(body, &mention, &target)
        };
        let stale = |this: &mut Self, cx: &mut Context<Self>| {
            *this.links_cache.borrow_mut() = None;
            this.show_notice(
                format!(
                    "That mention in {source_title} changed since the list was built; nothing was edited."
                ),
                cx,
            );
        };

        self.commit(source_note, cx);
        let dirty = self.dirty.contains(&source_note);
        let path = self.notes[source_note].path.clone();
        let loaded = self.open.contains_key(&source_note)
            || dirty
            || !self.notes[source_note].source.is_empty()
            || self.notes[source_note].frontmatter.is_some();

        if loaded {
            if !dirty
                && let Some(path) = &path
                && let Some(baseline) = self.disk_hashes.get(path).copied()
                && crate::watcher::disk_hash(path) != Some(baseline)
            {
                self.show_notice(
                    format!("{source_title} changed on disk; its mention was left alone."),
                    cx,
                );
                return;
            }
            let body = self.notes[source_note].source.clone();
            let Some(new_body) = rewrite(&body) else {
                stale(self, cx);
                return;
            };
            if dirty || path.is_none() {
                self.notes[source_note].source = new_body.clone();
                self.reload_open_document(source_note, &new_body, cx);
                // Marks dirty and arms autosave/recovery; a dirty
                // note stays dirty, a file-less one becomes so.
                self.on_note_edited(source_note, cx);
                self.show_notice(
                    if dirty {
                        format!("Linked mention in {source_title} (kept with its unsaved changes).")
                    } else {
                        format!("Linked mention in {source_title}.")
                    },
                    cx,
                );
            } else if let Some(path) = path {
                let full_source =
                    frontmatter::join(self.notes[source_note].frontmatter.as_deref(), &new_body);
                let previous = std::fs::read_to_string(&path).ok();
                // Snapshot before the overwrite lands (data safety).
                if let Some(previous) = previous.filter(|old| *old != full_source) {
                    self.snapshot_previous_version(&path, &previous);
                }
                match self.write_rewritten_file(&path, &full_source) {
                    Ok(()) => {
                        self.notes[source_note].source = new_body.clone();
                        self.index_note_content(source_note);
                        self.reload_open_document(source_note, &new_body, cx);
                        self.refresh_git_status(cx);
                        self.show_notice(format!("Linked mention in {source_title}."), cx);
                    }
                    Err(error) => {
                        self.show_notice(
                            format!("Could not link the mention in {source_title}: {error}"),
                            cx,
                        );
                    }
                }
            }
        } else if let Some(path) = path {
            // Unopened: read the file as it stands, rewrite its body
            // only (frontmatter rejoined verbatim), write atomically.
            let raw = match std::fs::read_to_string(&path) {
                Ok(raw) => raw,
                Err(error) => {
                    self.show_notice(format!("Could not read {source_title}: {error}"), cx);
                    return;
                }
            };
            let (frontmatter, body) = frontmatter::split(&raw);
            let Some(new_body) = rewrite(&body) else {
                stale(self, cx);
                return;
            };
            let full_source = frontmatter::join(frontmatter.as_deref(), &new_body);
            if raw != full_source {
                self.snapshot_previous_version(&path, &raw);
            }
            match self.write_rewritten_file(&path, &full_source) {
                Ok(()) => {
                    self.index_path_from_disk(&path);
                    self.refresh_git_status(cx);
                    self.show_notice(format!("Linked mention in {source_title}."), cx);
                }
                Err(error) => {
                    self.show_notice(
                        format!("Could not link the mention in {source_title}: {error}"),
                        cx,
                    );
                }
            }
        }
        *self.links_cache.borrow_mut() = None;
        cx.notify();
    }

    // ---- tags pane --------------------------------------------------------

    /// Tags per note (by note index): the vault index for saved notes,
    /// live extraction for dirty or file-less notes so the pane reflects
    /// unsaved edits the index has not seen yet.
    pub(super) fn note_tags(&self) -> Vec<Vec<String>> {
        let indexed: HashMap<PathBuf, Vec<String>> = self.index.tag_entries().into_iter().collect();
        self.notes
            .iter()
            .enumerate()
            .map(|(index, note)| {
                let live = self.dirty.contains(&index) || note.path.is_none();
                if !live
                    && let Some(path) = &note.path
                    && let Some(tags) = indexed.get(path)
                {
                    return tags.clone();
                }
                let mut tags = note
                    .frontmatter
                    .as_deref()
                    .map(|raw| crate::vault_index::parse_frontmatter_fields(raw).0)
                    .unwrap_or_default();
                let lines: Vec<&str> = note.source.lines().collect();
                for tag in crate::vault_index::extract_tags(&lines) {
                    if !tags.iter().any(|t| t.eq_ignore_ascii_case(&tag)) {
                        tags.push(tag);
                    }
                }
                tags
            })
            .collect()
    }

    /// Tags pane data from the cache when nothing it depends on has
    /// moved. Rebuilding cloned every note's tag list out of the
    /// index and re-aggregated the tree on every frame the pane was
    /// open (including every keystroke elsewhere in the window).
    pub(super) fn tags_data(
        &self,
    ) -> (
        std::rc::Rc<Vec<Vec<String>>>,
        std::rc::Rc<Vec<crate::tags::TagNode>>,
    ) {
        let mut fingerprint = 0xcbf2_9ce4_8422_2325u64;
        fingerprint = fingerprint_usize(fingerprint, self.notes.len());
        for note in &self.notes {
            fingerprint = fingerprint_bytes(fingerprint, note.title.as_bytes());
            if let Some(path) = &note.path {
                fingerprint = fingerprint_bytes(fingerprint, path.as_os_str().as_encoded_bytes());
            }
        }
        let live: Vec<(usize, u64, u64)> = self
            .notes
            .iter()
            .enumerate()
            .filter(|(index, note)| self.dirty.contains(index) || note.path.is_none())
            .map(|(index, note)| {
                (
                    index,
                    crate::watcher::content_hash(note.source.as_bytes()),
                    note.frontmatter
                        .as_deref()
                        .map_or(0, |raw| crate::watcher::content_hash(raw.as_bytes())),
                )
            })
            .collect();
        let key = TagsCacheKey {
            index_revision: self.index.revision(),
            fingerprint,
            live,
        };
        if let Some(cache) = self.tags_cache.borrow().as_ref()
            && cache.key == key
        {
            return (cache.per_note.clone(), cache.tree.clone());
        }
        let per_note = std::rc::Rc::new(self.note_tags());
        let tree = std::rc::Rc::new(crate::tags::aggregate(per_note.iter().map(Vec::as_slice)));
        *self.tags_cache.borrow_mut() = Some(TagsCache {
            key,
            per_note: per_note.clone(),
            tree: tree.clone(),
        });
        (per_note, tree)
    }

    /// A clicked inline `#tag`: the Tags pane filtered to it,
    /// descendants included — the same landing as clicking the tag
    /// in the pane or the graph.
    pub(crate) fn open_tag(&mut self, tag: &str, cx: &mut Context<Self>) {
        self.selected_tag = Some(tag.trim_start_matches('#').to_string());
        self.show_in_left(LeftView::Tags, cx);
    }

    /// Notes carrying `tag` (or a descendant), for the inline
    /// tag's hover card. Reads the Tags pane's cached data.
    pub(crate) fn tag_note_count(&self, tag: &str) -> usize {
        let (per_note, _) = self.tags_data();
        per_note
            .iter()
            .filter(|tags| tags.iter().any(|held| crate::tags::matches(held, tag)))
            .count()
    }

    pub(super) fn tags_panel(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        if self.vault_path.is_none() {
            return stack::column()
                .flex_1()
                .min_h_0()
                .child(shell::hint(theme, "Open a vault to see its tags."))
                .into_any_element();
        }
        let (per_note, tree) = self.tags_data();

        // A selected tag lists its notes (descendants included).
        // Both lists are virtualised (`ui::list`): a tag on 10k
        // notes, or 10k tags, paints only the rows on screen —
        // the old paint caps (500 + "showing 500 of N") are gone.
        if let Some(selected) = self.selected_tag.clone() {
            let mut notes: Vec<usize> = per_note
                .iter()
                .enumerate()
                .filter(|(_, tags)| tags.iter().any(|tag| crate::tags::matches(tag, &selected)))
                .map(|(index, _)| index)
                .collect();
            notes.sort_by(|a, b| {
                self.notes[*a]
                    .title
                    .to_lowercase()
                    .cmp(&self.notes[*b].title.to_lowercase())
            });
            let header = stack::row()
                .flex_none()
                .items_center()
                .gap(px(theme::layout::space_4()))
                .px(px(theme::layout::space_6()))
                .py(px(theme::layout::space_6()))
                .child(
                    shell::icon(theme, self.painter, "tags-back", glyph::ChevronLeft, false)
                        .id("tags-back")
                        .tooltip(|window, cx| Tooltip::text("All tags", window, cx))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.selected_tag = None;
                            cx.notify();
                        })),
                )
                .child(shell::text(
                    TextStyle::Callout,
                    theme.text,
                    format!("#{selected}"),
                ))
                .child(shell::text(
                    TextStyle::Caption,
                    theme.text_faint,
                    format!("{}", notes.len()),
                ));
            let body: AnyElement = if notes.is_empty() {
                shell::hint(theme, "No notes carry this tag anymore.").into_any_element()
            } else {
                let notes = std::rc::Rc::new(notes);
                let view = cx.entity().downgrade();
                gpui::div()
                    .flex_1()
                    .min_h_0()
                    .px(px(theme::layout::space_6()))
                    .pb(px(theme::layout::space_6()))
                    .child(ui::list::virtual_list(
                        "bezel-tag-notes",
                        notes.len(),
                        px(shell::TREE_ROW + 1.0),
                        &self.tag_notes_scroll,
                        move |range, _window, cx| {
                            let Some(view) = view.upgrade() else {
                                return Vec::new();
                            };
                            view.update(cx, |this, cx| {
                                let theme = Theme::of(cx).clone();
                                range
                                    .filter_map(|index| {
                                        let note = *notes.get(index)?;
                                        let active = this.active_note() == Some(note);
                                        Some(
                                            shell::item(&theme, ("tag-note", note))
                                                .h(px(shell::TREE_ROW))
                                                .gap(px(theme::layout::space_8()))
                                                .px(px(theme::layout::space_8()))
                                                .child(
                                                    theme
                                                        .icon(glyph::FileText)
                                                        .size(crate::ui_tokens::icon_14())
                                                        .text_color(if active {
                                                            theme.text
                                                        } else {
                                                            theme.text_muted
                                                        }),
                                                )
                                                .child(shell::line(
                                                    &theme,
                                                    this.notes[note].title.clone(),
                                                ))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.show(note, cx)
                                                }))
                                                .into_any_element(),
                                        )
                                    })
                                    .collect::<Vec<_>>()
                            })
                        },
                    ))
                    .into_any_element()
            };
            return stack::column()
                .flex_1()
                .min_h_0()
                .child(header)
                .child(body)
                .into_any_element();
        }

        if tree.is_empty() {
            return stack::column()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .child(theme.empty_state(
                    glyph::Tag,
                    "No tags",
                    "Add #tags in a note, or a tags property.",
                ))
                .into_any_element();
        }
        let rows = std::rc::Rc::new(crate::tags::flatten(&tree, &self.collapsed_tags));
        let view = cx.entity().downgrade();
        stack::column()
            .flex_1()
            .min_h_0()
            .child(
                gpui::div()
                    .flex_1()
                    .min_h_0()
                    .p(px(theme::layout::space_6()))
                    .child(ui::list::virtual_list(
                        "bezel-tags",
                        rows.len(),
                        px(shell::TREE_ROW + 1.0),
                        &self.tags_scroll,
                        move |range, _window, cx| {
                            let Some(view) = view.upgrade() else {
                                return Vec::new();
                            };
                            view.update(cx, |this, cx| {
                                let theme = Theme::of(cx).clone();
                                range
                                    .filter_map(|row| {
                                        let tag = rows.get(row)?.clone();
                                        Some(this.tag_row(&theme, row, &tag, cx))
                                    })
                                    .collect::<Vec<_>>()
                            })
                        },
                    )),
            )
            .into_any_element()
    }

    /// One flattened tag-tree row (virtual-list item).
    fn tag_row(
        &self,
        theme: &Theme,
        row: usize,
        tag: &crate::tags::FlatTag,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let path = tag.path.clone();
        let rename_path = tag.path.clone();
        let toggle_path = tag.path.to_lowercase();
        let chevron: AnyElement = if tag.has_children {
            let collapsed = tag.collapsed;
            gpui::div()
                .id(("tag-chevron", row))
                .flex_none()
                .cursor_pointer()
                .tooltip(move |window, cx| {
                    Tooltip::text(
                        if collapsed {
                            "Expand nested tags"
                        } else {
                            "Collapse nested tags"
                        },
                        window,
                        cx,
                    )
                })
                .child(
                    theme
                        .icon(if tag.collapsed {
                            glyph::ChevronRight
                        } else {
                            glyph::ChevronDown
                        })
                        .size(crate::ui_tokens::icon_14())
                        .text_color(theme.text_faint),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.collapsed_tags.remove(&toggle_path) {
                        this.collapsed_tags.insert(toggle_path.clone());
                    }
                    cx.notify();
                }))
                .into_any_element()
        } else {
            gpui::div()
                .w(px(theme::layout::WIDTH_14))
                .flex_none()
                .into_any_element()
        };
        stack::row()
            .items_center()
            .gap(px(theme::layout::space_2()))
            // Indent caps like the explorer tree's: deep tag paths
            // must not push the label out of the sidebar.
            .pl(px(
                4.0 + tag.depth.min(ui::tree::MAX_INDENT_DEPTH) as f32 * 14.0
            ))
            .child(chevron)
            .child(
                shell::item(theme, ("tag", row))
                    .flex_1()
                    .min_w_0()
                    .h(px(shell::TREE_ROW))
                    .gap(px(theme::layout::space_6()))
                    .px(px(theme::layout::space_6()))
                    .child(shell::line(theme, format!("#{}", tag.label)))
                    .child(shell::text(
                        TextStyle::Caption,
                        theme.text_faint,
                        format!("{}", tag.count),
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected_tag = Some(path.clone());
                        cx.notify();
                    })),
            )
            .child(
                shell::icon(
                    theme,
                    self.painter,
                    format!("tag-rename-{row}"),
                    glyph::Pencil,
                    false,
                )
                .id(("tag-rename", row))
                .w(px(theme::layout::WIDTH_24))
                .h(px(theme::layout::HEIGHT_24))
                .flex_none()
                .tooltip(|window, cx| {
                    Tooltip::text("Rename or merge this tag across the vault", window, cx)
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_tag_rename(rename_path.clone(), cx);
                })),
            )
            .into_any_element()
    }

    // ---- properties pane --------------------------------------------------

    pub(super) fn prop_kind_glyph(kind: crate::properties::PropKind) -> &'static [u8] {
        use crate::properties::PropKind;
        match kind {
            PropKind::Text => glyph::Pilcrow,
            PropKind::Number => glyph::ChartColumn,
            PropKind::Checkbox => glyph::ListChecks,
            PropKind::Date => glyph::CalendarDays,
            PropKind::List => glyph::List,
            PropKind::Tags => glyph::Tag,
        }
    }

    pub(super) fn prop_type_chip(
        theme: &Theme,
        kind: Option<crate::properties::PropKind>,
    ) -> AnyElement {
        let (icon, label) = match kind {
            Some(kind) => (Self::prop_kind_glyph(kind), kind.label()),
            None => (glyph::Code, "Advanced"),
        };
        stack::row()
            .flex_none()
            .items_center()
            .gap(px(theme::layout::space_3()))
            .px(px(theme::layout::space_6()))
            .py(px(theme::layout::space_2()))
            .rounded(px(theme::layout::RADIUS_PILL))
            .bg(theme.surface_card)
            .border_1()
            .border_color(theme.border_faint)
            .child(
                theme
                    .icon(icon)
                    .size(crate::ui_tokens::icon_14())
                    .text_color(theme.text_muted),
            )
            .child(shell::text(TextStyle::Caption2, theme.text_muted, label))
            .into_any_element()
    }

    fn prop_kind_picker(
        &self,
        theme: &Theme,
        current: crate::properties::PropKind,
        for_add: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut row = stack::row().flex_wrap().gap(px(theme::layout::space_4()));
        for kind in crate::properties::PropKind::ALL {
            let style = if kind == current {
                ButtonStyle::Prominent
            } else {
                ButtonStyle::Secondary
            };
            row = row.child(
                theme
                    .button(kind.label(), style, None)
                    .id(SharedString::from(format!(
                        "prop-kind-{}-{}",
                        if for_add { "add" } else { "edit" },
                        kind.label()
                    )))
                    .tooltip(move |window, cx| Tooltip::text(kind.hint(), window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if for_add {
                            if let Some(add) = &mut this.prop_add {
                                add.kind = kind;
                            }
                        } else if let Some(edit) = &mut this.prop_edit {
                            edit.kind = kind;
                        }
                        cx.notify();
                    })),
            );
        }
        stack::column()
            .gap(px(theme::layout::space_3()))
            .child(shell::text(TextStyle::Caption2, theme.text_faint, "TYPE"))
            .child(row)
            .child(shell::hint(theme, current.hint()))
            .into_any_element()
    }

    pub(super) fn properties_panel(
        &self,
        note: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(current) = self.notes.get(note) else {
            return shell::hint(theme, "Open a note to see its properties.").into_any_element();
        };
        let props = crate::properties::parse(current.frontmatter.as_deref());
        let painter = self.painter;
        let mut column = stack::column()
            .gap(px(theme::layout::space_4()))
            .child(shell::text(TextStyle::Caption, theme.text_faint, "THIS NOTE"))
            .child(shell::hint(
                theme,
                "Details about this note — course, date, tags. Saved in the file, so other apps can read them too.",
            ));

        if props.is_empty() && self.prop_add.as_ref().is_none_or(|add| add.note != note) {
            let mut examples = stack::row()
                .flex_wrap()
                .gap(px(theme::layout::space_6()))
                .px(px(theme::layout::space_4()));
            for (label, kind) in [
                ("course", crate::properties::PropKind::Text),
                ("exam_date", crate::properties::PropKind::Date),
                ("tags", crate::properties::PropKind::Tags),
                ("status", crate::properties::PropKind::Text),
            ] {
                examples = examples.child(
                    theme
                        .button(format!("+ {label}"), ButtonStyle::Secondary, None)
                        .id(SharedString::from(format!("prop-example-{label}")))
                        .tooltip(|window, cx| Tooltip::text("Start with this property", window, cx))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.start_add_property_with(label, kind, cx);
                        })),
                );
            }
            column = column
                .child(shell::hint(
                    theme,
                    "Nothing here yet. For example, an exam note might carry course: CSE 301 and exam_date: 2026-12-25. Pick a starter, or reuse one from the vault library below:",
                ))
                .child(examples);
        }

        for (index, prop) in props.into_iter().enumerate() {
            let key = prop.key.clone();
            let editing = self
                .prop_edit
                .as_ref()
                .is_some_and(|edit| edit.note == note && edit.index == index);
            let value: AnyElement = if editing {
                let field = self
                    .prop_edit
                    .as_ref()
                    .map(|edit| edit.field.clone())
                    .unwrap_or_else(|| self.search.clone());
                let date_picker = self
                    .prop_edit
                    .as_ref()
                    .and_then(|edit| edit.date_picker.clone());
                let edit_kind = self
                    .prop_edit
                    .as_ref()
                    .map(|edit| edit.kind)
                    .unwrap_or(crate::properties::PropKind::Text);
                let kind_picker = self.prop_kind_picker(theme, edit_kind, false, cx);
                stack::row()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(theme::layout::space_2()))
                    .child(
                        stack::column()
                            .flex_1()
                            .min_w_0()
                            .gap(px(theme::layout::space_4()))
                            .children(date_picker)
                            .child(field)
                            .child(kind_picker),
                    )
                    .child(
                        shell::icon(
                            theme,
                            painter,
                            format!("prop-commit-{index}"),
                            glyph::Check,
                            false,
                        )
                        .id(("prop-commit", index))
                        .w(px(theme::layout::WIDTH_26))
                        .h(px(theme::layout::HEIGHT_26))
                        .tooltip(|window, cx| Tooltip::text("Save property", window, cx))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.commit_edit_property(cx);
                        })),
                    )
                    .child(
                        shell::icon(
                            theme,
                            painter,
                            format!("prop-cancel-{index}"),
                            glyph::X,
                            false,
                        )
                        .id(("prop-cancel", index))
                        .w(px(theme::layout::WIDTH_26))
                        .h(px(theme::layout::HEIGHT_26))
                        .tooltip(|window, cx| Tooltip::text("Cancel", window, cx))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.prop_edit = None;
                            cx.notify();
                        })),
                    )
                    .into_any_element()
            } else {
                match &prop.value {
                    crate::properties::PropValue::Bool(checked) => {
                        let checked = *checked;
                        gpui::div()
                            .id(("prop-toggle", index))
                            .flex_1()
                            .cursor_pointer()
                            .child(
                                stack::row()
                                    .items_center()
                                    .gap(px(theme::layout::space_8()))
                                    .child(theme.toggle(checked))
                                    .child(shell::text(
                                        TextStyle::Callout,
                                        theme.text,
                                        if checked { "Yes" } else { "No" },
                                    )),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_property(
                                    note,
                                    index,
                                    &key,
                                    crate::properties::PropValue::Bool(!checked),
                                    cx,
                                );
                            }))
                            .into_any_element()
                    }
                    crate::properties::PropValue::Raw(raw) => {
                        let first = raw.lines().next().unwrap_or_default().to_string();
                        stack::column()
                            .flex_1()
                            .min_w_0()
                            .child(shell::line(theme, first))
                            .child(shell::text(
                                TextStyle::Caption2,
                                theme.text_faint,
                                "Advanced value \u{2014} edit it in Source mode",
                            ))
                            .into_any_element()
                    }
                    value @ (crate::properties::PropValue::Text(_)
                    | crate::properties::PropValue::Number(_)
                    | crate::properties::PropValue::Date(_)
                    | crate::properties::PropValue::List(_)
                    | crate::properties::PropValue::Tags(_)
                    | crate::properties::PropValue::Empty) => {
                        let display = value.display();
                        let empty = display.is_empty();
                        shell::item(theme, ("prop-value", index))
                            .flex_1()
                            .min_w_0()
                            .px(px(theme::layout::space_6()))
                            .py(px(theme::layout::space_4()))
                            .child(
                                shell::text(
                                    TextStyle::Callout,
                                    if empty { theme.text_faint } else { theme.text },
                                    if empty {
                                        "Click to add a value".to_string()
                                    } else {
                                        display
                                    },
                                )
                                .flex_1()
                                .min_w_0()
                                .truncate(),
                            )
                            .tooltip(|window, cx| Tooltip::text("Edit value", window, cx))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.start_edit_property(note, index, cx);
                            }))
                            .into_any_element()
                    }
                }
            };
            let remove_key = prop.key.clone();
            let rename_key = prop.key.clone();
            let kind = prop.value.kind();
            let renaming = self
                .prop_rename
                .as_ref()
                .is_some_and(|rename| rename.note == note && rename.index == index);
            let key_cell: AnyElement = if renaming {
                let field = self
                    .prop_rename
                    .as_ref()
                    .map(|rename| rename.field.clone())
                    .unwrap_or_else(|| self.search.clone());
                stack::row()
                    .w(px(theme::layout::WIDTH_150))
                    .flex_none()
                    .items_center()
                    .gap(px(theme::layout::space_2()))
                    .child(stack::column().flex_1().min_w_0().child(field))
                    .child(
                        shell::icon(
                            theme,
                            painter,
                            format!("prop-rename-commit-{index}"),
                            glyph::Check,
                            false,
                        )
                        .id(("prop-rename-commit", index))
                        .w(px(theme::layout::WIDTH_24))
                        .h(px(theme::layout::HEIGHT_24))
                        .tooltip(|window, cx| Tooltip::text("Save name", window, cx))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.commit_rename_property(cx);
                        })),
                    )
                    .into_any_element()
            } else {
                stack::column()
                    .w(px(theme::layout::WIDTH_104))
                    .flex_none()
                    .items_start()
                    .gap(px(theme::layout::space_3()))
                    .child(
                        shell::item(theme, ("prop-key", index))
                            .gap(px(theme::layout::space_5()))
                            .px(px(theme::layout::space_4()))
                            .py(px(theme::layout::space_2()))
                            .child(
                                theme
                                    .icon(kind.map_or(glyph::Code, Self::prop_kind_glyph))
                                    .size(crate::ui_tokens::icon_14())
                                    .text_color(theme.text_muted),
                            )
                            .child(
                                shell::text(TextStyle::Callout, theme.text, prop.key)
                                    .flex_1()
                                    .min_w_0()
                                    .truncate(),
                            )
                            .tooltip(|window, cx| Tooltip::text("Rename property", window, cx))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.start_rename_property(note, index, &rename_key, cx);
                            })),
                    )
                    .child(Self::prop_type_chip(theme, kind))
                    .into_any_element()
            };
            column = column.child(
                stack::row()
                    .items_center()
                    .gap(px(theme::layout::space_6()))
                    .px(px(theme::layout::space_4()))
                    .py(px(theme::layout::space_3()))
                    .child(key_cell)
                    .child(value)
                    .child(
                        shell::icon(
                            theme,
                            painter,
                            format!("prop-remove-{index}"),
                            glyph::X,
                            false,
                        )
                        .id(("prop-remove", index))
                        .w(px(theme::layout::WIDTH_24))
                        .h(px(theme::layout::HEIGHT_24))
                        .tooltip(|window, cx| Tooltip::text("Delete from this note", window, cx))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.remove_property(note, index, &remove_key, cx);
                        })),
                    ),
            );
        }

        // Add-property picker: reuse a vault property (with its type
        // and how many notes use it) or type a new name.
        if let Some(add) = self.prop_add.as_ref().filter(|add| add.note == note) {
            let kind = add.kind;
            let checked = add.checked;
            let query = add.key_field.read(cx).content().to_lowercase();
            let existing: Vec<String> = crate::properties::parse(
                self.notes.get(note).and_then(|n| n.frontmatter.as_deref()),
            )
            .into_iter()
            .map(|prop| prop.key.to_lowercase())
            .collect();
            let mut suggestions = stack::column().gap(px(theme::layout::space_2()));
            let mut shown = 0;
            for summary in self.property_summaries().iter() {
                if existing.contains(&summary.key.to_lowercase())
                    || (!query.is_empty() && !summary.key.to_lowercase().contains(&query))
                {
                    continue;
                }
                shown += 1;
                if shown > 6 {
                    break;
                }
                let key = summary.key.clone();
                let sugg_kind = summary
                    .kinds
                    .first()
                    .and_then(|label| crate::properties::PropKind::from_label(label))
                    .unwrap_or(crate::properties::PropKind::Text);
                let count = summary.count;
                suggestions = suggestions.child(
                    shell::item(theme, SharedString::from(format!("prop-suggest-{key}")))
                        .gap(px(theme::layout::space_6()))
                        .px(px(theme::layout::space_6()))
                        .py(px(theme::layout::space_4()))
                        .child(
                            theme
                                .icon(Self::prop_kind_glyph(sugg_kind))
                                .size(crate::ui_tokens::icon_14())
                                .text_color(theme.text_muted),
                        )
                        .child(
                            shell::text(TextStyle::Callout, theme.text, key.clone())
                                .flex_1()
                                .min_w_0()
                                .truncate(),
                        )
                        .child(Self::prop_type_chip(theme, Some(sugg_kind)))
                        .child(shell::text(
                            TextStyle::Caption,
                            theme.text_faint,
                            if count == 1 {
                                "1 note".to_string()
                            } else {
                                format!("{count} notes")
                            },
                        ))
                        .tooltip(|window, cx| {
                            Tooltip::text("Use this property on this note", window, cx)
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.start_add_property_with(&key, sugg_kind, cx);
                        })),
                );
            }
            let value: AnyElement = if kind == crate::properties::PropKind::Checkbox {
                gpui::div()
                    .id("prop-add-toggle")
                    .cursor_pointer()
                    .child(
                        stack::row()
                            .items_center()
                            .gap(px(theme::layout::space_8()))
                            .child(theme.toggle(checked))
                            .child(shell::text(
                                TextStyle::Callout,
                                theme.text,
                                if checked { "Yes" } else { "No" },
                            )),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(add) = &mut this.prop_add {
                            add.checked = !add.checked;
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            } else {
                stack::column()
                    .gap(px(theme::layout::space_4()))
                    .when(kind == crate::properties::PropKind::Date, |col| {
                        col.child(add.date_picker.clone())
                    })
                    .child(add.value_field.clone())
                    .child(shell::hint(theme, kind.example()))
                    .into_any_element()
            };
            let kind_picker = self.prop_kind_picker(theme, kind, true, cx);
            column = column.child(
                stack::column()
                    .gap(px(theme::layout::space_6()))
                    .px(px(theme::layout::space_8()))
                    .py(px(theme::layout::space_8()))
                    .rounded(px(theme::layout::RADIUS_8))
                    .bg(theme.surface_card)
                    .border_1()
                    .border_color(theme.border_faint)
                    .child(shell::text(
                        TextStyle::Callout,
                        theme.text,
                        "Add a property to this note",
                    ))
                    .child(shell::text(
                        TextStyle::Caption2,
                        theme.text_faint,
                        "NAME \u{2014} pick one your vault already uses, or type a new one",
                    ))
                    .child(add.key_field.clone())
                    .when(shown > 0, |col| col.child(suggestions))
                    .child(kind_picker)
                    .child(shell::text(TextStyle::Caption2, theme.text_faint, "VALUE"))
                    .child(value)
                    .child(
                        stack::row()
                            .gap(px(theme::layout::space_6()))
                            .child(
                                theme
                                    .button("Add to this note", ButtonStyle::Prominent, None)
                                    .id("prop-add-commit")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.commit_add_property(cx);
                                    })),
                            )
                            .child(
                                theme
                                    .button("Cancel", ButtonStyle::Secondary, None)
                                    .id("prop-add-cancel")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.prop_add = None;
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        } else {
            column = column.child(
                shell::item(theme, "prop-add-open")
                    .gap(px(theme::layout::space_6()))
                    .px(px(theme::layout::space_6()))
                    .py(px(theme::layout::space_6()))
                    .child(
                        theme
                            .icon(glyph::Plus)
                            .size(crate::ui_tokens::icon_14())
                            .text_color(theme.text_muted),
                    )
                    .child(shell::text(
                        TextStyle::Callout,
                        theme.text_muted,
                        "Add property\u{2026}",
                    ))
                    .on_click(cx.listener(|this, _, _, cx| this.start_add_property(cx))),
            );
        }

        column = column.child(self.all_properties_section(theme, cx));
        column.into_any_element()
    }

    pub(super) fn start_edit_property(
        &mut self,
        note: usize,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        self.ensure_loaded(note);
        let Some(prop) = self.notes.get(note).and_then(|current| {
            crate::properties::parse(current.frontmatter.as_deref())
                .into_iter()
                .nth(index)
        }) else {
            return;
        };
        let Some(kind) = prop.value.kind() else {
            return;
        };
        let text = prop.value.edit_text();
        let selected_date = chrono::NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d").ok();
        let field = cx.new(|cx| {
            let mut field = TextField::new(cx)
                .with_placeholder(kind.label())
                .with_key_context(PROPERTY_CONTEXT);
            if !text.is_empty() {
                field.set_content(text, cx);
            }
            field
        });
        // Date properties get the shared Bezel picker beside the
        // text field; picking a day fills the field and commits.
        let date_picker = (kind == crate::properties::PropKind::Date).then(|| {
            let picker = crate::calendar_view::make_picker(selected_date, "Pick a date…", cx);
            cx.subscribe(&picker, |this, _, event, cx| {
                if let ui::date::CalendarEvent::Selected(date) = event {
                    let iso = date.to_string();
                    if let Some(edit) = &this.prop_edit {
                        let field = edit.field.clone();
                        field.update(cx, |field, cx| field.set_content(iso, cx));
                    }
                    this.commit_edit_property(cx);
                }
            })
            .detach();
            picker
        });
        self.prop_add = None;
        self.prop_edit = Some(PropEdit {
            note,
            index,
            key: prop.key,
            kind,
            field,
            date_picker,
        });
        self.focus_prop_next = true;
        cx.notify();
    }

    /// Open the add-property form for the active note (properties pane
    /// button and the editor menu's "Add file property").
    pub(super) fn start_add_property(&mut self, cx: &mut Context<Self>) {
        let Some(note) = self.active_note() else {
            self.show_notice("Open a note before adding a property", cx);
            return;
        };
        self.ensure_loaded(note);
        let key_field = cx.new(|cx| {
            TextField::new(cx)
                .with_placeholder("e.g. course")
                .with_key_context(PROPERTY_CONTEXT)
        });
        cx.subscribe(&key_field, |_, _, event, cx| {
            if let FieldEvent::Changed(_) = event {
                cx.notify();
            }
        })
        .detach();
        let value_field = cx.new(|cx| {
            TextField::new(cx)
                .with_placeholder("Value")
                .with_key_context(PROPERTY_CONTEXT)
        });
        let date_picker = crate::calendar_view::make_picker(None, "Pick a date…", cx);
        cx.subscribe(&date_picker, |this, _, event, cx| {
            if let ui::date::CalendarEvent::Selected(date) = event
                && let Some(add) = &this.prop_add
            {
                let field = add.value_field.clone();
                let iso = date.to_string();
                field.update(cx, |field, cx| field.set_content(iso, cx));
                cx.notify();
            }
        })
        .detach();
        self.prop_edit = None;
        self.prop_add = Some(PropAdd {
            note,
            kind: crate::properties::PropKind::Text,
            checked: false,
            key_field,
            value_field,
            date_picker,
        });
        self.right_open = true;
        self.right_tab = RightTab::Properties;
        self.focus_prop_next = true;
        self.persist_state(cx);
        cx.notify();
    }

    /// Open the picker prefilled with a known property (starter chip,
    /// vault-library suggestion): name + type set, value ready to type.
    pub(super) fn start_add_property_with(
        &mut self,
        key: &str,
        kind: crate::properties::PropKind,
        cx: &mut Context<Self>,
    ) {
        self.start_add_property(cx);
        if let Some(add) = &mut self.prop_add {
            add.kind = kind;
            let field = add.key_field.clone();
            let key = key.to_string();
            field.update(cx, |field, cx| field.set_content(key, cx));
        }
        cx.notify();
    }

    /// Vault-library "+": add the property straight to this note with
    /// an empty value of the library's type, ready to fill in.
    pub(super) fn add_library_property(
        &mut self,
        key: &str,
        kind: crate::properties::PropKind,
        cx: &mut Context<Self>,
    ) {
        let Some(note) = self.active_note() else {
            self.show_notice("Open a note first", cx);
            return;
        };
        self.ensure_loaded(note);
        let block = self
            .notes
            .get(note)
            .and_then(|current| current.frontmatter.as_deref());
        let empty = match kind {
            crate::properties::PropKind::Checkbox => crate::properties::PropValue::Bool(false),
            crate::properties::PropKind::List => crate::properties::PropValue::List(Vec::new()),
            crate::properties::PropKind::Tags => crate::properties::PropValue::Tags(Vec::new()),
            crate::properties::PropKind::Text
            | crate::properties::PropKind::Number
            | crate::properties::PropKind::Date => crate::properties::PropValue::Empty,
        };
        match crate::properties::add(block, key, &empty) {
            Ok(block) => {
                self.apply_property_block(note, block, cx);
                self.show_notice(
                    format!("Added '{key}' to this note \u{2014} click its value to fill it in"),
                    cx,
                );
            }
            Err(error) => self.show_notice(error, cx),
        }
    }

    pub(super) fn start_rename_property(
        &mut self,
        note: usize,
        index: usize,
        key: &str,
        cx: &mut Context<Self>,
    ) {
        let key = key.to_string();
        let field = cx.new(|cx| {
            let mut field = TextField::new(cx)
                .with_placeholder("Property name")
                .with_key_context(PROPERTY_CONTEXT);
            field.set_content(key.clone(), cx);
            field
        });
        self.prop_add = None;
        self.prop_edit = None;
        self.prop_rename = Some(PropRename {
            note,
            index,
            key,
            field,
        });
        cx.notify();
    }

    pub(super) fn commit_rename_property(&mut self, cx: &mut Context<Self>) {
        let Some(rename) = self.prop_rename.take() else {
            return;
        };
        let new_key = rename.field.read(cx).content().to_string();
        self.ensure_loaded(rename.note);
        let block = self
            .notes
            .get(rename.note)
            .and_then(|current| current.frontmatter.clone());
        let current_key = crate::properties::parse(block.as_deref())
            .into_iter()
            .nth(rename.index)
            .map(|prop| prop.key);
        if current_key.as_deref() != Some(rename.key.as_str()) {
            self.show_notice("That property changed; reopen the properties pane", cx);
            return;
        }
        match crate::properties::rename_at(block.as_deref(), rename.index, &new_key) {
            Ok(block) => self.apply_property_block(rename.note, block, cx),
            Err(error) => {
                self.prop_rename = Some(rename);
                self.show_notice(error, cx);
            }
        }
    }

    pub(super) fn commit_property_action(
        &mut self,
        _: &CommitProperty,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.prop_rename.is_some() {
            self.commit_rename_property(cx);
        } else if self.prop_add.is_some() {
            self.commit_add_property(cx);
        } else if self.prop_edit.is_some() {
            self.commit_edit_property(cx);
        }
    }

    pub(super) fn cancel_property_action(
        &mut self,
        _: &CancelProperty,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.prop_add.is_some() || self.prop_edit.is_some() || self.prop_rename.is_some() {
            self.prop_add = None;
            self.prop_edit = None;
            self.prop_rename = None;
            cx.notify();
        }
    }

    pub(super) fn commit_edit_property(&mut self, cx: &mut Context<Self>) {
        let Some(edit) = self.prop_edit.take() else {
            return;
        };
        let text = edit.field.read(cx).content().to_string();
        match crate::properties::PropValue::from_edit(edit.kind, &text) {
            Ok(value) => self.set_property(edit.note, edit.index, &edit.key, value, cx),
            Err(error) => {
                // Keep the field open so the typo can be fixed.
                self.prop_edit = Some(edit);
                self.show_notice(error, cx);
            }
        }
    }

    pub(super) fn commit_add_property(&mut self, cx: &mut Context<Self>) {
        let Some(add) = self.prop_add.take() else {
            return;
        };
        let key = add.key_field.read(cx).content().to_string();
        let value = if add.kind == crate::properties::PropKind::Checkbox {
            Ok(crate::properties::PropValue::Bool(add.checked))
        } else {
            let text = add.value_field.read(cx).content().to_string();
            crate::properties::PropValue::from_edit(add.kind, &text)
        };
        let result = value.and_then(|value| {
            self.ensure_loaded(add.note);
            let block = self
                .notes
                .get(add.note)
                .and_then(|current| current.frontmatter.as_deref());
            crate::properties::add(block, &key, &value)
        });
        match result {
            Ok(block) => self.apply_property_block(add.note, block, cx),
            Err(error) => {
                self.prop_add = Some(add);
                self.show_notice(error, cx);
            }
        }
    }

    /// Write one property value, verifying the key at `index` is still
    /// the one the user clicked.
    pub(super) fn set_property(
        &mut self,
        note: usize,
        index: usize,
        key: &str,
        value: crate::properties::PropValue,
        cx: &mut Context<Self>,
    ) {
        self.ensure_loaded(note);
        let block = self
            .notes
            .get(note)
            .and_then(|current| current.frontmatter.clone());
        let current_key = crate::properties::parse(block.as_deref())
            .into_iter()
            .nth(index)
            .map(|prop| prop.key);
        if current_key.as_deref() != Some(key) {
            self.show_notice("That property changed; reopen the properties pane", cx);
            return;
        }
        match crate::properties::set_at(block.as_deref(), index, &value) {
            Ok(block) => self.apply_property_block(note, block, cx),
            Err(error) => self.show_notice(error, cx),
        }
    }

    pub(super) fn remove_property(
        &mut self,
        note: usize,
        index: usize,
        key: &str,
        cx: &mut Context<Self>,
    ) {
        self.ensure_loaded(note);
        let block = self
            .notes
            .get(note)
            .and_then(|current| current.frontmatter.clone());
        let current_key = crate::properties::parse(block.as_deref())
            .into_iter()
            .nth(index)
            .map(|prop| prop.key);
        if current_key.as_deref() != Some(key) {
            self.show_notice("That property changed; reopen the properties pane", cx);
            return;
        }
        if self
            .prop_edit
            .as_ref()
            .is_some_and(|edit| edit.note == note && edit.index == index)
        {
            self.prop_edit = None;
        }
        match crate::properties::remove_at(block.as_deref(), index) {
            Ok(block) => self.apply_property_block(note, block, cx),
            Err(error) => self.show_notice(error, cx),
        }
    }

    /// Land a rewritten frontmatter block on a note: re-index so tags
    /// reflect it immediately, then mark dirty so autosave (or the
    /// unsaved-changes guard) treats it like any other edit. The block
    /// rejoins the body on save via `Note::full_source`, as always.
    pub(super) fn apply_property_block(
        &mut self,
        note: usize,
        block: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(current) = self.notes.get_mut(note) else {
            return;
        };
        current.frontmatter = block;
        self.index_note_content(note);
        self.on_note_edited(note, cx);
    }

    /// The help dialog: the app's actual keyboard shortcuts (registry
    /// truth, overrides included) plus links to the user docs in
    /// `docs/` — the ribbon Help button and F1 both land here.
    pub(super) fn render_help(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let painter = self.painter;
        let mut rows = stack::column().gap(px(theme::layout::space_2()));
        for (name, description, chord) in crate::commands::shortcuts(&self.hotkey_overrides) {
            rows = rows.child(
                stack::row()
                    .w_full()
                    .items_center()
                    .gap(px(theme::layout::space_16()))
                    .py(px(theme::layout::space_8()))
                    .border_b_1()
                    .border_color(theme.border_faint)
                    .child(
                        stack::column()
                            .flex_1()
                            .min_w_0()
                            .gap(px(theme::layout::space_2()))
                            .child(
                                gpui::div()
                                    .text_size(crate::ui_tokens::TEXT_BODY)
                                    .text_color(theme.text)
                                    .child(name),
                            )
                            .child(
                                gpui::div()
                                    .text_size(crate::ui_tokens::TEXT_SMALL)
                                    .text_color(theme.text_muted)
                                    .child(description),
                            ),
                    )
                    .child(
                        gpui::div()
                            .px(px(theme::layout::space_8()))
                            .py(px(theme::layout::space_4()))
                            .rounded(px(theme::corner::radius(6.0)))
                            .bg(theme.surface_raised)
                            .border_1()
                            .border_color(theme.border_faint)
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .text_color(theme.text_muted)
                            .child(chord),
                    ),
            );
        }
        let card = stack::column()
            .w(px(theme::layout::WIDTH_560))
            // Compact windows: never wider/taller than the window.
            .max_w_full()
            .max_h_full()
            .rounded(px(theme::corner::radius(12.0)))
            .border_1()
            .border_color(theme.border)
            .bg(theme.modal_bg())
.shadow(theme::hig::Elevation::Dialog.shadows())
            .p(px(theme::layout::space_24()))
            .gap(px(theme::layout::space_8()))
            .child(
                stack::row()
                    .items_center()
                    .child(
                        gpui::div()
                            .flex_1()
                            .text_size(crate::ui_tokens::TEXT_TITLE)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child("Keyboard shortcuts"),
                    )
                    .child(
                        ui::focus::focusable(
                            theme,
                            &self.key_focus_handle("help-close", cx),
                            shell::icon(theme, painter, "help-close", glyph::X, false)
                                .id("help-close")
                                .border_1()
                                .border_color(gpui::transparent_black())
                                .tooltip(|window, cx| Tooltip::text("Close help (Esc)", window, cx))
                                .on_click(cx.listener(|this, _, _, cx| this.close_help(cx))),
                        )
                        .on_action(
                            cx.listener(|this, _: &ui::focus::Activate, _, cx| this.close_help(cx)),
                        ),
                    ),
            )
            .child(
                scroll::pane("help-shortcuts", Axes::Vertical)
                    .max_h(px(theme::layout::HEIGHT_560))
                    .child(rows),
            )
            .child(
                stack::row()
                    .items_center()
                    .gap(px(theme::layout::space_16()))
                    .pt(px(theme::layout::space_8()))
                    .border_t_1()
                    .border_color(theme.border_faint)
                    .child(
                        gpui::div()
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .text_color(theme.text_muted)
                            .child("Documentation:"),
                    )
                    .children(
                        [
                            (
                                "help-docs-guide",
                                "User guide",
                                "https://github.com/JaberChowdhury/MindVault/blob/main/docs/user-guide.md",
                            ),
                            (
                                "help-docs-shortcuts",
                                "Shortcut reference",
                                "https://github.com/JaberChowdhury/MindVault/blob/main/docs/keyboard-shortcuts.md",
                            ),
                            (
                                "help-docs-migration",
                                "Migrating from Obsidian",
                                "https://github.com/JaberChowdhury/MindVault/blob/main/docs/migration-from-obsidian.md",
                            ),
                            (
                                "help-docs-index",
                                "All docs",
                                "https://github.com/JaberChowdhury/MindVault/blob/main/docs/README.md",
                            ),
                        ]
                        .into_iter()
                        .map(|(id, label, url)| {
                            gpui::div()
                                .id(id)
                                .text_size(crate::ui_tokens::TEXT_SMALL)
                                .text_color(theme.accent)
                                .cursor_pointer()
                                .hover(|style| style.underline())
                                .on_click(cx.listener(move |_, _, _, cx| cx.open_url(url)))
                                .child(label)
                        }),
                    ),
            );
        gpui::div()
            .id("help-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.scrim())
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_help(cx)),
            )
            .child(
                gpui::div()
                    .key_context(super::DIALOG_CONTEXT)
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(card),
            )
            .into_any_element()
    }

    pub(super) fn status_bar(
        &self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Compact windows: drop the secondary counts so the
        // vault, notice, mode and update pill always fit.
        let compact_status = f32::from(window.viewport_size().width) < 1000.0;
        let open = self.active_open();
        // Word/char counts, cached by document revision: counting
        // used to clone the whole document source and scan it twice
        // on every frame. (During an IME composition the revision
        // does not move, so counts lag the composed text by design.)
        let (words, chars) = match (self.active_note(), open) {
            (Some(note), Some(open)) => {
                let revision = open.document.read(cx).revision();
                let cached = *self.status_counts.borrow();
                match cached {
                    Some((cached_note, cached_revision, words, chars))
                        if cached_note == note && cached_revision == revision =>
                    {
                        (words, chars)
                    }
                    _ => {
                        let source = open.document.read(cx).source();
                        let counted = crate::writing::stats(&source);
                        let counts = (counted.words, counted.chars);
                        *self.status_counts.borrow_mut() =
                            Some((note, revision, counts.0, counts.1));
                        counts
                    }
                }
            }
            _ => (0, 0),
        };
        let backlinks = self.active_note().map_or(0, |note| {
            // Fingerprint the live buffers the in-memory fallback
            // scans (open/dirty notes only, normally a handful).
            let mut live: u64 = 0;
            for (index, entry) in self.notes.iter().enumerate() {
                if !entry.source.is_empty() {
                    live = live.wrapping_mul(0x0000_0100_0000_01b3)
                        ^ (index as u64).rotate_left(17)
                        ^ entry.source.len() as u64
                        ^ u64::from(self.dirty.contains(&index));
                }
            }
            let key = (note, self.index.revision(), self.notes.len(), live);
            if let Some((n, revision, len, fingerprint, count)) =
                *self.backlinks_count_cache.borrow()
                && (n, revision, len, fingerprint) == key
            {
                return count;
            }
            let count = self.backlinks(note).len();
            *self.backlinks_count_cache.borrow_mut() = Some((key.0, key.1, key.2, key.3, count));
            count
        });
        let view_mode = open.map(|open| open.view.mode).unwrap_or_default();
        // Selection stats, cached like the note counts: serializing
        // the selection on every frame would tax a drag selection.
        let selection_stats = match (self.active_note(), open) {
            (Some(note), Some(open)) => {
                let editor = open.editor.read(cx);
                // In reading view the selection is the read-only
                // surface's, not the hidden editor's stale caret.
                let selection = if open.view.mode.is_reading() {
                    open.view.selection.unwrap_or_default()
                } else {
                    editor.selection()
                };
                if selection.is_collapsed() {
                    None
                } else {
                    let revision = open.document.read(cx).revision();
                    let cached = *self.status_selection_counts.borrow();
                    match cached {
                        Some((cached_note, cached_revision, cached_selection, words, chars))
                            if cached_note == note
                                && cached_revision == revision
                                && cached_selection == selection =>
                        {
                            Some((words, chars))
                        }
                        _ => {
                            let selected = if open.view.mode.is_reading() {
                                Some(markdown::render::selectable::copied(
                                    editor.doc(),
                                    selection,
                                ))
                            } else {
                                editor.selected_source()
                            };
                            selected.map(|selected| {
                                let counted = crate::writing::stats(&selected);
                                *self.status_selection_counts.borrow_mut() =
                                    Some((note, revision, selection, counted.words, counted.chars));
                                (counted.words, counted.chars)
                            })
                        }
                    }
                }
            }
            _ => None,
        };
        let goal = self
            .active_note()
            .map_or(0, |note| self.word_goal_for(note));
        let goal_from_frontmatter = self.active_note().is_some_and(|note| {
            self.notes.get(note).is_some_and(|note| {
                crate::writing::goal_from_frontmatter(note.frontmatter.as_deref()).is_some()
            })
        });
        let painter = self.painter;

        theme
            .status_bar()
            // Bezel's status_bar paints no fill: opaque themes
            // read on the root bg, glass themes would leave the
            // muted counts on a single translucent layer over the
            // desktop. Sidebar tone gives it the chrome's cover.
            .bg(theme.sidebar_bg())
            .px(px(theme::layout::space_10()))
            // A long notice must truncate, not push the counts off
            // the right edge (760px window, recovery notice).
            .overflow_hidden()
            .child(
                shell::item(theme, "status-vault")
                    .tooltip({
                        // Reference #26: full path + file/folder counts.
                        let tip = crate::explorer_ops::vault_pill_tooltip(
                            self.vault_path.as_deref(),
                            self.notes.len() + self.attachments.len(),
                            self.folders.len(),
                        );
                        move |window, cx| Tooltip::text(tip.clone(), window, cx)
                    })
                    .gap(px(theme::layout::space_5()))
                    .px(px(theme::layout::space_3()))
                    .child(
                        theme
                            .icon(glyph::Vault)
                            .size(crate::ui_tokens::icon_12())
                            .text_color(theme.text_faint),
                    )
                    .child(
                        gpui::div()
                            .max_w(px(theme::layout::WIDTH_160))
                            .truncate()
                            .child(self.vault_name.clone()),
                    )
                    .child(
                        theme
                            .icon(glyph::ChevronDown)
                            .size(crate::ui_tokens::icon_11())
                            .text_color(theme.text_faint),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_vault_switcher(cx);
                    })),
            )
            .when_some(self.active_workspace.clone(), |bar, workspace| {
                bar.child(
                    shell::item(theme, "status-workspace")
                        .tooltip(shell::command_tip(
                            "Workspace",
                            "manage-workspaces",
                            &self.hotkey_overrides,
                        ))
                        .gap(px(theme::layout::space_5()))
                        .px(px(theme::layout::space_3()))
                        .child(
                            theme
                                .icon(glyph::LayoutGrid)
                                .size(crate::ui_tokens::icon_12())
                                .text_color(theme.text_faint),
                        )
                        .child(gpui::div().max_w(px(theme::layout::WIDTH_140)).truncate().child(workspace))
                        .on_click(cx.listener(|this, _, _, cx| this.open_workspace_switcher(cx))),
                )
            })
            .when(self.settings.mcp_enabled, |bar| {
                bar.child(
                    shell::item(theme, "status-mcp")
                        .tooltip(|window, cx| {
                            Tooltip::text(
                                "MCP server enabled for this vault — click for the live log",
                                window,
                                cx,
                            )
                        })
                        .gap(px(theme::layout::space_5()))
                        .px(px(theme::layout::space_6()))
                        .child(
                            theme
                                .icon(glyph::Plug)
                                .size(crate::ui_tokens::icon_12())
                                .text_color(theme.success),
                        )
                        .child(gpui::div().child("MCP"))
                        .on_click(cx.listener(|this, _, _, cx| this.open_mcp_log(cx))),
                )
            })
            .when_some(self.lan_sync_pill(), |bar, (label, connected)| {
                bar.child(
                    shell::item(theme, "status-lan-sync")
                        .tooltip(|window, cx| {
                            Tooltip::text(
                                "LAN sync for this vault — click for Settings \u{2192} Sync",
                                window,
                                cx,
                            )
                        })
                        .gap(px(theme::layout::space_5()))
                        .px(px(theme::layout::space_6()))
                        .child(
                            theme
                                .icon(glyph::ArrowRightLeft)
                                .size(crate::ui_tokens::icon_12())
                                .text_color(if connected {
                                    theme.success
                                } else {
                                    theme.text_faint
                                }),
                        )
                        .child(gpui::div().max_w(px(theme::layout::WIDTH_140)).truncate().child(label))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_settings(cx);
                            this.jump_to_setting(crate::settings::SettingsTab::Sync, cx);
                        })),
                )
            })
            .children(self.commander.statusbar.iter().filter_map(|pinned| {
                let command = crate::commands::command(pinned)?;
                let id = command.id;
                Some(
                    shell::icon(
                        theme,
                        painter,
                        SharedString::from(format!("status-pinned-{id}")),
                        command.icon,
                        false,
                    )
                    .id(SharedString::from(format!("status-pinned-{id}")))
                    .tooltip(shell::command_tip(
                        command.title,
                        id,
                        &self.hotkey_overrides,
                    ))
                    .h(px(theme::layout::HEIGHT_22))
                    .w(px(theme::layout::WIDTH_22))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.run_command(id, window, cx)),
                    )
                    .into_any_element(),
                )
            }))
            .when_some(
                self.recorder
                    .as_ref()
                    .map(|recorder| (recorder.tool.clone(), recorder.elapsed().as_secs())),
                |bar, (tool, secs)| {
                    bar.child(
                        shell::item(theme, "status-recording")
                            .tooltip(|window, cx| {
                                Tooltip::text("Recording — click to stop and embed", window, cx)
                            })
                            .gap(px(theme::layout::space_5()))
                            .px(px(theme::layout::space_6()))
                            .text_color(theme.danger)
                            .child(
                                theme
                                    .icon(glyph::Mic)
                                    .size(crate::ui_tokens::icon_12())
                                    .text_color(theme.danger),
                            )
                            .child(format!(
                                "Recording {}:{:02} via {tool}",
                                secs / 60,
                                secs % 60
                            ))
                            .on_click(cx.listener(|this, _, _, cx| this.stop_recording(cx))),
                    )
                },
            )
            .when(self.recorder.is_some(), |bar| {
                bar.child(
                    shell::icon(theme, painter, "status-recording-discard", glyph::X, false)
                        .id("status-recording-discard")
                        .tooltip(|window, cx| Tooltip::text("Discard recording", window, cx))
                        .h(px(theme::layout::HEIGHT_22))
                        .w(px(theme::layout::WIDTH_22))
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_recording(cx))),
                )
            })
            .when_some(self.save_error.clone(), |bar, error| {
                bar.child(
                    shell::item(theme, "status-save-error")
                        .tooltip(|window, cx| {
                            Tooltip::text(
                                "The last save failed; the note is still unsaved",
                                window,
                                cx,
                            )
                        })
                        .px(px(theme::layout::space_3()))
                        .child(
                            shell::text(TextStyle::Caption, theme.danger, error)
                                .max_w(px(theme::layout::WIDTH_420))
                                .truncate(),
                        ),
                )
            })
            .when_some(self.save_status.clone(), |bar, status| {
                bar.child(shell::text(TextStyle::Caption, theme.danger, status))
            })
            .when_some(self.watcher_status.clone(), |bar, message| {
                bar.child(shell::text(TextStyle::Caption, theme.warning, message))
            })
            .when_some(self.vault_truncation.clone(), |bar, message| {
                bar.child(
                    shell::item(theme, "status-vault-truncation")
                        .tooltip({
                            let message = message.clone();
                            move |window, cx| Tooltip::text(message.clone(), window, cx)
                        })
                        .px(px(theme::layout::space_3()))
                        .child(
                            shell::text(
                                TextStyle::Caption,
                                theme.warning,
                                format!("Vault truncated: {message}"),
                            )
                            .max_w(px(theme::layout::WIDTH_420))
                            .truncate(),
                        ),
                )
            })
            .when(
                self.settings.sync.any_auto()
                    || self.sync_panel.status != crate::sync::SyncStatus::Off,
                |bar| {
                    let status = self.sync_panel.status.clone();
                    bar.child(
                        shell::item(theme, "status-sync")
                            .tooltip(|window, cx| {
                                Tooltip::text(
                                    "Sync status — click to open the Sync dialog",
                                    window,
                                    cx,
                                )
                            })
                            .gap(px(theme::layout::space_5()))
                            .px(px(theme::layout::space_3()))
                            .text_color(if status.is_error() {
                                theme.danger
                            } else {
                                theme.text_muted
                            })
                            .child(
                                theme
                                    .icon(glyph::RefreshCw)
                                    .size(crate::ui_tokens::icon_12())
                                    .text_color(if status.is_error() {
                                        theme.danger
                                    } else {
                                        theme.text_faint
                                    }),
                            )
                            .child(status.label())
                            .on_click(cx.listener(|this, _, _, cx| this.open_sync_dialog(cx))),
                    )
                },
            )
            .child(shell::spacer())
            // Bottom-right, decluttered (MD 2026-12-27): only
            // what changes while writing stays in the bar —
            // selection / zoom / vim appear only while active,
            // then word count, view mode and the update pill.
            // Characters, reading time, backlinks and the word
            // goal live in the details overflow (\u{2026}).
            .when_some(selection_stats, |bar, (sel_words, sel_chars)| {
                bar.child(
                    shell::item(theme, "status-selection")
                        .tooltip(|window, cx| {
                            Tooltip::text("Selection word and character count", window, cx)
                        })
                        .gap(px(theme::layout::space_4()))
                        .px(px(theme::layout::space_6()))
                        .text_color(theme.accent)
                        .child(
                            theme
                                .icon(glyph::TextCursorInput)
                                .size(crate::ui_tokens::icon_12())
                                .text_color(theme.accent),
                        )
                        .child(format!("{sel_words}w \u{b7} {sel_chars}c")),
                )
            })
            .when(self.fonts.zoom.abs() > f32::EPSILON, |bar| {
                bar.child(
                    shell::item(theme, "status-zoom")
                        .tooltip(|window, cx| {
                            Tooltip::text(
                                "Document zoom (Ctrl/Cmd +/-/0) — click to reset",
                                window,
                                cx,
                            )
                        })
                        .gap(px(theme::layout::space_4()))
                        .px(px(theme::layout::space_6()))
                        .text_color(theme.accent)
                        .child(
                            theme
                                .icon(glyph::ZoomIn)
                                .size(crate::ui_tokens::icon_12())
                                .text_color(theme.accent),
                        )
                        .child(format!("{}%", self.fonts.zoom_percent()))
                        .on_click(cx.listener(|this, _, _, cx| this.reset_zoom(cx))),
                )
            })
            .when(self.settings.vim_enabled, |bar| {
                let (label, pending) = open.map_or(("-- NORMAL --", String::new()), |open| {
                    let editor = open.editor.read(cx);
                    (editor.vim_mode().label(), editor.vim_pending())
                });
                bar.child(
                    shell::item(theme, "status-vim")
                        .tooltip(|window, cx| {
                            Tooltip::text("Vim mode (Settings -> Editor)", window, cx)
                        })
                        .px(px(theme::layout::space_6()))
                        .text_color(theme.accent)
                        .child(if pending.is_empty() {
                            label.to_string()
                        } else {
                            format!("{label} {pending}")
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.settings.open = true;
                            this.settings.tab = crate::settings::SettingsTab::Editor;
                            cx.notify();
                        })),
                )
            })
            .child(
                shell::item(theme, "status-words")
                    .tooltip(|window, cx| {
                        Tooltip::text("Word count (Settings → Editor for the goal)", window, cx)
                    })
                    .gap(px(theme::layout::space_4()))
                    .px(px(theme::layout::space_6()))
                    .child(
                        theme
                            .icon(glyph::Pilcrow)
                            .size(crate::ui_tokens::icon_12())
                            .text_color(theme.text_faint),
                    )
                    .child(format!("{words}"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings.open = true;
                        this.settings.tab = crate::settings::SettingsTab::Editor;
                        cx.notify();
                    })),
            )
            .when(goal > 0 && !compact_status, |bar| {
                // Goal stays as a bare progress bar; its label
                // moved into the details overflow.
                let (fraction, _label) = crate::writing::goal_progress(words, goal);
                bar.child(
                    gpui::div()
                        .w(px(theme::layout::WIDTH_40))
                        .h(px(theme::layout::HEIGHT_4))
                        .rounded(px(theme::corner::radius(2.0)))
                        .bg(theme.border_faint)
                        .child(
                            gpui::div()
                                .w(px(40.0 * fraction))
                                .h(px(theme::layout::HEIGHT_4))
                                .rounded(px(theme::corner::radius(2.0)))
                                .bg(theme.accent),
                        ),
                )
            })
            .when(self.settings.show_editing_mode_status, |bar| {
                let icon = match view_mode {
                    crate::reading::ViewMode::Blocks => glyph::LayoutGrid,
                    crate::reading::ViewMode::LivePreview => glyph::SquarePen,
                    crate::reading::ViewMode::Source => glyph::Code,
                    crate::reading::ViewMode::Reading => glyph::BookOpen,
                };
                bar.child(
                    shell::item(theme, "status-mode")
                        .tooltip(shell::command_tip(
                            "View mode — click to cycle block editor / live preview / source / reading",
                            "toggle-reading-view",
                            &self.hotkey_overrides,
                        ))
                        .gap(px(theme::layout::space_4()))
                        .px(px(theme::layout::space_6()))
                        .child(
                            theme
                                .icon(icon)
                                .size(crate::ui_tokens::icon_12())
                                .text_color(theme.text_faint),
                        )
                        .child(view_mode.short_label())
                        .on_click(cx.listener(|this, _, _, cx| this.cycle_view_mode(cx))),
                )
            })
            .child(self.status_details_overflow(
                theme, words, chars, backlinks, goal, goal_from_frontmatter, window, cx,
            ))
            // The single update pill: always present, morphs
            // through available -> updating % -> restart.
            .child(self.update_pill(theme, cx))
            .into_any_element()
    }

    /// The bottom-right details overflow: secondary counts
    /// (characters, reading time, backlinks, word goal) behind
    /// one \u{2026} button, opening upward from the status bar.
    #[allow(clippy::too_many_arguments)]
    fn status_details_overflow(
        &self,
        theme: &Theme,
        words: usize,
        chars: usize,
        backlinks: usize,
        goal: u32,
        goal_from_frontmatter: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let painter = self.painter;
        let button = ContextMenu::trigger(
            shell::icon(theme, painter, "status-details", glyph::Ellipsis, false)
                .id("status-details")
                .tooltip(|window, cx| {
                    Tooltip::text(
                        "Note details — characters, reading time, backlinks, word goal",
                        window,
                        cx,
                    )
                })
                .h(px(theme::layout::HEIGHT_22))
                .w(px(theme::layout::WIDTH_22))
                .on_click(cx.listener(move |this, _, window, cx| {
                    ContextMenu::toggle(
                        this,
                        |this: &mut NotesApp| &mut this.status_menu,
                        (),
                        Place::AboveEnd,
                        |this, _, _cx| {
                            (
                                this.status_details_items(
                                    words,
                                    chars,
                                    backlinks,
                                    goal,
                                    goal_from_frontmatter,
                                ),
                                move |this: &mut NotesApp, path: &[usize], _window, cx| {
                                    this.handle_status_details(path, cx);
                                },
                            )
                        },
                        window,
                        cx,
                    );
                })),
            |this: &mut NotesApp| &mut this.status_menu,
            (),
            cx,
        );
        gpui::div()
            .relative()
            .child(button)
            .children(self.status_menu.render_for(
                &(),
                "status-details-menu",
                |this: &mut NotesApp| &mut this.status_menu,
                window,
                cx,
            ))
            .into_any_element()
    }

    /// Rows for the status details overflow. Index map mirrors
    /// `handle_status_details`: 0 words, 1 characters,
    /// 2 reading time (optional), then backlinks, word goal.
    pub(super) fn status_details_items(
        &self,
        words: usize,
        chars: usize,
        backlinks: usize,
        goal: u32,
        goal_from_frontmatter: bool,
    ) -> Vec<menu::Item> {
        let mut items = vec![
            menu::Item::action(format!("{words} words")).with_icon(glyph::Pilcrow),
            menu::Item::action(format!("{chars} characters")).with_icon(glyph::Type),
        ];
        if let Some(reading) = crate::writing::reading_time(words) {
            items.push(menu::Item::action(reading).with_icon(glyph::Clock));
        }
        items.push(menu::Item::Separator);
        items.push(
            menu::Item::action(match backlinks {
                0 => "No backlinks".to_string(),
                1 => "1 backlink".to_string(),
                n => format!("{n} backlinks"),
            })
            .with_icon(glyph::Link2),
        );
        if goal > 0 {
            let (_fraction, label) = crate::writing::goal_progress(words, goal);
            let source = if goal_from_frontmatter {
                " (from frontmatter)"
            } else {
                ""
            };
            items
                .push(menu::Item::action(format!("Goal {label}{source}")).with_icon(glyph::Target));
        } else {
            items.push(menu::Item::action("Set a word goal…").with_icon(glyph::Target));
        }
        items
    }

    pub(super) fn handle_status_details(&mut self, path: &[usize], cx: &mut Context<Self>) {
        // Reading-time row is present only when words > 0; the
        // backlinks row follows it. Recompute the same way
        // `status_details_items` built the list.
        let words = self
            .status_counts
            .borrow()
            .map(|(_, _, words, _)| words)
            .unwrap_or(0);
        let backlinks_row = if crate::writing::reading_time(words).is_some() {
            4
        } else {
            3
        };
        match path.first().copied() {
            Some(row) if row == backlinks_row => {
                self.show_in_right(RightTab::Backlinks, cx);
            }
            Some(row) if row > backlinks_row => {
                self.settings.open = true;
                self.settings.tab = crate::settings::SettingsTab::Editor;
                cx.notify();
            }
            _ => {}
        }
    }
}
