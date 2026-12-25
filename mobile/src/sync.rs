//! LAN sync wiring for mobile: settings state, background threads, and the
//! adaptation layer over the `vault-sync` crate.
//!
//! Shape: [`SyncController`] owns the persisted config plus UI-facing state
//! (presence, discovered peers, progress, last summary). Every network
//! operation runs on a spawned thread and reports back over an mpsc channel;
//! the app drains it in `render` (plus a 500 ms tick so live remote edits
//! reload without waiting for a touch). Nothing here blocks the UI thread,
//! and nothing unwraps: failures land in the status line / snackbar.
//!
//! Threads, when enabled + paired:
//! - client: reconnect loop around `connect_and_sync` (catch-up, then live
//!   push on the same connection), 5 s backoff while the peer is away;
//! - server: TCP listener + UDP announce so the desktop can also connect
//!   to the phone; token auth only (phone-initiated pairing is primary, so
//!   the listener starts once a pairing token exists).
//!
//! The bottom `adapter` module is the only place that names `vault-sync`
//! types, so crate API drift is a one-module fix.

use std::io::Write;
use std::net::{IpAddr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

pub const DEFAULT_DEVICE_NAME: &str = "MindVault mobile";

/// TCP port the desktop listens on; also the port this phone serves on.
pub fn default_port() -> u16 {
    adapter::DEFAULT_TCP_PORT
}

// ── persisted config ─────────────────────────────────────────────────────────

/// `<vault>/.mindvault/mobile-sync.json`. Hand-rolled JSON (flat object,
/// string/bool values only) so mobile needs no serde dependency of its own;
/// the token lives in the app-private vault, same trust boundary as notes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncConfig {
    pub enabled: bool,
    /// `host:port` of the paired (or last-entered) desktop.
    pub peer_addr: String,
    pub peer_name: String,
    /// Hex pairing token issued at pairing time; empty = not paired.
    pub token_hex: String,
    pub device_name: String,
}

impl Default for SyncConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            peer_addr: String::new(),
            peer_name: String::new(),
            token_hex: String::new(),
            device_name: DEFAULT_DEVICE_NAME.to_string(),
        }
    }
}

impl SyncConfig {
    pub fn paired(&self) -> bool {
        !self.token_hex.trim().is_empty()
    }

    fn path(root: &Path) -> PathBuf {
        root.join(".mindvault").join("mobile-sync.json")
    }

    /// Missing or corrupt file = defaults (sync off), never an error: a bad
    /// config must not brick the app, and the next save rewrites it clean.
    pub fn load(root: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(Self::path(root)) else {
            return Self::default();
        };
        Self::from_json(&text)
    }

    pub fn save(&self, root: &Path) -> Result<(), String> {
        let dir = root.join(".mindvault");
        std::fs::create_dir_all(&dir).map_err(|e| format!("sync config: {e}"))?;
        let tmp = dir.join("mobile-sync.json.tmp");
        let write = (|| -> std::io::Result<()> {
            let mut file = std::fs::File::create(&tmp)?;
            file.write_all(self.to_json().as_bytes())?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&tmp, Self::path(root))
        })();
        if write.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        write.map_err(|e| format!("sync config: {e}"))
    }

    fn to_json(&self) -> String {
        format!(
            "{{\"enabled\":{},\"peer_addr\":{},\"peer_name\":{},\"token_hex\":{},\"device_name\":{}}}\n",
            self.enabled,
            json_string(&self.peer_addr),
            json_string(&self.peer_name),
            json_string(&self.token_hex),
            json_string(&self.device_name),
        )
    }

    fn from_json(text: &str) -> Self {
        let mut cfg = Self::default();
        if let Some(v) = json_bool(text, "enabled") {
            cfg.enabled = v;
        }
        if let Some(v) = json_str(text, "peer_addr") {
            cfg.peer_addr = v;
        }
        if let Some(v) = json_str(text, "peer_name") {
            cfg.peer_name = v;
        }
        if let Some(v) = json_str(text, "token_hex") {
            cfg.token_hex = v;
        }
        if let Some(v) = json_str(text, "device_name") {
            if !v.trim().is_empty() {
                cfg.device_name = v;
            }
        }
        cfg
    }
}

fn json_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Value start for `"key" :` in a flat JSON object, if present.
fn json_value_start<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("\"{key}\"");
    let after_key = &text[text.find(&needle)? + needle.len()..];
    let after_colon = after_key.trim_start().strip_prefix(':')?;
    Some(after_colon.trim_start())
}

fn json_bool(text: &str, key: &str) -> Option<bool> {
    let value = json_value_start(text, key)?;
    if value.starts_with("true") {
        Some(true)
    } else if value.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

fn json_str(text: &str, key: &str) -> Option<String> {
    let value = json_value_start(text, key)?.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = value.chars();
    loop {
        match chars.next()? {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '/' => out.push('/'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'b' => out.push('\u{0008}'),
                'f' => out.push('\u{000c}'),
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    let code = u32::from_str_radix(&hex, 16).ok()?;
                    out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                }
                _ => return None,
            },
            c => out.push(c),
        }
    }
}

// ── shared UI-facing types ───────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerInfo {
    pub device_id: String,
    pub device_name: String,
    /// Ready-to-dial `host:port`.
    pub addr: String,
}

/// Things the app must react to beyond re-rendering sync state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncEffect {
    /// A remote file landed; reload it if it is the open note.
    RemoteChanged(String),
    /// A remote delete landed; close it if it is the open note.
    RemoteDeleted(String),
    /// Both sides edited; loser's copy preserved at `copy`.
    Conflict {
        path: String,
        copy: String,
    },
    Snackbar(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Client,
    Server,
}

/// Normalized session event (adapter converts `vault_sync::SyncEvent`).
#[derive(Debug, Clone)]
enum NetEvent {
    Connected(String),
    Disconnected,
    RemoteChanged(String),
    RemoteDeleted(String),
    Conflict {
        path: String,
        copy: String,
    },
    Progress {
        path: String,
        done: u64,
        total: u64,
    },
    /// Catch-up finished (or a server session ended) with these counts.
    Summary(SummaryInfo),
    /// Pairing completed inside a live session; persist this token (hex).
    PairedToken(String),
    /// A bulk transfer was cancelled; its partial is kept for resume.
    TransferCancelled(String),
}

#[derive(Debug, Clone, Default)]
struct SummaryInfo {
    sent: usize,
    received: usize,
    deleted: usize,
    conflicts: usize,
    paired_token_hex: Option<String>,
    peer_name: String,
}

impl SummaryInfo {
    fn line(&self) -> String {
        format!(
            "Last sync: sent {} · received {} · deleted {} · conflicts {}",
            self.sent, self.received, self.deleted, self.conflicts
        )
    }
}

/// Messages from worker threads to the controller. `gen` tags the thread
/// generation so results from stopped/superseded threads are dropped.
enum UiEvent {
    Net {
        gen: u64,
        source: Source,
        event: NetEvent,
    },
    /// Client reconnect loop hit an error and is backing off.
    ClientSearching {
        gen: u64,
        error: String,
    },
    ClientEnded {
        gen: u64,
    },
    ServerListening {
        gen: u64,
    },
    ServerError {
        gen: u64,
        error: String,
    },
    OwnDeviceId(String),
    Discovered {
        result: Result<Vec<PeerInfo>, String>,
    },
    PairFinished {
        gen: u64,
        addr: String,
        result: Result<SummaryInfo, String>,
    },
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn spawn_named<F>(name: &str, body: F) -> Result<(), String>
where
    F: FnOnce() + Send + 'static,
{
    std::thread::Builder::new()
        .name(name.to_string())
        .spawn(body)
        .map(|_| ())
        .map_err(|e| format!("could not start sync thread: {e}"))
}

/// Interruptible sleep: returns false when `stop` was set meanwhile.
fn sleep_unless_stopped(stop: &AtomicBool, total: Duration) -> bool {
    let step = Duration::from_millis(100);
    let mut waited = Duration::ZERO;
    while waited < total {
        if stop.load(Ordering::SeqCst) {
            return false;
        }
        std::thread::sleep(step.min(total - waited));
        waited += step;
    }
    !stop.load(Ordering::SeqCst)
}

/// `host` -> `host:<default port>`, bare IPv6 -> `[ip]:<port>`, anything
/// already carrying a port passes through. Resolution happens on the
/// worker thread, never here.
pub fn normalize_addr(text: &str) -> String {
    let text = text.trim();
    if text.is_empty() {
        return String::new();
    }
    if let Ok(ip) = text.parse::<IpAddr>() {
        return SocketAddr::new(ip, default_port()).to_string();
    }
    if text.contains(':') {
        text.to_string()
    } else {
        format!("{text}:{}", default_port())
    }
}

pub fn human_bytes(bytes: u64) -> String {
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

fn token_hex_to_bytes(hex: &str) -> Option<[u8; 32]> {
    let hex = hex.trim();
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

fn bytes_to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// ── controller ───────────────────────────────────────────────────────────────

/// UI-thread owner of sync state. All mutating methods are cheap; worker
/// threads do the network work and report through the channel.
pub struct SyncController {
    root: PathBuf,
    pub config: SyncConfig,
    pub peers: Vec<PeerInfo>,
    pub discovering: bool,
    /// A discover round finished at least once (empty list then means
    /// "none found", not "not searched yet").
    pub discover_done: bool,
    /// Pairing in flight (cancellable).
    pub pairing: bool,
    /// User paused sync (threads stopped, config still enabled).
    pub paused: bool,
    /// Bulk transfers paused via the crate's transfer control (live
    /// session stays up; small/live frames keep flowing).
    pub transfers_paused: bool,
    pub last_summary: Option<String>,
    /// (path, done_bytes, total_bytes) of the current big transfer.
    pub progress: Option<(String, u64, u64)>,
    client_connected: Option<String>,
    server_connected: Option<String>,
    client_running: bool,
    server_starting: bool,
    server_listening: bool,
    server_error: Option<String>,
    searching_error: Option<String>,
    own_device_id: Option<String>,
    generation: u64,
    stop: Arc<AtomicBool>,
    transfers_paused_flag: Arc<AtomicBool>,
    /// Live-session handles of the current generation, for pause/cancel.
    handles: Arc<Mutex<Vec<adapter::LiveHandle>>>,
    /// Handle of an in-flight pairing attempt, so Cancel can abort its
    /// bulk transfers.
    pair_handle: Arc<Mutex<Option<adapter::LiveHandle>>>,
    tx: mpsc::Sender<UiEvent>,
    rx: mpsc::Receiver<UiEvent>,
    outbox: Vec<SyncEffect>,
    dirty: bool,
}

impl SyncController {
    pub fn new(root: PathBuf) -> Self {
        let config = SyncConfig::load(&root);
        let (tx, rx) = mpsc::channel();
        Self {
            root,
            config,
            peers: Vec::new(),
            discovering: false,
            discover_done: false,
            pairing: false,
            paused: false,
            transfers_paused: false,
            last_summary: None,
            progress: None,
            client_connected: None,
            server_connected: None,
            client_running: false,
            server_starting: false,
            server_listening: false,
            server_error: None,
            searching_error: None,
            own_device_id: None,
            generation: 0,
            stop: Arc::new(AtomicBool::new(false)),
            transfers_paused_flag: Arc::new(AtomicBool::new(false)),
            handles: Arc::new(Mutex::new(Vec::new())),
            pair_handle: Arc::new(Mutex::new(None)),
            tx,
            rx,
            outbox: Vec::new(),
            dirty: false,
        }
    }

    pub fn connected_peer(&self) -> Option<&str> {
        self.client_connected
            .as_deref()
            .or(self.server_connected.as_deref())
    }

    pub fn is_connected(&self) -> bool {
        self.connected_peer().is_some()
    }

    /// Presence line for the settings card.
    pub fn status_line(&self) -> String {
        if self.pairing {
            return "Pairing…".to_string();
        }
        if !self.config.enabled {
            return "Off".to_string();
        }
        if self.paused {
            return "Paused".to_string();
        }
        if let Some(peer) = self.connected_peer() {
            return format!("Connected to {peer}");
        }
        if !self.config.paired() {
            return "Not paired yet — discover your desktop or enter its address".to_string();
        }
        let peer = if self.config.peer_name.is_empty() {
            "desktop"
        } else {
            &self.config.peer_name
        };
        match &self.searching_error {
            Some(error) => format!("Searching for {peer}… ({error})"),
            None => format!("Searching for {peer}…"),
        }
    }

    /// Secondary line: listener state, so "desktop can't see phone" is
    /// diagnosable from the card.
    pub fn server_line(&self) -> Option<String> {
        if !self.config.enabled || self.paused || !self.config.paired() {
            return None;
        }
        if let Some(error) = &self.server_error {
            return Some(format!("Phone listener unavailable: {error}"));
        }
        if self.server_listening {
            return Some(format!(
                "This phone is discoverable on port {}",
                default_port()
            ));
        }
        None
    }

    pub fn progress_line(&self) -> Option<String> {
        let (path, done, total) = self.progress.as_ref()?;
        let pct = if *total > 0 {
            done.saturating_mul(100) / total
        } else {
            100
        };
        Some(format!(
            "Transferring {path} · {} / {} ({pct}%)",
            human_bytes(*done),
            human_bytes(*total)
        ))
    }

    fn note(&mut self, message: impl Into<String>) {
        self.outbox.push(SyncEffect::Snackbar(message.into()));
    }

    fn persist(&mut self) {
        if let Err(error) = self.config.save(&self.root) {
            self.note(error);
        }
    }

    /// Start threads if config says so. Called once at app start and after
    /// pairing; safe to call again (no-op while already running).
    pub fn start(&mut self) {
        if !self.config.enabled || self.paused || self.pairing {
            return;
        }
        if self.config.paired() {
            if !self.server_listening && !self.server_starting && self.server_error.is_none() {
                self.start_server();
            }
            if !self.client_running && !self.config.peer_addr.trim().is_empty() {
                self.start_client();
            }
        }
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.config.enabled = enabled;
        self.persist();
        if enabled {
            self.paused = false;
            self.server_error = None;
            self.start();
            if !self.config.paired() {
                self.note("LAN sync on — pair with your desktop to start syncing");
            }
        } else {
            self.stop_threads();
            self.note("LAN sync off");
        }
    }

    /// Pause = stop threads but keep the enabled config; resume restarts.
    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        if paused {
            self.stop_threads();
            self.note("Sync paused");
        } else {
            self.server_error = None;
            self.start();
            self.note("Sync resumed");
        }
    }

    /// Pause/resume only bulk transfers; the live session stays connected.
    pub fn set_transfers_paused(&mut self, paused: bool) {
        self.transfers_paused = paused;
        self.transfers_paused_flag.store(paused, Ordering::SeqCst);
        for handle in lock(&self.handles).iter() {
            if paused {
                handle.pause_transfers();
            } else {
                handle.resume_transfers();
            }
        }
        self.note(if paused {
            "Big transfers paused"
        } else {
            "Big transfers resumed"
        });
    }

    /// Cancel in-flight bulk transfers (partials kept for resume).
    pub fn cancel_transfers(&mut self) {
        for handle in lock(&self.handles).iter() {
            handle.cancel_transfers();
        }
        self.transfers_paused = false;
        self.transfers_paused_flag.store(false, Ordering::SeqCst);
        self.progress = None;
        self.note("Transfer cancelled — partial kept for resume");
    }

    fn stop_threads(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        // Any in-flight pairing result is now stale (generation guard);
        // don't leave the UI stuck on "Pairing…".
        self.pairing = false;
        self.stop.store(true, Ordering::SeqCst);
        self.stop = Arc::new(AtomicBool::new(false));
        // Worker loops notice `stop` within ~250 ms and shut their live
        // sessions down on their own threads (join + state flush must not
        // block the UI, and flush must finish before any next session).
        lock(&self.handles).clear();
        self.client_running = false;
        self.server_starting = false;
        self.server_listening = false;
        self.client_connected = None;
        self.server_connected = None;
        self.progress = None;
        self.searching_error = None;
    }

    fn start_client(&mut self) {
        let Some(token) = token_hex_to_bytes(&self.config.token_hex) else {
            self.searching_error = Some("stored pairing token is invalid — pair again".into());
            return;
        };
        self.client_running = true;
        self.searching_error = None;
        let gen = self.generation;
        let stop = self.stop.clone();
        let handles = self.handles.clone();
        let transfers_paused = self.transfers_paused_flag.clone();
        let tx = self.tx.clone();
        let root = self.root.clone();
        let addr = normalize_addr(&self.config.peer_addr);
        let device_name = self.config.device_name.clone();
        let spawned = spawn_named("mindvault-sync-client", move || {
            client_loop(
                gen,
                addr,
                root,
                device_name,
                token,
                stop,
                handles,
                transfers_paused,
                tx,
            );
        });
        if let Err(error) = spawned {
            self.client_running = false;
            self.searching_error = Some(error);
        }
    }

    fn start_server(&mut self) {
        let Some(token) = token_hex_to_bytes(&self.config.token_hex) else {
            self.server_error = Some("stored pairing token is invalid — pair again".into());
            return;
        };
        self.server_starting = true;
        let gen = self.generation;
        let stop = self.stop.clone();
        let handles = self.handles.clone();
        let transfers_paused = self.transfers_paused_flag.clone();
        let tx = self.tx.clone();
        let root = self.root.clone();
        let device_name = self.config.device_name.clone();
        let spawned = spawn_named("mindvault-sync-server", move || {
            server_loop(
                gen,
                root,
                device_name,
                token,
                stop,
                handles,
                transfers_paused,
                tx,
            );
        });
        if let Err(error) = spawned {
            self.server_starting = false;
            self.server_error = Some(error);
        }
    }

    /// UDP discovery round (2 s). Allowed while sync is off, so the user
    /// can find the desktop before enabling/pairing.
    pub fn discover(&mut self) {
        if self.discovering {
            return;
        }
        self.discovering = true;
        let tx = self.tx.clone();
        let root = self.root.clone();
        let own = self.own_device_id.clone();
        let spawned = spawn_named("mindvault-sync-discover", move || {
            let result = adapter::discover_peers(Duration::from_secs(2), &root, own.as_deref());
            let _ = tx.send(UiEvent::Discovered { result });
        });
        if let Err(error) = spawned {
            self.discovering = false;
            self.note(error);
        }
    }

    /// Remember a tapped/typed peer (name + address) without pairing yet.
    pub fn select_peer(&mut self, peer: &PeerInfo) {
        self.config.peer_addr = peer.addr.clone();
        self.config.peer_name = peer.device_name.clone();
        self.persist();
    }

    /// Pair with `addr_text` using the code shown on the desktop, then go
    /// live. One-shot catch-up session first (it returns the token), then
    /// the normal client+server threads.
    pub fn pair(&mut self, addr_text: &str, code: &str) {
        let addr = normalize_addr(addr_text);
        let code = code.trim().to_string();
        if addr.is_empty() || addr.chars().any(char::is_whitespace) {
            self.note("Enter the desktop address (host:port) first");
            return;
        }
        if code.chars().filter(|c| c.is_alphanumeric()).count() < 4 {
            self.note("Enter the pairing code shown on your desktop");
            return;
        }
        if self.pairing {
            return;
        }
        self.stop_threads();
        self.paused = false;
        self.config.enabled = true;
        self.config.peer_addr = addr.clone();
        self.persist();
        self.pairing = true;
        let gen = self.generation;
        let tx = self.tx.clone();
        let root = self.root.clone();
        let device_name = self.config.device_name.clone();
        let handles = self.handles.clone();
        let transfers_paused = self.transfers_paused_flag.clone();
        let pair_handle = self.pair_handle.clone();
        let spawned = spawn_named("mindvault-sync-pair", move || {
            // Forward progress events so the first (biggest) sync shows
            // the same progress line as live catch-up.
            let (net_tx, net_rx) = mpsc::channel::<NetEvent>();
            let forward_tx = tx.clone();
            let _ = spawn_named("mindvault-sync-events", move || {
                while let Ok(event) = net_rx.recv() {
                    let _ = forward_tx.send(UiEvent::Net {
                        gen,
                        source: Source::Client,
                        event,
                    });
                }
            });
            let result = adapter::pair_once(
                &addr,
                &root,
                &device_name,
                &code,
                net_tx,
                &handles,
                &transfers_paused,
                &pair_handle,
            );
            *lock(&pair_handle) = None;
            let _ = tx.send(UiEvent::PairFinished { gen, addr, result });
        });
        if let Err(error) = spawned {
            self.pairing = false;
            self.note(error);
        }
    }

    pub fn cancel_pairing(&mut self) {
        if !self.pairing {
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        self.pairing = false;
        if let Some(handle) = lock(&self.pair_handle).take() {
            handle.cancel_transfers();
        }
        self.progress = None;
        self.note("Pairing cancelled");
    }

    /// Sync now: (re)connect for a catch-up if not live; if already live,
    /// say so instead of opening a second racing session.
    pub fn sync_now(&mut self, addr_text: &str) {
        if self.pairing {
            self.note("Pairing in progress…");
            return;
        }
        if !self.config.paired() {
            self.note("Pair with your desktop first");
            return;
        }
        if self.is_connected() {
            self.note("Already connected — live sync is on");
            return;
        }
        let addr = normalize_addr(addr_text);
        if !addr.is_empty() && addr != self.config.peer_addr {
            // Same desktop at a new address (DHCP moved it): retarget.
            self.config.peer_addr = addr;
            self.persist();
            self.stop_threads();
        }
        let was_searching = self.client_running;
        self.config.enabled = true;
        self.paused = false;
        self.server_error = None;
        self.persist();
        self.start();
        if was_searching {
            self.note("Still searching for your desktop…");
        } else if self.client_running {
            self.note("Syncing…");
        }
    }

    pub fn forget_pairing(&mut self) {
        self.stop_threads();
        self.config.token_hex.clear();
        self.config.peer_name.clear();
        self.last_summary = None;
        self.persist();
        self.note("Pairing forgotten — pair again to sync");
    }

    /// Drain worker events; returns effects for the app (note reloads,
    /// snackbars). Called from `render` and from the 500 ms tick.
    pub fn drain(&mut self) -> Vec<SyncEffect> {
        let mut effects = std::mem::take(&mut self.outbox);
        while let Ok(event) = self.rx.try_recv() {
            self.dirty = true;
            self.apply(event, &mut effects);
        }
        effects
    }

    /// Whether state changed since the last check (tick re-render gate).
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    fn apply(&mut self, event: UiEvent, effects: &mut Vec<SyncEffect>) {
        match event {
            UiEvent::Net { gen, source, event } => {
                if gen != self.generation {
                    return;
                }
                self.apply_net(source, event, effects);
            }
            UiEvent::ClientSearching { gen, error } => {
                if gen == self.generation {
                    self.client_connected = None;
                    self.searching_error = Some(error);
                    self.progress = None;
                }
            }
            UiEvent::ClientEnded { gen } => {
                if gen == self.generation {
                    self.client_running = false;
                    self.client_connected = None;
                }
            }
            UiEvent::ServerListening { gen } => {
                if gen == self.generation {
                    self.server_starting = false;
                    self.server_listening = true;
                    self.server_error = None;
                }
            }
            UiEvent::ServerError { gen, error } => {
                if gen == self.generation {
                    self.server_starting = false;
                    self.server_listening = false;
                    self.server_error = Some(error);
                }
            }
            UiEvent::OwnDeviceId(id) => {
                self.own_device_id = Some(id);
            }
            UiEvent::Discovered { result } => {
                self.discovering = false;
                self.discover_done = true;
                match result {
                    Ok(peers) => {
                        self.peers = peers;
                        if self.peers.is_empty() {
                            effects.push(SyncEffect::Snackbar(
                                "No devices found — same Wi-Fi as your desktop?".into(),
                            ));
                        }
                    }
                    Err(error) => {
                        effects.push(SyncEffect::Snackbar(format!("Discovery failed: {error}")));
                    }
                }
            }
            UiEvent::PairFinished { gen, addr, result } => {
                if gen != self.generation {
                    return;
                }
                self.pairing = false;
                match result {
                    Ok(summary) => {
                        if let Some(token) = &summary.paired_token_hex {
                            self.config.token_hex = token.clone();
                        }
                        self.config.peer_addr = addr;
                        if !summary.peer_name.is_empty() {
                            self.config.peer_name = summary.peer_name.clone();
                        }
                        self.last_summary = Some(summary.line());
                        self.persist();
                        let peer = if self.config.peer_name.is_empty() {
                            "desktop".to_string()
                        } else {
                            self.config.peer_name.clone()
                        };
                        effects.push(SyncEffect::Snackbar(format!("Paired with {peer}")));
                        self.server_error = None;
                        self.start();
                    }
                    Err(error) => {
                        effects.push(SyncEffect::Snackbar(format!("Pairing failed: {error}")));
                    }
                }
            }
        }
    }

    fn apply_net(&mut self, source: Source, event: NetEvent, effects: &mut Vec<SyncEffect>) {
        match event {
            NetEvent::Connected(peer) => {
                match source {
                    Source::Client => {
                        self.client_connected = Some(peer.clone());
                        self.searching_error = None;
                    }
                    Source::Server => self.server_connected = Some(peer.clone()),
                }
                if !peer.is_empty() && peer != self.config.peer_name {
                    self.config.peer_name = peer;
                    self.persist();
                }
            }
            NetEvent::Disconnected => {
                match source {
                    Source::Client => self.client_connected = None,
                    Source::Server => self.server_connected = None,
                }
                if !self.is_connected() {
                    self.progress = None;
                }
            }
            NetEvent::RemoteChanged(path) => effects.push(SyncEffect::RemoteChanged(path)),
            NetEvent::RemoteDeleted(path) => effects.push(SyncEffect::RemoteDeleted(path)),
            NetEvent::Conflict { path, copy } => effects.push(SyncEffect::Conflict { path, copy }),
            NetEvent::Progress { path, done, total } => {
                self.progress = if done >= total && total > 0 {
                    None
                } else {
                    Some((path, done, total))
                };
            }
            NetEvent::Summary(summary) => {
                self.last_summary = Some(summary.line());
                self.progress = None;
                if let Some(token) = &summary.paired_token_hex {
                    if *token != self.config.token_hex {
                        self.config.token_hex = token.clone();
                        self.persist();
                    }
                }
            }
            NetEvent::PairedToken(token) => {
                if token != self.config.token_hex {
                    self.config.token_hex = token;
                    self.persist();
                }
            }
            NetEvent::TransferCancelled(path) => {
                self.progress = None;
                effects.push(SyncEffect::Snackbar(format!(
                    "Transfer cancelled: {path} (partial kept for resume)"
                )));
            }
        }
    }
}

// ── worker loops ─────────────────────────────────────────────────────────────

/// Reconnect loop: catch-up + live session, 5 s backoff while the peer is
/// unreachable (desktop asleep / different network is the normal case).
#[allow(clippy::too_many_arguments)]
fn client_loop(
    gen: u64,
    addr: String,
    root: PathBuf,
    device_name: String,
    token: [u8; 32],
    stop: Arc<AtomicBool>,
    handles: Arc<Mutex<Vec<adapter::LiveHandle>>>,
    transfers_paused: Arc<AtomicBool>,
    tx: mpsc::Sender<UiEvent>,
) {
    while !stop.load(Ordering::SeqCst) {
        let (net_tx, net_rx) = mpsc::channel::<NetEvent>();
        let forward_tx = tx.clone();
        let _ = spawn_named("mindvault-sync-events", move || {
            while let Ok(event) = net_rx.recv() {
                let _ = forward_tx.send(UiEvent::Net {
                    gen,
                    source: Source::Client,
                    event,
                });
            }
        });
        match adapter::connect_live(
            &addr,
            &root,
            &device_name,
            token,
            net_tx,
            &handles,
            &transfers_paused,
        ) {
            Ok(handle) => {
                while !stop.load(Ordering::SeqCst) && !handle.is_disconnected() {
                    std::thread::sleep(Duration::from_millis(250));
                }
                // Blocking shutdown on this worker thread: state flush
                // finishes before the next session loads sync state.
                handle.shutdown_blocking();
                lock(&handles).retain(|h| h.id() != handle.id());
                if !sleep_unless_stopped(&stop, Duration::from_secs(2)) {
                    break;
                }
            }
            Err(error) => {
                let _ = tx.send(UiEvent::ClientSearching { gen, error });
                if !sleep_unless_stopped(&stop, Duration::from_secs(5)) {
                    break;
                }
            }
        }
    }
    let _ = tx.send(UiEvent::ClientEnded { gen });
}

/// Listener + announce loop. One inbound session at a time; extra
/// connections are dropped rather than racing two syncs on one vault.
#[allow(clippy::too_many_arguments)]
fn server_loop(
    gen: u64,
    root: PathBuf,
    device_name: String,
    token: [u8; 32],
    stop: Arc<AtomicBool>,
    handles: Arc<Mutex<Vec<adapter::LiveHandle>>>,
    transfers_paused: Arc<AtomicBool>,
    tx: mpsc::Sender<UiEvent>,
) {
    let listener = match TcpListener::bind(("0.0.0.0", default_port())) {
        Ok(listener) => listener,
        Err(error) => {
            let _ = tx.send(UiEvent::ServerError {
                gen,
                error: format!("port {}: {error}", default_port()),
            });
            return;
        }
    };
    if let Err(error) = listener.set_nonblocking(true) {
        let _ = tx.send(UiEvent::ServerError {
            gen,
            error: error.to_string(),
        });
        return;
    }
    let _ = tx.send(UiEvent::ServerListening { gen });

    // Announce for desktop discovery; also publishes our device id so the
    // phone's own announce can be filtered out of its discover list.
    {
        let stop = stop.clone();
        let tx = tx.clone();
        let root = root.clone();
        let device_name = device_name.clone();
        let _ = spawn_named("mindvault-sync-announce", move || {
            let device_id = match adapter::ensure_device_id(&root) {
                Ok(id) => {
                    let _ = tx.send(UiEvent::OwnDeviceId(id.clone()));
                    id
                }
                Err(_) => return,
            };
            while !stop.load(Ordering::SeqCst) {
                let _ = adapter::announce_once(&device_id, &device_name, default_port());
                if !sleep_unless_stopped(&stop, Duration::from_secs(2)) {
                    break;
                }
            }
        });
    }

    let busy = Arc::new(AtomicBool::new(false));
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _peer)) => {
                if busy.swap(true, Ordering::SeqCst) {
                    // One session at a time; drop extras.
                    drop(stream);
                    continue;
                }
                let busy_conn = busy.clone();
                let stop = stop.clone();
                let handles = handles.clone();
                let transfers_paused = transfers_paused.clone();
                let tx = tx.clone();
                let root = root.clone();
                let device_name = device_name.clone();
                let spawned = spawn_named("mindvault-sync-inbound", move || {
                    let (net_tx, net_rx) = mpsc::channel::<NetEvent>();
                    let forward_tx = tx.clone();
                    let _ = spawn_named("mindvault-sync-events", move || {
                        while let Ok(event) = net_rx.recv() {
                            let _ = forward_tx.send(UiEvent::Net {
                                gen,
                                source: Source::Server,
                                event,
                            });
                        }
                    });
                    adapter::serve_live(
                        stream,
                        &root,
                        &device_name,
                        token,
                        net_tx,
                        &stop,
                        &handles,
                        &transfers_paused,
                    );
                    busy_conn.store(false, Ordering::SeqCst);
                });
                if spawned.is_err() {
                    busy.store(false, Ordering::SeqCst);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(150));
            }
            Err(_) => {
                // Transient accept failure (e.g. fd pressure): back off
                // briefly instead of dying or spinning.
                if !sleep_unless_stopped(&stop, Duration::from_millis(500)) {
                    break;
                }
            }
        }
    }
}

// ── vault-sync adapter ───────────────────────────────────────────────────────

/// The only module naming `vault-sync` types. Converts its events/summaries
/// to the controller's normalized shapes and registers a [`LiveHandle`]
/// before each blocking connect/serve call, so pause/cancel of bulk
/// transfers works during the initial catch-up too (the crate's
/// `TransferControl` is created here and handed in).
mod adapter {
    use super::*;
    use std::net::{TcpStream, ToSocketAddrs};
    use std::sync::atomic::AtomicU64;
    use vault_sync::{Auth, LiveSession, SyncEvent, SyncSummary, TransferControl};

    pub const DEFAULT_TCP_PORT: u16 = vault_sync::DEFAULT_TCP_PORT;

    static NEXT_HANDLE_ID: AtomicU64 = AtomicU64::new(1);

    /// Pause/cancel/shutdown handle for one session (live or pairing).
    #[derive(Clone)]
    pub struct LiveHandle {
        id: u64,
        control: TransferControl,
        session: Arc<Mutex<Option<LiveSession>>>,
        disconnected: Arc<AtomicBool>,
    }

    impl LiveHandle {
        fn new(control: TransferControl) -> Self {
            Self {
                id: NEXT_HANDLE_ID.fetch_add(1, Ordering::SeqCst),
                control,
                session: Arc::new(Mutex::new(None)),
                disconnected: Arc::new(AtomicBool::new(false)),
            }
        }

        pub fn id(&self) -> u64 {
            self.id
        }

        pub fn is_disconnected(&self) -> bool {
            if self.disconnected.load(Ordering::SeqCst) {
                return true;
            }
            match lock(&self.session).as_ref() {
                Some(session) => !session.is_connected(),
                None => false,
            }
        }

        pub fn pause_transfers(&self) {
            self.control.pause();
        }

        pub fn resume_transfers(&self) {
            // Session-level resume also clears the cancelled-file set.
            match lock(&self.session).as_ref() {
                Some(session) => session.resume_transfers(),
                None => self.control.resume(),
            }
        }

        pub fn cancel_transfers(&self) {
            self.control.cancel();
        }

        /// Join session threads + flush state. Worker threads only.
        pub fn shutdown_blocking(&self) {
            self.disconnected.store(true, Ordering::SeqCst);
            if let Some(session) = lock(&self.session).take() {
                session.shutdown();
            }
        }
    }

    fn summary_info(summary: &SyncSummary) -> SummaryInfo {
        SummaryInfo {
            sent: summary.sent as usize,
            received: summary.received as usize,
            deleted: summary.deleted as usize,
            conflicts: summary.conflicts as usize,
            paired_token_hex: summary.paired_token.as_ref().map(|t| bytes_to_hex(t)),
            peer_name: summary.peer_device_name.clone(),
        }
    }

    fn convert(event: SyncEvent) -> NetEvent {
        match event {
            SyncEvent::Connected(peer) => NetEvent::Connected(peer),
            SyncEvent::Disconnected => NetEvent::Disconnected,
            SyncEvent::RemoteChanged(path) => NetEvent::RemoteChanged(path),
            SyncEvent::RemoteDeleted(path) => NetEvent::RemoteDeleted(path),
            SyncEvent::Conflict(path, copy) => NetEvent::Conflict { path, copy },
            SyncEvent::Progress {
                path,
                done_bytes,
                total_bytes,
            } => NetEvent::Progress {
                path,
                done: done_bytes,
                total: total_bytes,
            },
            SyncEvent::PairedToken(token) => NetEvent::PairedToken(bytes_to_hex(&token)),
            SyncEvent::Synced(summary) => NetEvent::Summary(summary_info(&summary)),
            SyncEvent::TransferCancelled(path) => NetEvent::TransferCancelled(path),
        }
    }

    /// Forward crate events as normalized events; marks the handle
    /// disconnected so the owning loop can reconnect / free the listener.
    fn forward_events(
        rx: mpsc::Receiver<SyncEvent>,
        tx: mpsc::Sender<NetEvent>,
        disconnected: Arc<AtomicBool>,
    ) {
        let _ = spawn_named("mindvault-sync-forward", move || {
            while let Ok(event) = rx.recv() {
                if matches!(event, SyncEvent::Disconnected) {
                    disconnected.store(true, Ordering::SeqCst);
                }
                if tx.send(convert(event)).is_err() {
                    break;
                }
            }
            disconnected.store(true, Ordering::SeqCst);
        });
    }

    /// Resolve `host:port` on the worker thread; prefer IPv4 (LAN/emulator).
    fn resolve(addr_text: &str) -> Result<SocketAddr, String> {
        let addrs: Vec<SocketAddr> = addr_text
            .to_socket_addrs()
            .map_err(|e| format!("bad address {addr_text}: {e}"))?
            .collect();
        addrs
            .iter()
            .find(|a| a.is_ipv4())
            .or_else(|| addrs.first())
            .copied()
            .ok_or_else(|| format!("could not resolve {addr_text}"))
    }

    fn register(
        handles: &Arc<Mutex<Vec<LiveHandle>>>,
        transfers_paused: &AtomicBool,
    ) -> (LiveHandle, TransferControl) {
        let control = TransferControl::new();
        if transfers_paused.load(Ordering::SeqCst) {
            control.pause();
        }
        let handle = LiveHandle::new(control.clone());
        lock(handles).push(handle.clone());
        (handle, control)
    }

    fn unregister(handles: &Arc<Mutex<Vec<LiveHandle>>>, handle: &LiveHandle) {
        lock(handles).retain(|h| h.id() != handle.id());
    }

    /// Connect + catch-up + live. Blocks through catch-up (progress events
    /// flow meanwhile); the returned handle is already registered.
    /// Note: the crate connects without a timeout, so a dead address can
    /// block this worker thread until the OS gives up — the UI stays live
    /// and the status line keeps showing "Searching…".
    pub fn connect_live(
        addr_text: &str,
        root: &Path,
        device_name: &str,
        token: [u8; 32],
        events: mpsc::Sender<NetEvent>,
        handles: &Arc<Mutex<Vec<LiveHandle>>>,
        transfers_paused: &AtomicBool,
    ) -> Result<LiveHandle, String> {
        let addr = resolve(addr_text)?;
        let (handle, control) = register(handles, transfers_paused);
        let (sync_tx, sync_rx) = mpsc::channel();
        forward_events(sync_rx, events, handle.disconnected.clone());
        match vault_sync::connect_live_with_control(
            addr,
            root,
            device_name,
            Auth::token(token),
            sync_tx,
            control,
        ) {
            Ok(session) => {
                *lock(&handle.session) = Some(session);
                Ok(handle)
            }
            Err(error) => {
                unregister(handles, &handle);
                Err(error.to_string())
            }
        }
    }

    /// Serve one inbound live session until disconnect or `stop`.
    /// Auth failures (wrong token, LAN probes) are logged, not surfaced:
    /// the connecting side shows its own error.
    pub fn serve_live(
        stream: TcpStream,
        root: &Path,
        device_name: &str,
        token: [u8; 32],
        events: mpsc::Sender<NetEvent>,
        stop: &AtomicBool,
        handles: &Arc<Mutex<Vec<LiveHandle>>>,
        transfers_paused: &AtomicBool,
    ) {
        let (handle, control) = register(handles, transfers_paused);
        let (sync_tx, sync_rx) = mpsc::channel();
        forward_events(sync_rx, events, handle.disconnected.clone());
        match vault_sync::serve_one_live_with_control(
            stream,
            root,
            device_name,
            Auth::token(token),
            sync_tx,
            control,
        ) {
            Ok(session) => {
                *lock(&handle.session) = Some(session);
                while !stop.load(Ordering::SeqCst) && !handle.is_disconnected() {
                    std::thread::sleep(Duration::from_millis(250));
                }
                handle.shutdown_blocking();
            }
            Err(error) => {
                log::warn!("inbound LAN sync session failed: {error}");
            }
        }
        unregister(handles, &handle);
    }

    /// One-shot pairing session: catch-up with the pairing code, returning
    /// the summary carrying the issued token. Progress events forwarded.
    #[allow(clippy::too_many_arguments)]
    pub fn pair_once(
        addr_text: &str,
        root: &Path,
        device_name: &str,
        code: &str,
        events: mpsc::Sender<NetEvent>,
        handles: &Arc<Mutex<Vec<LiveHandle>>>,
        transfers_paused: &AtomicBool,
        pair_handle: &Arc<Mutex<Option<LiveHandle>>>,
    ) -> Result<SummaryInfo, String> {
        let addr = resolve(addr_text)?;
        let (handle, control) = register(handles, transfers_paused);
        *lock(pair_handle) = Some(handle.clone());
        let (sync_tx, sync_rx) = mpsc::channel();
        forward_events(sync_rx, events, handle.disconnected.clone());
        // Pair against a live server (desktop/mobile serve live sessions):
        // a one-shot Done finish is rejected by a LiveBegin server, so
        // pair over a live session and shut it down once the token lands.
        // The caller then restarts sync, which reconnects with the token.
        let result = vault_sync::connect_live_with_control(
            addr,
            root,
            device_name,
            Auth::pair(code),
            sync_tx,
            control,
        );
        unregister(handles, &handle);
        result
            .map(|session| {
                let summary = summary_info(&session.initial_summary);
                session.shutdown();
                summary
            })
            .map_err(|error| error.to_string())
    }

    /// UDP discovery round, filtering out this phone's own announce.
    pub fn discover_peers(
        timeout: Duration,
        root: &Path,
        own_id: Option<&str>,
    ) -> Result<Vec<PeerInfo>, String> {
        let own = own_id.map(str::to_string).or_else(|| {
            vault_sync::SyncState::load(root)
                .ok()
                .and_then(|state| state.device_id)
        });
        let peers = vault_sync::discover(timeout).map_err(|e| e.to_string())?;
        let mut out: Vec<PeerInfo> = peers
            .into_iter()
            .filter(|peer| Some(peer.device_id.as_str()) != own.as_deref())
            .map(|peer| PeerInfo {
                device_id: peer.device_id,
                device_name: peer.device_name,
                addr: peer.addr.to_string(),
            })
            .collect();
        out.sort_by(|a, b| a.device_name.cmp(&b.device_name));
        Ok(out)
    }

    /// Stable per-vault device id (created + persisted on first use).
    pub fn ensure_device_id(root: &Path) -> Result<String, String> {
        let mut state = vault_sync::SyncState::load(root).map_err(|e| e.to_string())?;
        if let Some(id) = &state.device_id {
            return Ok(id.clone());
        }
        let id = state.ensure_device_id();
        state.save(root).map_err(|e| e.to_string())?;
        Ok(id)
    }

    pub fn announce_once(device_id: &str, device_name: &str, tcp_port: u16) -> Result<(), String> {
        vault_sync::announce_once(tcp_port, device_id, device_name).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_json_roundtrip_and_defaults() {
        let cfg = SyncConfig {
            enabled: true,
            peer_addr: "192.168.1.10:42425".into(),
            peer_name: "MD's \"desktop\" \\ é".into(),
            token_hex: "ab".repeat(32),
            device_name: DEFAULT_DEVICE_NAME.into(),
        };
        assert_eq!(SyncConfig::from_json(&cfg.to_json()), cfg);
        assert!(cfg.paired());
        // Garbage / missing fields fall back to safe defaults (sync off).
        assert_eq!(SyncConfig::from_json("not json"), SyncConfig::default());
        assert_eq!(SyncConfig::from_json("{}"), SyncConfig::default());
        let partial = SyncConfig::from_json("{\"enabled\":true,\"peer_addr\":\"10.0.2.2:42425\"}");
        assert!(partial.enabled);
        assert_eq!(partial.peer_addr, "10.0.2.2:42425");
        assert!(!partial.paired());
        assert_eq!(partial.device_name, DEFAULT_DEVICE_NAME);
    }

    #[test]
    fn config_save_load_roundtrip() {
        let root =
            std::env::temp_dir().join(format!("mindvault-mobile-sync-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let cfg = SyncConfig {
            enabled: true,
            peer_addr: "10.0.2.2:42425".into(),
            peer_name: "desktop".into(),
            token_hex: "cd".repeat(32),
            device_name: DEFAULT_DEVICE_NAME.into(),
        };
        assert!(cfg.save(&root).is_ok());
        assert_eq!(SyncConfig::load(&root), cfg);
        assert!(root.join(".mindvault/mobile-sync.json").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn normalize_addr_adds_default_port() {
        let port = default_port();
        assert_eq!(
            normalize_addr("192.168.1.10"),
            format!("192.168.1.10:{port}")
        );
        assert_eq!(normalize_addr("10.0.2.2:42425"), "10.0.2.2:42425");
        assert_eq!(normalize_addr("my-desktop"), format!("my-desktop:{port}"));
        assert_eq!(normalize_addr("::1"), format!("[::1]:{port}"));
        assert_eq!(normalize_addr("  "), "");
    }

    #[test]
    fn token_hex_and_human_bytes() {
        let bytes = [0xabu8; 32];
        assert_eq!(token_hex_to_bytes(&bytes_to_hex(&bytes)), Some(bytes));
        assert_eq!(token_hex_to_bytes("xyz"), None);
        assert_eq!(token_hex_to_bytes(&"ab".repeat(31)), None);
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(2048), "2.0 KB");
        assert_eq!(human_bytes(5 * 1024 * 1024), "5.0 MB");
    }
}
