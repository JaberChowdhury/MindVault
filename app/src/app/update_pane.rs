//! `NotesApp` methods: auto-update (see `crate::update`).
//!
//! Zed-shaped flow, one element: a quiet check on startup and
//! every [`crate::update::CHECK_INTERVAL`] while the setting is
//! on, and a single status-bar pill that morphs through every
//! state — "MindVault vX" -> "Update available vY" ->
//! "Updating… 16%" -> "Restart to update" — with a dropdown
//! anchored to the pill carrying What's new / Download /
//! Restart now. No banners, no floating cards elsewhere.
//! Nothing downloads until the user clicks "Download", and the
//! app never restarts itself: "Restart now" waits in the pill
//! however long "Later" collapses the dropdown.

use super::*;
use crate::update::{InstallOutcome, PillTone, UpdateState};

/// Render release-notes/changelog markdown with our own markdown
/// renderer (headings, bullets, code, tables, https links),
/// sanitised first: no HTML, images, embeds or non-https links
/// from feed text ever reach the renderer.
pub(crate) fn render_notes_markdown(notes: &str, window: &mut Window, cx: &mut App) -> AnyElement {
    let doc = markdown::parse(&crate::update::sanitize_notes_markdown(notes));
    markdown::render_with(
        &doc,
        markdown::Editing {
            caption: markdown::Caption::Hidden,
            copy: markdown::CopyButton::Hidden,
            ..markdown::Editing::default()
        },
        window,
        cx,
    )
}

impl NotesApp {
    /// Settings → General toggle, write-through like every other
    /// preference. Turning it on checks right away.
    pub(crate) fn toggle_auto_update_check(&mut self, cx: &mut Context<Self>) {
        self.settings.auto_update_check = !self.settings.auto_update_check;
        self.persist_state(cx);
        cx.notify();
        if self.settings.auto_update_check {
            self.spawn_update_check(false, cx);
        }
    }

    /// Start the startup + periodic check loop. Called once from
    /// `new`, after restore so the persisted setting is known.
    /// Screenshot runs never touch the network.
    pub(super) fn start_update_loop(&mut self, cx: &mut Context<Self>) {
        if std::env::vars_os().any(|(key, _)| key.to_string_lossy().starts_with("SHOT_")) {
            return;
        }
        cx.spawn(async move |this, cx| {
            loop {
                let alive = this
                    .update(cx, |this, cx| {
                        if this.settings.auto_update_check {
                            this.spawn_update_check(false, cx);
                        }
                    })
                    .is_ok();
                if !alive {
                    break;
                }
                let interval = this
                    .update(cx, |this, _| {
                        this.updater
                            .next_check_delay(this.settings.update_frequency.interval())
                    })
                    .unwrap_or(crate::update::CHECK_INTERVAL);
                cx.background_executor().timer(interval).await;
            }
        })
        .detach();
    }

    /// The "Check for updates" command: always runs, always answers.
    pub(crate) fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        // A ready update collapsed with "Later" reopens its
        // pill dropdown on a manual check instead of running a
        // pointless re-check.
        if !self.updater.pill_open
            && matches!(self.updater.state, UpdateState::ReadyToRestart { .. })
        {
            self.updater.pill_open = true;
            cx.notify();
            return;
        }
        if self.updater.busy() {
            self.show_notice("An update check is already running.", cx);
            return;
        }
        self.show_notice("Checking for updates\u{2026}", cx);
        self.spawn_update_check(true, cx);
    }

    /// One-line updater status for Settings → About, in the
    /// interface language. The pill remains the install surface;
    /// this only reports where the updater stands.
    pub(crate) fn update_status_text(&self) -> String {
        let locale = self.settings.locale;
        match &self.updater.state {
            UpdateState::Idle => crate::i18n::t(locale, "about.update_idle").to_string(),
            UpdateState::Checking => crate::i18n::t(locale, "about.checking").to_string(),
            UpdateState::Available(update) => crate::i18n::tf(
                locale,
                "about.update_available",
                &[("version", &update.version.to_string())],
            ),
            UpdateState::Downloading { update, downloaded } => {
                let percent = if update.asset.size > 0 {
                    (*downloaded as f64 / update.asset.size as f64).min(1.0)
                } else {
                    0.0
                };
                crate::i18n::tf(
                    locale,
                    "about.update_downloading",
                    &[
                        ("version", &update.version.to_string()),
                        (
                            "percent",
                            &crate::i18n::format_integer(locale, (percent * 100.0).round() as i64),
                        ),
                    ],
                )
            }
            UpdateState::Installing { update } => crate::i18n::tf(
                locale,
                "about.update_installing",
                &[("version", &update.version.to_string())],
            ),
            UpdateState::ReadyToRestart { update, .. } => crate::i18n::tf(
                locale,
                "about.update_ready",
                &[("version", &update.version.to_string())],
            ),
            UpdateState::Failed { message, .. } => {
                crate::i18n::tf(locale, "about.update_failed", &[("message", message)])
            }
        }
    }

    /// Whether a check/download is in flight (About button label).
    pub(crate) fn update_busy(&self) -> bool {
        self.updater.busy()
    }

    /// Persist last-checked time + one-line result (Settings ->
    /// Updates). Every completed check records, manual or auto.
    fn record_update_check(&mut self, result: &str, cx: &mut Context<Self>) {
        self.settings.update_last_checked = chrono::Local::now().timestamp();
        self.settings.update_last_result = result.to_string();
        self.persist_state(cx);
    }

    pub(crate) fn set_update_source(
        &mut self,
        source: crate::settings::UpdateSource,
        cx: &mut Context<Self>,
    ) {
        self.settings.update_source = source;
        self.updater.feed_test_result = None;
        // A different feed invalidates the ETag cache.
        self.settings.update_etag.clear();
        self.settings.update_cached_feed.clear();
        self.persist_state(cx);
        cx.notify();
    }

    pub(crate) fn set_update_frequency(
        &mut self,
        frequency: crate::settings::UpdateFrequency,
        cx: &mut Context<Self>,
    ) {
        self.settings.update_frequency = frequency;
        self.persist_state(cx);
        cx.notify();
    }

    /// Reset to the GitHub default and clear the custom URL.
    pub(crate) fn reset_update_source(&mut self, cx: &mut Context<Self>) {
        self.settings.update_source = crate::settings::UpdateSource::GitHub;
        self.settings.update_custom_url.clear();
        self.updater.feed_test_result = None;
        self.update_custom_url_field
            .update(cx, |field, cx| field.set_content(String::new(), cx));
        self.persist_state(cx);
        self.show_notice("Update source reset to GitHub Releases.", cx);
        cx.notify();
    }

    pub(crate) fn update_custom_url_field(&self) -> Entity<TextField> {
        self.update_custom_url_field.clone()
    }

    pub(crate) fn update_feed_test(&self) -> (bool, Option<String>) {
        (
            self.updater.testing_feed,
            self.updater.feed_test_result.clone(),
        )
    }

    /// Settings -> Updates "Test connection": validate + fetch +
    /// parse the custom feed; installs nothing.
    pub(crate) fn test_update_feed(&mut self, cx: &mut Context<Self>) {
        if self.updater.testing_feed {
            return;
        }
        let url = self.settings.update_custom_url.clone();
        if let Err(error) = crate::update::validate_custom_feed_url(&url) {
            self.updater.feed_test_result = Some(error);
            cx.notify();
            return;
        }
        self.updater.testing_feed = true;
        self.updater.feed_test_result = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { crate::update::test_custom_feed(&url) })
                .await;
            this.update(cx, |this, cx| {
                this.updater.testing_feed = false;
                this.updater.feed_test_result = Some(match result {
                    Ok(summary) => summary,
                    Err(error) => format!("Connection failed: {error}"),
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Pending update's release notes, when one is held.
    pub(crate) fn update_pending_notes(&self) -> String {
        match &self.updater.state {
            UpdateState::Available(update)
            | UpdateState::Downloading { update, .. }
            | UpdateState::Installing { update }
            | UpdateState::ReadyToRestart { update, .. } => update.notes.clone(),
            UpdateState::Failed {
                update: Some(update),
                ..
            } => update.notes.clone(),
            UpdateState::Idle
            | UpdateState::Checking
            | UpdateState::Failed { update: None, .. } => String::new(),
        }
    }

    /// Contextual Settings -> Updates action for the held state.
    pub(crate) fn update_primary_action_label(&self) -> Option<&'static str> {
        match &self.updater.state {
            UpdateState::Available(_) => Some("Download"),
            UpdateState::Failed {
                update: Some(_), ..
            } => Some("Retry"),
            UpdateState::ReadyToRestart { .. } => Some("Restart now"),
            UpdateState::Idle
            | UpdateState::Checking
            | UpdateState::Downloading { .. }
            | UpdateState::Installing { .. }
            | UpdateState::Failed { update: None, .. } => None,
        }
    }

    pub(crate) fn update_primary_action(&mut self, cx: &mut Context<Self>) {
        // A collapsed pill dropdown must not block Settings.
        self.updater.pill_open = false;
        match &self.updater.state {
            UpdateState::ReadyToRestart { .. } => self.restart_for_update(cx),
            UpdateState::Available(_)
            | UpdateState::Failed {
                update: Some(_), ..
            } => self.install_update(cx),
            UpdateState::Idle
            | UpdateState::Checking
            | UpdateState::Downloading { .. }
            | UpdateState::Installing { .. }
            | UpdateState::Failed { update: None, .. } => {}
        }
    }

    /// Open the pending release's notes page, else the GitHub
    /// releases page for the default source.
    pub(crate) fn open_update_release_notes(&mut self, cx: &mut Context<Self>) {
        let url = match &self.updater.state {
            UpdateState::Available(update)
            | UpdateState::Downloading { update, .. }
            | UpdateState::Installing { update }
            | UpdateState::ReadyToRestart { update, .. }
                if update.html_url.starts_with("https://") =>
            {
                update.html_url.clone()
            }
            UpdateState::Failed {
                update: Some(update),
                ..
            } if update.html_url.starts_with("https://") => update.html_url.clone(),
            UpdateState::Idle
            | UpdateState::Checking
            | UpdateState::Available(_)
            | UpdateState::Downloading { .. }
            | UpdateState::Installing { .. }
            | UpdateState::ReadyToRestart { .. }
            | UpdateState::Failed { .. } => crate::update::RELEASES_URL.to_string(),
        };
        cx.open_url(&url);
    }

    fn spawn_update_check(&mut self, manual: bool, cx: &mut Context<Self>) {
        // Automatic checks never hammer the feed: at most one per
        // 15 minutes across restarts (ETag revalidation makes even
        // that cheap). Manual checks always run.
        if !manual && self.settings.update_last_checked > 0 {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            if now - self.settings.update_last_checked < 15 * 60 {
                return;
            }
        }
        if matches!(
            self.updater.state,
            UpdateState::Downloading { .. }
                | UpdateState::Installing { .. }
                | UpdateState::ReadyToRestart { .. }
        ) {
            return;
        }
        let custom = (self.settings.update_source == crate::settings::UpdateSource::Custom)
            .then(|| self.settings.update_custom_url.clone());
        let feed = match crate::update::feed_for(custom.as_deref()) {
            Ok(Some(feed)) => feed,
            Ok(None) => {
                if manual {
                    self.show_notice(
                        "Update checking is disabled (MINDVAULT_UPDATE_FEED=off).",
                        cx,
                    );
                }
                return;
            }
            Err(error) => {
                self.record_update_check(&error, cx);
                if manual {
                    self.show_notice(error, cx);
                }
                return;
            }
        };
        // Keep an existing pill state up while a re-check runs; only a
        // bare state shows as Checking.
        if matches!(
            self.updater.state,
            UpdateState::Idle | UpdateState::Failed { .. }
        ) {
            self.updater.state = UpdateState::Checking;
        }
        cx.notify();
        let cache = crate::update::FeedCache {
            etag: self.settings.update_etag.clone(),
            body: self.settings.update_cached_feed.clone(),
        };
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { crate::update::check_feed(&feed, &cache) })
                .await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(result) => {
                        this.updater.consecutive_failures = 0;
                        this.updater.retry_after_secs = None;
                        if let Some(cache) = result.cache {
                            this.settings.update_etag = cache.etag;
                            this.settings.update_cached_feed = cache.body;
                        }
                        let summary = result.outcome.notice();
                        this.record_update_check(&summary, cx);
                        if let Some(notice) = this.updater.apply_outcome(result.outcome, manual) {
                            this.show_notice(notice, cx);
                        }
                    }
                    Err(error) => {
                        this.updater.consecutive_failures =
                            this.updater.consecutive_failures.saturating_add(1);
                        this.updater.retry_after_secs = error.retry_after_secs;
                        let error = error.message;
                        this.record_update_check(&error, cx);
                        if matches!(this.updater.state, UpdateState::Checking) {
                            this.updater.state = UpdateState::Idle;
                        }
                        // Auto checks fail silently (offline is
                        // normal); a manual check says what happened
                        // and offers an immediate retry.
                        if manual {
                            this.show_error_retry(
                                "Update check failed",
                                &error,
                                |this, cx| this.check_for_updates(cx),
                                cx,
                            );
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Dropdown dismiss: this version stays dismissed until a
    /// newer one appears (or the user checks manually). The
    /// pill falls back to the quiet version label.
    pub(super) fn dismiss_update(&mut self, cx: &mut Context<Self>) {
        self.updater.show_notes = false;
        self.updater.pill_open = false;
        if matches!(self.updater.state, UpdateState::ReadyToRestart { .. }) {
            // "Later": keep the installed update and the restart
            // offer in the pill; only collapse the dropdown.
            cx.notify();
            return;
        }
        match &self.updater.state {
            UpdateState::Available(update) => {
                self.updater.dismissed = Some(update.version.clone());
                self.updater.state = UpdateState::Idle;
            }
            UpdateState::Failed { update, .. } => {
                if let Some(update) = update {
                    self.updater.dismissed = Some(update.version.clone());
                }
                self.updater.state = UpdateState::Idle;
            }
            UpdateState::Idle
            | UpdateState::Checking
            | UpdateState::Downloading { .. }
            | UpdateState::Installing { .. }
            | UpdateState::ReadyToRestart { .. } => {}
        }
        cx.notify();
    }

    /// The one click that installs: save first, then download,
    /// verify and swap on a background executor. It does NOT
    /// restart afterwards — the prompt asks (see
    /// [`Self::restart_for_update`]).
    pub(super) fn install_update(&mut self, cx: &mut Context<Self>) {
        let update = match &self.updater.state {
            UpdateState::Available(update) => (**update).clone(),
            UpdateState::Failed {
                update: Some(update),
                ..
            } => (**update).clone(),
            UpdateState::Idle
            | UpdateState::Checking
            | UpdateState::Downloading { .. }
            | UpdateState::Installing { .. }
            | UpdateState::ReadyToRestart { .. }
            | UpdateState::Failed { update: None, .. } => return,
        };
        // Installing under a running app is safe, but the
        // eventual restart must not lose work: save now, and if
        // anything cannot be saved, stop and say so.
        let failures = self.save_all_dirty(cx);
        if !failures.is_empty() {
            self.show_notice(
                format!(
                    "Save before updating: {}. The update was not started.",
                    failures.join("; ")
                ),
                cx,
            );
            return;
        }
        self.sync_recovery_now(cx);
        self.updater.pill_open = false;
        self.updater.state = UpdateState::Downloading {
            update: Box::new(update.clone()),
            downloaded: 0,
        };
        self.progress_toast(
            "update-download",
            "Downloading update…",
            Some(format!(
                "MindVault {} · {:.1} MB",
                update.version,
                update.asset.size as f64 / 1_000_000.0
            )),
            Some(0.0),
            cx,
        );
        cx.notify();

        // Progress: poll the staged archive's size while curl
        // writes it; full size means verify/extract/install.
        let progress_update = update.clone();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(400))
                    .await;
                let path = crate::update::staged_asset_path(&progress_update);
                let bytes = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
                let keep_going = this
                    .update(cx, |this, cx| match &mut this.updater.state {
                        UpdateState::Downloading {
                            update: held,
                            downloaded,
                        } if held.version == progress_update.version => {
                            *downloaded = bytes;
                            let size = held.asset.size;
                            let version = held.version.clone();
                            if size > 0 && bytes >= size {
                                let held = held.clone();
                                this.updater.state = UpdateState::Installing { update: held };
                                this.progress_toast(
                                    "update-download",
                                    "Installing update…",
                                    Some(format!("MindVault {version}")),
                                    None,
                                    cx,
                                );
                            } else if size > 0 {
                                this.progress_toast(
                                    "update-download",
                                    "Downloading update…",
                                    Some(format!(
                                        "MindVault {version} · {:.1} MB of {:.1} MB",
                                        bytes as f64 / 1_000_000.0,
                                        size as f64 / 1_000_000.0
                                    )),
                                    Some(bytes as f32 / size as f32),
                                    cx,
                                );
                            }
                            cx.notify();
                            true
                        }
                        UpdateState::Idle
                        | UpdateState::Checking
                        | UpdateState::Available(_)
                        | UpdateState::Downloading { .. }
                        | UpdateState::Installing { .. }
                        | UpdateState::ReadyToRestart { .. }
                        | UpdateState::Failed { .. } => false,
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();

        cx.spawn(async move |this, cx| {
            let install_update = update.clone();
            let result = cx
                .background_spawn(async move {
                    let exe = std::env::current_exe()
                        .map_err(|error| format!("Could not locate this executable: {error}"))?;
                    crate::update::download_and_install(&install_update, &exe)
                })
                .await;
            this.update(cx, |this, cx| {
                this.finish_progress_toast("update-download", cx);
                match result {
                    Ok(InstallOutcome::Restart { exe }) => {
                        // Installed. Ask, don't restart (Zed-style):
                        // pill becomes "Restart to update".
                        this.updater.pill_open = false;
                        this.updater.state = UpdateState::ReadyToRestart {
                            update: Box::new(update.clone()),
                            exe,
                            windows_helper: None,
                        };
                    }
                    Ok(InstallOutcome::StagedWindows { helper, exe }) => {
                        // Staged. The helper runs only when the user
                        // clicks "Restart now"; it then waits for
                        // this process to exit, swaps, relaunches.
                        this.updater.pill_open = false;
                        this.updater.state = UpdateState::ReadyToRestart {
                            update: Box::new(update.clone()),
                            exe,
                            windows_helper: Some(helper),
                        };
                    }
                    Ok(InstallOutcome::Notice(message)) => {
                        this.updater.state = UpdateState::Idle;
                        this.show_notice(message, cx);
                    }
                    Err(message) => {
                        this.updater.pill_open = false;
                        this.updater.state = UpdateState::Failed {
                            message: message.clone(),
                            update: Some(Box::new(update.clone())),
                        };
                        this.show_error_retry(
                            "Update download failed",
                            &message,
                            |this, cx| this.install_update(cx),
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

    /// "Restart now": the only path that restarts for an update,
    /// and only on the user's click. Saves first; on Windows the
    /// staged helper performs the swap after this process exits.
    pub(super) fn restart_for_update(&mut self, cx: &mut Context<Self>) {
        let (exe, windows_helper) = match &self.updater.state {
            UpdateState::ReadyToRestart {
                exe,
                windows_helper,
                ..
            } => (exe.clone(), windows_helper.clone()),
            UpdateState::Idle
            | UpdateState::Checking
            | UpdateState::Available(_)
            | UpdateState::Downloading { .. }
            | UpdateState::Installing { .. }
            | UpdateState::Failed { .. } => return,
        };
        let failures = self.save_all_dirty(cx);
        if !failures.is_empty() {
            self.show_notice(
                format!(
                    "Save before restarting: {}. MindVault was not restarted.",
                    failures.join("; ")
                ),
                cx,
            );
            return;
        }
        if let Some(helper) = windows_helper {
            let mut command = crate::platform::hidden_command("powershell");
            // hidden_command: CREATE_NO_WINDOW, no console flash.
            let spawned = command
                .args([
                    "-NoProfile",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-WindowStyle",
                    "Hidden",
                    "-File",
                ])
                .arg(&helper)
                .spawn();
            match spawned {
                Ok(_) => {
                    self.sync_recovery_now(cx);
                    cx.quit();
                }
                Err(error) => {
                    self.updater.state = UpdateState::Failed {
                        message: format!("Could not start the update helper: {error}"),
                        update: None,
                    };
                    cx.notify();
                }
            }
            return;
        }
        self.restart_into(&exe, cx);
    }

    /// Spawn the freshly swapped binary and quit this one. The
    /// quit flush (on_app_quit) still runs, so nothing is lost.
    fn restart_into(&mut self, exe: &std::path::Path, cx: &mut Context<Self>) {
        // MINDVAULT_RESTARTING tells the new process to wait for
        // this one to release the single-instance slot instead of
        // forwarding a focus request to the dying process.
        match crate::platform::hidden_command(exe)
            .env("MINDVAULT_RESTARTING", "1")
            .spawn()
        {
            Ok(_) => {
                self.sync_recovery_now(cx);
                cx.quit();
            }
            Err(error) => {
                self.updater.state = UpdateState::Failed {
                    message: format!(
                        "Update installed, but relaunching {} failed: {error}. Restart MindVault manually.",
                        exe.display()
                    ),
                    update: None,
                };
                cx.notify();
            }
        }
    }

    /// The one update element: a status-bar pill that morphs
    /// through every state (MD's Zed screenshot: "Updating… 16% ⌄").
    /// Idle is quiet version text opening Settings → Updates;
    /// every other state toggles the anchored dropdown.
    pub(super) fn update_pill(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let label = self.updater.pill_label();
        let (fg, bg, border) = match label.tone {
            PillTone::Subtle => (
                theme.text_muted,
                theme.surface_raised.opacity(0.0),
                theme.border_faint.opacity(0.0),
            ),
            PillTone::Accent | PillTone::Progress(_) => (
                theme.warning,
                theme.warning.opacity(0.12),
                theme.warning.opacity(0.35),
            ),
            PillTone::Ready => (
                theme.accent,
                theme.accent.opacity(0.14),
                theme.accent.opacity(0.4),
            ),
            PillTone::Danger => (
                theme.danger,
                theme.danger.opacity(0.12),
                theme.danger.opacity(0.35),
            ),
        };
        let fill = match label.tone {
            PillTone::Progress(fraction) => Some(fraction.clamp(0.0, 1.0)),
            PillTone::Subtle | PillTone::Accent | PillTone::Ready | PillTone::Danger => None,
        };
        let expandable = label.expandable;
        let tooltip = if expandable {
            "Update — click for details"
        } else {
            "MindVault is up to date — click for update settings"
        };
        let mut pill = gpui::div()
            .id("status-update-pill")
            .relative()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(theme::layout::space_5()))
            .h(px(theme::layout::HEIGHT_22))
            .px(px(theme::layout::space_9()))
            .rounded(px(Theme::control_radius()))
            .bg(bg)
            .border_1()
            .border_color(border)
            .overflow_hidden()
            .cursor_pointer()
            .text_size(crate::ui_tokens::TEXT_SMALL)
            .font_weight(if expandable {
                gpui::FontWeight::SEMIBOLD
            } else {
                gpui::FontWeight::NORMAL
            })
            .text_color(fg)
            .tooltip(move |window, cx| Tooltip::text(tooltip, window, cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                if expandable {
                    this.updater.pill_open = !this.updater.pill_open;
                    if !this.updater.pill_open {
                        this.updater.show_notes = false;
                    }
                    cx.notify();
                } else {
                    this.settings.open = true;
                    this.settings.tab = crate::settings::SettingsTab::Updates;
                    cx.notify();
                }
            }));
        if let Some(fraction) = fill {
            pill = pill.child(
                gpui::div()
                    .absolute()
                    .left(px(theme::layout::space_0()))
                    .top(px(theme::layout::space_0()))
                    .h_full()
                    .w(gpui::relative(fraction))
                    .bg(theme.warning.opacity(0.22)),
            );
        }
        pill = pill.child(
            theme
                .icon(if expandable {
                    glyph::RefreshCw
                } else {
                    glyph::Check
                })
                .size(crate::ui_tokens::icon_12())
                .text_color(fg),
        );
        pill = pill.child(gpui::div().flex_none().child(label.text));
        if expandable {
            pill = pill.child(
                theme
                    .icon(glyph::ChevronDown)
                    .size(crate::ui_tokens::icon_11())
                    .text_color(fg),
            );
        }
        pill.into_any_element()
    }

    /// The pill's dropdown, anchored above the status bar's
    /// right end where the pill sits. Same card content the old
    /// floating prompt carried — version/size, What's new
    /// (rendered markdown), progress, Download / Restart now /
    /// Retry — now hanging off the single pill. A transparent
    /// full-window scrim closes it on click-outside; Esc is in
    /// the overlay stack (`on_close_settings`).
    pub(super) fn update_dropdown(
        &self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.updater.pill_open {
            return None;
        }
        let (title, detail, progress, actions) = match &self.updater.state {
            UpdateState::Idle => return None,
            UpdateState::Checking => (
                "Checking for updates\u{2026}".to_string(),
                format!(
                    "You're on v{}. Nothing downloads or installs without your click.",
                    crate::update::current_version()
                ),
                None,
                PromptActions::DismissOnly,
            ),
            UpdateState::Available(update) => {
                let size = if update.asset.size > 0 {
                    format!(" \u{00b7} {:.1} MB", update.asset.size as f64 / 1_000_000.0)
                } else {
                    String::new()
                };
                (
                    format!("Update available \u{2014} v{}", update.version),
                    format!(
                        "You're on v{}{size}. Verified against SHA256SUMS before installing.",
                        crate::update::current_version()
                    ),
                    None,
                    PromptActions::Install,
                )
            }
            UpdateState::Downloading { update, downloaded } => {
                let percent = if update.asset.size > 0 {
                    (*downloaded as f64 / update.asset.size as f64 * 100.0).min(100.0)
                } else {
                    0.0
                };
                (
                    format!("Updating to v{}\u{2026} {:.0}%", update.version, percent),
                    format!(
                        "{:.1} MB{} \u{00b7} you can keep working; MindVault will ask before restarting.",
                        *downloaded as f64 / 1_000_000.0,
                        if update.asset.size > 0 {
                            format!(" of {:.1} MB", update.asset.size as f64 / 1_000_000.0)
                        } else {
                            String::new()
                        }
                    ),
                    Some((percent / 100.0) as f32),
                    PromptActions::None,
                )
            }
            UpdateState::Installing { update } => (
                format!("Installing v{}\u{2026}", update.version),
                "Verifying the checksum and swapping the binaries; the previous version is kept as .old."
                    .to_string(),
                Some(1.0),
                PromptActions::None,
            ),
            UpdateState::ReadyToRestart { update, .. } => (
                format!("v{} ready", update.version),
                "The update is installed. Restart when you're ready \u{2014} MindVault won't restart on its own."
                    .to_string(),
                None,
                PromptActions::Restart,
            ),
            UpdateState::Failed { message, update } => (
                "Update failed".to_string(),
                message.clone(),
                None,
                if update.is_some() {
                    PromptActions::Retry
                } else {
                    PromptActions::DismissOnly
                },
            ),
        };
        let notes = match &self.updater.state {
            UpdateState::Available(update) => update.notes.clone(),
            UpdateState::ReadyToRestart { update, .. } => update.notes.clone(),
            UpdateState::Failed {
                update: Some(update),
                ..
            } => update.notes.clone(),
            UpdateState::Idle
            | UpdateState::Checking
            | UpdateState::Downloading { .. }
            | UpdateState::Installing { .. }
            | UpdateState::Failed { update: None, .. } => String::new(),
        };

        let button = |id: &'static str,
                      label: String,
                      primary: bool,
                      on_click: Box<
            dyn Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
        >| {
            gpui::div()
                .id(id)
                .flex_none()
                .px(px(theme::layout::space_10()))
                .py(px(theme::layout::space_5()))
                .rounded(px(theme::corner::radius(7.0)))
                .bg(if primary {
                    theme.accent_strong
                } else {
                    theme.surface_raised
                })
                .border_1()
                .border_color(theme.border_faint)
                .text_size(crate::ui_tokens::TEXT_SMALL_PLUS)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(if primary {
                    theme.on_accent
                } else {
                    theme.text
                })
                .cursor_pointer()
                .on_click(on_click)
                .child(label)
                .into_any_element()
        };

        let mut actions_row = stack::row()
            .items_center()
            .gap(px(theme::layout::space_8()));
        match actions {
            PromptActions::Install | PromptActions::Retry | PromptActions::Restart => {
                if !notes.trim().is_empty() {
                    let label = if self.updater.show_notes {
                        "Hide what's new".to_string()
                    } else {
                        "What's new".to_string()
                    };
                    actions_row = actions_row.child(button(
                        "update-whats-new",
                        label,
                        false,
                        Box::new(cx.listener(|this, _, _, cx| {
                            this.updater.show_notes = !this.updater.show_notes;
                            cx.notify();
                        })),
                    ));
                }
                actions_row = actions_row.child(gpui::div().flex_1());
                match actions {
                    PromptActions::Restart => {
                        actions_row = actions_row.child(button(
                            "update-later",
                            "Later".to_string(),
                            false,
                            Box::new(cx.listener(|this, _, _, cx| this.dismiss_update(cx))),
                        ));
                        actions_row = actions_row.child(button(
                            "update-restart",
                            "Restart now".to_string(),
                            true,
                            Box::new(cx.listener(|this, _, _, cx| this.restart_for_update(cx))),
                        ));
                    }
                    PromptActions::Install | PromptActions::Retry => {
                        actions_row = actions_row.child(button(
                            "update-dismiss",
                            "Dismiss".to_string(),
                            false,
                            Box::new(cx.listener(|this, _, _, cx| this.dismiss_update(cx))),
                        ));
                        let label = if matches!(actions, PromptActions::Retry) {
                            "Retry"
                        } else {
                            "Download"
                        };
                        actions_row = actions_row.child(button(
                            "update-install",
                            label.to_string(),
                            true,
                            Box::new(cx.listener(|this, _, _, cx| this.install_update(cx))),
                        ));
                    }
                    // Outer match already narrowed to Install/Retry/Restart.
                    PromptActions::DismissOnly | PromptActions::None => {}
                }
            }
            PromptActions::DismissOnly => {
                let label = if matches!(self.updater.state, UpdateState::Checking) {
                    "Close"
                } else {
                    "Dismiss"
                };
                actions_row = actions_row.child(gpui::div().flex_1()).child(button(
                    "update-dismiss",
                    label.to_string(),
                    false,
                    Box::new(cx.listener(|this, _, _, cx| this.dismiss_update(cx))),
                ));
            }
            PromptActions::None => {}
        }

        let mut card = stack::column()
            .w(px(theme::layout::WIDTH_360))
            .gap(px(theme::layout::space_8()))
            .p(px(theme::layout::space_14()))
            .rounded(px(theme::layout::RADIUS_12))
            .bg(theme.modal_bg())
            .border_1()
            .border_color(theme.border_faint)
            .shadow(theme::hig::Elevation::Dialog.shadows())
            .child(
                stack::row()
                    .items_center()
                    .gap(px(theme::layout::space_8()))
                    .child(
                        ui::icons::icon(glyph::RefreshCw)
                            .size(crate::ui_tokens::icon_16())
                            .text_color(theme.accent),
                    )
                    .child(
                        gpui::div()
                            .flex_1()
                            .min_w_0()
                            .text_size(crate::ui_tokens::TEXT_BODY)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child(title),
                    ),
            )
            .child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(theme.text_muted)
                    .child(detail),
            )
            .when_some(progress, |column, fraction| {
                column.child(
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
            });

        if self.updater.show_notes && !notes.trim().is_empty() {
            let panel = stack::column()
                .id("update-notes-panel")
                .max_h(px(theme::layout::HEIGHT_240))
                .overflow_y_scroll()
                .p(px(theme::layout::space_10()))
                .rounded(px(theme::layout::RADIUS_8))
                .bg(theme.surface_raised.opacity(0.55))
                .border_1()
                .border_color(theme.border_faint)
                .child(render_notes_markdown(&notes, window, cx));
            card = card.child(panel);
            if let UpdateState::Available(update) = &self.updater.state
                && update.html_url.starts_with("https://")
            {
                let url = update.html_url.clone();
                card = card.child(
                    gpui::div()
                        .id("update-release-notes")
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .text_color(theme.accent)
                        .cursor_pointer()
                        .on_click(move |_, _, cx| cx.open_url(&url))
                        .child("Full release notes \u{2197}"),
                );
            }
        }
        if !matches!(actions, PromptActions::None) {
            card = card.child(actions_row);
        }

        Some(
            gpui::div()
                .absolute()
                .inset_0()
                .child(
                    // Click-outside scrim: transparent, occludes so
                    // the click that closes never reaches the editor.
                    gpui::div()
                        .id("update-pill-scrim")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.updater.pill_open = false;
                            this.updater.show_notes = false;
                            cx.notify();
                        })),
                )
                .child(
                    gpui::div()
                        .absolute()
                        .bottom(px(theme::layout::space_34()))
                        .right(px(theme::layout::space_10()))
                        .occlude()
                        .child(card),
                )
                .into_any_element(),
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PromptActions {
    Install,
    Retry,
    Restart,
    DismissOnly,
    None,
}
