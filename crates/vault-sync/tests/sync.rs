//! Integration tests: two temp vaults over loopback TCP.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stdout
)]

use std::fs;
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use vault_sync::{
    Auth, LiveSession, SyncEvent, SyncSummary, TransferControl, connect_and_sync, connect_live,
    serve_one, serve_one_live, serve_one_with_control,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);
/// Heavy (big-file / live) tests serialize: parallel debug-build crypto
/// and compression would otherwise starve each other's timing asserts.
static HEAVY: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn heavy_guard() -> std::sync::MutexGuard<'static, ()> {
    HEAVY.lock().unwrap_or_else(|e| e.into_inner())
}

struct TempVault(PathBuf);

impl TempVault {
    fn new(tag: &str) -> TempVault {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        // CARGO_TARGET_TMPDIR is on real disk; /tmp may be a small tmpfs
        // that a 64 MiB test file would overflow.
        let base = std::env::var_os("CARGO_TARGET_TMPDIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let dir = base.join(format!("vault-sync-test-{}-{tag}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        TempVault(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn write(&self, rel: &str, content: &[u8]) {
        let abs = self.0.join(rel);
        fs::create_dir_all(abs.parent().unwrap()).unwrap();
        fs::write(&abs, content).unwrap();
    }

    fn write_at(&self, rel: &str, content: &[u8], mtime_ms: i64) {
        self.write(rel, content);
        let f = fs::OpenOptions::new()
            .write(true)
            .open(self.0.join(rel))
            .unwrap();
        f.set_modified(UNIX_EPOCH + Duration::from_millis(mtime_ms as u64))
            .unwrap();
    }

    fn read(&self, rel: &str) -> Option<Vec<u8>> {
        fs::read(self.0.join(rel)).ok()
    }

    fn exists(&self, rel: &str) -> bool {
        self.0.join(rel).exists()
    }

    fn list(&self) -> Vec<String> {
        let manifest = vault_sync::scan_vault(&self.0).unwrap();
        manifest.files.keys().cloned().collect()
    }
}

impl Drop for TempVault {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn token_auth() -> Auth {
    Auth::token([42u8; 32])
}

/// One-shot sync: server vault A (thread) <-> client vault B.
fn sync_pair(a: &TempVault, b: &TempVault) -> (SyncSummary, SyncSummary) {
    sync_pair_auth(a, b, token_auth(), token_auth())
}

fn sync_pair_auth(
    a: &TempVault,
    b: &TempVault,
    auth_a: Auth,
    auth_b: Auth,
) -> (SyncSummary, SyncSummary) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    let root_a = a.path().to_path_buf();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        serve_one(stream, &root_a, "desktop", auth_a)
    });
    let client_summary = connect_and_sync(addr, b.path(), "phone", auth_b).unwrap();
    let server_summary = server.join().unwrap().unwrap();
    (server_summary, client_summary)
}

fn pseudo_random_bytes(len: usize, seed: u64) -> Vec<u8> {
    // xorshift64*: incompressible-enough deterministic bytes.
    let mut state = seed | 1;
    let mut out = Vec::with_capacity(len);
    while out.len() < len {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        let v = state.wrapping_mul(0x2545_F491_4F6C_DD1D);
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.truncate(len);
    out
}

#[test]
fn initial_sync_edit_and_delete() {
    let a = TempVault::new("a");
    let b = TempVault::new("b");
    a.write("notes/hello.md", b"# hello");
    a.write("notes/deep/nested.md", b"nested");
    b.write("phone-only.md", b"from phone");
    // Excluded dirs must not sync.
    a.write(".mindvault/secret.txt", b"nope");
    a.write(".git/config", b"nope");
    a.write("scratch.tmp", b"nope");

    let (sa, sb) = sync_pair(&a, &b);
    assert_eq!(b.read("notes/hello.md").unwrap(), b"# hello");
    assert_eq!(b.read("notes/deep/nested.md").unwrap(), b"nested");
    assert_eq!(a.read("phone-only.md").unwrap(), b"from phone");
    assert!(!b.exists(".git/config"));
    assert!(!b.exists("scratch.tmp"));
    assert_eq!(sa.received, 1);
    assert_eq!(sb.received, 2);
    assert_eq!(sa.peer_device_name, "phone");
    assert_eq!(sb.peer_device_name, "desktop");

    // Edit one side, sync: only that file moves.
    b.write("notes/hello.md", b"# hello v2");
    let (sa, sb) = sync_pair(&a, &b);
    assert_eq!(a.read("notes/hello.md").unwrap(), b"# hello v2");
    assert_eq!(sa.received, 1);
    assert_eq!(sb.sent, 1);
    assert_eq!(sa.sent, 0);

    // Delete one side, sync: deletion propagates, does not resurrect.
    fs::remove_file(a.path().join("notes/deep/nested.md")).unwrap();
    let (sa, _sb) = sync_pair(&a, &b);
    assert!(!b.exists("notes/deep/nested.md"));
    assert_eq!(sa.deleted, 1);
    // And stays deleted on the next sync.
    let (sa, sb) = sync_pair(&a, &b);
    assert!(!a.exists("notes/deep/nested.md"));
    assert!(!b.exists("notes/deep/nested.md"));
    assert_eq!(sa.sent + sa.received + sb.sent + sb.received, 0);
}

#[test]
fn delete_vs_modify_modified_wins() {
    let a = TempVault::new("a");
    let b = TempVault::new("b");
    a.write("note.md", b"original");
    sync_pair(&a, &b);
    // A deletes, B modifies since base: modification must win.
    fs::remove_file(a.path().join("note.md")).unwrap();
    b.write("note.md", b"modified on phone");
    sync_pair(&a, &b);
    assert_eq!(a.read("note.md").unwrap(), b"modified on phone");
    assert_eq!(b.read("note.md").unwrap(), b"modified on phone");
}

#[test]
fn both_edit_conflict_copies_on_both_sides() {
    let a = TempVault::new("a");
    let b = TempVault::new("b");
    let base_time = 1_700_000_000_000i64;
    a.write_at("note.md", b"base", base_time);
    sync_pair(&a, &b);
    // Both edit; B's edit is newer and must win the main path.
    a.write_at("note.md", b"desktop edit", base_time + 10_000);
    b.write_at("note.md", b"phone edit", base_time + 20_000);
    let (sa, sb) = sync_pair(&a, &b);
    assert_eq!(sa.conflicts, 1);
    assert_eq!(sb.conflicts, 1);
    assert_eq!(a.read("note.md").unwrap(), b"phone edit");
    assert_eq!(b.read("note.md").unwrap(), b"phone edit");
    // Loser preserved as a conflict copy on BOTH sides, same name.
    let copies_a: Vec<String> = a
        .list()
        .into_iter()
        .filter(|p| p.contains("conflict"))
        .collect();
    let copies_b: Vec<String> = b
        .list()
        .into_iter()
        .filter(|p| p.contains("conflict"))
        .collect();
    assert_eq!(copies_a.len(), 1, "a files: {:?}", a.list());
    assert_eq!(copies_a, copies_b);
    assert!(
        copies_a[0].contains("desktop"),
        "copy name: {}",
        copies_a[0]
    );
    assert_eq!(a.read(&copies_a[0]).unwrap(), b"desktop edit");
    assert_eq!(b.read(&copies_a[0]).unwrap(), b"desktop edit");
    // Next sync is clean (copies are in the base now).
    let (sa, sb) = sync_pair(&a, &b);
    assert_eq!(sa.sent + sa.received + sa.conflicts, 0);
    assert_eq!(sb.sent + sb.received + sb.conflicts, 0);
}

#[test]
fn pairing_token_flow_then_token_reconnect() {
    let a = TempVault::new("a");
    let b = TempVault::new("b");
    a.write("note.md", b"paired hello");
    let (sa, sb) = sync_pair_auth(
        &a,
        &b,
        Auth::pair("ABCD-EFGH"),
        Auth::pair("abcd efgh"), // normalization: case/separators ignored
    );
    let token_a = sa.paired_token.expect("server issues token");
    let token_b = sb.paired_token.expect("client receives token");
    assert_eq!(token_a, token_b);
    assert_eq!(b.read("note.md").unwrap(), b"paired hello");

    // Reconnect with the token.
    b.write("note.md", b"via token");
    let (sa, sb) = sync_pair_auth(&a, &b, Auth::token(token_a), Auth::token(token_b));
    assert!(sa.paired_token.is_none());
    assert!(sb.paired_token.is_none());
    assert_eq!(a.read("note.md").unwrap(), b"via token");
}

#[test]
fn wrong_pairing_code_rejected() {
    let a = TempVault::new("a");
    let b = TempVault::new("b");
    a.write("note.md", b"secret");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let root_a = a.path().to_path_buf();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        serve_one(stream, &root_a, "desktop", Auth::pair("AAAA-AAAA"))
    });
    let client = connect_and_sync(addr, b.path(), "phone", Auth::pair("BBBB-BBBB"));
    assert!(client.is_err(), "wrong code must be rejected");
    let server_result = server.join().unwrap();
    assert!(server_result.is_err(), "server must reject wrong code");
    assert!(!b.exists("note.md"));
}

// ---------------------------------------------------------------------------
// Live sessions
// ---------------------------------------------------------------------------

struct LivePair {
    a: LiveSession,
    b: LiveSession,
    events_a: mpsc::Receiver<SyncEvent>,
    events_b: mpsc::Receiver<SyncEvent>,
}

fn live_pair(a: &TempVault, b: &TempVault) -> LivePair {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx_a, events_a) = mpsc::channel();
    let (tx_b, events_b) = mpsc::channel();
    let root_a = a.path().to_path_buf();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        serve_one_live(stream, &root_a, "desktop", token_auth(), tx_a)
    });
    let b_session = connect_live(addr, b.path(), "phone", token_auth(), tx_b).unwrap();
    let a_session = server.join().unwrap().unwrap();
    LivePair {
        a: a_session,
        b: b_session,
        events_a,
        events_b,
    }
}

fn wait_for_event(
    rx: &mpsc::Receiver<SyncEvent>,
    timeout: Duration,
    mut pred: impl FnMut(&SyncEvent) -> bool,
) -> Option<SyncEvent> {
    let deadline = Instant::now() + timeout;
    loop {
        let remaining = deadline.checked_duration_since(Instant::now())?;
        match rx.recv_timeout(remaining) {
            Ok(event) => {
                if pred(&event) {
                    return Some(event);
                }
            }
            Err(_) => return None,
        }
    }
}

fn wait_until(timeout: Duration, mut pred: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if pred() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    pred()
}

#[test]
fn live_propagation_edit_and_delete() {
    let _heavy = heavy_guard();
    let a = TempVault::new("a");
    let b = TempVault::new("b");
    a.write("note.md", b"v1");
    let pair = live_pair(&a, &b);
    assert!(
        wait_for_event(&pair.events_b, Duration::from_secs(2), |e| {
            matches!(e, SyncEvent::Connected(_))
        })
        .is_some()
    );

    let started = Instant::now();
    a.write("note.md", b"v2 live edit");
    let event = wait_for_event(
        &pair.events_b,
        Duration::from_secs(3),
        |e| matches!(e, SyncEvent::RemoteChanged(p) if p == "note.md"),
    );
    assert!(event.is_some(), "edit event must arrive");
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "live edit took {:?}",
        started.elapsed()
    );
    assert_eq!(b.read("note.md").unwrap(), b"v2 live edit");

    // New file created on B appears on A.
    b.write("new-on-phone.md", b"hi desktop");
    assert!(wait_until(Duration::from_secs(3), || {
        a.read("new-on-phone.md").as_deref() == Some(b"hi desktop".as_slice())
    }));

    // Delete propagates with event.
    fs::remove_file(a.path().join("note.md")).unwrap();
    let event = wait_for_event(
        &pair.events_b,
        Duration::from_secs(3),
        |e| matches!(e, SyncEvent::RemoteDeleted(p) if p == "note.md"),
    );
    assert!(event.is_some(), "delete event must arrive");
    assert!(!b.exists("note.md"));

    pair.a.shutdown();
    pair.b.shutdown();
}

#[test]
fn live_simultaneous_edit_conflict_copy() {
    let _heavy = heavy_guard();
    let a = TempVault::new("a");
    let b = TempVault::new("b");
    let base_time = 1_700_000_000_000i64;
    a.write_at("note.md", b"base", base_time);
    let pair = live_pair(&a, &b);
    // Drain catch-up events.
    std::thread::sleep(Duration::from_millis(200));
    while pair.events_a.try_recv().is_ok() {}
    while pair.events_b.try_recv().is_ok() {}

    // Both edit within the same debounce window; A is newer and wins.
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    a.write_at("note.md", b"desktop simultaneous", now + 5_000);
    b.write_at("note.md", b"phone simultaneous", now);

    let converged = wait_until(Duration::from_secs(6), || {
        a.read("note.md").as_deref() == Some(b"desktop simultaneous".as_slice())
            && b.read("note.md").as_deref() == Some(b"desktop simultaneous".as_slice())
    });
    assert!(
        converged,
        "mains must converge to winner: a={:?} b={:?}",
        a.read("note.md"),
        b.read("note.md")
    );
    // Loser preserved on both sides.
    let has_copy = |v: &TempVault| {
        v.list().iter().any(|p| {
            p.contains("conflict") && v.read(p).as_deref() == Some(b"phone simultaneous".as_slice())
        })
    };
    assert!(
        wait_until(Duration::from_secs(3), || has_copy(&a) && has_copy(&b)),
        "conflict copies: a={:?} b={:?}",
        a.list(),
        b.list()
    );
    pair.a.shutdown();
    pair.b.shutdown();
}

#[test]
fn reconnect_catch_up_after_disconnect() {
    let _heavy = heavy_guard();
    let a = TempVault::new("a");
    let b = TempVault::new("b");
    a.write("note.md", b"v1");
    let pair = live_pair(&a, &b);
    pair.a.shutdown();
    pair.b.shutdown();
    std::thread::sleep(Duration::from_millis(200));

    // Edits while disconnected reconcile on reconnect.
    a.write("note.md", b"edited offline on desktop");
    b.write("offline-phone.md", b"made offline");
    let pair = live_pair(&a, &b);
    assert_eq!(b.read("note.md").unwrap(), b"edited offline on desktop");
    assert_eq!(a.read("offline-phone.md").unwrap(), b"made offline");
    pair.a.shutdown();
    pair.b.shutdown();
}

// ---------------------------------------------------------------------------
// Big files: chunking, resume, delta, priority
// ---------------------------------------------------------------------------

#[test]
fn big_file_chunked_sync() {
    let _heavy = heavy_guard();
    let a = TempVault::new("a");
    let b = TempVault::new("b");
    let data = pseudo_random_bytes(3 * 1024 * 1024 + 12345, 7);
    a.write("media/big.bin", &data);
    let (sa, sb) = sync_pair(&a, &b);
    assert_eq!(b.read("media/big.bin").unwrap(), data);
    assert_eq!(sa.sent, 1);
    assert_eq!(sb.received, 1);
    // No partial left behind.
    assert!(vault_sync::session::list_partials(b.path()).is_empty());
}

#[test]
fn delta_only_changed_blocks_sent() {
    let _heavy = heavy_guard();
    let a = TempVault::new("a");
    let b = TempVault::new("b");
    let mut data = pseudo_random_bytes(8 * 1024 * 1024, 11);
    a.write("big.bin", &data);
    sync_pair(&a, &b);
    assert_eq!(b.read("big.bin").unwrap(), data);

    // Change exactly one 512 KiB block (block 3) on A.
    for byte in &mut data[3 * 512 * 1024..4 * 512 * 1024] {
        *byte ^= 0x5a;
    }
    a.write("big.bin", &data);
    let (sa, _sb) = sync_pair(&a, &b);
    assert_eq!(b.read("big.bin").unwrap(), data);
    // One chunk (512 KiB) + slack, far below the 8 MiB file size.
    assert!(
        sa.bytes_sent <= 600 * 1024,
        "delta sent {} bytes for one changed block",
        sa.bytes_sent
    );
    println!(
        "delta bytes_sent={} for 8MiB file, 1 block changed",
        sa.bytes_sent
    );
}

#[test]
fn resume_after_cancel_mid_transfer() {
    let _heavy = heavy_guard();
    let a = TempVault::new("a");
    let b = TempVault::new("b");
    let data = pseudo_random_bytes(8 * 1024 * 1024, 23);
    a.write("big.bin", &data);

    // First attempt: cancel from the progress callback after some chunks.
    let control = TransferControl::new();
    let (progress_tx, progress_rx) = mpsc::channel::<SyncEvent>();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let root_a = a.path().to_path_buf();
    let server_control = control.clone();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        serve_one_with_control(
            stream,
            &root_a,
            "desktop",
            token_auth(),
            server_control,
            Some(progress_tx),
        )
    });
    let canceller = {
        std::thread::spawn(move || {
            // Wait until at least ~2 MiB reported sent, then cancel.
            while let Ok(event) = progress_rx.recv() {
                if let SyncEvent::Progress { done_bytes, .. } = event {
                    if done_bytes >= 2 * 1024 * 1024 {
                        control.cancel();
                        break;
                    }
                }
            }
        })
    };
    let client_result = connect_and_sync(addr, b.path(), "phone", token_auth());
    let server_result = server.join().unwrap();
    let _ = canceller.join();
    assert!(server_result.is_err(), "cancelled send must error");
    assert!(client_result.is_err(), "receiver sees abort");
    assert!(
        !b.exists("big.bin"),
        "partial must not be renamed into place"
    );
    let partials = vault_sync::session::list_partials(b.path());
    assert_eq!(partials.len(), 1, "partial kept for resume: {partials:?}");
    assert!(partials[0].present_chunks() > 0);
    println!(
        "resume: partial has {}/{} chunks",
        partials[0].present_chunks(),
        partials[0].chunk_count
    );

    // Reconnect: only missing chunks travel.
    let (sa, _sb) = sync_pair(&a, &b);
    assert_eq!(b.read("big.bin").unwrap(), data);
    assert!(
        sa.bytes_sent < data.len() as u64,
        "resume sent {} of {} bytes",
        sa.bytes_sent,
        data.len()
    );
    println!("resume bytes_sent={} of {}", sa.bytes_sent, data.len());
    assert!(vault_sync::session::list_partials(b.path()).is_empty());
}

#[test]
fn live_small_edit_latency_during_bulk_transfer() {
    let _heavy = heavy_guard();
    let a = TempVault::new("a");
    let b = TempVault::new("b");
    a.write("note.md", b"before");
    let pair = live_pair(&a, &b);
    std::thread::sleep(Duration::from_millis(200));
    while pair.events_b.try_recv().is_ok() {}

    // Start a 64 MiB bulk transfer A -> B, then edit a small file on A.
    let data = pseudo_random_bytes(64 * 1024 * 1024, 99);
    a.write("media/huge.bin", &data);
    // Wait until bulk is actually flowing (first progress on B or A).
    let bulk_started = wait_for_event(
        &pair.events_b,
        Duration::from_secs(30),
        |e| matches!(e, SyncEvent::Progress { path, done_bytes, .. } if path == "media/huge.bin" && *done_bytes > 0),
    );
    assert!(bulk_started.is_some(), "bulk transfer must start");

    let started = Instant::now();
    a.write("note.md", b"small edit during bulk");
    let event = wait_for_event(
        &pair.events_b,
        Duration::from_secs(5),
        |e| matches!(e, SyncEvent::RemoteChanged(p) if p == "note.md"),
    );
    let latency = started.elapsed();
    assert!(event.is_some(), "small edit must arrive during bulk");
    assert_eq!(b.read("note.md").unwrap(), b"small edit during bulk");
    println!("small-edit latency during 64MiB bulk: {latency:?}");
    // <1s is the release-build requirement (measured ~0.65s; the floor is
    // the 300ms poll + 500ms debounce). Debug crypto on a throttled VM
    // saturates CPU with bulk hashing/MAC, so allow more there.
    let budget = if cfg!(debug_assertions) {
        Duration::from_millis(2500)
    } else {
        Duration::from_secs(1)
    };
    assert!(
        latency < budget,
        "small edit latency {latency:?} must be < {budget:?} during bulk"
    );

    // Bulk completes intact afterwards.
    assert!(
        wait_until(Duration::from_secs(180), || {
            b.read("media/huge.bin").map(|d| d.len()) == Some(data.len())
        }),
        "bulk file must complete"
    );
    assert_eq!(b.read("media/huge.bin").unwrap(), data);
    pair.a.shutdown();
    pair.b.shutdown();
}

#[test]
fn pause_and_resume_bulk() {
    let _heavy = heavy_guard();
    let a = TempVault::new("a");
    let b = TempVault::new("b");
    a.write("note.md", b"v1");
    let pair = live_pair(&a, &b);
    pair.a.pause_transfers();
    let data = pseudo_random_bytes(4 * 1024 * 1024, 5);
    a.write("big.bin", &data);
    // While paused, bulk must not complete but small edits still flow.
    std::thread::sleep(Duration::from_millis(1200));
    assert!(!b.exists("big.bin"), "paused bulk must not land");
    a.write("note.md", b"small while paused");
    assert!(wait_until(Duration::from_secs(3), || {
        b.read("note.md").as_deref() == Some(b"small while paused".as_slice())
    }));
    pair.a.resume_transfers();
    assert!(wait_until(Duration::from_secs(180), || {
        b.read("big.bin").as_deref() == Some(data.as_slice())
    }));
    pair.a.shutdown();
    pair.b.shutdown();
}
