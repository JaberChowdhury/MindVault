//! `NotesApp` methods + Settings page for LAN sync (Settings →
//! Sync): the desktop half of phone sync over the local network.
//! The controller and all `vault-sync` crate contact live in
//! `crate::lan_sync`; this file is UI, settings write-through and
//! applying remote changes to the open vault.
//!
//! Remote files are already on disk when an event arrives (the
//! crate applied them), so applying one is the same job the
//! filesystem watcher does — and reuses it: clean notes reload,
//! dirty notes become conflicts and are never overwritten, new
//! notes join the explorer. The one improvement over the watcher
//! path is for a note open in the editor: it reloads in place via
//! `Document::reload`, keeping the editor entity (scroll handle,
//! face, focus) instead of dropping and recreating it.

use super::*;
use crate::lan_sync::{LanEvent, Presence};

impl NotesApp {
    // ---- lifecycle ---------------------------------------------------

    /// Reconcile the controller with the settings + open vault:
    /// start serving when enabled with a vault open, stop
    /// otherwise. Called on toggle, device-name edit, vault
    /// restore/switch. Idempotent.
    pub(super) fn sync_lan_sync_state(&mut self, cx: &mut Context<Self>) {
        let enabled = self.settings.lan_sync_enabled;
        let vault = self.vault_path.clone();
        match (enabled, vault) {
            (true, Some(vault)) => {
                if self.lan_sync.paused_for() == Some(vault.as_path()) {
                    return; // user paused this vault; Resume restarts
                }
                let was_running = self.lan_sync.is_running();
                match self
                    .lan_sync
                    .start(vault, self.settings.lan_device_name.clone())
                {
                    Ok(()) => {
                        if !was_running {
                            self.spawn_lan_sync_drain(cx);
                        }
                    }
                    Err(message) => self.show_notice(message, cx),
                }
            }
            _ => {
                self.lan_sync.stop();
                self.lan_sync_generation += 1;
            }
        }
    }

    /// The 300ms drain loop (the watcher's pattern): events land
    /// even while the window is idle and no render is scheduled.
    /// Generation-guarded so a stop/restart retires the old loop.
    fn spawn_lan_sync_drain(&mut self, cx: &mut Context<Self>) {
        self.lan_sync_generation += 1;
        let generation = self.lan_sync_generation;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(300))
                    .await;
                let keep = this
                    .update(cx, |this, cx| {
                        if this.lan_sync_generation != generation || !this.lan_sync.is_running() {
                            return false;
                        }
                        this.drain_lan_sync(cx);
                        true
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        })
        .detach();
    }

    /// Apply everything the controller has queued.
    pub(super) fn drain_lan_sync(&mut self, cx: &mut Context<Self>) {
        let events = self.lan_sync.poll();
        // The pairing countdown and progress bar repaint on this
        // tick while they are on screen.
        let ticking = self.lan_sync.pairing_code().is_some() || self.lan_sync.progress().is_some();
        if events.is_empty() {
            if ticking {
                cx.notify();
            }
            return;
        }
        for event in events {
            match event {
                LanEvent::Connected { peer_name } => {
                    self.show_notice(format!("LAN sync: connected to {peer_name}"), cx);
                }
                LanEvent::Disconnected => {}
                LanEvent::RemoteChanged { path } => {
                    self.apply_lan_remote_change(&path, cx);
                }
                LanEvent::RemoteDeleted { path } => {
                    self.apply_lan_remote_delete(&path, cx);
                }
                LanEvent::Conflict { path, copy } => {
                    // The copy is a new file; the main path holds
                    // the winning version. Surface both.
                    self.apply_lan_remote_change(&copy, cx);
                    self.apply_lan_remote_change(&path, cx);
                    self.show_notice(
                        format!("Sync conflict in {path} — the other version was kept as {copy}"),
                        cx,
                    );
                }
                LanEvent::Progress { .. } => {}
                LanEvent::SessionFinished(last) => {
                    if last.sent + last.received + last.deleted + last.conflicts > 0 {
                        self.show_notice(last.describe(), cx);
                    }
                    self.refresh_git_status(cx);
                }
                LanEvent::Paired { peer_name, .. } => {
                    self.show_notice(
                        format!("Paired with {peer_name} — it can sync this vault now"),
                        cx,
                    );
                }
                LanEvent::Error(message) => self.show_notice(message, cx),
            }
        }
        cx.notify();
    }

    /// A file the peer wrote is on disk; fold it into the vault
    /// exactly like an external edit (see module docs).
    fn apply_lan_remote_change(&mut self, rel: &str, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        let path = vault.join(rel.split('/').collect::<PathBuf>());
        if is_markdown_rel(rel) {
            // Open + clean: reload in place, preserving the editor
            // (scroll/face/focus) and, as far as Document::reload
            // allows, the caret. Open + dirty: never overwrite —
            // the conflict banner takes it from here.
            if let Some(note) = self.note_index_for_path(&path)
                && self.open.contains_key(&note)
            {
                if self.dirty.contains(&note) {
                    self.conflicts.insert(note);
                    self.watcher_status = Some(format!(
                        "\u{201c}{}\u{201d} changed on your other device; your unsaved edits are kept.",
                        self.notes[note].title
                    ));
                    return;
                }
                if let Ok(raw) = std::fs::read_to_string(&path) {
                    let hash = crate::watcher::content_hash(raw.as_bytes());
                    if self.disk_hashes.get(&path) == Some(&hash) {
                        return; // watcher already applied it
                    }
                    self.disk_hashes.insert(path.clone(), hash);
                    self.index_path_from_disk(&path);
                    let (frontmatter, body) = frontmatter::split(&raw);
                    self.notes[note].frontmatter = frontmatter;
                    self.notes[note].source = body.clone();
                    self.conflicts.remove(&note);
                    self.missing.remove(&note);
                    self.reload_open_document(note, &body, cx);
                    return;
                }
            }
            self.handle_external_change(
                crate::watcher::VaultChange {
                    path,
                    kind: crate::watcher::ChangeKind::Modified,
                },
                cx,
            );
        } else if crate::todo_format::is_todo_path(&path) {
            self.handle_external_change(
                crate::watcher::VaultChange {
                    path,
                    kind: crate::watcher::ChangeKind::Modified,
                },
                cx,
            );
        } else if path.is_file() && !self.attachments.iter().any(|a| a.path == path) {
            // Attachments/images/etc.: the watcher only tracks
            // notes and boards, so register the new file here.
            let folder = self.ensure_folder_for_path(&path);
            self.attachments.push(AttachmentFile {
                name: path
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_else(|| rel.to_string()),
                kind: crate::attachments::classify(&path),
                path,
                folder,
            });
        }
    }

    fn apply_lan_remote_delete(&mut self, rel: &str, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        let path = vault.join(rel.split('/').collect::<PathBuf>());
        if is_markdown_rel(rel) || crate::todo_format::is_todo_path(&path) {
            // Same as an external delete: a dirty/open buffer is
            // kept and flagged missing, a clean note leaves the
            // explorer (decide_action in watcher.rs).
            self.handle_external_change(
                crate::watcher::VaultChange {
                    path,
                    kind: crate::watcher::ChangeKind::Removed,
                },
                cx,
            );
        } else {
            self.attachments.retain(|a| a.path != path);
            if self.attachment_preview.as_deref() == Some(path.as_path()) {
                self.attachment_preview = None;
            }
        }
    }

    // ---- Settings actions (all write-through) -------------------------

    pub(crate) fn toggle_lan_sync(&mut self, cx: &mut Context<Self>) {
        self.settings.lan_sync_enabled = !self.settings.lan_sync_enabled;
        if self.settings.lan_sync_enabled && self.vault_path.is_none() {
            self.show_notice("Open a vault to sync it over your local network", cx);
        }
        self.persist_state(cx);
        self.sync_lan_sync_state(cx);
        cx.notify();
    }

    /// Device-name field edit (subscription in `NotesApp::new`):
    /// persist at once; restart announce/server under the new name
    /// after a short pause in typing, so a rename does not drop a
    /// live session per keystroke.
    pub(crate) fn lan_device_name_changed(&mut self, value: String, cx: &mut Context<Self>) {
        if value == self.settings.lan_device_name {
            return; // restore echo
        }
        self.settings.lan_device_name = value;
        self.persist_state(cx);
        self.lan_name_debounce += 1;
        let generation = self.lan_name_debounce;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(800))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.lan_name_debounce == generation {
                    this.sync_lan_sync_state(cx);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn lan_sync_now(&mut self, cx: &mut Context<Self>) {
        if !self.settings.lan_sync_enabled {
            self.show_notice("Turn on LAN sync first", cx);
            return;
        }
        if self.lan_sync.is_paused() {
            self.show_notice("LAN sync is paused — resume it to sync", cx);
            return;
        }
        if let Presence::Connected(peer) = self.lan_sync.presence() {
            let peer = peer.clone();
            self.show_notice(format!("Already connected to {peer} — edits sync live"), cx);
            return;
        }
        if !self.lan_sync.sync_now() {
            self.show_notice("Already searching for a paired device", cx);
        }
        cx.notify();
    }

    pub(crate) fn lan_begin_pairing(&mut self, cx: &mut Context<Self>) {
        if !self.lan_sync.is_running() {
            self.show_notice("Turn on LAN sync before pairing a device", cx);
            return;
        }
        self.lan_sync.begin_pairing();
        cx.notify();
    }

    pub(crate) fn lan_cancel_pairing(&mut self, cx: &mut Context<Self>) {
        self.lan_sync.cancel_pairing();
        cx.notify();
    }

    pub(crate) fn lan_copy_pairing_payload(&mut self, cx: &mut Context<Self>) {
        if let Some(payload) = self.lan_sync.pairing_payload() {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(payload));
            self.show_notice("Pairing link copied", cx);
        }
    }

    pub(crate) fn lan_pause(&mut self, cx: &mut Context<Self>) {
        self.lan_sync.pause();
        self.lan_sync_generation += 1;
        cx.notify();
    }

    pub(crate) fn lan_resume(&mut self, cx: &mut Context<Self>) {
        self.lan_sync.clear_pause();
        self.sync_lan_sync_state(cx);
        cx.notify();
    }

    pub(crate) fn lan_pause_transfers(&mut self, cx: &mut Context<Self>) {
        self.lan_sync.pause_transfers();
        cx.notify();
    }

    pub(crate) fn lan_resume_transfers(&mut self, cx: &mut Context<Self>) {
        self.lan_sync.resume_transfers();
        cx.notify();
    }

    pub(crate) fn lan_cancel_transfers(&mut self, cx: &mut Context<Self>) {
        self.lan_sync.cancel_transfers();
        cx.notify();
    }

    pub(crate) fn lan_forget_peer(&mut self, peer_id: &str, cx: &mut Context<Self>) {
        let vault = self.vault_path.clone();
        self.lan_sync.forget_peer(peer_id, vault.as_deref());
        self.show_notice("Device unpaired — its token no longer works", cx);
        cx.notify();
    }

    /// Status-bar pill text while LAN sync is on (None = no pill).
    pub(crate) fn lan_sync_pill(&self) -> Option<(String, bool)> {
        if !self.settings.lan_sync_enabled {
            return None;
        }
        Some(match self.lan_sync.presence() {
            Presence::Connected(peer) => (peer.clone(), true),
            Presence::Connecting => ("Syncing…".to_string(), false),
            Presence::Searching => ("LAN sync".to_string(), false),
            Presence::Off => {
                if self.lan_sync.is_paused() {
                    ("LAN sync paused".to_string(), false)
                } else {
                    ("LAN sync".to_string(), false)
                }
            }
        })
    }

    /// SHOT_SETTINGS=sync seed: Settings → Sync with a paired,
    /// connected phone and a code on screen. In-memory only; no
    /// listener is started and nothing persists.
    pub(super) fn seed_lan_sync_shot(&mut self, cx: &mut Context<Self>) {
        self.settings.open = true;
        self.settings.tab = crate::settings::SettingsTab::Sync;
        self.settings.lan_sync_enabled = true;
        let name = self.settings.lan_device_name.clone();
        self.lan_device_name_field
            .update(cx, |field, cx| field.set_content(name.clone(), cx));
        self.lan_sync.seed_shot(name);
    }
}

fn is_markdown_rel(rel: &str) -> bool {
    let lower = rel.to_ascii_lowercase();
    lower.ends_with(".md") || lower.ends_with(".markdown")
}

/// Settings → Sync page, in the grouped-card style of the other
/// tabs (see `settings.rs`).
pub(crate) fn render_sync_settings(
    app: &NotesApp,
    theme: &Theme,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    use crate::settings::{
        Scope, group_card, group_footnote, group_header, group_text_row, setting_row,
    };

    let settings = app.settings();
    let lan = &app.lan_sync;
    let enabled = settings.lan_sync_enabled;
    let running = lan.is_running();
    let presence = match lan.presence() {
        Presence::Off => {
            if lan.is_paused() {
                "Paused".to_string()
            } else if enabled && app.vault_path.is_none() {
                "On — open a vault to start".to_string()
            } else {
                "Off".to_string()
            }
        }
        Presence::Searching => "Waiting for a device on this network".to_string(),
        Presence::Connecting => "Searching for paired devices…".to_string(),
        Presence::Connected(peer) => format!("Connected to {peer}"),
    };
    let status = lan
        .status()
        .map(str::to_string)
        .unwrap_or_else(|| presence.clone());

    let mut main_rows: Vec<AnyElement> = vec![
        setting_row(
            theme,
            "Sync this vault over your local network",
            "Off by default. While on, paired devices on the same Wi-Fi can sync this vault directly with this computer — no account, no cloud. Edits push live while both are open.",
            toggle(
                theme,
                enabled,
                "lan-sync-enabled-toggle",
                cx.listener(|this, _, _, cx| this.toggle_lan_sync(cx)),
            ),
        ),
        setting_row(
            theme,
            "Status",
            &status,
            gpui::div()
                .px(px(theme::layout::space_10()))
                .py(px(theme::layout::space_6()))
                .rounded(px(theme::corner::radius(8.0)))
                .bg(theme.surface_raised)
                .border_1()
                .border_color(theme.border_faint)
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(if matches!(lan.presence(), Presence::Connected(_)) {
                    theme.success
                } else {
                    theme.text_muted
                })
                .child(presence)
                .into_any_element(),
        ),
        setting_row(
            theme,
            "This device's name",
            "Shown on your phone when it finds this computer. Defaults to the computer's hostname.",
            stack::column()
                .w(px(theme::layout::WIDTH_260))
                .child(app.lan_device_name_field.clone())
                .into_any_element(),
        ),
    ];

    if let Some((path, done, total)) = lan.progress() {
        let fraction = if *total > 0 {
            *done as f32 / *total as f32
        } else {
            0.0
        };
        main_rows.push(
            stack::column()
                .w_full()
                .gap(px(theme::layout::space_6()))
                .px(px(theme::layout::space_16()))
                .py(px(theme::layout::space_12()))
                .child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .text_color(theme.text_muted)
                        .child(format!(
                            "Transferring {path} — {} of {}",
                            human_bytes(*done),
                            human_bytes(*total)
                        )),
                )
                .child(
                    gpui::div()
                        .h(px(theme::layout::HEIGHT_4))
                        .w_full()
                        .rounded(px(theme::layout::RADIUS_2))
                        .bg(theme.surface_raised)
                        .child(
                            gpui::div()
                                .h_full()
                                .w(gpui::relative(fraction.clamp(0.0, 1.0)))
                                .rounded(px(theme::layout::RADIUS_2))
                                .bg(theme.accent),
                        ),
                )
                .child(
                    stack::row()
                        .items_center()
                        .gap(px(theme::layout::space_8()))
                        .child(if lan.transfers_paused() {
                            theme
                                .button("Resume transfer", ButtonStyle::Secondary, None)
                                .id("lan-transfer-resume")
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.lan_resume_transfers(cx)),
                                )
                                .into_any_element()
                        } else {
                            theme
                                .button("Pause transfer", ButtonStyle::Secondary, None)
                                .id("lan-transfer-pause")
                                .tooltip(|window, cx| {
                                    Tooltip::text(
                                        "Hold large files; small edits keep syncing",
                                        window,
                                        cx,
                                    )
                                })
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.lan_pause_transfers(cx)),
                                )
                                .into_any_element()
                        })
                        .child(
                            theme
                                .button("Cancel transfer", ButtonStyle::Secondary, None)
                                .id("lan-transfer-cancel")
                                .tooltip(|window, cx| {
                                    Tooltip::text(
                                        "Stop this file; it resumes on the next sync",
                                        window,
                                        cx,
                                    )
                                })
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.lan_cancel_transfers(cx)),
                                ),
                        ),
                )
                .into_any_element(),
        );
    }

    let connecting = matches!(lan.presence(), Presence::Connecting);
    let mut actions = stack::row()
        .items_center()
        .gap(px(theme::layout::space_8()));
    actions = actions.child(
        theme
            .button(
                if connecting {
                    "Searching…"
                } else {
                    "Sync now"
                },
                ButtonStyle::Prominent,
                None,
            )
            .id("lan-sync-now")
            .tooltip(|window, cx| {
                Tooltip::text(
                    "Find a paired device on this network and sync with it",
                    window,
                    cx,
                )
            })
            .on_click(cx.listener(|this, _, _, cx| this.lan_sync_now(cx))),
    );
    if running {
        actions = actions.child(
            theme
                .button("Pause", ButtonStyle::Secondary, None)
                .id("lan-sync-pause")
                .tooltip(|window, cx| {
                    Tooltip::text(
                        "Stop listening until you resume (stays enabled)",
                        window,
                        cx,
                    )
                })
                .on_click(cx.listener(|this, _, _, cx| this.lan_pause(cx))),
        );
    } else if lan.is_paused() {
        actions = actions.child(
            theme
                .button("Resume", ButtonStyle::Secondary, None)
                .id("lan-sync-resume")
                .on_click(cx.listener(|this, _, _, cx| this.lan_resume(cx))),
        );
    }
    main_rows.push(setting_row(
        theme,
        "Sync now",
        "Discovers paired devices for a few seconds and syncs with the first one found. While connected, edits keep syncing live.",
        actions.into_any_element(),
    ));

    // ---- Pairing ------------------------------------------------------
    let mut pairing_rows: Vec<AnyElement> = Vec::new();
    if let Some((code, seconds_left)) = lan.pairing_code() {
        // The crate's code is already grouped: XXXX-XXXX.
        let spaced = code;
        pairing_rows.push(
            stack::column()
                .w_full()
                .items_center()
                .gap(px(theme::layout::space_6()))
                .px(px(theme::layout::space_16()))
                .py(px(theme::layout::space_18()))
                .child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_DISPLAY)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(spaced),
                )
                .child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .text_color(theme.text_muted)
                        .child(format!(
                            "Enter this code on your phone within {}:{:02}. It works once.",
                            seconds_left / 60,
                            seconds_left % 60
                        )),
                )
                .into_any_element(),
        );
        if let Some(payload) = lan.pairing_payload() {
            pairing_rows.push(setting_row(
                theme,
                "Pairing link",
                "Or paste this into MindVault on your phone instead of typing the code.",
                stack::row()
                    .items_center()
                    .gap(px(theme::layout::space_8()))
                    .child(
                        gpui::div()
                            .max_w(px(theme::layout::WIDTH_300))
                            .truncate()
                            .px(px(theme::layout::space_10()))
                            .py(px(theme::layout::space_6()))
                            .rounded(px(theme::corner::radius(8.0)))
                            .bg(theme.surface_raised)
                            .border_1()
                            .border_color(theme.border_faint)
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .text_color(theme.text_muted)
                            .child(payload),
                    )
                    .child(
                        theme
                            .button("Copy", ButtonStyle::Secondary, None)
                            .id("lan-pairing-copy")
                            .on_click(
                                cx.listener(|this, _, _, cx| this.lan_copy_pairing_payload(cx)),
                            ),
                    )
                    .child(
                        theme
                            .button("Cancel code", ButtonStyle::Secondary, None)
                            .id("lan-pairing-cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.lan_cancel_pairing(cx))),
                    )
                    .into_any_element(),
            ));
        }
    } else {
        pairing_rows.push(setting_row(
            theme,
            "Pair a new device",
            if running {
                "Shows an 8-character code for five minutes. The phone enters it once; after that it reconnects on its own."
            } else {
                "Turn on LAN sync above first — pairing needs the listener running."
            },
            theme
                .button("Show pairing code", ButtonStyle::Secondary, None)
                .id("lan-pairing-show")
                .on_click(cx.listener(|this, _, _, cx| this.lan_begin_pairing(cx)))
                .into_any_element(),
        ));
    }

    // ---- Paired devices ------------------------------------------------
    let peers = lan.paired_peers(app.vault_path.as_deref());
    let mut peer_rows: Vec<AnyElement> = Vec::new();
    if peers.is_empty() {
        peer_rows.push(group_text_row(
            theme,
            "No paired devices yet. Pair your phone once and it can sync this vault whenever both are on the same network.",
        ));
    }
    for peer in peers {
        let peer_id = peer.peer_id.clone();
        let last = if peer.last_seen > 0 {
            format!(
                "Last synced {}",
                crate::data_safety::format_age(
                    (peer.last_seen as u64).saturating_mul(1000),
                    now_ms()
                )
            )
        } else {
            "Paired, not synced yet".to_string()
        };
        peer_rows.push(setting_row(
            theme,
            &peer.name,
            &last,
            theme
                .button("Forget", ButtonStyle::Secondary, None)
                .id(SharedString::from(format!("lan-forget-{}", peer.peer_id)))
                .tooltip(|window, cx| {
                    Tooltip::text("Unpair: this device's token stops working", window, cx)
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.lan_forget_peer(&peer_id, cx);
                }))
                .into_any_element(),
        ));
    }

    // ---- Last sync ------------------------------------------------------
    let last_rows: Vec<AnyElement> = match lan.last_sync() {
        Some(last) => vec![setting_row(
            theme,
            &last.describe(),
            &format!(
                "Finished {}",
                crate::data_safety::format_age(
                    (last.finished_at as u64).saturating_mul(1000),
                    now_ms()
                )
            ),
            gpui::div().into_any_element(),
        )],
        None => vec![group_text_row(
            theme,
            "Nothing synced yet this session. The first sync copies the whole vault; after that only changes travel.",
        )],
    };

    stack::column()
        .gap(px(theme::layout::space_0()))
        .child(group_header(theme, "LAN sync", Some(Scope::Vault), None))
        .child(group_card(theme, main_rows))
        .child(group_header(theme, "Pairing", None, None))
        .child(group_card(theme, pairing_rows))
        .child(group_header(theme, "Paired devices", None, None))
        .child(group_card(theme, peer_rows))
        .child(group_header(theme, "Last sync", None, None))
        .child(group_card(theme, last_rows))
        .child(group_footnote(
            theme,
            "Sync is direct and encrypted between your devices on the same network — nothing goes through a server. Pairing tokens live in .mindvault/sync-peers.json inside this vault; forgetting a device revokes its token. If both sides edit the same note, neither version is lost: one becomes a \u{201c}(conflict …)\u{201d} copy beside it.",
        ))
        .into_any_element()
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// The settings toggle switch (same shape as Settings → AI's).
fn toggle(
    theme: &Theme,
    enabled: bool,
    id: &'static str,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    gpui::div()
        .id(id)
        .role(gpui::Role::Switch)
        .aria_label("Sync this vault over your local network")
        .aria_toggled(if enabled {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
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
        .tooltip(|window, cx| Tooltip::text("Toggle LAN sync for this vault", window, cx))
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
