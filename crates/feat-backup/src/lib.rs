//! Backup health (optional feature 10): scheduled zip backups of
//! the vault with a hash manifest, retention pruning, and a
//! restore-test that verifies archive integrity + manifest
//! hashes without touching the vault.
//!
//! Format choices, deliberately dependency-light (everything
//! below is already in the workspace lockfile — no new crates):
//!
//! - **Zip**: written/read directly (stored + deflate via
//!   `flate2`, CRC-32 implemented here). The `zip` crate is not
//!   in the lockfile; the subset needed is small and the output
//!   is a plain zip any tool can open.
//! - **Encryption**: optional password container (`.mvbackup`)
//!   wrapping the zip: PBKDF2-HMAC-SHA256 (200k iterations) →
//!   HKDF → ChaCha20 + encrypt-then-MAC HMAC-SHA256, the same
//!   vetted primitives `vault-sync` already uses. `age` and
//!   zip-AES were evaluated and rejected: both add a fresh dep
//!   tree (age: x25519/chacha20poly1305/scrypt/…; zip-AES: zip +
//!   aes + pbkdf2) for no capability this lacks. Trade-off,
//!   stated honestly: an encrypted backup needs MindVault (or
//!   this crate) to decrypt — it is not an age/zip file.
//! - **Excludes**: `.mindvault/cache`, any `target/` directory,
//!   and the backup destination itself when it lives in the vault.
//! - **Retention** only ever deletes `mindvault-backup-*` files
//!   inside the destination directory — never vault data.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use chacha20::ChaCha20;
use chacha20::cipher::{KeyIvInit, StreamCipher};
use hkdf::Hkdf;
use hmac::{Hmac, KeyInit, Mac};
use rand::RngCore;
use sha2::{Digest, Sha256};

type HmacSha256 = Hmac<Sha256>;

pub const MANIFEST_NAME: &str = ".mindvault-backup-manifest.txt";
pub const BACKUP_PREFIX: &str = "mindvault-backup-";
const ENCRYPTED_MAGIC: &[u8] = b"MVBACKUP1\n";
const PBKDF2_ITERS: u32 = 200_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestEntry {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Debug)]
pub struct BackupOptions {
    pub dest_dir: PathBuf,
    /// `None`/empty = plain zip. The password is never stored.
    pub password: Option<String>,
    /// Keep this many newest backups in `dest_dir` (0 = keep all).
    pub retention: usize,
    /// Filename stamp, e.g. `20261226-214900`.
    pub stamp: String,
    /// Creation timestamp recorded in the manifest.
    pub created: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupReport {
    pub path: PathBuf,
    pub files: usize,
    pub bytes: u64,
    pub encrypted: bool,
    pub pruned: Vec<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifyReport {
    pub files: usize,
    pub bytes: u64,
    pub created: String,
    pub encrypted: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackupStatus {
    pub count: usize,
    pub last_path: Option<PathBuf>,
    pub last_unix: Option<u64>,
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// CRC-32 (IEEE) for zip headers — table built per call is fine
/// at backup scale, but a const table is just as easy.
fn crc32(bytes: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0u32; 256];
        let mut i = 0;
        while i < 256 {
            let mut crc = i as u32;
            let mut bit = 0;
            while bit < 8 {
                crc = if crc & 1 != 0 {
                    0xEDB8_8320 ^ (crc >> 1)
                } else {
                    crc >> 1
                };
                bit += 1;
            }
            table[i] = crc;
            i += 1;
        }
        table
    };
    let mut crc = 0xFFFF_FFFFu32;
    for byte in bytes {
        crc = TABLE[((crc ^ u32::from(*byte)) & 0xFF) as usize] ^ (crc >> 8);
    }
    crc ^ 0xFFFF_FFFF
}

fn is_excluded(rel: &Path) -> bool {
    let parts: Vec<String> = rel
        .components()
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect();
    if parts.iter().any(|part| part == "target") {
        return true;
    }
    parts.len() >= 2 && parts[0] == ".mindvault" && parts[1] == "cache"
}

/// Vault files to back up: `(relative path with / separators,
/// absolute path)`, sorted. Symlinks are not followed.
pub fn collect_files(vault: &Path, dest_dir: &Path) -> io::Result<Vec<(String, PathBuf)>> {
    let dest_canon = fs::canonicalize(dest_dir).ok();
    let mut out = Vec::new();
    let mut stack = vec![vault.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let mut entries: Vec<PathBuf> = fs::read_dir(&dir)?
            .flatten()
            .map(|entry| entry.path())
            .collect();
        entries.sort();
        for path in entries {
            let rel = path
                .strip_prefix(vault)
                .map(|rel| rel.to_path_buf())
                .unwrap_or_else(|_| path.clone());
            if is_excluded(&rel) {
                continue;
            }
            let meta = fs::symlink_metadata(&path)?;
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                if dest_canon
                    .as_ref()
                    .is_some_and(|dest| fs::canonicalize(&path).ok().as_ref() == Some(dest))
                {
                    continue;
                }
                stack.push(path);
            } else if meta.is_file() {
                out.push((rel.to_string_lossy().replace('\\', "/"), path));
            }
        }
    }
    out.sort();
    Ok(out)
}

pub fn manifest_text(created: &str, entries: &[ManifestEntry]) -> String {
    let mut text = format!("mindvault-backup-manifest v1\ncreated={created}\n");
    for entry in entries {
        text.push_str(&format!("{} {} {}\n", entry.sha256, entry.size, entry.path));
    }
    text
}

pub fn parse_manifest(text: &str) -> Result<(String, Vec<ManifestEntry>), String> {
    let mut lines = text.lines();
    if lines.next() != Some("mindvault-backup-manifest v1") {
        return Err("not a MindVault backup manifest".to_string());
    }
    let mut created = String::new();
    let mut entries = Vec::new();
    for line in lines {
        if let Some(value) = line.strip_prefix("created=") {
            created = value.to_string();
            continue;
        }
        let mut parts = line.splitn(3, ' ');
        let (Some(sha256), Some(size), Some(path)) = (parts.next(), parts.next(), parts.next())
        else {
            return Err(format!("bad manifest line: {line}"));
        };
        entries.push(ManifestEntry {
            path: path.to_string(),
            size: size.parse().map_err(|_| format!("bad size in: {line}"))?,
            sha256: sha256.to_string(),
        });
    }
    Ok((created, entries))
}

fn write_zip(files: &[(String, Vec<u8>)]) -> io::Result<Vec<u8>> {
    let mut zip = Vec::new();
    let mut central = Vec::new();
    for (name, data) in files {
        let crc = crc32(data);
        let mut encoder =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(data)?;
        let deflated = encoder.finish()?;
        let (method, stored): (u16, &[u8]) = if deflated.len() < data.len() {
            (8, &deflated)
        } else {
            (0, data)
        };
        let offset = zip.len() as u32;
        let name_bytes = name.as_bytes();
        // Local file header (DOS date pinned to 1980-01-01; the
        // real creation time lives in the manifest).
        zip.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        zip.extend_from_slice(&20u16.to_le_bytes());
        zip.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 names
        zip.extend_from_slice(&method.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes()); // time
        zip.extend_from_slice(&0x21u16.to_le_bytes()); // date 1980-01-01
        zip.extend_from_slice(&crc.to_le_bytes());
        zip.extend_from_slice(&(stored.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(data.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(name_bytes);
        zip.extend_from_slice(stored);
        // Central directory entry.
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0x0800u16.to_le_bytes());
        central.extend_from_slice(&method.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0x21u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&(stored.len() as u32).to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&[0u8; 10]); // extra/comment/disk/attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // ext attrs
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }
    let central_offset = zip.len() as u32;
    zip.extend_from_slice(&central);
    zip.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    zip.extend_from_slice(&0u16.to_le_bytes());
    zip.extend_from_slice(&0u16.to_le_bytes());
    zip.extend_from_slice(&(files.len() as u16).to_le_bytes());
    zip.extend_from_slice(&(files.len() as u16).to_le_bytes());
    zip.extend_from_slice(&(central.len() as u32).to_le_bytes());
    zip.extend_from_slice(&central_offset.to_le_bytes());
    zip.extend_from_slice(&0u16.to_le_bytes());
    Ok(zip)
}

/// Read a zip written by [`write_zip`] (stored/deflate, no data
/// descriptors). Returns `(name, bytes)` pairs.
pub fn read_zip(bytes: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    fn u16_at(bytes: &[u8], at: usize) -> Result<u16, String> {
        bytes
            .get(at..at + 2)
            .map(|slice| u16::from_le_bytes([slice[0], slice[1]]))
            .ok_or_else(|| "truncated zip".to_string())
    }
    fn u32_at(bytes: &[u8], at: usize) -> Result<u32, String> {
        bytes
            .get(at..at + 4)
            .map(|slice| u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
            .ok_or_else(|| "truncated zip".to_string())
    }
    let mut files = Vec::new();
    let mut at = 0usize;
    loop {
        let signature = u32_at(bytes, at)?;
        if signature == 0x0201_4b50 || signature == 0x0605_4b50 {
            break;
        }
        if signature != 0x0403_4b50 {
            return Err(format!("bad zip signature at {at}"));
        }
        let method = u16_at(bytes, at + 8)?;
        let crc = u32_at(bytes, at + 14)?;
        let compressed_len = u32_at(bytes, at + 18)? as usize;
        let name_len = u16_at(bytes, at + 26)? as usize;
        let extra_len = u16_at(bytes, at + 28)? as usize;
        let name_start = at + 30;
        let data_start = name_start + name_len + extra_len;
        let name = bytes
            .get(name_start..name_start + name_len)
            .ok_or("truncated zip name")?;
        let name = String::from_utf8_lossy(name).into_owned();
        let stored = bytes
            .get(data_start..data_start + compressed_len)
            .ok_or("truncated zip data")?;
        let data = match method {
            0 => stored.to_vec(),
            8 => {
                let mut decoder = flate2::read::DeflateDecoder::new(stored);
                let mut data = Vec::new();
                decoder
                    .read_to_end(&mut data)
                    .map_err(|error| format!("inflate {name}: {error}"))?;
                data
            }
            other => return Err(format!("unsupported zip method {other} for {name}")),
        };
        if crc32(&data) != crc {
            return Err(format!("CRC mismatch in {name} (archive corrupted)"));
        }
        files.push((name, data));
        at = data_start + compressed_len;
    }
    Ok(files)
}

fn hmac_sha256(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut mac = match HmacSha256::new_from_slice(key) {
        Ok(mac) => mac,
        Err(_) => return [0u8; 32],
    };
    for part in parts {
        mac.update(part);
    }
    mac.finalize().into_bytes().into()
}

fn derive_keys(password: &str, salt: &[u8]) -> ([u8; 32], [u8; 32]) {
    // PBKDF2-HMAC-SHA256, single 32-byte block.
    let mut u = hmac_sha256(password.as_bytes(), &[salt, &1u32.to_be_bytes()]);
    let mut stretched = u;
    for _ in 1..PBKDF2_ITERS {
        u = hmac_sha256(password.as_bytes(), &[&u]);
        for (a, b) in stretched.iter_mut().zip(u.iter()) {
            *a ^= *b;
        }
    }
    let hkdf = Hkdf::<Sha256>::new(Some(salt), &stretched);
    let mut enc = [0u8; 32];
    let mut mac = [0u8; 32];
    let _ = hkdf.expand(b"mindvault-backup-v1 enc", &mut enc);
    let _ = hkdf.expand(b"mindvault-backup-v1 mac", &mut mac);
    (enc, mac)
}

/// Encrypt zip bytes into the `.mvbackup` container:
/// magic || salt(16) || nonce(12) || ciphertext || HMAC tag(32).
pub fn encrypt_backup(zip: &[u8], password: &str) -> Vec<u8> {
    let mut salt = [0u8; 16];
    let mut nonce = [0u8; 12];
    rand::rng().fill_bytes(&mut salt);
    rand::rng().fill_bytes(&mut nonce);
    let (enc_key, mac_key) = derive_keys(password, &salt);
    let mut ciphertext = zip.to_vec();
    ChaCha20::new(&enc_key.into(), &nonce.into()).apply_keystream(&mut ciphertext);
    let mut out = Vec::new();
    out.extend_from_slice(ENCRYPTED_MAGIC);
    out.extend_from_slice(&salt);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ciphertext);
    let tag = hmac_sha256(&mac_key, &[&out]);
    out.extend_from_slice(&tag);
    out
}

pub fn is_encrypted(bytes: &[u8]) -> bool {
    bytes.starts_with(ENCRYPTED_MAGIC)
}

pub fn decrypt_backup(bytes: &[u8], password: &str) -> Result<Vec<u8>, String> {
    if !is_encrypted(bytes) {
        return Err("not an encrypted MindVault backup".to_string());
    }
    let header = ENCRYPTED_MAGIC.len() + 16 + 12;
    if bytes.len() < header + 32 {
        return Err("truncated encrypted backup".to_string());
    }
    let (body, tag) = bytes.split_at(bytes.len() - 32);
    let salt = &bytes[ENCRYPTED_MAGIC.len()..ENCRYPTED_MAGIC.len() + 16];
    let nonce: [u8; 12] = bytes[ENCRYPTED_MAGIC.len() + 16..header]
        .try_into()
        .map_err(|_| "bad nonce".to_string())?;
    let (enc_key, mac_key) = derive_keys(password, salt);
    let mut mac = HmacSha256::new_from_slice(&mac_key).map_err(|_| "MAC key error".to_string())?;
    mac.update(body);
    mac.verify_slice(tag)
        .map_err(|_| "wrong password or corrupted backup".to_string())?;
    let mut plaintext = body[header..].to_vec();
    ChaCha20::new(&enc_key.into(), &nonce.into()).apply_keystream(&mut plaintext);
    Ok(plaintext)
}

/// Create a backup of `vault` per `options`, then prune retention.
pub fn create_backup(vault: &Path, options: &BackupOptions) -> io::Result<BackupReport> {
    fs::create_dir_all(&options.dest_dir)?;
    let collected = collect_files(vault, &options.dest_dir)?;
    let mut entries = Vec::new();
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    for (rel, path) in &collected {
        let data = fs::read(path)?;
        entries.push(ManifestEntry {
            path: rel.clone(),
            size: data.len() as u64,
            sha256: sha256_hex(&data),
        });
        files.push((rel.clone(), data));
    }
    let manifest = manifest_text(&options.created, &entries);
    files.insert(0, (MANIFEST_NAME.to_string(), manifest.into_bytes()));
    let zip = write_zip(&files)?;
    let password = options
        .password
        .as_deref()
        .filter(|password| !password.is_empty());
    let (bytes, extension) = match password {
        Some(password) => (encrypt_backup(&zip, password), "mvbackup"),
        None => (zip, "zip"),
    };
    let path = options
        .dest_dir
        .join(format!("{BACKUP_PREFIX}{}.{extension}", options.stamp));
    // Never overwrite an existing backup: suffix -2, -3, …
    let mut candidate = path.clone();
    let mut n = 2;
    while candidate.exists() {
        candidate = options
            .dest_dir
            .join(format!("{BACKUP_PREFIX}{}-{n}.{extension}", options.stamp));
        n += 1;
    }
    let tmp = candidate.with_extension("tmp");
    fs::write(&tmp, &bytes)?;
    fs::rename(&tmp, &candidate)?;
    let pruned = prune_retention(&options.dest_dir, options.retention)?;
    Ok(BackupReport {
        path: candidate,
        files: entries.len(),
        bytes: bytes.len() as u64,
        encrypted: password.is_some(),
        pruned,
    })
}

fn backup_files(dest_dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    if !dest_dir.is_dir() {
        return Ok(files);
    }
    for entry in fs::read_dir(dest_dir)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(BACKUP_PREFIX)
            && (name.ends_with(".zip") || name.ends_with(".mvbackup"))
            && entry.path().is_file()
        {
            files.push(entry.path());
        }
    }
    // Stamp names sort chronologically.
    files.sort();
    Ok(files)
}

/// Delete all but the `keep` newest backups in `dest_dir`
/// (`keep == 0` keeps everything). Only `mindvault-backup-*`
/// archives in that directory are ever touched.
pub fn prune_retention(dest_dir: &Path, keep: usize) -> io::Result<Vec<PathBuf>> {
    if keep == 0 {
        return Ok(Vec::new());
    }
    let files = backup_files(dest_dir)?;
    if files.len() <= keep {
        return Ok(Vec::new());
    }
    let mut pruned = Vec::new();
    for path in &files[..files.len() - keep] {
        fs::remove_file(path)?;
        pruned.push(path.clone());
    }
    Ok(pruned)
}

pub fn status(dest_dir: &Path) -> BackupStatus {
    let files = backup_files(dest_dir).unwrap_or_default();
    let last_path = files.last().cloned();
    let last_unix = last_path.as_ref().and_then(|path| {
        fs::metadata(path)
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_secs())
    });
    BackupStatus {
        count: files.len(),
        last_path,
        last_unix,
    }
}

/// When the next scheduled backup is due (unix seconds), or
/// `None` when scheduling is off (`interval_hours == 0`).
/// No previous backup = due now.
pub fn next_due(last_unix: Option<u64>, interval_hours: u64, now_unix: u64) -> Option<u64> {
    if interval_hours == 0 {
        return None;
    }
    Some(match last_unix {
        Some(last) => last + interval_hours * 3600,
        None => now_unix,
    })
}

pub fn is_due(last_unix: Option<u64>, interval_hours: u64, now_unix: u64) -> bool {
    next_due(last_unix, interval_hours, now_unix).is_some_and(|due| now_unix >= due)
}

/// Restore-test: verify archive integrity (zip CRCs / encryption
/// MAC) and every manifest hash. Reads only; never extracts.
pub fn verify_backup(path: &Path, password: Option<&str>) -> Result<VerifyReport, String> {
    let bytes =
        fs::read(path).map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let encrypted = is_encrypted(&bytes);
    let zip = if encrypted {
        let password = password
            .filter(|password| !password.is_empty())
            .ok_or("backup is encrypted — password required to verify")?;
        decrypt_backup(&bytes, password)?
    } else {
        bytes
    };
    let files = read_zip(&zip)?;
    let manifest = files
        .iter()
        .find(|(name, _)| name == MANIFEST_NAME)
        .ok_or("backup has no manifest")?;
    let manifest_text = String::from_utf8_lossy(&manifest.1).into_owned();
    let (created, entries) = parse_manifest(&manifest_text)?;
    let mut total = 0u64;
    for entry in &entries {
        let file = files
            .iter()
            .find(|(name, _)| name == &entry.path)
            .ok_or_else(|| format!("manifest file missing from archive: {}", entry.path))?;
        if file.1.len() as u64 != entry.size {
            return Err(format!("size mismatch for {}", entry.path));
        }
        if sha256_hex(&file.1) != entry.sha256 {
            return Err(format!(
                "SHA-256 mismatch for {} (archive tampered or corrupted)",
                entry.path
            ));
        }
        total += entry.size;
    }
    Ok(VerifyReport {
        files: entries.len(),
        bytes: total,
        created,
        encrypted,
    })
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("feat-backup-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample_vault(name: &str) -> (PathBuf, PathBuf) {
        let root = temp_dir(name);
        let vault = root.join("vault");
        let dest = root.join("backups");
        fs::create_dir_all(vault.join("notes")).unwrap();
        fs::create_dir_all(vault.join(".mindvault/cache")).unwrap();
        fs::create_dir_all(vault.join("target/debug")).unwrap();
        fs::write(vault.join("notes/a.md"), "# A\nhello hello hello\n").unwrap();
        fs::write(vault.join("b.md"), "bee").unwrap();
        fs::write(vault.join(".mindvault/cache/x.bin"), "cache").unwrap();
        fs::write(vault.join("target/debug/app"), "binary").unwrap();
        (vault, dest)
    }

    fn options(dest: &Path, stamp: &str) -> BackupOptions {
        BackupOptions {
            dest_dir: dest.to_path_buf(),
            password: None,
            retention: 0,
            stamp: stamp.to_string(),
            created: "2026-12-26T21:00:00+06:00".to_string(),
        }
    }

    #[test]
    fn backup_manifest_excludes_and_verifies() {
        let (vault, dest) = sample_vault("basic");
        let report = create_backup(&vault, &options(&dest, "20261226-210000")).unwrap();
        assert_eq!(report.files, 2, "cache/target excluded");
        assert!(!report.encrypted);
        let verify = verify_backup(&report.path, None).unwrap();
        assert_eq!(verify.files, 2);
        assert_eq!(verify.created, "2026-12-26T21:00:00+06:00");
        // Plain zip readable + manifest round-trips.
        let files = read_zip(&fs::read(&report.path).unwrap()).unwrap();
        assert!(files.iter().any(|(name, _)| name == "notes/a.md"));
        assert!(!files.iter().any(|(name, _)| name.contains("cache")));
        let _ = fs::remove_dir_all(vault.parent().unwrap());
    }

    #[test]
    fn tamper_detection_and_encryption() {
        let (vault, dest) = sample_vault("tamper");
        let report = create_backup(&vault, &options(&dest, "20261226-210000")).unwrap();
        let mut bytes = fs::read(&report.path).unwrap();
        // Flip a byte inside the stored "bee" file data.
        let at = bytes.windows(3).position(|w| w == b"bee").unwrap();
        bytes[at] = b'B';
        let tampered = dest.join("mindvault-backup-tampered.zip");
        fs::write(&tampered, &bytes).unwrap();
        assert!(verify_backup(&tampered, None).is_err(), "tamper detected");

        let mut encrypted_options = options(&dest, "20261226-220000");
        encrypted_options.password = Some("correct horse".to_string());
        let encrypted = create_backup(&vault, &encrypted_options).unwrap();
        assert!(encrypted.encrypted);
        assert!(verify_backup(&encrypted.path, None).is_err());
        assert!(verify_backup(&encrypted.path, Some("wrong")).is_err());
        let verify = verify_backup(&encrypted.path, Some("correct horse")).unwrap();
        assert!(verify.encrypted && verify.files == 2);
        let _ = fs::remove_dir_all(vault.parent().unwrap());
    }

    #[test]
    fn retention_prunes_only_old_backups() {
        let (vault, dest) = sample_vault("retention");
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("keep-me.txt"), "not a backup").unwrap();
        for stamp in ["20261224-210000", "20261225-210000", "20261226-210000"] {
            create_backup(&vault, &options(&dest, stamp)).unwrap();
        }
        let pruned = prune_retention(&dest, 2).unwrap();
        assert_eq!(pruned.len(), 1);
        assert!(dest.join("keep-me.txt").exists());
        assert_eq!(status(&dest).count, 2);
        assert!(vault.join("b.md").exists(), "vault data untouched");
        // Schedule math.
        assert_eq!(next_due(Some(1000), 24, 2000), Some(1000 + 24 * 3600));
        assert_eq!(next_due(None, 0, 2000), None);
        assert!(is_due(None, 24, 2000));
        assert!(!is_due(Some(2000), 24, 2000));
        let _ = fs::remove_dir_all(vault.parent().unwrap());
    }
}
