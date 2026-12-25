//! Desktop LAN sync controller (Settings → Sync): pairing, peer
//! tokens, presence and the background server/announce threads for
//! the open vault, on top of the `vault-sync` crate.
//!
//! This file is the one adaptation layer over `vault_sync`: the UI
//! (`app/sync_pane.rs`) only sees [`LanSync`], [`LanEvent`] and
//! [`LastSync`], so if the crate's session signatures move, the fix
//! lands here and nowhere else.
//!
//! Shape of the feature:
//! * Off by default, per vault (like MCP): enabling serves *this*
//!   vault on the local network; another vault never inherits it.
//! * While enabled and a vault is open, a TCP listener on an
//!   ephemeral port plus a UDP announce loop run in background
//!   threads. Disabling (or switching vault) stops both.
//! * Pairing: the desktop shows an 8-character code for five minutes.
//!   The phone enters it (or scans the `mindvault://pair?…`
//!   payload); the handshake derives the session keys from the
//!   code and the peer is issued a long-lived token, persisted in
//!   `<vault>/.mindvault/sync-peers.json`. Later connections
//!   authenticate with that token, no code needed.
//! * "Sync now" discovers peers for two seconds and connects to
//!   the first already-paired one it finds; live sessions then
//!   push edits both ways until either side disconnects.
//!
//! Nothing here touches the UI thread: sessions run on their own
//! threads and report through an mpsc channel the app drains on a
//! timer (see `sync_pane::drain_lan_sync`).

use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use vault_sync::{Auth, LiveSession, Peer, SyncEvent, SyncSummary, TransferControl};

/// How long a pairing code stays valid once shown.
const PAIRING_TTL: Duration = Duration::from_secs(5 * 60);
/// Discovery window for "Sync now".
const DISCOVER_TIMEOUT: Duration = Duration::from_secs(2);

/// One paired device, persisted in `.mindvault/sync-peers.json`.
/// The token is the shared secret the peer presents on reconnect;
/// it never leaves this file except inside the encrypted pairing
/// handshake that issued it.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct PairedPeer {
    pub(crate) peer_id: String,
    pub(crate) name: String,
    /// Hex-encoded 32-byte token.
    pub(crate) token: String,
    /// Unix seconds of the last successful session (0 = never).
    #[serde(default)]
    pub(crate) last_seen: i64,
}

/// What the app layer needs to react to, translated from
/// `vault_sync::SyncEvent` plus controller-level outcomes (a
/// finished "Sync now", a pairing completing, errors worth a
/// notice). Paths are vault-relative POSIX paths, as the crate
/// reports them.
#[derive(Clone, Debug)]
pub(crate) enum LanEvent {
    /// A peer connected and catch-up finished (or is running).
    Connected { peer_name: String },
    /// The live session ended.
    Disconnected,
    /// A remote file landed on disk.
    RemoteChanged { path: String },
    /// A remote deletion was applied on disk.
    RemoteDeleted { path: String },
    /// Both sides edited `path`; the losing version was kept as
    /// `copy` (vault-relative) instead of being overwritten.
    Conflict { path: String, copy: String },
    /// A large file is transferring.
    Progress { path: String, done: u64, total: u64 },
    /// A session (server- or client-side) finished cleanly.
    SessionFinished(LastSync),
    /// A new device paired with the code that was on screen
    /// (carries that session's summary for the last-sync line).
    Paired { peer_name: String, last: LastSync },
    /// Something the user should see (status line + notice).
    Error(String),
}

/// The last completed session, for the Settings page.
#[derive(Clone, Debug, Default)]
pub(crate) struct LastSync {
    pub(crate) peer_name: String,
    pub(crate) sent: usize,
    pub(crate) received: usize,
    pub(crate) deleted: usize,
    pub(crate) conflicts: usize,
    /// Unix seconds when it finished.
    pub(crate) finished_at: i64,
}

impl LastSync {
    fn from_summary(summary: &SyncSummary) -> Self {
        Self {
            peer_name: summary.peer_device_name.clone(),
            sent: summary.sent as usize,
            received: summary.received as usize,
            deleted: summary.deleted as usize,
            conflicts: summary.conflicts as usize,
            finished_at: unix_now(),
        }
    }

    /// One-line result for Settings / the notice toast.
    pub(crate) fn describe(&self) -> String {
        format!(
            "Synced with {} — {} sent, {} received, {} deleted{}",
            if self.peer_name.is_empty() {
                "peer"
            } else {
                &self.peer_name
            },
            self.sent,
            self.received,
            self.deleted,
            if self.conflicts > 0 {
                format!(", {} conflict(s) kept as copies", self.conflicts)
            } else {
                String::new()
            },
        )
    }
}

/// Presence for the status line / status-bar pill.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Presence {
    /// LAN sync is off (or no vault is open).
    Off,
    /// Listening + announcing, no peer connected.
    Searching,
    /// A live session with this peer is up.
    Connected(String),
    /// A "Sync now" discovery/connect is in flight.
    Connecting,
}

/// State shared with the background threads: the auth provider the
/// server consults per connection, and the peer store it updates
/// when a pairing completes. One mutex, held only for the brief
/// lookups/writes — never across network IO.
struct Shared {
    root: PathBuf,
    /// The pairing code currently on screen, with its expiry.
    /// Consumed (cleared) by the first successful pairing.
    pairing: Option<(String, Instant)>,
    peers: Vec<PairedPeer>,
}

impl Shared {
    fn peers_path(root: &Path) -> PathBuf {
        root.join(".mindvault").join("sync-peers.json")
    }

    fn load_peers(root: &Path) -> Vec<PairedPeer> {
        // A missing/corrupt file means "no paired devices", never a
        // crash; the next successful pairing rewrites it.
        std::fs::read(Self::peers_path(root))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn save_peers(&self) {
        let path = Self::peers_path(&self.root);
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_vec_pretty(&self.peers) {
            // Write-then-rename so a crash mid-write cannot leave a
            // torn token file behind.
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        }
    }

    /// The auth the server should accept right now: the live
    /// pairing code if one is on screen, else the stored tokens.
    /// (The crate's `Auth` is one credential per session; the
    /// provider closure below picks per connection attempt — see
    /// `auth_provider`.)
    fn pairing_code(&self) -> Option<String> {
        self.pairing
            .as_ref()
            .filter(|(_, expires)| Instant::now() < *expires)
            .map(|(code, _)| code.clone())
    }
}

/// The controller owned by `NotesApp`. All fields are UI-thread
/// state except `shared`/`stop`, which the background threads hold.
pub(crate) struct LanSync {
    /// Vault this controller is serving (None = stopped).
    root: Option<PathBuf>,
    device_name: String,
    shared: Option<Arc<Mutex<Shared>>>,
    stop: Option<Arc<AtomicBool>>,
    /// TCP port the listener bound (for the pairing payload).
    port: Option<u16>,
    events_rx: Option<mpsc::Receiver<LanEvent>>,
    events_tx: Option<mpsc::Sender<LanEvent>>,
    /// Live client session from "Sync now", once it connects
    /// (adopted in `poll`; shut down on stop).
    live_session: Option<LiveSession>,
    session_rx: Option<mpsc::Receiver<LiveSession>>,
    presence: Presence,
    last_sync: Option<LastSync>,
    progress: Option<(String, u64, u64)>,
    /// Status/error line for Settings (last thing that happened).
    status: Option<String>,
    /// A "Sync now" client thread is running.
    syncing_now: bool,
    /// Pause/cancel handle for bulk transfers, shared with every
    /// session this controller starts (server and client).
    control: TransferControl,
    /// Paused: background threads stopped but the setting stays on
    /// (the Settings Pause button; Resume restarts them).
    paused: bool,
    /// Vault the pause applies to, so a vault switch (or Resume)
    /// starts serving again instead of inheriting the pause.
    paused_for: Option<PathBuf>,
}

impl Default for LanSync {
    fn default() -> Self {
        Self::new()
    }
}

impl LanSync {
    pub(crate) fn new() -> Self {
        Self {
            root: None,
            device_name: default_device_name(),
            shared: None,
            stop: None,
            port: None,
            events_rx: None,
            events_tx: None,
            live_session: None,
            session_rx: None,
            presence: Presence::Off,
            last_sync: None,
            progress: None,
            status: None,
            syncing_now: false,
            control: TransferControl::new(),
            paused: false,
            paused_for: None,
        }
    }

    pub(crate) fn is_running(&self) -> bool {
        self.root.is_some()
    }

    pub(crate) fn is_paused(&self) -> bool {
        self.paused
    }

    pub(crate) fn paused_for(&self) -> Option<&Path> {
        if self.paused {
            self.paused_for.as_deref()
        } else {
            None
        }
    }

    pub(crate) fn clear_pause(&mut self) {
        self.paused = false;
        self.paused_for = None;
    }

    pub(crate) fn presence(&self) -> &Presence {
        &self.presence
    }

    pub(crate) fn last_sync(&self) -> Option<&LastSync> {
        self.last_sync.as_ref()
    }

    pub(crate) fn progress(&self) -> Option<&(String, u64, u64)> {
        self.progress.as_ref()
    }

    pub(crate) fn status(&self) -> Option<&str> {
        self.status.as_deref()
    }

    /// Paired devices for the open vault. Read from the live
    /// store while running, from disk while off/paused, so the
    /// list (and Forget) works in every state.
    pub(crate) fn paired_peers(&self, vault: Option<&Path>) -> Vec<PairedPeer> {
        if let Some(shared) = &self.shared
            && let Ok(shared) = shared.lock()
        {
            return shared.peers.clone();
        }
        vault.map(Shared::load_peers).unwrap_or_default()
    }

    /// The pairing code on screen and seconds until it expires.
    pub(crate) fn pairing_code(&self) -> Option<(String, u64)> {
        let shared = self.shared.as_ref()?;
        let shared = shared.lock().ok()?;
        let (code, expires) = shared.pairing.as_ref()?;
        let left = expires.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return None;
        }
        Some((code.clone(), left.as_secs()))
    }

    /// `mindvault://pair?code=…&port=…` payload for the phone to
    /// scan/paste. The code is the secret; the port just saves the
    /// phone a discovery round-trip.
    pub(crate) fn pairing_payload(&self) -> Option<String> {
        let (code, _) = self.pairing_code()?;
        Some(match self.port {
            Some(port) => format!("mindvault://pair?code={code}&port={port}"),
            None => format!("mindvault://pair?code={code}"),
        })
    }

    /// Start serving `root` (listener + announce + live sessions).
    /// No-op when already serving the same vault under the same
    /// device name. Returns an error string for the status line
    /// when the listener cannot bind.
    pub(crate) fn start(&mut self, root: PathBuf, device_name: String) -> Result<(), String> {
        if self.root.as_deref() == Some(root.as_path()) && self.device_name == device_name {
            return Ok(());
        }
        self.stop();
        self.clear_pause();
        self.device_name = device_name;

        let listener = TcpListener::bind(("0.0.0.0", 0))
            .map_err(|error| format!("LAN sync could not listen: {error}"))?;
        let port = listener
            .local_addr()
            .map(|addr| addr.port())
            .map_err(|error| format!("LAN sync could not listen: {error}"))?;

        let shared = Arc::new(Mutex::new(Shared {
            peers: Shared::load_peers(&root),
            root: root.clone(),
            pairing: None,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let (events_tx, events_rx) = mpsc::channel::<LanEvent>();
        let (sync_tx, sync_rx) = mpsc::channel::<SyncEvent>();

        // Translate crate events into LanEvents on a forwarder
        // thread, so the UI drains one channel type. The thread
        // ends when every SyncEvent sender is dropped (stop()).
        {
            let events_tx = events_tx.clone();
            let shared = Arc::clone(&shared);
            std::thread::spawn(move || {
                while let Ok(event) = sync_rx.recv() {
                    if let Some(event) = translate(event, &shared) {
                        if events_tx.send(event).is_err() {
                            break;
                        }
                    }
                }
            });
        }

        // Server: accept live sessions until stopped, one peer at
        // a time. This mirrors the crate's `serve_forever` but
        // threads our TransferControl through
        // `serve_one_live_with_control`, so Pause/Cancel in
        // Settings also govern server-side bulk transfers. The
        // auth provider is consulted per connection and offers
        // either the pairing code on screen or a stored peer token.
        {
            let root = root.clone();
            let device_name = self.device_name.clone();
            let shared = Arc::clone(&shared);
            let stop = Arc::clone(&stop);
            let events_tx = events_tx.clone();
            let control = self.control.clone();
            std::thread::spawn(move || {
                if listener.set_nonblocking(true).is_err() {
                    let _ = events_tx.send(LanEvent::Error(
                        "LAN sync listener could not be configured".to_string(),
                    ));
                    return;
                }
                let mut provider = auth_provider(Arc::clone(&shared));
                while !stop.load(Ordering::SeqCst) {
                    let (stream, peer_addr) = match listener.accept() {
                        Ok(pair) => pair,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(100));
                            continue;
                        }
                        Err(error) => {
                            if !stop.load(Ordering::SeqCst) {
                                let _ = events_tx.send(LanEvent::Error(format!(
                                    "LAN sync server stopped: {error}"
                                )));
                            }
                            return;
                        }
                    };
                    let Some(auth) = provider(&peer_addr) else {
                        continue; // nothing to authenticate with: reject
                    };
                    let _ = stream.set_nodelay(true);
                    match vault_sync::serve_one_live_with_control(
                        stream,
                        &root,
                        &device_name,
                        auth,
                        sync_tx.clone(),
                        control.clone(),
                    ) {
                        Ok(session) => {
                            while session.is_connected() && !stop.load(Ordering::SeqCst) {
                                std::thread::sleep(Duration::from_millis(100));
                            }
                            session.shutdown();
                        }
                        Err(_) => {
                            // Failed handshake / aborted catch-up:
                            // keep serving; the peer can reconnect
                            // and partials resume where they stopped.
                            continue;
                        }
                    }
                }
            });
        }

        // Announce so phones (and other desktops) can discover us.
        {
            let device_id = device_id(&root);
            let device_name = self.device_name.clone();
            let stop = Arc::clone(&stop);
            std::thread::spawn(move || {
                // A failed announce (no broadcast route) leaves
                // pairing-by-code working; discovery just won't
                // find us, which Sync now reports honestly.
                let _ = vault_sync::announce_loop(port, &device_id, &device_name, stop);
            });
        }

        self.root = Some(root);
        self.shared = Some(shared);
        self.stop = Some(stop);
        self.port = Some(port);
        self.events_rx = Some(events_rx);
        self.events_tx = Some(events_tx);
        self.presence = Presence::Searching;
        self.status = Some(format!("Listening on port {port} — waiting for a device"));
        Ok(())
    }

    /// Stop the background threads. The accept loop polls the stop
    /// flag (100ms) and shuts any live session down; the announce
    /// loop exits within its sleep slices.
    pub(crate) fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop.store(true, Ordering::SeqCst);
        }
        if let Some(session) = self.live_session.take() {
            // shutdown() joins the session threads; keep that off
            // the UI thread.
            std::thread::spawn(move || session.shutdown());
        }
        self.session_rx = None;
        self.root = None;
        self.shared = None;
        self.port = None;
        self.events_rx = None;
        self.events_tx = None;
        self.presence = Presence::Off;
        self.progress = None;
        self.syncing_now = false;
        self.paused = false;
    }

    /// Pause: stop serving but remember the user asked for it, so
    /// the Settings page can offer Resume (the enabled setting
    /// itself stays on).
    pub(crate) fn pause(&mut self) {
        let root = self.root.clone();
        self.stop();
        self.paused = true;
        self.paused_for = root;
        self.status = Some("Paused".to_string());
    }

    /// Show a fresh pairing code (valid [`PAIRING_TTL`]). Replaces
    /// any code already on screen.
    pub(crate) fn begin_pairing(&mut self) {
        if let Some(shared) = &self.shared
            && let Ok(mut shared) = shared.lock()
        {
            shared.pairing = Some((
                vault_sync::crypto::generate_pairing_code(),
                Instant::now() + PAIRING_TTL,
            ));
        }
    }

    pub(crate) fn cancel_pairing(&mut self) {
        if let Some(shared) = &self.shared
            && let Ok(mut shared) = shared.lock()
        {
            shared.pairing = None;
        }
    }

    /// Pause bulk (large-file) transfers; small live edits keep
    /// flowing. Wired to the progress row's buttons.
    pub(crate) fn pause_transfers(&mut self) {
        self.control.pause();
    }

    pub(crate) fn resume_transfers(&mut self) {
        self.control.resume();
    }

    pub(crate) fn cancel_transfers(&mut self) {
        self.control.cancel();
        self.progress = None;
    }

    pub(crate) fn transfers_paused(&self) -> bool {
        self.control.is_paused()
    }

    /// Forget a paired device: its token stops working at once
    /// (live store while running, the file directly while off).
    pub(crate) fn forget_peer(&mut self, peer_id: &str, vault: Option<&Path>) {
        if let Some(shared) = &self.shared
            && let Ok(mut shared) = shared.lock()
        {
            shared.peers.retain(|peer| peer.peer_id != peer_id);
            shared.save_peers();
            return;
        }
        if let Some(vault) = vault {
            let mut shared = Shared {
                root: vault.to_path_buf(),
                pairing: None,
                peers: Shared::load_peers(vault),
            };
            shared.peers.retain(|peer| peer.peer_id != peer_id);
            shared.save_peers();
        }
    }

    /// "Sync now": discover for two seconds, connect to the first
    /// already-paired peer found, catch up, then stay live. Runs
    /// on a background thread; outcomes arrive as [`LanEvent`]s.
    /// Returns false when a sync is already in flight or sync is
    /// not running.
    pub(crate) fn sync_now(&mut self) -> bool {
        if self.syncing_now {
            return false;
        }
        let (Some(root), Some(shared), Some(events_tx)) = (
            self.root.clone(),
            self.shared.clone(),
            self.events_tx.clone(),
        ) else {
            return false;
        };
        let (session_tx, session_rx) = mpsc::channel::<LiveSession>();
        self.session_rx = Some(session_rx);
        self.syncing_now = true;
        self.presence = Presence::Connecting;
        self.status = Some("Searching for paired devices…".to_string());
        let device_name = self.device_name.clone();
        let own_id = device_id(&root);
        let control = self.control.clone();
        std::thread::spawn(move || {
            // On success the live session itself is handed back
            // (adopted in poll) and its Connected/Synced events
            // arrive through the forwarder; only failures need a
            // message here.
            if let Err(message) = sync_now_blocking(
                &root,
                &device_name,
                &own_id,
                &shared,
                &events_tx,
                control,
                session_tx,
            ) {
                let _ = events_tx.send(LanEvent::Error(message));
            }
        });
        true
    }

    /// Drain pending events, folding presence/progress/last-sync
    /// into the controller. Returns the events the app layer must
    /// act on (file reloads, notices) in arrival order.
    pub(crate) fn poll(&mut self) -> Vec<LanEvent> {
        if let Some(rx) = &self.session_rx
            && let Ok(session) = rx.try_recv()
        {
            self.live_session = Some(session);
        }
        let mut events = Vec::new();
        let Some(rx) = &self.events_rx else {
            return events;
        };
        while let Ok(event) = rx.try_recv() {
            match &event {
                LanEvent::Connected { peer_name } => {
                    self.presence = Presence::Connected(peer_name.clone());
                    self.status = Some(format!("Connected to {peer_name}"));
                }
                LanEvent::Disconnected => {
                    if self.is_running() {
                        self.presence = Presence::Searching;
                        self.status =
                            Some("Device disconnected — waiting for a device".to_string());
                    }
                    self.progress = None;
                }
                LanEvent::Progress { path, done, total } => {
                    self.progress = if done >= total {
                        None
                    } else {
                        Some((path.clone(), *done, *total))
                    };
                }
                LanEvent::SessionFinished(last) => {
                    self.last_sync = Some(last.clone());
                    self.status = Some(last.describe());
                    self.progress = None;
                    self.syncing_now = false;
                    if matches!(self.presence, Presence::Connecting) {
                        self.presence = Presence::Searching;
                    }
                }
                LanEvent::Paired { peer_name, last } => {
                    self.syncing_now = false;
                    self.last_sync = Some(last.clone());
                    self.status = Some(format!("Paired with {peer_name}"));
                    self.progress = None;
                }
                LanEvent::Error(message) => {
                    self.status = Some(message.clone());
                    self.syncing_now = false;
                    if matches!(self.presence, Presence::Connecting) {
                        self.presence = if self.is_running() {
                            Presence::Searching
                        } else {
                            Presence::Off
                        };
                    }
                }
                LanEvent::RemoteChanged { .. }
                | LanEvent::RemoteDeleted { .. }
                | LanEvent::Conflict { .. } => {}
            }
            events.push(event);
        }
        events
    }

    /// Screenshot seed: a believable populated state (paired phone,
    /// code on screen, connected, last result) without touching
    /// the network or the vault. In-memory only.
    pub(crate) fn seed_shot(&mut self, device_name: String) {
        self.device_name = device_name;
        self.root = Some(PathBuf::from("/vault"));
        self.port = Some(47474);
        self.presence = Presence::Connected("Pixel 9".to_string());
        self.status = Some("Connected to Pixel 9".to_string());
        self.last_sync = Some(LastSync {
            peer_name: "Pixel 9".to_string(),
            sent: 3,
            received: 12,
            deleted: 1,
            conflicts: 0,
            finished_at: unix_now(),
        });
        self.shared = Some(Arc::new(Mutex::new(Shared {
            root: PathBuf::from("/vault"),
            pairing: Some(("K7QX-4M2P".to_string(), Instant::now() + PAIRING_TTL)),
            peers: vec![PairedPeer {
                peer_id: "shot-peer".to_string(),
                name: "Pixel 9".to_string(),
                token: String::new(),
                last_seen: unix_now(),
            }],
        })));
    }
}

/// Build the per-connection auth provider for `serve_forever`.
///
/// The crate authenticates one credential per session, so the
/// provider hands back whichever credential the connecting peer
/// can prove: while a pairing code is on screen that code is the
/// credential (a paired peer reconnecting in that window simply
/// retries after pairing finishes — the code is consumed on use);
/// otherwise the most recently seen peer's token. With several
/// paired peers and no code up, tokens are tried newest-first
/// across successive connections — see the note in the report:
/// a provider that can offer *all* stored tokens at once needs a
/// crate-side change (`Auth` is a single credential today).
fn auth_provider(
    shared: Arc<Mutex<Shared>>,
) -> impl FnMut(&SocketAddr) -> Option<Auth> + Send + 'static {
    let mut token_cursor = 0usize;
    move |_peer_addr| {
        let shared = shared.lock().ok()?;
        if let Some(code) = shared.pairing_code() {
            return Some(Auth::pair(code));
        }
        if shared.peers.is_empty() {
            // Nothing paired and no code on screen: reject.
            return None;
        }
        // Newest first, rotating so every paired peer eventually
        // gets its token offered. The crate's provider gets no
        // hint which peer/mode is connecting, so with several
        // paired peers a reconnect may need a retry or two while
        // the rotation reaches its token (flagged in the report).
        let mut peers: Vec<&PairedPeer> = shared.peers.iter().collect();
        peers.sort_by_key(|peer| std::cmp::Reverse(peer.last_seen));
        let peer = peers[token_cursor % peers.len()];
        token_cursor += 1;
        hex_decode_32(&peer.token).map(Auth::token)
    }
}

/// Translate one crate event. `Summary`-carrying events also
/// persist the issued token / refresh the peer record here, on the
/// forwarder thread, so pairing survives even if the UI is busy.
fn translate(event: SyncEvent, shared: &Arc<Mutex<Shared>>) -> Option<LanEvent> {
    Some(match event {
        SyncEvent::Connected(peer) => LanEvent::Connected { peer_name: peer },
        SyncEvent::Disconnected => LanEvent::Disconnected,
        SyncEvent::RemoteChanged(path) => LanEvent::RemoteChanged { path },
        SyncEvent::RemoteDeleted(path) => LanEvent::RemoteDeleted { path },
        SyncEvent::Conflict(path, copy) => LanEvent::Conflict { path, copy },
        SyncEvent::Progress {
            path,
            done_bytes,
            total_bytes,
        } => LanEvent::Progress {
            path,
            done: done_bytes,
            total: total_bytes,
        },
        // The token also rides the Synced summary (with the peer
        // id needed to store it), so the bare event needs no UI.
        SyncEvent::PairedToken(_) => return None,
        SyncEvent::TransferCancelled(path) => LanEvent::Error(format!(
            "Transfer of {path} cancelled — it resumes on the next sync"
        )),
        SyncEvent::Synced(summary) => {
            let last = LastSync::from_summary(&summary);
            match record_session(shared, &summary) {
                Some(peer_name) => LanEvent::Paired { peer_name, last },
                None => LanEvent::SessionFinished(last),
            }
        }
    })
}

/// Persist what a finished session taught us: a freshly issued
/// pairing token, or a refreshed name/last-seen for a known peer.
/// Returns the peer name when this session *paired* a new device
/// (pairing code consumed).
fn record_session(shared: &Arc<Mutex<Shared>>, summary: &SyncSummary) -> Option<String> {
    let mut shared = shared.lock().ok()?;
    let mut paired = None;
    if let Some(token) = summary.paired_token {
        // Pairing succeeded: the code is single-use.
        shared.pairing = None;
        let record = PairedPeer {
            peer_id: summary.peer_device_id.clone(),
            name: summary.peer_device_name.clone(),
            token: hex_encode(&token),
            last_seen: unix_now(),
        };
        match shared
            .peers
            .iter_mut()
            .find(|peer| peer.peer_id == record.peer_id)
        {
            Some(existing) => *existing = record,
            None => shared.peers.push(record),
        }
        paired = Some(summary.peer_device_name.clone());
    } else if let Some(existing) = shared
        .peers
        .iter_mut()
        .find(|peer| peer.peer_id == summary.peer_device_id)
    {
        existing.name = summary.peer_device_name.clone();
        existing.last_seen = unix_now();
    }
    shared.save_peers();
    paired
}

/// The blocking half of "Sync now" (background thread):
/// discover, connect live to the first paired peer, hand the
/// session back for ownership. Catch-up counts and presence
/// arrive as events through the forwarder.
fn sync_now_blocking(
    root: &Path,
    device_name: &str,
    own_id: &str,
    shared: &Arc<Mutex<Shared>>,
    events_tx: &mpsc::Sender<LanEvent>,
    control: TransferControl,
    session_tx: mpsc::Sender<LiveSession>,
) -> Result<(), String> {
    let peers = vault_sync::discover(DISCOVER_TIMEOUT)
        .map_err(|error| format!("Discovery failed: {error}"))?;
    let paired: Vec<PairedPeer> = shared
        .lock()
        .map(|shared| shared.peers.clone())
        .unwrap_or_default();
    if paired.is_empty() {
        return Err(
            "No paired devices yet — show a pairing code and pair your phone first".to_string(),
        );
    }
    let Some((peer, record)) = pick_peer(&peers, &paired, own_id) else {
        return Err(
            "No paired device found on this network — check it is on the same Wi-Fi with \
             MindVault open"
                .to_string(),
        );
    };
    let token = hex_decode_32(&record.token)
        .ok_or_else(|| format!("Stored token for {} is corrupt; pair again", record.name))?;
    let (sync_tx, sync_rx) = mpsc::channel::<SyncEvent>();
    {
        let events_tx = events_tx.clone();
        let shared = Arc::clone(shared);
        std::thread::spawn(move || {
            while let Ok(event) = sync_rx.recv() {
                if let Some(event) = translate(event, &shared)
                    && events_tx.send(event).is_err()
                {
                    break;
                }
            }
        });
    }
    let session = vault_sync::connect_live_with_control(
        peer.addr,
        root,
        device_name,
        Auth::token(token),
        sync_tx,
        control,
    )
    .map_err(|error| format!("Sync with {} failed: {error}", record.name))?;
    // If the controller stopped meanwhile, dropping the session
    // here shuts it down (LiveSession's Drop).
    let _ = session_tx.send(session);
    Ok(())
}

/// First discovered peer that is already paired (and is not us).
fn pick_peer<'a>(
    discovered: &[Peer],
    paired: &'a [PairedPeer],
    own_id: &str,
) -> Option<(Peer, &'a PairedPeer)> {
    discovered
        .iter()
        .filter(|peer| peer.device_id != own_id)
        .find_map(|peer| {
            paired
                .iter()
                .find(|record| record.peer_id == peer.device_id)
                .map(|record| (peer.clone(), record))
        })
}

/// This vault's stable device id (the crate persists it in
/// `.mindvault/sync-state.json` on first session; read it back for
/// announce/discovery self-filtering). Falls back to a
/// process-stable placeholder before the first session creates it.
fn device_id(root: &Path) -> String {
    // Create + persist on first enable so announce/discovery use
    // the same id sessions will present (the crate would create
    // it on first session anyway).
    match vault_sync::SyncState::load(root) {
        Ok(mut state) => {
            let fresh = state.device_id.is_none();
            let id = state.ensure_device_id();
            if fresh {
                let _ = state.save(root);
            }
            id
        }
        Err(_) => "mindvault-desktop".to_string(),
    }
}

/// Default device name: the machine hostname, so the phone shows
/// something recognisable before the user renames it.
pub(crate) fn default_device_name() -> String {
    for key in ["HOSTNAME", "COMPUTERNAME"] {
        if let Ok(name) = std::env::var(key)
            && !name.trim().is_empty()
        {
            return name.trim().to_string();
        }
    }
    for path in ["/etc/hostname", "/proc/sys/kernel/hostname"] {
        if let Ok(name) = std::fs::read_to_string(path)
            && !name.trim().is_empty()
        {
            return name.trim().to_string();
        }
    }
    "MindVault desktop".to_string()
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}

fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn hex_decode_32(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (index, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(hex.get(index * 2..index * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer(id: &str, name: &str) -> Peer {
        Peer {
            device_id: id.to_string(),
            device_name: name.to_string(),
            addr: "192.168.1.20:47474".parse().expect("addr"),
            tcp_port: 47474,
        }
    }

    fn record(id: &str) -> PairedPeer {
        PairedPeer {
            peer_id: id.to_string(),
            name: id.to_string(),
            token: hex_encode(&[7u8; 32]),
            last_seen: 0,
        }
    }

    #[test]
    fn pick_peer_skips_self_and_unpaired() {
        let discovered = vec![
            peer("me", "Me"),
            peer("stranger", "Stranger"),
            peer("phone", "Phone"),
        ];
        let paired = vec![record("phone")];
        let (found, _) = pick_peer(&discovered, &paired, "me").expect("paired peer");
        assert_eq!(found.device_id, "phone");
        assert!(pick_peer(&discovered, &[], "me").is_none());
        assert!(pick_peer(&[peer("me", "Me")], &[record("me")], "me").is_none());
    }

    #[test]
    fn token_hex_round_trips_and_rejects_garbage() {
        let token = [0xabu8; 32];
        assert_eq!(hex_decode_32(&hex_encode(&token)), Some(token));
        assert_eq!(hex_decode_32(""), None);
        assert_eq!(hex_decode_32(&"zz".repeat(32)), None);
    }

    #[test]
    fn pairing_payload_carries_code_and_port() {
        let mut lan = LanSync::new();
        lan.seed_shot("desktop".to_string());
        assert_eq!(
            lan.pairing_payload().as_deref(),
            Some("mindvault://pair?code=K7QX-4M2P&port=47474")
        );
        assert_eq!(lan.paired_peers(None).len(), 1);
    }

    #[test]
    fn peers_persist_round_trip() {
        let root = std::env::temp_dir().join(format!("mindvault-lan-peers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut shared = Shared {
            root: root.clone(),
            pairing: None,
            peers: vec![record("phone")],
        };
        shared.save_peers();
        let loaded = Shared::load_peers(&root);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].peer_id, "phone");
        shared.peers.clear();
        shared.save_peers();
        assert!(Shared::load_peers(&root).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
