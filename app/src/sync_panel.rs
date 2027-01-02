//! The Sync dialog (Wave 12): git sync strategy, remote
//! WebDAV/S3 target, dry-run preview, and the conflict-resolution
//! UI. Backend is `sync.rs`; this module is state, timers, async
//! plumbing and paint, following `git_panel.rs`'s patterns.
//!
//! Write-through: every control here persists immediately (per
//! vault, `.mindvault/state.json`) — text fields subscribe to
//! `FieldEvent::Changed` like the attachments-folder field, chips
//! and toggles persist on click. The one thing never written to
//! settings is the secret: the password field is secure-masked,
//! "Save credential" puts it in the OS keychain (`secrets.rs`) and
//! clears the field, and sync reads it back from the keychain on a
//! background thread at run time.

use std::time::Duration;

use gpui::{AnyElement, Context, Entity, SharedString, prelude::*, px};
use theme::{TextStyle, Theme};
use ui::icons::glyph;
use ui::input::{FieldEvent, TextField};
use ui::scroll::{self, Axes};
use ui::stack;
use ui::widgets::{ButtonStyle, Buttons as _, Icons as _};

use crate::app::NotesApp;
use crate::secrets::{KeyringStore, SecretStore as _};
use crate::shell;
use crate::sync::{ConflictChoice, PlanAction, RemoteKind, SyncPlan, SyncStatus};

pub(crate) struct SyncPanelState {
    pub(crate) open: bool,
    busy: Option<String>,
    message: Option<(String, bool)>,
    pub(crate) status: SyncStatus,
    plan: Option<SyncPlan>,
    plan_dry_run: bool,
    report_summary: Option<String>,
    /// Conflicted files (vault-relative display paths) from the
    /// last git snapshot/sync, for the resolution list.
    conflicts: Vec<String>,
    merge_in_progress: bool,
    /// `None` = not checked yet, `Some(bool)` = keychain holds a
    /// credential for the current target kind.
    credential_stored: Option<bool>,
    endpoint_field: Entity<TextField>,
    bucket_field: Entity<TextField>,
    region_field: Entity<TextField>,
    prefix_field: Entity<TextField>,
    username_field: Entity<TextField>,
    secret_field: Entity<TextField>,
    git_task: Option<gpui::Task<()>>,
    remote_task: Option<gpui::Task<()>>,
}

impl SyncPanelState {
    pub(crate) fn new(cx: &mut Context<NotesApp>) -> Self {
        let endpoint_field = cx.new(|cx| {
            TextField::new(cx).with_placeholder("https://dav.example.com/remote.php/dav/files/me")
        });
        let bucket_field = cx.new(|cx| TextField::new(cx).with_placeholder("my-vault-bucket"));
        let region_field = cx.new(|cx| TextField::new(cx).with_placeholder("us-east-1"));
        let prefix_field = cx.new(|cx| TextField::new(cx).with_placeholder("mindvault/my-vault"));
        let username_field =
            cx.new(|cx| TextField::new(cx).with_placeholder("username / access key id"));
        let secret_field = cx.new(|cx| {
            TextField::new(cx)
                .with_placeholder("password / secret access key")
                .with_secure(true)
        });
        // Write-through subscriptions: a field edit persists at once
        // (restore sets the setting before the field, so an equal
        // value is the restore echo, not a user edit).
        macro_rules! write_through {
            ($field:expr, $slot:ident) => {
                cx.subscribe(&$field, |this, field, event, cx| {
                    if let FieldEvent::Changed(_) = event {
                        let value = field.read(cx).content().to_string();
                        if value != this.settings().sync.remote.$slot {
                            this.settings_mut().sync.remote.$slot = value;
                            this.persist_state(cx);
                            cx.notify();
                        }
                    }
                })
                .detach();
            };
        }
        write_through!(endpoint_field, endpoint);
        write_through!(bucket_field, bucket);
        write_through!(region_field, region);
        write_through!(prefix_field, prefix);
        write_through!(username_field, username);
        Self {
            open: false,
            busy: None,
            message: None,
            status: SyncStatus::Off,
            plan: None,
            plan_dry_run: true,
            report_summary: None,
            conflicts: Vec::new(),
            merge_in_progress: false,
            credential_stored: None,
            endpoint_field,
            bucket_field,
            region_field,
            prefix_field,
            username_field,
            secret_field,
            git_task: None,
            remote_task: None,
        }
    }

    fn set_message(&mut self, text: String, is_error: bool) {
        self.message = Some((text, is_error));
    }
}

impl NotesApp {
    // ---- open/close -----------------------------------------------------

    pub(crate) fn open_sync_dialog(&mut self, cx: &mut Context<Self>) {
        self.sync_panel.open = true;
        self.sync_fields_from_settings(cx);
        self.refresh_sync_conflicts(cx);
        self.check_sync_credential(cx);
        cx.notify();
    }

    pub(crate) fn close_sync_dialog(&mut self, cx: &mut Context<Self>) {
        self.sync_panel.open = false;
        cx.notify();
    }

    /// Escape closes the sync dialog; returns whether it did.
    pub(crate) fn sync_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.sync_panel.open {
            self.close_sync_dialog(cx);
            true
        } else {
            false
        }
    }

    /// Mirror persisted remote settings into the text fields (the
    /// write-through subscriptions treat equal values as echoes).
    pub(crate) fn sync_fields_from_settings(&mut self, cx: &mut Context<Self>) {
        let remote = self.settings().sync.remote.clone();
        let fields = [
            (self.sync_panel.endpoint_field.clone(), remote.endpoint),
            (self.sync_panel.bucket_field.clone(), remote.bucket),
            (self.sync_panel.region_field.clone(), remote.region),
            (self.sync_panel.prefix_field.clone(), remote.prefix),
            (self.sync_panel.username_field.clone(), remote.username),
        ];
        for (field, value) in fields {
            field.update(cx, |field, cx| field.set_content(value, cx));
        }
    }

    /// Status after a vault restore/switch: opted-in vaults start
    /// idle, others off; a previous vault's outcome never carries.
    pub(crate) fn reset_sync_status(&mut self) {
        self.sync_panel.status = if self.settings().sync.any_auto() {
            SyncStatus::Idle
        } else {
            SyncStatus::Off
        };
        self.sync_panel.plan = None;
        self.sync_panel.report_summary = None;
        self.sync_panel.conflicts.clear();
        self.sync_panel.merge_in_progress = false;
        self.sync_panel.credential_stored = None;
    }

    // ---- settings setters (write-through) --------------------------------

    pub(crate) fn set_git_sync_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.settings_mut().sync.git.enabled = enabled;
        self.persist_state(cx);
        self.arm_sync_timers(cx);
        if !enabled && !self.settings().sync.any_auto() {
            self.sync_panel.status = SyncStatus::Off;
        } else if enabled && self.sync_panel.status == SyncStatus::Off {
            self.sync_panel.status = SyncStatus::Idle;
        }
        cx.notify();
    }

    pub(crate) fn set_git_sync_interval(&mut self, minutes: u32, cx: &mut Context<Self>) {
        self.settings_mut().sync.git.interval_minutes = minutes.clamp(1, 1440);
        self.persist_state(cx);
        self.arm_sync_timers(cx);
        cx.notify();
    }

    pub(crate) fn set_remote_kind(&mut self, kind: RemoteKind, cx: &mut Context<Self>) {
        self.settings_mut().sync.remote.kind = kind;
        self.persist_state(cx);
        self.sync_panel.credential_stored = None;
        self.arm_sync_timers(cx);
        self.check_sync_credential(cx);
        cx.notify();
    }

    pub(crate) fn set_remote_auto(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.settings_mut().sync.remote.auto_enabled = enabled;
        self.persist_state(cx);
        self.arm_sync_timers(cx);
        cx.notify();
    }

    pub(crate) fn set_remote_interval(&mut self, minutes: u32, cx: &mut Context<Self>) {
        self.settings_mut().sync.remote.interval_minutes = minutes.clamp(1, 1440);
        self.persist_state(cx);
        self.arm_sync_timers(cx);
        cx.notify();
    }

    // ---- timers ------------------------------------------------------------

    /// (Re)arm the git/remote interval timers from current settings.
    /// Called on vault restore and whenever a sync setting changes;
    /// replacing a task cancels its previous loop.
    pub(crate) fn arm_sync_timers(&mut self, cx: &mut Context<Self>) {
        self.sync_panel.git_task = None;
        self.sync_panel.remote_task = None;
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        let settings = self.settings().sync.clone();
        if settings.git.enabled && self.settings().git_integration_enabled {
            let interval = Duration::from_secs(u64::from(settings.git.interval_minutes) * 60);
            let vault = vault.clone();
            self.sync_panel.git_task = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(interval).await;
                    let keep_going = this
                        .update(cx, |this, cx| {
                            if this.vault_path.as_deref() != Some(vault.as_path())
                                || !this.settings().sync.git.enabled
                            {
                                return false;
                            }
                            this.run_git_sync(cx);
                            true
                        })
                        .unwrap_or(false);
                    if !keep_going {
                        break;
                    }
                }
            }));
        }
        if settings.remote.auto_enabled && settings.remote.kind != RemoteKind::Off {
            let interval = Duration::from_secs(u64::from(settings.remote.interval_minutes) * 60);
            self.sync_panel.remote_task = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(interval).await;
                    let keep_going = this
                        .update(cx, |this, cx| {
                            if this.vault_path.as_deref() != Some(vault.as_path())
                                || !this.settings().sync.remote.auto_enabled
                                || this.settings().sync.remote.kind == RemoteKind::Off
                            {
                                return false;
                            }
                            this.run_remote_sync(false, cx);
                            true
                        })
                        .unwrap_or(false);
                    if !keep_going {
                        break;
                    }
                }
            }));
        }
    }

    // ---- credential (OS keychain only) --------------------------------------

    fn sync_secret_username(&self) -> Option<String> {
        let vault = self.vault_path.as_ref()?;
        let secret_id = self.settings().sync.remote.kind.secret_id()?;
        Some(crate::secrets::sync_username(
            &crate::secrets::vault_fingerprint(vault),
            secret_id,
        ))
    }

    fn check_sync_credential(&mut self, cx: &mut Context<Self>) {
        let Some(username) = self.sync_secret_username() else {
            self.sync_panel.credential_stored = None;
            return;
        };
        cx.spawn(async move |this, cx| {
            let stored = cx
                .background_spawn(async move {
                    KeyringStore.get(&username).map(|value| value.is_some())
                })
                .await;
            this.update(cx, |this, cx| {
                this.sync_panel.credential_stored = stored.ok();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn save_sync_credential(&mut self, cx: &mut Context<Self>) {
        let secret = self.sync_panel.secret_field.read(cx).content().to_string();
        if secret.is_empty() {
            self.sync_panel
                .set_message("Enter the password / secret key first.".to_string(), true);
            cx.notify();
            return;
        }
        let Some(username) = self.sync_secret_username() else {
            self.sync_panel.set_message(
                "Choose WebDAV or S3 (and open a vault) before saving a credential.".to_string(),
                true,
            );
            cx.notify();
            return;
        };
        // Clear the field at once: the secret's home is the keychain.
        self.sync_panel
            .secret_field
            .update(cx, |field, cx| field.set_content("", cx));
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { KeyringStore.set(&username, &secret) })
                .await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(()) => {
                        this.sync_panel.credential_stored = Some(true);
                        this.sync_panel.set_message(
                            "Credential saved to the OS keychain. It is never written to \
                             the vault or settings."
                                .to_string(),
                            false,
                        );
                    }
                    Err(error) => this.sync_panel.set_message(error, true),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn delete_sync_credential(&mut self, cx: &mut Context<Self>) {
        let Some(username) = self.sync_secret_username() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { KeyringStore.delete(&username) })
                .await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(()) => {
                        this.sync_panel.credential_stored = Some(false);
                        this.sync_panel.set_message(
                            "Credential removed from the OS keychain.".to_string(),
                            false,
                        );
                    }
                    Err(error) => this.sync_panel.set_message(error, true),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ---- git sync -------------------------------------------------------------

    pub(crate) fn run_git_sync(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            self.show_notice("Open a vault to sync", cx);
            return;
        };
        if self.sync_panel.busy.is_some() {
            return;
        }
        self.sync_panel.busy = Some("Git sync".to_string());
        self.sync_panel.status = SyncStatus::Syncing("git".to_string());
        self.progress_toast("sync", "Syncing…", Some("Git".to_string()), None, cx);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { crate::sync::git_sync_once(&vault) })
                .await;
            this.update(cx, |this, cx| {
                this.sync_panel.busy = None;
                this.finish_progress_toast("sync", cx);
                match result {
                    Ok(report) => {
                        this.sync_panel.conflicts = report.conflicts.clone();
                        if report.conflicts.is_empty() {
                            this.sync_panel.status = SyncStatus::Ok(format!(
                                "git {}",
                                chrono::Local::now().format("%H:%M")
                            ));
                            this.sync_panel.merge_in_progress = false;
                        } else {
                            this.sync_panel.status = SyncStatus::Conflicts(report.conflicts.len());
                            this.sync_panel.merge_in_progress = true;
                        }
                        this.sync_panel.set_message(report.message, false);
                    }
                    Err(error) => {
                        this.sync_panel.status = SyncStatus::Error(error.clone());
                        this.sync_panel.set_message(error.clone(), true);
                        this.show_error_retry(
                            "Git sync failed",
                            &error,
                            |this, cx| this.run_git_sync(cx),
                            cx,
                        );
                    }
                }
                this.refresh_git_status(cx);
                this.refresh_git_panel(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Refresh the conflict list from a fresh git snapshot (dialog
    /// open, after a resolution).
    fn refresh_sync_conflicts(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        if !self.settings().git_integration_enabled {
            return;
        }
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { crate::git::snapshot(&vault) })
                .await;
            this.update(cx, |this, cx| {
                if let Ok(Some(snapshot)) = result {
                    this.sync_panel.conflicts = snapshot
                        .conflicted
                        .iter()
                        .map(|entry| entry.display.clone())
                        .collect();
                    this.sync_panel.merge_in_progress = snapshot.operation.is_some();
                    if !this.sync_panel.conflicts.is_empty() {
                        this.sync_panel.status =
                            SyncStatus::Conflicts(this.sync_panel.conflicts.len());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn resolve_sync_conflict(
        &mut self,
        display: String,
        choice: ConflictChoice,
        cx: &mut Context<Self>,
    ) {
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        if self.sync_panel.busy.is_some() {
            return;
        }
        self.sync_panel.busy = Some("Resolving conflict".to_string());
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    crate::sync::resolve_git_conflict(&vault, &display, choice)
                })
                .await;
            this.update(cx, |this, cx| {
                this.sync_panel.busy = None;
                match result {
                    Ok(message) => this.sync_panel.set_message(message, false),
                    Err(error) => this.sync_panel.set_message(error, true),
                }
                this.refresh_sync_conflicts(cx);
                this.refresh_git_status(cx);
                this.refresh_git_panel(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn complete_sync_merge(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        if self.sync_panel.busy.is_some() {
            return;
        }
        self.sync_panel.busy = Some("Completing merge".to_string());
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { crate::sync::complete_git_merge(&vault) })
                .await;
            this.update(cx, |this, cx| {
                this.sync_panel.busy = None;
                match result {
                    Ok(message) => {
                        this.sync_panel.merge_in_progress = false;
                        this.sync_panel.status = SyncStatus::Idle;
                        this.sync_panel.set_message(message, false);
                    }
                    Err(error) => this.sync_panel.set_message(error, true),
                }
                this.refresh_sync_conflicts(cx);
                this.refresh_git_status(cx);
                this.refresh_git_panel(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    // ---- remote sync ------------------------------------------------------------

    /// Dry-run preview (`dry_run`) or a real remote sync. The secret
    /// is read from the OS keychain on the background thread; a
    /// missing credential is an honest error, never a plaintext
    /// fallback.
    pub(crate) fn run_remote_sync(&mut self, dry_run: bool, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            self.show_notice("Open a vault to sync", cx);
            return;
        };
        if self.sync_panel.busy.is_some() {
            return;
        }
        // Persist the sanitized form of what the fields hold, so the
        // run and the stored settings agree.
        let sanitized = self.settings().sync.clone().sanitized();
        if sanitized != self.settings().sync {
            self.settings_mut().sync = sanitized;
            self.persist_state(cx);
            self.sync_fields_from_settings(cx);
        }
        let remote = self.settings().sync.remote.clone();
        if let Err(error) = remote.validate() {
            self.sync_panel.set_message(error.clone(), true);
            self.sync_panel.status = SyncStatus::Error(error);
            self.sync_panel.open = true;
            cx.notify();
            return;
        }
        let Some(username) = self.sync_secret_username() else {
            return;
        };
        let label = if dry_run {
            "Previewing remote sync"
        } else {
            "Remote sync"
        };
        self.sync_panel.busy = Some(label.to_string());
        if !dry_run {
            self.sync_panel.status = SyncStatus::Syncing(remote.kind.label().to_string());
            self.progress_toast(
                "sync",
                "Syncing…",
                Some(remote.kind.label().to_string()),
                None,
                cx,
            );
        }
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let secret = KeyringStore.get(&username)?.ok_or_else(|| {
                        "No credential in the OS keychain for this target. Enter the \
                         password / secret key in the Sync dialog and save it first."
                            .to_string()
                    })?;
                    let transport = crate::sync::transport_for(&remote, secret)?;
                    let target = transport.describe();
                    let base_path = remote.base_manifest_path(&vault);
                    crate::sync::remote_sync(&vault, transport.as_ref(), &base_path, dry_run)
                        .map(|(plan, report)| (plan, report, target))
                })
                .await;
            this.update(cx, |this, cx| {
                this.sync_panel.busy = None;
                this.finish_progress_toast("sync", cx);
                match result {
                    Ok((plan, report, target)) => {
                        let summary = format!("{target}: {}", report.summary());
                        if dry_run {
                            this.sync_panel.set_message(
                                format!("Dry run — nothing was written. {summary}"),
                                false,
                            );
                        } else if report.conflicts.is_empty() && report.errors.is_empty() {
                            this.sync_panel.status = SyncStatus::Ok(format!(
                                "{} {}",
                                this.settings().sync.remote.kind.label(),
                                chrono::Local::now().format("%H:%M")
                            ));
                            this.sync_panel.set_message(summary.clone(), false);
                        } else {
                            this.sync_panel.status = if report.conflicts.is_empty() {
                                SyncStatus::Error(summary.clone())
                            } else {
                                SyncStatus::Conflicts(report.conflicts.len())
                            };
                            let mut text = summary.clone();
                            for error in report.errors.iter().take(5) {
                                text.push_str(&format!("\n{error}"));
                            }
                            this.sync_panel.set_message(text, true);
                        }
                        this.sync_panel.plan = Some(plan);
                        this.sync_panel.plan_dry_run = dry_run;
                        this.sync_panel.report_summary = Some(summary);
                    }
                    Err(error) => {
                        this.sync_panel.status = SyncStatus::Error(error.clone());
                        this.sync_panel.set_message(error.clone(), true);
                        this.show_error_retry(
                            "Remote sync failed",
                            &error,
                            move |this, cx| this.run_remote_sync(dry_run, cx),
                            cx,
                        );
                    }
                }
                this.refresh_git_status(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    // ---- screenshot seed ---------------------------------------------------------

    /// SHOT_SYNC=1: the dialog with a seeded target, conflict list
    /// and dry-run plan, in memory only (nothing persists, no
    /// network, no keychain).
    pub(crate) fn seed_sync_shot(&mut self, cx: &mut Context<Self>) {
        self.settings_mut().sync.git.enabled = true;
        self.settings_mut().sync.git.interval_minutes = 15;
        self.settings_mut().sync.remote.kind = RemoteKind::WebDav;
        self.settings_mut().sync.remote.endpoint =
            "https://dav.example.com/remote.php/dav/files/md".to_string();
        self.settings_mut().sync.remote.prefix = "mindvault/main".to_string();
        self.settings_mut().sync.remote.username = "md".to_string();
        self.settings_mut().sync.remote.auto_enabled = true;
        self.settings_mut().sync.remote.interval_minutes = 30;
        self.sync_panel.open = true;
        self.sync_panel.status = SyncStatus::Conflicts(1);
        self.sync_panel.conflicts = vec!["Projects/MindVault.md".to_string()];
        self.sync_panel.merge_in_progress = true;
        self.sync_panel.credential_stored = Some(true);
        self.sync_panel.plan_dry_run = true;
        self.sync_panel.plan = Some(SyncPlan {
            entries: vec![
                crate::sync::PlanEntry {
                    path: "Daily/2026-12-22.md".to_string(),
                    action: PlanAction::Upload,
                    local_size: Some(2_048),
                    remote_size: Some(1_900),
                },
                crate::sync::PlanEntry {
                    path: "Reading/Obsidian sync notes.md".to_string(),
                    action: PlanAction::Download,
                    local_size: Some(900),
                    remote_size: Some(1_204),
                },
                crate::sync::PlanEntry {
                    path: "Projects/MindVault.md".to_string(),
                    action: PlanAction::Conflict,
                    local_size: Some(4_096),
                    remote_size: Some(4_200),
                },
                crate::sync::PlanEntry {
                    path: "Archive/old-draft.md".to_string(),
                    action: PlanAction::DeleteRemote,
                    local_size: None,
                    remote_size: Some(512),
                },
            ],
            unchanged: 128,
        });
        self.sync_panel.report_summary = Some(
            "Would sync: 1 up, 1 down, 1 deleted remote, 0 deleted local, 128 unchanged; \
             1 conflict(s) left untouched: Projects/MindVault.md"
                .to_string(),
        );
        self.sync_fields_from_settings(cx);
    }
}

// ---- rendering -----------------------------------------------------------------

fn chip(
    theme: &Theme,
    id: String,
    label: String,
    active: bool,
    on_click: impl Fn(&mut NotesApp, &mut Context<NotesApp>) + 'static,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let hover = theme.element_hover;
    let bg = if active {
        theme.accent
    } else {
        theme.surface_raised
    };
    gpui::div()
        .id(SharedString::from(id))
        .px(px(theme::layout::space_12()))
        .py(px(theme::layout::space_6()))
        .rounded(px(theme::corner::radius(8.0)))
        .bg(bg)
        .text_size(crate::ui_tokens::TEXT_BODY)
        .text_color(if active {
            theme.on_accent
        } else {
            theme.text_muted
        })
        .hover(move |style| style.bg(if active { bg } else { hover }))
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| on_click(this, cx)))
        .child(label)
        .into_any_element()
}

fn section_title(theme: &Theme, title: &str) -> AnyElement {
    shell::text(TextStyle::Callout, theme.text, title.to_string()).into_any_element()
}

fn caption(theme: &Theme, text: impl Into<String>) -> AnyElement {
    shell::text(TextStyle::Caption, theme.text_muted, text.into()).into_any_element()
}

fn field_row(theme: &Theme, label: &str, field: Entity<TextField>) -> AnyElement {
    stack::column()
        .gap(px(theme::layout::space_4()))
        .child(shell::text(
            TextStyle::Caption,
            theme.text_faint,
            label.to_string(),
        ))
        .child(field)
        .into_any_element()
}

impl NotesApp {
    pub(crate) fn render_sync_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        if !self.sync_panel.open {
            return gpui::div().into_any_element();
        }
        let settings = self.settings().sync.clone();
        let busy = self.sync_panel.busy.clone();
        let mut body = stack::column()
            .gap(px(theme::layout::space_14()))
            .p(px(theme::layout::space_20()));

        // Header.
        body = body.child(
            stack::row()
                .items_center()
                .gap(px(theme::layout::space_8()))
                .child(
                    theme
                        .icon(glyph::RefreshCw)
                        .size(crate::ui_tokens::icon_16())
                        .text_color(theme.text_muted),
                )
                .child(
                    gpui::div()
                        .flex_1()
                        .text_size(crate::ui_tokens::TEXT_HEADLINE)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child("Sync"),
                )
                .child(caption(theme, self.sync_panel.status.label()))
                .child(
                    crate::modal::close_button(theme, self.painter(), "sync-close", "Close (Esc)")
                        .on_click(cx.listener(|this, _, _, cx| this.close_sync_dialog(cx))),
                ),
        );

        if let Some((message, is_error)) = &self.sync_panel.message {
            body = body.child(
                gpui::div()
                    .p(px(theme::layout::space_10()))
                    .rounded(px(theme::corner::radius(8.0)))
                    .bg(if *is_error {
                        theme.danger_muted
                    } else {
                        theme.surface_raised
                    })
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(if *is_error {
                        theme.danger
                    } else {
                        theme.text_muted
                    })
                    .child(message.clone()),
            );
        }
        if let Some(label) = &busy {
            body = body.child(shell::text(
                TextStyle::Caption,
                theme.accent,
                format!("{label}…"),
            ));
        }

        // ---- Git sync ----
        let mut git_section = stack::column().gap(px(theme::layout::space_8()));
        git_section = git_section
            .child(section_title(theme, "Git sync (this vault)"))
            .child(caption(
                theme,
                "Opt-in. Each pass auto-commits the vault, pulls, then pushes — never \
                 forced. A conflicting pull pauses here for resolution instead of \
                 overwriting either side.",
            ))
            .child(
                stack::row()
                    .gap(px(theme::layout::space_6()))
                    .child(chip(
                        theme,
                        "sync-git-off".to_string(),
                        "Off".to_string(),
                        !settings.git.enabled,
                        |this, cx| this.set_git_sync_enabled(false, cx),
                        cx,
                    ))
                    .child(chip(
                        theme,
                        "sync-git-on".to_string(),
                        "On".to_string(),
                        settings.git.enabled,
                        |this, cx| this.set_git_sync_enabled(true, cx),
                        cx,
                    ))
                    .child(shell::spacer())
                    .children([5_u32, 15, 30, 60].into_iter().map(|minutes| {
                        chip(
                            theme,
                            format!("sync-git-interval-{minutes}"),
                            format!("{minutes} min"),
                            settings.git.interval_minutes == minutes,
                            move |this, cx| this.set_git_sync_interval(minutes, cx),
                            cx,
                        )
                    })),
            )
            .child(
                theme
                    .button("Sync with git now", ButtonStyle::Prominent, None)
                    .id("sync-git-now")
                    .on_click(cx.listener(|this, _, _, cx| this.run_git_sync(cx))),
            );

        // Conflict resolution list.
        if !self.sync_panel.conflicts.is_empty() {
            let mut conflicts = stack::column()
                .gap(px(theme::layout::space_6()))
                .p(px(theme::layout::space_10()))
                .rounded(px(theme::corner::radius(8.0)))
                .bg(theme.danger_muted)
                .child(shell::text(
                    TextStyle::Callout,
                    theme.text,
                    format!(
                        "{} conflicted file(s) — choose per file:",
                        self.sync_panel.conflicts.len()
                    ),
                ));
            for display in &self.sync_panel.conflicts {
                let mut row = stack::row()
                    .items_center()
                    .gap(px(theme::layout::space_6()))
                    .child(
                        gpui::div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .text_color(theme.text)
                            .child(display.clone()),
                    );
                for choice in [
                    ConflictChoice::KeepMine,
                    ConflictChoice::KeepTheirs,
                    ConflictChoice::KeepBoth,
                ] {
                    let display = display.clone();
                    row = row.child(
                        theme
                            .button(choice.label(), ButtonStyle::Secondary, None)
                            .id(SharedString::from(format!(
                                "sync-conflict-{}-{}",
                                choice.label(),
                                display
                            )))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.resolve_sync_conflict(display.clone(), choice, cx)
                            })),
                    );
                }
                conflicts = conflicts.child(row);
            }
            conflicts = conflicts.child(caption(
                theme,
                "Keep both saves the incoming version beside the note as \
                 <name>.conflict-<timestamp>.md; nothing is discarded.",
            ));
            git_section = git_section.child(conflicts);
        }
        if self.sync_panel.merge_in_progress && self.sync_panel.conflicts.is_empty() {
            git_section = git_section.child(
                theme
                    .button("Complete merge commit", ButtonStyle::Prominent, None)
                    .id("sync-complete-merge")
                    .on_click(cx.listener(|this, _, _, cx| this.complete_sync_merge(cx))),
            );
        }
        body = body.child(git_section);

        // ---- Remote sync ----
        let remote = &settings.remote;
        let mut remote_section = stack::column().gap(px(theme::layout::space_8()));
        remote_section = remote_section
            .child(section_title(
                theme,
                "Remote sync — WebDAV / S3 (this vault)",
            ))
            .child(caption(
                theme,
                "File sync with a hash manifest and three-way diff: changed on both \
                 sides is a conflict and is left untouched; deletes propagate (local \
                 files move to .trash). Preview first with a dry run.",
            ))
            .child(
                stack::row()
                    .gap(px(theme::layout::space_6()))
                    .children(
                        [RemoteKind::Off, RemoteKind::WebDav, RemoteKind::S3]
                            .into_iter()
                            .map(|kind| {
                                chip(
                                    theme,
                                    format!("sync-remote-kind-{}", kind.label()),
                                    kind.label().to_string(),
                                    remote.kind == kind,
                                    move |this, cx| this.set_remote_kind(kind, cx),
                                    cx,
                                )
                            }),
                    )
                    .child(shell::spacer())
                    .child(chip(
                        theme,
                        "sync-remote-auto".to_string(),
                        if remote.auto_enabled {
                            "Auto-sync on".to_string()
                        } else {
                            "Auto-sync off".to_string()
                        },
                        remote.auto_enabled,
                        move |this, cx| {
                            let enabled = !this.settings().sync.remote.auto_enabled;
                            this.set_remote_auto(enabled, cx)
                        },
                        cx,
                    ))
                    .children([5_u32, 15, 30, 60].into_iter().map(|minutes| {
                        chip(
                            theme,
                            format!("sync-remote-interval-{minutes}"),
                            format!("{minutes} min"),
                            remote.interval_minutes == minutes,
                            move |this, cx| this.set_remote_interval(minutes, cx),
                            cx,
                        )
                    })),
            );
        if remote.kind != RemoteKind::Off {
            remote_section = remote_section.child(field_row(
                theme,
                match remote.kind {
                    RemoteKind::S3 => "S3 endpoint",
                    RemoteKind::Off | RemoteKind::WebDav => "WebDAV base URL",
                },
                self.sync_panel.endpoint_field.clone(),
            ));
            if remote.kind == RemoteKind::S3 {
                remote_section = remote_section.child(
                    stack::row()
                        .gap(px(theme::layout::space_8()))
                        .child(gpui::div().flex_1().child(field_row(
                            theme,
                            "Bucket",
                            self.sync_panel.bucket_field.clone(),
                        )))
                        .child(gpui::div().flex_1().child(field_row(
                            theme,
                            "Region",
                            self.sync_panel.region_field.clone(),
                        ))),
                );
            }
            remote_section = remote_section
                .child(field_row(
                    theme,
                    "Remote folder / prefix",
                    self.sync_panel.prefix_field.clone(),
                ))
                .child(field_row(
                    theme,
                    match remote.kind {
                        RemoteKind::S3 => "Access key id",
                        RemoteKind::Off | RemoteKind::WebDav => "Username",
                    },
                    self.sync_panel.username_field.clone(),
                ))
                .child(field_row(
                    theme,
                    match remote.kind {
                        RemoteKind::S3 => "Secret access key (OS keychain only)",
                        RemoteKind::Off | RemoteKind::WebDav => "Password (OS keychain only)",
                    },
                    self.sync_panel.secret_field.clone(),
                ))
                .child(
                    stack::row()
                        .items_center()
                        .gap(px(theme::layout::space_6()))
                        .child(caption(
                            theme,
                            match self.sync_panel.credential_stored {
                                Some(true) => "Credential stored in OS keychain.",
                                Some(false) => "No credential stored yet.",
                                None => "Credential status unknown (keychain not checked).",
                            },
                        ))
                        .child(shell::spacer())
                        .child(
                            theme
                                .button("Save credential", ButtonStyle::Secondary, None)
                                .id("sync-save-credential")
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.save_sync_credential(cx)),
                                ),
                        )
                        .child(
                            theme
                                .button("Remove", ButtonStyle::Secondary, None)
                                .id("sync-delete-credential")
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.delete_sync_credential(cx)),
                                ),
                        ),
                )
                .child(
                    stack::row()
                        .gap(px(theme::layout::space_6()))
                        .child(
                            theme
                                .button("Dry-run preview", ButtonStyle::Secondary, None)
                                .id("sync-remote-preview")
                                .flex_1()
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.run_remote_sync(true, cx)),
                                ),
                        )
                        .child(
                            theme
                                .button("Sync now", ButtonStyle::Prominent, None)
                                .id("sync-remote-now")
                                .flex_1()
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.run_remote_sync(false, cx)),
                                ),
                        ),
                );
        }
        body = body.child(remote_section);

        // ---- Plan / report ----
        if let Some(plan) = &self.sync_panel.plan {
            let mut plan_section = stack::column().gap(px(theme::layout::space_4()));
            plan_section = plan_section.child(section_title(
                theme,
                if self.sync_panel.plan_dry_run {
                    "Dry-run preview (nothing written)"
                } else {
                    "Last remote sync"
                },
            ));
            if let Some(summary) = &self.sync_panel.report_summary {
                plan_section = plan_section.child(caption(theme, summary.clone()));
            }
            plan_section = plan_section.child(caption(theme, plan.summary()));
            for entry in plan.entries.iter().take(50) {
                plan_section = plan_section.child(
                    stack::row()
                        .gap(px(theme::layout::space_8()))
                        .child(
                            gpui::div()
                                .w(px(theme::layout::WIDTH_110))
                                .flex_none()
                                .text_size(crate::ui_tokens::TEXT_SMALL)
                                .text_color(if entry.action == PlanAction::Conflict {
                                    theme.danger
                                } else {
                                    theme.text_muted
                                })
                                .child(entry.action.label()),
                        )
                        .child(
                            gpui::div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(crate::ui_tokens::TEXT_SMALL)
                                .text_color(theme.text)
                                .child(entry.path.clone()),
                        ),
                );
            }
            if plan.entries.len() > 50 {
                plan_section = plan_section.child(caption(
                    theme,
                    format!("…and {} more", plan.entries.len() - 50),
                ));
            }
            body = body.child(plan_section);
        }

        body = body.child(caption(
            theme,
            "End-to-end encrypted hosted sync is designed but not built yet \
             (context/sync-design.md). Git, WebDAV and S3 sync above are live.",
        ));

        let card = stack::column()
            .w(px(theme::layout::WIDTH_680))
            // Compact windows: never wider/taller than the window.
            .max_w_full()
            .max_h_full()
            .rounded(px(theme::corner::radius(12.0)))
            .border_1()
            .border_color(theme.border)
            .overflow_hidden()
            .bg(theme.modal_bg())
            .shadow(theme::hig::Elevation::Dialog.shadows())
            .child(
                scroll::pane("sync-dialog-content", Axes::Vertical)
                    .flex_1()
                    .min_h_0()
                    .child(body),
            );
        gpui::div()
            .id("sync-dialog-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .p(px(theme::layout::space_24()))
            .bg(theme.scrim())
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_sync_dialog(cx)),
            )
            .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(
                gpui::div()
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(card),
            )
            .into_any_element()
    }
}
