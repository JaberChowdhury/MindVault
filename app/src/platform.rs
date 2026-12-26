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

// ---- system accent colour (Wave 14) ---------------------------------------
//
// GPUI/Bezel exposes no system-accent API, so read each OS's own
// store. Parsers are pure over the file/command text; `system_accent`
// is the thin impure shell. Returns `#rrggbb`.

/// KDE: `AccentColor=61,174,233` under `[General]` in kdeglobals.
pub(crate) fn parse_kde_accent(text: &str) -> Option<String> {
    for line in text.lines() {
        if let Some(value) = line.trim().strip_prefix("AccentColor=") {
            let parts: Vec<u8> = value
                .split(',')
                .filter_map(|part| part.trim().parse().ok())
                .collect();
            if let [r, g, b] = parts[..] {
                return Some(format!("#{r:02x}{g:02x}{b:02x}"));
            }
        }
    }
    None
}

/// GNOME 47+ accent names (`gsettings get
/// org.gnome.desktop.interface accent-color` → `'blue'`).
pub(crate) fn parse_gnome_accent(text: &str) -> Option<String> {
    let name = text.trim().trim_matches('\'');
    let hex = match name {
        "blue" => "#3584e4",
        "teal" => "#2190a4",
        "green" => "#3a944a",
        "yellow" => "#c88800",
        "orange" => "#ed5b00",
        "red" => "#e62d42",
        "pink" => "#d56199",
        "purple" => "#9141ac",
        "slate" => "#6f8396",
        _ => return None,
    };
    Some(hex.to_string())
}

/// macOS `defaults read -g AppleAccentColor`: -1 graphite, 0 red,
/// 1 orange, 2 yellow, 3 green, 4 blue, 5 purple, 6 pink. Absent
/// key = multicolour/blue default.
pub(crate) fn parse_macos_accent(text: &str) -> Option<String> {
    let hex = match text.trim().parse::<i32>().ok()? {
        -1 => "#8c8c8c",
        0 => "#ff5257",
        1 => "#f7821b",
        2 => "#ffc600",
        3 => "#62ba46",
        4 => "#007aff",
        5 => "#a550a7",
        6 => "#f74f9e",
        _ => return None,
    };
    Some(hex.to_string())
}

/// Windows `reg query HKCU\...\DWM /v AccentColor`: DWORD ABGR
/// (`0xffd77800` → blue-ish #0078d7).
pub(crate) fn parse_windows_accent(text: &str) -> Option<String> {
    let token = text.split_whitespace().find(|t| t.starts_with("0x"))?;
    let value = u32::from_str_radix(token.trim_start_matches("0x"), 16).ok()?;
    let (r, g, b) = (value & 0xff, (value >> 8) & 0xff, (value >> 16) & 0xff);
    Some(format!("#{r:02x}{g:02x}{b:02x}"))
}

/// A subprocess that never flashes a console window on Windows.
///
/// The GUI binary is `windows_subsystem = "windows"`, so it owns no
/// console; every console child (`reg`, `git`, `curl`, `tar`, …)
/// spawned without `CREATE_NO_WINDOW` allocates a fresh console and
/// flickers a Command Prompt on screen (issue #10: Settings →
/// Appearance re-read the system accent on every frame, so `reg
/// query` flickered repeatedly). Every spawn in the app goes
/// through here; the terminal panel's PTY is the one deliberate
/// exception, and it does not use `std::process::Command`.
pub(crate) fn hidden_command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    #[allow(unused_mut)]
    let mut command = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        // CREATE_NO_WINDOW
        command.creation_flags(0x0800_0000);
    }
    command
}

fn run_capture(program: &str, args: &[&str]) -> Option<String> {
    let output = hidden_command(program).args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The OS accent colour as `#rrggbb`, when the platform exposes one.
///
/// Cached for [`ACCENT_TTL`]: callers include the Settings →
/// Appearance render path and theme application, which run per
/// frame, and detection spawns `reg`/`gsettings`/`defaults` —
/// uncached, that was a subprocess (and on Windows a flickering
/// console) every frame, issue #10. The TTL still picks up an OS
/// accent change within half a minute without a restart.
pub(crate) fn system_accent() -> Option<String> {
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};
    const ACCENT_TTL: Duration = Duration::from_secs(30);
    static CACHE: OnceLock<Mutex<Option<(Instant, Option<String>)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock()
        && let Some((at, accent)) = &*guard
        && at.elapsed() < ACCENT_TTL
    {
        return accent.clone();
    }
    let accent = detect_system_accent();
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((Instant::now(), accent.clone()));
    }
    accent
}

/// Linux: KDE kdeglobals, else GNOME gsettings. Never blocks long:
/// local file / two quick local commands.
fn detect_system_accent() -> Option<String> {
    match current_os() {
        Os::Linux | Os::Other => {
            if let Some(home) = home_dir() {
                let kde = home.join(".config/kdeglobals");
                if let Ok(text) = std::fs::read_to_string(kde)
                    && let Some(accent) = parse_kde_accent(&text)
                {
                    return Some(accent);
                }
            }
            run_capture(
                "gsettings",
                &["get", "org.gnome.desktop.interface", "accent-color"],
            )
            .and_then(|text| parse_gnome_accent(&text))
        }
        Os::MacOs => run_capture("defaults", &["read", "-g", "AppleAccentColor"])
            .and_then(|text| parse_macos_accent(&text))
            .or_else(|| Some("#007aff".to_string())),
        Os::Windows => run_capture(
            "reg",
            &[
                "query",
                r"HKCU\Software\Microsoft\Windows\DWM",
                "/v",
                "AccentColor",
            ],
        )
        .and_then(|text| parse_windows_accent(&text)),
    }
}

// ---- custom app icon (Wave 14) --------------------------------------------
//
// GPUI has no runtime window/taskbar icon API on any platform, and
// macOS/Windows take the icon from the app bundle/exe resources.
// What *is* possible: on Linux a user `.desktop` entry overrides the
// launcher/taskbar icon. Pure builder + thin writer; the settings
// row says exactly this instead of pretending.

pub(crate) fn desktop_entry(exec: &str, icon: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=MindVault\nExec={exec}\nIcon={icon}\nTerminal=false\nCategories=Office;TextEditor;\n"
    )
}

/// Write/remove `~/.local/share/applications/mindvault.desktop`.
/// `icon: None` removes the override (back to the packaged icon).
pub(crate) fn apply_custom_icon(icon: Option<&str>) -> Result<(), String> {
    if current_os() != Os::Linux {
        return Err(
            "Custom icon applies on Linux (desktop entry); macOS/Windows use the bundle icon"
                .to_string(),
        );
    }
    let home = home_dir().ok_or("no home directory")?;
    let dir = home.join(".local/share/applications");
    let file = dir.join("mindvault.desktop");
    match icon {
        None => match std::fs::remove_file(&file) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err.to_string()),
        },
        Some(icon) => {
            std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
            let exec = std::env::current_exe()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|_| "mindvault".to_string());
            std::fs::write(&file, desktop_entry(&exec, icon)).map_err(|err| err.to_string())
        }
    }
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
    fn system_accent_parsers() {
        assert_eq!(
            parse_kde_accent("[General]\nAccentColor=61,174,233\n").as_deref(),
            Some("#3daee9")
        );
        assert_eq!(parse_kde_accent("[General]\n"), None);
        assert_eq!(parse_gnome_accent("'purple'\n").as_deref(), Some("#9141ac"));
        assert_eq!(parse_gnome_accent("'bogus'"), None);
        assert_eq!(parse_macos_accent("4\n").as_deref(), Some("#007aff"));
        assert_eq!(parse_macos_accent("-1").as_deref(), Some("#8c8c8c"));
        assert_eq!(parse_macos_accent("nope"), None);
        assert_eq!(
            parse_windows_accent("    AccentColor    REG_DWORD    0xffd77800").as_deref(),
            Some("#0078d7")
        );
        assert_eq!(parse_windows_accent("ERROR"), None);
    }

    #[test]
    fn desktop_entry_carries_icon() {
        let entry = desktop_entry("/usr/bin/mindvault", "/home/md/icon.png");
        assert!(entry.contains("Icon=/home/md/icon.png"));
        assert!(entry.contains("Exec=/usr/bin/mindvault"));
        assert!(entry.starts_with("[Desktop Entry]"));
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
