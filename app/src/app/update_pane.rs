//! `NotesApp` methods: auto-update (see `crate::update`).
//!
//! Zed-shaped flow: a quiet check on startup and every
//! [`crate::update::CHECK_INTERVAL`] while the setting is on, then
//! a small floating prompt in the bottom-right corner (never a
//! full-width banner pushing the workspace down) when a newer
//! release exists. Nothing downloads or installs until the user
//! clicks "Download", and — like Zed — the app never restarts
//! itself afterwards: the prompt switches to "Restart now" /
//! "Later" and waits. A manual check (command palette / Settings)
//! always answers with a notice, including the honest
//! "no releases yet", and re-shows a prompt hidden with "Later".

use super::*;
use crate::update::{InstallOutcome, UpdateState};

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
        if crate::update::feed().is_none() {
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
                cx.background_executor()
                    .timer(crate::update::CHECK_INTERVAL)
                    .await;
            }
        })
        .detach();
    }

    /// The "Check for updates" command: always runs, always answers.
    pub(crate) fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        // A prompt hidden with "Later" comes back on a manual
        // check instead of running a pointless re-check.
        if self.updater.prompt_hidden
            && matches!(self.updater.state, UpdateState::ReadyToRestart { .. })
        {
            self.updater.prompt_hidden = false;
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
    /// interface language. The banner remains the install surface;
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

    fn spawn_update_check(&mut self, manual: bool, cx: &mut Context<Self>) {
        if matches!(
            self.updater.state,
            UpdateState::Downloading { .. }
                | UpdateState::Installing { .. }
                | UpdateState::ReadyToRestart { .. }
        ) {
            return;
        }
        let Some(feed) = crate::update::feed() else {
            if manual {
                self.show_notice(
                    "Update checking is disabled (MINDVAULT_UPDATE_FEED=off).",
                    cx,
                );
            }
            return;
        };
        // Keep an existing banner up while a re-check runs; only a
        // bare state shows as Checking.
        if matches!(
            self.updater.state,
            UpdateState::Idle | UpdateState::Failed { .. }
        ) {
            self.updater.state = UpdateState::Checking;
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { crate::update::check(&feed) })
                .await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(outcome) => {
                        if let Some(notice) = this.updater.apply_outcome(outcome, manual) {
                            this.show_notice(notice, cx);
                        }
                    }
                    Err(error) => {
                        if matches!(this.updater.state, UpdateState::Checking) {
                            this.updater.state = UpdateState::Idle;
                        }
                        // Auto checks fail silently (offline is
                        // normal); a manual check says what happened.
                        if manual {
                            this.show_notice(error, cx);
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Banner dismiss: this version stays dismissed until a newer
    /// one appears (or the user checks manually).
    pub(super) fn dismiss_update(&mut self, cx: &mut Context<Self>) {
        self.updater.show_notes = false;
        if matches!(self.updater.state, UpdateState::ReadyToRestart { .. }) {
            // "Later": keep the installed update and the restart
            // offer; only hide the card. Settings -> About and a
            // manual check bring it back.
            self.updater.prompt_hidden = true;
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
        self.updater.state = UpdateState::Downloading {
            update: Box::new(update.clone()),
            downloaded: 0,
        };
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
                            if held.asset.size > 0 && bytes >= held.asset.size {
                                let held = held.clone();
                                this.updater.state = UpdateState::Installing { update: held };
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
                match result {
                    Ok(InstallOutcome::Restart { exe }) => {
                        // Installed. Ask, don't restart (Zed-style).
                        this.updater.prompt_hidden = false;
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
                        this.updater.prompt_hidden = false;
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
                        this.updater.state = UpdateState::Failed {
                            message,
                            update: Some(Box::new(update.clone())),
                        };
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
            let spawned = std::process::Command::new("powershell")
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
        match std::process::Command::new(exe)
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

    /// The compact update prompt: a small floating card in the
    /// bottom-right corner, Zed-style — it never spans the window
    /// or pushes the workspace down. `None` paints nothing.
    pub(super) fn update_prompt(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.updater.prompt_hidden {
            return None;
        }
        let (title, detail, progress, actions) = match &self.updater.state {
            UpdateState::Idle | UpdateState::Checking => return None,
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
                    format!("Downloading v{}\u{2026} {:.0}%", update.version, percent),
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
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(7.0))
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

        let mut actions_row = stack::row().items_center().gap(px(8.0));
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
                actions_row = actions_row.child(gpui::div().flex_1()).child(button(
                    "update-dismiss",
                    "Dismiss".to_string(),
                    false,
                    Box::new(cx.listener(|this, _, _, cx| this.dismiss_update(cx))),
                ));
            }
            PromptActions::None => {}
        }

        let mut card = stack::column()
            .w(px(360.0))
            .gap(px(8.0))
            .p(px(14.0))
            .rounded(px(12.0))
            .bg(theme.modal_bg())
            .border_1()
            .border_color(theme.border_faint)
            .shadow_lg()
            .child(
                stack::row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        ui::icons::icon(glyph::RefreshCw)
                            .size(crate::ui_tokens::ICON_16)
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
                        .h(px(4.0))
                        .w_full()
                        .rounded(px(2.0))
                        .bg(theme.surface_raised)
                        .child(
                            gpui::div()
                                .h_full()
                                .w(gpui::relative(fraction.clamp(0.0, 1.0)))
                                .rounded(px(2.0))
                                .bg(theme.accent),
                        ),
                )
            });

        if self.updater.show_notes && !notes.trim().is_empty() {
            let mut panel = stack::column()
                .id("update-notes-panel")
                .max_h(px(240.0))
                .overflow_y_scroll()
                .gap(px(3.0))
                .p(px(10.0))
                .rounded(px(8.0))
                .bg(theme.surface_raised.opacity(0.55))
                .border_1()
                .border_color(theme.border_faint);
            for line in crate::update::notes_lines(&notes) {
                panel = panel.child(match line {
                    crate::update::NotesLine::Heading(text) => gpui::div()
                        .mt(px(6.0))
                        .text_size(px(13.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(text),
                    crate::update::NotesLine::Bullet(text) => gpui::div()
                        .pl(px(14.0))
                        .text_size(px(12.5))
                        .text_color(theme.text)
                        .child(format!("\u{2022}  {text}")),
                    crate::update::NotesLine::Text(text) => gpui::div()
                        .text_size(px(12.5))
                        .text_color(theme.text_muted)
                        .child(text),
                });
            }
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
                .bottom(px(40.0))
                .right(px(16.0))
                .child(card)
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
