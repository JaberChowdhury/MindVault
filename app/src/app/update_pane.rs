//! `NotesApp` methods: auto-update (see `crate::update`).
//!
//! Zed-shaped flow: a quiet check on startup and every
//! [`crate::update::CHECK_INTERVAL`] while the setting is on, a
//! banner when a newer release exists, and nothing downloads or
//! installs until the user clicks "Download & install". A manual
//! check (command palette / Settings) always answers with a notice,
//! including the honest "no releases yet".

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
            UpdateState::Downloading { .. } | UpdateState::Installing { .. }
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
            | UpdateState::Installing { .. } => {}
        }
        cx.notify();
    }

    /// The one click that installs: save first, then download,
    /// verify and swap on a background executor, then restart.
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
            | UpdateState::Failed { update: None, .. } => return,
        };
        // Restarting with unsaved work would lose it: save, and if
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
                        this.restart_into(&exe, cx);
                    }
                    Ok(InstallOutcome::StagedWindows { helper, exe: _ }) => {
                        // The helper waits for this process to exit,
                        // swaps the binaries, and relaunches.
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
                                this.sync_recovery_now(cx);
                                cx.quit();
                            }
                            Err(error) => {
                                this.updater.state = UpdateState::Failed {
                                    message: format!("Could not start the update helper: {error}"),
                                    update: Some(Box::new(update.clone())),
                                };
                            }
                        }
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
            }
        }
    }

    /// The update banner under the titlebar, when there is
    /// something to say. `None` paints nothing.
    pub(super) fn update_banner(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (title, detail, progress, actions) = match &self.updater.state {
            UpdateState::Idle | UpdateState::Checking => return None,
            UpdateState::Available(update) => {
                let size = if update.asset.size > 0 {
                    format!(" \u{00b7} {:.1} MB", update.asset.size as f64 / 1_000_000.0)
                } else {
                    String::new()
                };
                (
                    format!("Update available v{}", update.version),
                    format!(
                        "You're on v{}{size}. The download is verified against SHA256SUMS before anything is installed.",
                        crate::update::current_version()
                    ),
                    None,
                    BannerActions::Install,
                )
            }
            UpdateState::Downloading { update, downloaded } => {
                let percent = if update.asset.size > 0 {
                    (*downloaded as f64 / update.asset.size as f64 * 100.0).min(100.0)
                } else {
                    0.0
                };
                (
                    format!("Downloading MindVault v{}\u{2026}", update.version),
                    format!(
                        "{:.1} MB downloaded{}. MindVault restarts when the verified update is in place.",
                        *downloaded as f64 / 1_000_000.0,
                        if update.asset.size > 0 {
                            format!(" of {:.1} MB", update.asset.size as f64 / 1_000_000.0)
                        } else {
                            String::new()
                        }
                    ),
                    Some((percent / 100.0) as f32),
                    BannerActions::None,
                )
            }
            UpdateState::Installing { update } => (
                format!("Installing MindVault v{}\u{2026}", update.version),
                "Verifying the checksum and swapping the binaries; the previous version is kept as .old."
                    .to_string(),
                Some(1.0),
                BannerActions::None,
            ),
            UpdateState::Failed { message, update } => (
                "Update failed".to_string(),
                message.clone(),
                None,
                if update.is_some() {
                    BannerActions::Retry
                } else {
                    BannerActions::DismissOnly
                },
            ),
        };

        let mut row = stack::row()
            .w_full()
            .items_center()
            .gap(px(12.0))
            .px(px(14.0))
            .py(px(8.0))
            .bg(theme.accent.opacity(0.14))
            .border_b_1()
            .border_color(theme.border_faint)
            .child(
                ui::icons::icon(glyph::RefreshCw)
                    .size(crate::ui_tokens::icon_16())
                    .text_color(theme.accent),
            )
            .child(
                stack::column()
                    .flex_1()
                    .min_w_0()
                    .gap(px(1.0))
                    .child(
                        gpui::div()
                            .text_size(crate::ui_tokens::TEXT_BODY)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child(title),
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
                                .mt(px(4.0))
                                .h(px(4.0))
                                .w_full()
                                .rounded(px(theme::corner::radius(2.0)))
                                .bg(theme.surface_raised)
                                .child(
                                    gpui::div()
                                        .h_full()
                                        .w(gpui::relative(fraction.clamp(0.0, 1.0)))
                                        .rounded(px(theme::corner::radius(2.0)))
                                        .bg(theme.accent),
                                ),
                        )
                    }),
            );

        let button = |id: &'static str,
                      label: String,
                      primary: bool,
                      on_click: Box<
            dyn Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
        >| {
            gpui::div()
                .id(id)
                .flex_none()
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(theme::corner::radius(8.0)))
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

        match actions {
            BannerActions::Install | BannerActions::Retry => {
                // "What's new": expand the auto-generated changelog
                // (release body) in a scrollable panel under the
                // banner; the external page stays one click away.
                let notes = match &self.updater.state {
                    UpdateState::Available(update) => update.notes.clone(),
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
                if !notes.trim().is_empty() {
                    let label = if self.updater.show_notes {
                        "Hide what's new".to_string()
                    } else {
                        "What's new".to_string()
                    };
                    row = row.child(button(
                        "update-whats-new",
                        label,
                        false,
                        Box::new(cx.listener(|this, _, _, cx| {
                            this.updater.show_notes = !this.updater.show_notes;
                            cx.notify();
                        })),
                    ));
                }
                if let UpdateState::Available(update) = &self.updater.state
                    && update.html_url.starts_with("https://")
                {
                    let url = update.html_url.clone();
                    row = row.child(button(
                        "update-release-notes",
                        "Release notes".to_string(),
                        false,
                        Box::new(move |_, _, cx| cx.open_url(&url)),
                    ));
                }
                let label = if matches!(actions, BannerActions::Retry) {
                    "Retry download & install"
                } else {
                    "Download & install"
                };
                row = row.child(button(
                    "update-install",
                    label.to_string(),
                    true,
                    Box::new(cx.listener(|this, _, _, cx| this.install_update(cx))),
                ));
                row = row.child(button(
                    "update-dismiss",
                    "Dismiss".to_string(),
                    false,
                    Box::new(cx.listener(|this, _, _, cx| this.dismiss_update(cx))),
                ));
            }
            BannerActions::DismissOnly => {
                row = row.child(button(
                    "update-dismiss",
                    "Dismiss".to_string(),
                    false,
                    Box::new(cx.listener(|this, _, _, cx| this.dismiss_update(cx))),
                ));
            }
            BannerActions::None => {}
        }

        let notes = match &self.updater.state {
            UpdateState::Available(update) => update.notes.clone(),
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
        if !self.updater.show_notes || notes.trim().is_empty() {
            return Some(row.into_any_element());
        }
        let mut panel = stack::column()
            .id("update-notes-panel")
            .w_full()
            .max_h(px(320.0))
            .overflow_y_scroll()
            .gap(px(3.0))
            .px(px(42.0))
            .py(px(10.0))
            .bg(theme.accent.opacity(0.08))
            .border_b_1()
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
        Some(
            stack::column()
                .w_full()
                .child(row)
                .child(panel)
                .into_any_element(),
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BannerActions {
    Install,
    Retry,
    DismissOnly,
    None,
}
