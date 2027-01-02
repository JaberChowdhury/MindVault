//! App wiring for the three optional system features (global
//! quick capture, voice-to-text, backup health). The logic lives
//! in the pure `feat-capture` / `feat-voice` / `feat-backup`
//! crates; this module is the thin shell: modals, Settings
//! sections, background runs and toasts. Each feature is a
//! built-in plugin (see `builtin_plugins.rs`); off = its commands
//! refuse and no scheduled backup runs.

use std::path::{Path, PathBuf};
use std::process::Command;

use gpui::{AnyElement, Context, Entity, SharedString, prelude::*, px};
use theme::Theme;
use ui::input::TextField;
use ui::stack;
use ui::widgets::{ButtonStyle, Buttons as _};

use crate::app::NotesApp;
use crate::shell;
use crate::toast::ToastKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SysModal {
    Capture,
    Voice,
    Backup,
}

/// Persisted backup settings (`<vault>/.mindvault/backup.json`).
/// The password is deliberately never in here.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct BackupConfig {
    #[serde(default)]
    pub dest: String,
    #[serde(default = "default_retention")]
    pub retention: usize,
    /// 0 = scheduling off.
    #[serde(default)]
    pub interval_hours: u64,
    #[serde(default)]
    pub encrypt: bool,
}

fn default_retention() -> usize {
    7
}

impl Default for BackupConfig {
    fn default() -> Self {
        Self {
            dest: String::new(),
            retention: default_retention(),
            interval_hours: 0,
            encrypt: false,
        }
    }
}

pub(crate) struct SystemFeatures {
    pub(crate) modal: Option<SysModal>,
    pub(crate) capture_text: Entity<TextField>,
    pub(crate) audio_path: Entity<TextField>,
    pub(crate) backup_dest: Entity<TextField>,
    pub(crate) backup_retention: Entity<TextField>,
    pub(crate) backup_interval: Entity<TextField>,
    pub(crate) backup_password: Entity<TextField>,
    pub(crate) backup_encrypt: bool,
    pub(crate) busy: bool,
    pub(crate) message: Option<String>,
    /// Two-step model download: first click arms, showing exact
    /// size/URL/SHA-256; second click downloads.
    pub(crate) confirm_download: bool,
    pub(crate) voice_language: feat_voice::Language,
    config_for: Option<PathBuf>,
}

impl SystemFeatures {
    pub(crate) fn new(cx: &mut Context<NotesApp>) -> Self {
        let field = |placeholder: &'static str, cx: &mut Context<NotesApp>| {
            cx.new(|cx| TextField::new(cx).with_placeholder(placeholder))
        };
        Self {
            modal: None,
            capture_text: field("Capture to Inbox.md…", cx),
            audio_path: field("Path to an audio file (.wav/.mp3/.m4a)…", cx),
            backup_dest: field("Backup folder (outside the vault is best)…", cx),
            backup_retention: field("Keep newest N backups", cx),
            backup_interval: field("Every N hours (0 = off)", cx),
            backup_password: field("Backup password (never stored)", cx),
            backup_encrypt: false,
            busy: false,
            message: None,
            confirm_download: false,
            voice_language: feat_voice::Language::English,
            config_for: None,
        }
    }
}

fn now_stamp() -> (String, String) {
    let now = chrono::Local::now();
    (
        now.format("%Y-%m-%dT%H:%M:%S%:z").to_string(),
        now.format("%Y%m%d-%H%M%S").to_string(),
    )
}

fn backup_config_path(vault: &Path) -> PathBuf {
    vault.join(".mindvault").join("backup.json")
}

fn load_backup_config(vault: &Path) -> BackupConfig {
    std::fs::read_to_string(backup_config_path(vault))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

impl NotesApp {
    pub(crate) fn open_system_modal(&mut self, modal: SysModal, cx: &mut Context<Self>) {
        let (id, name) = match modal {
            SysModal::Capture => ("quick-capture", "Quick capture"),
            SysModal::Voice => ("voice-to-text", "Voice to text"),
            SysModal::Backup => ("backup-health", "Backup health"),
        };
        if !self.core_plugin_enabled(id) {
            self.show_notice(format!("{name} is off in Settings → Core plugins"), cx);
            return;
        }
        self.sync_backup_fields(cx);
        self.system.modal = Some(modal);
        self.system.message = None;
        self.system.confirm_download = false;
        cx.notify();
    }

    pub(crate) fn close_system_modal(&mut self, cx: &mut Context<Self>) {
        self.system.modal = None;
        cx.notify();
    }

    fn sync_backup_fields(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        if self.system.config_for.as_deref() == Some(vault.as_path()) {
            return;
        }
        let config = load_backup_config(&vault);
        self.system.backup_encrypt = config.encrypt;
        let dest = config.dest.clone();
        let retention = config.retention.to_string();
        let interval = config.interval_hours.to_string();
        self.system
            .backup_dest
            .update(cx, |field, cx| field.set_content(dest, cx));
        self.system
            .backup_retention
            .update(cx, |field, cx| field.set_content(retention, cx));
        self.system
            .backup_interval
            .update(cx, |field, cx| field.set_content(interval, cx));
        self.system.config_for = Some(vault);
    }

    fn backup_config_from_fields(&self, cx: &Context<Self>) -> BackupConfig {
        BackupConfig {
            dest: self
                .system
                .backup_dest
                .read(cx)
                .content()
                .trim()
                .to_string(),
            retention: self
                .system
                .backup_retention
                .read(cx)
                .content()
                .trim()
                .parse()
                .unwrap_or_else(|_| default_retention()),
            interval_hours: self
                .system
                .backup_interval
                .read(cx)
                .content()
                .trim()
                .parse()
                .unwrap_or(0),
            encrypt: self.system.backup_encrypt,
        }
    }

    pub(crate) fn save_backup_config(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        let config = self.backup_config_from_fields(cx);
        let path = backup_config_path(&vault);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match serde_json::to_string_pretty(&config)
            .map_err(|error| error.to_string())
            .and_then(|text| std::fs::write(&path, text).map_err(|error| error.to_string()))
        {
            Ok(()) => {
                self.system.message = Some("Backup settings saved.".to_string());
                self.show_notice("Backup settings saved", cx);
            }
            Err(error) => self.show_error("Could not save backup settings", &error, cx),
        }
        cx.notify();
    }

    // ---- global capture -------------------------------------------------

    pub(crate) fn submit_global_capture(&mut self, cx: &mut Context<Self>) {
        if !self.core_plugin_enabled("quick-capture") {
            self.show_notice("Quick capture is off in Settings → Core plugins", cx);
            return;
        }
        let Some(vault) = self.vault_path.clone() else {
            self.show_notice("Open a vault first", cx);
            return;
        };
        let text = self.system.capture_text.read(cx).content().to_string();
        if text.trim().is_empty() {
            self.system.message = Some("Type something first.".to_string());
            cx.notify();
            return;
        }
        let (timestamp, _) = now_stamp();
        match feat_capture::append_to_inbox(&vault, &timestamp, "app", &text) {
            Ok(_) => {
                self.system
                    .capture_text
                    .update(cx, |field, cx| field.set_content("", cx));
                self.system.message = Some("Captured to Inbox.md.".to_string());
                self.show_toast(
                    ToastKind::Success,
                    "Captured to Inbox.md",
                    None,
                    Some(vault.join(feat_capture::INBOX_FILE)),
                    cx,
                );
            }
            Err(error) => self.show_error("Capture failed", &error, cx),
        }
        cx.notify();
    }

    pub(crate) fn triage_inbox_entry(
        &mut self,
        index: usize,
        to_daily: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.core_plugin_enabled("quick-capture") {
            self.show_notice("Quick capture is off in Settings → Core plugins", cx);
            return;
        }
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        let target = if to_daily {
            let title = crate::app::daily_note_title(chrono::Local::now().date_naive());
            crate::app::daily_note_path(&vault, vault.join("Daily").is_dir(), &title)
        } else {
            vault.join("Notes.md")
        };
        match feat_capture::triage_move_files(&vault, index, &target) {
            Ok(entry) => {
                self.system.message = Some(format!(
                    "Moved “{}” to {}.",
                    entry.text.lines().next().unwrap_or(""),
                    target.file_name().unwrap_or_default().to_string_lossy()
                ));
                self.show_notice("Inbox entry triaged", cx);
            }
            Err(error) => self.show_error("Triage failed", &error, cx),
        }
        cx.notify();
    }

    // ---- voice to text ----------------------------------------------------
    // On-device recognition (tinyasr). A language model downloads
    // once, on first use, into the per-user cache; after that it
    // works offline in every vault. Delete it any time below.

    pub(crate) fn set_voice_language(
        &mut self,
        language: feat_voice::Language,
        cx: &mut Context<Self>,
    ) {
        self.system.voice_language = language;
        self.system.confirm_download = false;
        cx.notify();
    }

    pub(crate) fn download_voice_model(&mut self, cx: &mut Context<Self>) {
        if !self.core_plugin_enabled("voice-to-text") {
            self.show_notice("Voice to text is off in Settings → Core plugins", cx);
            return;
        }
        let language = self.system.voice_language;
        let dir = feat_voice::cache_dir();
        if feat_voice::is_installed(&dir, language) {
            self.system.message = Some(format!("{} is ready.", language.label()));
            cx.notify();
            return;
        }
        if !self.system.confirm_download {
            self.system.confirm_download = true;
            cx.notify();
            return;
        }
        self.system.confirm_download = false;
        self.system.busy = true;
        self.system.message = Some(format!(
            "Downloading {} ({}) — one time only…",
            language.label(),
            feat_voice::human_size(feat_voice::download_size(&dir, language))
        ));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    std::fs::create_dir_all(&dir)
                        .map_err(|error| format!("create {}: {error}", dir.display()))?;
                    for manifest in [language.manifest(), &feat_voice::VAD] {
                        if feat_voice::installed_path(&dir, manifest).is_file() {
                            continue;
                        }
                        let gz = dir.join(format!("{}.part", manifest.download_name));
                        let status = Command::new("curl")
                            .args(["-fL", "--output"])
                            .arg(&gz)
                            .arg(manifest.url)
                            .status()
                            .map_err(|error| format!("could not run curl: {error}"))?;
                        if !status.success() {
                            let _ = std::fs::remove_file(&gz);
                            return Err(format!("download failed (curl {status})"));
                        }
                        feat_voice::install_download(&dir, manifest, &gz)?;
                    }
                    Ok::<(), String>(())
                })
                .await;
            this.update(cx, |this, cx| {
                this.system.busy = false;
                match result {
                    Ok(()) => {
                        this.system.message = Some(format!(
                            "{} is ready — works offline now.",
                            language.label()
                        ));
                        this.show_notice("Voice model downloaded", cx);
                    }
                    Err(error) => {
                        this.system.message = Some(error.clone());
                        this.show_error("Download failed", &error, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn delete_voice_model(&mut self, cx: &mut Context<Self>) {
        let language = self.system.voice_language;
        match feat_voice::delete_language(&feat_voice::cache_dir(), language) {
            Ok(()) => {
                self.system.message = Some(format!("{} model deleted.", language.label()));
                self.show_notice("Voice model deleted", cx);
            }
            Err(error) => self.show_error("Could not delete the model", &error.to_string(), cx),
        }
        cx.notify();
    }

    /// Record from the microphone, or stop and transcribe into the
    /// note at the caret.
    pub(crate) fn voice_record_toggle(&mut self, cx: &mut Context<Self>) {
        if let Some(recorder) = self.recorder.take() {
            match recorder.stop() {
                Ok(path) => self.transcribe_audio_file(path, true, cx),
                Err(error) => self.show_notice(error, cx),
            }
            cx.notify();
            return;
        }
        if !self.voice_ready_or_prompt(cx) {
            return;
        }
        let Some(vault) = self.vault_path.clone() else {
            self.show_notice("Open a vault first", cx);
            return;
        };
        let dir = vault.join(crate::attachments::effective_folder(
            &self.settings().attachments_folder,
        ));
        match crate::media::Recorder::start(&dir) {
            Ok(recorder) => {
                self.recorder = Some(recorder);
                self.system.message =
                    Some("Recording… press Stop when you finish speaking.".to_string());
            }
            Err(error) => self.show_notice(error, cx),
        }
        cx.notify();
    }

    /// True when the selected language is downloaded; otherwise
    /// arms the one-time download confirm and says so.
    fn voice_ready_or_prompt(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.core_plugin_enabled("voice-to-text") {
            self.show_notice("Voice to text is off in Settings → Core plugins", cx);
            return false;
        }
        let language = self.system.voice_language;
        if feat_voice::is_installed(&feat_voice::cache_dir(), language) {
            return true;
        }
        self.system.confirm_download = true;
        self.system.message = Some(format!(
            "First use downloads {} once ({}). Press Download to continue.",
            language.label(),
            feat_voice::human_size(feat_voice::download_size(
                &feat_voice::cache_dir(),
                language
            ))
        ));
        cx.notify();
        false
    }

    pub(crate) fn transcribe_imported_audio(&mut self, cx: &mut Context<Self>) {
        if !self.voice_ready_or_prompt(cx) {
            return;
        }
        let Some(vault) = self.vault_path.clone() else {
            self.show_notice("Open a vault first", cx);
            return;
        };
        let raw = self.system.audio_path.read(cx).content().trim().to_string();
        if raw.is_empty() {
            self.system.message = Some("Enter an audio file path first.".to_string());
            cx.notify();
            return;
        }
        let audio = if Path::new(&raw).is_absolute() {
            PathBuf::from(&raw)
        } else {
            vault.join(&raw)
        };
        self.transcribe_audio_file(audio, false, cx);
    }

    /// Transcribe `audio` in the background and insert the text at
    /// the caret. `already_in_vault` for fresh recordings.
    fn transcribe_audio_file(
        &mut self,
        audio: PathBuf,
        already_in_vault: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.voice_ready_or_prompt(cx) {
            return;
        }
        let Some(vault) = self.vault_path.clone() else {
            self.show_notice("Open a vault first", cx);
            return;
        };
        let language = self.system.voice_language;
        self.system.busy = true;
        self.system.message = Some(format!("Listening in {}…", language.label()));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    if !audio.is_file() {
                        return Err(format!("audio file not found: {}", audio.display()));
                    }
                    // Keep the audio in the vault so the embed resolves.
                    let dest = if already_in_vault {
                        audio.clone()
                    } else {
                        let attachments = vault.join(crate::attachments::effective_folder(""));
                        std::fs::create_dir_all(&attachments)
                            .map_err(|error| format!("create attachments: {error}"))?;
                        let file_name = audio
                            .file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "recording.wav".to_string());
                        let mut dest = attachments.join(&file_name);
                        if dest != audio {
                            let mut n = 2;
                            while dest.exists() {
                                dest = attachments.join(format!("{n}-{file_name}"));
                                n += 1;
                            }
                            std::fs::copy(&audio, &dest)
                                .map_err(|error| format!("copy audio into vault: {error}"))?;
                        }
                        dest
                    };
                    // WAV goes straight in; anything else converts
                    // through ffmpeg when present.
                    let wav = if dest
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
                    {
                        dest.clone()
                    } else {
                        let converted = dest.with_extension("voice.wav");
                        let status = Command::new("ffmpeg")
                            .args(["-v", "error", "-y", "-i"])
                            .arg(&dest)
                            .args(["-ar", "16000", "-ac", "1"])
                            .arg(&converted)
                            .status()
                            .map_err(|_| {
                                "this audio format needs ffmpeg to convert — use a .wav file or install ffmpeg"
                                    .to_string()
                            })?;
                        if !status.success() {
                            return Err("could not read that audio file".to_string());
                        }
                        converted
                    };
                    let transcript = feat_voice::transcribe_wav_file(
                        &feat_voice::cache_dir(),
                        language,
                        &wav,
                    )?;
                    if wav != dest {
                        let _ = std::fs::remove_file(&wav);
                    }
                    if transcript.is_empty() {
                        return Err("no speech heard in that recording".to_string());
                    }
                    let audio_rel = dest
                        .strip_prefix(&vault)
                        .map(|rel| rel.to_string_lossy().replace('\\', "/"))
                        .unwrap_or_else(|_| dest.display().to_string());
                    let timestamp = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
                    Ok::<String, String>(feat_voice::format_transcript(
                        &timestamp,
                        &audio_rel,
                        &transcript,
                    ))
                })
                .await;
            this.update(cx, |this, cx| {
                this.system.busy = false;
                match result {
                    Ok(markdown) => {
                        this.system.message = Some("Added to your note.".to_string());
                        this.insert_text_at_caret(&markdown, 0..0, cx);
                        this.show_notice("Voice note added", cx);
                    }
                    Err(error) => {
                        this.system.message = Some(error.clone());
                        this.show_error("Could not transcribe", &error, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ---- backup health ----------------------------------------------------

    pub(crate) fn run_backup_now(&mut self, cx: &mut Context<Self>) {
        if !self.core_plugin_enabled("backup-health") {
            self.show_notice("Backup health is off in Settings → Core plugins", cx);
            return;
        }
        let Some(vault) = self.vault_path.clone() else {
            self.show_notice("Open a vault first", cx);
            return;
        };
        self.save_backup_config(cx);
        let config = self.backup_config_from_fields(cx);
        if config.dest.is_empty() {
            self.system.message = Some("Set a backup folder first.".to_string());
            cx.notify();
            return;
        }
        let password = self.system.backup_password.read(cx).content().to_string();
        if config.encrypt && password.is_empty() {
            self.system.message =
                Some("Encryption is on — enter a password (it is never stored).".to_string());
            cx.notify();
            return;
        }
        self.system.busy = true;
        self.system.message = Some("Backing up…".to_string());
        self.progress_toast("backup", "Backing up…", None, None, cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let (created, stamp) = now_stamp();
                    feat_backup::create_backup(
                        &vault,
                        &feat_backup::BackupOptions {
                            dest_dir: PathBuf::from(&config.dest),
                            password: config.encrypt.then_some(password),
                            retention: config.retention,
                            stamp,
                            created,
                        },
                    )
                    .map_err(|error| error.to_string())
                })
                .await;
            this.update(cx, |this, cx| {
                this.system.busy = false;
                this.finish_progress_toast("backup", cx);
                match result {
                    Ok(report) => {
                        this.system.message = Some(format!(
                            "Backed up {} files to {} ({} pruned).",
                            report.files,
                            report.path.display(),
                            report.pruned.len()
                        ));
                        this.show_toast(
                            ToastKind::Success,
                            format!("Backup complete — {} files", report.files),
                            Some(report.path.display().to_string()),
                            Some(report.path),
                            cx,
                        );
                    }
                    Err(error) => {
                        this.system.message = Some(error.clone());
                        this.show_error_retry(
                            "Backup failed",
                            &error,
                            |this, cx| this.run_backup_now(cx),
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

    pub(crate) fn verify_latest_backup(&mut self, cx: &mut Context<Self>) {
        if !self.core_plugin_enabled("backup-health") {
            self.show_notice("Backup health is off in Settings → Core plugins", cx);
            return;
        }
        let config = self.backup_config_from_fields(cx);
        let status = feat_backup::status(Path::new(&config.dest));
        let Some(path) = status.last_path else {
            self.system.message = Some("No backup found in that folder yet.".to_string());
            cx.notify();
            return;
        };
        let password = self.system.backup_password.read(cx).content().to_string();
        self.system.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    feat_backup::verify_backup(
                        &path,
                        (!password.is_empty()).then_some(password.as_str()),
                    )
                    .map(|report| (path, report))
                })
                .await;
            this.update(cx, |this, cx| {
                this.system.busy = false;
                match result {
                    Ok((path, report)) => {
                        this.system.message = Some(format!(
                            "Restore-test OK: {} files, {} bytes, created {}.",
                            report.files, report.bytes, report.created
                        ));
                        this.show_toast(
                            ToastKind::Success,
                            "Backup verified (restore-test)",
                            Some(format!("{} files · {}", report.files, report.created)),
                            Some(path),
                            cx,
                        );
                    }
                    Err(error) => {
                        this.system.message = Some(error.clone());
                        this.show_error("Backup verification failed", &error, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Scheduled backup check on vault open. Off when the plugin
    /// is off, no interval/dest is set, or encryption is on (the
    /// password is never stored, so an encrypted schedule cannot
    /// run unattended — say so once instead of failing silently).
    pub(crate) fn maybe_scheduled_backup(&mut self, cx: &mut Context<Self>) {
        if !self.core_plugin_enabled("backup-health") {
            return;
        }
        let Some(vault) = self.vault_path.clone() else {
            return;
        };
        let config = load_backup_config(&vault);
        if config.interval_hours == 0 || config.dest.is_empty() {
            return;
        }
        let status = feat_backup::status(Path::new(&config.dest));
        if !feat_backup::is_due(
            status.last_unix,
            config.interval_hours,
            feat_backup::now_unix(),
        ) {
            return;
        }
        if config.encrypt {
            self.show_notice(
                "Scheduled backup is due, but encryption is on and the password is never stored — run it from Settings → Core plugins → Backup health",
                cx,
            );
            return;
        }
        self.sync_backup_fields(cx);
        self.run_backup_now(cx);
    }
}

// ---- rendering --------------------------------------------------------------

fn button(
    theme: &Theme,
    id: &str,
    label: &str,
    primary: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let style = if primary {
        ButtonStyle::Prominent
    } else {
        ButtonStyle::Secondary
    };
    theme
        .button(label.to_string(), style, None)
        .id(SharedString::from(id.to_string()))
        .on_click(on_click)
        .into_any_element()
}

fn text(theme: &Theme, body: impl Into<String>, muted: bool) -> AnyElement {
    gpui::div()
        .text_size(crate::ui_tokens::TEXT_BODY)
        .text_color(if muted { theme.text_muted } else { theme.text })
        .child(body.into())
        .into_any_element()
}

fn message_line(app: &NotesApp, theme: &Theme) -> Option<AnyElement> {
    app.system
        .message
        .clone()
        .map(|message| text(theme, message, false))
}

fn capture_body(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let mut col = stack::column().gap(px(theme::layout::space_12()));
    col = col.child(text(
        theme,
        "Append a timestamped entry to Inbox.md, then triage it into a note when ready. \
         Global hotkey: bind `mindvault capture --inbox \"…\"` in your OS/window-manager \
         shortcuts — that works on Wayland too, where apps cannot grab global keys.",
        true,
    ));
    col = col.child(app.system.capture_text.clone());
    col = col.child(stack::row().gap(px(theme::layout::space_8())).child(button(
        theme,
        "sys-capture-submit",
        "Capture to inbox",
        true,
        cx.listener(|this, _, _, cx| this.submit_global_capture(cx)),
    )));
    if let Some(vault) = &app.vault_path {
        let content =
            std::fs::read_to_string(vault.join(feat_capture::INBOX_FILE)).unwrap_or_default();
        let entries = feat_capture::parse_untriaged(&content);
        col = col.child(text(
            theme,
            format!("Inbox triage — {} untriaged", entries.len()),
            false,
        ));
        for (index, entry) in entries.iter().take(8).enumerate() {
            let label = format!(
                "{} · {} · {}",
                entry.timestamp,
                entry.source,
                entry.text.lines().next().unwrap_or("")
            );
            col = col.child(
                stack::row()
                    .gap(px(theme::layout::space_8()))
                    .items_center()
                    .child(
                        gpui::div()
                            .flex_1()
                            .truncate()
                            .child(text(theme, label, true)),
                    )
                    .child(button(
                        theme,
                        &format!("sys-triage-daily-{index}"),
                        "To daily",
                        false,
                        cx.listener(move |this, _, _, cx| this.triage_inbox_entry(index, true, cx)),
                    ))
                    .child(button(
                        theme,
                        &format!("sys-triage-note-{index}"),
                        "To Notes.md",
                        false,
                        cx.listener(move |this, _, _, cx| {
                            this.triage_inbox_entry(index, false, cx)
                        }),
                    )),
            );
        }
    }
    if let Some(message) = message_line(app, theme) {
        col = col.child(message);
    }
    col.into_any_element()
}

fn voice_body(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let language = app.system.voice_language;
    let dir = feat_voice::cache_dir();
    let ready = feat_voice::is_installed(&dir, language);
    let recording = app.recorder.is_some();
    let status = if recording {
        "Recording… press Stop when you finish speaking.".to_string()
    } else if ready {
        format!(
            "{} is ready. Speak or import audio — it is transcribed on this device, offline.",
            language.label()
        )
    } else {
        format!(
            "First use downloads {} once ({}), then it works offline forever. Nothing is uploaded.",
            language.label(),
            feat_voice::human_size(feat_voice::download_size(&dir, language))
        )
    };
    let mut col = stack::column()
        .gap(px(theme::layout::space_12()))
        .child(text(
            theme,
            "Speak, and your words land in the note.",
            false,
        ))
        .child(
            stack::row()
                .gap(px(theme::layout::space_8()))
                .child(button(
                    theme,
                    "sys-voice-lang-en",
                    "English",
                    language == feat_voice::Language::English,
                    cx.listener(|this, _, _, cx| {
                        this.set_voice_language(feat_voice::Language::English, cx)
                    }),
                ))
                .child(button(
                    theme,
                    "sys-voice-lang-bn",
                    "বাংলা",
                    language == feat_voice::Language::Bengali,
                    cx.listener(|this, _, _, cx| {
                        this.set_voice_language(feat_voice::Language::Bengali, cx)
                    }),
                )),
        )
        .child(text(theme, status, true));
    if !ready {
        let label = if app.system.confirm_download {
            format!(
                "Download {} ({})",
                language.label(),
                feat_voice::human_size(feat_voice::download_size(&dir, language))
            )
        } else {
            format!("Download {}…", language.label())
        };
        col = col.child(button(
            theme,
            "sys-voice-download",
            &label,
            true,
            cx.listener(|this, _, _, cx| this.download_voice_model(cx)),
        ));
    } else {
        col = col
            .child(button(
                theme,
                "sys-voice-record",
                if recording {
                    "Stop and add to note"
                } else if app.system.busy {
                    "Listening…"
                } else {
                    "Record from microphone"
                },
                true,
                cx.listener(|this, _, _, cx| this.voice_record_toggle(cx)),
            ))
            .child(app.system.audio_path.clone())
            .child(
                stack::row()
                    .gap(px(theme::layout::space_8()))
                    .child(button(
                        theme,
                        "sys-voice-transcribe",
                        "Transcribe file into note",
                        false,
                        cx.listener(|this, _, _, cx| this.transcribe_imported_audio(cx)),
                    ))
                    .child(button(
                        theme,
                        "sys-voice-delete",
                        &format!("Delete {} model", language.label()),
                        false,
                        cx.listener(|this, _, _, cx| this.delete_voice_model(cx)),
                    )),
            );
    }
    if let Some(message) = message_line(app, theme) {
        col = col.child(message);
    }
    col.into_any_element()
}

fn backup_body(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let dest = app.system.backup_dest.read(cx).content().trim().to_string();
    let status = feat_backup::status(Path::new(&dest));
    let interval: u64 = app
        .system
        .backup_interval
        .read(cx)
        .content()
        .trim()
        .parse()
        .unwrap_or(0);
    let next = feat_backup::next_due(status.last_unix, interval, feat_backup::now_unix())
        .map(|due| {
            chrono::DateTime::from_timestamp(due as i64, 0)
                .map(|time| {
                    time.with_timezone(&chrono::Local)
                        .format("%Y-%m-%d %H:%M")
                        .to_string()
                })
                .unwrap_or_else(|| due.to_string())
        })
        .unwrap_or_else(|| "scheduling off".to_string());
    let last = status
        .last_path
        .as_ref()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "none yet".to_string());
    let encrypt_label = if app.system.backup_encrypt {
        "Encryption: on (.mvbackup, password never stored)"
    } else {
        "Encryption: off (plain .zip)"
    };
    let mut col = stack::column()
        .gap(px(theme::layout::space_12()))
        .child(text(
            theme,
            "Zip of the whole vault (excluding .mindvault/cache and target/) with a SHA-256 manifest. \
             Retention only deletes old mindvault-backup-* files in the destination — never vault data.",
            true,
        ))
        .child(text(
            theme,
            format!("Last backup: {last} · {} kept · next due: {next}", status.count),
            true,
        ))
        .child(text(theme, "Backup folder", false))
        .child(app.system.backup_dest.clone())
        .child(
            stack::row()
                .gap(px(theme::layout::space_8()))
                .child(gpui::div().flex_1().child(app.system.backup_retention.clone()))
                .child(gpui::div().flex_1().child(app.system.backup_interval.clone())),
        )
        .child(button(
            theme,
            "sys-backup-encrypt",
            encrypt_label,
            false,
            cx.listener(|this, _, _, cx| {
                this.system.backup_encrypt = !this.system.backup_encrypt;
                cx.notify();
            }),
        ));
    if app.system.backup_encrypt {
        col = col.child(app.system.backup_password.clone());
    }
    col = col.child(
        stack::row()
            .gap(px(theme::layout::space_8()))
            .child(button(
                theme,
                "sys-backup-run",
                if app.system.busy {
                    "Working…"
                } else {
                    "Back up now"
                },
                true,
                cx.listener(|this, _, _, cx| this.run_backup_now(cx)),
            ))
            .child(button(
                theme,
                "sys-backup-verify",
                "Verify latest (restore-test)",
                false,
                cx.listener(|this, _, _, cx| this.verify_latest_backup(cx)),
            ))
            .child(button(
                theme,
                "sys-backup-save",
                "Save settings",
                false,
                cx.listener(|this, _, _, cx| this.save_backup_config(cx)),
            )),
    );
    if let Some(message) = message_line(app, theme) {
        col = col.child(message);
    }
    col.into_any_element()
}

pub(crate) fn render_modal(
    app: &NotesApp,
    theme: &Theme,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let Some(modal) = app.system.modal else {
        return gpui::div().into_any_element();
    };
    let (title, body) = match modal {
        SysModal::Capture => ("Global quick capture", capture_body(app, theme, cx)),
        SysModal::Voice => ("Voice to text", voice_body(app, theme, cx)),
        SysModal::Backup => ("Backup health", backup_body(app, theme, cx)),
    };
    let close = crate::modal::close_button(theme, app.painter(), "sys-modal-close", "Close")
        .on_click(cx.listener(|this, _, _, cx| this.close_system_modal(cx)));
    crate::modal::backdrop(theme, "sys-modal-backdrop")
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|this, _, _, cx| this.close_system_modal(cx)),
        )
        .child(
            crate::modal::card(theme)
                .w(px(theme::layout::WIDTH_640))
                .max_h(px(theme::layout::HEIGHT_760))
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(crate::modal::topbar(theme, title, close))
                .child(
                    gpui::div()
                        .id("sys-modal-body")
                        .p(px(theme::layout::space_20()))
                        .overflow_y_scroll()
                        .child(body),
                ),
        )
        .into_any_element()
}

/// Settings → Core plugins page section for the three features.
pub(crate) fn settings_section(
    app: &NotesApp,
    theme: &Theme,
    plugin_id: &str,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    if !app.core_plugin_enabled(plugin_id) {
        return crate::settings::group_section(
            theme,
            match plugin_id {
                "quick-capture" => "Global capture & inbox",
                "voice-to-text" => "Language & model",
                _ => "Backup",
            },
            None,
            None,
            [gpui::div()
                .p(px(theme::layout::space_16()))
                .child(shell::hint(
                    theme,
                    "This feature is off. Turn it on above to use it.",
                ))
                .into_any_element()],
        );
    }
    let body = match plugin_id {
        "quick-capture" => capture_body(app, theme, cx),
        "voice-to-text" => voice_body(app, theme, cx),
        "backup-health" => backup_body(app, theme, cx),
        _ => return gpui::div().into_any_element(),
    };
    crate::settings::group_section(
        theme,
        match plugin_id {
            "quick-capture" => "Global capture & inbox",
            "voice-to-text" => "Language & model",
            _ => "Backup",
        },
        None,
        None,
        [gpui::div()
            .p(px(theme::layout::space_16()))
            .child(body)
            .into_any_element()],
    )
}
