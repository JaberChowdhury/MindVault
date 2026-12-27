//! Single-instance forwarding for the GUI.
//!
//! The first GUI process binds an ephemeral loopback port and
//! publishes `{port, token, pid}` in `instance.json` under the
//! per-user config directory (created with `create_new`, so two
//! processes racing at startup elect exactly one owner; the loser
//! forwards its request and exits). Later GUI launches and
//! `mindvault open` connect to that port, present the token, and
//! hand over one [`OpenRequest`]; the running app queues it and
//! the window poll in `main.rs` activates + routes it. UI-control
//! requests (MCP admin tier) additionally carry a `reply_id`: the
//! IPC thread then holds the connection open until the GUI posts
//! its JSON reply with [`post_reply`] (or a timeout), so the
//! caller learns what actually happened instead of a bare ack.
//!
//! Loopback TCP + a token file is used instead of a Unix socket /
//! named pipe so the same code works on Linux, macOS and Windows
//! with no extra dependency. The token only gates other local
//! processes that cannot read the user's config directory; the
//! state file is owner-only on Unix. A stale state file (owner
//! crashed) is detected by a failed/refused handshake and claimed
//! by renaming it aside — only one contender wins the rename.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// One request handed to the already-running GUI.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum OpenRequest {
    /// Just bring the running window to the front.
    Focus,
    /// Liveness probe (MCP app_status): answered, never activates.
    Ping,
    /// Route a `mindvault://` URI in the running window.
    Uri { uri: String },
    /// Execute an app command by id (MCP admin tier). The GUI runs it
    /// through the same `run_command` dispatch as the palette.
    Command { id: String },
    /// Open a note in the running window (MCP write tier).
    OpenNote {
        /// Absolute vault path the note belongs to; the GUI switches
        /// vaults when it differs from the open one.
        vault: String,
        /// Vault-relative note path.
        path: String,
        new_tab: bool,
        /// `right` / `down` split, when asked.
        split: Option<String>,
        /// `block` / `live-preview` / `source` / `reading`.
        mode: Option<String>,
        heading: Option<String>,
    },
    /// Open a UI surface in the running window (MCP admin tier,
    /// `ui_open`): a sidebar view, modal, settings tab, note /
    /// `.todo` / canvas / base file, graph, … `target` is the
    /// canonical id validated by the MCP layer; `path` is
    /// vault-relative for file targets, `tab` a settings-tab id.
    UiOpen {
        vault: String,
        target: String,
        path: Option<String>,
        tab: Option<String>,
        reply_id: Option<String>,
    },
    /// Apply a theme and/or appearance live (MCP admin tier,
    /// `ui_theme`). `theme` is an exact bundled theme name
    /// (validated by the MCP layer); `appearance` is
    /// `dark` / `light`.
    UiTheme {
        theme: Option<String>,
        appearance: Option<String>,
        reply_id: Option<String>,
    },
    /// Report the running window's UI state (MCP admin tier,
    /// `ui_state`). Never activates the window.
    UiState { reply_id: Option<String> },
    /// Capture the running window to `path` (MCP admin tier,
    /// `ui_screenshot`). The live platform window has no capture
    /// API (see the GUI handler), so this currently always
    /// replies with that honest error; the variant exists so the
    /// answer comes from the GUI that would have to do it.
    UiScreenshot {
        path: String,
        reply_id: Option<String>,
    },
}

impl OpenRequest {
    /// Correlation id for the reply channel, when this request
    /// asked for a GUI reply instead of a bare ack.
    pub fn reply_id(&self) -> Option<&str> {
        match self {
            OpenRequest::UiOpen { reply_id, .. }
            | OpenRequest::UiTheme { reply_id, .. }
            | OpenRequest::UiState { reply_id }
            | OpenRequest::UiScreenshot { reply_id, .. } => reply_id.as_deref(),
            OpenRequest::Focus
            | OpenRequest::Ping
            | OpenRequest::Uri { .. }
            | OpenRequest::Command { .. }
            | OpenRequest::OpenNote { .. } => None,
        }
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct InstanceState {
    port: u16,
    token: String,
    pid: u32,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct WireRequest {
    token: String,
    request: OpenRequest,
    /// How long the IPC thread may hold the connection waiting
    /// for the GUI's reply (only with a `reply_id` on the
    /// request). Absent from older clients.
    #[serde(default)]
    reply_timeout_ms: Option<u64>,
}

static QUEUE: Mutex<VecDeque<OpenRequest>> = Mutex::new(VecDeque::new());

fn queue() -> std::sync::MutexGuard<'static, VecDeque<OpenRequest>> {
    match QUEUE.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// Requests forwarded to this process since the last drain.
pub fn take_requests() -> Vec<OpenRequest> {
    queue().drain(..).collect()
}

/// Pending GUI replies, keyed by `reply_id`: `None` while the
/// IPC thread waits, `Some(json)` once the GUI posts. Entries
/// exist only between a request being queued and its waiter
/// waking, so a late reply (after the timeout) is dropped
/// instead of leaking.
static REPLIES: Mutex<Option<HashMap<String, Option<String>>>> = Mutex::new(None);
static REPLY_READY: Condvar = Condvar::new();

fn replies() -> std::sync::MutexGuard<'static, Option<HashMap<String, Option<String>>>> {
    match REPLIES.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// Post the GUI's JSON reply for a UI-control request. Called by
/// the window handler; a no-op when nobody is waiting any more
/// (the caller already timed out).
pub fn post_reply(reply_id: &str, payload: String) {
    let mut guard = replies();
    if let Some(map) = guard.as_mut()
        && let Some(slot) = map.get_mut(reply_id)
    {
        *slot = Some(payload);
        REPLY_READY.notify_all();
    }
}

/// Register a waiter, run `queue_it`, then block for the reply.
/// Registering first closes the race where the GUI answers
/// before the waiter exists.
fn wait_for_reply(reply_id: &str, timeout: Duration, queue_it: impl FnOnce()) -> Option<String> {
    {
        let mut guard = replies();
        guard
            .get_or_insert_with(HashMap::new)
            .insert(reply_id.to_string(), None);
    }
    queue_it();
    let deadline = std::time::Instant::now() + timeout;
    let mut guard = replies();
    loop {
        // Peek before removing: removing a still-pending slot
        // would make the GUI's post_reply find nobody waiting.
        let ready = guard
            .as_ref()
            .and_then(|map| map.get(reply_id))
            .is_some_and(|slot| slot.is_some());
        if ready && let Some(Some(payload)) = guard.as_mut().and_then(|map| map.remove(reply_id)) {
            return Some(payload);
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            if let Some(map) = guard.as_mut() {
                map.remove(reply_id);
            }
            return None;
        }
        guard = match REPLY_READY.wait_timeout(guard, remaining) {
            Ok((guard, _)) => guard,
            Err(poisoned) => poisoned.into_inner().0,
        };
    }
}

/// The per-user config directory the GUI publishes its instance
/// state in (same directory as the global `state.json`).
pub fn default_config_dir() -> Option<PathBuf> {
    crate::platform::config_dir()
}

fn state_path(config_dir: &Path) -> PathBuf {
    config_dir.join("instance.json")
}

fn read_state(config_dir: &Path) -> Option<InstanceState> {
    let bytes = std::fs::read(state_path(config_dir)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn token() -> String {
    // SplitMix64 over time + pid: unguessable enough for a
    // loopback handoff gated by an owner-only file, without
    // pulling in an RNG crate for one token.
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos() as u64)
        .unwrap_or(0);
    let mut state = nanos ^ (u64::from(std::process::id()) << 32) ^ 0x9E37_79B9_7F4A_7C15;
    let mut out = String::with_capacity(32);
    for _ in 0..2 {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        out.push_str(&format!("{:016x}", z ^ (z >> 31)));
    }
    out
}

/// Try to hand `request` to the running instance named by the
/// state file in `config_dir`. `true` only when the running app
/// acknowledged it; a missing/stale state file is `false`.
/// Is a GUI instance answering on the IPC endpoint? A `Ping`
/// request: acknowledged by the IPC thread, ignored by the window.
pub fn is_running(config_dir: &Path) -> bool {
    forward(config_dir, &OpenRequest::Ping)
}

pub fn forward(config_dir: &Path, request: &OpenRequest) -> bool {
    let Some(state) = read_state(config_dir) else {
        return false;
    };
    forward_to(&state, request)
}

/// Outcome of [`forward_with_reply`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForwardReply {
    /// The GUI handled the request and replied with this JSON
    /// payload (convention: `{"ok": bool, …}`).
    Replied(String),
    /// The running instance acknowledged the request but sent
    /// no reply payload (it does not speak the reply channel):
    /// dispatched, outcome unconfirmed.
    Acked,
    /// No instance answered: not running, stale state file, or
    /// a build too old to parse this request kind (it drops the
    /// connection without acking). The three are indistinguishable
    /// from here and callers must say so.
    Unreachable,
}

/// Like [`forward`], but for requests carrying a `reply_id`:
/// waits up to `timeout` for the GUI's reply payload instead of
/// settling for the bare ack. The server side holds the
/// connection for the same span (capped there), so the socket
/// read timeout gets slack on top.
pub fn forward_with_reply(
    config_dir: &Path,
    request: &OpenRequest,
    timeout: Duration,
) -> ForwardReply {
    let Some(state) = read_state(config_dir) else {
        return ForwardReply::Unreachable;
    };
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], state.port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(750)) else {
        return ForwardReply::Unreachable;
    };
    let _ = stream.set_read_timeout(Some(timeout + Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let Ok(payload) = serde_json::to_string(&WireRequest {
        token: state.token,
        request: request.clone(),
        reply_timeout_ms: Some(timeout.as_millis().min(u128::from(u64::MAX)) as u64),
    }) else {
        return ForwardReply::Unreachable;
    };
    if writeln!(stream, "{payload}").is_err() {
        return ForwardReply::Unreachable;
    }
    let mut line = String::new();
    let mut reader = BufReader::new(&stream);
    match reader.read_line(&mut line) {
        Ok(read) if read > 0 && line.trim() == "ok" => ForwardReply::Acked,
        Ok(read) if read > 0 => ForwardReply::Replied(line.trim().to_string()),
        Ok(_) | Err(_) => ForwardReply::Unreachable,
    }
}

fn forward_to(state: &InstanceState, request: &OpenRequest) -> bool {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], state.port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(750)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let Ok(payload) = serde_json::to_string(&WireRequest {
        token: state.token.clone(),
        request: request.clone(),
        reply_timeout_ms: None,
    }) else {
        return false;
    };
    if writeln!(stream, "{payload}").is_err() {
        return false;
    }
    let mut ack = String::new();
    let mut reader = BufReader::new(&stream);
    matches!(reader.read_line(&mut ack), Ok(read) if read > 0 && ack.trim() == "ok")
}

/// Outcome of a GUI process claiming the single-instance slot.
pub enum Claim {
    /// This process is the running instance; keep the guard alive
    /// for the process lifetime (dropping it removes the state
    /// file when it still names this process).
    Primary(InstanceGuard),
    /// A running instance accepted the request; exit quietly.
    Forwarded,
}

/// RAII owner of `instance.json`.
pub struct InstanceGuard {
    config_dir: PathBuf,
    token: String,
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        if read_state(&self.config_dir).is_some_and(|state| state.token == self.token) {
            let _ = std::fs::remove_file(state_path(&self.config_dir));
        }
    }
}

/// Claim the slot for `config_dir`, forwarding `request` to the
/// current owner when there is one. `Err` only when the slot
/// cannot be claimed or reached at all (the caller then starts
/// anyway — a duplicate window beats no window).
pub fn claim_or_forward(config_dir: &Path, request: &OpenRequest) -> Result<Claim, String> {
    std::fs::create_dir_all(config_dir)
        .map_err(|error| format!("could not create {}: {error}", config_dir.display()))?;
    for _ in 0..8 {
        if forward(config_dir, request) {
            return Ok(Claim::Forwarded);
        }
        match try_claim(config_dir) {
            Ok(guard) => return Ok(Claim::Primary(guard)),
            Err(ClaimError::Taken) => {
                // Another process won the create_new race but may
                // not be accepting yet; give it a moment, then
                // forward on the next loop iteration.
                std::thread::sleep(Duration::from_millis(120));
            }
            Err(ClaimError::Stale) => {
                // State file names a dead owner: rename it aside
                // (one contender wins) and retry the claim.
                let aside = config_dir.join(format!(
                    "instance.json.stale-{}-{}",
                    std::process::id(),
                    token()
                ));
                if std::fs::rename(state_path(config_dir), &aside).is_ok() {
                    let _ = std::fs::remove_file(&aside);
                } else {
                    std::thread::sleep(Duration::from_millis(120));
                }
            }
            Err(ClaimError::Io(message)) => return Err(message),
        }
    }
    Err("could not claim or reach the running MindVault instance".to_string())
}

enum ClaimError {
    Taken,
    Stale,
    Io(String),
}

fn try_claim(config_dir: &Path) -> Result<InstanceGuard, ClaimError> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .map_err(|error| ClaimError::Io(format!("could not bind loopback port: {error}")))?;
    let port = listener
        .local_addr()
        .map(|addr| addr.port())
        .map_err(|error| ClaimError::Io(format!("could not read loopback port: {error}")))?;
    let state = InstanceState {
        port,
        token: token(),
        pid: std::process::id(),
    };
    let path = state_path(config_dir);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = match options.open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            // A state file exists but `forward` just failed: it is
            // either a winner still starting (Taken — the caller
            // retries forwarding) or a dead owner's leftover
            // (Stale). A live owner answers the handshake, so a
            // second failed probe means stale; the rename-aside
            // in the caller is still race-safe if we guessed
            // wrong about a slow starter, because that starter
            // already holds its listener and the next claim's
            // state file simply replaces the routing target.
            return Err(if forward(config_dir, &OpenRequest::Focus) {
                ClaimError::Taken
            } else {
                ClaimError::Stale
            });
        }
        Err(error) => {
            return Err(ClaimError::Io(format!(
                "could not write {}: {error}",
                path.display()
            )));
        }
    };
    let payload = serde_json::to_string(&state)
        .map_err(|error| ClaimError::Io(format!("could not encode instance state: {error}")))?;
    if let Err(error) = writeln!(file, "{payload}") {
        let _ = std::fs::remove_file(&path);
        return Err(ClaimError::Io(format!(
            "could not write {}: {error}",
            path.display()
        )));
    }
    drop(file);
    let expected = state.token.clone();
    std::thread::Builder::new()
        .name("mindvault-single-instance".to_string())
        .spawn(move || serve(listener, expected))
        .map_err(|error| ClaimError::Io(format!("could not start instance server: {error}")))?;
    Ok(InstanceGuard {
        config_dir: config_dir.to_path_buf(),
        token: state.token,
    })
}

fn serve(listener: TcpListener, expected_token: String) {
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        // One thread per connection: a UI-control request holds
        // its connection open waiting for the GUI reply, and
        // that must not block pings / focus forwards meanwhile.
        let expected_token = expected_token.clone();
        let _ = std::thread::Builder::new()
            .name("mindvault-single-instance-conn".to_string())
            .spawn(move || handle(stream, &expected_token));
    }
}

fn handle(stream: TcpStream, expected_token: &str) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let mut line = String::new();
    // One JSON line, capped: a URI is never anywhere near 64 KiB.
    let read = BufReader::new(&stream).take(64 * 1024).read_line(&mut line);
    let Ok(wire) = serde_json::from_str::<WireRequest>(line.trim()) else {
        return;
    };
    if read.is_err() || wire.token != expected_token {
        return;
    }
    let mut writer = &stream;
    match wire.request.reply_id().map(str::to_string) {
        Some(reply_id) => {
            // Hold the connection until the window handler posts
            // its reply (the window polls the queue every
            // ~200 ms), capped so a wedged GUI cannot pin this
            // thread — or the caller — forever. The read timeout
            // set above only guards the request line; clear it
            // for the wait (the write below is one small line).
            let _ = stream.set_read_timeout(None);
            let timeout =
                Duration::from_millis(wire.reply_timeout_ms.unwrap_or(8_000).clamp(100, 30_000));
            let request = wire.request;
            let reply = wait_for_reply(&reply_id, timeout, || queue().push_back(request));
            let payload = reply.unwrap_or_else(|| {
                serde_json::json!({
                    "ok": false,
                    "error": "timed out waiting for the MindVault GUI to                               handle the UI request; it may still apply",
                    "timeout": true,
                })
                .to_string()
            });
            let _ = writeln!(writer, "{payload}");
        }
        None => {
            queue().push_back(wire.request);
            let _ = writeln!(writer, "ok");
        }
    }
    let _ = stream.shutdown(Shutdown::Both);
}

/// Wait until no live instance answers (used by the update
/// restart: the new binary starts while the old one is quitting,
/// and must not forward its focus request to the dying process).
/// Returns `true` when the slot is free or stale.
pub fn wait_until_free(config_dir: &Path, timeout: Duration) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if !forward(config_dir, &OpenRequest::Focus) {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// The request queue is process-global, so these tests must
    /// not run concurrently or they drain each other's requests.
    fn serial() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: Mutex<()> = Mutex::new(());
        match LOCK.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    fn temp_config(label: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "mindvault-instance-test-{label}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn second_claim_forwards_to_first() {
        let _serial = serial();
        let config = temp_config("forward");
        let _ = take_requests();
        let guard = match claim_or_forward(&config, &OpenRequest::Focus).unwrap() {
            Claim::Primary(guard) => guard,
            Claim::Forwarded => panic!("first claim must be primary"),
        };
        let request = OpenRequest::Uri {
            uri: "mindvault://open?vault=V&file=Plan".to_string(),
        };
        assert!(matches!(
            claim_or_forward(&config, &request).unwrap(),
            Claim::Forwarded
        ));
        assert_eq!(take_requests(), vec![request]);
        // A wrong token is refused, never queued.
        let mut state = read_state(&config).unwrap();
        state.token = "wrong".to_string();
        assert!(!forward_to(&state, &OpenRequest::Focus));
        assert!(take_requests().is_empty());
        drop(guard);
        assert!(!state_path(&config).exists());
        let _ = std::fs::remove_dir_all(&config);
    }

    #[test]
    fn stale_state_is_claimed() {
        let _serial = serial();
        let config = temp_config("stale");
        // A dead owner's state: port 1 refuses the handshake.
        std::fs::write(
            state_path(&config),
            serde_json::json!({ "port": 1, "token": "dead", "pid": 999999 }).to_string(),
        )
        .unwrap();
        assert!(!forward(&config, &OpenRequest::Focus));
        let guard = match claim_or_forward(&config, &OpenRequest::Focus).unwrap() {
            Claim::Primary(guard) => guard,
            Claim::Forwarded => panic!("stale state must be claimed, not forwarded"),
        };
        assert!(forward(&config, &OpenRequest::Focus));
        let _ = take_requests();
        drop(guard);
        let _ = std::fs::remove_dir_all(&config);
    }
    #[test]
    fn ui_request_reply_round_trip_and_timeout() {
        let _serial = serial();
        let config = temp_config("ui-reply");
        let _ = take_requests();
        let guard = match claim_or_forward(&config, &OpenRequest::Focus).unwrap() {
            Claim::Primary(guard) => guard,
            Claim::Forwarded => panic!("first claim must be primary"),
        };
        // The GUI side: drain the queue and post the reply, like
        // the window handler does.
        let gui = std::thread::spawn(|| {
            for _ in 0..200 {
                for request in take_requests() {
                    if let Some(id) = request.reply_id() {
                        post_reply(id, r#"{"ok":true,"theme_name":"Coral Dark"}"#.to_string());
                        return;
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("UI request never queued");
        });
        let outcome = forward_with_reply(
            &config,
            &OpenRequest::UiState {
                reply_id: Some("test-1".to_string()),
            },
            Duration::from_secs(5),
        );
        gui.join().unwrap();
        assert_eq!(
            outcome,
            ForwardReply::Replied(r#"{"ok":true,"theme_name":"Coral Dark"}"#.to_string())
        );
        // No reply_id: bare ack, exactly like the old protocol.
        assert_eq!(
            forward_with_reply(
                &config,
                &OpenRequest::UiState { reply_id: None },
                Duration::from_secs(5),
            ),
            ForwardReply::Acked
        );
        let _ = take_requests();
        // Nobody posts: the server answers with a timeout payload
        // instead of hanging or dropping the connection.
        let outcome = forward_with_reply(
            &config,
            &OpenRequest::UiScreenshot {
                path: "/tmp/shot.png".to_string(),
                reply_id: Some("test-2".to_string()),
            },
            Duration::from_millis(200),
        );
        let ForwardReply::Replied(payload) = outcome else {
            panic!("timeout must still reply, got {outcome:?}");
        };
        let payload: serde_json::Value = serde_json::from_str(&payload).unwrap();
        assert_eq!(payload["ok"], false);
        assert_eq!(payload["timeout"], true);
        // A late reply after the timeout is dropped, not leaked
        // into the next request with a fresh id.
        post_reply("test-2", r#"{"ok":true}"#.to_string());
        let _ = take_requests();
        drop(guard);
        // Nothing listening any more.
        assert_eq!(
            forward_with_reply(
                &config,
                &OpenRequest::UiState {
                    reply_id: Some("test-3".to_string()),
                },
                Duration::from_millis(200),
            ),
            ForwardReply::Unreachable
        );
        let _ = std::fs::remove_dir_all(&config);
    }
}
