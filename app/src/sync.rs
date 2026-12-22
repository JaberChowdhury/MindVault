//! Vault sync (Wave 12): git-based sync first, then remote file sync
//! to WebDAV / S3-compatible storage. The E2E-encrypted hosted
//! service is design-only (`context/sync-design.md`).
//!
//! ## Git sync
//!
//! Opt-in per vault, off by default. One pass is: auto-commit the
//! vault subtree (the Wave 6 `git::auto_commit`, which refuses during
//! conflicts/operations and never touches files outside the vault),
//! pull (never forced, no rebase), push (never forced). A pull that
//! conflicts stops the pass and surfaces the conflicted files; the
//! sync dialog resolves each with keep-mine / keep-theirs /
//! keep-both. Nothing here ever force-pushes, hard-resets, or
//! discards a side silently: keep-both writes the incoming version
//! beside the note as `<stem>.conflict-<timestamp><ext>`.
//!
//! ## Remote sync (WebDAV / S3)
//!
//! Remotely-Save-style file sync driven by a **manifest**: every file
//! in the vault (excluding `.mindvault/`, `.git/`, `.trash/`) with
//! its SHA-256 and size. The remote holds the files plus
//! `.mindvault-sync-manifest.json`; locally we keep the last-synced
//! **base** manifest in `.mindvault/sync-base-<target>.json`, which
//! makes the diff three-way: a file changed on one side only
//! uploads/downloads, changed on both sides is a conflict (never
//! auto-overwritten), deleted on one side propagates (local deletes
//! move the file to `.trash/`, they do not unlink it). A dry-run
//! preview is the same plan with no writes.
//!
//! Transport shells out to the system `curl`, like `web.rs` fetching
//! and `git.rs` shelling to `git`: the lockfile carries no HTTP
//! client and adding one (plus a TLS stack) is a dependency decision,
//! not a worker one. Credentials never appear in argv (visible in
//! `ps`): they go in a `0600` curl config file that is deleted when
//! the request finishes. S3 requests are signed with hand-rolled
//! SigV4 over a hand-rolled SHA-256/HMAC (both verified against
//! published test vectors below) rather than pulling `sha2`/`hmac`
//! in as direct dependencies for ~150 lines of stable algorithm.
//!
//! Secrets (WebDAV password, S3 secret key) live only in the OS
//! keychain via `secrets.rs`; settings persist the endpoint, bucket,
//! region, prefix and username/access-key-id, never the secret.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

/// Remote manifest object name, at the root of the synced prefix.
pub(crate) const REMOTE_MANIFEST: &str = ".mindvault-sync-manifest.json";
/// Files larger than this are skipped (and reported), not synced:
/// a vault attachment past 100 MB is a backup problem, not a note.
pub(crate) const MAX_SYNC_FILE_BYTES: u64 = 100 * 1024 * 1024;
/// Manifest entry cap; past this the vault is not a notes vault.
pub(crate) const MAX_SYNC_FILES: usize = 50_000;
/// Manifest download cap (50k entries of JSON is well under this).
const MAX_MANIFEST_BYTES: u64 = 32 * 1024 * 1024;

// ---- settings --------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RemoteKind {
    #[default]
    Off,
    WebDav,
    S3,
}

impl RemoteKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::WebDav => "WebDAV",
            Self::S3 => "S3",
        }
    }

    /// Keychain username suffix for this kind's secret.
    pub(crate) fn secret_id(self) -> Option<&'static str> {
        match self {
            Self::Off => None,
            Self::WebDav => Some("webdav-password"),
            Self::S3 => Some("s3-secret-key"),
        }
    }
}

/// Git sync for one vault: opt-in, off by default. When enabled, a
/// pass (auto-commit → pull → push) runs every `interval_minutes`
/// while the vault is open, and on demand from the dialog/command.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct GitSyncSettings {
    #[serde(default)]
    pub(crate) enabled: bool,
    #[serde(default = "default_sync_interval")]
    pub(crate) interval_minutes: u32,
}

impl Default for GitSyncSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            interval_minutes: default_sync_interval(),
        }
    }
}

/// Remote (WebDAV/S3) sync target for one vault. Everything here is
/// safe to persist in `.mindvault/state.json`; the secret is not
/// here at all (OS keychain, see module docs).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct RemoteSyncSettings {
    #[serde(default)]
    pub(crate) kind: RemoteKind,
    /// WebDAV base URL (`https://dav.example.com/remote.php/dav/files/me`)
    /// or S3 endpoint (`https://s3.amazonaws.com`,
    /// `https://<account>.r2.cloudflarestorage.com`, MinIO, …).
    #[serde(default)]
    pub(crate) endpoint: String,
    /// S3 bucket (unused for WebDAV).
    #[serde(default)]
    pub(crate) bucket: String,
    /// S3 region; empty means `us-east-1`.
    #[serde(default)]
    pub(crate) region: String,
    /// Folder/prefix inside the target the vault syncs to
    /// (`mindvault/my-vault`); empty syncs at the root.
    #[serde(default)]
    pub(crate) prefix: String,
    /// WebDAV username, or S3 access key id.
    #[serde(default)]
    pub(crate) username: String,
    /// Run remote sync on a timer (opt-in, off by default).
    #[serde(default)]
    pub(crate) auto_enabled: bool,
    #[serde(default = "default_sync_interval")]
    pub(crate) interval_minutes: u32,
}

impl Default for RemoteSyncSettings {
    fn default() -> Self {
        Self {
            kind: RemoteKind::Off,
            endpoint: String::new(),
            bucket: String::new(),
            region: String::new(),
            prefix: String::new(),
            username: String::new(),
            auto_enabled: false,
            interval_minutes: default_sync_interval(),
        }
    }
}

fn default_sync_interval() -> u32 {
    15
}

/// All sync settings for one vault (per vault like auto-commit/MCP:
/// opting one vault in never syncs another).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct SyncSettings {
    #[serde(default)]
    pub(crate) git: GitSyncSettings,
    #[serde(default)]
    pub(crate) remote: RemoteSyncSettings,
}

impl SyncSettings {
    pub(crate) fn sanitized(mut self) -> Self {
        self.git.interval_minutes = self.git.interval_minutes.clamp(1, 1440);
        self.remote.interval_minutes = self.remote.interval_minutes.clamp(1, 1440);
        self.remote.endpoint = self
            .remote
            .endpoint
            .trim()
            .trim_end_matches('/')
            .to_string();
        self.remote.bucket = self.remote.bucket.trim().to_string();
        self.remote.region = self.remote.region.trim().to_string();
        self.remote.username = self.remote.username.trim().to_string();
        self.remote.prefix = self.remote.prefix.trim().trim_matches('/').to_string();
        self
    }

    /// Whether any automatic sync (git or remote) is opted in.
    pub(crate) fn any_auto(&self) -> bool {
        self.git.enabled || (self.remote.auto_enabled && self.remote.kind != RemoteKind::Off)
    }
}

impl RemoteSyncSettings {
    pub(crate) fn region_or_default(&self) -> &str {
        if self.region.is_empty() {
            "us-east-1"
        } else {
            &self.region
        }
    }

    /// Honest configuration errors, checked before any network call.
    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.kind == RemoteKind::Off {
            return Err("Remote sync is off. Choose WebDAV or S3 first.".to_string());
        }
        if !crate::web::is_web_url(&self.endpoint) {
            return Err(format!(
                "Endpoint must be an http(s) URL, got “{}”.",
                self.endpoint
            ));
        }
        if self.username.is_empty() {
            return Err(match self.kind {
                RemoteKind::S3 => "Enter the S3 access key id.".to_string(),
                RemoteKind::Off | RemoteKind::WebDav => {
                    "Enter the WebDAV username.".to_string()
                }
            });
        }
        if self.kind == RemoteKind::S3 && self.bucket.is_empty() {
            return Err("Enter the S3 bucket name.".to_string());
        }
        if self.prefix.split('/').any(|part| part == "..") {
            return Err("The remote folder must not contain “..”.".to_string());
        }
        Ok(())
    }

    /// Stable id for this target, naming the local base-manifest
    /// file: switching targets must not diff against another
    /// target's base.
    pub(crate) fn target_fingerprint(&self) -> String {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        let material = format!(
            "{:?}|{}|{}|{}|{}",
            self.kind, self.endpoint, self.bucket, self.prefix, self.username
        );
        for byte in material.bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        format!("{hash:016x}")
    }

    /// Where the last-synced base manifest lives for this target.
    pub(crate) fn base_manifest_path(&self, vault: &Path) -> PathBuf {
        vault
            .join(".mindvault")
            .join(format!("sync-base-{}.json", self.target_fingerprint()))
    }
}

// ---- status (status bar / dialog) ------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SyncStatus {
    /// No sync opted in for this vault.
    Off,
    /// Opted in, nothing run yet this session.
    Idle,
    /// A pass is running; payload names which ("Git", "WebDAV", …).
    Syncing(String),
    /// Last pass finished; payload is a short summary with time.
    Ok(String),
    /// Last pass failed; payload is the honest error.
    Error(String),
    /// Paused on conflicts needing the dialog.
    Conflicts(usize),
}

impl SyncStatus {
    pub(crate) fn label(&self) -> String {
        match self {
            Self::Off => "Sync off".to_string(),
            Self::Idle => "Sync idle".to_string(),
            Self::Syncing(what) => format!("Syncing {what}…"),
            Self::Ok(summary) => format!("Synced {summary}"),
            Self::Error(_) => "Sync error".to_string(),
            Self::Conflicts(count) => format!("Sync: {count} conflict(s)"),
        }
    }

    pub(crate) fn is_error(&self) -> bool {
        matches!(self, Self::Error(_) | Self::Conflicts(_))
    }
}

// ---- SHA-256 / HMAC (hand-rolled, vector-tested) ---------------------------

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// Incremental SHA-256 (FIPS 180-4). Streaming so a 100 MB
/// attachment hashes without being loaded whole.
pub(crate) struct Sha256 {
    state: [u32; 8],
    buffer: [u8; 64],
    buffer_len: usize,
    total_len: u64,
}

impl Sha256 {
    pub(crate) fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            buffer: [0; 64],
            buffer_len: 0,
            total_len: 0,
        }
    }

    pub(crate) fn update(&mut self, mut data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        if self.buffer_len > 0 {
            let take = (64 - self.buffer_len).min(data.len());
            self.buffer[self.buffer_len..self.buffer_len + take].copy_from_slice(&data[..take]);
            self.buffer_len += take;
            data = &data[take..];
            if self.buffer_len == 64 {
                let block = self.buffer;
                self.compress(&block);
                self.buffer_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.compress(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buffer[..data.len()].copy_from_slice(data);
            self.buffer_len = data.len();
        }
    }

    pub(crate) fn finalize(mut self) -> [u8; 32] {
        let bit_len = self.total_len.wrapping_mul(8);
        self.update(&[0x80]);
        while self.buffer_len != 56 {
            self.update(&[0]);
        }
        // Length append must not count toward total_len; update()
        // already ran, so feed the 8 length bytes through the block
        // machinery by hand: buffer_len is 56, fill and compress.
        self.buffer[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buffer;
        self.compress(&block);
        let mut out = [0u8; 32];
        for (index, word) in self.state.iter().enumerate() {
            out[index * 4..index * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for index in 0..16 {
            w[index] = u32::from_be_bytes([
                block[index * 4],
                block[index * 4 + 1],
                block[index * 4 + 2],
                block[index * 4 + 3],
            ]);
        }
        for index in 16..64 {
            let s0 = w[index - 15].rotate_right(7)
                ^ w[index - 15].rotate_right(18)
                ^ (w[index - 15] >> 3);
            let s1 = w[index - 2].rotate_right(17)
                ^ w[index - 2].rotate_right(19)
                ^ (w[index - 2] >> 10);
            w[index] = w[index - 16]
                .wrapping_add(s0)
                .wrapping_add(w[index - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h) = (
            self.state[0],
            self.state[1],
            self.state[2],
            self.state[3],
            self.state[4],
            self.state[5],
            self.state[6],
            self.state[7],
        );
        for index in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[index])
                .wrapping_add(w[index]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        for (slot, value) in self.state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *slot = slot.wrapping_add(value);
        }
    }
}

pub(crate) fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex(&hasher.finalize())
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// HMAC-SHA256 (RFC 2104), for SigV4 key derivation/signing.
pub(crate) fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut key_block = [0u8; 64];
    if key.len() > 64 {
        let mut hasher = Sha256::new();
        hasher.update(key);
        key_block[..32].copy_from_slice(&hasher.finalize());
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha256::new();
    let ipad: Vec<u8> = key_block.iter().map(|byte| byte ^ 0x36).collect();
    inner.update(&ipad);
    inner.update(data);
    let inner_hash = inner.finalize();
    let mut outer = Sha256::new();
    let opad: Vec<u8> = key_block.iter().map(|byte| byte ^ 0x5c).collect();
    outer.update(&opad);
    outer.update(&inner_hash);
    outer.finalize()
}

/// Hash a file by streaming it; also returns its size.
fn hash_file(path: &Path) -> Result<(String, u64), String> {
    let mut file = std::fs::File::open(path)
        .map_err(|error| format!("Could not read {}: {error}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut size: u64 = 0;
    let mut chunk = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut chunk)
            .map_err(|error| format!("Could not read {}: {error}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&chunk[..read]);
        size += read as u64;
    }
    Ok((hex(&hasher.finalize()), size))
}

// ---- manifest + three-way plan ----------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ManifestEntry {
    pub(crate) sha256: String,
    pub(crate) size: u64,
}

/// One side's view of the vault: vault-relative `/`-separated path
/// → content hash + size.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Manifest {
    #[serde(default = "manifest_version")]
    pub(crate) version: u32,
    /// RFC 3339-ish local timestamp of generation (informational).
    #[serde(default)]
    pub(crate) generated_at: String,
    #[serde(default)]
    pub(crate) files: BTreeMap<String, ManifestEntry>,
}

fn manifest_version() -> u32 {
    1
}

impl Manifest {
    fn new(files: BTreeMap<String, ManifestEntry>) -> Self {
        Self {
            version: 1,
            generated_at: chrono::Local::now()
                .format("%Y-%m-%dT%H:%M:%S%:z")
                .to_string(),
            files,
        }
    }

    fn to_json(&self) -> Result<Vec<u8>, String> {
        serde_json::to_vec_pretty(self)
            .map_err(|error| format!("Could not serialise sync manifest: {error}"))
    }

    fn from_json(bytes: &[u8]) -> Result<Self, String> {
        serde_json::from_slice(bytes)
            .map_err(|error| format!("Remote sync manifest is not readable: {error}"))
    }
}

/// A vault-relative path is safe to act on only if it cannot escape
/// the vault: no absolute paths, no `..`, no backslashes (a hostile
/// or corrupt remote manifest must not write outside the vault).
pub(crate) fn is_safe_rel_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.contains('\0')
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// Directories never synced: app state, git internals, and the
/// trash (deleted notes must not resurrect on other devices).
fn is_excluded_dir(name: &str) -> bool {
    matches!(name, ".mindvault" | ".git" | ".trash")
}

/// Walk the vault and hash every syncable file. Returns the manifest
/// plus human-readable notes for anything skipped (oversize files,
/// symlinks, unreadable entries) — skips are reported, never silent.
pub(crate) fn build_local_manifest(vault: &Path) -> Result<(Manifest, Vec<String>), String> {
    let mut files = BTreeMap::new();
    let mut notes = Vec::new();
    let mut stack: Vec<PathBuf> = vec![vault.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) => {
                notes.push(format!(
                    "Skipped unreadable folder {}: {error}",
                    dir.display()
                ));
                continue;
            }
        };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .collect();
        paths.sort();
        for path in paths {
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                notes.push(format!("Skipped symlink {}", path.display()));
                continue;
            }
            if meta.is_dir() {
                let name = path.file_name().map(|n| n.to_string_lossy().to_string());
                if name.as_deref().is_some_and(is_excluded_dir) {
                    continue;
                }
                stack.push(path);
                continue;
            }
            if !meta.is_file() {
                continue;
            }
            let Some(rel) = path
                .strip_prefix(vault)
                .ok()
                .map(|rel| rel.to_string_lossy().replace('\\', "/"))
            else {
                continue;
            };
            if rel == REMOTE_MANIFEST {
                notes.push(format!(
                    "Skipped {REMOTE_MANIFEST}: that name is reserved for the sync manifest."
                ));
                continue;
            }
            if meta.len() > MAX_SYNC_FILE_BYTES {
                notes.push(format!(
                    "Skipped {rel}: {} MB exceeds the {} MB sync limit.",
                    meta.len() / (1024 * 1024),
                    MAX_SYNC_FILE_BYTES / (1024 * 1024)
                ));
                continue;
            }
            if files.len() >= MAX_SYNC_FILES {
                return Err(format!(
                    "Vault has more than {MAX_SYNC_FILES} syncable files; remote sync refuses \
                     rather than truncating silently."
                ));
            }
            match hash_file(&path) {
                Ok((sha256, size)) => {
                    files.insert(rel, ManifestEntry { sha256, size });
                }
                Err(error) => notes.push(error),
            }
        }
    }
    Ok((Manifest::new(files), notes))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PlanAction {
    Upload,
    Download,
    DeleteRemote,
    DeleteLocal,
    Conflict,
}

impl PlanAction {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Upload => "Upload",
            Self::Download => "Download",
            Self::DeleteRemote => "Delete remote",
            Self::DeleteLocal => "Delete local",
            Self::Conflict => "Conflict",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PlanEntry {
    pub(crate) path: String,
    pub(crate) action: PlanAction,
    pub(crate) local_size: Option<u64>,
    pub(crate) remote_size: Option<u64>,
}

/// The dry-run preview and the execution list are the same object:
/// what the preview shows is exactly what a sync would do.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SyncPlan {
    pub(crate) entries: Vec<PlanEntry>,
    pub(crate) unchanged: usize,
}

impl SyncPlan {
    pub(crate) fn count(&self, action: PlanAction) -> usize {
        self.entries.iter().filter(|e| e.action == action).count()
    }

    pub(crate) fn conflicts(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter(|e| e.action == PlanAction::Conflict)
            .map(|e| e.path.clone())
            .collect()
    }

    pub(crate) fn summary(&self) -> String {
        format!(
            "{} upload, {} download, {} delete remote, {} delete local, {} conflict, {} unchanged",
            self.count(PlanAction::Upload),
            self.count(PlanAction::Download),
            self.count(PlanAction::DeleteRemote),
            self.count(PlanAction::DeleteLocal),
            self.count(PlanAction::Conflict),
            self.unchanged
        )
    }
}

/// Three-way diff. `base` is the last-synced manifest (`None` on
/// first sync, when differing files on both sides are conflicts —
/// the safe reading, since neither side can prove it is newer).
pub(crate) fn plan_sync(local: &Manifest, remote: &Manifest, base: Option<&Manifest>) -> SyncPlan {
    let mut plan = SyncPlan::default();
    let mut paths: Vec<&String> = local.files.keys().chain(remote.files.keys()).collect();
    if let Some(base) = base {
        paths.extend(base.files.keys());
    }
    paths.sort();
    paths.dedup();
    for path in paths {
        let l = local.files.get(path);
        let r = remote.files.get(path);
        let b = base.and_then(|base| base.files.get(path));
        let same = |x: Option<&ManifestEntry>, y: Option<&ManifestEntry>| match (x, y) {
            (None, None) => true,
            (Some(x), Some(y)) => x.sha256 == y.sha256,
            _ => false,
        };
        if same(l, r) {
            if l.is_some() {
                plan.unchanged += 1;
            }
            continue;
        }
        let action = if same(l, b) {
            // Only the remote moved (or first-sync remote-only file
            // when base is absent and local is absent: same(None,
            // None) holds, so this arm covers it).
            if r.is_none() {
                PlanAction::DeleteLocal
            } else {
                PlanAction::Download
            }
        } else if same(r, b) {
            if l.is_none() {
                PlanAction::DeleteRemote
            } else {
                PlanAction::Upload
            }
        } else {
            PlanAction::Conflict
        };
        plan.entries.push(PlanEntry {
            path: path.clone(),
            action,
            local_size: l.map(|entry| entry.size),
            remote_size: r.map(|entry| entry.size),
        });
    }
    plan
}

// ---- transport ---------------------------------------------------------------

/// A remote file store addressed by vault-relative paths. The sync
/// engine is transport-agnostic; WebDAV and S3 implement this over
/// curl, tests over a temp directory / local HTTP stub.
pub(crate) trait RemoteTransport {
    /// `Ok(None)` when the object does not exist.
    fn get(&self, rel: &str) -> Result<Option<Vec<u8>>, String>;
    fn put(&self, rel: &str, bytes: &[u8]) -> Result<(), String>;
    /// Upload a local file (streamed by curl transports).
    fn put_file(&self, rel: &str, local: &Path) -> Result<(), String> {
        let bytes = std::fs::read(local)
            .map_err(|error| format!("Could not read {}: {error}", local.display()))?;
        self.put(rel, &bytes)
    }
    /// Download to a local path; `Ok(false)` when absent.
    fn get_to_file(&self, rel: &str, local: &Path) -> Result<bool, String> {
        match self.get(rel)? {
            Some(bytes) => {
                std::fs::write(local, bytes)
                    .map_err(|error| format!("Could not write {}: {error}", local.display()))?;
                Ok(true)
            }
            None => Ok(false),
        }
    }
    fn delete(&self, rel: &str) -> Result<(), String>;
    /// Create parent collections for `rel` (WebDAV MKCOL; S3 no-op).
    fn ensure_parent_dirs(&self, _rel: &str) -> Result<(), String> {
        Ok(())
    }
    fn describe(&self) -> String;
}

/// Percent-encode one URL path segment (RFC 3986 unreserved kept).
pub(crate) fn percent_encode_segment(segment: &str) -> String {
    let mut out = String::new();
    for byte in segment.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Percent-encode a `/`-separated path, keeping the separators.
pub(crate) fn percent_encode_path(path: &str) -> String {
    path.split('/')
        .map(percent_encode_segment)
        .collect::<Vec<_>>()
        .join("/")
}

// ---- curl plumbing -----------------------------------------------------------

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A temp file deleted on drop, `0600` on Unix: curl config files
/// carry credentials/Authorization headers, so they must not be
/// world-readable or linger.
struct TempFile {
    path: PathBuf,
}

impl TempFile {
    fn new(tag: &str) -> Result<Self, String> {
        let unique = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "mindvault-sync-{}-{unique}-{tag}",
            std::process::id()
        ));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        options
            .open(&path)
            .map_err(|error| format!("Could not create temp file: {error}"))?;
        Ok(Self { path })
    }

    fn write(&self, bytes: &[u8]) -> Result<(), String> {
        let mut file = std::fs::File::create(&self.path)
            .map_err(|error| format!("Could not write temp file: {error}"))?;
        file.write_all(bytes)
            .map_err(|error| format!("Could not write temp file: {error}"))
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        std::fs::remove_file(&self.path).ok();
    }
}

struct CurlRequest<'a> {
    method: &'a str,
    url: &'a str,
    /// Headers, including Authorization: sent via the config file,
    /// never argv.
    headers: Vec<(String, String)>,
    /// HTTP basic auth `(user, password)`, also via config file.
    basic_auth: Option<(&'a str, &'a str)>,
    /// Upload body file (`--data-binary @file`).
    body_file: Option<&'a Path>,
    /// Where the response body lands.
    out_file: &'a Path,
    max_time_secs: u32,
}

/// Run one curl request; returns the HTTP status. Non-2xx is not an
/// error here — callers decide what 404/405 mean for their method.
fn curl_request(request: &CurlRequest<'_>) -> Result<u32, String> {
    let config = TempFile::new("curlrc")?;
    let mut config_text = String::new();
    for (name, value) in &request.headers {
        // Config-file quoting: escape backslash and quote.
        let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
        config_text.push_str(&format!("header = \"{name}: {escaped}\"\n"));
    }
    if let Some((user, password)) = request.basic_auth {
        let escaped = format!("{user}:{password}")
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
        config_text.push_str(&format!("user = \"{escaped}\"\n"));
    }
    config.write(config_text.as_bytes())?;

    let mut command = Command::new("curl");
    command.args([
        "-q",
        "-sS",
        "--proto",
        "=http,https",
        "--proto-redir",
        "=http,https",
        "--max-redirs",
        "5",
        "--connect-timeout",
        "10",
        "--max-time",
        &request.max_time_secs.to_string(),
        "-K",
    ]);
    command.arg(&config.path);
    command.args(["-X", request.method]);
    if let Some(body) = request.body_file {
        command.arg("--data-binary");
        command.arg(format!("@{}", body.display()));
    }
    command.arg("-o");
    command.arg(request.out_file);
    command.args(["-w", "%{http_code}", "--", request.url]);
    let output = command.output().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            "curl is not installed; remote sync uses the system curl (like the web viewer)."
                .to_string()
        } else {
            format!("Could not run curl: {error}")
        }
    })?;
    let status_text = String::from_utf8_lossy(&output.stdout);
    let status: u32 = status_text.trim().parse().unwrap_or(0);
    if status == 0 {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim().lines().last().unwrap_or("network error");
        return Err(format!("Request to sync target failed: {detail}"));
    }
    Ok(status)
}

fn http_error(action: &str, rel: &str, status: u32, body_file: &Path) -> String {
    let body = std::fs::read_to_string(body_file).unwrap_or_default();
    let snippet: String = body.chars().take(300).collect();
    if snippet.trim().is_empty() {
        format!("{action} {rel} failed: HTTP {status}")
    } else {
        format!("{action} {rel} failed: HTTP {status}: {}", snippet.trim())
    }
}

// ---- WebDAV transport --------------------------------------------------------

pub(crate) struct WebDavTransport {
    /// Base URL + prefix, no trailing slash.
    base: String,
    username: String,
    password: String,
}

impl WebDavTransport {
    pub(crate) fn new(settings: &RemoteSyncSettings, password: String) -> Self {
        let base = if settings.prefix.is_empty() {
            settings.endpoint.clone()
        } else {
            format!(
                "{}/{}",
                settings.endpoint,
                percent_encode_path(&settings.prefix)
            )
        };
        Self {
            base,
            username: settings.username.clone(),
            password,
        }
    }

    fn url(&self, rel: &str) -> String {
        format!("{}/{}", self.base, percent_encode_path(rel))
    }

    fn request(
        &self,
        method: &str,
        rel: &str,
        body_file: Option<&Path>,
        out_file: &Path,
    ) -> Result<u32, String> {
        curl_request(&CurlRequest {
            method,
            url: &self.url(rel),
            headers: Vec::new(),
            basic_auth: Some((&self.username, &self.password)),
            body_file,
            out_file,
            max_time_secs: 300,
        })
    }
}

impl RemoteTransport for WebDavTransport {
    fn get(&self, rel: &str) -> Result<Option<Vec<u8>>, String> {
        let out = TempFile::new("dav-get")?;
        let status = self.request("GET", rel, None, &out.path)?;
        match status {
            200..=299 => {
                let meta = std::fs::metadata(&out.path)
                    .map_err(|error| format!("Could not read download: {error}"))?;
                if meta.len() > MAX_MANIFEST_BYTES {
                    return Err(format!("{rel} is too large to read as a manifest."));
                }
                std::fs::read(&out.path)
                    .map(Some)
                    .map_err(|error| format!("Could not read download: {error}"))
            }
            404 => Ok(None),
            _ => Err(http_error("Download", rel, status, &out.path)),
        }
    }

    fn put(&self, rel: &str, bytes: &[u8]) -> Result<(), String> {
        let body = TempFile::new("dav-put")?;
        body.write(bytes)?;
        self.put_file(rel, &body.path)
    }

    fn put_file(&self, rel: &str, local: &Path) -> Result<(), String> {
        let out = TempFile::new("dav-put-out")?;
        let status = self.request("PUT", rel, Some(local), &out.path)?;
        if (200..=299).contains(&status) {
            Ok(())
        } else {
            Err(http_error("Upload", rel, status, &out.path))
        }
    }

    fn get_to_file(&self, rel: &str, local: &Path) -> Result<bool, String> {
        let status = self.request("GET", rel, None, local)?;
        match status {
            200..=299 => Ok(true),
            404 => Ok(false),
            _ => Err(http_error("Download", rel, status, local)),
        }
    }

    fn delete(&self, rel: &str) -> Result<(), String> {
        let out = TempFile::new("dav-delete")?;
        let status = self.request("DELETE", rel, None, &out.path)?;
        // 404: already gone is the desired end state.
        if (200..=299).contains(&status) || status == 404 {
            Ok(())
        } else {
            Err(http_error("Delete", rel, status, &out.path))
        }
    }

    fn ensure_parent_dirs(&self, rel: &str) -> Result<(), String> {
        // MKCOL each ancestor collection of the prefix + rel path.
        // The base itself may not exist yet either, so walk from the
        // first prefix segment: rel here is vault-relative, and the
        // prefix is already folded into `base`, so create ancestors
        // of rel under base, plus base itself first.
        let mut dirs: Vec<String> = vec![String::new()];
        let mut current = String::new();
        let parts: Vec<&str> = rel.split('/').collect();
        for part in &parts[..parts.len().saturating_sub(1)] {
            if !current.is_empty() {
                current.push('/');
            }
            current.push_str(part);
            dirs.push(current.clone());
        }
        for dir in dirs {
            let out = TempFile::new("dav-mkcol")?;
            let url = if dir.is_empty() {
                self.base.clone()
            } else {
                self.url(&dir)
            };
            let status = curl_request(&CurlRequest {
                method: "MKCOL",
                url: &url,
                headers: Vec::new(),
                basic_auth: Some((&self.username, &self.password)),
                body_file: None,
                out_file: &out.path,
                max_time_secs: 60,
            })?;
            // 201 created; 405 = already exists (RFC 4918); some
            // servers answer 301/200 for an existing collection.
            if !matches!(status, 200..=299 | 301 | 405) {
                return Err(http_error("Create folder", &dir, status, &out.path));
            }
        }
        Ok(())
    }

    fn describe(&self) -> String {
        format!("WebDAV {}", self.base)
    }
}

// ---- S3 transport (SigV4) ----------------------------------------------------

/// AWS Signature Version 4 `Authorization` header value. `headers`
/// must include `host`, `x-amz-date` and `x-amz-content-sha256`;
/// names are lowercased/sorted here. Verified against an
/// independently computed vector in the tests.
#[allow(clippy::too_many_arguments)]
pub(crate) fn sigv4_authorization(
    method: &str,
    canonical_uri: &str,
    canonical_query: &str,
    headers: &[(String, String)],
    payload_hash: &str,
    access_key: &str,
    secret_key: &str,
    region: &str,
    service: &str,
    amz_date: &str,
    date_stamp: &str,
) -> String {
    let mut sorted: Vec<(String, String)> = headers
        .iter()
        .map(|(name, value)| (name.to_ascii_lowercase(), value.trim().to_string()))
        .collect();
    sorted.sort();
    let canonical_headers: String = sorted
        .iter()
        .map(|(name, value)| format!("{name}:{value}\n"))
        .collect();
    let signed_headers: Vec<&str> = sorted.iter().map(|(name, _)| name.as_str()).collect();
    let signed_headers = signed_headers.join(";");
    let canonical_request = format!(
        "{method}\n{canonical_uri}\n{canonical_query}\n{canonical_headers}\n{signed_headers}\n{payload_hash}"
    );
    let scope = format!("{date_stamp}/{region}/{service}/aws4_request");
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
        sha256_hex(canonical_request.as_bytes())
    );
    let k_date = hmac_sha256(
        format!("AWS4{secret_key}").as_bytes(),
        date_stamp.as_bytes(),
    );
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, service.as_bytes());
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let signature = hex(&hmac_sha256(&k_signing, string_to_sign.as_bytes()));
    format!(
        "AWS4-HMAC-SHA256 Credential={access_key}/{scope}, SignedHeaders={signed_headers}, \
         Signature={signature}"
    )
}

pub(crate) struct S3Transport {
    /// `scheme://host[:port]` of the endpoint.
    origin: String,
    host: String,
    bucket: String,
    region: String,
    prefix: String,
    access_key: String,
    secret_key: String,
    /// Virtual-hosted style (`bucket.host/key`) for AWS endpoints;
    /// path style (`host/bucket/key`) for S3-compatible stores
    /// (MinIO, R2, …), which generally require it.
    virtual_hosted: bool,
}

impl S3Transport {
    pub(crate) fn new(settings: &RemoteSyncSettings, secret_key: String) -> Self {
        let endpoint = settings.endpoint.trim_end_matches('/');
        let host = crate::web::host_of(endpoint).to_string();
        let authority = endpoint
            .split_once("://")
            .map(|(_, rest)| rest.split('/').next().unwrap_or(rest).to_string())
            .unwrap_or_default();
        let scheme = endpoint
            .split_once("://")
            .map(|(scheme, _)| scheme.to_string())
            .unwrap_or_else(|| "https".to_string());
        let virtual_hosted = host.ends_with("amazonaws.com");
        let origin = if virtual_hosted {
            format!("{scheme}://{}.{}", settings.bucket, authority)
        } else {
            format!("{scheme}://{authority}")
        };
        let host_header = if virtual_hosted {
            format!("{}.{}", settings.bucket, authority)
        } else {
            authority
        };
        Self {
            origin,
            host: host_header,
            bucket: settings.bucket.clone(),
            region: settings.region_or_default().to_string(),
            prefix: settings.prefix.clone(),
            access_key: settings.username.clone(),
            secret_key,
            virtual_hosted,
        }
    }

    /// Full object key for a vault-relative path.
    fn key(&self, rel: &str) -> String {
        if self.prefix.is_empty() {
            rel.to_string()
        } else {
            format!("{}/{rel}", self.prefix)
        }
    }

    /// Canonical URI (percent-encoded, per SigV4 rules for S3: each
    /// segment encoded, `/` kept).
    fn canonical_uri(&self, rel: &str) -> String {
        let key = percent_encode_path(&self.key(rel));
        if self.virtual_hosted {
            format!("/{key}")
        } else {
            format!("/{}/{key}", percent_encode_segment(&self.bucket))
        }
    }

    fn request(
        &self,
        method: &str,
        rel: &str,
        payload_hash: &str,
        body_file: Option<&Path>,
        out_file: &Path,
    ) -> Result<u32, String> {
        let now = chrono::Utc::now();
        let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
        let date_stamp = now.format("%Y%m%d").to_string();
        let canonical_uri = self.canonical_uri(rel);
        let headers = vec![
            ("host".to_string(), self.host.clone()),
            ("x-amz-content-sha256".to_string(), payload_hash.to_string()),
            ("x-amz-date".to_string(), amz_date.clone()),
        ];
        let authorization = sigv4_authorization(
            method,
            &canonical_uri,
            "",
            &headers,
            payload_hash,
            &self.access_key,
            &self.secret_key,
            &self.region,
            "s3",
            &amz_date,
            &date_stamp,
        );
        let mut send_headers = headers;
        // curl sets Host itself from the URL; sending it again would
        // duplicate. x-amz-* and Authorization go on the wire.
        send_headers.retain(|(name, _)| name != "host");
        send_headers.push(("Authorization".to_string(), authorization));
        let url = format!("{}{}", self.origin, canonical_uri);
        curl_request(&CurlRequest {
            method,
            url: &url,
            headers: send_headers,
            basic_auth: None,
            body_file,
            out_file,
            max_time_secs: 300,
        })
    }
}

impl RemoteTransport for S3Transport {
    fn get(&self, rel: &str) -> Result<Option<Vec<u8>>, String> {
        let out = TempFile::new("s3-get")?;
        let empty_hash = sha256_hex(b"");
        let status = self.request("GET", rel, &empty_hash, None, &out.path)?;
        match status {
            200..=299 => {
                let meta = std::fs::metadata(&out.path)
                    .map_err(|error| format!("Could not read download: {error}"))?;
                if meta.len() > MAX_MANIFEST_BYTES {
                    return Err(format!("{rel} is too large to read as a manifest."));
                }
                std::fs::read(&out.path)
                    .map(Some)
                    .map_err(|error| format!("Could not read download: {error}"))
            }
            404 => Ok(None),
            _ => Err(http_error("Download", rel, status, &out.path)),
        }
    }

    fn put(&self, rel: &str, bytes: &[u8]) -> Result<(), String> {
        let body = TempFile::new("s3-put")?;
        body.write(bytes)?;
        let out = TempFile::new("s3-put-out")?;
        let status = self.request("PUT", rel, &sha256_hex(bytes), Some(&body.path), &out.path)?;
        if (200..=299).contains(&status) {
            Ok(())
        } else {
            Err(http_error("Upload", rel, status, &out.path))
        }
    }

    fn put_file(&self, rel: &str, local: &Path) -> Result<(), String> {
        let (hash, _size) = hash_file(local)?;
        let out = TempFile::new("s3-put-out")?;
        let status = self.request("PUT", rel, &hash, Some(local), &out.path)?;
        if (200..=299).contains(&status) {
            Ok(())
        } else {
            Err(http_error("Upload", rel, status, &out.path))
        }
    }

    fn get_to_file(&self, rel: &str, local: &Path) -> Result<bool, String> {
        let empty_hash = sha256_hex(b"");
        let status = self.request("GET", rel, &empty_hash, None, local)?;
        match status {
            200..=299 => Ok(true),
            404 => Ok(false),
            _ => Err(http_error("Download", rel, status, local)),
        }
    }

    fn delete(&self, rel: &str) -> Result<(), String> {
        let out = TempFile::new("s3-delete")?;
        let empty_hash = sha256_hex(b"");
        let status = self.request("DELETE", rel, &empty_hash, None, &out.path)?;
        if (200..=299).contains(&status) || status == 404 {
            Ok(())
        } else {
            Err(http_error("Delete", rel, status, &out.path))
        }
    }

    fn describe(&self) -> String {
        format!("S3 {}/{}", self.origin, self.bucket)
    }
}

/// Build the transport for the configured target. The secret comes
/// from the OS keychain (caller fetched it); it is never persisted
/// in settings.
pub(crate) fn transport_for(
    settings: &RemoteSyncSettings,
    secret: String,
) -> Result<Box<dyn RemoteTransport + Send>, String> {
    settings.validate()?;
    match settings.kind {
        RemoteKind::Off => Err("Remote sync is off.".to_string()),
        RemoteKind::WebDav => Ok(Box::new(WebDavTransport::new(settings, secret))),
        RemoteKind::S3 => Ok(Box::new(S3Transport::new(settings, secret))),
    }
}

// ---- remote sync engine -------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub(crate) struct SyncReport {
    pub(crate) uploaded: usize,
    pub(crate) downloaded: usize,
    pub(crate) deleted_remote: usize,
    pub(crate) deleted_local: usize,
    pub(crate) conflicts: Vec<String>,
    pub(crate) unchanged: usize,
    pub(crate) dry_run: bool,
    /// Non-fatal problems (skipped files, per-file failures). A sync
    /// with errors still updates manifests for what succeeded, and
    /// says so; it never claims a clean sync it did not achieve.
    pub(crate) errors: Vec<String>,
}

impl SyncReport {
    pub(crate) fn summary(&self) -> String {
        let verb = if self.dry_run { "Would sync" } else { "Synced" };
        let mut text = format!(
            "{verb}: {} up, {} down, {} deleted remote, {} deleted local, {} unchanged",
            self.uploaded, self.downloaded, self.deleted_remote, self.deleted_local, self.unchanged
        );
        if !self.conflicts.is_empty() {
            text.push_str(&format!(
                "; {} conflict(s) left untouched: {}",
                self.conflicts.len(),
                self.conflicts.join(", ")
            ));
        }
        if !self.errors.is_empty() {
            text.push_str(&format!("; {} error(s)", self.errors.len()));
        }
        text
    }
}

fn load_base_manifest(path: &Path) -> Option<Manifest> {
    let bytes = std::fs::read(path).ok()?;
    Manifest::from_json(&bytes).ok()
}

fn save_base_manifest(path: &Path, manifest: &Manifest) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("Could not create {}: {error}", parent.display()))?;
    }
    let bytes = manifest.to_json()?;
    // Atomic: write beside, rename over.
    let temp = path.with_extension("json.tmp");
    std::fs::write(&temp, bytes).map_err(|error| format!("Could not write sync state: {error}"))?;
    std::fs::rename(&temp, path).map_err(|error| format!("Could not write sync state: {error}"))
}

/// Drop unsafe paths from a manifest read off the wire, reporting
/// each: a corrupt/hostile remote manifest must not aim writes or
/// deletes outside the vault.
fn sanitize_manifest(manifest: &mut Manifest, origin: &str, errors: &mut Vec<String>) {
    manifest.files.retain(|path, _| {
        let safe = is_safe_rel_path(path);
        if !safe {
            errors.push(format!(
                "Ignored unsafe path “{path}” in {origin} manifest."
            ));
        }
        safe
    });
}

/// One remote sync pass (or, with `dry_run`, the preview: identical
/// plan, zero writes on either side). Conflicts are reported and
/// left untouched on both sides; everything else proceeds.
pub(crate) fn remote_sync(
    vault: &Path,
    transport: &dyn RemoteTransport,
    base_path: &Path,
    dry_run: bool,
) -> Result<(SyncPlan, SyncReport), String> {
    let (local, mut errors) = build_local_manifest(vault)?;
    let mut remote = match transport.get(REMOTE_MANIFEST)? {
        Some(bytes) => Manifest::from_json(&bytes)?,
        None => Manifest::default(),
    };
    sanitize_manifest(&mut remote, "remote", &mut errors);
    let mut base = load_base_manifest(base_path);
    if let Some(base) = base.as_mut() {
        sanitize_manifest(base, "base", &mut errors);
    }
    let plan = plan_sync(&local, &remote, base.as_ref());
    let mut report = SyncReport {
        unchanged: plan.unchanged,
        dry_run,
        conflicts: plan.conflicts(),
        errors,
        ..SyncReport::default()
    };
    if dry_run {
        report.uploaded = plan.count(PlanAction::Upload);
        report.downloaded = plan.count(PlanAction::Download);
        report.deleted_remote = plan.count(PlanAction::DeleteRemote);
        report.deleted_local = plan.count(PlanAction::DeleteLocal);
        return Ok((plan, report));
    }

    // Post-sync remote/base state, built from what actually succeeds.
    let mut new_remote = remote.clone();
    let mut new_base_files: BTreeMap<String, ManifestEntry> = BTreeMap::new();
    // Unchanged files are in sync by definition.
    for (path, entry) in &local.files {
        if remote
            .files
            .get(path)
            .is_some_and(|r| r.sha256 == entry.sha256)
        {
            new_base_files.insert(path.clone(), entry.clone());
        }
    }
    // Conflicts keep their old base entry so they stay conflicts
    // (not silently reclassified) until the user resolves them.
    if let Some(base) = &base {
        for path in &report.conflicts {
            if let Some(entry) = base.files.get(path) {
                new_base_files.insert(path.clone(), entry.clone());
            }
        }
    }

    for entry in &plan.entries {
        let path = entry.path.as_str();
        let result: Result<(), String> = match entry.action {
            PlanAction::Conflict => Ok(()),
            PlanAction::Upload => {
                let local_path = vault.join(path);
                transport
                    .ensure_parent_dirs(path)
                    .and_then(|()| transport.put_file(path, &local_path))
                    .map(|()| {
                        report.uploaded += 1;
                        if let Some(local_entry) = local.files.get(path) {
                            new_remote
                                .files
                                .insert(path.to_string(), local_entry.clone());
                            new_base_files.insert(path.to_string(), local_entry.clone());
                        }
                    })
            }
            PlanAction::Download => download_one(vault, transport, path, &remote).map(|()| {
                report.downloaded += 1;
                if let Some(remote_entry) = remote.files.get(path) {
                    new_base_files.insert(path.to_string(), remote_entry.clone());
                }
            }),
            PlanAction::DeleteRemote => transport.delete(path).map(|()| {
                report.deleted_remote += 1;
                new_remote.files.remove(path);
            }),
            PlanAction::DeleteLocal => delete_local_to_trash(vault, path).map(|()| {
                report.deleted_local += 1;
            }),
        };
        if let Err(error) = result {
            report.errors.push(error);
            // Failed paths keep their old base entry: next pass
            // retries them instead of misreading them as new.
            if let Some(base) = &base
                && let Some(old) = base.files.get(path)
            {
                new_base_files.insert(path.to_string(), old.clone());
            }
        }
    }

    // Publish the remote manifest last, then record the base. If the
    // manifest upload fails the files are still synced; the next
    // pass re-diffs against the stale remote manifest and the base
    // we are about to save keeps it three-way honest.
    transport.ensure_parent_dirs(REMOTE_MANIFEST)?;
    let new_remote = Manifest::new(new_remote.files);
    transport.put(REMOTE_MANIFEST, &new_remote.to_json()?)?;
    save_base_manifest(base_path, &Manifest::new(new_base_files))?;
    Ok((plan, report))
}

/// Download one file atomically (temp beside the target, hash
/// verified against the remote manifest, rename over). A hash
/// mismatch is an error, never a silently corrupted note.
fn download_one(
    vault: &Path,
    transport: &dyn RemoteTransport,
    rel: &str,
    remote: &Manifest,
) -> Result<(), String> {
    let target = vault.join(rel);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("Could not create {}: {error}", parent.display()))?;
    }
    let temp = target.with_extension("mindvault-sync-tmp");
    let present = transport.get_to_file(rel, &temp)?;
    if !present {
        std::fs::remove_file(&temp).ok();
        return Err(format!(
            "Download {rel}: listed in the remote manifest but missing on the server."
        ));
    }
    if let Some(expected) = remote.files.get(rel) {
        let (hash, _size) = hash_file(&temp)?;
        if hash != expected.sha256 {
            std::fs::remove_file(&temp).ok();
            return Err(format!(
                "Download {rel}: content hash does not match the remote manifest; \
                 local file left untouched."
            ));
        }
    }
    std::fs::rename(&temp, &target)
        .map_err(|error| format!("Could not write {}: {error}", target.display()))
}

/// Propagated delete: move to `.trash/` (excluded from sync),
/// mirroring the app's never-permanently-delete rule.
fn delete_local_to_trash(vault: &Path, rel: &str) -> Result<(), String> {
    let target = vault.join(rel);
    if !target.exists() {
        return Ok(());
    }
    let trash_target = vault.join(".trash").join(rel);
    if let Some(parent) = trash_target.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("Could not create {}: {error}", parent.display()))?;
    }
    let mut destination = trash_target.clone();
    let mut counter = 1;
    while destination.exists() {
        destination = trash_target.with_extension(format!("{counter}.trashed"));
        counter += 1;
    }
    std::fs::rename(&target, &destination)
        .map_err(|error| format!("Could not move {rel} to .trash: {error}"))
}

// ---- git sync ------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub(crate) struct GitSyncReport {
    pub(crate) committed: bool,
    pub(crate) pulled: bool,
    pub(crate) pushed: bool,
    /// Conflicted vault-relative display paths, when the pass paused.
    pub(crate) conflicts: Vec<String>,
    pub(crate) message: String,
}

/// One git sync pass: auto-commit → pull → push. Pauses (Ok report
/// with `conflicts`) instead of erroring when conflicts need the
/// user; errors only for real git failures with git's own message.
pub(crate) fn git_sync_once(vault: &Path) -> Result<GitSyncReport, String> {
    let Some(snapshot) = crate::git::snapshot(vault)? else {
        return Err(
            "This vault is not inside a git repository. Initialise one in the Git panel \
             or open a vault that already is a repository."
                .to_string(),
        );
    };
    let mut report = GitSyncReport::default();
    if !snapshot.conflicted.is_empty() || snapshot.operation.is_some() {
        report.conflicts = snapshot
            .conflicted
            .iter()
            .map(|entry| entry.display.clone())
            .collect();
        report.message = match snapshot.operation {
            Some(operation) => format!(
                "Git sync paused: a {} is in progress with {} conflicted file(s). \
                 Resolve them below, then sync again.",
                operation.label(),
                report.conflicts.len()
            ),
            None => format!(
                "Git sync paused: {} conflicted file(s). Resolve them below, then sync again.",
                report.conflicts.len()
            ),
        };
        return Ok(report);
    }

    // 1. Auto-commit local changes (vault subtree only; refuses on
    //    conflicts, already checked).
    report.committed =
        crate::git::auto_commit(vault, &crate::git::auto_commit_message())?.is_some();

    let Some(snapshot) = crate::git::snapshot(vault)? else {
        return Err("Git repository disappeared during sync.".to_string());
    };
    let has_origin = snapshot.remotes.iter().any(|remote| remote == "origin");
    if snapshot.upstream.is_none() && !has_origin {
        report.message = if report.committed {
            "Committed locally. No git remote configured, so nothing to pull or push.".to_string()
        } else {
            "Nothing to commit and no git remote configured.".to_string()
        };
        return Ok(report);
    }

    // 2. Pull (only with an upstream; first push creates tracking).
    if snapshot.upstream.is_some() {
        match crate::git::pull(&snapshot.root) {
            Ok(_) => report.pulled = true,
            Err(error) => {
                // A conflicting pull leaves conflict state behind:
                // that is the conflict UI's job, not an error toast.
                if let Ok(Some(after)) = crate::git::snapshot(vault)
                    && !after.conflicted.is_empty()
                {
                    report.conflicts = after
                        .conflicted
                        .iter()
                        .map(|entry| entry.display.clone())
                        .collect();
                    report.message = format!(
                        "Pull conflicted in {} file(s). Resolve each below \
                         (keep mine / theirs / both), then sync again.",
                        report.conflicts.len()
                    );
                    return Ok(report);
                }
                return Err(error);
            }
        }
    }

    // 3. Push when ahead (or to establish tracking on first push).
    let Some(snapshot) = crate::git::snapshot(vault)? else {
        return Err("Git repository disappeared during sync.".to_string());
    };
    if snapshot.ahead > 0 || snapshot.upstream.is_none() {
        crate::git::push(&snapshot)?;
        report.pushed = true;
    }
    report.message = match (report.committed, report.pulled, report.pushed) {
        (false, false, false) => "Already in sync.".to_string(),
        _ => {
            let mut parts = Vec::new();
            if report.committed {
                parts.push("committed");
            }
            if report.pulled {
                parts.push("pulled");
            }
            if report.pushed {
                parts.push("pushed");
            }
            format!("Git sync: {}.", parts.join(", "))
        }
    };
    Ok(report)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConflictChoice {
    KeepMine,
    KeepTheirs,
    KeepBoth,
}

impl ConflictChoice {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::KeepMine => "Keep mine",
            Self::KeepTheirs => "Keep theirs",
            Self::KeepBoth => "Keep both",
        }
    }
}

/// Run git in `root`, returning stdout bytes (conflict stages are
/// file content, possibly binary). Mirrors `git.rs`'s
/// non-interactive environment.
fn run_git_bytes(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", "true")
        .env("GIT_MERGE_AUTOEDIT", "no")
        .output()
        .map_err(|error| format!("Could not run git: {error}"))?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            format!("git {} failed", args.first().copied().unwrap_or(""))
        } else {
            stderr
        })
    }
}

/// Which index stages exist for a conflicted path: 1 = base,
/// 2 = ours (mine), 3 = theirs. Modify/delete conflicts lack one
/// side; resolution must honour that instead of inventing content.
fn conflict_stages(root: &Path, path: &str) -> Result<Vec<u8>, String> {
    let out = run_git_bytes(root, &["ls-files", "-u", "-z", "--", path])?;
    let text = String::from_utf8_lossy(&out);
    let mut stages = Vec::new();
    for entry in text.split('\0') {
        // "<mode> <object> <stage>\t<path>"
        if let Some((meta, _)) = entry.split_once('\t')
            && let Some(stage) = meta.split_whitespace().nth(2)
            && let Ok(stage) = stage.parse::<u8>()
        {
            stages.push(stage);
        }
    }
    Ok(stages)
}

/// Resolve one conflicted file. `display` is the vault-relative
/// path the UI shows; it is matched back to the snapshot entry so
/// the repo-relative pathspec git wants is exact.
pub(crate) fn resolve_git_conflict(
    vault: &Path,
    display: &str,
    choice: ConflictChoice,
) -> Result<String, String> {
    let Some(snapshot) = crate::git::snapshot(vault)? else {
        return Err("This vault is not inside a git repository.".to_string());
    };
    let entry = snapshot
        .conflicted
        .iter()
        .find(|entry| entry.display == display || entry.path == display)
        .ok_or_else(|| format!("“{display}” is not conflicted any more."))?
        .clone();
    let root = &snapshot.root;
    let path = entry.path.as_str();
    let stages = conflict_stages(root, path)?;
    let has_mine = stages.contains(&2);
    let has_theirs = stages.contains(&3);

    let keep_side = |side: &str, present: bool| -> Result<(), String> {
        if present {
            run_git_bytes(root, &["checkout", side, "--", path])?;
            run_git_bytes(root, &["add", "--", path])?;
        } else {
            // That side deleted the file: resolving to it deletes.
            let file = root.join(path);
            if file.exists() {
                std::fs::remove_file(&file)
                    .map_err(|error| format!("Could not delete {display}: {error}"))?;
            }
            run_git_bytes(root, &["add", "-A", "--", path])?;
        }
        Ok(())
    };

    match choice {
        ConflictChoice::KeepMine => {
            keep_side("--ours", has_mine)?;
            Ok(format!("Kept your version of {display}."))
        }
        ConflictChoice::KeepTheirs => {
            keep_side("--theirs", has_theirs)?;
            Ok(format!("Kept the incoming version of {display}."))
        }
        ConflictChoice::KeepBoth => {
            if !has_mine || !has_theirs {
                // One side deleted it: "both" is just the survivor.
                keep_side(if has_mine { "--ours" } else { "--theirs" }, true)?;
                return Ok(format!(
                    "{display} was deleted on one side, so the surviving version was kept."
                ));
            }
            let theirs = run_git_bytes(root, &["show", &format!(":3:{path}")])?;
            let file = root.join(path);
            let stem = file
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "note".to_string());
            let extension = file
                .extension()
                .map(|e| format!(".{}", e.to_string_lossy()))
                .unwrap_or_default();
            let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
            let parent = file.parent().map(Path::to_path_buf).unwrap_or_default();
            let mut copy = parent.join(format!("{stem}.conflict-{stamp}{extension}"));
            let mut counter = 1;
            while copy.exists() {
                copy = parent.join(format!("{stem}.conflict-{stamp}-{counter}{extension}"));
                counter += 1;
            }
            std::fs::write(&copy, theirs)
                .map_err(|error| format!("Could not write conflict copy: {error}"))?;
            keep_side("--ours", true)?;
            let copy_rel = copy
                .strip_prefix(root)
                .map(|rel| rel.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|_| copy.display().to_string());
            run_git_bytes(root, &["add", "--", &copy_rel])?;
            Ok(format!(
                "Kept your {display}; incoming version saved as {}.",
                copy.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or(copy_rel)
            ))
        }
    }
}

/// After every conflict is resolved, complete the merge commit
/// (`git commit --no-edit`). Refuses while conflicts remain.
pub(crate) fn complete_git_merge(vault: &Path) -> Result<String, String> {
    let Some(snapshot) = crate::git::snapshot(vault)? else {
        return Err("This vault is not inside a git repository.".to_string());
    };
    if !snapshot.conflicted.is_empty() {
        return Err(format!(
            "{} conflicted file(s) remain; resolve them first.",
            snapshot.conflicted.len()
        ));
    }
    let Some(operation) = snapshot.operation else {
        return Err("No merge or rebase is in progress.".to_string());
    };
    match operation {
        crate::git::GitOperation::Merge => {
            run_git_bytes(&snapshot.root, &["commit", "--no-edit"])?;
            Ok("Merge committed. Sync again to push it.".to_string())
        }
        other @ (crate::git::GitOperation::Rebase
        | crate::git::GitOperation::CherryPick
        | crate::git::GitOperation::Revert
        | crate::git::GitOperation::Bisect) => Err(format!(
            "A {} is in progress; finish it in the Git panel or a terminal.",
            other.label()
        )),
    }
}

// ---- tests ---------------------------------------------------------------------

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    #[test]
    fn sha256_matches_fips_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // 56-byte message: padding spills into a second block.
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        // Streaming in odd chunks equals one-shot.
        let mut hasher = Sha256::new();
        for chunk in b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq".chunks(7) {
            hasher.update(chunk);
        }
        assert_eq!(
            hex(&hasher.finalize()),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn hmac_matches_rfc4231() {
        // Test case 1.
        assert_eq!(
            hex(&hmac_sha256(&[0x0b; 20], b"Hi There")),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
        // Test case 2.
        assert_eq!(
            hex(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn sigv4_matches_independently_computed_vector() {
        // Inputs from the AWS SigV4 documentation S3 example;
        // expected signature computed independently (Python
        // hashlib/hmac) so a bug here cannot agree with itself.
        let headers = vec![
            (
                "host".to_string(),
                "examplebucket.s3.amazonaws.com".to_string(),
            ),
            ("range".to_string(), "bytes=0-9".to_string()),
            (
                "x-amz-content-sha256".to_string(),
                "UNSIGNED-PAYLOAD".to_string(),
            ),
            ("x-amz-date".to_string(), "20130524T000000Z".to_string()),
        ];
        let authorization = sigv4_authorization(
            "GET",
            "/test.txt",
            "",
            &headers,
            "UNSIGNED-PAYLOAD",
            "AKIAIOSFODNN7EXAMPLE",
            "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
            "us-east-1",
            "s3",
            "20130524T000000Z",
            "20130524",
        );
        assert_eq!(
            authorization,
            "AWS4-HMAC-SHA256 \
             Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request, \
             SignedHeaders=host;range;x-amz-content-sha256;x-amz-date, \
             Signature=edacce68e5445863e1f916719fac26d3be9c1581fccd7878ade0879597fc0dc1"
        );
    }

    fn manifest_of(entries: &[(&str, &str)]) -> Manifest {
        Manifest::new(
            entries
                .iter()
                .map(|(path, hash)| {
                    (
                        path.to_string(),
                        ManifestEntry {
                            sha256: hash.to_string(),
                            size: 1,
                        },
                    )
                })
                .collect(),
        )
    }

    #[test]
    fn plan_is_three_way() {
        let base = manifest_of(&[
            ("same.md", "a"),
            ("local-edit.md", "a"),
            ("remote-edit.md", "a"),
            ("both-edit.md", "a"),
            ("local-delete.md", "a"),
            ("remote-delete.md", "a"),
            ("delete-vs-edit.md", "a"),
        ]);
        let local = manifest_of(&[
            ("same.md", "a"),
            ("local-edit.md", "b"),
            ("remote-edit.md", "a"),
            ("both-edit.md", "b"),
            ("remote-delete.md", "a"),
            ("new-local.md", "n"),
            ("new-both.md", "x"),
        ]);
        let remote = manifest_of(&[
            ("same.md", "a"),
            ("local-edit.md", "a"),
            ("remote-edit.md", "c"),
            ("both-edit.md", "c"),
            ("local-delete.md", "a"),
            ("delete-vs-edit.md", "c"),
            ("new-remote.md", "n"),
            ("new-both.md", "y"),
        ]);
        let plan = plan_sync(&local, &remote, Some(&base));
        let action = |path: &str| {
            plan.entries
                .iter()
                .find(|entry| entry.path == path)
                .map(|entry| entry.action)
        };
        assert_eq!(plan.unchanged, 1);
        assert_eq!(action("local-edit.md"), Some(PlanAction::Upload));
        assert_eq!(action("remote-edit.md"), Some(PlanAction::Download));
        assert_eq!(action("both-edit.md"), Some(PlanAction::Conflict));
        assert_eq!(action("local-delete.md"), Some(PlanAction::DeleteRemote));
        assert_eq!(action("remote-delete.md"), Some(PlanAction::DeleteLocal));
        assert_eq!(action("delete-vs-edit.md"), Some(PlanAction::Conflict));
        assert_eq!(action("new-local.md"), Some(PlanAction::Upload));
        assert_eq!(action("new-remote.md"), Some(PlanAction::Download));
        assert_eq!(action("new-both.md"), Some(PlanAction::Conflict));
    }

    #[test]
    fn first_sync_differing_files_conflict() {
        let local = manifest_of(&[("a.md", "1"), ("only-local.md", "1")]);
        let remote = manifest_of(&[("a.md", "2"), ("only-remote.md", "1")]);
        let plan = plan_sync(&local, &remote, None);
        assert_eq!(plan.count(PlanAction::Conflict), 1);
        assert_eq!(plan.count(PlanAction::Upload), 1);
        assert_eq!(plan.count(PlanAction::Download), 1);
    }

    #[test]
    fn settings_sanitize_and_validate() {
        let settings = SyncSettings {
            git: GitSyncSettings {
                enabled: true,
                interval_minutes: 0,
            },
            remote: RemoteSyncSettings {
                kind: RemoteKind::S3,
                endpoint: " https://s3.example.com/ ".to_string(),
                bucket: " vault ".to_string(),
                region: String::new(),
                prefix: "/mindvault/main/".to_string(),
                username: " AKID ".to_string(),
                auto_enabled: true,
                interval_minutes: 99_999,
            },
        }
        .sanitized();
        assert_eq!(settings.git.interval_minutes, 1);
        assert_eq!(settings.remote.interval_minutes, 1440);
        assert_eq!(settings.remote.endpoint, "https://s3.example.com");
        assert_eq!(settings.remote.prefix, "mindvault/main");
        assert_eq!(settings.remote.region_or_default(), "us-east-1");
        assert!(settings.remote.validate().is_ok());
        assert!(settings.any_auto());

        let mut bad = settings.remote.clone();
        bad.endpoint = "ftp://example.com".to_string();
        assert!(bad.validate().is_err());
        bad.endpoint = "https://s3.example.com".to_string();
        bad.bucket.clear();
        assert!(bad.validate().is_err());
        // The secret is never a settings field: serialised settings
        // must not contain anything secret-shaped.
        let json = serde_json::to_string(&settings).unwrap();
        assert!(!json.contains("secret") && !json.contains("password"));
    }

    #[test]
    fn safe_rel_paths() {
        assert!(is_safe_rel_path("notes/a b.md"));
        assert!(!is_safe_rel_path("../escape.md"));
        assert!(!is_safe_rel_path("/abs.md"));
        assert!(!is_safe_rel_path("a/../../b.md"));
        assert!(!is_safe_rel_path("a\\b.md"));
        assert!(!is_safe_rel_path(""));
    }

    // -- local-directory mock transport ------------------------------------

    struct LocalDirTransport {
        root: PathBuf,
    }

    impl RemoteTransport for LocalDirTransport {
        fn get(&self, rel: &str) -> Result<Option<Vec<u8>>, String> {
            match std::fs::read(self.root.join(rel)) {
                Ok(bytes) => Ok(Some(bytes)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(error.to_string()),
            }
        }
        fn put(&self, rel: &str, bytes: &[u8]) -> Result<(), String> {
            let target = self.root.join(rel);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::write(target, bytes).map_err(|e| e.to_string())
        }
        fn delete(&self, rel: &str) -> Result<(), String> {
            match std::fs::remove_file(self.root.join(rel)) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(error.to_string()),
            }
        }
        fn describe(&self) -> String {
            format!("local {}", self.root.display())
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let unique = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "mindvault-sync-test-{}-{unique}-{tag}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn remote_sync_round_trip_with_local_mock() {
        let vault = temp_dir("vault");
        let remote_dir = temp_dir("remote");
        write(&vault.join("a.md"), "alpha");
        write(&vault.join("folder/b.md"), "beta");
        write(&vault.join(".mindvault/state.json"), "{}");
        write(&vault.join(".git/config"), "x");
        let transport = LocalDirTransport {
            root: remote_dir.clone(),
        };
        let base = vault.join(".mindvault/sync-base-test.json");

        // Dry run: plan only, nothing written remotely.
        let (plan, report) = remote_sync(&vault, &transport, &base, true).unwrap();
        assert_eq!(plan.count(PlanAction::Upload), 2);
        assert!(report.dry_run);
        assert!(!remote_dir.join("a.md").exists());

        // Real sync uploads + manifest; excluded dirs stay home.
        let (_plan, report) = remote_sync(&vault, &transport, &base, false).unwrap();
        assert_eq!(report.uploaded, 2);
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(
            std::fs::read_to_string(remote_dir.join("a.md")).unwrap(),
            "alpha"
        );
        assert!(remote_dir.join(REMOTE_MANIFEST).exists());
        assert!(!remote_dir.join(".mindvault/state.json").exists());
        assert!(base.exists());

        // Second sync: no-op.
        let (plan, report) = remote_sync(&vault, &transport, &base, false).unwrap();
        assert!(plan.entries.is_empty(), "{plan:?}");
        assert_eq!(report.unchanged, 2);

        // Remote edit downloads; local edit uploads; both-edit conflicts.
        write(&remote_dir.join("a.md"), "alpha-remote");
        // Keep the remote manifest honest, as another device would.
        let mut remote_manifest =
            Manifest::from_json(&std::fs::read(remote_dir.join(REMOTE_MANIFEST)).unwrap()).unwrap();
        remote_manifest.files.insert(
            "a.md".to_string(),
            ManifestEntry {
                sha256: sha256_hex(b"alpha-remote"),
                size: 12,
            },
        );
        write(
            &remote_dir.join(REMOTE_MANIFEST),
            &String::from_utf8(remote_manifest.to_json().unwrap()).unwrap(),
        );
        write(&vault.join("folder/b.md"), "beta-local");
        let (_plan, report) = remote_sync(&vault, &transport, &base, false).unwrap();
        assert_eq!(report.downloaded, 1);
        assert_eq!(report.uploaded, 1);
        assert_eq!(
            std::fs::read_to_string(vault.join("a.md")).unwrap(),
            "alpha-remote"
        );
        assert_eq!(
            std::fs::read_to_string(remote_dir.join("folder/b.md")).unwrap(),
            "beta-local"
        );

        // Both sides edit a.md -> conflict, neither overwritten.
        write(&vault.join("a.md"), "mine");
        write(&remote_dir.join("a.md"), "theirs");
        let mut remote_manifest =
            Manifest::from_json(&std::fs::read(remote_dir.join(REMOTE_MANIFEST)).unwrap()).unwrap();
        remote_manifest.files.insert(
            "a.md".to_string(),
            ManifestEntry {
                sha256: sha256_hex(b"theirs"),
                size: 6,
            },
        );
        write(
            &remote_dir.join(REMOTE_MANIFEST),
            &String::from_utf8(remote_manifest.to_json().unwrap()).unwrap(),
        );
        let (_plan, report) = remote_sync(&vault, &transport, &base, false).unwrap();
        assert_eq!(report.conflicts, vec!["a.md".to_string()]);
        assert_eq!(std::fs::read_to_string(vault.join("a.md")).unwrap(), "mine");
        assert_eq!(
            std::fs::read_to_string(remote_dir.join("a.md")).unwrap(),
            "theirs"
        );

        // Local delete propagates; remote delete moves local to .trash.
        std::fs::remove_file(vault.join("folder/b.md")).unwrap();
        let (_plan, report) = remote_sync(&vault, &transport, &base, false).unwrap();
        assert_eq!(report.deleted_remote, 1);
        assert!(!remote_dir.join("folder/b.md").exists());

        std::fs::remove_dir_all(&vault).ok();
        std::fs::remove_dir_all(&remote_dir).ok();
    }

    #[test]
    fn remote_delete_moves_local_file_to_trash() {
        let vault = temp_dir("vault-del");
        let remote_dir = temp_dir("remote-del");
        write(&vault.join("gone.md"), "bye");
        let transport = LocalDirTransport {
            root: remote_dir.clone(),
        };
        let base = vault.join(".mindvault/sync-base-test.json");
        remote_sync(&vault, &transport, &base, false).unwrap();
        // Another device deletes it: file + manifest entry gone.
        std::fs::remove_file(remote_dir.join("gone.md")).unwrap();
        let mut remote_manifest =
            Manifest::from_json(&std::fs::read(remote_dir.join(REMOTE_MANIFEST)).unwrap()).unwrap();
        remote_manifest.files.remove("gone.md");
        write(
            &remote_dir.join(REMOTE_MANIFEST),
            &String::from_utf8(remote_manifest.to_json().unwrap()).unwrap(),
        );
        let (_plan, report) = remote_sync(&vault, &transport, &base, false).unwrap();
        assert_eq!(report.deleted_local, 1);
        assert!(!vault.join("gone.md").exists());
        assert_eq!(
            std::fs::read_to_string(vault.join(".trash/gone.md")).unwrap(),
            "bye"
        );
        std::fs::remove_dir_all(&vault).ok();
        std::fs::remove_dir_all(&remote_dir).ok();
    }

    // -- local HTTP stub (WebDAV + S3 over real curl) ------------------------

    struct StubServer {
        port: u16,
        objects: Arc<Mutex<HashMap<String, Vec<u8>>>>,
        auth_headers: Arc<Mutex<Vec<(String, String, String)>>>, // method, path, authorization
    }

    fn start_stub() -> StubServer {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let objects: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::new(Mutex::new(HashMap::new()));
        let auth_headers: Arc<Mutex<Vec<(String, String, String)>>> =
            Arc::new(Mutex::new(Vec::new()));
        let objects_thread = objects.clone();
        let auth_thread = auth_headers.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let objects = objects_thread.clone();
                let auth_headers = auth_thread.clone();
                std::thread::spawn(move || {
                    handle_stub(&mut stream, &objects, &auth_headers);
                });
            }
        });
        StubServer {
            port,
            objects,
            auth_headers,
        }
    }

    fn handle_stub(
        stream: &mut std::net::TcpStream,
        objects: &Arc<Mutex<HashMap<String, Vec<u8>>>>,
        auth_headers: &Arc<Mutex<Vec<(String, String, String)>>>,
    ) {
        use std::io::{BufRead, BufReader};
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut request_line = String::new();
        if reader.read_line(&mut request_line).is_err() {
            return;
        }
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap_or_default().to_string();
        let path = parts.next().unwrap_or_default().to_string();
        let mut content_length = 0usize;
        let mut authorization = String::new();
        let mut expect_continue = false;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).is_err() || line == "\r\n" || line.is_empty() {
                break;
            }
            let lower = line.to_ascii_lowercase();
            if let Some(value) = lower.strip_prefix("content-length:") {
                content_length = value.trim().parse().unwrap_or(0);
            } else if lower.starts_with("authorization:") {
                authorization = line["authorization:".len()..].trim().to_string();
            } else if lower.starts_with("expect:") && lower.contains("100-continue") {
                expect_continue = true;
            }
        }
        if expect_continue {
            stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").ok();
        }
        let mut body = vec![0u8; content_length];
        reader.read_exact(&mut body).ok();
        auth_headers
            .lock()
            .unwrap()
            .push((method.clone(), path.clone(), authorization));
        let (status, payload): (&str, Vec<u8>) = match method.as_str() {
            "PUT" => {
                objects.lock().unwrap().insert(path.clone(), body);
                ("201 Created", Vec::new())
            }
            "GET" => match objects.lock().unwrap().get(&path) {
                Some(bytes) => ("200 OK", bytes.clone()),
                None => ("404 Not Found", b"not found".to_vec()),
            },
            "DELETE" => {
                objects.lock().unwrap().remove(&path);
                ("204 No Content", Vec::new())
            }
            "MKCOL" => ("201 Created", Vec::new()),
            _ => ("405 Method Not Allowed", Vec::new()),
        };
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            payload.len()
        );
        stream.write_all(response.as_bytes()).ok();
        stream.write_all(&payload).ok();
    }

    #[test]
    fn webdav_sync_over_http_stub() {
        let stub = start_stub();
        let vault = temp_dir("vault-dav");
        write(&vault.join("note one.md"), "hello dav");
        let settings = RemoteSyncSettings {
            kind: RemoteKind::WebDav,
            endpoint: format!("http://127.0.0.1:{}/dav", stub.port),
            prefix: "mindvault".to_string(),
            username: "me".to_string(),
            ..RemoteSyncSettings::default()
        };
        let transport = transport_for(&settings, "hunter2".to_string()).unwrap();
        let base = vault.join(".mindvault/sync-base-test.json");
        let (_plan, report) = remote_sync(&vault, transport.as_ref(), &base, false).unwrap();
        assert_eq!(report.uploaded, 1, "{:?}", report.errors);
        // Percent-encoded path under prefix; basic auth on the wire.
        let objects = stub.objects.lock().unwrap();
        assert_eq!(
            objects
                .get("/dav/mindvault/note%20one.md")
                .map(|b| b.as_slice()),
            Some(b"hello dav".as_slice())
        );
        assert!(objects.contains_key(&format!("/dav/mindvault/{REMOTE_MANIFEST}")));
        drop(objects);
        let auth = stub.auth_headers.lock().unwrap();
        assert!(
            auth.iter()
                .all(|(_, _, header)| header.starts_with("Basic ")),
            "{auth:?}"
        );
        // The password itself never travels in cleartext form.
        assert!(
            auth.iter()
                .all(|(_, _, header)| !header.contains("hunter2"))
        );
        std::fs::remove_dir_all(&vault).ok();
    }

    #[test]
    fn s3_sync_over_http_stub_signs_requests() {
        let stub = start_stub();
        let vault = temp_dir("vault-s3");
        write(&vault.join("note.md"), "hello s3");
        let settings = RemoteSyncSettings {
            kind: RemoteKind::S3,
            endpoint: format!("http://127.0.0.1:{}", stub.port),
            bucket: "my-vault".to_string(),
            region: "eu-west-1".to_string(),
            prefix: "main".to_string(),
            username: "AKIDEXAMPLE".to_string(),
            ..RemoteSyncSettings::default()
        };
        let transport = transport_for(&settings, "secret-key".to_string()).unwrap();
        let base = vault.join(".mindvault/sync-base-test.json");
        let (_plan, report) = remote_sync(&vault, transport.as_ref(), &base, false).unwrap();
        assert_eq!(report.uploaded, 1, "{:?}", report.errors);
        let objects = stub.objects.lock().unwrap();
        assert_eq!(
            objects.get("/my-vault/main/note.md").map(|b| b.as_slice()),
            Some(b"hello s3".as_slice())
        );
        drop(objects);
        let auth = stub.auth_headers.lock().unwrap();
        assert!(!auth.is_empty());
        for (_method, _path, header) in auth.iter() {
            assert!(
                header.starts_with("AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/"),
                "{header}"
            );
            assert!(header.contains("/eu-west-1/s3/aws4_request"), "{header}");
            assert!(
                header.contains("SignedHeaders=host;x-amz-content-sha256;x-amz-date"),
                "{header}"
            );
            assert!(!header.contains("secret-key"), "{header}");
        }
        std::fs::remove_dir_all(&vault).ok();
    }

    // -- git sync end-to-end ---------------------------------------------------

    fn git(dir: &Path, args: &[&str]) {
        let output = Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?} in {}: {}",
            dir.display(),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// Bare origin + two clones (a = the vault, b = other device),
    /// both tracking origin/main with one shared commit.
    fn git_fixture(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
        let root = temp_dir(tag);
        let origin = root.join("origin.git");
        let a = root.join("a");
        let b = root.join("b");
        std::fs::create_dir_all(&origin).unwrap();
        git(&origin, &["init", "--bare", "-b", "main"]);
        git(&root, &["clone", origin.to_str().unwrap(), "a"]);
        for dir in [&a] {
            git(dir, &["config", "user.email", "test@example.com"]);
            git(dir, &["config", "user.name", "Test"]);
            write(&dir.join("note.md"), "base\n");
            git(dir, &["add", "-A"]);
            git(dir, &["commit", "-m", "base"]);
            git(dir, &["push", "-u", "origin", "main"]);
        }
        git(&root, &["clone", origin.to_str().unwrap(), "b"]);
        git(&b, &["config", "user.email", "test@example.com"]);
        git(&b, &["config", "user.name", "Test"]);
        (root, a, b)
    }

    #[test]
    fn git_sync_commits_pulls_and_pushes() {
        let (root, a, b) = git_fixture("git-sync");
        // Other device pushes a new note; vault has an uncommitted edit.
        write(&b.join("from-b.md"), "b was here\n");
        git(&b, &["add", "-A"]);
        git(&b, &["commit", "-m", "b note"]);
        git(&b, &["push"]);
        write(&a.join("note.md"), "edited in vault\n");

        let report = git_sync_once(&a).unwrap();
        assert!(report.committed, "{report:?}");
        assert!(report.pulled, "{report:?}");
        assert!(report.pushed, "{report:?}");
        assert!(report.conflicts.is_empty());
        assert!(a.join("from-b.md").exists());
        // Origin now has the vault's edit.
        git(&b, &["pull"]);
        assert_eq!(
            std::fs::read_to_string(b.join("note.md")).unwrap(),
            "edited in vault\n"
        );
        // Second pass is a clean no-op.
        let report = git_sync_once(&a).unwrap();
        assert!(!report.committed && !report.pushed, "{report:?}");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn git_sync_conflict_keep_both_then_merge_and_push() {
        let (root, a, b) = git_fixture("git-conflict");
        write(&b.join("note.md"), "theirs\n");
        git(&b, &["commit", "-am", "theirs"]);
        git(&b, &["push"]);
        write(&a.join("note.md"), "mine\n");

        let report = git_sync_once(&a).unwrap();
        assert_eq!(report.conflicts, vec!["note.md".to_string()], "{report:?}");

        let message = resolve_git_conflict(&a, "note.md", ConflictChoice::KeepBoth).unwrap();
        assert!(message.contains("conflict-"), "{message}");
        assert_eq!(
            std::fs::read_to_string(a.join("note.md")).unwrap(),
            "mine\n"
        );
        let copies: Vec<PathBuf> = std::fs::read_dir(&a)
            .unwrap()
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .filter(|path| {
                path.file_name()
                    .map(|n| n.to_string_lossy().contains(".conflict-"))
                    .unwrap_or(false)
            })
            .collect();
        assert_eq!(copies.len(), 1);
        assert_eq!(std::fs::read_to_string(&copies[0]).unwrap(), "theirs\n");

        complete_git_merge(&a).unwrap();
        let report = git_sync_once(&a).unwrap();
        assert!(report.pushed, "{report:?}");
        git(&b, &["pull"]);
        assert_eq!(
            std::fs::read_to_string(b.join("note.md")).unwrap(),
            "mine\n"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn git_sync_conflict_keep_mine_and_theirs() {
        for (choice, expected) in [
            (ConflictChoice::KeepMine, "mine\n"),
            (ConflictChoice::KeepTheirs, "theirs\n"),
        ] {
            let (root, a, b) = git_fixture("git-choice");
            write(&b.join("note.md"), "theirs\n");
            git(&b, &["commit", "-am", "theirs"]);
            git(&b, &["push"]);
            write(&a.join("note.md"), "mine\n");
            let report = git_sync_once(&a).unwrap();
            assert_eq!(report.conflicts.len(), 1);
            resolve_git_conflict(&a, "note.md", choice).unwrap();
            assert_eq!(
                std::fs::read_to_string(a.join("note.md")).unwrap(),
                expected
            );
            complete_git_merge(&a).unwrap();
            std::fs::remove_dir_all(&root).ok();
        }
    }

    #[test]
    fn git_sync_without_remote_commits_locally() {
        let vault = temp_dir("git-local");
        git(&vault, &["init", "-b", "main"]);
        git(&vault, &["config", "user.email", "test@example.com"]);
        git(&vault, &["config", "user.name", "Test"]);
        write(&vault.join("note.md"), "hello\n");
        let report = git_sync_once(&vault).unwrap();
        assert!(report.committed);
        assert!(!report.pushed);
        assert!(
            report.message.contains("No git remote"),
            "{}",
            report.message
        );
        std::fs::remove_dir_all(&vault).ok();
    }
}
