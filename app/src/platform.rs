//! Platform differences that are the app's to own (Wave 12 QA).
//!
//! Everything OS-shaped that used to be open-coded as `$HOME`,
//! `/bin/sh`, a bare program name or a `:` path list lives here, pure
//! over an injected environment lookup so each platform's answer is
//! testable from any host. The audit that produced this module —
//! chrome, menus, dialogs, paths, keybindings per OS — is
//! `context/platform-qa.md`.
//!
//! Deliberate compat choice: on Unix (macOS included) the config
//! directory stays `~/.config/mindvault`, where existing installs
//! already keep `state.json`/`recovery.json`. Moving macOS to
//! `~/Library/Application Support` would orphan that state for a
//! cosmetic gain; Windows has no such legacy, so it gets the
//! conventional `%APPDATA%\MindVault` from the start.

use std::ffi::OsString;
use std::path::PathBuf;

/// The three desktop platforms the app ships for. `Other` (BSD etc.)
/// follows the Unix rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Os {
    Linux,
    MacOs,
    Windows,
    Other,
}

pub(crate) const fn current_os() -> Os {
    if cfg!(target_os = "windows") {
        Os::Windows
    } else if cfg!(target_os = "macos") {
        Os::MacOs
    } else if cfg!(target_os = "linux") {
        Os::Linux
    } else {
        Os::Other
    }
}

fn nonempty(value: Option<OsString>) -> Option<PathBuf> {
    value.filter(|value| !value.is_empty()).map(PathBuf::from)
}

/// Home directory from an environment lookup. Windows GUI processes
/// normally have no `$HOME` at all — `USERPROFILE` (or the
/// `HOMEDRIVE`+`HOMEPATH` pair) is the home there, and reading only
/// `HOME` silently disabled global state, recovery and the CLI's
/// last-vault lookup on Windows.
pub(crate) fn home_dir_from(os: Os, get: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    if let Some(home) = nonempty(get("HOME")) {
        return Some(home);
    }
    if os == Os::Windows {
        if let Some(profile) = nonempty(get("USERPROFILE")) {
            return Some(profile);
        }
        let drive = get("HOMEDRIVE").filter(|value| !value.is_empty())?;
        let path = get("HOMEPATH").filter(|value| !value.is_empty())?;
        let mut home = drive;
        home.push(path);
        return Some(PathBuf::from(home));
    }
    None
}

pub(crate) fn home_dir() -> Option<PathBuf> {
    home_dir_from(current_os(), |name| std::env::var_os(name))
}

/// Per-user config directory: `%APPDATA%\MindVault` on Windows
/// (falling back to `%USERPROFILE%\AppData\Roaming\MindVault` when
/// `APPDATA` is unset), `~/.config/mindvault` elsewhere.
pub(crate) fn config_dir_from(os: Os, get: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    if os == Os::Windows {
        if let Some(appdata) = nonempty(get("APPDATA")) {
            return Some(appdata.join("MindVault"));
        }
        return home_dir_from(os, &get)
            .map(|home| home.join("AppData").join("Roaming").join("MindVault"));
    }
    home_dir_from(os, get).map(|home| home.join(".config").join("mindvault"))
}

pub(crate) fn config_dir() -> Option<PathBuf> {
    config_dir_from(current_os(), |name| std::env::var_os(name))
}

/// File names a program lookup should try, best first. A bare
/// `ffmpeg` never matches `ffmpeg.exe` on Windows, so every
/// PATH probe that joined the bare name (media tools) reported
/// "not installed" there no matter what was installed.
pub(crate) fn exe_candidates(os: Os, name: &str) -> Vec<String> {
    if os == Os::Windows && !name.to_ascii_lowercase().ends_with(".exe") {
        vec![format!("{name}.exe"), name.to_string()]
    } else {
        vec![name.to_string()]
    }
}

/// Separator for PATH-style lists handed to external programs
/// (pandoc `--resource-path`): `;` on Windows, where `:` is the
/// drive-letter colon and joining with it corrupts both paths.
pub(crate) const fn path_list_separator(os: Os) -> &'static str {
    match os {
        Os::Windows => ";",
        Os::Linux | Os::MacOs | Os::Other => ":",
    }
}

/// The shell for the terminal panel. `$SHELL` wins on Unix; Windows
/// has neither `$SHELL` nor `/bin/sh`, so it gets PowerShell (the
/// modern default, present on every supported Windows) — spawning
/// `/bin/sh` there just failed and the panel reported a spawn error.
pub(crate) fn shell_from(os: Os, env_shell: Option<&str>, exists: impl Fn(&str) -> bool) -> String {
    if os == Os::Windows {
        // A user-set SHELL (Git Bash setups export one) still wins.
        if let Some(shell) = env_shell.filter(|shell| !shell.trim().is_empty()) {
            return shell.to_string();
        }
        return "powershell.exe".to_string();
    }
    if let Some(shell) = env_shell.filter(|shell| !shell.trim().is_empty()) {
        return shell.to_string();
    }
    for candidate in ["/bin/bash", "/bin/sh"] {
        if exists(candidate) {
            return candidate.to_string();
        }
    }
    "/bin/sh".to_string()
}

/// ffmpeg capture input formats for the audio recorder, best first,
/// as `(label, format, input)`. PulseAudio/ALSA exist only on
/// Linux; macOS captures through AVFoundation and Windows through
/// DirectShow, so offering pulse/alsa there meant recording could
/// never start. DirectShow device names are machine-specific, so
/// the Windows entry names the common default and the failure
/// message (which lists what was tried) stays honest.
pub(crate) fn recorder_formats(os: Os) -> Vec<(&'static str, &'static str, &'static str)> {
    match os {
        Os::Linux | Os::Other => vec![
            ("ffmpeg (PulseAudio)", "pulse", "default"),
            ("ffmpeg (ALSA)", "alsa", "default"),
        ],
        Os::MacOs => vec![("ffmpeg (AVFoundation)", "avfoundation", ":default")],
        Os::Windows => vec![("ffmpeg (DirectShow)", "dshow", "audio=Microphone")],
    }
}

/// Whether POSIX signals can pause/resume/stop a child process
/// (`kill -STOP/-CONT/-INT`). Windows has no `kill` program and no
/// such signals; callers must fall back (kill + respawn at the
/// recorded offset for playback, kill for recording).
pub(crate) const fn has_posix_signals(os: Os) -> bool {
    !matches!(os, Os::Windows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let pairs: Vec<(String, String)> = pairs
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect();
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| OsString::from(value))
        }
    }

    #[test]
    fn windows_home_without_home_var() {
        // The normal Windows GUI environment: no HOME at all.
        let get = env(&[("USERPROFILE", "C:\\Users\\md")]);
        assert_eq!(
            home_dir_from(Os::Windows, get),
            Some(PathBuf::from("C:\\Users\\md"))
        );
        let get = env(&[("HOMEDRIVE", "C:"), ("HOMEPATH", "\\Users\\md")]);
        assert_eq!(
            home_dir_from(Os::Windows, get),
            Some(PathBuf::from("C:\\Users\\md"))
        );
        // HOME still wins when a Unix-y shell exported one.
        let get = env(&[
            ("HOME", "C:\\msys\\home\\md"),
            ("USERPROFILE", "C:\\Users\\md"),
        ]);
        assert_eq!(
            home_dir_from(Os::Windows, get),
            Some(PathBuf::from("C:\\msys\\home\\md"))
        );
        // Unix never invents a home from USERPROFILE.
        let get = env(&[("USERPROFILE", "C:\\Users\\md")]);
        assert_eq!(home_dir_from(Os::Linux, get), None);
        let get = env(&[("HOME", "")]);
        assert_eq!(home_dir_from(Os::MacOs, get), None);
    }

    #[test]
    fn config_dir_per_platform() {
        let get = env(&[("HOME", "/home/md")]);
        assert_eq!(
            config_dir_from(Os::Linux, get),
            Some(PathBuf::from("/home/md/.config/mindvault"))
        );
        // macOS keeps the legacy ~/.config location (see module docs).
        let get = env(&[("HOME", "/Users/md")]);
        assert_eq!(
            config_dir_from(Os::MacOs, get),
            Some(PathBuf::from("/Users/md/.config/mindvault"))
        );
        let get = env(&[
            ("APPDATA", "C:\\Users\\md\\AppData\\Roaming"),
            ("USERPROFILE", "C:\\Users\\md"),
        ]);
        assert_eq!(
            config_dir_from(Os::Windows, get),
            Some(PathBuf::from("C:\\Users\\md\\AppData\\Roaming").join("MindVault"))
        );
        let get = env(&[("USERPROFILE", "C:\\Users\\md")]);
        assert_eq!(
            config_dir_from(Os::Windows, get),
            Some(
                PathBuf::from("C:\\Users\\md")
                    .join("AppData")
                    .join("Roaming")
                    .join("MindVault")
            )
        );
    }

    #[test]
    fn exe_candidates_and_separator() {
        assert_eq!(
            exe_candidates(Os::Windows, "ffmpeg"),
            ["ffmpeg.exe", "ffmpeg"]
        );
        assert_eq!(exe_candidates(Os::Windows, "ffmpeg.exe"), ["ffmpeg.exe"]);
        assert_eq!(exe_candidates(Os::Linux, "ffmpeg"), ["ffmpeg"]);
        assert_eq!(exe_candidates(Os::MacOs, "pandoc"), ["pandoc"]);
        assert_eq!(path_list_separator(Os::Windows), ";");
        assert_eq!(path_list_separator(Os::Linux), ":");
    }

    #[test]
    fn shell_per_platform() {
        assert_eq!(shell_from(Os::Windows, None, |_| false), "powershell.exe");
        assert_eq!(
            shell_from(Os::Windows, Some("C:\\Git\\bin\\bash.exe"), |_| false),
            "C:\\Git\\bin\\bash.exe"
        );
        assert_eq!(
            shell_from(Os::Linux, Some("/usr/bin/fish"), |_| false),
            "/usr/bin/fish"
        );
        assert_eq!(
            shell_from(Os::MacOs, None, |path| path == "/bin/bash"),
            "/bin/bash"
        );
        assert_eq!(shell_from(Os::Linux, Some("  "), |_| true), "/bin/bash");
        assert_eq!(shell_from(Os::Linux, None, |_| false), "/bin/sh");
    }

    #[test]
    fn recorder_formats_per_platform() {
        let linux = recorder_formats(Os::Linux);
        assert_eq!(linux.len(), 2);
        assert_eq!(linux.first().map(|entry| entry.1), Some("pulse"));
        assert_eq!(
            recorder_formats(Os::MacOs).first().map(|entry| entry.1),
            Some("avfoundation")
        );
        assert_eq!(
            recorder_formats(Os::Windows).first().map(|entry| entry.1),
            Some("dshow")
        );
        assert!(has_posix_signals(Os::Linux));
        assert!(has_posix_signals(Os::MacOs));
        assert!(!has_posix_signals(Os::Windows));
    }
}
