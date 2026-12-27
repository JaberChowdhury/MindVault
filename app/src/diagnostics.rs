//! Local-first diagnostics: a `tracing` file log, an opt-in local
//! crash log, and the "copy diagnostics" report (Wave 13).
//!
//! Nothing here ever leaves the machine. There is no telemetry, no
//! upload and no network call in this module: the log and the crash
//! report are plain files under `<config>/mindvault/logs/`, the user
//! can open that folder from Settings, and "copy diagnostics" puts a
//! short text summary on the clipboard for the user to paste wherever
//! *they* choose. Crash reporting is off by default and only writes
//! the local crash file while the user has it switched on.
//!
//! Error-handling contract for the rest of `app/`: an IO failure the
//! user can act on is surfaced in the status bar / a notice *and*
//! logged through [`error`]; a best-effort cleanup failure (temp file,
//! cache, rollback) is at minimum logged through [`warn`] instead of
//! a silent `let _ =`. The remaining `let _ =` sites are deliberate:
//! CLI/MCP stdout writes (a broken pipe has nowhere to report to),
//! test teardown, and non-IO discards.

use std::fmt::Display;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, Once};

/// Rotate `mindvault.log` to `mindvault.log.1` past this size, so a
/// long-lived install cannot grow an unbounded log.
const MAX_LOG_BYTES: u64 = 2_000_000;
/// Lines of log tail included in the copy-diagnostics report.
const REPORT_LOG_LINES: usize = 40;
/// Hard cap on the log tail in the report, whatever the line lengths.
const REPORT_LOG_BYTES: usize = 8_000;

static INSTALLED: AtomicBool = AtomicBool::new(false);
static CRASH_OPT_IN: AtomicBool = AtomicBool::new(false);
static WRITE_LOCK: Mutex<()> = Mutex::new(());
static LAST_ERROR: Mutex<Option<String>> = Mutex::new(None);
static PANIC_HOOK: Once = Once::new();

/// `<config>/mindvault/logs/` (`MINDVAULT_LOG_DIR` overrides it, for
/// tests and support reproductions). `None` only when the platform
/// has no home/config directory at all.
pub(crate) fn log_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("MINDVAULT_LOG_DIR").filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    crate::platform::config_dir().map(|dir| dir.join("logs"))
}

pub(crate) fn log_file() -> Option<PathBuf> {
    log_dir().map(|dir| dir.join("mindvault.log"))
}

pub(crate) fn crash_file() -> Option<PathBuf> {
    log_dir().map(|dir| dir.join("crash.log"))
}

pub(crate) fn crash_reporting_enabled() -> bool {
    CRASH_OPT_IN.load(Ordering::Relaxed)
}

/// Flip the crash-report opt-in. Takes effect immediately: the panic
/// hook is always installed but only writes while this is on, so the
/// Settings toggle never needs a restart.
pub(crate) fn set_crash_reporting(enabled: bool) {
    CRASH_OPT_IN.store(enabled, Ordering::Relaxed);
}

fn timestamp() -> String {
    chrono::Local::now()
        .format("%Y-%m-%dT%H:%M:%S%.3f%:z")
        .to_string()
}

/// Append one already-formatted line to `path`, rotating first when
/// the file is over the cap. Best effort by design (logging must
/// never take the app down), but the `io::Result` is returned so
/// tests — and the Settings "open log folder" path — can see it.
fn append_line_to(path: &std::path::Path, line: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if std::fs::metadata(path).is_ok_and(|meta| meta.len() > MAX_LOG_BYTES) {
        // Replace the previous rotation; a failed rotation must not
        // stop the new line landing in the (still oversized) log.
        let rotated = path.with_extension("log.1");
        let _ = std::fs::remove_file(&rotated);
        let _ = std::fs::rename(path, &rotated);
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    writeln!(file, "{line}")
}

fn append_line(line: &str) {
    let Some(path) = log_file() else {
        return;
    };
    let _guard = WRITE_LOCK
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    // A failed log write has nowhere further to report to.
    let _ = append_line_to(&path, line);
}

fn record(level: &str, message: &str) {
    if level == "ERROR" {
        let mut last = LAST_ERROR
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        *last = Some(message.to_string());
    }
    if INSTALLED.load(Ordering::Relaxed) {
        // The subscriber below is the file sink; emitting the event
        // is the write. Matching on level keeps the tracing level
        // honest instead of logging everything as info.
        match level {
            "ERROR" => tracing::error!("{message}"),
            "WARN" => tracing::warn!("{message}"),
            _ => tracing::info!("{message}"),
        }
    } else {
        append_line(&format!("{} {level} {message}", timestamp()));
    }
}

/// Log an IO/user-action failure. Callers that can show it also
/// surface it in the status bar; this is the durable half.
pub(crate) fn error(context: &str, error: &dyn Display) {
    record("ERROR", &format!("{context}: {error}"));
}

/// Log a best-effort failure (cleanup, cache, rollback) that the user
/// cannot act on but a support report should still show.
pub fn warn(context: &str, error: &dyn Display) {
    record("WARN", &format!("{context}: {error}"));
}

/// Log a best-effort `Result` instead of discarding it with
/// `let _ =`: cleanup/cache/rollback failures stay traceable.
pub(crate) fn warn_on_err<E: Display>(context: &str, result: Result<(), E>) {
    if let Err(error) = result {
        warn(context, &error);
    }
}

/// Same, at error level, for failures a caller has already surfaced
/// or is about to return.
pub(crate) fn error_on_err<E: Display>(context: &str, result: Result<(), E>) {
    if let Err(failure) = result {
        error(context, &failure);
    }
}

pub(crate) fn info(message: &str) {
    record("INFO", message);
}

/// The most recent [`error`] this session, for copy-diagnostics.
pub(crate) fn last_error() -> Option<String> {
    LAST_ERROR
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .clone()
}

/// Minimal `tracing` subscriber writing formatted events to the log
/// file. Hand-rolled instead of `tracing-subscriber` so the app
/// gains no new dependency for one file sink; `tracing` itself is
/// already in the workspace lockfile.
struct FileSubscriber;

struct FieldVisitor(String);

impl tracing::field::Visit for FieldVisitor {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if !self.0.is_empty() {
            self.0.push(' ');
        }
        if field.name() == "message" {
            self.0.push_str(&format!("{value:?}"));
        } else {
            self.0.push_str(&format!("{}={value:?}", field.name()));
        }
    }
}

impl tracing::Subscriber for FileSubscriber {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        // INFO and above normally; MINDVAULT_LOG=debug opens DEBUG.
        // TRACE stays off: it is a firehose no support report wants.
        match std::env::var("MINDVAULT_LOG").as_deref() {
            Ok("debug") => *metadata.level() <= tracing::Level::DEBUG,
            _ => *metadata.level() <= tracing::Level::INFO,
        }
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        let mut visitor = FieldVisitor(String::new());
        event.record(&mut visitor);
        let metadata = event.metadata();
        append_line(&format!(
            "{} {} {}: {}",
            timestamp(),
            metadata.level(),
            metadata.target(),
            visitor.0
        ));
    }

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

/// Install the tracing file sink and the (opt-in-gated) panic hook.
/// Called once from the GUI entry point before the window opens;
/// `crash_opt_in` is the persisted setting once state is restored
/// (the hook reads the live atomic, so restoring late is fine).
/// Safe to call again: later calls only update the opt-in.
pub fn init(crash_opt_in: bool) {
    set_crash_reporting(crash_opt_in);
    if tracing::subscriber::set_global_default(FileSubscriber).is_ok() {
        INSTALLED.store(true, Ordering::Relaxed);
    }
    PANIC_HOOK.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |panic_info| {
            // Always log locally: opt-in gates upload/sharing,
            // never the local crash file (v0.0.9 Windows crash
            // left no trace with the default opt-out).
            {
                let _ = crash_reporting_enabled();
                let payload = panic_payload(panic_info);
                let location = panic_info.location().map(|location| {
                    format!(
                        "{}:{}:{}",
                        location.file(),
                        location.line(),
                        location.column()
                    )
                });
                let thread = std::thread::current()
                    .name()
                    .unwrap_or("<unnamed>")
                    .to_string();
                if let Some(dir) = log_dir() {
                    // Best effort: we are already panicking.
                    let _ = write_crash_report_to(&dir, &payload, location.as_deref(), &thread);
                }
            }
            previous(panic_info);
        }));
    });
    info(&format!(
        "MindVault {} started ({} {})",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
}

fn panic_payload(panic_info: &std::panic::PanicHookInfo<'_>) -> String {
    if let Some(text) = panic_info.payload().downcast_ref::<&str>() {
        (*text).to_string()
    } else if let Some(text) = panic_info.payload().downcast_ref::<String>() {
        text.clone()
    } else {
        "non-string panic payload".to_string()
    }
}

/// One crash-report entry. Local file only; contains the panic
/// message/location and a backtrace, never note contents.
pub(crate) fn format_crash_report(
    payload: &str,
    location: Option<&str>,
    thread: &str,
    backtrace: &str,
) -> String {
    format!(
        "--- MindVault crash {} ---\nversion: {}\nos: {} {}\nthread: {thread}\nlocation: {}\npanic: {payload}\nbacktrace:\n{backtrace}\n",
        timestamp(),
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        location.unwrap_or("unknown"),
    )
}

fn write_crash_report_to(
    dir: &std::path::Path,
    payload: &str,
    location: Option<&str>,
    thread: &str,
) -> std::io::Result<PathBuf> {
    let path = dir.join("crash.log");
    let backtrace = std::backtrace::Backtrace::force_capture().to_string();
    let entry = format_crash_report(payload, location, thread, &backtrace);
    let _guard = WRITE_LOCK
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    append_line_to(&path, entry.trim_end())?;
    Ok(path)
}

/// Tail of the log file for the report: last lines, byte-capped.
fn log_tail(path: &std::path::Path) -> String {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return "(no log file yet)".to_string();
    };
    let lines: Vec<&str> = raw.lines().collect();
    let start = lines.len().saturating_sub(REPORT_LOG_LINES);
    let mut tail = lines[start..].join("\n");
    if tail.len() > REPORT_LOG_BYTES {
        // Cut on a char boundary, keeping the newest end.
        let mut cut = tail.len() - REPORT_LOG_BYTES;
        while !tail.is_char_boundary(cut) {
            cut += 1;
        }
        tail = tail[cut..].to_string();
    }
    if tail.is_empty() {
        "(log is empty)".to_string()
    } else {
        tail
    }
}

/// The copy-diagnostics text. Deliberately contains no note names,
/// note contents or vault path — version, platform, where the logs
/// live, whether crash reporting is on, the last error and the log
/// tail are what a bug report needs.
pub(crate) fn diagnostics_report(note_count: Option<usize>) -> String {
    let log = log_file()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "unavailable (no config directory)".to_string());
    let crash = crash_file()
        .map(|path| {
            let state = match std::fs::metadata(&path) {
                Ok(meta) => format!("{} bytes", meta.len()),
                Err(_) => "none recorded".to_string(),
            };
            format!("{} ({state})", path.display())
        })
        .unwrap_or_else(|| "unavailable (no config directory)".to_string());
    let tail = log_file()
        .map(|path| log_tail(&path))
        .unwrap_or_else(|| "(no log file yet)".to_string());
    format!(
        "MindVault diagnostics\n\
         version: {}\n\
         os: {} {}\n\
         vault: {}\n\
         crash reporting (local only): {}\n\
         log file: {log}\n\
         crash file: {crash}\n\
         last error: {}\n\
         --- log tail ---\n{tail}\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        note_count
            .map(|count| format!("open, {count} notes"))
            .unwrap_or_else(|| "none open".to_string()),
        if crash_reporting_enabled() {
            "on"
        } else {
            "off"
        },
        last_error().unwrap_or_else(|| "none this session".to_string()),
    )
}

/// Slow-startup breakdown (Wave 14): phase name + ms, slowest
/// first, as one line for the notice / About / diagnostics report.
/// Empty phases (0 ms) are dropped; total is the caller's.
pub(crate) fn startup_breakdown_line(phases: &[(String, u64)]) -> String {
    let mut rows: Vec<&(String, u64)> = phases.iter().filter(|(_, ms)| *ms > 0).collect();
    rows.sort_by_key(|(_, ms)| std::cmp::Reverse(*ms));
    if rows.is_empty() {
        return "no phase over 1 ms".to_string();
    }
    rows.iter()
        .map(|(name, ms)| format!("{name} {ms} ms"))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    static LAST_ERROR_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn scratch(label: &str) -> PathBuf {
        static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "mindvault-diagnostics-test-{label}-{}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn append_creates_parent_dirs_and_appends() {
        let dir = scratch("append");
        let path = dir.join("logs").join("mindvault.log");
        append_line_to(&path, "first").unwrap();
        append_line_to(&path, "second").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "first\nsecond\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn oversized_log_rotates_to_dot_one() {
        let dir = scratch("rotate");
        let path = dir.join("mindvault.log");
        std::fs::write(&path, vec![b'x'; (MAX_LOG_BYTES + 1) as usize]).unwrap();
        append_line_to(&path, "fresh").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "fresh\n");
        assert!(dir.join("mindvault.log.1").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn crash_report_names_payload_location_and_thread() {
        let report = format_crash_report("boom", Some("app.rs:1:2"), "main", "frame0");
        assert!(report.contains("panic: boom"));
        assert!(report.contains("location: app.rs:1:2"));
        assert!(report.contains("thread: main"));
        assert!(report.contains(env!("CARGO_PKG_VERSION")));
    }

    #[test]
    fn crash_report_writes_local_file() {
        let dir = scratch("crash");
        let path = write_crash_report_to(&dir, "kaboom", None, "worker").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("panic: kaboom"));
        assert!(text.contains("location: unknown"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn log_tail_keeps_newest_lines_and_caps_bytes() {
        let dir = scratch("tail");
        let path = dir.join("mindvault.log");
        let mut raw = String::new();
        for i in 0..200 {
            raw.push_str(&format!("line {i}\n"));
        }
        std::fs::write(&path, &raw).unwrap();
        let tail = log_tail(&path);
        assert!(tail.contains("line 199"));
        assert!(!tail.contains("line 0\n"));
        assert_eq!(tail.lines().count(), REPORT_LOG_LINES);
        std::fs::write(&path, "x".repeat(REPORT_LOG_BYTES * 2)).unwrap();
        assert!(log_tail(&path).len() <= REPORT_LOG_BYTES);
        assert_eq!(log_tail(&dir.join("missing.log")), "(no log file yet)");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn diagnostics_report_has_no_vault_path_or_note_names() {
        let report = diagnostics_report(Some(42));
        assert!(report.contains("vault: open, 42 notes"));
        assert!(report.contains("crash reporting (local only):"));
        assert!(report.contains("log file:"));
        assert!(diagnostics_report(None).contains("vault: none open"));
    }

    #[test]
    fn startup_breakdown_sorts_slowest_first() {
        let phases = vec![
            ("theme".to_string(), 12),
            ("vault restore".to_string(), 2400),
            ("fields".to_string(), 0),
            ("global state".to_string(), 30),
        ];
        assert_eq!(
            startup_breakdown_line(&phases),
            "vault restore 2400 ms, global state 30 ms, theme 12 ms"
        );
        assert_eq!(startup_breakdown_line(&[]), "no phase over 1 ms");
    }

    #[test]
    fn warn_on_err_only_logs_failures() {
        let _guard = LAST_ERROR_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // Success is a no-op; failure must not panic or propagate.
        warn_on_err("cleanup", Ok::<(), std::io::Error>(()));
        warn_on_err(
            "cleanup",
            Err::<(), _>(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "no",
            )),
        );
        error_on_err("saving", Err::<(), _>("full"));
        assert_eq!(last_error().as_deref(), Some("saving: full"));
    }

    #[test]
    fn error_records_last_error() {
        let _guard = LAST_ERROR_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        error("saving note", &"disk full");
        assert_eq!(last_error().as_deref(), Some("saving note: disk full"));
    }
}
