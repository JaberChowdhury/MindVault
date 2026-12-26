//! `NotesApp` methods: plugin host.
//! Split mechanically from `app.rs` (Wave 7 architecture);
//! the methods are unchanged, only their visibility widened to
//! `pub(super)` so sibling modules and `app.rs` can call them.

use super::*;

impl NotesApp {
    // ---- plugins (host v1; see `plugins.rs`) ------------------------------

    pub(crate) fn plugin_entries(&self) -> Vec<crate::plugins::EntryInfo> {
        self.plugins.entries()
    }

    pub(crate) fn plugin_settings(&self) -> &crate::plugins::PluginVaultSettings {
        &self.plugin_settings
    }

    pub(crate) fn plugin_commands(&self) -> Vec<crate::plugins::PluginCommand> {
        self.plugins.commands()
    }

    pub(crate) fn plugin_generation(&self) -> u64 {
        self.plugins.generation()
    }

    pub(crate) fn plugin_setting_field(
        &self,
        plugin_id: &str,
        key: &str,
    ) -> Option<Entity<TextField>> {
        self.plugin_setting_fields
            .get(&format!("{plugin_id}:{key}"))
            .cloned()
    }

    /// (Re)discover and load this vault's plugins under the current
    /// decisions, rebuild the host-rendered setting fields, and
    /// surface/persist whatever `onload` produced.
    pub(super) fn reload_plugins(&mut self, cx: &mut Context<Self>) {
        self.sync_plugin_registry_url_field(cx);
        let effects = self
            .plugins
            .load(self.vault_path.as_deref(), &self.plugin_settings);
        self.apply_plugin_effects(effects, cx, false);
        self.rebuild_plugin_setting_fields(cx);
        cx.notify();
    }

    pub(super) fn rebuild_plugin_setting_fields(&mut self, cx: &mut Context<Self>) {
        self.plugin_setting_fields.clear();
        for entry in self.plugins.entries() {
            if entry.status != crate::plugins::PluginStatus::Loaded {
                continue;
            }
            for def in &entry.setting_defs {
                if def.kind != crate::plugins::SettingKind::Text {
                    continue;
                }
                let value = entry
                    .setting_value(def)
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                let field = cx.new(|cx| {
                    let mut field = TextField::new(cx);
                    field.set_content(value, cx);
                    field
                });
                let plugin_id = def.plugin_id.clone();
                let key = def.key.clone();
                cx.subscribe(&field, move |this, field, event, cx| {
                    if let FieldEvent::Changed(_) = event {
                        let value = field.read(cx).content().to_string();
                        this.set_plugin_setting_text(&plugin_id, &key, value, cx);
                    }
                })
                .detach();
                self.plugin_setting_fields
                    .insert(format!("{}:{}", def.plugin_id, def.key), field);
            }
        }
    }

    /// Surface plugin side effects: last notice wins the status bar,
    /// written notes refresh explorer/index (a dirty open buffer is
    /// never overwritten — it becomes a conflict, exactly like an
    /// external edit), settings data persists through immediately.
    pub(super) fn apply_plugin_effects(
        &mut self,
        effects: crate::plugins::Effects,
        cx: &mut Context<Self>,
        show_notices: bool,
    ) {
        if let Some((plugin_id, data)) = effects.data {
            self.plugin_settings.data.insert(plugin_id, data);
            self.persist_state(cx);
        }
        if let Some((plugin_id, secret_keys)) = effects.secret_keys {
            self.plugin_settings
                .secret_keys
                .insert(plugin_id, secret_keys);
            self.persist_state(cx);
        }
        for path in &effects.written {
            match self.note_index_for_path(path) {
                Some(note) if self.dirty.contains(&note) => {
                    self.index_path_from_disk(path);
                    self.conflicts.insert(note);
                    self.watcher_status = Some(format!(
                        "\u{201c}{}\u{201d} was changed by a plugin; your unsaved edits are kept.",
                        self.notes[note].title
                    ));
                }
                Some(note) => {
                    self.reload_note_from_disk(note, cx, false);
                }
                None => {
                    self.handle_external_change(
                        crate::watcher::VaultChange {
                            path: path.clone(),
                            kind: crate::watcher::ChangeKind::Created,
                        },
                        cx,
                    );
                }
            }
        }
        if let Some(edit) = effects.editor_edit {
            // Plugin editor edit (mindvault.editor.*): splice the
            // host's minimal diff into the live buffer, one undo
            // step, selection where the plugin left it. The
            // snapshot was taken immediately before the command
            // ran, so the range is in current body coordinates.
            let select = edit.selection_start..edit.selection_end;
            self.apply_source_splice(edit.range_start, edit.range_end, &edit.text, select, cx);
        }
        if show_notices {
            if let Some(notice) = effects.notices.last() {
                self.show_notice(notice.clone(), cx);
            }
        }
        if !effects.written.is_empty() {
            self.refresh_git_status(cx);
            cx.notify();
        }
    }

    /// Snapshot the active note (live buffer, frontmatter included)
    /// for `workspace.activeNote()`.
    pub(super) fn sync_plugin_active_note(&mut self, cx: &App) {
        let active = self.active_note().and_then(|note| {
            self.commit(note, cx);
            let note = self.notes.get(note)?;
            let path = note.path.as_ref().and_then(|path| {
                self.vault_path
                    .as_ref()
                    .and_then(|vault| path.strip_prefix(vault).ok())
                    .map(|relative| relative.to_string_lossy().replace('\\', "/"))
            });
            Some(crate::plugins::ActiveNote {
                path,
                title: note.title.clone(),
                content: note.full_source(),
            })
        });
        self.plugins.set_active_note(active);
    }

    /// Snapshot the active editor (body + selection) for
    /// `mindvault.editor.*`, in the same coordinate space
    /// `apply_source_splice` edits.
    pub(super) fn sync_plugin_editor(&mut self, cx: &Context<Self>) {
        let snapshot =
            self.selection_range(cx)
                .map(|(_, source, low, high)| crate::plugins::EditorSnapshot {
                    source,
                    selection_start: low,
                    selection_end: high,
                });
        self.plugins.set_editor_snapshot(snapshot);
    }

    pub(crate) fn run_plugin_command(
        &mut self,
        plugin_id: &str,
        command_id: &str,
        cx: &mut Context<Self>,
    ) {
        self.sync_plugin_active_note(cx);
        self.sync_plugin_editor(cx);
        let (effects, result) = self.plugins.run_command(plugin_id, command_id);
        self.apply_plugin_effects(effects, cx, true);
        if let Err(error) = result {
            self.show_notice(format!("Plugin {plugin_id} error: {error}"), cx);
        }
        cx.notify();
    }

    /// Markdown post-processors for host-driven renders (PDF export).
    /// Returns the transformed markdown; processor errors are
    /// notices, never export failures. The stored note is untouched.
    pub(crate) fn apply_plugin_post_processors(
        &mut self,
        markdown: &str,
        path: Option<&str>,
        cx: &mut Context<Self>,
    ) -> String {
        let (transformed, effects, errors) = self.plugins.apply_post_processors(markdown, path);
        self.apply_plugin_effects(effects, cx, true);
        if let Some(error) = errors.first() {
            self.show_notice(format!("Plugin post-processor error: {error}"), cx);
        }
        transformed
    }

    /// Plugin fence rendering for the markdown block-renderer
    /// dispatch in `tasks.rs`: `(generation, result)` when a loaded
    /// plugin claims `language`.
    pub(crate) fn render_plugin_fence(
        &self,
        language: &str,
        code: &str,
    ) -> Option<(u64, Result<String, String>)> {
        self.plugins
            .render_fence(language, code)
            .map(|result| (self.plugins.generation(), result))
    }

    /// OS-keychain availability for Settings -> Plugins.
    pub(crate) fn plugin_secrets_status(&self) -> Result<(), String> {
        self.plugins.secrets_status()
    }

    /// Delete one stored plugin secret from the OS keychain and
    /// the key-name index (Settings -> Plugins). Values never
    /// enter the vault; only the name was indexed there.
    pub(crate) fn delete_plugin_secret(
        &mut self,
        plugin_id: &str,
        key: &str,
        cx: &mut Context<Self>,
    ) {
        match self.plugins.delete_secret(plugin_id, key) {
            Ok(effects) => {
                if let Some(keys) = self.plugin_settings.secret_keys.get_mut(plugin_id) {
                    keys.retain(|stored| stored != key);
                }
                self.persist_state(cx);
                self.apply_plugin_effects(effects, cx, false);
                self.show_notice(
                    format!("Deleted secret \u{201c}{key}\u{201d} for {plugin_id}"),
                    cx,
                );
            }
            Err(error) => self.show_notice(error, cx),
        }
        cx.notify();
    }

    pub(crate) fn toggle_plugin_enabled(&mut self, plugin_id: &str, cx: &mut Context<Self>) {
        if self.plugin_settings.is_enabled(plugin_id) {
            self.plugin_settings.disable(plugin_id);
        } else {
            let declared = self
                .plugins
                .entries()
                .into_iter()
                .find(|entry| entry.id() == plugin_id)
                .and_then(|entry| entry.manifest)
                .map(|manifest| manifest.permissions)
                .unwrap_or_default();
            self.plugin_settings.enable(plugin_id, &declared);
        }
        self.persist_state(cx);
        self.reload_plugins(cx);
    }

    pub(crate) fn toggle_plugin_grant(
        &mut self,
        plugin_id: &str,
        permission: crate::plugins::Permission,
        cx: &mut Context<Self>,
    ) {
        self.plugin_settings.toggle_grant(plugin_id, permission);
        self.persist_state(cx);
        self.reload_plugins(cx);
    }

    pub(crate) fn toggle_plugin_safe_mode(&mut self, cx: &mut Context<Self>) {
        self.plugin_settings.safe_mode = !self.plugin_settings.safe_mode;
        self.persist_state(cx);
        self.reload_plugins(cx);
    }

    pub(crate) fn rescan_plugins(&mut self, cx: &mut Context<Self>) {
        self.reload_plugins(cx);
        let count = self.plugins.entries().len();
        self.show_notice(
            format!("Plugins rescanned: {count} found in this vault"),
            cx,
        );
    }

    pub(crate) fn install_example_plugin(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            self.show_notice("Open a vault to install the example plugin", cx);
            return;
        };
        match crate::plugins::install_example(&vault) {
            Ok(()) => {
                self.reload_plugins(cx);
                self.show_notice(
                    "Example plugin installed (Word Count). Enable it below to run it.",
                    cx,
                );
            }
            Err(error) => self.show_notice(error, cx),
        }
    }

    // ---- plugin registry / browser (Wave 12) ------------------------------
    //
    // Install/update/uninstall never run plugin code: packages are
    // validated and copied by `plugin_registry`, then the host
    // reloads under the existing decisions (fresh installs start
    // disabled; updates keep enable + intersect grants with the new
    // declared set). Downloads and unpacking run on a background
    // executor; results for a vault the user has since left are
    // reported, not applied to the new vault's settings.

    pub(crate) fn plugin_search_field(&self) -> Entity<TextField> {
        self.plugin_search_field.clone()
    }

    pub(crate) fn plugin_registry_url_field(&self) -> Entity<TextField> {
        self.plugin_registry_url_field.clone()
    }

    pub(crate) fn plugin_install_url_field(&self) -> Entity<TextField> {
        self.plugin_install_url_field.clone()
    }

    pub(crate) fn plugin_registry_entries(&self) -> &[crate::plugin_registry::RegistryEntry] {
        &self.plugin_registry_entries
    }

    pub(crate) fn plugin_registry_status(&self) -> &str {
        &self.plugin_registry_status
    }

    pub(crate) fn plugin_registry_busy(&self) -> bool {
        self.plugin_registry_busy
    }

    pub(crate) fn plugin_pending_uninstall(&self) -> Option<&str> {
        self.plugin_pending_uninstall.as_deref()
    }

    /// Registry entry for an installed plugin, when the last fetch
    /// listed a newer version: `(available_version, entry)`.
    pub(crate) fn plugin_update_available(
        &self,
        plugin_id: &str,
        installed_version: &str,
    ) -> Option<crate::plugin_registry::RegistryEntry> {
        self.plugin_registry_entries
            .iter()
            .find(|entry| {
                entry.id == plugin_id
                    && crate::plugin_registry::compare_versions(&entry.version, installed_version)
                        == std::cmp::Ordering::Greater
            })
            .cloned()
    }

    /// Keep the registry-URL field showing the persisted per-vault
    /// value (vault switch / restore). The field subscription
    /// compares equal and does not write back.
    pub(super) fn sync_plugin_registry_url_field(&mut self, cx: &mut Context<Self>) {
        let wanted = self.plugin_settings.registry_url.clone();
        let current = self
            .plugin_registry_url_field
            .read(cx)
            .content()
            .to_string();
        if current.trim() != wanted {
            self.plugin_registry_url_field
                .update(cx, |field, cx| field.set_content(wanted, cx));
        }
    }

    /// Fetch the configured registry index (background) and fill the
    /// browser. No URL configured is said plainly: MindVault ships
    /// no default registry yet.
    pub(crate) fn refresh_plugin_registry(&mut self, cx: &mut Context<Self>) {
        let url = self.plugin_settings.registry_url.trim().to_string();
        if url.is_empty() {
            self.plugin_registry_status =
                "No registry configured. Paste a registry index URL above, or install \
                 from a local folder / .zip / URL below."
                    .to_string();
            cx.notify();
            return;
        }
        if self.plugin_registry_busy {
            return;
        }
        self.plugin_registry_busy = true;
        self.plugin_registry_status = format!("Fetching registry from {url}…");
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { crate::plugin_registry::fetch_registry(&url) })
                .await;
            this.update(cx, |this, cx| {
                this.plugin_registry_busy = false;
                match result {
                    Ok(index) => {
                        let skipped = index.skipped.len();
                        this.plugin_registry_status = if skipped == 0 {
                            format!("{} plugins in the registry.", index.entries.len())
                        } else {
                            format!(
                                "{} plugins in the registry ({skipped} invalid entries skipped).",
                                index.entries.len()
                            )
                        };
                        this.plugin_registry_entries = index.entries;
                    }
                    Err(error) => {
                        this.plugin_registry_status = format!("Registry fetch failed: {error}");
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Record a finished install/update: provenance + grant
    /// reconciliation write through, host reloads, notice says what
    /// state the plugin is in now.
    fn finish_plugin_install(
        &mut self,
        vault: &Path,
        outcome: crate::plugin_registry::InstallOutcome,
        kind: &str,
        origin: &str,
        cx: &mut Context<Self>,
    ) {
        if self.vault_path.as_deref() != Some(vault) {
            self.show_notice(
                format!(
                    "Plugin {} {} was installed into the vault you left; \
                     its settings there were not changed here.",
                    outcome.manifest.name, outcome.manifest.version
                ),
                cx,
            );
            return;
        }
        let id = outcome.manifest.id.clone();
        if outcome.replaced_version.is_some() {
            self.plugin_settings
                .reconcile_after_update(&id, &outcome.manifest.permissions);
        }
        self.plugin_settings.sources.insert(
            id.clone(),
            crate::plugins::PluginSource {
                kind: kind.to_string(),
                origin: origin.to_string(),
                version: outcome.manifest.version.clone(),
            },
        );
        self.plugin_pending_uninstall = None;
        self.persist_state(cx);
        self.reload_plugins(cx);
        let enabled = self.plugin_settings.is_enabled(&id);
        let notice = match &outcome.replaced_version {
            Some(old) => format!(
                "Updated {} {old} → {}{}",
                outcome.manifest.name,
                outcome.manifest.version,
                if self.plugin_settings.safe_mode {
                    " (safe mode is on: no plugin code is running)"
                } else if enabled {
                    " (still enabled; new permissions, if any, start ungranted)"
                } else {
                    " (still disabled)"
                }
            ),
            None => format!(
                "Installed {} {}. It is disabled — review its permissions below, \
                 then enable it to run it.",
                outcome.manifest.name, outcome.manifest.version
            ),
        };
        self.show_notice(notice, cx);
    }

    fn spawn_plugin_install(
        &mut self,
        vault: PathBuf,
        kind: &'static str,
        origin: String,
        job: impl FnOnce(&Path) -> Result<crate::plugin_registry::InstallOutcome, String>
        + Send
        + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.plugin_registry_busy {
            self.show_notice("A plugin download/install is already running", cx);
            return;
        }
        self.plugin_registry_busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let job_vault = vault.clone();
            let result = cx.background_spawn(async move { job(&job_vault) }).await;
            this.update(cx, |this, cx| {
                this.plugin_registry_busy = false;
                match result {
                    Ok(outcome) => this.finish_plugin_install(&vault, outcome, kind, &origin, cx),
                    Err(error) => this.show_notice(format!("Plugin install failed: {error}"), cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Install from a local plugin folder or `.zip` package (file
    /// picker). An already-installed id is updated in place.
    pub(crate) fn install_plugin_from_local(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            self.show_notice("Open a vault to install plugins", cx);
            return;
        };
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            multiple: false,
            prompt: Some("Choose a plugin folder or .zip package".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(source) = paths.into_iter().next() else {
                return;
            };
            this.update(cx, |this, cx| {
                let kind = if source.is_dir() { "folder" } else { "zip" };
                let origin = source.to_string_lossy().to_string();
                this.spawn_plugin_install(
                    vault,
                    kind,
                    origin,
                    move |vault| {
                        crate::plugin_registry::install_from_path(vault, &source, true, None)
                    },
                    cx,
                );
            })
            .ok();
        })
        .detach();
    }

    /// Install/update from the `.zip` URL in the install field.
    pub(crate) fn install_plugin_from_url_field(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            self.show_notice("Open a vault to install plugins", cx);
            return;
        };
        let url = self
            .plugin_install_url_field
            .read(cx)
            .content()
            .trim()
            .to_string();
        if let Err(error) = crate::plugin_registry::validate_fetch_url(&url) {
            self.show_notice(error, cx);
            return;
        }
        let origin = url.clone();
        self.spawn_plugin_install(
            vault,
            "url",
            origin,
            move |vault| crate::plugin_registry::install_from_url(vault, &url, true, None),
            cx,
        );
    }

    /// Install (or update to) one registry entry. The downloaded
    /// package's manifest id must match the entry the user picked.
    pub(crate) fn install_registry_plugin(
        &mut self,
        entry: crate::plugin_registry::RegistryEntry,
        cx: &mut Context<Self>,
    ) {
        let Some(vault) = self.vault_path.clone() else {
            self.show_notice("Open a vault to install plugins", cx);
            return;
        };
        let origin = entry.download_url.clone();
        self.spawn_plugin_install(
            vault,
            "registry",
            origin,
            move |vault| {
                crate::plugin_registry::install_from_url(
                    vault,
                    &entry.download_url,
                    true,
                    Some(&entry.id),
                )
            },
            cx,
        );
    }

    /// Update one installed plugin from its best known source: a
    /// newer registry entry first, else re-fetch/re-copy the origin
    /// it was installed from.
    pub(crate) fn update_plugin(&mut self, plugin_id: &str, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            self.show_notice("Open a vault to update plugins", cx);
            return;
        };
        let installed_version = self
            .plugins
            .entries()
            .into_iter()
            .find(|entry| entry.id() == plugin_id)
            .and_then(|entry| entry.manifest)
            .map(|manifest| manifest.version)
            .unwrap_or_default();
        if let Some(entry) = self.plugin_update_available(plugin_id, &installed_version) {
            self.install_registry_plugin(entry, cx);
            return;
        }
        let Some(source) = self.plugin_settings.sources.get(plugin_id).cloned() else {
            self.show_notice(
                format!(
                    "{plugin_id} was copied in manually, so there is no source to update \
                     from. Install a newer folder/.zip/URL over it, or configure a registry."
                ),
                cx,
            );
            return;
        };
        let id = plugin_id.to_string();
        match source.kind.as_str() {
            "folder" | "zip" => {
                let path = PathBuf::from(&source.origin);
                self.spawn_plugin_install(
                    vault,
                    if source.kind == "folder" {
                        "folder"
                    } else {
                        "zip"
                    },
                    source.origin.clone(),
                    move |vault| {
                        crate::plugin_registry::install_from_path(vault, &path, true, Some(&id))
                    },
                    cx,
                );
            }
            "url" | "registry" => {
                let url = source.origin.clone();
                self.spawn_plugin_install(
                    vault,
                    "url",
                    source.origin.clone(),
                    move |vault| {
                        crate::plugin_registry::install_from_url(vault, &url, true, Some(&id))
                    },
                    cx,
                );
            }
            _ => self.show_notice(format!("Unknown install source for {plugin_id}"), cx),
        }
    }

    /// First Uninstall click arms, second confirms (the button label
    /// says so). Confirming deletes the folder, its keychain
    /// secrets, and every persisted decision about it.
    pub(crate) fn uninstall_plugin(&mut self, plugin_id: &str, cx: &mut Context<Self>) {
        if self.plugin_pending_uninstall.as_deref() != Some(plugin_id) {
            self.plugin_pending_uninstall = Some(plugin_id.to_string());
            cx.notify();
            return;
        }
        self.plugin_pending_uninstall = None;
        let Some(vault) = self.vault_path.clone() else {
            self.show_notice("Open a vault to uninstall plugins", cx);
            return;
        };
        // Secrets first, while the name index still exists; a
        // keychain failure is reported but does not strand the
        // folder (the user asked for it gone).
        let secret_keys = self
            .plugin_settings
            .secret_keys
            .get(plugin_id)
            .cloned()
            .unwrap_or_default();
        let mut secret_errors: Vec<String> = Vec::new();
        for key in &secret_keys {
            if let Err(error) = self.plugins.delete_secret(plugin_id, key) {
                secret_errors.push(error);
            }
        }
        match crate::plugin_registry::uninstall(&vault, plugin_id) {
            Ok(()) => {
                self.plugin_settings.forget(plugin_id);
                self.persist_state(cx);
                self.reload_plugins(cx);
                if secret_errors.is_empty() {
                    self.show_notice(format!("Uninstalled plugin {plugin_id}"), cx);
                } else {
                    self.show_notice(
                        format!(
                            "Uninstalled plugin {plugin_id}; some keychain secrets could \
                             not be deleted: {}",
                            secret_errors.join("; ")
                        ),
                        cx,
                    );
                }
            }
            Err(error) => self.show_notice(format!("Uninstall failed: {error}"), cx),
        }
        cx.notify();
    }

    pub(crate) fn cancel_plugin_uninstall(&mut self, cx: &mut Context<Self>) {
        self.plugin_pending_uninstall = None;
        cx.notify();
    }

    /// SHOT_PLUGINS seed: a fetched-registry look (one update, one
    /// fresh plugin) without any network. In-memory only.
    pub(super) fn seed_plugin_registry_shot(&mut self, cx: &mut Context<Self>) {
        use crate::plugins::Permission;
        self.plugin_settings.registry_url =
            "https://plugins.example.com/mindvault/plugins.json".to_string();
        self.sync_plugin_registry_url_field(cx);
        self.plugin_registry_status = "2 plugins in the registry.".to_string();
        self.plugin_registry_entries = vec![
            crate::plugin_registry::RegistryEntry {
                id: "word-count".to_string(),
                name: "Word Count".to_string(),
                version: "1.1.0".to_string(),
                description:
                    "Example plugin: count words in the active note, from the palette or the ribbon."
                        .to_string(),
                author: Some("MindVault".to_string()),
                homepage: None,
                download_url: "https://plugins.example.com/word-count.zip".to_string(),
                permissions: vec![
                    Permission::ReadNotes,
                    Permission::EditorWrite,
                    Permission::Commands,
                    Permission::Ribbon,
                    Permission::Settings,
                ],
            },
            crate::plugin_registry::RegistryEntry {
                id: "daily-quote".to_string(),
                name: "Daily Quote".to_string(),
                version: "0.3.0".to_string(),
                description: "Insert a quote of the day into the active note.".to_string(),
                author: Some("Community".to_string()),
                homepage: None,
                download_url: "https://plugins.example.com/daily-quote.zip".to_string(),
                permissions: vec![Permission::WriteNotes, Permission::Commands],
            },
        ];
    }

    pub(crate) fn set_plugin_setting_toggle(
        &mut self,
        plugin_id: &str,
        key: &str,
        value: bool,
        cx: &mut Context<Self>,
    ) {
        match self
            .plugins
            .set_setting_value(plugin_id, key, serde_json::Value::Bool(value))
        {
            Ok(effects) => {
                self.apply_plugin_effects(effects, cx, false);
                cx.notify();
            }
            Err(error) => self.show_notice(error, cx),
        }
    }

    pub(super) fn set_plugin_setting_text(
        &mut self,
        plugin_id: &str,
        key: &str,
        value: String,
        cx: &mut Context<Self>,
    ) {
        // The field-change echo of a rebuild/restore carries the
        // value already stored; only real edits write through.
        let current = self
            .plugin_settings
            .data
            .get(plugin_id)
            .and_then(|data| data.get(key))
            .and_then(|value| value.as_str())
            .map(str::to_string);
        if current.as_deref() == Some(value.as_str()) {
            return;
        }
        match self
            .plugins
            .set_setting_value(plugin_id, key, serde_json::Value::String(value))
        {
            Ok(effects) => self.apply_plugin_effects(effects, cx, false),
            Err(error) => self.show_notice(error, cx),
        }
    }

    /// Reduce motion (Settings → Appearance → Accessibility):
    /// applied live to gpui's flag, which motion/hover/pulse/caret
    /// all honour, and written through like every setting.
    /// Re-open version history for its note (after git init from the
    /// non-git CTA, so the pane re-scans instead of staying empty).
    pub(crate) fn reopen_version_history(&mut self, cx: &mut Context<Self>) {
        if let Some(note) = self.version_history.as_ref().map(|state| state._note) {
            self.open_version_history_for_note(note, cx);
        }
    }

    pub(crate) fn toggle_reduce_motion(&mut self, cx: &mut Context<Self>) {
        self.settings.reduce_motion = !self.settings.reduce_motion;
        <gpui::App as motion::AppExt>::set_reduced_motion(cx, self.settings.reduce_motion);
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn toggle_whichkey_hints(&mut self, cx: &mut Context<Self>) {
        self.settings.whichkey_hints = !self.settings.whichkey_hints;
        if !self.settings.whichkey_hints {
            self.dismiss_whichkey(cx);
        }
        self.persist_state(cx);
        cx.notify();
    }

    /// Wrap long lines in diff panes (history + Git diff headers and
    /// Settings → Appearance share this one switch).
    pub(crate) fn toggle_diff_wrap(&mut self, cx: &mut Context<Self>) {
        self.settings.diff_wrap = !self.settings.diff_wrap;
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn toggle_git_integration(&mut self, cx: &mut Context<Self>) {
        self.settings.git_integration_enabled = !self.settings.git_integration_enabled;
        self.refresh_git_status(cx);
        self.arm_git_auto_commit_timer(cx);
        if self.left_view == LeftView::Git {
            self.refresh_git_panel(cx);
        }
        self.persist_state(cx);
        cx.notify();
    }

    /// Drop any pending/in-flight badge result without starting a
    /// load (quit/vault-switch flush has only `&mut App`, no entity
    /// context to spawn on; the next vault open refreshes).
    pub(super) fn invalidate_git_status(&mut self) {
        self.git_status_generation = self.git_status_generation.wrapping_add(1);
        self.git_status_pending = false;
    }

    /// Request a git-badge refresh. Never runs git on the UI thread:
    /// `git status` measured 124-258ms on a 10k-untracked repo, and
    /// this is called on every save/rename/delete (~40 call sites).
    /// Loads run on a background thread, coalesced to one in flight
    /// plus one trailing reload; stale results (vault switched) are
    /// dropped by generation. Badges keep showing the previous map
    /// until the new one lands.
    pub(crate) fn refresh_git_status(&mut self, cx: &mut Context<Self>) {
        if !self.settings.git_integration_enabled || self.vault_path.is_none() {
            self.git_status = crate::git::GitStatusMap::default();
            self.invalidate_git_status();
            return;
        }
        if self.git_status_loading {
            self.git_status_pending = true;
            return;
        }
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        self.git_status_generation = self.git_status_generation.wrapping_add(1);
        let generation = self.git_status_generation;
        self.git_status_loading = true;
        cx.spawn(async move |this, cx| {
            let map = cx
                .background_spawn(async move { crate::git::load_status(&vault) })
                .await;
            this.update(cx, |this, cx| {
                this.git_status_loading = false;
                if this.git_status_generation == generation {
                    this.git_status = map;
                }
                if this.git_status_pending {
                    this.git_status_pending = false;
                    this.refresh_git_status(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// `(status, staged)` for the explorer badge.
    pub(super) fn git_status_for_note(
        &self,
        note: usize,
    ) -> Option<(crate::git::GitFileStatus, bool)> {
        if !self.settings.git_integration_enabled {
            return None;
        }
        let path = self.notes.get(note)?.path.as_ref()?;
        Some((
            self.git_status.status_for_path(path)?,
            self.git_status.is_staged(path),
        ))
    }

    pub(super) fn git_status_for_folder(
        &self,
        folder: usize,
    ) -> Option<(crate::git::GitFileStatus, bool)> {
        if !self.settings.git_integration_enabled {
            return None;
        }
        let path = self.folders.get(folder)?.path.as_ref()?;
        Some((
            self.git_status.status_for_folder(path)?,
            self.git_status.folder_has_staged(path),
        ))
    }

    pub(super) fn git_status_for_attachment(
        &self,
        index: usize,
    ) -> Option<(crate::git::GitFileStatus, bool)> {
        if !self.settings.git_integration_enabled {
            return None;
        }
        let path = &self.attachments.get(index)?.path;
        Some((
            self.git_status.status_for_path(path)?,
            self.git_status.is_staged(path),
        ))
    }

    pub(super) fn git_status_color(
        &self,
        theme: &Theme,
        status: crate::git::GitFileStatus,
    ) -> gpui::Hsla {
        match status {
            crate::git::GitFileStatus::Modified => theme.warning,
            crate::git::GitFileStatus::Added | crate::git::GitFileStatus::Untracked => {
                theme.success
            }
            crate::git::GitFileStatus::Deleted | crate::git::GitFileStatus::Conflict => {
                theme.danger
            }
            crate::git::GitFileStatus::Renamed => theme.accent,
            crate::git::GitFileStatus::Ignored => theme.text_faint,
        }
    }

    /// `M●` staged, `M○` worktree-only: staged and unstaged used to
    /// paint the identical letter. Untracked/conflict/ignored have
    /// no index state, so they stay bare.
    pub(super) fn git_status_label(status: crate::git::GitFileStatus, staged: bool) -> String {
        use crate::git::GitFileStatus as S;
        match status {
            S::Modified | S::Added | S::Deleted | S::Renamed => {
                format!("{}{}", status.label(), if staged { "●" } else { "○" })
            }
            S::Untracked | S::Conflict | S::Ignored => status.label().to_string(),
        }
    }

    /// The badge in words, for its tooltip / accessible name.
    pub(super) fn git_status_explain(status: crate::git::GitFileStatus, staged: bool) -> String {
        use crate::git::GitFileStatus as S;
        let what = match status {
            S::Modified => "Modified",
            S::Added => "Added",
            S::Deleted => "Deleted",
            S::Renamed => "Renamed",
            S::Untracked => return "Untracked by git".to_string(),
            S::Conflict => return "Git merge conflict".to_string(),
            S::Ignored => return "Ignored by git".to_string(),
        };
        if staged {
            format!("{what} — staged (●)")
        } else {
            format!("{what} — not staged (○)")
        }
    }

    /// Parse `git show`'s unified diff into displayable rows, counting the
    /// additions/deletions the header reports.
    /// Rebuild the painted diff rows for the current mode.
    pub(super) fn refresh_diff_display(&mut self) {
        let Some(state) = self.version_history.as_mut() else {
            return;
        };
        // While loading, rows are empty and display holds the progress
        // notice; rebuilding from empty rows used to erase it, leaving
        // a blank pane until the diff arrived (scenario audit).
        if state.loading && state.rows.is_empty() {
            return;
        }
        state.display = diff_view::display_rows(&state.rows, state.mode);
    }

    pub(crate) fn open_version_history_for_note(&mut self, note: usize, cx: &mut Context<Self>) {
        let Some(path) = self.note_path(note) else {
            return;
        };
        let title = self.note_title(note);
        let search = cx.new(|cx| TextField::new(cx).with_placeholder("Search in diff…"));
        cx.subscribe(&search, |this, _field, event, cx| {
            if let FieldEvent::Changed(_) = event {
                if let Some(state) = this.version_history.as_mut() {
                    state.search_current = 0;
                }
                cx.notify();
            }
        })
        .detach();
        self.version_history = Some(VersionHistoryState {
            _note: note,
            title,
            path: path.clone(),
            commits: Vec::new(),
            selected: None,
            rows: Vec::new(),
            loading_more: false,
            is_repo: None,
            commit_scroll: gpui::UniformListScrollHandle::default(),
            display: vec![DiffDisplayRow::Notice {
                text: "Scanning git history…".to_string(),
                tone: DiffNoticeTone::Loading,
            }],
            mode: if self.settings.diff_view_mode == "unified" {
                DiffViewMode::Unified
            } else {
                DiffViewMode::Split
            },
            loading: true,
            show_commits: self.settings.diff_show_commits,
            scanned_commits: 0,
            total_commits: None,
            progress_label: "Scanning git history…".to_string(),
            additions: 0,
            deletions: 0,
            pane: HistoryPane::Diff,
            preview: None,
            preview_for: None,
            preview_loading: false,
            blame: Vec::new(),
            blame_loading: false,
            blame_error: None,
            blame_scroll: gpui::UniformListScrollHandle::default(),
            context: 5,
            search,
            search_current: 0,
        });
        self.history_tab_active = true;
        self.refresh_diff_display();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let path_bg = path.clone();
            // Phase 1: count total commits for this file (quick indicator baseline).
            let (total, is_repo) = cx
                .background_spawn({
                    let path_bg = path_bg.clone();
                    async move {
                        (
                            crate::git::file_history_count(&path_bg),
                            crate::git::is_repo(&path_bg),
                        )
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                let Some(state) = this.version_history.as_mut() else {
                    return;
                };
                if state.path != path {
                    return;
                }
                state.total_commits = total;
                state.is_repo = Some(is_repo);
                state.progress_label = match total {
                    Some(t) => format!("Scanning git history… 0/{t} commits"),
                    None => "Scanning git history…".to_string(),
                };
                if state.rows.is_empty() {
                    state.display = vec![DiffDisplayRow::Notice {
                        text: state.progress_label.clone(),
                        tone: DiffNoticeTone::Loading,
                    }];
                    this.refresh_diff_display();
                }
                cx.notify();
            })
            .ok();

            // Phase 2: load commits (bounded) + first diff.
            let path_bg2 = path.clone();
            let Ok(result) = this.update(cx, |_this, cx| {
                cx.background_spawn(async move {
                    let commits = crate::git::file_history(&path_bg2, HISTORY_PAGE);
                    let diff = commits
                        .first()
                        .and_then(|c| crate::git::show_commit_diff(&path_bg2, &c.hash))
                        .unwrap_or_else(|| "No diff available for this file.".to_string());
                    let (diff, notice) = crate::git::cap_diff(&diff);
                    let mut parsed = diff_view::parse_unified_diff(&diff);
                    if let Some(notice) = notice {
                        parsed.0.insert(0, DiffRow::Hunk { header: notice });
                    } else if parsed.0.is_empty() && diff.contains("Binary files") {
                        parsed.0.insert(
                            0,
                            DiffRow::Hunk {
                                header: "Binary file: no text diff.".to_string(),
                            },
                        );
                    }
                    (commits, parsed)
                })
            }) else {
                return;
            };

            let (commits, (rows, additions, deletions)) = result.await;

            this.update(cx, |this, cx| {
                {
                    let Some(state) = this.version_history.as_mut() else {
                        return;
                    };
                    if state.path != path {
                        return;
                    }
                    let scanned = commits.len();
                    state.scanned_commits = scanned;
                    state.total_commits = state.total_commits.or(Some(scanned));
                    state.progress_label = if state.is_repo == Some(false) {
                        "Not a git repository".to_string()
                    } else if commits.is_empty() {
                        "No commits for this file yet".to_string()
                    } else {
                        match state.total_commits {
                            Some(total) => format!("Scanned {scanned}/{total} commits"),
                            None => format!("Scanned {scanned} commits"),
                        }
                    };
                    state.selected = if commits.is_empty() { None } else { Some(0) };
                    state.commits = commits;
                    state.rows = rows;
                    if state.commits.is_empty() {
                        // Explain the empty pane (non-git vault vs
                        // untracked/uncommitted file) instead of a
                        // bare "no diff" notice.
                        state.display = vec![DiffDisplayRow::Notice {
                            text: if state.is_repo == Some(false) {
                                "This vault is not a git repository, so there is no \
                                 version history. Initialise one from the Git panel \
                                 (source-control icon) to start tracking versions."
                                    .to_string()
                            } else {
                                "No commits touch this file yet — it is untracked or \
                                 its changes have not been committed. Commit it \
                                 from the Git panel and its history will appear here."
                                    .to_string()
                            },
                            tone: DiffNoticeTone::Info,
                        }];
                    }
                    state.additions = additions;
                    state.deletions = deletions;
                    state.loading = false;
                }
                if !this
                    .version_history
                    .as_ref()
                    .is_some_and(|state| state.commits.is_empty())
                {
                    this.refresh_diff_display();
                }
                // Opened straight into the time machine (command /
                // screenshot): preview the newest version at once.
                if this.version_history.as_ref().is_some_and(|state| {
                    matches!(state.pane, HistoryPane::Preview | HistoryPane::TimeMachine)
                }) && let Some(index) = this
                    .version_history
                    .as_ref()
                    .and_then(|state| state.selected)
                {
                    this.load_time_machine_preview(index, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Page in the next `HISTORY_PAGE` older commits. Background
    /// load; appends deduped by hash (a commit landing between
    /// pages shifts the window by one).
    pub(super) fn load_more_history_commits(&mut self, cx: &mut Context<Self>) {
        let (path, skip) = {
            let Some(state) = self.version_history.as_mut() else {
                return;
            };
            if state.loading || state.loading_more {
                return;
            }
            if state
                .total_commits
                .is_some_and(|total| state.commits.len() >= total)
            {
                return;
            }
            state.loading_more = true;
            (state.path.clone(), state.commits.len())
        };
        cx.notify();
        cx.spawn(async move |this, cx| {
            let path_bg = path.clone();
            let page = cx
                .background_spawn(async move {
                    crate::git::file_history_page(&path_bg, skip, HISTORY_PAGE)
                })
                .await;
            this.update(cx, |this, cx| {
                if let Some(state) = this.version_history.as_mut()
                    && state.path == path
                {
                    state.loading_more = false;
                    let known: std::collections::HashSet<&str> =
                        state.commits.iter().map(|c| c.hash.as_str()).collect();
                    let fresh: Vec<_> = page
                        .into_iter()
                        .filter(|c| !known.contains(c.hash.as_str()))
                        .collect();
                    let exhausted = fresh.is_empty();
                    state.commits.extend(fresh);
                    state.scanned_commits = state.commits.len();
                    if exhausted {
                        state.total_commits = Some(state.commits.len());
                    }
                    state.progress_label = match state.total_commits {
                        Some(total) => {
                            format!("Scanned {}/{total} commits", state.commits.len())
                        }
                        None => format!("Scanned {} commits", state.commits.len()),
                    };
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn close_version_history(&mut self, cx: &mut Context<Self>) {
        self.version_history = None;
        self.history_tab_active = false;
        self.pending_focus = self.tabs.active().copied();
        cx.notify();
    }

    /// Expand-context chip: reload the selected commit's diff
    /// with more unchanged lines around hunks (Wave 14).
    pub(crate) fn expand_history_context(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.version_history.as_mut() else {
            return;
        };
        let next = diff_view::expanded_context(state.context);
        if next == state.context {
            return;
        }
        state.context = next;
        let selected = state.selected;
        cx.notify();
        if let Some(index) = selected {
            self.select_version_history_commit(index, cx);
        }
    }

    /// Search-in-diff stepper (prev/next match row).
    pub(crate) fn step_history_search(&mut self, delta: i32, cx: &mut Context<Self>) {
        let Some(state) = self.version_history.as_mut() else {
            return;
        };
        let query = state.search.read(cx).content().to_string();
        let matches = diff_view::search_match_rows(&state.display, &query);
        if matches.is_empty() {
            return;
        }
        let len = matches.len() as i32;
        state.search_current =
            (state.search_current.min(matches.len() - 1) as i32 + delta).rem_euclid(len) as usize;
        cx.notify();
    }

    /// Copy-hash chip: the selected commit's full hash.
    pub(crate) fn copy_history_hash(&mut self, cx: &mut Context<Self>) {
        let Some(hash) = self
            .version_history
            .as_ref()
            .and_then(|state| state.selected.and_then(|i| state.commits.get(i)))
            .map(|commit| commit.hash.clone())
        else {
            self.show_notice("Select a commit first", cx);
            return;
        };
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(hash.clone()));
        self.show_notice(format!("Copied {hash}"), cx);
    }

    pub(super) fn select_version_history_commit(&mut self, index: usize, cx: &mut Context<Self>) {
        let (path, hash, context) = {
            let Some(state) = self.version_history.as_mut() else {
                return;
            };
            let Some(commit) = state.commits.get(index) else {
                return;
            };
            state.selected = Some(index);
            state.loading = true;
            state.rows.clear();
            state.additions = 0;
            state.deletions = 0;
            state.display = vec![DiffDisplayRow::Notice {
                text: "Loading diff…".to_string(),
                tone: DiffNoticeTone::Loading,
            }];
            (state.path.clone(), commit.hash.clone(), state.context)
        };
        self.refresh_diff_display();
        if self.version_history.as_ref().is_some_and(|state| {
            matches!(state.pane, HistoryPane::Preview | HistoryPane::TimeMachine)
        }) {
            self.load_time_machine_preview(index, cx);
        }
        cx.notify();

        cx.spawn(async move |this, cx| {
            let path_bg = path.clone();
            let hash_bg = hash.clone();
            let result = cx
                .background_spawn(async move {
                    let diff = crate::git::show_commit_diff_context(&path_bg, &hash_bg, context)
                        .unwrap_or_else(|| "Could not load this diff from git.".to_string());
                    let (diff, notice) = crate::git::cap_diff(&diff);
                    let mut parsed = diff_view::parse_unified_diff(&diff);
                    if let Some(notice) = notice {
                        parsed.0.insert(0, DiffRow::Hunk { header: notice });
                    } else if parsed.0.is_empty() && diff.contains("Binary files") {
                        parsed.0.insert(
                            0,
                            DiffRow::Hunk {
                                header: "Binary file: no text diff.".to_string(),
                            },
                        );
                    }
                    parsed
                })
                .await;
            this.update(cx, |this, cx| {
                {
                    let Some(state) = this.version_history.as_mut() else {
                        return;
                    };
                    if state.path != path || state.selected != Some(index) {
                        return;
                    }
                    state.rows = result.0;
                    state.additions = result.1;
                    state.deletions = result.2;
                    state.loading = false;
                }
                this.refresh_diff_display();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Open a note's history straight on one face (Diff / Time
    /// machine / Blame) — the palette commands and screenshot hook.
    pub(crate) fn open_history_pane_for_note(
        &mut self,
        note: usize,
        pane: HistoryPane,
        cx: &mut Context<Self>,
    ) {
        self.open_version_history_for_note(note, cx);
        self.set_history_pane(pane, cx);
    }

    /// Switch the history pane's face, loading what it needs
    /// (preview for the selected commit, blame lines) on demand.
    pub(super) fn set_history_pane(&mut self, pane: HistoryPane, cx: &mut Context<Self>) {
        let selected = {
            let Some(state) = self.version_history.as_mut() else {
                return;
            };
            state.pane = pane;
            state.selected
        };
        match pane {
            HistoryPane::Preview | HistoryPane::TimeMachine => {
                if let Some(index) = selected {
                    self.load_time_machine_preview(index, cx);
                }
            }
            HistoryPane::Blame => self.load_blame(cx),
            HistoryPane::Diff => {}
        }
        cx.notify();
    }

    /// Load the read-only preview of the note at commit `index`.
    /// Display-capped only; Restore re-reads the full version from
    /// git (see `restore_history_version`), so a capped preview can
    /// never truncate a restore.
    fn load_time_machine_preview(&mut self, index: usize, cx: &mut Context<Self>) {
        let (path, hash) = {
            let Some(state) = self.version_history.as_mut() else {
                return;
            };
            let Some(commit) = state.commits.get(index) else {
                return;
            };
            if state.preview_for.as_deref() == Some(commit.hash.as_str()) && state.preview.is_some()
            {
                return;
            }
            state.preview_loading = true;
            (state.path.clone(), commit.hash.clone())
        };
        cx.spawn(async move |this, cx| {
            let path_bg = path.clone();
            let hash_bg = hash.clone();
            let preview = cx
                .background_spawn(async move {
                    crate::git::show_commit_file(&path_bg, &hash_bg)
                        .map(|text| crate::git::cap_diff(&text).0)
                })
                .await;
            this.update(cx, |this, cx| {
                if let Some(state) = this.version_history.as_mut()
                    && state.path == path
                    && state
                        .selected
                        .and_then(|i| state.commits.get(i))
                        .is_some_and(|commit| commit.hash == hash)
                {
                    state.preview_loading = false;
                    state.preview_for = Some(hash);
                    state.preview = Some(preview.unwrap_or_else(|| {
                        "This note did not exist in that commit (or git could not read it)."
                            .to_string()
                    }));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Time-machine scrub slider: fraction 0 = oldest loaded
    /// commit, 1 = newest. Selecting loads diff + preview through
    /// the normal selection path; scrubbing within one commit is a
    /// no-op, so a drag spawns at most one git read per commit step.
    pub(super) fn scrub_time_machine(&mut self, fraction: f32, cx: &mut Context<Self>) {
        let index = {
            let Some(state) = self.version_history.as_ref() else {
                return;
            };
            if state.commits.is_empty() {
                return;
            }
            let last = state.commits.len() - 1;
            let index = ((1.0 - fraction.clamp(0.0, 1.0)) * last as f32).round() as usize;
            if state.selected == Some(index) {
                return;
            }
            index.min(last)
        };
        self.select_version_history_commit(index, cx);
    }

    /// Step one commit older (`+1`) or newer (`-1`) in the scrub.
    pub(super) fn step_time_machine(&mut self, delta: isize, cx: &mut Context<Self>) {
        let index = {
            let Some(state) = self.version_history.as_ref() else {
                return;
            };
            if state.commits.is_empty() {
                return;
            }
            let current = state.selected.unwrap_or(0) as isize;
            (current + delta).clamp(0, state.commits.len() as isize - 1) as usize
        };
        self.select_version_history_commit(index, cx);
    }

    fn load_blame(&mut self, cx: &mut Context<Self>) {
        let path = {
            let Some(state) = self.version_history.as_mut() else {
                return;
            };
            if state.blame_loading || !state.blame.is_empty() {
                return;
            }
            state.blame_loading = true;
            state.blame_error = None;
            state.path.clone()
        };
        cx.spawn(async move |this, cx| {
            let path_bg = path.clone();
            let result = cx
                .background_spawn(async move { crate::git::blame(&path_bg) })
                .await;
            this.update(cx, |this, cx| {
                if let Some(state) = this.version_history.as_mut()
                    && state.path == path
                {
                    state.blame_loading = false;
                    match result {
                        Ok(lines) => state.blame = lines,
                        Err(error) => state.blame_error = Some(error),
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Clicking a blame line jumps to that commit's diff when it is
    /// in the loaded history; older commits say so honestly instead
    /// of pretending.
    pub(super) fn blame_jump_to_commit(&mut self, hash: String, cx: &mut Context<Self>) {
        let index = self
            .version_history
            .as_ref()
            .and_then(|state| state.commits.iter().position(|commit| commit.hash == hash));
        match index {
            Some(index) => {
                self.set_history_pane(HistoryPane::Diff, cx);
                self.select_version_history_commit(index, cx);
            }
            None => self.show_notice(
                "That commit is older than the loaded history \u{2014} load older commits in the Diff view first",
                cx,
            ),
        }
    }

    pub(super) fn toggle_version_history_mode(
        &mut self,
        mode: DiffViewMode,
        cx: &mut Context<Self>,
    ) {
        let changed = {
            let Some(state) = self.version_history.as_mut() else {
                return;
            };
            if state.mode == mode {
                false
            } else {
                state.mode = mode;
                true
            }
        };
        if changed {
            self.settings.diff_view_mode = match mode {
                DiffViewMode::Unified => "unified".into(),
                DiffViewMode::Split => "split".into(),
            };
            self.persist_state(cx);
            self.refresh_diff_display();
            cx.notify();
        }
    }

    pub(super) fn toggle_version_history_commits(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = self.version_history.as_mut() {
            state.show_commits = !state.show_commits;
            self.settings.diff_show_commits = state.show_commits;
        }
        self.persist_state(cx);
        cx.notify();
    }

    /// The history pane's selected commit, for the Git panel's
    /// restore confirmation: `(note, path, hash, short, title)`.
    pub(crate) fn version_history_selection(
        &self,
    ) -> Option<(usize, PathBuf, String, String, String)> {
        let state = self.version_history.as_ref()?;
        let commit = state.commits.get(state.selected?)?;
        Some((
            state._note,
            state.path.clone(),
            commit.hash.clone(),
            commit.short_hash.clone(),
            state.title.clone(),
        ))
    }

    /// Restore a note's content from a git commit, with the same
    /// safety as snapshot restore: the current text (dirty buffer
    /// included) is snapshotted first — if that fails, nothing is
    /// restored — and the restored text lands through the normal
    /// edit path as unsaved changes, never written straight to disk
    /// behind the editor's back. The caller confirms first.
    pub(crate) fn restore_history_version(
        &mut self,
        note: usize,
        path: &Path,
        hash: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.note_path(note).as_deref() != Some(path) {
            return Err(
                "This note changed while history was open; nothing was restored.".to_string(),
            );
        }
        let content = crate::git::show_commit_file(path, hash).ok_or_else(|| {
            "Could not read that version from git (the file may not exist in              that commit)."
                .to_string()
        })?;
        self.commit(note, cx);
        self.ensure_loaded(note);
        let current = self.notes[note].full_source();
        if current == content {
            return Err("That version is identical to the current note; nothing changed.".into());
        }
        self.take_snapshot_for(
            path,
            &current,
            crate::recovery::SnapshotKind::PreRestore,
            true,
        )
        .map_err(|error| {
            format!(
                "Could not snapshot the current version first, so nothing was restored: {error}"
            )
        })?;
        let (frontmatter, body) = frontmatter::split(&content);
        self.notes[note].frontmatter = frontmatter;
        self.notes[note].source = body;
        self.drop_open(note, cx);
        self.ensure_open(note, cx);
        self.pending_focus = self.note_id(note);
        if let Some(id) = self.pending_focus {
            self.tabs.open(id);
        }
        self.version_history = None;
        self.history_tab_active = false;
        self.on_note_edited(note, cx);
        Ok(())
    }

    /// Whether a vault-relative key is excluded in this vault.
    pub(super) fn rel_excluded(&self, rel: &str) -> bool {
        crate::explorer_ops::is_excluded(&self.excluded_files, rel)
    }

    /// Whether a path is excluded in this vault (outside-vault paths
    /// and pathless entries are never excluded).
    pub(super) fn path_excluded(&self, path: Option<&Path>) -> bool {
        let (Some(vault), Some(path)) = (self.vault_path.as_deref(), path) else {
            return false;
        };
        crate::explorer_ops::rel_key(vault, path).is_some_and(|rel| self.rel_excluded(&rel))
    }

    /// The explorer identity of a row: vault-relative key, or a
    /// synthetic key for entries with no file yet. Selection and
    /// manual order speak in these keys.
    pub(super) fn entry_key(&self, kind: TreeKind) -> String {
        let path = match kind {
            TreeKind::Folder(folder) => self.folders.get(folder).and_then(|f| f.path.clone()),
            TreeKind::Note(note) => self.notes.get(note).and_then(|n| n.path.clone()),
            TreeKind::Attachment(index) => self.attachments.get(index).map(|a| a.path.clone()),
        };
        if let (Some(vault), Some(path)) = (self.vault_path.as_deref(), path.as_deref())
            && let Some(rel) = crate::explorer_ops::rel_key(vault, path)
        {
            return rel;
        }
        match kind {
            TreeKind::Folder(folder) => format!(
                "folder:{}",
                self.folders
                    .get(folder)
                    .map(|f| f.name.as_str())
                    .unwrap_or_default()
            ),
            TreeKind::Note(note) => format!(
                "untitled:{}",
                self.notes
                    .get(note)
                    .map(|n| n.title.as_str())
                    .unwrap_or_default()
            ),
            TreeKind::Attachment(index) => format!(
                "attachment:{}",
                self.attachments
                    .get(index)
                    .map(|a| a.name.as_str())
                    .unwrap_or_default()
            ),
        }
    }

    fn note_visible(&self, note: &Note) -> bool {
        !self.path_excluded(note.path.as_deref())
    }

    fn attachment_visible(&self, attachment: &AttachmentFile) -> bool {
        (self.show_unsupported_files || attachment.kind.is_supported())
            && !self.path_excluded(Some(&attachment.path))
    }

    fn folder_visible(&self, folder: usize) -> bool {
        !self.path_excluded(self.folders.get(folder).and_then(|f| f.path.as_deref()))
    }

    /// The explorer's visible rows, in the order it paints them. Folders and
    /// notes are rendered recursively so nested vaults are fully visible.
    /// The explorer's flattened rows. Unfiltered rows are memoized:
    /// rebuilding them is quadratic in vault size (every folder
    /// rescans every note/attachment, sorts allocate a lowercase
    /// String per comparison) and painting asked twice per frame
    /// (once for the count, once inside the virtual-list closure).
    /// The fingerprint is linear in name bytes with no allocation.
    /// Painting itself is virtualized (`ui::list::virtual_list`), so
    /// a 5k-file vault only ever builds the rows on screen; the
    /// memoized flatten is the only vault-sized work and it is
    /// cached across frames.
    pub(super) fn tree_rows(&self) -> std::rc::Rc<Vec<TreeEntry>> {
        let needle = self.filter.to_lowercase();
        let filtered = !needle.is_empty();
        let rank = crate::explorer_ops::manual_rank(&self.explorer_manual_order);
        if filtered {
            let mut rows = Vec::new();
            self.push_folder_rows(None, 0, &needle, true, &rank, &mut rows);
            return std::rc::Rc::new(rows);
        }
        let key = TreeCacheKey {
            sort_mode: self.explorer_sort,
            explorer_settings: {
                let mut hash = 0xcbf2_9ce4_8422_2325u64;
                hash = fingerprint_usize(hash, usize::from(self.show_unsupported_files));
                for pattern in &self.excluded_files {
                    hash = fingerprint_bytes(hash, pattern.as_bytes());
                }
                for entry in &self.explorer_manual_order {
                    hash = fingerprint_bytes(hash, entry.as_bytes());
                }
                hash
            },
            expanded: {
                let (mut sum, mut xor) = (0u64, 0u64);
                for folder in &self.expanded {
                    let hashed = fingerprint_usize(0xcbf2_9ce4_8422_2325, *folder);
                    sum = sum.wrapping_add(hashed);
                    xor ^= hashed;
                }
                (self.expanded.len(), sum, xor)
            },
            fingerprint: self.tree_fingerprint(),
        };
        if let Some((cached_key, rows)) = self.tree_cache.borrow().as_ref()
            && *cached_key == key
        {
            return rows.clone();
        }
        let mut rows = Vec::new();
        self.push_folder_rows(None, 0, &needle, false, &rank, &mut rows);
        let rows = std::rc::Rc::new(rows);
        *self.tree_cache.borrow_mut() = Some((key, rows.clone()));
        rows
    }

    /// Names + structure the explorer rows are built from, hashed.
    pub(super) fn tree_fingerprint(&self) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        hash = fingerprint_usize(hash, self.notes.len());
        for note in &self.notes {
            hash = fingerprint_bytes(hash, note.title.as_bytes());
            hash = fingerprint_usize(hash, note.folder.unwrap_or(usize::MAX));
        }
        hash = fingerprint_usize(hash, self.folders.len());
        for folder in &self.folders {
            hash = fingerprint_bytes(hash, folder.name.as_bytes());
            hash = fingerprint_usize(hash, folder.parent.unwrap_or(usize::MAX));
        }
        hash = fingerprint_usize(hash, self.attachments.len());
        for attachment in &self.attachments {
            hash = fingerprint_bytes(hash, attachment.name.as_bytes());
            hash = fingerprint_usize(hash, attachment.folder.unwrap_or(usize::MAX));
        }
        hash
    }

    pub(super) fn push_folder_rows(
        &self,
        parent: Option<usize>,
        depth: usize,
        needle: &str,
        filtered: bool,
        rank: &HashMap<&str, usize>,
        rows: &mut Vec<TreeEntry>,
    ) {
        let mode = self.explorer_sort;
        let mut folder_ids: Vec<usize> = self
            .folders
            .iter()
            .enumerate()
            .filter(|(i, f)| f.parent == parent && self.folder_visible(*i))
            .map(|(i, _)| i)
            .collect();
        folder_ids.sort_by(|a, b| {
            crate::explorer_ops::compare_entries(
                mode,
                rank,
                (mode == crate::explorer_ops::SortMode::Manual)
                    .then(|| self.entry_key(TreeKind::Folder(*a)))
                    .as_deref(),
                &self.folders[*a].name,
                (mode == crate::explorer_ops::SortMode::Manual)
                    .then(|| self.entry_key(TreeKind::Folder(*b)))
                    .as_deref(),
                &self.folders[*b].name,
            )
        });

        for folder in folder_ids {
            if filtered && !self.folder_has_matching_descendant(folder, needle) {
                continue;
            }
            // Empty folders paint too (Obsidian does): they are drop
            // targets and folder-note hosts, not noise.
            let open = filtered || self.expanded.contains(&folder);
            rows.push(TreeEntry {
                row: Row::branch(depth, open),
                kind: TreeKind::Folder(folder),
                label: self.folders[folder].name.clone(),
            });
            if open {
                self.push_folder_rows(Some(folder), depth + 1, needle, filtered, rank, rows);
            }
        }

        let mut root_notes: Vec<usize> = self
            .notes
            .iter()
            .enumerate()
            .filter(|(_, note)| {
                note.folder == parent
                    && self.note_visible(note)
                    && (!filtered || self.matches(note, needle))
            })
            .map(|(i, _)| i)
            .collect();
        root_notes.sort_by(|a, b| {
            crate::explorer_ops::compare_entries(
                mode,
                rank,
                (mode == crate::explorer_ops::SortMode::Manual)
                    .then(|| self.entry_key(TreeKind::Note(*a)))
                    .as_deref(),
                &self.notes[*a].title,
                (mode == crate::explorer_ops::SortMode::Manual)
                    .then(|| self.entry_key(TreeKind::Note(*b)))
                    .as_deref(),
                &self.notes[*b].title,
            )
        });
        rows.extend(root_notes.into_iter().map(|note| TreeEntry {
            row: Row::leaf(depth),
            kind: TreeKind::Note(note),
            label: self.notes[note].title.clone(),
        }));

        // Attachments after the notes in the same folder, by the same
        // sort mode. The explorer filter matches their file names;
        // search/index stay notes-only. Unsupported files hide when
        // the setting says so.
        let mut folder_attachments: Vec<usize> = self
            .attachments
            .iter()
            .enumerate()
            .filter(|(_, attachment)| {
                attachment.folder == parent
                    && self.attachment_visible(attachment)
                    && (!filtered || attachment.name.to_lowercase().contains(needle))
            })
            .map(|(i, _)| i)
            .collect();
        folder_attachments.sort_by(|a, b| {
            crate::explorer_ops::compare_entries(
                mode,
                rank,
                (mode == crate::explorer_ops::SortMode::Manual)
                    .then(|| self.entry_key(TreeKind::Attachment(*a)))
                    .as_deref(),
                &self.attachments[*a].name,
                (mode == crate::explorer_ops::SortMode::Manual)
                    .then(|| self.entry_key(TreeKind::Attachment(*b)))
                    .as_deref(),
                &self.attachments[*b].name,
            )
        });
        rows.extend(folder_attachments.into_iter().map(|index| TreeEntry {
            row: Row::leaf(depth),
            kind: TreeKind::Attachment(index),
            label: self.attachments[index].name.clone(),
        }));
    }

    pub(super) fn folder_has_matching_descendant(&self, folder: usize, needle: &str) -> bool {
        if self
            .notes
            .iter()
            .any(|n| n.folder == Some(folder) && self.note_visible(n) && self.matches(n, needle))
            || self.attachments.iter().any(|a| {
                a.folder == Some(folder)
                    && self.attachment_visible(a)
                    && a.name.to_lowercase().contains(needle)
            })
        {
            return true;
        }
        self.folders.iter().enumerate().any(|(i, f)| {
            f.parent == Some(folder)
                && self.folder_visible(i)
                && self.folder_has_matching_descendant(i, needle)
        })
    }

    /// An arrow key in the explorer. [`tree::step`] says what it meant; opening
    /// a folder is the app's, because the open set is the app's.
    pub(super) fn tree_step(&mut self, direction: Direction, cx: &mut Context<Self>) {
        let rows = self.tree_rows();
        let shape: Vec<Row> = rows.iter().map(|entry| entry.row).collect();
        if shape.is_empty() {
            return;
        }
        self.tree_cursor = self.tree_cursor.min(shape.len() - 1);
        match tree::step(&shape, self.tree_cursor, direction) {
            Some(tree::Move::To(index)) => self.tree_cursor = index,
            Some(tree::Move::Expand(index)) => {
                if let TreeKind::Folder(folder) = rows[index].kind {
                    self.expanded.insert(folder);
                    self.persist_state(cx);
                }
            }
            Some(tree::Move::Collapse(index)) => {
                if let TreeKind::Folder(folder) = rows[index].kind {
                    self.expanded.remove(&folder);
                    self.persist_state(cx);
                }
            }
            None => {}
        }
        cx.notify();
    }

    /// A click on a row. Plain: a folder expands/collapses (and opens
    /// its folder note when it has one), a note is shown, an
    /// attachment opens; the selection becomes just that row.
    /// Ctrl/Cmd+click toggles the row in the multi-selection and
    /// Shift+click selects the anchor range — neither opens anything,
    /// matching Obsidian. Both move the keyboard cursor so the two
    /// ways of getting around agree.
    pub(super) fn tree_click(
        &mut self,
        index: usize,
        modifiers: gpui::Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rows = self.tree_rows();
        let Some(entry) = rows.get(index).cloned() else {
            return;
        };
        self.tree_cursor = index;
        let row_keys: Vec<String> = rows.iter().map(|row| self.entry_key(row.kind)).collect();
        let clicked = self.entry_key(entry.kind);
        let toggle = modifiers.control || modifiers.platform;
        let (kind, anchor) = crate::explorer_ops::apply_click(
            &mut self.explorer_selected,
            self.explorer_anchor.as_deref(),
            &row_keys,
            &clicked,
            toggle,
            modifiers.shift,
        );
        self.explorer_anchor = anchor;
        if kind == crate::explorer_ops::ClickKind::Replace {
            match entry.kind {
                TreeKind::Folder(folder) => {
                    self.toggle_folder(folder, cx);
                    if let Some(note) = self.folder_note(folder) {
                        self.show(note, cx);
                    }
                }
                TreeKind::Note(note) => self.show(note, cx),
                TreeKind::Attachment(index) => self.open_attachment(index, cx),
            }
        }
        window.focus(&self.tree_focus, cx);
        cx.notify();
    }

    pub(super) fn jump_to(&mut self, block: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(note) = self.active_note() else {
            return;
        };
        let Some(open) = self.open.get(&note) else {
            return;
        };
        let animate = !self.settings.reduce_motion;
        open.editor.update(cx, |editor, cx| {
            editor.select_block_to_top_animated(block, animate, cx);
        });
        if open.view.mode.is_reading() {
            // Reading: scroll the read-only surface and focus it,
            // never the hidden editor. The editor selection above
            // still moves, so returning to editing lands here.
            self.scroll_reading_to_animated(note, block, animate, cx);
            let handle = open.view.focus.clone();
            window.focus(&handle, cx);
            cx.notify();
            return;
        }
        let handle = open.editor.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    }

    pub(super) fn focus_search(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.left_open = true;
        self.left_view = LeftView::Search;
        self.focus_search_next = true;
        self.persist_state(cx);
        cx.notify();
    }

    /// Switch the left panel to one of its views, opening it if it was shut.
    pub(crate) fn show_in_left(&mut self, view: LeftView, cx: &mut Context<Self>) {
        let core = match view {
            LeftView::Search => Some("search"),
            LeftView::Bookmarks => Some("bookmarks"),
            LeftView::Tags => Some("tags"),
            LeftView::Calendar => Some("daily-notes"),
            LeftView::Git => Some("git"),
            LeftView::Files | LeftView::Reports | LeftView::Ai => None,
        };
        if let Some(core) = core
            && !self.core_plugin_enabled(core)
        {
            self.show_notice(
                "That panel's core plugin is turned off \u{2014} Settings \u{2192} Core plugins",
                cx,
            );
            return;
        }
        self.left_open = true;
        self.left_view = view;
        self.persist_state(cx);
        cx.notify();
    }

    /// Switch the right panel to one of its views, opening it if it was shut.
    pub(super) fn show_in_right(&mut self, tab: RightTab, cx: &mut Context<Self>) {
        let core = match tab {
            RightTab::Outline => Some("outline"),
            RightTab::Backlinks => Some("backlinks"),
            RightTab::Properties => Some("properties"),
            RightTab::Links | RightTab::Related | RightTab::Tasks => None,
        };
        if let Some(core) = core
            && !self.core_plugin_enabled(core)
        {
            self.show_notice(
                "That panel's core plugin is turned off \u{2014} Settings \u{2192} Core plugins",
                cx,
            );
            return;
        }
        self.right_open = true;
        self.right_tab = tab;
        self.persist_state(cx);
        cx.notify();
    }
}
