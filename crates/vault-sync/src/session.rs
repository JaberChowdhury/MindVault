//! Sessions: handshake, one-shot catch-up sync, and persistent live sync
//! with a priority writer scheduler (live/control/small frames preempt
//! between 512 KiB bulk chunks; both queues bounded for backpressure).

use crate::crypto::{
    self, FrameReader, FrameWriter, derive_psk, derive_session_keys, hmac_sha256, hmac_verify,
    proof_key, read_plain_frame, write_plain_frame,
};
use crate::wire::{Message, decode, encode};
use crate::{
    Action, BIG_FILE_BYTES, CHUNK_BYTES, COMPRESS_ABOVE_BYTES, Error, FileEntry, Manifest,
    PartialInfo, Result, Side, SyncState, Tombstone, apply_file_with_mtime, bitmap_has, bitmap_set,
    chunk_count_for, chunk_len, conflict_copy_name, date_str_utc, delete_file, hash_file,
    hex_encode, now_ms, plan, read_vault_file, record_local_deletions, scan_vault, sha256_hex,
    validate_rel_path, walk_vault,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fmt;
use std::fs;
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};

/// Default TCP port for the sync listener.
pub const DEFAULT_TCP_PORT: u16 = 42425;

const TOMBSTONE_MAX_AGE_MS: i64 = 90 * 24 * 3600 * 1000;
const WATCH_POLL: Duration = Duration::from_millis(300);
const WATCH_DEBOUNCE: Duration = Duration::from_millis(500);
const PING_INTERVAL: Duration = Duration::from_secs(5);
const DEAD_PEER_AFTER: Duration = Duration::from_secs(15);
const PRIORITY_QUEUE_CAP: usize = 256;
const BULK_QUEUE_CAP: usize = 8;

/// Authentication mode negotiated in the handshake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// First pairing with a human-typed code; server issues a token.
    Pair,
    /// Reconnect with the stored 32-byte token as the PSK.
    Token,
}

/// Credentials for a session. Pairing code on first contact, token after.
#[derive(Clone)]
pub enum Auth {
    Pair { code: String },
    Token([u8; 32]),
}

impl Auth {
    pub fn pair(code: impl Into<String>) -> Auth {
        Auth::Pair { code: code.into() }
    }

    pub fn token(token: [u8; 32]) -> Auth {
        Auth::Token(token)
    }

    pub fn mode(&self) -> Mode {
        match self {
            Auth::Pair { .. } => Mode::Pair,
            Auth::Token(_) => Mode::Token,
        }
    }

    fn psk(&self, client_salt: &[u8; 16], server_salt: &[u8; 16]) -> [u8; 32] {
        match self {
            Auth::Token(token) => *token,
            Auth::Pair { code } => {
                let mut salt = Vec::with_capacity(32);
                salt.extend_from_slice(client_salt);
                salt.extend_from_slice(server_salt);
                derive_psk(code, &salt)
            }
        }
    }
}

impl fmt::Debug for Auth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Auth::Pair { .. } => write!(f, "Auth::Pair {{ code: <redacted> }}"),
            Auth::Token(_) => write!(f, "Auth::Token(<redacted>)"),
        }
    }
}

/// Transfer counts exchanged in `Done`/`LiveBegin`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SummaryCounts {
    pub sent: u32,
    pub received: u32,
    pub deleted: u32,
    pub conflicts: u32,
}

/// Outcome of a catch-up sync, from this device's perspective.
/// `sent`/`received` count file payloads (a conflict loser sent for
/// preservation counts as sent); `deleted` counts deletions effected on
/// either side at this device's instruction or applied here;
/// `bytes_sent`/`bytes_received` count file-data bytes on the wire
/// (post-compression, chunk payloads only — the delta-test counter).
#[derive(Clone)]
pub struct SyncSummary {
    pub sent: u32,
    pub received: u32,
    pub deleted: u32,
    pub conflicts: u32,
    pub bytes_sent: u64,
    pub bytes_received: u64,
    /// Set in pair mode on both sides: persist this token for reconnects.
    pub paired_token: Option<[u8; 32]>,
    pub peer_device_id: String,
    pub peer_device_name: String,
}

impl fmt::Debug for SyncSummary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SyncSummary")
            .field("sent", &self.sent)
            .field("received", &self.received)
            .field("deleted", &self.deleted)
            .field("conflicts", &self.conflicts)
            .field("bytes_sent", &self.bytes_sent)
            .field("bytes_received", &self.bytes_received)
            .field("paired_token", &self.paired_token.map(|_| "<redacted>"))
            .field("peer_device_id", &self.peer_device_id)
            .field("peer_device_name", &self.peer_device_name)
            .finish()
    }
}

/// Events emitted by a live session for UI live-reload + presence.
#[derive(Clone)]
pub enum SyncEvent {
    /// Live session established with this peer (device name).
    Connected(String),
    /// Connection lost or shut down.
    Disconnected,
    /// A remote edit was applied at this path.
    RemoteChanged(String),
    /// A remote deletion was applied at this path.
    RemoteDeleted(String),
    /// Simultaneous edit: main path kept the winner, loser preserved at
    /// the conflict-copy path.
    Conflict(String, String),
    /// Big-file transfer progress (throttled to ~10/s per transfer).
    Progress {
        path: String,
        done_bytes: u64,
        total_bytes: u64,
    },
    /// Pairing completed; persist this token.
    PairedToken([u8; 32]),
    /// Initial catch-up finished with this summary.
    Synced(SyncSummary),
    /// A bulk transfer was cancelled; its partial is kept for resume.
    TransferCancelled(String),
}

impl fmt::Debug for SyncEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SyncEvent::Connected(p) => write!(f, "Connected({p:?})"),
            SyncEvent::Disconnected => write!(f, "Disconnected"),
            SyncEvent::RemoteChanged(p) => write!(f, "RemoteChanged({p:?})"),
            SyncEvent::RemoteDeleted(p) => write!(f, "RemoteDeleted({p:?})"),
            SyncEvent::Conflict(p, c) => write!(f, "Conflict({p:?}, {c:?})"),
            SyncEvent::Progress {
                path,
                done_bytes,
                total_bytes,
            } => write!(f, "Progress({path:?}, {done_bytes}/{total_bytes})"),
            SyncEvent::PairedToken(_) => write!(f, "PairedToken(<redacted>)"),
            SyncEvent::Synced(s) => write!(f, "Synced({s:?})"),
            SyncEvent::TransferCancelled(p) => write!(f, "TransferCancelled({p:?})"),
        }
    }
}

/// Pause/cancel handle for bulk (chunked) transfers. Pausing holds bulk
/// chunks in the scheduler while live/control/small frames keep flowing;
/// cancelling aborts in-flight bulk transfers (partials kept for resume)
/// and suppresses automatic retry of the same file version until
/// [`LiveSession::resume_transfers`] or the file changes again.
#[derive(Clone, Default)]
pub struct TransferControl {
    inner: Arc<ControlInner>,
}

#[derive(Default)]
struct ControlInner {
    paused: AtomicBool,
    cancel_gen: AtomicU64,
}

impl TransferControl {
    pub fn new() -> Self {
        TransferControl::default()
    }

    pub fn pause(&self) {
        self.inner.paused.store(true, Ordering::SeqCst);
    }

    pub fn resume(&self) {
        self.inner.paused.store(false, Ordering::SeqCst);
    }

    pub fn is_paused(&self) -> bool {
        self.inner.paused.load(Ordering::SeqCst)
    }

    pub fn cancel(&self) {
        self.inner.cancel_gen.fetch_add(1, Ordering::SeqCst);
        self.inner.paused.store(false, Ordering::SeqCst);
    }

    fn generation(&self) -> u64 {
        self.inner.cancel_gen.load(Ordering::SeqCst)
    }

    fn is_cancelled(&self, gen: u64) -> bool {
        self.generation() != gen
    }

    /// Block while paused; `Err(Cancelled)` if cancelled meanwhile.
    fn wait_if_paused(&self, gen: u64) -> Result<()> {
        while self.is_paused() {
            if self.is_cancelled(gen) {
                return Err(Error::Cancelled);
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        if self.is_cancelled(gen) {
            return Err(Error::Cancelled);
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Compression (flate2, zlib format, fast level; only when it shrinks)
// ---------------------------------------------------------------------------

fn maybe_compress(data: &[u8]) -> (bool, Vec<u8>) {
    if data.len() <= COMPRESS_ABOVE_BYTES {
        return (false, data.to_vec());
    }
    // Sample first: trying to compress incompressible data (media, already
    // compressed files) wastes serious CPU on the bulk path. If an 8 KiB
    // sample does not shrink meaningfully, send raw.
    {
        let sample = &data[..8192.min(data.len())];
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        if encoder.write_all(sample).is_ok() {
            if let Ok(compressed) = encoder.finish() {
                if compressed.len() * 20 >= sample.len() * 19 {
                    return (false, data.to_vec());
                }
            }
        }
    }
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    if encoder.write_all(data).is_err() {
        return (false, data.to_vec());
    }
    match encoder.finish() {
        Ok(compressed) if compressed.len() < data.len() => (true, compressed),
        _ => (false, data.to_vec()),
    }
}

fn decompress(data: &[u8], compressed: bool, orig_len: u64) -> Result<Vec<u8>> {
    if !compressed {
        if data.len() as u64 != orig_len {
            return Err(Error::Protocol(format!(
                "file data length {} != announced {orig_len}",
                data.len()
            )));
        }
        return Ok(data.to_vec());
    }
    let decoder = flate2::read::ZlibDecoder::new(data);
    let mut out = Vec::new();
    // Cap output at orig_len+1 so a zip bomb cannot expand unboundedly.
    decoder
        .take(orig_len.saturating_add(1))
        .read_to_end(&mut out)
        .map_err(|e| Error::Protocol(format!("decompress failed: {e}")))?;
    if out.len() as u64 != orig_len {
        return Err(Error::Protocol("decompressed length mismatch".into()));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Block hashes + partial downloads (resume / delta)
// ---------------------------------------------------------------------------

fn block_hash(block: &[u8]) -> [u8; 16] {
    let digest = Sha256::digest(block);
    let mut out = [0u8; 16];
    out.copy_from_slice(&digest[..16]);
    out
}

/// Stream a file once, returning per-block hashes only.
fn block_hashes_file(path: &Path) -> Result<(Vec<[u8; 16]>, u64)> {
    let mut file = fs::File::open(path)?;
    let mut blocks = Vec::new();
    let mut size = 0u64;
    let mut buf = vec![0u8; CHUNK_BYTES];
    loop {
        let mut filled = 0usize;
        while filled < CHUNK_BYTES {
            let n = file.read(&mut buf[filled..])?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        if filled == 0 {
            break;
        }
        blocks.push(block_hash(&buf[..filled]));
        size += filled as u64;
        if filled < CHUNK_BYTES {
            break;
        }
    }
    Ok((blocks, size))
}

/// Stream a file once, returning (whole-file hex hash, per-block hashes, size).
fn hash_file_blocks(path: &Path) -> Result<(String, Vec<[u8; 16]>, u64)> {
    let mut file = fs::File::open(path)?;
    let mut whole = Sha256::new();
    let mut blocks = Vec::new();
    let mut size = 0u64;
    let mut buf = vec![0u8; CHUNK_BYTES];
    loop {
        let mut filled = 0usize;
        while filled < CHUNK_BYTES {
            let n = file.read(&mut buf[filled..])?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        if filled == 0 {
            break;
        }
        whole.update(&buf[..filled]);
        blocks.push(block_hash(&buf[..filled]));
        size += filled as u64;
        if filled < CHUNK_BYTES {
            break;
        }
    }
    Ok((hex_encode(&whole.finalize()), blocks, size))
}

fn partial_dir(root: &Path) -> PathBuf {
    root.join(".mindvault").join("sync-partial")
}

fn partial_key(dest_rel: &str, hash: &str) -> String {
    let digest = sha256_hex(format!("{dest_rel}\0{hash}").as_bytes());
    digest[..32].to_string()
}

#[derive(Serialize, Deserialize)]
struct Sidecar {
    path: String,
    hash: String,
    size: u64,
    mtime_ms: i64,
    chunk_count: u32,
    bitmap_hex: String,
}

/// List resumable partial downloads in this vault (for manifest exchange).
pub fn list_partials(root: &Path) -> Vec<PartialInfo> {
    let dir = partial_dir(root);
    let mut out = Vec::new();
    let entries = match fs::read_dir(&dir) {
        Ok(e) => e,
        Err(_) => return out,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let sidecar: Sidecar = match fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
        {
            Some(s) => s,
            None => continue,
        };
        let part = path.with_extension("part");
        let part_ok = fs::metadata(&part)
            .map(|m| m.len() == sidecar.size)
            .unwrap_or(false);
        if !part_ok {
            continue;
        }
        let bitmap = (0..sidecar.bitmap_hex.len() / 2)
            .filter_map(|i| u8::from_str_radix(&sidecar.bitmap_hex[i * 2..i * 2 + 2], 16).ok())
            .collect();
        out.push(PartialInfo {
            path: sidecar.path,
            hash: sidecar.hash,
            size: sidecar.size,
            mtime_ms: sidecar.mtime_ms,
            chunk_count: sidecar.chunk_count,
            bitmap,
        });
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// Drop partials whose content is already the current main file.
fn cleanup_stale_partials(root: &Path, manifest: &Manifest) {
    for partial in list_partials(root) {
        let done = manifest
            .get(&partial.path)
            .map(|e| e.sha256 == partial.hash)
            .unwrap_or(false);
        if done {
            let key = partial_key(&partial.path, &partial.hash);
            let dir = partial_dir(root);
            let _ = fs::remove_file(dir.join(format!("{key}.part")));
            let _ = fs::remove_file(dir.join(format!("{key}.json")));
        }
    }
}

/// Receiver-side state for one chunked download: partial temp file in
/// `.mindvault/sync-partial/`, bitmap sidecar updated per chunk, delta
/// blocks pre-copied from the existing version, whole-hash verify +
/// atomic rename on finish.
struct PartialRecv {
    root: PathBuf,
    dest_rel: String,
    size: u64,
    mtime_ms: i64,
    hash: String,
    chunk_count: u32,
    bitmap: Vec<u8>,
    file: fs::File,
    part_path: PathBuf,
    sidecar_path: PathBuf,
    present_bytes: u64,
    last_progress: Instant,
}

impl PartialRecv {
    fn create(
        root: &Path,
        dest_rel: &str,
        size: u64,
        mtime_ms: i64,
        hash: &str,
        block_hashes: &[[u8; 16]],
    ) -> Result<PartialRecv> {
        validate_rel_path(dest_rel)?;
        let chunk_count = chunk_count_for(size);
        if block_hashes.len() != chunk_count as usize {
            return Err(Error::Protocol(format!(
                "block hash count {} != chunk count {chunk_count}",
                block_hashes.len()
            )));
        }
        let dir = partial_dir(root);
        fs::create_dir_all(&dir)?;
        let key = partial_key(dest_rel, hash);
        let part_path = dir.join(format!("{key}.part"));
        let sidecar_path = dir.join(format!("{key}.json"));
        let bitmap_len = (chunk_count as usize).div_ceil(8);

        // Resume: matching sidecar + full-size partial file.
        let resumed = (|| -> Option<(fs::File, Vec<u8>)> {
            let sidecar: Sidecar = serde_json::from_slice(&fs::read(&sidecar_path).ok()?).ok()?;
            if sidecar.path != dest_rel
                || sidecar.hash != hash
                || sidecar.size != size
                || sidecar.chunk_count != chunk_count
            {
                return None;
            }
            if fs::metadata(&part_path).ok()?.len() != size {
                return None;
            }
            let mut bitmap = vec![0u8; bitmap_len];
            for i in 0..bitmap_len {
                let hex = sidecar.bitmap_hex.get(i * 2..i * 2 + 2)?;
                bitmap[i] = u8::from_str_radix(hex, 16).ok()?;
            }
            let file = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&part_path)
                .ok()?;
            Some((file, bitmap))
        })();

        let (mut file, mut bitmap) = match resumed {
            Some(pair) => pair,
            None => {
                let file = fs::OpenOptions::new()
                    .create(true)
                    .truncate(true)
                    .read(true)
                    .write(true)
                    .open(&part_path)?;
                file.set_len(size)?;
                (file, vec![0u8; bitmap_len])
            }
        };

        // Delta: copy blocks whose hash already matches the existing
        // version at the destination, marking them present.
        let dest_abs = root.join(dest_rel);
        if let Ok(mut existing) = fs::File::open(&dest_abs) {
            let mut buf = vec![0u8; CHUNK_BYTES];
            for index in 0..chunk_count {
                if bitmap_has(&bitmap, index) {
                    continue;
                }
                let want = chunk_len(size, index);
                existing.seek(SeekFrom::Start(index as u64 * CHUNK_BYTES as u64))?;
                let mut filled = 0usize;
                while filled < want {
                    let n = existing.read(&mut buf[filled..want])?;
                    if n == 0 {
                        break;
                    }
                    filled += n;
                }
                if filled == want && block_hash(&buf[..want]) == block_hashes[index as usize] {
                    file.seek(SeekFrom::Start(index as u64 * CHUNK_BYTES as u64))?;
                    file.write_all(&buf[..want])?;
                    bitmap_set(&mut bitmap, index);
                }
            }
        }

        let present_bytes = (0..chunk_count)
            .filter(|i| bitmap_has(&bitmap, *i))
            .map(|i| chunk_len(size, i) as u64)
            .sum();
        let recv = PartialRecv {
            root: root.to_path_buf(),
            dest_rel: dest_rel.to_string(),
            size,
            mtime_ms,
            hash: hash.to_string(),
            chunk_count,
            bitmap,
            file,
            part_path,
            sidecar_path,
            present_bytes,
            last_progress: Instant::now() - Duration::from_secs(1),
        };
        recv.write_sidecar()?;
        Ok(recv)
    }

    fn write_sidecar(&self) -> Result<()> {
        let sidecar = Sidecar {
            path: self.dest_rel.clone(),
            hash: self.hash.clone(),
            size: self.size,
            mtime_ms: self.mtime_ms,
            chunk_count: self.chunk_count,
            bitmap_hex: hex_encode(&self.bitmap),
        };
        let json = serde_json::to_vec(&sidecar)
            .map_err(|e| Error::State(format!("serialize sidecar: {e}")))?;
        fs::write(&self.sidecar_path, json)?;
        Ok(())
    }

    fn write_chunk(&mut self, index: u32, data: &[u8]) -> Result<()> {
        if index >= self.chunk_count {
            return Err(Error::Protocol(format!(
                "chunk index {index} out of range {}",
                self.chunk_count
            )));
        }
        let want = chunk_len(self.size, index);
        if data.len() != want {
            return Err(Error::Protocol(format!(
                "chunk {index} length {} != expected {want}",
                data.len()
            )));
        }
        self.file
            .seek(SeekFrom::Start(index as u64 * CHUNK_BYTES as u64))?;
        self.file.write_all(data)?;
        if !bitmap_has(&self.bitmap, index) {
            bitmap_set(&mut self.bitmap, index);
            self.present_bytes += want as u64;
        }
        self.write_sidecar()
    }

    fn is_complete(&self) -> bool {
        (0..self.chunk_count).all(|i| bitmap_has(&self.bitmap, i))
    }

    /// Verify whole-file hash, then atomic rename into place.
    fn finish(self) -> Result<()> {
        if !self.is_complete() {
            return Err(Error::Protocol("file end before all chunks present".into()));
        }
        self.file.sync_all()?;
        let actual = hash_file(&self.part_path)?;
        if actual != self.hash {
            // Bitmap lied or disk corrupted: discard, next session re-sends.
            let _ = fs::remove_file(&self.part_path);
            let _ = fs::remove_file(&self.sidecar_path);
            return Err(Error::Protocol(format!(
                "whole-file hash mismatch for {}: {actual} != {}",
                self.dest_rel, self.hash
            )));
        }
        let dest = self.root.join(&self.dest_rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
            // Symlinked-parent escape check, same rule as apply_file.
            let root_canon = fs::canonicalize(&self.root)?;
            let parent_canon = fs::canonicalize(parent)?;
            if !parent_canon.starts_with(&root_canon) {
                return Err(Error::InvalidPath(self.dest_rel));
            }
        }
        // Restore mtime on the temp file so the rename carries it.
        if self.mtime_ms >= 0 {
            let t = std::time::UNIX_EPOCH + Duration::from_millis(self.mtime_ms as u64);
            let _ = self.file.set_modified(t);
        }
        drop(self.file);
        // Reopen handle placeholder is gone; rename the partial into place.
        fs::rename(&self.part_path, &dest)?;
        let _ = fs::remove_file(&self.sidecar_path);
        Ok(())
    }

    /// Keep the partial + sidecar for a later resume.
    fn abort(self) {
        let _ = self.write_sidecar();
        let _ = self.file.sync_all();
    }
}

// ---------------------------------------------------------------------------
// Encrypted connection + handshake
// ---------------------------------------------------------------------------

struct Conn {
    reader: FrameReader<BufReader<TcpStream>>,
    writer: FrameWriter<TcpStream>,
    peer_device_id: String,
    peer_device_name: String,
}

impl Conn {
    fn send(&mut self, msg: &Message) -> Result<()> {
        self.writer.send(&encode(msg)?)
    }

    fn recv(&mut self) -> Result<Message> {
        let bytes = self.reader.recv()?;
        match decode(&bytes)? {
            Message::Error { msg } => Err(Error::PeerError(msg)),
            msg => Ok(msg),
        }
    }

    fn set_read_timeout(&self, timeout: Option<Duration>) -> Result<()> {
        self.reader.get_ref().get_ref().set_read_timeout(timeout)?;
        Ok(())
    }
}

fn transcript_hash(hello: &[u8], ack: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(hello);
    h.update(ack);
    h.finalize().into()
}

fn handshake_client(
    stream: TcpStream,
    device_id: &str,
    device_name: &str,
    auth: &Auth,
) -> Result<Conn> {
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut writer = stream;
    let client_nonce = crypto::random_bytes::<32>();
    let client_salt = crypto::random_bytes::<16>();
    let hello = encode(&Message::Hello {
        device_id: device_id.to_string(),
        device_name: device_name.to_string(),
        mode: auth.mode(),
        nonce: client_nonce,
        salt: client_salt,
    })?;
    write_plain_frame(&mut writer, &hello)?;
    let ack_bytes = read_plain_frame(&mut reader)?;
    let (peer_id, peer_name, server_nonce, server_salt) = match decode(&ack_bytes)? {
        Message::HelloAck {
            device_id,
            device_name,
            mode,
            nonce,
            salt,
        } => {
            if mode != auth.mode() {
                return Err(Error::AuthFailed);
            }
            (device_id, device_name, nonce, salt)
        }
        Message::Error { .. } => return Err(Error::AuthFailed),
        _ => return Err(Error::Protocol("expected HelloAck".into())),
    };
    let psk = auth.psk(&client_salt, &server_salt);
    let proof = proof_key(&psk, &client_nonce, &server_nonce);
    let transcript = transcript_hash(&hello, &ack_bytes);
    let my_proof = hmac_sha256(&proof, &[b"client", &transcript]);
    write_plain_frame(&mut writer, &encode(&Message::Proof { mac: my_proof })?)?;
    let proof_bytes = read_plain_frame(&mut reader)?;
    match decode(&proof_bytes)? {
        Message::Proof { mac } => {
            if !hmac_verify(&proof, &[b"server", &transcript], &mac) {
                return Err(Error::AuthFailed);
            }
        }
        Message::Error { .. } => return Err(Error::AuthFailed),
        _ => return Err(Error::Protocol("expected Proof".into())),
    }
    let keys = derive_session_keys(&psk, &client_nonce, &server_nonce, true);
    let conn = Conn {
        reader: FrameReader::new(reader, keys.recv_enc, keys.recv_mac),
        writer: FrameWriter::new(writer, keys.send_enc, keys.send_mac),
        peer_device_id: peer_id,
        peer_device_name: peer_name,
    };
    conn.set_read_timeout(None)?;
    Ok(conn)
}

fn handshake_server(
    stream: TcpStream,
    device_id: &str,
    device_name: &str,
    auth: &Auth,
) -> Result<Conn> {
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut writer = stream;
    let hello_bytes = read_plain_frame(&mut reader)?;
    let (peer_id, peer_name, client_nonce, client_salt) = match decode(&hello_bytes)? {
        Message::Hello {
            device_id,
            device_name,
            mode,
            nonce,
            salt,
        } => {
            if mode != auth.mode() {
                let _ = write_plain_frame(
                    &mut writer,
                    &encode(&Message::Error {
                        msg: "auth mode mismatch".into(),
                    })?,
                );
                return Err(Error::AuthFailed);
            }
            (device_id, device_name, nonce, salt)
        }
        _ => return Err(Error::Protocol("expected Hello".into())),
    };
    let server_nonce = crypto::random_bytes::<32>();
    let server_salt = crypto::random_bytes::<16>();
    let ack = encode(&Message::HelloAck {
        device_id: device_id.to_string(),
        device_name: device_name.to_string(),
        mode: auth.mode(),
        nonce: server_nonce,
        salt: server_salt,
    })?;
    write_plain_frame(&mut writer, &ack)?;
    let psk = auth.psk(&client_salt, &server_salt);
    let proof = proof_key(&psk, &client_nonce, &server_nonce);
    let transcript = transcript_hash(&hello_bytes, &ack);
    let proof_bytes = read_plain_frame(&mut reader)?;
    let verified = match decode(&proof_bytes)? {
        Message::Proof { mac } => hmac_verify(&proof, &[b"client", &transcript], &mac),
        _ => false,
    };
    if !verified {
        let _ = write_plain_frame(
            &mut writer,
            &encode(&Message::Error {
                msg: "auth failed".into(),
            })?,
        );
        return Err(Error::AuthFailed);
    }
    let my_proof = hmac_sha256(&proof, &[b"server", &transcript]);
    write_plain_frame(&mut writer, &encode(&Message::Proof { mac: my_proof })?)?;
    let keys = derive_session_keys(&psk, &client_nonce, &server_nonce, false);
    let conn = Conn {
        reader: FrameReader::new(reader, keys.recv_enc, keys.recv_mac),
        writer: FrameWriter::new(writer, keys.send_enc, keys.send_mac),
        peer_device_id: peer_id,
        peer_device_name: peer_name,
    };
    conn.set_read_timeout(None)?;
    Ok(conn)
}

// ---------------------------------------------------------------------------
// Catch-up transfer helpers (synchronous, server-driven)
// ---------------------------------------------------------------------------

struct Ctx {
    counts: SummaryCounts,
    bytes_sent: u64,
    bytes_received: u64,
    paired_token: Option<[u8; 32]>,
    /// path -> hash deleted during this session.
    deletions: BTreeMap<String, String>,
    control: TransferControl,
    progress: Option<mpsc::Sender<SyncEvent>>,
    /// Final manifest tracked incrementally (start manifest +/- session
    /// changes) so finalize does not re-hash the whole vault.
    final_entries: BTreeMap<String, FileEntry>,
}

impl Ctx {
    fn emit_progress(&self, path: &str, done: u64, total: u64) {
        if let Some(tx) = &self.progress {
            let _ = tx.send(SyncEvent::Progress {
                path: path.to_string(),
                done_bytes: done,
                total_bytes: total,
            });
        }
    }
}

#[allow(dead_code)]
struct ReceivedInfo {
    path: String,
    dest: String,
    hash: String,
    mtime_ms: i64,
    size: u64,
    is_copy: bool,
}

/// Send one file (whole if <= 1 MiB, chunked with resume/delta if bigger).
/// `copy_name` set = destination is a conflict copy of `dest_path`.
#[allow(clippy::too_many_arguments)]
fn send_file_transfer(
    conn: &mut Conn,
    root: &Path,
    source_rel: &str,
    dest_path: &str,
    copy_name: Option<&str>,
    entry_hint: Option<&FileEntry>,
    ctx: &mut Ctx,
) -> Result<()> {
    validate_rel_path(source_rel)?;
    validate_rel_path(dest_path)?;
    if let Some(name) = copy_name {
        validate_rel_path(name)?;
    }
    let abs = root.join(source_rel);
    let meta = fs::metadata(&abs)?;
    let size = meta.len();
    let mtime_ms = crate::mtime_ms(&meta);
    if size <= BIG_FILE_BYTES {
        let bytes = read_vault_file(root, source_rel)?;
        let hash = sha256_hex(&bytes);
        let (compressed, data) = maybe_compress(&bytes);
        ctx.bytes_sent += data.len() as u64;
        let msg = match copy_name {
            Some(name) => Message::ConflictCopy {
                path: dest_path.to_string(),
                copy_name: name.to_string(),
                mtime_ms,
                hash,
                compressed,
                orig_len: bytes.len() as u64,
                data,
            },
            None => Message::FileData {
                path: dest_path.to_string(),
                mtime_ms,
                hash,
                compressed,
                orig_len: bytes.len() as u64,
                data,
            },
        };
        conn.send(&msg)?;
        if copy_name.is_none() {
            ctx.counts.sent += 1;
        }
        return Ok(());
    }

    // Chunked: advertise block hashes, receiver replies with have-bitmap
    // (resume partial + delta blocks), send only missing chunks.
    let (hash, block_hashes) = match entry_hint {
        Some(hint) if hint.size == size => {
            let (blocks, hashed_size) = block_hashes_file(&abs)?;
            if hashed_size != size {
                return Err(Error::Protocol(format!(
                    "{source_rel} changed while hashing"
                )));
            }
            (hint.sha256.clone(), blocks)
        }
        _ => {
            let (hash, blocks, hashed_size) = hash_file_blocks(&abs)?;
            if hashed_size != size {
                return Err(Error::Protocol(format!(
                    "{source_rel} changed while hashing"
                )));
            }
            (hash, blocks)
        }
    };
    let transfer_id = u32::from_le_bytes(crypto::random_bytes::<4>());
    conn.send(&Message::FileBegin {
        transfer_id,
        path: dest_path.to_string(),
        copy_name: copy_name.map(|s| s.to_string()),
        size,
        mtime_ms,
        hash,
        block_hashes,
    })?;
    let bitmap = loop {
        match conn.recv()? {
            Message::FileAccept {
                transfer_id: id,
                bitmap,
            } if id == transfer_id => break bitmap,
            Message::Ping { seq } => conn.send(&Message::Pong { seq })?,
            Message::FileAbort { .. } => return Err(Error::Cancelled),
            other => {
                return Err(Error::Protocol(format!(
                    "expected FileAccept, got {other:?}"
                )));
            }
        }
    };
    let gen = ctx.control.generation();
    let chunk_count = chunk_count_for(size);
    let mut done_bytes: u64 = (0..chunk_count)
        .filter(|i| bitmap_has(&bitmap, *i))
        .map(|i| chunk_len(size, i) as u64)
        .sum();
    ctx.emit_progress(dest_path, done_bytes, size);
    let mut file = fs::File::open(&abs)?;
    let mut last_progress = Instant::now();
    for index in 0..chunk_count {
        if bitmap_has(&bitmap, index) {
            continue;
        }
        if let Err(e) = ctx.control.wait_if_paused(gen) {
            let _ = conn.send(&Message::FileAbort { transfer_id });
            return Err(e);
        }
        let want = chunk_len(size, index);
        let mut buf = vec![0u8; want];
        file.seek(SeekFrom::Start(index as u64 * CHUNK_BYTES as u64))?;
        file.read_exact(&mut buf)?;
        let (compressed, data) = maybe_compress(&buf);
        ctx.bytes_sent += data.len() as u64;
        conn.send(&Message::FileChunk {
            transfer_id,
            index,
            compressed,
            data,
        })?;
        done_bytes += want as u64;
        if last_progress.elapsed() >= Duration::from_millis(100) || done_bytes == size {
            ctx.emit_progress(dest_path, done_bytes, size);
            last_progress = Instant::now();
        }
    }
    conn.send(&Message::FileEnd { transfer_id })?;
    loop {
        match conn.recv()? {
            Message::FileAck {
                transfer_id: id, ..
            } if id == transfer_id => break,
            Message::Ping { seq } => conn.send(&Message::Pong { seq })?,
            Message::FileAbort { .. } => return Err(Error::Cancelled),
            other => return Err(Error::Protocol(format!("expected FileAck, got {other:?}"))),
        }
    }
    if copy_name.is_none() {
        ctx.counts.sent += 1;
    }
    Ok(())
}

/// Receive one file transfer whose first message is `first`, applying it
/// atomically. `dest_override` redirects a main-path transfer to another
/// destination (conflict loser preservation).
fn recv_file_transfer(
    conn: &mut Conn,
    root: &Path,
    first: Message,
    dest_override: Option<&str>,
    ctx: &mut Ctx,
) -> Result<ReceivedInfo> {
    let info = recv_file_transfer_inner(conn, root, first, dest_override, ctx)?;
    ctx.final_entries.insert(
        info.dest.clone(),
        FileEntry {
            path: info.dest.clone(),
            sha256: info.hash.clone(),
            size: info.size,
            mtime_ms: info.mtime_ms,
        },
    );
    Ok(info)
}

fn recv_file_transfer_inner(
    conn: &mut Conn,
    root: &Path,
    first: Message,
    dest_override: Option<&str>,
    ctx: &mut Ctx,
) -> Result<ReceivedInfo> {
    match first {
        Message::FileData {
            path,
            mtime_ms,
            hash,
            compressed,
            orig_len,
            data,
        } => {
            ctx.bytes_received += data.len() as u64;
            let bytes = decompress(&data, compressed, orig_len)?;
            if sha256_hex(&bytes) != hash {
                return Err(Error::Protocol(format!("hash mismatch for {path}")));
            }
            let dest = dest_override.unwrap_or(&path).to_string();
            apply_file_with_mtime(root, &dest, &bytes, Some(mtime_ms))?;
            if dest == path {
                ctx.counts.received += 1;
            }
            Ok(ReceivedInfo {
                path,
                dest,
                hash,
                mtime_ms,
                size: orig_len,
                is_copy: false,
            })
        }
        Message::ConflictCopy {
            path,
            copy_name,
            mtime_ms,
            hash,
            compressed,
            orig_len,
            data,
        } => {
            ctx.bytes_received += data.len() as u64;
            let bytes = decompress(&data, compressed, orig_len)?;
            if sha256_hex(&bytes) != hash {
                return Err(Error::Protocol(format!(
                    "hash mismatch for conflict copy of {path}"
                )));
            }
            apply_file_with_mtime(root, &copy_name, &bytes, Some(mtime_ms))?;
            Ok(ReceivedInfo {
                path,
                dest: copy_name,
                hash,
                mtime_ms,
                size: orig_len,
                is_copy: true,
            })
        }
        Message::FileBegin {
            transfer_id,
            path,
            copy_name,
            size,
            mtime_ms,
            hash,
            block_hashes,
        } => {
            let is_copy = copy_name.is_some();
            let dest = match (dest_override, &copy_name) {
                (Some(d), _) => d.to_string(),
                (None, Some(name)) => name.clone(),
                (None, None) => path.clone(),
            };
            let mut partial =
                PartialRecv::create(root, &dest, size, mtime_ms, &hash, &block_hashes)?;
            conn.send(&Message::FileAccept {
                transfer_id,
                bitmap: partial.bitmap.clone(),
            })?;
            ctx.emit_progress(&path, partial.present_bytes, size);
            loop {
                match conn.recv()? {
                    Message::FileChunk {
                        transfer_id: id,
                        index,
                        compressed,
                        data,
                    } if id == transfer_id => {
                        ctx.bytes_received += data.len() as u64;
                        let want = chunk_len(size, index) as u64;
                        let plain = decompress(&data, compressed, want)?;
                        partial.write_chunk(index, &plain)?;
                        if partial.last_progress.elapsed() >= Duration::from_millis(100)
                            || partial.present_bytes == size
                        {
                            ctx.emit_progress(&path, partial.present_bytes, size);
                            partial.last_progress = Instant::now();
                        }
                    }
                    Message::FileEnd { transfer_id: id } if id == transfer_id => {
                        partial.finish()?;
                        conn.send(&Message::FileAck {
                            transfer_id,
                            applied_main: true,
                        })?;
                        break;
                    }
                    Message::FileAbort { transfer_id: id } if id == transfer_id => {
                        partial.abort();
                        return Err(Error::Cancelled);
                    }
                    Message::Ping { seq } => conn.send(&Message::Pong { seq })?,
                    other => {
                        partial.abort();
                        return Err(Error::Protocol(format!(
                            "unexpected message during chunked transfer: {other:?}"
                        )));
                    }
                }
            }
            if !is_copy && dest == path {
                ctx.counts.received += 1;
            }
            Ok(ReceivedInfo {
                path,
                dest,
                hash,
                mtime_ms,
                size,
                is_copy,
            })
        }
        other => Err(Error::Protocol(format!(
            "expected file transfer, got {other:?}"
        ))),
    }
}

/// Streaming copy inside the vault (conflict loser preservation for big
/// files without loading them into memory).
fn copy_vault_file(root: &Path, src_rel: &str, dst_rel: &str) -> Result<()> {
    validate_rel_path(src_rel)?;
    validate_rel_path(dst_rel)?;
    let src = root.join(src_rel);
    let dst = root.join(dst_rel);
    let parent = dst
        .parent()
        .ok_or_else(|| Error::InvalidPath(dst_rel.to_string()))?;
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(
        ".mindvault-tmp-{}",
        hex_encode(&crypto::random_bytes::<8>())
    ));
    let result = (|| -> Result<()> {
        fs::copy(&src, &tmp)?;
        let meta = fs::metadata(&src)?;
        if let Ok(f) = fs::File::open(&tmp) {
            if let Ok(t) = meta.modified() {
                let _ = f.set_modified(t);
            }
        }
        fs::rename(&tmp, &dst)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn unique_copy_name(
    path: &str,
    loser_device: &str,
    local: &Manifest,
    remote: &Manifest,
    chosen: &mut HashSet<String>,
) -> String {
    let date = date_str_utc(now_ms());
    let mut n = 1u32;
    loop {
        let candidate = if n == 1 {
            conflict_copy_name(path, loser_device, &date)
        } else {
            conflict_copy_name(path, &format!("{loser_device} {n}"), &date)
        };
        if local.get(&candidate).is_none()
            && remote.get(&candidate).is_none()
            && !chosen.contains(&candidate)
        {
            chosen.insert(candidate.clone());
            return candidate;
        }
        n += 1;
    }
}

/// Merge two bases. Agree -> that value; only one side knows the path ->
/// that value; both know it and disagree -> omit the path, so the planner
/// treats differing content as a conflict instead of silently picking a
/// winner from untrustworthy history (never lose data).
fn merge_bases(
    a: &BTreeMap<String, String>,
    b: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (path, hash) in a {
        match b.get(path) {
            Some(other) if other == hash => {
                out.insert(path.clone(), hash.clone());
            }
            Some(_) => {}
            None => {
                out.insert(path.clone(), hash.clone());
            }
        }
    }
    for (path, hash) in b {
        if !a.contains_key(path) {
            out.insert(path.clone(), hash.clone());
        }
    }
    out
}

fn merge_tombstones(
    a: &BTreeMap<String, Tombstone>,
    b: &BTreeMap<String, Tombstone>,
) -> BTreeMap<String, Tombstone> {
    let mut out = a.clone();
    for (path, tomb) in b {
        match out.get(path) {
            Some(existing) if existing.deleted_at_ms >= tomb.deleted_at_ms => {}
            _ => {
                out.insert(path.clone(), tomb.clone());
            }
        }
    }
    out
}

/// Final state after catch-up: base = final manifest, tombstones = seed
/// plus session deletions plus base paths now missing, minus present paths.
fn finalize_state(
    root: &Path,
    state: &mut SyncState,
    tombstone_seed: BTreeMap<String, Tombstone>,
    deletions: &BTreeMap<String, String>,
    known_base: &BTreeMap<String, String>,
    manifest: Manifest,
) -> Result<Manifest> {
    let mut tombstones = tombstone_seed;
    let now = now_ms();
    for (path, hash) in deletions {
        tombstones.insert(
            path.clone(),
            Tombstone {
                deleted_at_ms: now,
                hash: hash.clone(),
            },
        );
    }
    for (path, hash) in known_base {
        if manifest.get(path).is_none() && !tombstones.contains_key(path) {
            tombstones.insert(
                path.clone(),
                Tombstone {
                    deleted_at_ms: now,
                    hash: hash.clone(),
                },
            );
        }
    }
    tombstones.retain(|path, _| manifest.get(path).is_none());
    state.base = manifest.hashes();
    state.tombstones = tombstones;
    state.prune_tombstones(now, TOMBSTONE_MAX_AGE_MS);
    state.save(root)?;
    Ok(manifest)
}

struct Prepared {
    state: SyncState,
    manifest: Manifest,
    device_id: String,
}

fn prepare(root: &Path) -> Result<Prepared> {
    fs::create_dir_all(root)?;
    let mut state = SyncState::load(root)?;
    let device_id = state.ensure_device_id();
    record_local_deletions(root, &mut state)?;
    let manifest = scan_vault(root)?;
    cleanup_stale_partials(root, &manifest);
    Ok(Prepared {
        state,
        manifest,
        device_id,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Finish {
    OneShot,
    Live,
}

struct CatchUp {
    conn: Conn,
    summary: SyncSummary,
    state: SyncState,
    snapshot: Manifest,
}

fn summary_from(ctx: &Ctx, conn: &Conn) -> SyncSummary {
    SyncSummary {
        sent: ctx.counts.sent,
        received: ctx.counts.received,
        deleted: ctx.counts.deleted,
        conflicts: ctx.counts.conflicts,
        bytes_sent: ctx.bytes_sent,
        bytes_received: ctx.bytes_received,
        paired_token: ctx.paired_token,
        peer_device_id: conn.peer_device_id.clone(),
        peer_device_name: conn.peer_device_name.clone(),
    }
}

fn client_session(
    stream: TcpStream,
    root: &Path,
    device_name: &str,
    auth: &Auth,
    finish: Finish,
    control: TransferControl,
    progress: Option<mpsc::Sender<SyncEvent>>,
) -> Result<CatchUp> {
    let Prepared {
        mut state,
        manifest,
        device_id,
    } = prepare(root)?;
    let mut conn = handshake_client(stream, &device_id, device_name, auth)?;
    conn.send(&Message::ManifestMsg {
        manifest: manifest.clone(),
        base: state.base.clone(),
        tombstones: state.tombstones.clone(),
        partials: list_partials(root),
    })?;
    // Server's manifest: received for symmetry/future use; the server
    // drives the plan, so the client only needs to consume it.
    match conn.recv()? {
        Message::ManifestMsg { .. } => {}
        other => {
            return Err(Error::Protocol(format!(
                "expected ManifestMsg, got {other:?}"
            )));
        }
    }
    let mut ctx = Ctx {
        counts: SummaryCounts::default(),
        bytes_sent: 0,
        bytes_received: 0,
        paired_token: None,
        deletions: BTreeMap::new(),
        control,
        progress,
        final_entries: manifest.files.clone(),
    };
    let snapshot = loop {
        match conn.recv()? {
            msg @ (Message::FileData { .. }
            | Message::ConflictCopy { .. }
            | Message::FileBegin { .. }) => {
                let info = recv_file_transfer(&mut conn, root, msg, None, &mut ctx)?;
                if info.is_copy {
                    ctx.counts.conflicts += 1;
                }
            }
            Message::RequestFile { path } => {
                validate_rel_path(&path)?;
                send_file_transfer(
                    &mut conn,
                    root,
                    &path,
                    &path,
                    None,
                    manifest.get(&path),
                    &mut ctx,
                )?;
            }
            Message::Delete { path } => {
                validate_rel_path(&path)?;
                let hash = manifest
                    .get(&path)
                    .map(|e| e.sha256.clone())
                    .or_else(|| state.base.get(&path).cloned())
                    .unwrap_or_else(|| "0".repeat(64));
                delete_file(root, &path)?;
                ctx.counts.deleted += 1;
                ctx.final_entries.remove(&path);
                ctx.deletions.insert(path, hash);
            }
            Message::PairedToken { token } => {
                ctx.paired_token = Some(token);
            }
            Message::Ping { seq } => conn.send(&Message::Pong { seq })?,
            Message::Done { tombstones, .. } if finish == Finish::OneShot => {
                let known_base = state.base.clone();
                let snapshot = finalize_state(
                    root,
                    &mut state,
                    tombstones,
                    &ctx.deletions,
                    &known_base,
                    Manifest {
                        files: ctx.final_entries.clone(),
                    },
                )?;
                conn.send(&Message::Done {
                    counts: ctx.counts,
                    tombstones: state.tombstones.clone(),
                })?;
                break snapshot;
            }
            Message::LiveBegin { tombstones, .. } if finish == Finish::Live => {
                let known_base = state.base.clone();
                let snapshot = finalize_state(
                    root,
                    &mut state,
                    tombstones,
                    &ctx.deletions,
                    &known_base,
                    Manifest {
                        files: ctx.final_entries.clone(),
                    },
                )?;
                conn.send(&Message::LiveBegin {
                    counts: ctx.counts,
                    tombstones: state.tombstones.clone(),
                })?;
                break snapshot;
            }
            other => {
                return Err(Error::Protocol(format!(
                    "unexpected message in client session: {other:?}"
                )));
            }
        }
    };
    let summary = summary_from(&ctx, &conn);
    Ok(CatchUp {
        conn,
        summary,
        state,
        snapshot,
    })
}

fn server_session(
    stream: TcpStream,
    root: &Path,
    device_name: &str,
    auth: &Auth,
    finish: Finish,
    control: TransferControl,
    progress: Option<mpsc::Sender<SyncEvent>>,
) -> Result<CatchUp> {
    let Prepared {
        mut state,
        manifest: local,
        device_id,
    } = prepare(root)?;
    let mut conn = handshake_server(stream, &device_id, device_name, auth)?;
    let (remote, remote_base, remote_tombstones) = match conn.recv()? {
        Message::ManifestMsg {
            manifest,
            base,
            tombstones,
            partials: _,
        } => (manifest, base, tombstones),
        other => {
            return Err(Error::Protocol(format!(
                "expected ManifestMsg, got {other:?}"
            )));
        }
    };
    conn.send(&Message::ManifestMsg {
        manifest: local.clone(),
        base: state.base.clone(),
        tombstones: state.tombstones.clone(),
        partials: list_partials(root),
    })?;

    let merged_base = merge_bases(&state.base, &remote_base);
    let merged_tombstones = merge_tombstones(&state.tombstones, &remote_tombstones);
    let actions = plan(
        &local,
        &remote,
        &merged_base,
        &state.tombstones,
        &remote_tombstones,
    );

    let mut ctx = Ctx {
        counts: SummaryCounts::default(),
        bytes_sent: 0,
        bytes_received: 0,
        paired_token: None,
        deletions: BTreeMap::new(),
        control,
        progress,
        final_entries: local.files.clone(),
    };
    let mut chosen_copies: HashSet<String> = HashSet::new();

    for action in actions {
        match action {
            Action::SendFile(path) => {
                send_file_transfer(
                    &mut conn,
                    root,
                    &path,
                    &path,
                    None,
                    local.get(&path),
                    &mut ctx,
                )?;
            }
            Action::RequestFile(path) => {
                conn.send(&Message::RequestFile { path: path.clone() })?;
                let first = conn.recv()?;
                let info = recv_file_transfer(&mut conn, root, first, None, &mut ctx)?;
                if info.path != path {
                    return Err(Error::Protocol(format!(
                        "requested {path}, received {}",
                        info.path
                    )));
                }
            }
            Action::DeleteLocal(path) => {
                let hash = local
                    .get(&path)
                    .map(|e| e.sha256.clone())
                    .or_else(|| merged_base.get(&path).cloned())
                    .unwrap_or_else(|| "0".repeat(64));
                delete_file(root, &path)?;
                ctx.counts.deleted += 1;
                ctx.final_entries.remove(&path);
                ctx.deletions.insert(path, hash);
            }
            Action::DeleteRemote(path) => {
                let hash = remote
                    .get(&path)
                    .map(|e| e.sha256.clone())
                    .or_else(|| merged_base.get(&path).cloned())
                    .unwrap_or_else(|| "0".repeat(64));
                conn.send(&Message::Delete { path: path.clone() })?;
                ctx.counts.deleted += 1;
                ctx.deletions.insert(path, hash);
            }
            Action::Conflict { path, winner } => {
                ctx.counts.conflicts += 1;
                let loser_device = match winner {
                    Side::Local => conn.peer_device_name.clone(),
                    Side::Remote => device_name.to_string(),
                };
                let copy_name =
                    unique_copy_name(&path, &loser_device, &local, &remote, &mut chosen_copies);
                match winner {
                    Side::Local => {
                        // Fetch the loser's content into our conflict copy,
                        // send that copy back so the peer preserves it too,
                        // then overwrite the peer's main path with the winner.
                        conn.send(&Message::RequestFile { path: path.clone() })?;
                        let first = conn.recv()?;
                        recv_file_transfer(&mut conn, root, first, Some(&copy_name), &mut ctx)?;
                        let copy_entry = entry_for(root, &copy_name)?;
                        send_file_transfer(
                            &mut conn,
                            root,
                            &copy_name,
                            &path,
                            Some(&copy_name),
                            Some(&copy_entry),
                            &mut ctx,
                        )?;
                        send_file_transfer(
                            &mut conn,
                            root,
                            &path,
                            &path,
                            None,
                            local.get(&path),
                            &mut ctx,
                        )?;
                    }
                    Side::Remote => {
                        // Preserve our loser locally, send the copy to the
                        // peer, then fetch the winner over our main path.
                        copy_vault_file(root, &path, &copy_name)?;
                        let copy_entry = entry_for(root, &copy_name)?;
                        ctx.final_entries
                            .insert(copy_name.clone(), copy_entry.clone());
                        send_file_transfer(
                            &mut conn,
                            root,
                            &copy_name,
                            &path,
                            Some(&copy_name),
                            Some(&copy_entry),
                            &mut ctx,
                        )?;
                        conn.send(&Message::RequestFile { path: path.clone() })?;
                        let first = conn.recv()?;
                        recv_file_transfer(&mut conn, root, first, None, &mut ctx)?;
                    }
                }
            }
        }
    }

    if auth.mode() == Mode::Pair {
        let token = crypto::generate_token();
        conn.send(&Message::PairedToken { token })?;
        ctx.paired_token = Some(token);
    }

    // Tombstone seed for the client: merged + this session's deletions.
    // Both sides filter it against their final manifest in finalize_state.
    let mut seed = merged_tombstones.clone();
    let now = now_ms();
    for (path, hash) in &ctx.deletions {
        seed.insert(
            path.clone(),
            Tombstone {
                deleted_at_ms: now,
                hash: hash.clone(),
            },
        );
    }
    let finish_msg = match finish {
        Finish::OneShot => Message::Done {
            counts: ctx.counts,
            tombstones: seed,
        },
        Finish::Live => Message::LiveBegin {
            counts: ctx.counts,
            tombstones: seed,
        },
    };
    conn.send(&finish_msg)?;
    match conn.recv()? {
        Message::Done { .. } if finish == Finish::OneShot => {}
        Message::LiveBegin { .. } if finish == Finish::Live => {}
        other => {
            return Err(Error::Protocol(format!(
                "expected finish reply, got {other:?}"
            )));
        }
    }
    let snapshot = finalize_state(
        root,
        &mut state,
        merged_tombstones,
        &ctx.deletions,
        &merged_base,
        Manifest {
            files: ctx.final_entries.clone(),
        },
    )?;
    let summary = summary_from(&ctx, &conn);
    Ok(CatchUp {
        conn,
        summary,
        state,
        snapshot,
    })
}

// ---------------------------------------------------------------------------
// One-shot public API
// ---------------------------------------------------------------------------

/// Run the server side of a one-shot two-way sync on an accepted stream.
pub fn run_server_session(
    stream: TcpStream,
    root: &Path,
    device_name: &str,
    auth: Auth,
) -> Result<SyncSummary> {
    Ok(server_session(
        stream,
        root,
        device_name,
        &auth,
        Finish::OneShot,
        TransferControl::new(),
        None,
    )?
    .summary)
}

/// Run the client side of a one-shot two-way sync on a connected stream.
pub fn run_client_session(
    stream: TcpStream,
    root: &Path,
    device_name: &str,
    auth: Auth,
) -> Result<SyncSummary> {
    Ok(client_session(
        stream,
        root,
        device_name,
        &auth,
        Finish::OneShot,
        TransferControl::new(),
        None,
    )?
    .summary)
}

/// Connect to a peer and run a one-shot catch-up sync. This is also the
/// reconnect path: every reconnect re-runs the manifest exchange, so edits
/// made while disconnected reconcile here.
pub fn connect_and_sync(
    addr: SocketAddr,
    root: &Path,
    device_name: &str,
    auth: Auth,
) -> Result<SyncSummary> {
    connect_and_sync_with_control(addr, root, device_name, auth, TransferControl::new(), None)
}

/// [`connect_and_sync`] with a pause/cancel handle and progress events.
pub fn connect_and_sync_with_control(
    addr: SocketAddr,
    root: &Path,
    device_name: &str,
    auth: Auth,
    control: TransferControl,
    progress: Option<mpsc::Sender<SyncEvent>>,
) -> Result<SyncSummary> {
    let stream = TcpStream::connect(addr)?;
    stream.set_nodelay(true)?;
    Ok(client_session(
        stream,
        root,
        device_name,
        &auth,
        Finish::OneShot,
        control,
        progress,
    )?
    .summary)
}

/// Serve one accepted connection as a one-shot sync (server side).
pub fn serve_one(
    stream: TcpStream,
    root: &Path,
    device_name: &str,
    auth: Auth,
) -> Result<SyncSummary> {
    run_server_session(stream, root, device_name, auth)
}

/// [`serve_one`] with a pause/cancel handle and progress events.
pub fn serve_one_with_control(
    stream: TcpStream,
    root: &Path,
    device_name: &str,
    auth: Auth,
    control: TransferControl,
    progress: Option<mpsc::Sender<SyncEvent>>,
) -> Result<SyncSummary> {
    Ok(server_session(
        stream,
        root,
        device_name,
        &auth,
        Finish::OneShot,
        control,
        progress,
    )?
    .summary)
}

// ---------------------------------------------------------------------------
// Live session: priority scheduler + reader + watcher threads
// ---------------------------------------------------------------------------

struct Queues {
    priority: VecDeque<Vec<u8>>,
    bulk: VecDeque<(u64, Vec<u8>)>,
    closed: bool,
}

/// Single-writer priority scheduler. Live/control/small-file frames
/// (priority queue, cap 256) always preempt between bulk chunks (bulk
/// queue, cap 8 chunks = 4 MiB), so a small edit never waits behind a
/// big-file transfer and memory stays bounded under backpressure.
struct Scheduler {
    inner: Mutex<Queues>,
    cond: Condvar,
    control: TransferControl,
}

impl Scheduler {
    fn new(control: TransferControl) -> Scheduler {
        Scheduler {
            inner: Mutex::new(Queues {
                priority: VecDeque::new(),
                bulk: VecDeque::new(),
                closed: false,
            }),
            cond: Condvar::new(),
            control,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Queues> {
        match self.inner.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    fn push_priority(&self, frame: Vec<u8>) -> Result<()> {
        let mut q = self.lock();
        while q.priority.len() >= PRIORITY_QUEUE_CAP && !q.closed {
            q = match self.cond.wait(q) {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
        }
        if q.closed {
            return Err(Error::Disconnected);
        }
        q.priority.push_back(frame);
        self.cond.notify_all();
        Ok(())
    }

    fn try_push_priority(&self, frame: Vec<u8>) {
        let mut q = self.lock();
        if !q.closed && q.priority.len() < PRIORITY_QUEUE_CAP {
            q.priority.push_back(frame);
            self.cond.notify_all();
        }
    }

    fn push_bulk(&self, gen: u64, frame: Vec<u8>) -> Result<()> {
        let mut q = self.lock();
        loop {
            if q.closed {
                return Err(Error::Disconnected);
            }
            if self.control.is_cancelled(gen) {
                return Err(Error::Cancelled);
            }
            if q.bulk.len() < BULK_QUEUE_CAP {
                break;
            }
            let (guard, _) = match self.cond.wait_timeout(q, Duration::from_millis(50)) {
                Ok(pair) => pair,
                Err(poisoned) => poisoned.into_inner(),
            };
            q = guard;
        }
        q.bulk.push_back((gen, frame));
        self.cond.notify_all();
        Ok(())
    }

    fn close(&self) {
        let mut q = self.lock();
        q.closed = true;
        self.cond.notify_all();
    }

    /// Next frame to write: priority first; bulk only when not paused and
    /// not from a cancelled generation. `None` = closed and drained.
    fn pop(&self) -> Option<Vec<u8>> {
        let mut q = self.lock();
        loop {
            if let Some(frame) = q.priority.pop_front() {
                self.cond.notify_all();
                return Some(frame);
            }
            if !self.control.is_paused() {
                while let Some((gen, _)) = q.bulk.front() {
                    if self.control.is_cancelled(*gen) {
                        q.bulk.pop_front();
                    } else {
                        break;
                    }
                }
                if let Some((_, frame)) = q.bulk.pop_front() {
                    self.cond.notify_all();
                    return Some(frame);
                }
            }
            if q.closed && q.priority.is_empty() && (q.bulk.is_empty() || self.control.is_paused())
            {
                return None;
            }
            let (guard, _) = match self.cond.wait_timeout(q, Duration::from_millis(50)) {
                Ok(pair) => pair,
                Err(poisoned) => poisoned.into_inner(),
            };
            q = guard;
        }
    }
}

enum PendingReply {
    Accept(Vec<u8>),
    Ack(bool),
    Abort,
}

#[derive(Clone)]
enum LiveDecision {
    Normal,
    /// Incoming wins; preserve local loser at copy_name before applying.
    IncomingWins {
        copy_name: String,
    },
    /// Local wins; incoming content lands at copy_name, winner re-sent.
    LocalWins {
        copy_name: String,
    },
}

struct LiveReceiver {
    partial: PartialRecv,
    path: String,
    copy_name: Option<String>,
    decision: LiveDecision,
    hash: String,
    mtime_ms: i64,
    size: u64,
}

struct LiveShared {
    root: PathBuf,
    device_name: String,
    peer_device_name: String,
    scheduler: Arc<Scheduler>,
    control: TransferControl,
    events: mpsc::Sender<SyncEvent>,
    state: Mutex<SyncState>,
    state_dirty: AtomicBool,
    snapshot: Mutex<BTreeMap<String, FileEntry>>,
    /// path -> (size, mtime_ms, hash) for watcher stat precheck.
    stat_cache: Mutex<BTreeMap<String, (u64, i64, String)>>,
    pending: Mutex<HashMap<u32, mpsc::Sender<PendingReply>>>,
    /// path -> hash pushed locally but not yet agreed by the peer. Base
    /// only advances on the peer's Applied/FileAck, so an in-flight
    /// simultaneous edit is still detected as a conflict.
    pending_local: Mutex<HashMap<String, String>>,
    chunk_acks: Mutex<HashMap<(u32, u32), mpsc::Sender<()>>>,
    receivers: Mutex<HashMap<u32, LiveReceiver>>,
    in_flight: Mutex<HashSet<(String, String)>>,
    cancelled: Mutex<HashSet<(String, String)>>,
    stop: Arc<AtomicBool>,
    connected: Arc<AtomicBool>,
    last_recv: Mutex<Instant>,
    bytes_sent: AtomicU64,
    bytes_received: AtomicU64,
    big_send_lock: Mutex<()>,
    transfer_counter: AtomicU32,
    socket: TcpStream,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    match m.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    }
}

impl LiveShared {
    fn send_priority(&self, msg: &Message) -> Result<()> {
        self.scheduler.push_priority(encode(msg)?)
    }

    fn emit(&self, event: SyncEvent) {
        let _ = self.events.send(event);
    }

    /// Record a path as synced at this content (base + snapshot + stat cache).
    fn mark_synced(&self, path: &str, hash: &str, size: u64, mtime_ms: i64) {
        lock(&self.snapshot).insert(
            path.to_string(),
            FileEntry {
                path: path.to_string(),
                sha256: hash.to_string(),
                size,
                mtime_ms,
            },
        );
        lock(&self.stat_cache).insert(path.to_string(), (size, mtime_ms, hash.to_string()));
        lock(&self.state)
            .base
            .insert(path.to_string(), hash.to_string());
        self.state_dirty.store(true, Ordering::SeqCst);
    }

    /// Record local content as known (snapshot + stat cache) without
    /// advancing the agreed base.
    fn mark_known(&self, path: &str, hash: &str, size: u64, mtime_ms: i64) {
        lock(&self.snapshot).insert(
            path.to_string(),
            FileEntry {
                path: path.to_string(),
                sha256: hash.to_string(),
                size,
                mtime_ms,
            },
        );
        lock(&self.stat_cache).insert(path.to_string(), (size, mtime_ms, hash.to_string()));
    }

    fn flush_state(&self) {
        if self.state_dirty.swap(false, Ordering::SeqCst) {
            let state = lock(&self.state).clone();
            if state.save(&self.root).is_err() {
                self.state_dirty.store(true, Ordering::SeqCst);
            }
        }
    }

    fn save_state_now(&self) {
        let state = lock(&self.state).clone();
        let _ = state.save(&self.root);
        self.state_dirty.store(false, Ordering::SeqCst);
    }
}

/// Decide how an incoming main-path file interacts with local content.
/// Local dirty (hash differs from base) + different incoming hash is a
/// simultaneous edit: deterministic winner by (mtime, hash), loser always
/// preserved as a conflict copy — never a silent overwrite.
fn decide_live(
    shared: &LiveShared,
    path: &str,
    incoming_hash: &str,
    incoming_mtime: i64,
) -> LiveDecision {
    let abs = shared.root.join(path);
    let meta = match fs::metadata(&abs) {
        Ok(m) if m.is_file() => m,
        _ => return LiveDecision::Normal,
    };
    let local_mtime = crate::mtime_ms(&meta);
    let cached = lock(&shared.stat_cache).get(path).cloned();
    let local_hash = match cached {
        Some((size, mtime, hash)) if size == meta.len() && mtime == local_mtime => hash,
        _ => match hash_file(&abs) {
            Ok(h) => h,
            Err(_) => return LiveDecision::Normal,
        },
    };
    if local_hash == incoming_hash {
        return LiveDecision::Normal;
    }
    let base_hash = lock(&shared.state).base.get(path).cloned();
    let pending = lock(&shared.pending_local).get(path).cloned();
    if base_hash.as_deref() == Some(local_hash.as_str())
        && pending.as_deref() != Some(local_hash.as_str())
    {
        return LiveDecision::Normal;
    }
    // Both sides moved since base (or no base): conflict.
    let date = date_str_utc(now_ms());
    if (incoming_mtime, incoming_hash) > (local_mtime, local_hash.as_str()) {
        LiveDecision::IncomingWins {
            copy_name: unique_live_copy_name(shared, path, &shared.device_name, &date),
        }
    } else {
        LiveDecision::LocalWins {
            copy_name: unique_live_copy_name(shared, path, &shared.peer_device_name, &date),
        }
    }
}

fn unique_live_copy_name(shared: &LiveShared, path: &str, device: &str, date: &str) -> String {
    let mut n = 1u32;
    loop {
        let candidate = if n == 1 {
            conflict_copy_name(path, device, date)
        } else {
            conflict_copy_name(path, &format!("{device} {n}"), date)
        };
        if !shared.root.join(&candidate).exists()
            && !lock(&shared.snapshot).contains_key(&candidate)
        {
            return candidate;
        }
        n += 1;
    }
}

/// Push a local file to the peer: small files go straight to the priority
/// queue; big files spawn a sender thread feeding the bulk queue so the
/// watcher (and therefore small edits) never blocks behind them.
fn push_file_live(
    shared: &Arc<LiveShared>,
    path: &str,
    entry: &FileEntry,
    copy_name: Option<String>,
) {
    if entry.size > BIG_FILE_BYTES {
        let key = (path.to_string(), entry.sha256.clone());
        {
            let mut in_flight = lock(&shared.in_flight);
            if in_flight.contains(&key) {
                return;
            }
            in_flight.insert(key);
        }
        // Mark known immediately: otherwise every watcher reconcile would
        // re-hash the whole big file (stat cache miss) and block small
        // edits behind it. Base still only advances on the peer's ack.
        if copy_name.is_none() {
            shared.mark_known(path, &entry.sha256, entry.size, entry.mtime_ms);
            lock(&shared.pending_local).insert(path.to_string(), entry.sha256.clone());
        }
        let shared = Arc::clone(shared);
        let path = path.to_string();
        let entry = entry.clone();
        std::thread::spawn(move || {
            big_sender_thread(&shared, &path, &entry, copy_name);
        });
        return;
    }
    let source = copy_name.clone().unwrap_or_else(|| path.to_string());
    let bytes = match read_vault_file(&shared.root, &source) {
        Ok(b) => b,
        Err(_) => return,
    };
    if sha256_hex(&bytes) != entry.sha256 {
        return; // changed under us; next poll reconciles
    }
    let (compressed, data) = maybe_compress(&bytes);
    shared
        .bytes_sent
        .fetch_add(data.len() as u64, Ordering::SeqCst);
    let msg = match &copy_name {
        Some(name) => Message::ConflictCopy {
            path: path.to_string(),
            copy_name: name.clone(),
            mtime_ms: entry.mtime_ms,
            hash: entry.sha256.clone(),
            compressed,
            orig_len: bytes.len() as u64,
            data,
        },
        None => Message::FileData {
            path: path.to_string(),
            mtime_ms: entry.mtime_ms,
            hash: entry.sha256.clone(),
            compressed,
            orig_len: bytes.len() as u64,
            data,
        },
    };
    if shared.send_priority(&msg).is_ok() && copy_name.is_none() {
        shared.mark_known(path, &entry.sha256, entry.size, entry.mtime_ms);
        lock(&shared.pending_local).insert(path.to_string(), entry.sha256.clone());
    }
}

fn big_sender_thread(
    shared: &Arc<LiveShared>,
    path: &str,
    entry: &FileEntry,
    copy_name: Option<String>,
) {
    let _serialize = lock(&shared.big_send_lock);
    let key = (path.to_string(), entry.sha256.clone());
    let result = big_sender_inner(shared, path, entry, copy_name.as_deref());
    lock(&shared.in_flight).remove(&key);
    match result {
        Ok(()) => {}
        Err(Error::Cancelled) => {
            lock(&shared.cancelled).insert(key);
            shared.emit(SyncEvent::TransferCancelled(path.to_string()));
        }
        Err(_) => {
            // Disconnects surface via the reader thread; the file stays
            // unsynced in snapshot terms and reconciles on reconnect.
        }
    }
}

fn big_sender_inner(
    shared: &Arc<LiveShared>,
    path: &str,
    entry: &FileEntry,
    copy_name: Option<&str>,
) -> Result<()> {
    let source = copy_name.unwrap_or(path);
    let abs = shared.root.join(source);
    // Whole hash is already known from the entry; only block hashes need
    // a pass. If the file changed under us, the receiver's whole-file
    // verify catches it and the watcher re-pushes the new version.
    let (block_hashes, size) = block_hashes_file(&abs)?;
    if size != entry.size {
        return Ok(());
    }
    let hash = entry.sha256.clone();
    let gen = shared.control.generation();
    let transfer_id = shared
        .transfer_counter
        .fetch_add(1, Ordering::SeqCst)
        .wrapping_add(1);
    let (reply_tx, reply_rx) = mpsc::channel::<PendingReply>();
    lock(&shared.pending).insert(transfer_id, reply_tx);
    let cleanup = |shared: &Arc<LiveShared>| {
        lock(&shared.pending).remove(&transfer_id);
    };
    if let Err(e) = shared.send_priority(&Message::FileBegin {
        transfer_id,
        path: path.to_string(),
        copy_name: copy_name.map(|s| s.to_string()),
        size,
        mtime_ms: entry.mtime_ms,
        hash,
        block_hashes,
    }) {
        cleanup(shared);
        return Err(e);
    }
    // Wait for the receiver's have-bitmap (reader thread delivers it).
    let bitmap = loop {
        if shared.stop.load(Ordering::SeqCst) {
            cleanup(shared);
            return Err(Error::Disconnected);
        }
        if shared.control.is_cancelled(gen) {
            let _ = shared.send_priority(&Message::FileAbort { transfer_id });
            cleanup(shared);
            return Err(Error::Cancelled);
        }
        match reply_rx.recv_timeout(Duration::from_millis(250)) {
            Ok(PendingReply::Accept(bitmap)) => break bitmap,
            Ok(PendingReply::Abort) => {
                cleanup(shared);
                return Err(Error::Cancelled);
            }
            Ok(PendingReply::Ack(_)) => {
                cleanup(shared);
                return Err(Error::Protocol("ack before accept".into()));
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                cleanup(shared);
                return Err(Error::Disconnected);
            }
        }
    };
    let chunk_count = chunk_count_for(size);
    let mut done_bytes: u64 = (0..chunk_count)
        .filter(|i| bitmap_has(&bitmap, *i))
        .map(|i| chunk_len(size, i) as u64)
        .sum();
    shared.emit(SyncEvent::Progress {
        path: path.to_string(),
        done_bytes,
        total_bytes: size,
    });
    let mut file = fs::File::open(&abs)?;
    let mut last_progress = Instant::now();
    // Flow-control window: at most 2 unacked chunks in flight, so priority
    // frames preempt within ~1 MiB instead of behind full socket buffers.
    let mut outstanding: VecDeque<(u32, mpsc::Receiver<()>)> = VecDeque::new();
    let wait_ack = |shared: &Arc<LiveShared>,
                    outstanding: &mut VecDeque<(u32, mpsc::Receiver<()>)>|
     -> Result<()> {
        if let Some((_, rx)) = outstanding.pop_front() {
            loop {
                if shared.stop.load(Ordering::SeqCst) {
                    return Err(Error::Disconnected);
                }
                if shared.control.is_cancelled(gen) {
                    return Err(Error::Cancelled);
                }
                match rx.recv_timeout(Duration::from_millis(250)) {
                    Ok(()) => return Ok(()),
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return Err(Error::Disconnected),
                }
            }
        }
        Ok(())
    };
    for index in 0..chunk_count {
        if bitmap_has(&bitmap, index) {
            continue;
        }
        while outstanding.len() >= 2 {
            if let Err(e) = wait_ack(shared, &mut outstanding) {
                let _ = shared.send_priority(&Message::FileAbort { transfer_id });
                cleanup(shared);
                return Err(e);
            }
        }
        if shared.stop.load(Ordering::SeqCst) {
            cleanup(shared);
            return Err(Error::Disconnected);
        }
        if let Err(e) = shared.control.wait_if_paused(gen) {
            let _ = shared.send_priority(&Message::FileAbort { transfer_id });
            cleanup(shared);
            return Err(e);
        }
        let want = chunk_len(size, index);
        let mut buf = vec![0u8; want];
        file.seek(SeekFrom::Start(index as u64 * CHUNK_BYTES as u64))?;
        file.read_exact(&mut buf)?;
        let (compressed, data) = maybe_compress(&buf);
        shared
            .bytes_sent
            .fetch_add(data.len() as u64, Ordering::SeqCst);
        let frame = encode(&Message::FileChunk {
            transfer_id,
            index,
            compressed,
            data,
        })?;
        let (ack_tx, ack_rx) = mpsc::channel::<()>();
        lock(&shared.chunk_acks).insert((transfer_id, index), ack_tx);
        if let Err(e) = shared.scheduler.push_bulk(gen, frame) {
            lock(&shared.chunk_acks).remove(&(transfer_id, index));
            if matches!(e, Error::Cancelled) {
                let _ = shared.send_priority(&Message::FileAbort { transfer_id });
            }
            cleanup(shared);
            return Err(e);
        }
        outstanding.push_back((index, ack_rx));
        done_bytes += want as u64;
        if last_progress.elapsed() >= Duration::from_millis(100) || done_bytes == size {
            shared.emit(SyncEvent::Progress {
                path: path.to_string(),
                done_bytes,
                total_bytes: size,
            });
            last_progress = Instant::now();
        }
    }
    while !outstanding.is_empty() {
        if let Err(e) = wait_ack(shared, &mut outstanding) {
            let _ = shared.send_priority(&Message::FileAbort { transfer_id });
            cleanup(shared);
            return Err(e);
        }
    }
    // FileEnd rides the bulk queue so it can never overtake its chunks.
    let end_frame = encode(&Message::FileEnd { transfer_id })?;
    if let Err(e) = shared.scheduler.push_bulk(gen, end_frame) {
        cleanup(shared);
        return Err(e);
    }
    let applied_main = loop {
        if shared.stop.load(Ordering::SeqCst) {
            cleanup(shared);
            return Err(Error::Disconnected);
        }
        match reply_rx.recv_timeout(Duration::from_millis(250)) {
            Ok(PendingReply::Ack(applied_main)) => break applied_main,
            Ok(PendingReply::Abort) => {
                cleanup(shared);
                return Err(Error::Cancelled);
            }
            Ok(PendingReply::Accept(_)) => continue,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if shared.control.is_cancelled(gen) {
                    let _ = shared.send_priority(&Message::FileAbort { transfer_id });
                    cleanup(shared);
                    return Err(Error::Cancelled);
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                cleanup(shared);
                return Err(Error::Disconnected);
            }
        }
    };
    cleanup(shared);
    if copy_name.is_none() {
        if applied_main {
            shared.mark_synced(path, &entry.sha256, entry.size, entry.mtime_ms);
            lock(&shared.pending_local).remove(path);
        } else {
            // Peer preserved our content as a conflict copy and kept its
            // winner; stay pending so the winner's arrival preserves ours.
            shared.mark_known(path, &entry.sha256, entry.size, entry.mtime_ms);
            lock(&shared.pending_local).insert(path.to_string(), entry.sha256.clone());
        }
    } else if let Some(name) = copy_name {
        shared.mark_synced(name, &entry.sha256, entry.size, entry.mtime_ms);
    }
    Ok(())
}

fn apply_live_small(
    shared: &Arc<LiveShared>,
    path: String,
    mtime_ms: i64,
    hash: String,
    compressed: bool,
    orig_len: u64,
    data: Vec<u8>,
) -> Result<()> {
    validate_rel_path(&path)?;
    shared
        .bytes_received
        .fetch_add(data.len() as u64, Ordering::SeqCst);
    let bytes = decompress(&data, compressed, orig_len)?;
    if sha256_hex(&bytes) != hash {
        return Err(Error::Protocol(format!("hash mismatch for {path}")));
    }
    match decide_live(shared, &path, &hash, mtime_ms) {
        LiveDecision::Normal => {
            apply_file_with_mtime(&shared.root, &path, &bytes, Some(mtime_ms))?;
            shared.mark_synced(&path, &hash, orig_len, mtime_ms);
            lock(&shared.pending_local).remove(&path);
            shared.emit(SyncEvent::RemoteChanged(path.clone()));
            shared.send_priority(&Message::Applied {
                path,
                hash,
                applied_main: true,
            })?;
        }
        LiveDecision::IncomingWins { copy_name } => {
            // Preserve our loser, apply the winner, share the copy back.
            copy_vault_file(&shared.root, &path, &copy_name)?;
            let loser_entry = entry_for(&shared.root, &copy_name)?;
            apply_file_with_mtime(&shared.root, &path, &bytes, Some(mtime_ms))?;
            shared.mark_synced(&path, &hash, orig_len, mtime_ms);
            shared.mark_synced(
                &copy_name,
                &loser_entry.sha256,
                loser_entry.size,
                loser_entry.mtime_ms,
            );
            lock(&shared.pending_local).remove(&path);
            shared.emit(SyncEvent::Conflict(path.clone(), copy_name.clone()));
            shared.emit(SyncEvent::RemoteChanged(path.clone()));
            push_file_live(shared, &path, &loser_entry, Some(copy_name));
            shared.send_priority(&Message::Applied {
                path,
                hash,
                applied_main: true,
            })?;
        }
        LiveDecision::LocalWins { copy_name } => {
            // Incoming loser preserved as copy; re-send our winner so the
            // peer converges (its own conflict logic preserves its copy).
            apply_file_with_mtime(&shared.root, &copy_name, &bytes, Some(mtime_ms))?;
            shared.mark_synced(&copy_name, &hash, orig_len, mtime_ms);
            shared.emit(SyncEvent::Conflict(path.clone(), copy_name));
            let winner_entry = entry_for(&shared.root, &path)?;
            push_file_live(shared, &path, &winner_entry, None);
            shared.send_priority(&Message::Applied {
                path,
                hash,
                applied_main: false,
            })?;
        }
    }
    Ok(())
}

fn entry_for(root: &Path, rel: &str) -> Result<FileEntry> {
    let abs = root.join(rel);
    let meta = fs::metadata(&abs)?;
    Ok(FileEntry {
        path: rel.to_string(),
        sha256: hash_file(&abs)?,
        size: meta.len(),
        mtime_ms: crate::mtime_ms(&meta),
    })
}

fn finish_live_receiver(shared: &Arc<LiveShared>, recv: LiveReceiver) -> Result<bool> {
    let LiveReceiver {
        partial,
        path,
        copy_name,
        decision,
        hash,
        mtime_ms,
        size,
    } = recv;
    match (&copy_name, &decision) {
        (Some(name), _) => {
            // Conflict-copy transfer: partial dest is already the copy name.
            partial.finish()?;
            shared.mark_synced(name, &hash, size, mtime_ms);
            shared.emit(SyncEvent::Conflict(path, name.clone()));
            return Ok(false);
        }
        (None, LiveDecision::Normal) => {
            partial.finish()?;
            shared.mark_synced(&path, &hash, size, mtime_ms);
            lock(&shared.pending_local).remove(&path);
            shared.emit(SyncEvent::RemoteChanged(path));
            return Ok(true);
        }
        (None, LiveDecision::IncomingWins { copy_name }) => {
            copy_vault_file(&shared.root, &path, copy_name)?;
            let loser_entry = entry_for(&shared.root, copy_name)?;
            partial.finish()?;
            shared.mark_synced(&path, &hash, size, mtime_ms);
            shared.mark_synced(
                copy_name,
                &loser_entry.sha256,
                loser_entry.size,
                loser_entry.mtime_ms,
            );
            lock(&shared.pending_local).remove(&path);
            shared.emit(SyncEvent::Conflict(path.clone(), copy_name.clone()));
            shared.emit(SyncEvent::RemoteChanged(path.clone()));
            push_file_live(shared, &path, &loser_entry, Some(copy_name.clone()));
            return Ok(true);
        }
        (None, LiveDecision::LocalWins { copy_name }) => {
            // Partial dest was redirected to the copy name at FileBegin.
            partial.finish()?;
            shared.mark_synced(copy_name, &hash, size, mtime_ms);
            shared.emit(SyncEvent::Conflict(path.clone(), copy_name.clone()));
            let winner_entry = entry_for(&shared.root, &path)?;
            push_file_live(shared, &path, &winner_entry, None);
            return Ok(false);
        }
    }
}

fn reader_thread(shared: Arc<LiveShared>, mut reader: FrameReader<BufReader<TcpStream>>) {
    let mut failure: Option<Error> = None;
    'outer: loop {
        if shared.stop.load(Ordering::SeqCst) {
            break;
        }
        let bytes = match reader.recv() {
            Ok(b) => b,
            Err(e) if crypto::is_timeout(&e) => {
                if lock(&shared.last_recv).elapsed() > DEAD_PEER_AFTER {
                    failure = Some(Error::Disconnected);
                    break;
                }
                continue;
            }
            Err(e) => {
                failure = Some(e);
                break;
            }
        };
        *lock(&shared.last_recv) = Instant::now();
        let msg = match decode(&bytes) {
            Ok(m) => m,
            Err(e) => {
                failure = Some(e);
                break;
            }
        };
        let handled: Result<()> = (|| {
            match msg {
                Message::Ping { seq } => shared.send_priority(&Message::Pong { seq }),
                Message::Pong { .. } => Ok(()),
                Message::FileData {
                    path,
                    mtime_ms,
                    hash,
                    compressed,
                    orig_len,
                    data,
                } => apply_live_small(&shared, path, mtime_ms, hash, compressed, orig_len, data),
                Message::ConflictCopy {
                    path,
                    copy_name,
                    mtime_ms,
                    hash,
                    compressed,
                    orig_len,
                    data,
                } => {
                    validate_rel_path(&path)?;
                    validate_rel_path(&copy_name)?;
                    shared
                        .bytes_received
                        .fetch_add(data.len() as u64, Ordering::SeqCst);
                    let bytes = decompress(&data, compressed, orig_len)?;
                    if sha256_hex(&bytes) != hash {
                        return Err(Error::Protocol("conflict copy hash mismatch".into()));
                    }
                    // Idempotent: both sides may send the same copy.
                    let existing = entry_for(&shared.root, &copy_name).ok();
                    if existing.map(|e| e.sha256) != Some(hash.clone()) {
                        apply_file_with_mtime(&shared.root, &copy_name, &bytes, Some(mtime_ms))?;
                    }
                    shared.mark_synced(&copy_name, &hash, orig_len, mtime_ms);
                    shared.emit(SyncEvent::Conflict(path, copy_name));
                    Ok(())
                }
                Message::Delete { path } => {
                    validate_rel_path(&path)?;
                    // Delete vs local modification: modification wins.
                    if let Ok(local_entry) = entry_for(&shared.root, &path) {
                        let base_hash = lock(&shared.state).base.get(&path).cloned();
                        let pending = lock(&shared.pending_local).get(&path).cloned();
                        if base_hash.as_deref() != Some(local_entry.sha256.as_str())
                            || pending.as_deref() == Some(local_entry.sha256.as_str())
                        {
                            push_file_live(&shared, &path, &local_entry, None);
                            return Ok(());
                        }
                    }
                    let hash = lock(&shared.snapshot)
                        .get(&path)
                        .map(|e| e.sha256.clone())
                        .or_else(|| lock(&shared.state).base.get(&path).cloned())
                        .unwrap_or_else(|| "0".repeat(64));
                    delete_file(&shared.root, &path)?;
                    lock(&shared.snapshot).remove(&path);
                    lock(&shared.stat_cache).remove(&path);
                    {
                        let mut state = lock(&shared.state);
                        state.base.remove(&path);
                        state.tombstones.insert(
                            path.clone(),
                            Tombstone {
                                deleted_at_ms: now_ms(),
                                hash,
                            },
                        );
                    }
                    // Tombstone must be durable before we acknowledge by
                    // event, or a crash could resurrect the file.
                    shared.save_state_now();
                    shared.emit(SyncEvent::RemoteDeleted(path));
                    Ok(())
                }
                Message::FileBegin {
                    transfer_id,
                    path,
                    copy_name,
                    size,
                    mtime_ms,
                    hash,
                    block_hashes,
                } => {
                    validate_rel_path(&path)?;
                    if let Some(name) = &copy_name {
                        validate_rel_path(name)?;
                    }
                    let decision = if copy_name.is_some() {
                        LiveDecision::Normal
                    } else {
                        decide_live(&shared, &path, &hash, mtime_ms)
                    };
                    let dest = match (&copy_name, &decision) {
                        (Some(name), _) => name.clone(),
                        (None, LiveDecision::LocalWins { copy_name }) => copy_name.clone(),
                        (None, _) => path.clone(),
                    };
                    let partial = PartialRecv::create(
                        &shared.root,
                        &dest,
                        size,
                        mtime_ms,
                        &hash,
                        &block_hashes,
                    )?;
                    let bitmap = partial.bitmap.clone();
                    let present = partial.present_bytes;
                    lock(&shared.receivers).insert(
                        transfer_id,
                        LiveReceiver {
                            partial,
                            path: path.clone(),
                            copy_name,
                            decision,
                            hash,
                            mtime_ms,
                            size,
                        },
                    );
                    shared.emit(SyncEvent::Progress {
                        path,
                        done_bytes: present,
                        total_bytes: size,
                    });
                    shared.send_priority(&Message::FileAccept {
                        transfer_id,
                        bitmap,
                    })
                }
                Message::FileChunk {
                    transfer_id,
                    index,
                    compressed,
                    data,
                } => {
                    shared
                        .bytes_received
                        .fetch_add(data.len() as u64, Ordering::SeqCst);
                    let mut receivers = lock(&shared.receivers);
                    let recv = receivers
                        .get_mut(&transfer_id)
                        .ok_or_else(|| Error::Protocol("chunk for unknown transfer".into()))?;
                    let want = chunk_len(recv.size, index) as u64;
                    let plain = decompress(&data, compressed, want)?;
                    recv.partial.write_chunk(index, &plain)?;
                    if recv.partial.last_progress.elapsed() >= Duration::from_millis(100)
                        || recv.partial.present_bytes == recv.size
                    {
                        shared.emit(SyncEvent::Progress {
                            path: recv.path.clone(),
                            done_bytes: recv.partial.present_bytes,
                            total_bytes: recv.size,
                        });
                        recv.partial.last_progress = Instant::now();
                    }
                    drop(receivers);
                    shared.send_priority(&Message::ChunkAck { transfer_id, index })
                }
                Message::FileEnd { transfer_id } => {
                    let recv = lock(&shared.receivers).remove(&transfer_id);
                    match recv {
                        Some(recv) => {
                            let applied_main = finish_live_receiver(&shared, recv)?;
                            shared.send_priority(&Message::FileAck {
                                transfer_id,
                                applied_main,
                            })
                        }
                        None => Err(Error::Protocol("file end for unknown transfer".into())),
                    }
                }
                Message::FileAbort { transfer_id } => {
                    if let Some(recv) = lock(&shared.receivers).remove(&transfer_id) {
                        let path = recv.path.clone();
                        recv.partial.abort();
                        shared.emit(SyncEvent::TransferCancelled(path));
                    }
                    if let Some(tx) = lock(&shared.pending).remove(&transfer_id) {
                        let _ = tx.send(PendingReply::Abort);
                    }
                    Ok(())
                }
                Message::FileAccept {
                    transfer_id,
                    bitmap,
                } => {
                    if let Some(tx) = lock(&shared.pending).get(&transfer_id) {
                        let _ = tx.send(PendingReply::Accept(bitmap));
                    }
                    Ok(())
                }
                Message::FileAck {
                    transfer_id,
                    applied_main,
                } => {
                    if let Some(tx) = lock(&shared.pending).get(&transfer_id) {
                        let _ = tx.send(PendingReply::Ack(applied_main));
                    }
                    Ok(())
                }
                Message::Applied {
                    path,
                    hash,
                    applied_main,
                } => {
                    if applied_main {
                        let mut pending = lock(&shared.pending_local);
                        if pending.get(&path) == Some(&hash) {
                            pending.remove(&path);
                            drop(pending);
                            lock(&shared.state).base.insert(path, hash);
                            shared.state_dirty.store(true, Ordering::SeqCst);
                        }
                    }
                    Ok(())
                }
                Message::ChunkAck { transfer_id, index } => {
                    if let Some(tx) = lock(&shared.chunk_acks).remove(&(transfer_id, index)) {
                        let _ = tx.send(());
                    }
                    Ok(())
                }
                Message::Error { msg } => Err(Error::PeerError(msg)),
                other => Err(Error::Protocol(format!(
                    "unexpected live message: {other:?}"
                ))),
            }
        })();
        if let Err(e) = handled {
            failure = Some(e);
            break 'outer;
        }
    }
    let _ = failure;
    // Keep partials for resume; just drop in-memory receiver state.
    lock(&shared.receivers).clear();
    shared.connected.store(false, Ordering::SeqCst);
    shared.stop.store(true, Ordering::SeqCst);
    shared.scheduler.close();
    shared.flush_state();
    shared.emit(SyncEvent::Disconnected);
}

fn watcher_thread(shared: Arc<LiveShared>) {
    let mut last_seen: BTreeMap<String, (u64, i64)> = lock(&shared.stat_cache)
        .iter()
        .map(|(p, (size, mtime, _))| (p.clone(), (*size, *mtime)))
        .collect();
    let mut last_change: Option<Instant> = None;
    let mut last_ping = Instant::now();
    let mut ping_seq = 0u64;
    let mut last_poll = Instant::now() - WATCH_POLL;
    let mut walked_cache: Vec<(String, PathBuf, u64, i64)>;
    while !shared.stop.load(Ordering::SeqCst) {
        // 50 ms slices: vault poll stays 300 ms, but the 500 ms debounce
        // fires promptly instead of up to one poll late.
        std::thread::sleep(Duration::from_millis(50));
        if shared.stop.load(Ordering::SeqCst) {
            break;
        }
        if last_ping.elapsed() >= PING_INTERVAL {
            ping_seq += 1;
            if let Ok(frame) = encode(&Message::Ping { seq: ping_seq }) {
                shared.scheduler.try_push_priority(frame);
            }
            last_ping = Instant::now();
        }
        if lock(&shared.last_recv).elapsed() > DEAD_PEER_AFTER {
            let _ = shared.socket.shutdown(Shutdown::Both);
            break;
        }
        shared.flush_state();

        if last_poll.elapsed() >= WATCH_POLL {
            last_poll = Instant::now();
            match walk_vault(&shared.root) {
                Ok(w) => walked_cache = w,
                Err(_) => continue,
            }
            let current: BTreeMap<String, (u64, i64)> = walked_cache
                .iter()
                .map(|(rel, _, size, mtime)| (rel.clone(), (*size, *mtime)))
                .collect();
            if current != last_seen {
                last_seen = current;
                last_change = Some(Instant::now());
            }
        }
        let due = last_change
            .map(|t| t.elapsed() >= WATCH_DEBOUNCE)
            .unwrap_or(false);
        if !due {
            continue;
        }
        last_change = None;
        // Fresh walk at reconcile time so edits during debounce are included.
        let walked = match walk_vault(&shared.root) {
            Ok(w) => w,
            Err(_) => continue,
        };
        reconcile_push(&shared, &walked);
        // Re-baseline: pushes/applies updated the stat cache.
        last_seen = lock(&shared.stat_cache)
            .iter()
            .map(|(p, (size, mtime, _))| (p.clone(), (*size, *mtime)))
            .collect();
    }
    shared.flush_state();
}

/// After debounce: hash only stat-changed files, push edits/new files,
/// propagate deletes. Remote-applied files are already in snapshot/cache,
/// so they never echo back.
fn reconcile_push(shared: &Arc<LiveShared>, walked: &[(String, PathBuf, u64, i64)]) {
    let mut current: BTreeMap<String, FileEntry> = BTreeMap::new();
    for (rel, abs, size, mtime) in walked {
        let cached = lock(&shared.stat_cache).get(rel).cloned();
        let hash = match cached {
            Some((csize, cmtime, hash)) if csize == *size && cmtime == *mtime => hash,
            _ => match hash_file(abs) {
                Ok(h) => h,
                Err(_) => continue,
            },
        };
        current.insert(
            rel.clone(),
            FileEntry {
                path: rel.clone(),
                sha256: hash,
                size: *size,
                mtime_ms: *mtime,
            },
        );
    }
    // Push new/changed.
    for (path, entry) in &current {
        let snapshot_hash = lock(&shared.snapshot).get(path).map(|e| e.sha256.clone());
        if snapshot_hash.as_deref() == Some(entry.sha256.as_str()) {
            // Unchanged content: refresh stat cache only.
            lock(&shared.stat_cache).insert(
                path.clone(),
                (entry.size, entry.mtime_ms, entry.sha256.clone()),
            );
            continue;
        }
        if lock(&shared.cancelled).contains(&(path.clone(), entry.sha256.clone())) {
            continue;
        }
        push_file_live(shared, path, entry, None);
    }
    // Propagate deletes.
    let snapshot_paths: Vec<String> = lock(&shared.snapshot).keys().cloned().collect();
    for path in snapshot_paths {
        if current.contains_key(&path) {
            continue;
        }
        // A big transfer in flight for a now-deleted file: cancel it via
        // abort on next chunk check is complex; the sender will fail to
        // open/read or finish and the delete below still wins next sync.
        let hash = lock(&shared.snapshot)
            .get(&path)
            .map(|e| e.sha256.clone())
            .unwrap_or_else(|| "0".repeat(64));
        lock(&shared.snapshot).remove(&path);
        lock(&shared.stat_cache).remove(&path);
        {
            let mut state = lock(&shared.state);
            state.base.remove(&path);
            state.tombstones.insert(
                path.clone(),
                Tombstone {
                    deleted_at_ms: now_ms(),
                    hash,
                },
            );
        }
        shared.save_state_now();
        let _ = shared.send_priority(&Message::Delete { path });
    }
}

fn writer_thread(shared: Arc<LiveShared>, mut writer: FrameWriter<TcpStream>) {
    while let Some(frame) = shared.scheduler.pop() {
        if writer.send(&frame).is_err() {
            break;
        }
    }
    shared.scheduler.close();
    let _ = shared.socket.shutdown(Shutdown::Both);
}

/// A persistent live-sync connection after initial catch-up. Background
/// threads watch the vault (300 ms poll, 500 ms debounce), push edits and
/// deletes, apply remote changes, and emit [`SyncEvent`]s.
pub struct LiveSession {
    shared: Arc<LiveShared>,
    handles: Mutex<Vec<std::thread::JoinHandle<()>>>,
    pub peer_device_id: String,
    pub peer_device_name: String,
    pub initial_summary: SyncSummary,
    pub paired_token: Option<[u8; 32]>,
}

impl LiveSession {
    pub fn is_connected(&self) -> bool {
        self.shared.connected.load(Ordering::SeqCst)
    }

    pub fn transfer_control(&self) -> TransferControl {
        self.shared.control.clone()
    }

    pub fn pause_transfers(&self) {
        self.shared.control.pause();
    }

    /// Resume paused transfers and allow retry of cancelled file versions.
    pub fn resume_transfers(&self) {
        lock(&self.shared.cancelled).clear();
        self.shared.control.resume();
    }

    pub fn cancel_transfers(&self) {
        self.shared.control.cancel();
    }

    pub fn bytes_sent(&self) -> u64 {
        self.shared.bytes_sent.load(Ordering::SeqCst)
    }

    pub fn bytes_received(&self) -> u64 {
        self.shared.bytes_received.load(Ordering::SeqCst)
    }

    /// Stop threads, flush state, close the connection.
    pub fn shutdown(self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        self.shared.scheduler.close();
        let _ = self.shared.socket.shutdown(Shutdown::Both);
        let handles = std::mem::take(&mut *lock(&self.handles));
        for handle in handles {
            let _ = handle.join();
        }
        self.shared.flush_state();
    }
}

impl Drop for LiveSession {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        self.shared.scheduler.close();
        let _ = self.shared.socket.shutdown(Shutdown::Both);
    }
}

fn start_live(
    catch_up: CatchUp,
    root: &Path,
    device_name: &str,
    events: mpsc::Sender<SyncEvent>,
    control: TransferControl,
) -> Result<LiveSession> {
    let CatchUp {
        conn,
        summary,
        state,
        snapshot,
    } = catch_up;
    let peer_device_id = conn.peer_device_id.clone();
    let peer_device_name = conn.peer_device_name.clone();
    let paired_token = summary.paired_token;
    let socket = conn.writer.inner_clone()?;
    socket.set_nodelay(true)?;
    socket.set_read_timeout(Some(Duration::from_secs(1)))?;
    let snapshot_map = snapshot.files.clone();
    let stat_cache = snapshot
        .files
        .values()
        .map(|e| (e.path.clone(), (e.size, e.mtime_ms, e.sha256.clone())))
        .collect();
    let shared = Arc::new(LiveShared {
        root: root.to_path_buf(),
        device_name: device_name.to_string(),
        peer_device_name: peer_device_name.clone(),
        scheduler: Arc::new(Scheduler::new(control.clone())),
        control,
        events,
        state: Mutex::new(state),
        state_dirty: AtomicBool::new(false),
        snapshot: Mutex::new(snapshot_map),
        stat_cache: Mutex::new(stat_cache),
        pending: Mutex::new(HashMap::new()),
        pending_local: Mutex::new(HashMap::new()),
        chunk_acks: Mutex::new(HashMap::new()),
        receivers: Mutex::new(HashMap::new()),
        in_flight: Mutex::new(HashSet::new()),
        cancelled: Mutex::new(HashSet::new()),
        stop: Arc::new(AtomicBool::new(false)),
        connected: Arc::new(AtomicBool::new(true)),
        last_recv: Mutex::new(Instant::now()),
        bytes_sent: AtomicU64::new(summary.bytes_sent),
        bytes_received: AtomicU64::new(summary.bytes_received),
        big_send_lock: Mutex::new(()),
        transfer_counter: AtomicU32::new(u32::from_le_bytes(crypto::random_bytes::<4>())),
        socket,
    });
    let mut handles = Vec::new();
    {
        let shared = Arc::clone(&shared);
        let writer = conn.writer;
        handles.push(std::thread::spawn(move || writer_thread(shared, writer)));
    }
    {
        let shared = Arc::clone(&shared);
        let reader = conn.reader;
        handles.push(std::thread::spawn(move || reader_thread(shared, reader)));
    }
    {
        let shared = Arc::clone(&shared);
        handles.push(std::thread::spawn(move || watcher_thread(shared)));
    }
    shared.emit(SyncEvent::Connected(peer_device_name.clone()));
    if let Some(token) = paired_token {
        shared.emit(SyncEvent::PairedToken(token));
    }
    shared.emit(SyncEvent::Synced(summary.clone()));
    Ok(LiveSession {
        shared,
        handles: Mutex::new(handles),
        peer_device_id,
        peer_device_name,
        initial_summary: summary,
        paired_token,
    })
}

/// Connect, catch-up sync, then stay live on the same connection.
pub fn connect_live(
    addr: SocketAddr,
    root: &Path,
    device_name: &str,
    auth: Auth,
    events: mpsc::Sender<SyncEvent>,
) -> Result<LiveSession> {
    connect_live_with_control(
        addr,
        root,
        device_name,
        auth,
        events,
        TransferControl::new(),
    )
}

/// [`connect_live`] with a shared pause/cancel handle.
pub fn connect_live_with_control(
    addr: SocketAddr,
    root: &Path,
    device_name: &str,
    auth: Auth,
    events: mpsc::Sender<SyncEvent>,
    control: TransferControl,
) -> Result<LiveSession> {
    let stream = TcpStream::connect(addr)?;
    stream.set_nodelay(true)?;
    let progress = events.clone();
    let catch_up = client_session(
        stream,
        root,
        device_name,
        &auth,
        Finish::Live,
        control.clone(),
        Some(progress),
    )?;
    start_live(catch_up, root, device_name, events, control)
}

/// Serve one accepted connection: catch-up, then live until disconnect.
pub fn serve_one_live(
    stream: TcpStream,
    root: &Path,
    device_name: &str,
    auth: Auth,
    events: mpsc::Sender<SyncEvent>,
) -> Result<LiveSession> {
    serve_one_live_with_control(
        stream,
        root,
        device_name,
        auth,
        events,
        TransferControl::new(),
    )
}

/// [`serve_one_live`] with a shared pause/cancel handle.
pub fn serve_one_live_with_control(
    stream: TcpStream,
    root: &Path,
    device_name: &str,
    auth: Auth,
    events: mpsc::Sender<SyncEvent>,
    control: TransferControl,
) -> Result<LiveSession> {
    let progress = events.clone();
    let catch_up = server_session(
        stream,
        root,
        device_name,
        &auth,
        Finish::Live,
        control.clone(),
        Some(progress),
    )?;
    start_live(catch_up, root, device_name, events, control)
}

/// Accept loop: serve one peer at a time (catch-up + live), re-accept
/// after disconnect, until `stop` is set. `auth_provider` is consulted per
/// connection (return `None` to reject); pairing tokens arrive as
/// [`SyncEvent::PairedToken`] so the caller can persist them and hand the
/// token back through the provider on later connections.
pub fn serve_forever(
    listener: TcpListener,
    root: &Path,
    device_name: &str,
    auth_provider: &mut dyn FnMut(&SocketAddr) -> Option<Auth>,
    events: mpsc::Sender<SyncEvent>,
    stop: Arc<AtomicBool>,
) -> Result<()> {
    listener.set_nonblocking(true)?;
    while !stop.load(Ordering::SeqCst) {
        let (stream, peer_addr) = match listener.accept() {
            Ok(pair) => pair,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
            Err(e) => return Err(Error::Io(e)),
        };
        let auth = match auth_provider(&peer_addr) {
            Some(auth) => auth,
            None => continue,
        };
        let _ = stream.set_nodelay(true);
        match serve_one_live(stream, root, device_name, auth, events.clone()) {
            Ok(session) => {
                while session.is_connected() && !stop.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(100));
                }
                session.shutdown();
            }
            Err(_) => {
                // Failed handshake / aborted catch-up: keep serving. The
                // peer can reconnect; partials resume where they stopped.
                continue;
            }
        }
    }
    Ok(())
}
