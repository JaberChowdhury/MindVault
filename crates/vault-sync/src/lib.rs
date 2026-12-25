//! MindVault LAN vault sync (desktop <-> mobile).
//!
//! Fastest-LAN design: one persistent TCP connection (`TCP_NODELAY`), binary
//! length-prefixed frames only — no HTTP, no JSON on the wire, no base64.
//! Plaintext frame = 1-byte message type + binary fields (little-endian
//! integers, length-prefixed strings/bytes, hashes as raw 32 bytes).
//! Encryption is ChaCha20 + HMAC-SHA256 encrypt-then-MAC with a
//! Noise-PSK-style handshake (pairing code or stored token). See the crate
//! README for the protocol description and the QUIC rationale.
//!
//! Layers:
//! - [`scan_vault`] / [`Manifest`]: content-addressed vault snapshot.
//! - [`SyncState`]: last-synced base hashes + deletion tombstones, persisted
//!   atomically in `<vault>/.mindvault/sync-state.json` (the only JSON here).
//! - [`plan`]: pure three-way planner (local vs remote vs base).
//! - [`run_server_session`] / [`run_client_session`]: one-shot two-way
//!   catch-up sync over an established [`std::net::TcpStream`].
//! - [`LiveSession`] via [`connect_live`] / [`serve_one_live`] /
//!   [`serve_forever`]: catch-up, then live push of edits/deletes on the
//!   same encrypted connection with [`SyncEvent`]s for UI live-reload.
//! - [`announce_loop`] / [`discover`]: UDP broadcast peer discovery.

// Protocol dispatch intentionally wildcard-rejects unexpected messages;
// enumerating every variant at every state-machine step adds no safety.
#![allow(clippy::wildcard_enum_match_arm)]

pub mod crypto;
pub mod discovery;
pub mod session;
pub mod wire;

pub use discovery::{DISCOVERY_PORT, Peer, announce_loop, announce_once, discover};
pub use session::{
    Auth, DEFAULT_TCP_PORT, LiveSession, Mode, SummaryCounts, SyncEvent, SyncSummary,
    TransferControl, connect_and_sync, connect_and_sync_with_control, connect_live,
    connect_live_with_control, run_client_session, run_server_session, serve_forever, serve_one,
    serve_one_live, serve_one_live_with_control, serve_one_with_control,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Crate result type.
pub type Result<T> = std::result::Result<T, Error>;

/// Errors from scanning, planning inputs, the wire, crypto and sessions.
#[derive(Debug)]
pub enum Error {
    /// Filesystem or socket I/O failure.
    Io(io::Error),
    /// A relative path tried to escape the vault (or touched a protected dir).
    InvalidPath(String),
    /// Handshake proof failed (wrong pairing code / token), or mode mismatch.
    AuthFailed,
    /// Malformed frame/message, unexpected message, hash mismatch, etc.
    Protocol(String),
    /// Frame MAC verification failed: tampered or corrupted ciphertext.
    MacMismatch,
    /// Frame counter was not the expected next counter (replay / reorder).
    Replay { expected: u64, got: u64 },
    /// Frame length exceeds the hard cap.
    FrameTooLarge(usize),
    /// Peer closed the connection (cleanly or mid-frame).
    Disconnected,
    /// The peer sent an `Error` message.
    PeerError(String),
    /// On-disk sync state could not be parsed.
    State(String),
    /// A bulk transfer was cancelled via [`TransferControl`]; the receiver
    /// keeps its partial file so a later session resumes where it stopped.
    Cancelled,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "io error: {e}"),
            Error::InvalidPath(p) => write!(f, "invalid vault-relative path: {p}"),
            Error::AuthFailed => write!(f, "authentication failed (wrong pairing code or token)"),
            Error::Protocol(m) => write!(f, "protocol error: {m}"),
            Error::MacMismatch => write!(f, "frame MAC verification failed"),
            Error::Replay { expected, got } => {
                write!(
                    f,
                    "frame counter replay/reorder: expected {expected}, got {got}"
                )
            }
            Error::FrameTooLarge(n) => write!(f, "frame too large: {n} bytes"),
            Error::Disconnected => write!(f, "peer disconnected"),
            Error::PeerError(m) => write!(f, "peer error: {m}"),
            Error::State(m) => write!(f, "sync state error: {m}"),
            Error::Cancelled => write!(f, "transfer cancelled"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        if e.kind() == io::ErrorKind::UnexpectedEof {
            Error::Disconnected
        } else {
            Error::Io(e)
        }
    }
}

// ---------------------------------------------------------------------------
// Manifest
// ---------------------------------------------------------------------------

/// One file in a vault snapshot. `path` is POSIX-style, vault-relative.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    pub path: String,
    /// Lowercase hex SHA-256 of the file contents.
    pub sha256: String,
    pub size: u64,
    pub mtime_ms: i64,
}

/// Content-addressed snapshot of a vault: path -> entry, sorted by path.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub files: BTreeMap<String, FileEntry>,
}

impl Manifest {
    pub fn get(&self, path: &str) -> Option<&FileEntry> {
        self.files.get(path)
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// path -> hash map, the shape stored as the sync base.
    pub fn hashes(&self) -> BTreeMap<String, String> {
        self.files
            .iter()
            .map(|(p, e)| (p.clone(), e.sha256.clone()))
            .collect()
    }
}

/// Files larger than this travel as 512 KiB chunks with resume + delta;
/// smaller files travel whole in one frame.
pub const BIG_FILE_BYTES: u64 = 1024 * 1024;
/// Chunk / delta-block size for big files.
pub const CHUNK_BYTES: usize = 512 * 1024;
/// Files larger than this are compressed (zlib, fast) if that shrinks them.
pub const COMPRESS_ABOVE_BYTES: usize = 256 * 1024;

/// A resumable partial big-file download, advertised in the manifest
/// exchange so the sender transmits only the missing chunks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartialInfo {
    pub path: String,
    /// Whole-file hash of the version being downloaded.
    pub hash: String,
    pub size: u64,
    pub mtime_ms: i64,
    pub chunk_count: u32,
    /// Bit i set = chunk i already present in the partial temp file.
    pub bitmap: Vec<u8>,
}

impl PartialInfo {
    pub fn has_chunk(&self, index: u32) -> bool {
        bitmap_has(&self.bitmap, index)
    }
    pub fn present_chunks(&self) -> u32 {
        (0..self.chunk_count).filter(|i| self.has_chunk(*i)).count() as u32
    }
}

pub(crate) fn bitmap_has(bitmap: &[u8], index: u32) -> bool {
    let byte = (index / 8) as usize;
    bitmap
        .get(byte)
        .map(|b| b & (1u8 << (index % 8)) != 0)
        .unwrap_or(false)
}

pub(crate) fn bitmap_set(bitmap: &mut [u8], index: u32) {
    let byte = (index / 8) as usize;
    if let Some(b) = bitmap.get_mut(byte) {
        *b |= 1u8 << (index % 8);
    }
}

pub(crate) fn chunk_count_for(size: u64) -> u32 {
    if size == 0 {
        return 0;
    }
    size.div_ceil(CHUNK_BYTES as u64) as u32
}

pub(crate) fn chunk_len(size: u64, index: u32) -> usize {
    let start = index as u64 * CHUNK_BYTES as u64;
    if start >= size {
        return 0;
    }
    std::cmp::min(CHUNK_BYTES as u64, size - start) as usize
}

/// Directory names never synced, at any depth.
const EXCLUDED_DIRS: [&str; 3] = [".mindvault", ".git", ".trash"];

fn is_temp_file(name: &str) -> bool {
    name.starts_with(".mindvault-tmp-")
        || name.ends_with(".tmp")
        || name.ends_with(".swp")
        || name.ends_with(".swo")
        || name.ends_with(".part")
        || name.ends_with('~')
}

/// Stat-only vault walk: (relative posix path, absolute path, size, mtime_ms).
/// Symlinks are not followed and symlink files are skipped, so a vault can
/// never leak files from outside itself through a link. Non-UTF-8 names are
/// skipped (paths travel as UTF-8 strings).
pub(crate) fn walk_vault(root: &Path) -> Result<Vec<(String, PathBuf, u64, i64)>> {
    let mut out = Vec::new();
    if !root.exists() {
        return Ok(out);
    }
    let mut stack: Vec<(PathBuf, String)> = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = stack.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(Error::Io(e)),
        };
        let mut items: Vec<_> = entries.collect();
        items.sort_by_key(|e| e.as_ref().map(|e| e.file_name()).unwrap_or_default());
        for item in items {
            let item = item?;
            let name = match item.file_name().into_string() {
                Ok(n) => n,
                Err(_) => continue,
            };
            let meta = match item.metadata() {
                Ok(m) => m,
                Err(_) => continue,
            };
            // DirEntry::metadata does not traverse symlinks.
            if meta.file_type().is_symlink() {
                continue;
            }
            let rel = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            if meta.is_dir() {
                if !EXCLUDED_DIRS.contains(&name.as_str()) {
                    stack.push((item.path(), rel));
                }
            } else if meta.is_file() && !is_temp_file(&name) {
                out.push((rel, item.path(), meta.len(), mtime_ms(&meta)));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// Snapshot a vault: hash every syncable file (streaming, 64 KiB chunks).
/// Excludes `.mindvault/`, `.git/`, `.trash/` at any depth and temp files.
pub fn scan_vault(root: &Path) -> Result<Manifest> {
    let mut files = BTreeMap::new();
    for (rel, abs, size, mtime) in walk_vault(root)? {
        // A file deleted mid-scan is simply absent from the snapshot; the
        // next scan / tombstone pass reconciles it.
        let sha256 = match hash_file(&abs) {
            Ok(h) => h,
            Err(Error::Io(e)) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        files.insert(
            rel.clone(),
            FileEntry {
                path: rel,
                sha256,
                size,
                mtime_ms: mtime,
            },
        );
    }
    Ok(Manifest { files })
}

pub(crate) fn mtime_ms(meta: &fs::Metadata) -> i64 {
    match meta.modified() {
        Ok(t) => system_time_ms(t),
        Err(_) => 0,
    }
}

pub(crate) fn system_time_ms(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_millis()).unwrap_or(i64::MAX),
        Err(e) => {
            let d = e.duration();
            -i64::try_from(d.as_millis()).unwrap_or(i64::MAX)
        }
    }
}

/// Current wall-clock time in milliseconds since the Unix epoch.
pub fn now_ms() -> i64 {
    system_time_ms(SystemTime::now())
}

/// `YYYY-MM-DD` (UTC) for a millisecond timestamp; used in conflict names.
pub fn date_str_utc(ms: i64) -> String {
    // Civil-from-days algorithm (Howard Hinnant), no chrono dependency.
    let days = ms.div_euclid(86_400_000);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

/// Hex SHA-256 of an in-memory buffer.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex_encode(&Sha256::digest(bytes))
}

pub(crate) fn hash_file(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_encode(&hasher.finalize()))
}

pub(crate) fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

/// Parse a 64-char hex SHA-256 into raw bytes.
pub(crate) fn hash_to_raw(hex: &str) -> Result<[u8; 32]> {
    let bytes = hex.as_bytes();
    if bytes.len() != 64 {
        return Err(Error::Protocol(format!("bad sha256 hex length: {hex}")));
    }
    let mut out = [0u8; 32];
    for i in 0..32 {
        let hi = hex_val(bytes[i * 2])?;
        let lo = hex_val(bytes[i * 2 + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Ok(out)
}

fn hex_val(b: u8) -> Result<u8> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(Error::Protocol("bad hex digit in sha256".to_string())),
    }
}

// ---------------------------------------------------------------------------
// Paths: validation + atomic apply/delete
// ---------------------------------------------------------------------------

/// Validate a vault-relative POSIX path received from a peer or caller.
/// Rejects absolute paths, `..`/`.`/empty components, backslashes, NUL, and
/// the protected top-level dirs (`.mindvault`, `.git`, `.trash`).
pub fn validate_rel_path(rel: &str) -> Result<()> {
    let bad = || Error::InvalidPath(rel.to_string());
    if rel.is_empty() || rel.len() > 4096 || rel.contains('\\') || rel.contains('\0') {
        return Err(bad());
    }
    if rel.starts_with('/') || rel.ends_with('/') {
        return Err(bad());
    }
    for (i, part) in rel.split('/').enumerate() {
        if part.is_empty() || part == "." || part == ".." {
            return Err(bad());
        }
        if i == 0 && EXCLUDED_DIRS.contains(&part) {
            return Err(bad());
        }
        if is_temp_file(part) {
            return Err(bad());
        }
    }
    // Belt and braces: the platform parser must also see only normal parts.
    for comp in Path::new(rel).components() {
        if !matches!(comp, Component::Normal(_)) {
            return Err(bad());
        }
    }
    Ok(())
}

fn safe_join(root: &Path, rel: &str) -> Result<PathBuf> {
    validate_rel_path(rel)?;
    let mut out = root.to_path_buf();
    for part in rel.split('/') {
        out.push(part);
    }
    Ok(out)
}

/// Ensure `parent` (after creation) really is inside `root`, defeating a
/// symlinked directory component pointing outside the vault.
fn check_parent_inside(root: &Path, parent: &Path) -> Result<()> {
    let root_canon = fs::canonicalize(root)?;
    let parent_canon = fs::canonicalize(parent)?;
    if parent_canon.starts_with(&root_canon) {
        Ok(())
    } else {
        Err(Error::InvalidPath(parent.display().to_string()))
    }
}

/// Atomically write `bytes` to `<root>/<rel>`: temp file in the same
/// directory, fsync, rename over the target. Creates parent directories.
pub fn apply_file(root: &Path, rel: &str, bytes: &[u8]) -> Result<()> {
    apply_file_with_mtime(root, rel, bytes, None)
}

/// [`apply_file`] plus restoring the sender's mtime (conflict resolution and
/// the live watcher's stat precheck both depend on stable mtimes).
pub fn apply_file_with_mtime(
    root: &Path,
    rel: &str,
    bytes: &[u8],
    mtime: Option<i64>,
) -> Result<()> {
    let dest = safe_join(root, rel)?;
    fs::create_dir_all(root)?;
    let parent = dest
        .parent()
        .ok_or_else(|| Error::InvalidPath(rel.to_string()))?;
    fs::create_dir_all(parent)?;
    check_parent_inside(root, parent)?;
    // If the destination itself is a symlink, rename replaces the link, not
    // the target — safe. A symlinked parent was rejected above.
    let tmp_name = format!(
        ".mindvault-tmp-{}",
        hex_encode(&crypto::random_bytes::<8>())
    );
    let tmp = parent.join(tmp_name);
    let write_result = (|| -> Result<()> {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        if let Some(ms) = mtime {
            let t = if ms >= 0 {
                UNIX_EPOCH + std::time::Duration::from_millis(ms as u64)
            } else {
                UNIX_EPOCH - std::time::Duration::from_millis(ms.unsigned_abs())
            };
            // Best effort: some filesystems reject old timestamps.
            let _ = f.set_modified(t);
        }
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, &dest)?;
        Ok(())
    })();
    if write_result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_result
}

/// Delete `<root>/<rel>` if present; prunes now-empty parent dirs up to the
/// vault root. Returns whether a file was removed.
pub fn delete_file(root: &Path, rel: &str) -> Result<bool> {
    let dest = safe_join(root, rel)?;
    let parent = dest
        .parent()
        .ok_or_else(|| Error::InvalidPath(rel.to_string()))?;
    if !dest.exists() && fs::symlink_metadata(&dest).is_err() {
        return Ok(false);
    }
    if parent.exists() {
        check_parent_inside(root, parent)?;
    }
    match fs::remove_file(&dest) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(Error::Io(e)),
    }
    // Prune empty parents (never the root itself).
    let root_canon = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut dir = parent.to_path_buf();
    while let Ok(canon) = fs::canonicalize(&dir) {
        if canon == root_canon || !canon.starts_with(&root_canon) {
            break;
        }
        if fs::remove_dir(&dir).is_err() {
            break;
        }
        match dir.parent() {
            Some(p) => dir = p.to_path_buf(),
            None => break,
        }
    }
    Ok(true)
}

/// Read a vault file by relative path (validated, symlink-escape checked).
pub fn read_vault_file(root: &Path, rel: &str) -> Result<Vec<u8>> {
    let path = safe_join(root, rel)?;
    let root_canon = fs::canonicalize(root)?;
    let file_canon = fs::canonicalize(&path)?;
    if !file_canon.starts_with(&root_canon) {
        return Err(Error::InvalidPath(rel.to_string()));
    }
    Ok(fs::read(&path)?)
}

/// `dir/note.md` -> `dir/note (conflict <device> <date>).md`.
/// Device/date are sanitized for filesystem use.
pub fn conflict_copy_name(rel: &str, device: &str, date_str: &str) -> String {
    let sanitize = |s: &str| -> String {
        s.chars()
            .map(|c| match c {
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0' => '-',
                c => c,
            })
            .collect::<String>()
            .trim()
            .to_string()
    };
    let device = sanitize(device);
    let date = sanitize(date_str);
    let (dir, file) = match rel.rfind('/') {
        Some(i) => (&rel[..=i], &rel[i + 1..]),
        None => ("", rel),
    };
    let (stem, ext) = match file.rfind('.') {
        // ".hidden" has no extension; "note.md" splits at the last dot.
        Some(i) if i > 0 => (&file[..i], &file[i..]),
        _ => (file, ""),
    };
    format!("{dir}{stem} (conflict {device} {date}){ext}")
}

// ---------------------------------------------------------------------------
// Sync state: base + tombstones
// ---------------------------------------------------------------------------

/// A recorded deletion, so deletes propagate instead of resurrecting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tombstone {
    pub deleted_at_ms: i64,
    /// Hash the file had when it was deleted (its last synced content).
    pub hash: String,
}

/// Persisted per-vault sync state (`<vault>/.mindvault/sync-state.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncState {
    /// path -> hash at last successful sync with any peer.
    #[serde(default)]
    pub base: BTreeMap<String, String>,
    #[serde(default)]
    pub tombstones: BTreeMap<String, Tombstone>,
    /// Stable per-vault device identity, generated on first use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
}

impl SyncState {
    pub fn state_path(root: &Path) -> PathBuf {
        root.join(".mindvault").join("sync-state.json")
    }

    /// Load state; a missing file means a fresh vault (default state).
    /// A corrupt file is an error — never silently wipe sync history.
    pub fn load(root: &Path) -> Result<SyncState> {
        let path = Self::state_path(root);
        match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| Error::State(format!("{}: {e}", path.display()))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(SyncState::default()),
            Err(e) => Err(Error::Io(e)),
        }
    }

    /// Persist atomically (temp + fsync + rename) inside `.mindvault/`.
    pub fn save(&self, root: &Path) -> Result<()> {
        let dir = root.join(".mindvault");
        fs::create_dir_all(&dir)?;
        let json = serde_json::to_vec(self)
            .map_err(|e| Error::State(format!("serialize sync state: {e}")))?;
        let tmp = dir.join(format!(
            ".mindvault-tmp-{}",
            hex_encode(&crypto::random_bytes::<8>())
        ));
        let result = (|| -> Result<()> {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(&json)?;
            f.sync_all()?;
            drop(f);
            fs::rename(&tmp, Self::state_path(root))?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result
    }

    /// This vault's stable device id, generating one if needed. The caller
    /// persists it via [`SyncState::save`] (sessions do).
    pub fn ensure_device_id(&mut self) -> String {
        if let Some(id) = &self.device_id {
            return id.clone();
        }
        let id = hex_encode(&crypto::random_bytes::<16>());
        self.device_id = Some(id.clone());
        id
    }

    /// Drop tombstones older than `max_age_ms` (bounds state growth; a peer
    /// offline longer than that may resurrect a deleted file, which is the
    /// safe failure direction).
    pub fn prune_tombstones(&mut self, now: i64, max_age_ms: i64) {
        self.tombstones
            .retain(|_, t| now.saturating_sub(t.deleted_at_ms) <= max_age_ms);
    }
}

/// Paths in `state.base` that are missing on disk become tombstones.
/// Returns how many new tombstones were recorded. Sessions call this before
/// scanning so offline deletions propagate on the next sync.
pub fn record_local_deletions(root: &Path, state: &mut SyncState) -> Result<usize> {
    let now = now_ms();
    let mut added = 0;
    for (path, hash) in &state.base {
        if state.tombstones.contains_key(path) {
            continue;
        }
        let abs = match safe_join(root, path) {
            Ok(p) => p,
            Err(_) => continue,
        };
        if !abs.exists() {
            state.tombstones.insert(
                path.clone(),
                Tombstone {
                    deleted_at_ms: now,
                    hash: hash.clone(),
                },
            );
            added += 1;
        }
    }
    Ok(added)
}

// ---------------------------------------------------------------------------
// Planner (pure)
// ---------------------------------------------------------------------------

/// Which side of a plan an action / conflict winner refers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Local,
    Remote,
}

/// One planned reconciliation step, from the local side's perspective.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Local content wins / is new: send it to the remote.
    SendFile(String),
    /// Remote content wins / is new: fetch it.
    RequestFile(String),
    /// Remote deleted it and local is unmodified: delete locally.
    DeleteLocal(String),
    /// Local deleted it and remote is unmodified: tell remote to delete.
    DeleteRemote(String),
    /// Both sides changed since base. Newer mtime wins the main path; the
    /// loser's content is preserved as a conflict copy on both sides.
    Conflict { path: String, winner: Side },
}

/// Pure three-way planner.
///
/// Rules: same hash = nothing; present on one side only with no tombstone =
/// copy across; one side only + other side's tombstone: unmodified holder
/// (hash == base) is deleted, modified-since-base holder wins and the
/// tombstone is cleared (never lose data), unknown-to-base holder is
/// deleted only if the tombstone is newer than its mtime; both present and
/// differing: the side that moved away from base wins, if both moved (or
/// neither matches base) it is a conflict, newer mtime winning the main
/// path (mtime ties break by hash order so both perspectives agree).
pub fn plan(
    local: &Manifest,
    remote: &Manifest,
    base: &BTreeMap<String, String>,
    local_tombstones: &BTreeMap<String, Tombstone>,
    remote_tombstones: &BTreeMap<String, Tombstone>,
) -> Vec<Action> {
    let mut paths: Vec<&String> = local.files.keys().chain(remote.files.keys()).collect();
    paths.sort();
    paths.dedup();
    let mut actions = Vec::new();
    for path in paths {
        let l = local.get(path);
        let r = remote.get(path);
        let base_hash = base.get(path);
        match (l, r) {
            (Some(l), Some(r)) => {
                if l.sha256 == r.sha256 {
                    continue;
                }
                if base_hash == Some(&l.sha256) {
                    actions.push(Action::RequestFile(path.clone()));
                } else if base_hash == Some(&r.sha256) {
                    actions.push(Action::SendFile(path.clone()));
                } else {
                    let winner = if l.mtime_ms != r.mtime_ms {
                        if l.mtime_ms > r.mtime_ms {
                            Side::Local
                        } else {
                            Side::Remote
                        }
                    } else if l.sha256 > r.sha256 {
                        Side::Local
                    } else {
                        Side::Remote
                    };
                    actions.push(Action::Conflict {
                        path: path.clone(),
                        winner,
                    });
                }
            }
            (Some(l), None) => match remote_tombstones.get(path) {
                None => actions.push(Action::SendFile(path.clone())),
                Some(tomb) => match base_hash {
                    // Modified since base: modification beats deletion.
                    Some(b) if *b != l.sha256 => actions.push(Action::SendFile(path.clone())),
                    // Unmodified since base: deletion propagates.
                    Some(_) => actions.push(Action::DeleteLocal(path.clone())),
                    // Never synced: newer of (file, deletion) wins.
                    None => {
                        if tomb.deleted_at_ms >= l.mtime_ms {
                            actions.push(Action::DeleteLocal(path.clone()));
                        } else {
                            actions.push(Action::SendFile(path.clone()));
                        }
                    }
                },
            },
            (None, Some(r)) => match local_tombstones.get(path) {
                None => actions.push(Action::RequestFile(path.clone())),
                Some(tomb) => match base_hash {
                    Some(b) if *b != r.sha256 => actions.push(Action::RequestFile(path.clone())),
                    Some(_) => actions.push(Action::DeleteRemote(path.clone())),
                    None => {
                        if tomb.deleted_at_ms >= r.mtime_ms {
                            actions.push(Action::DeleteRemote(path.clone()));
                        } else {
                            actions.push(Action::RequestFile(path.clone()));
                        }
                    }
                },
            },
            (None, None) => {}
        }
    }
    actions
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn entry(path: &str, hash: &str, mtime: i64) -> FileEntry {
        FileEntry {
            path: path.to_string(),
            sha256: hash.to_string(),
            size: 1,
            mtime_ms: mtime,
        }
    }

    fn manifest(entries: Vec<FileEntry>) -> Manifest {
        Manifest {
            files: entries.into_iter().map(|e| (e.path.clone(), e)).collect(),
        }
    }

    fn base(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(p, h)| (p.to_string(), h.to_string()))
            .collect()
    }

    fn tombs(pairs: &[(&str, i64, &str)]) -> BTreeMap<String, Tombstone> {
        pairs
            .iter()
            .map(|(p, at, h)| {
                (
                    p.to_string(),
                    Tombstone {
                        deleted_at_ms: *at,
                        hash: h.to_string(),
                    },
                )
            })
            .collect()
    }

    const EMPTY: &BTreeMap<String, Tombstone> = &BTreeMap::new();

    #[test]
    fn planner_copy_both_ways_and_same_hash() {
        let local = manifest(vec![entry("a.md", "ha", 10), entry("same.md", "hs", 10)]);
        let remote = manifest(vec![entry("b.md", "hb", 10), entry("same.md", "hs", 99)]);
        let actions = plan(&local, &remote, &base(&[]), EMPTY, EMPTY);
        assert_eq!(
            actions,
            vec![
                Action::SendFile("a.md".into()),
                Action::RequestFile("b.md".into())
            ]
        );
    }

    #[test]
    fn planner_base_wins() {
        // Local edited, remote still at base -> send. And mirror.
        let local = manifest(vec![entry("a.md", "new", 20), entry("b.md", "base", 10)]);
        let remote = manifest(vec![entry("a.md", "base", 10), entry("b.md", "new", 20)]);
        let actions = plan(
            &local,
            &remote,
            &base(&[("a.md", "base"), ("b.md", "base")]),
            EMPTY,
            EMPTY,
        );
        assert_eq!(
            actions,
            vec![
                Action::SendFile("a.md".into()),
                Action::RequestFile("b.md".into())
            ]
        );
    }

    #[test]
    fn planner_delete_propagation() {
        // Remote deleted a.md (tombstone), local unmodified -> DeleteLocal.
        // Local deleted b.md, remote unmodified -> DeleteRemote.
        let local = manifest(vec![entry("a.md", "ha", 10)]);
        let remote = manifest(vec![entry("b.md", "hb", 10)]);
        let actions = plan(
            &local,
            &remote,
            &base(&[("a.md", "ha"), ("b.md", "hb")]),
            &tombs(&[("b.md", 50, "hb")]),
            &tombs(&[("a.md", 50, "ha")]),
        );
        assert_eq!(
            actions,
            vec![
                Action::DeleteLocal("a.md".into()),
                Action::DeleteRemote("b.md".into())
            ]
        );
    }

    #[test]
    fn planner_delete_vs_modify_modified_wins() {
        // Remote deleted a.md, but local modified it since base -> send.
        // Local deleted b.md, but remote modified it since base -> request.
        let local = manifest(vec![entry("a.md", "edited", 60)]);
        let remote = manifest(vec![entry("b.md", "edited", 60)]);
        let actions = plan(
            &local,
            &remote,
            &base(&[("a.md", "ha"), ("b.md", "hb")]),
            &tombs(&[("b.md", 50, "hb")]),
            &tombs(&[("a.md", 50, "ha")]),
        );
        assert_eq!(
            actions,
            vec![
                Action::SendFile("a.md".into()),
                Action::RequestFile("b.md".into())
            ]
        );
    }

    #[test]
    fn planner_tombstone_vs_never_synced_uses_time() {
        let local = manifest(vec![entry("old.md", "h", 10), entry("new.md", "h", 100)]);
        let remote = manifest(vec![]);
        let actions = plan(
            &local,
            &remote,
            &base(&[]),
            EMPTY,
            &tombs(&[("old.md", 50, "h"), ("new.md", 50, "h")]),
        );
        assert_eq!(
            actions,
            vec![
                Action::SendFile("new.md".into()),
                Action::DeleteLocal("old.md".into())
            ]
        );
    }

    #[test]
    fn planner_conflict_newer_mtime_wins() {
        let local = manifest(vec![entry("a.md", "hl", 200), entry("b.md", "hl", 100)]);
        let remote = manifest(vec![entry("a.md", "hr", 100), entry("b.md", "hr", 200)]);
        let actions = plan(
            &local,
            &remote,
            &base(&[("a.md", "base"), ("b.md", "base")]),
            EMPTY,
            EMPTY,
        );
        assert_eq!(
            actions,
            vec![
                Action::Conflict {
                    path: "a.md".into(),
                    winner: Side::Local
                },
                Action::Conflict {
                    path: "b.md".into(),
                    winner: Side::Remote
                }
            ]
        );
        // No base at all (both created independently) is also a conflict.
        let actions = plan(&local, &remote, &base(&[]), EMPTY, EMPTY);
        assert_eq!(actions.len(), 2);
        assert!(matches!(actions[0], Action::Conflict { .. }));
    }

    #[test]
    fn conflict_name_and_date() {
        assert_eq!(
            conflict_copy_name("notes/a.md", "Pixel 8", "2026-12-25"),
            "notes/a (conflict Pixel 8 2026-12-25).md"
        );
        assert_eq!(
            conflict_copy_name("README", "a/b:c", "2026-01-01"),
            "README (conflict a-b-c 2026-01-01)"
        );
        assert_eq!(
            conflict_copy_name(".hidden", "dev", "2026-01-01"),
            ".hidden (conflict dev 2026-01-01)"
        );
        assert_eq!(date_str_utc(0), "1970-01-01");
        assert_eq!(date_str_utc(1_767_225_600_000), "2026-01-01");
    }

    #[test]
    fn path_validation() {
        for ok in ["a.md", "dir/sub/note.md", ".hidden", "a b.md"] {
            assert!(validate_rel_path(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "/etc/passwd",
            "../escape.md",
            "a/../b.md",
            "a//b.md",
            "./a.md",
            "a.md/",
            ".mindvault/sync-state.json",
            ".git/config",
            ".trash/x.md",
            "a\\b.md",
            "x.tmp",
        ] {
            assert!(validate_rel_path(bad).is_err(), "{bad}");
        }
    }
}
