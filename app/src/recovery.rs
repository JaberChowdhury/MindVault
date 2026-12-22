//! File recovery: per-note version snapshots plus crash recovery of
//! unsaved buffers. Two stores, deliberately in two places:
//!
//! * **Snapshots** live inside the vault, under
//!   `<vault>/.mindvault/snapshots/`, mirroring the note's vault-relative
//!   path with the extension dropped: `notes/Foo.md` snapshots into
//!   `.mindvault/snapshots/notes/Foo/`. Each snapshot is one plain
//!   markdown file named `<unix-millis>-<content-hash>-<kind>.md`, so the
//!   store is inspectable (and recoverable) with nothing but a file
//!   manager. `.mindvault` starts with a dot, so the vault scan, the
//!   watcher and the vault index all skip it, and a `.gitignore`
//!   containing `*` is dropped beside the snapshots so they never
//!   pollute the vault's git status. What gets snapshotted is the
//!   *previous* on-disk version, captured just before a save overwrites
//!   it (plus manual snapshots and the pre-restore safety copy): the
//!   current version is the note file itself, so history only needs the
//!   versions a save would otherwise destroy.
//! * **Crash recovery** lives in the config dir,
//!   `~/.config/mindvault/recovery.json` (beside `state.json`), because
//!   it is session state, not vault content: it holds the full text of
//!   every dirty buffer (path-backed or untitled), tagged with the vault
//!   it belongs to. It is rewritten (throttled) as the user types, so a
//!   crash or `kill -9` loses at most about a second of typing. A clean
//!   shutdown rewrites it with whatever is still dirty — normally
//!   nothing — so leftover entries on startup unambiguously mean the
//!   previous session did not finish saving. Entries for other vaults
//!   are preserved until that vault is opened again.
//!
//! Bounds, so neither store can grow without limit: a snapshot is taken
//! at most once per [`SNAPSHOT_MIN_INTERVAL_MS`] per note (manual and
//! pre-restore snapshots bypass the throttle, never the dedupe), content
//! identical to the newest snapshot is never re-snapshotted, at most
//! [`MAX_SNAPSHOTS_PER_NOTE`] snapshots and [`MAX_SNAPSHOT_AGE_MS`] of
//! history are kept per note (the newest is always kept), and notes
//! larger than [`MAX_SNAPSHOT_BYTES`] are not snapshotted at all.
//! Recovery data has no size cap: an unsaved buffer is exactly the thing
//! that must not be dropped for being large.
//!
//! Known limits: renaming a note through the app moves its snapshot
//! directory with it; renaming outside the app orphans the old snapshots
//! under the old name (they are still on disk, just not listed). Two
//! app instances on the same vault share both stores last-writer-wins.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::save::atomic_write;
use crate::watcher::content_hash;

/// Minimum gap between automatic (on-save) snapshots of one note.
/// Autosave fires after 1.5s of quiet, so without this every pause in
/// typing would mint a version; a minute keeps history useful and small.
pub const SNAPSHOT_MIN_INTERVAL_MS: u64 = 60_000;
/// Retention cap per note, newest first.
pub const MAX_SNAPSHOTS_PER_NOTE: usize = 50;
/// Retention cap by age. The newest snapshot is kept even past this, so
/// returning to a note after a long break never finds an empty history.
pub const MAX_SNAPSHOT_AGE_MS: u64 = 30 * 24 * 60 * 60 * 1000;
/// Notes larger than this are not snapshotted (they still save, and
/// crash recovery still covers their dirty buffers).
pub const MAX_SNAPSHOT_BYTES: usize = 8 * 1024 * 1024;
/// Format version written into `recovery.json`.
pub const RECOVERY_VERSION: u32 = 1;

/// Why a snapshot was taken; recorded in its file name and shown in the
/// restore list so a manual copy is distinguishable from save history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapshotKind {
    /// The previous on-disk version, captured as a save overwrote it.
    Save,
    /// "Snapshot now" in the file-recovery dialog (may be a dirty buffer).
    Manual,
    /// The buffer as it was just before a snapshot restore replaced it,
    /// so restoring is itself undoable.
    PreRestore,
    /// The contents just before a vault-wide search & replace changed
    /// the note (see `vault_replace.rs`): the way back for closed
    /// notes, which have no editor undo.
    VaultReplace,
}

impl SnapshotKind {
    fn as_str(self) -> &'static str {
        match self {
            SnapshotKind::Save => "save",
            SnapshotKind::Manual => "manual",
            SnapshotKind::PreRestore => "pre-restore",
            SnapshotKind::VaultReplace => "vault-replace",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "save" => Some(SnapshotKind::Save),
            "manual" => Some(SnapshotKind::Manual),
            "pre-restore" => Some(SnapshotKind::PreRestore),
            "vault-replace" => Some(SnapshotKind::VaultReplace),
            _ => None,
        }
    }

    /// Human label for the restore list.
    pub fn label(self) -> &'static str {
        match self {
            SnapshotKind::Save => "before save",
            SnapshotKind::Manual => "manual",
            SnapshotKind::PreRestore => "before restore",
            SnapshotKind::VaultReplace => "before vault replace",
        }
    }
}

/// One snapshot file, as listed for the restore dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotEntry {
    pub path: PathBuf,
    pub taken_at_ms: u64,
    pub hash: u64,
    pub kind: SnapshotKind,
    pub size_bytes: u64,
}

/// What a [`take_snapshot`] call did. Skips are normal outcomes, not
/// errors: dedupe and throttle are the policy working as intended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SnapshotOutcome {
    Written(PathBuf),
    /// Identical to the newest snapshot; nothing new to keep.
    SkippedUnchanged,
    /// A snapshot was taken too recently (automatic snapshots only).
    SkippedThrottled,
    /// Larger than [`MAX_SNAPSHOT_BYTES`].
    SkippedTooLarge,
}

/// Milliseconds since the Unix epoch, for snapshot names and timestamps.
/// A clock before the epoch yields 0 rather than failing.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// `note` relative to `vault`, or `None` when the note is not inside the
/// vault. Falls back to canonicalized paths so a vault opened through a
/// symlinked or `..`-containing path still matches its notes.
pub fn relative_note_path(vault: &Path, note: &Path) -> Option<PathBuf> {
    if let Ok(relative) = note.strip_prefix(vault) {
        return Some(relative.to_path_buf());
    }
    let vault = fs::canonicalize(vault).ok()?;
    let note = fs::canonicalize(note).ok()?;
    note.strip_prefix(&vault).ok().map(Path::to_path_buf)
}

/// Where snapshots of the note at vault-relative `relative` live.
/// `None` for paths that must never be snapshotted: anything escaping
/// the vault, hidden components (the scan never shows those notes), or
/// the snapshot store itself.
pub fn snapshot_dir(vault: &Path, relative: &Path) -> Option<PathBuf> {
    let mut mirrored = PathBuf::new();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return None;
        };
        if name.to_string_lossy().starts_with('.') {
            return None;
        }
        mirrored.push(name);
    }
    if mirrored.as_os_str().is_empty() {
        return None;
    }
    // `notes/Foo.md` -> `notes/Foo`; `notes/Foo.bar.md` -> `notes/Foo.bar`.
    // A folder and a note sharing a stem (`Foo/` beside `Foo.md`) share
    // the directory prefix without colliding: snapshot files sit beside
    // the subdirectories.
    let mirrored = mirrored.with_extension("");
    if mirrored.as_os_str().is_empty() {
        return None;
    }
    Some(vault.join(".mindvault").join("snapshots").join(mirrored))
}

/// All snapshots of one note, newest first. Files that do not parse as
/// snapshot names (temp files, user droppings) are ignored, not deleted.
pub fn list_snapshots(vault: &Path, relative: &Path) -> Vec<SnapshotEntry> {
    match snapshot_dir(vault, relative) {
        Some(dir) => list_snapshots_in(&dir),
        None => Vec::new(),
    }
}

fn list_snapshots_in(dir: &Path) -> Vec<SnapshotEntry> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut snapshots: Vec<SnapshotEntry> = entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let name = entry.file_name();
            let (taken_at_ms, hash, kind) = parse_snapshot_name(&name.to_string_lossy())?;
            let size_bytes = entry.metadata().map(|meta| meta.len()).unwrap_or(0);
            Some(SnapshotEntry {
                path: entry.path(),
                taken_at_ms,
                hash,
                kind,
                size_bytes,
            })
        })
        .collect();
    snapshots.sort_by(|a, b| {
        b.taken_at_ms
            .cmp(&a.taken_at_ms)
            .then_with(|| b.path.cmp(&a.path))
    });
    snapshots
}

/// `<millis>-<hash hex>-<kind>.md`. The hash is in the name so dedupe
/// needs no file reads; the kind may itself contain a hyphen.
pub(crate) fn parse_snapshot_name(name: &str) -> Option<(u64, u64, SnapshotKind)> {
    let stem = name.strip_suffix(".md")?;
    let mut parts = stem.splitn(3, '-');
    let taken_at_ms: u64 = parts.next()?.parse().ok()?;
    let hash = u64::from_str_radix(parts.next()?, 16).ok()?;
    let kind = SnapshotKind::parse(parts.next()?)?;
    Some((taken_at_ms, hash, kind))
}

/// Snapshot `content` for the note at vault-relative `relative`, subject
/// to the module-level bounds. `force` bypasses the throttle (manual and
/// pre-restore snapshots) but never the dedupe or the size cap. Time is
/// injected so throttle/prune behaviour is unit-testable.
pub fn take_snapshot(
    vault: &Path,
    relative: &Path,
    content: &str,
    kind: SnapshotKind,
    now_ms: u64,
    force: bool,
) -> io::Result<SnapshotOutcome> {
    if content.len() > MAX_SNAPSHOT_BYTES {
        return Ok(SnapshotOutcome::SkippedTooLarge);
    }
    let Some(dir) = snapshot_dir(vault, relative) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("cannot snapshot {}", relative.display()),
        ));
    };
    let hash = content_hash(content.as_bytes());
    let existing = list_snapshots_in(&dir);
    if let Some(newest) = existing.first() {
        // Clock skew: a snapshot dated in the future (clock set back,
        // vault copied from a machine ahead of this one) sorts as
        // "newest" until real time catches up — possibly years. It
        // must not throttle automatic snapshots for that whole span,
        // and dedupe must look past it, or version history silently
        // stops being recorded. A future-dated newest therefore
        // dedupes against *any* existing snapshot and never throttles.
        let newest_is_future = newest.taken_at_ms > now_ms.saturating_add(SNAPSHOT_MIN_INTERVAL_MS);
        if newest.hash == hash || (newest_is_future && existing.iter().any(|s| s.hash == hash)) {
            return Ok(SnapshotOutcome::SkippedUnchanged);
        }
        if !force
            && !newest_is_future
            && newest.taken_at_ms.saturating_add(SNAPSHOT_MIN_INTERVAL_MS) > now_ms
        {
            return Ok(SnapshotOutcome::SkippedThrottled);
        }
    }
    fs::create_dir_all(&dir)?;
    ensure_store_gitignore(vault);
    let path = dir.join(format!("{now_ms:013}-{hash:016x}-{}.md", kind.as_str()));
    atomic_write(&path, content)?;
    prune_snapshots(&dir, now_ms);
    Ok(SnapshotOutcome::Written(path))
}

/// The full text of one snapshot, exactly as it was taken.
pub fn read_snapshot(entry: &SnapshotEntry) -> io::Result<String> {
    fs::read_to_string(&entry.path)
}

/// Move a note's snapshot directory when the note is renamed/moved inside
/// the vault, so its history follows it. Best effort: if the destination
/// already has snapshots (a note recreated at a previously used path),
/// both are kept where they are rather than merged or overwritten.
pub fn move_snapshots(vault: &Path, from_relative: &Path, to_relative: &Path) {
    let (Some(from), Some(to)) = (
        snapshot_dir(vault, from_relative),
        snapshot_dir(vault, to_relative),
    ) else {
        return;
    };
    if from == to || !from.is_dir() || to.exists() {
        return;
    }
    if let Some(parent) = to.parent() {
        crate::diagnostics::warn_on_err("creating snapshot folder", fs::create_dir_all(parent));
    }
    crate::diagnostics::warn_on_err(
        &format!("moving note snapshots to {}", to.display()),
        fs::rename(&from, &to),
    );
}

/// Keep snapshots out of the vault's git history/status. Best effort: a
/// failure here must not fail the snapshot itself.
fn ensure_store_gitignore(vault: &Path) {
    let gitignore = vault.join(".mindvault").join(".gitignore");
    if !gitignore.exists() {
        crate::diagnostics::warn_on_err(
            "writing snapshot .gitignore",
            atomic_write(&gitignore, "*\n"),
        );
    }
}

/// Enforce the count/age retention caps for one note's directory.
/// Deletion failures are ignored: a snapshot that cannot be pruned is
/// retried on the next snapshot, and must not fail the current one.
fn prune_snapshots(dir: &Path, now_ms: u64) {
    for (index, entry) in list_snapshots_in(dir).into_iter().enumerate() {
        let too_many = index >= MAX_SNAPSHOTS_PER_NOTE;
        let too_old = index > 0 && now_ms.saturating_sub(entry.taken_at_ms) > MAX_SNAPSHOT_AGE_MS;
        if too_many || too_old {
            crate::diagnostics::warn_on_err(
                &format!("pruning old snapshot {}", entry.path.display()),
                fs::remove_file(&entry.path),
            );
        }
    }
}

// ---- crash recovery -------------------------------------------------------

/// One dirty buffer, persisted so a crash cannot lose it. `content` is
/// the complete file text (frontmatter included), exactly what a save
/// would have written.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RecoveryEntry {
    /// Canonicalized vault this buffer belongs to; `None` when no vault
    /// was open. Filled in by [`sync_recovery`], not the caller.
    #[serde(default)]
    pub vault_path: Option<String>,
    /// Vault-relative note path; `None` for an untitled note.
    #[serde(default)]
    pub rel_path: Option<String>,
    /// Absolute note path, for a note outside the open vault.
    #[serde(default)]
    pub abs_path: Option<String>,
    pub title: String,
    pub content: String,
    /// Hash of the file as last loaded/saved when the buffer diverged.
    /// On restore, a different hash on disk means the file also changed
    /// externally, which becomes a conflict instead of an overwrite.
    #[serde(default)]
    pub base_hash: Option<u64>,
    #[serde(default)]
    pub saved_at_ms: u64,
}

/// The `recovery.json` document.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RecoveryFile {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub entries: Vec<RecoveryEntry>,
}

/// `recovery.json` beside the global `state.json` (same platform
/// config-dir resolution: `%APPDATA%\MindVault` on Windows,
/// `~/.config/mindvault` elsewhere).
pub fn recovery_file_path() -> Option<PathBuf> {
    crate::platform::config_dir().map(|dir| dir.join("recovery.json"))
}

/// How a vault is keyed in the recovery file: canonicalized when
/// possible, so opening the same vault through different path spellings
/// still finds its entries.
fn vault_key(vault: Option<&Path>) -> Option<String> {
    vault.map(|path| {
        fs::canonicalize(path)
            .unwrap_or_else(|_| path.to_path_buf())
            .to_string_lossy()
            .into_owned()
    })
}

/// Largest recovery file that will be parsed. Dirty buffers are
/// legitimately large, so this is generous; it exists so a hostile or
/// runaway file cannot OOM the app at startup. Anything bigger is
/// moved aside like a corrupt file, never deleted.
pub const MAX_RECOVERY_BYTES: u64 = 512 * 1024 * 1024;

/// Read the recovery file. Missing means no leftover buffers. Corrupt
/// (or implausibly large) means something is wrong that silently
/// discarding would make worse, so the file is renamed aside
/// (`recovery.json.corrupt-<millis>`, uniquified so an earlier aside
/// is never overwritten) for manual salvage and treated as empty.
pub fn load_recovery(path: &Path) -> RecoveryFile {
    let oversized = fs::metadata(path)
        .map(|meta| meta.len() > MAX_RECOVERY_BYTES)
        .unwrap_or(false);
    let parsed = if oversized {
        None
    } else {
        let Ok(bytes) = fs::read(path) else {
            return RecoveryFile::default();
        };
        serde_json::from_slice(&bytes).ok()
    };
    match parsed {
        Some(file) => file,
        None => {
            for n in 0..100 {
                let aside = if n == 0 {
                    path.with_extension(format!("json.corrupt-{}", now_ms()))
                } else {
                    path.with_extension(format!("json.corrupt-{}-{n}", now_ms()))
                };
                if !aside.exists() && fs::rename(path, &aside).is_ok() {
                    break;
                }
            }
            RecoveryFile::default()
        }
    }
}

/// Replace the recovery entries for `vault` with `entries` (the current
/// dirty buffers), preserving entries belonging to other vaults. An
/// empty `entries` is how a clean shutdown clears its leftovers. The
/// write is atomic: a crash mid-sync leaves the previous recovery data,
/// never a truncated file.
pub fn sync_recovery(
    path: &Path,
    vault: Option<&Path>,
    entries: Vec<RecoveryEntry>,
) -> io::Result<()> {
    let key = vault_key(vault);
    let mut file = load_recovery(path);
    file.version = RECOVERY_VERSION;
    file.entries.retain(|entry| entry.vault_path != key);
    file.entries.extend(entries.into_iter().map(|mut entry| {
        entry.vault_path = key.clone();
        entry
    }));
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_vec_pretty(&file)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    crate::save::atomic_write_bytes(path, &json)
}

/// The leftover buffers belonging to `vault` (`None` = no vault open).
pub fn entries_for_vault(file: &RecoveryFile, vault: Option<&Path>) -> Vec<RecoveryEntry> {
    let key = vault_key(vault);
    file.entries
        .iter()
        .filter(|entry| entry.vault_path == key)
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    /// A fresh directory per test, removed on drop (same pattern as
    /// `save.rs` tests).
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> io::Result<Self> {
            let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "mindvault-recovery-test-{label}-{}-{n}",
                std::process::id()
            ));
            fs::create_dir_all(&dir)?;
            Ok(Self(dir))
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn entry(title: &str, content: &str) -> RecoveryEntry {
        RecoveryEntry {
            vault_path: None,
            rel_path: Some(format!("{title}.md")),
            abs_path: None,
            title: title.to_string(),
            content: content.to_string(),
            base_hash: Some(content_hash(b"base")),
            saved_at_ms: 42,
        }
    }

    #[test]
    fn snapshot_write_list_and_read_back_exactly() -> io::Result<()> {
        let vault = TempDir::new("write")?;
        let relative = Path::new("notes/Foo.md");
        let content = "---\ntags: [a]\n---\n# Foo\n\nbody \u{2014} unicode\n";
        let outcome = take_snapshot(
            &vault.0,
            relative,
            content,
            SnapshotKind::Save,
            1_000,
            false,
        )?;
        assert!(matches!(outcome, SnapshotOutcome::Written(_)));
        // Mirrored layout under the hidden store, with a gitignore.
        assert!(vault.0.join(".mindvault/snapshots/notes/Foo").is_dir());
        assert_eq!(
            fs::read_to_string(vault.0.join(".mindvault/.gitignore"))?,
            "*\n"
        );
        let listed = list_snapshots(&vault.0, relative);
        assert_eq!(listed.len(), 1);
        let first = &listed[0];
        assert_eq!(first.taken_at_ms, 1_000);
        assert_eq!(first.kind, SnapshotKind::Save);
        assert_eq!(first.size_bytes, content.len() as u64);
        assert_eq!(read_snapshot(first)?, content);
        Ok(())
    }

    #[test]
    fn unchanged_content_is_never_resnapshotted() -> io::Result<()> {
        let vault = TempDir::new("dedupe")?;
        let relative = Path::new("Foo.md");
        take_snapshot(
            &vault.0,
            relative,
            "same\n",
            SnapshotKind::Save,
            1_000,
            false,
        )?;
        // Even forced, and even much later: identical to newest = skip.
        let later = 1_000 + SNAPSHOT_MIN_INTERVAL_MS * 10;
        assert_eq!(
            take_snapshot(
                &vault.0,
                relative,
                "same\n",
                SnapshotKind::Manual,
                later,
                true
            )?,
            SnapshotOutcome::SkippedUnchanged
        );
        assert_eq!(list_snapshots(&vault.0, relative).len(), 1);
        Ok(())
    }

    #[test]
    fn automatic_snapshots_are_throttled_but_forced_ones_are_not() -> io::Result<()> {
        let vault = TempDir::new("throttle")?;
        let relative = Path::new("Foo.md");
        take_snapshot(
            &vault.0,
            relative,
            "v1\n",
            SnapshotKind::Save,
            10_000,
            false,
        )?;
        assert_eq!(
            take_snapshot(
                &vault.0,
                relative,
                "v2\n",
                SnapshotKind::Save,
                10_001,
                false
            )?,
            SnapshotOutcome::SkippedThrottled
        );
        // Manual snapshot inside the window still lands.
        assert!(matches!(
            take_snapshot(
                &vault.0,
                relative,
                "v2\n",
                SnapshotKind::Manual,
                10_002,
                true
            )?,
            SnapshotOutcome::Written(_)
        ));
        // After the interval an automatic snapshot lands again. (The
        // manual one restarted the throttle window.)
        let after = 10_002 + SNAPSHOT_MIN_INTERVAL_MS;
        assert!(matches!(
            take_snapshot(&vault.0, relative, "v3\n", SnapshotKind::Save, after, false)?,
            SnapshotOutcome::Written(_)
        ));
        let listed = list_snapshots(&vault.0, relative);
        assert_eq!(listed.len(), 3);
        // Newest first.
        assert_eq!(listed[0].taken_at_ms, after);
        assert_eq!(read_snapshot(&listed[0])?, "v3\n");
        assert_eq!(read_snapshot(&listed[2])?, "v1\n");
        Ok(())
    }

    #[test]
    fn retention_caps_count_and_age() -> io::Result<()> {
        let vault = TempDir::new("prune")?;
        let relative = Path::new("Foo.md");
        for i in 0..(MAX_SNAPSHOTS_PER_NOTE + 5) {
            let content = format!("version {i}\n");
            take_snapshot(
                &vault.0,
                relative,
                &content,
                SnapshotKind::Manual,
                1_000 + i as u64,
                true,
            )?;
        }
        let listed = list_snapshots(&vault.0, relative);
        assert_eq!(listed.len(), MAX_SNAPSHOTS_PER_NOTE);
        // The five oldest were pruned; newest survived.
        assert_eq!(
            read_snapshot(&listed[0])?,
            format!("version {}\n", MAX_SNAPSHOTS_PER_NOTE + 4)
        );
        assert_eq!(read_snapshot(&listed[listed.len() - 1])?, "version 5\n");

        // Age: a snapshot far in the future prunes everything older
        // than the cap, keeping only itself.
        let far_future = 1_000 + MAX_SNAPSHOT_AGE_MS + 10_000;
        take_snapshot(
            &vault.0,
            relative,
            "much later\n",
            SnapshotKind::Save,
            far_future,
            false,
        )?;
        let listed = list_snapshots(&vault.0, relative);
        assert_eq!(listed.len(), 1);
        assert_eq!(read_snapshot(&listed[0])?, "much later\n");
        Ok(())
    }

    #[test]
    fn oversized_notes_are_not_snapshotted() -> io::Result<()> {
        let vault = TempDir::new("large")?;
        let relative = Path::new("Big.md");
        let content = "x".repeat(MAX_SNAPSHOT_BYTES + 1);
        assert_eq!(
            take_snapshot(
                &vault.0,
                relative,
                &content,
                SnapshotKind::Manual,
                1_000,
                true
            )?,
            SnapshotOutcome::SkippedTooLarge
        );
        assert!(list_snapshots(&vault.0, relative).is_empty());
        Ok(())
    }

    #[test]
    fn snapshot_paths_reject_escapes_and_hidden_components() {
        let vault = Path::new("/vault");
        assert_eq!(
            snapshot_dir(vault, Path::new("a/b.md")),
            Some(PathBuf::from("/vault/.mindvault/snapshots/a/b"))
        );
        assert_eq!(snapshot_dir(vault, Path::new("../outside.md")), None);
        assert_eq!(snapshot_dir(vault, Path::new(".mindvault/x.md")), None);
        assert_eq!(snapshot_dir(vault, Path::new("a/.hidden.md")), None);
        assert_eq!(snapshot_dir(vault, Path::new("/etc/passwd.md")), None);
        assert_eq!(
            relative_note_path(vault, Path::new("/vault/a/b.md")),
            Some(PathBuf::from("a/b.md"))
        );
        assert_eq!(
            relative_note_path(vault, Path::new("/elsewhere/b.md")),
            None
        );
    }

    #[test]
    fn list_ignores_foreign_files() -> io::Result<()> {
        let vault = TempDir::new("foreign")?;
        let relative = Path::new("Foo.md");
        take_snapshot(
            &vault.0,
            relative,
            "real\n",
            SnapshotKind::Save,
            5_000,
            false,
        )?;
        let dir = snapshot_dir(&vault.0, relative).unwrap_or_default();
        fs::write(dir.join("README.txt"), "not a snapshot")?;
        fs::write(dir.join(".Foo.md.mindvault-tmp-1-2"), "temp")?;
        fs::write(dir.join("not-a-timestamp-abc-save.md"), "junk")?;
        let listed = list_snapshots(&vault.0, relative);
        assert_eq!(listed.len(), 1);
        assert_eq!(read_snapshot(&listed[0])?, "real\n");
        Ok(())
    }

    #[test]
    fn snapshots_follow_a_rename() -> io::Result<()> {
        let vault = TempDir::new("rename")?;
        take_snapshot(
            &vault.0,
            Path::new("Old.md"),
            "history\n",
            SnapshotKind::Save,
            1_000,
            false,
        )?;
        move_snapshots(&vault.0, Path::new("Old.md"), Path::new("sub/New.md"));
        assert!(list_snapshots(&vault.0, Path::new("Old.md")).is_empty());
        let moved = list_snapshots(&vault.0, Path::new("sub/New.md"));
        assert_eq!(moved.len(), 1);
        assert_eq!(read_snapshot(&moved[0])?, "history\n");
        Ok(())
    }

    #[test]
    fn recovery_sync_load_and_clear_round_trip() -> io::Result<()> {
        let dir = TempDir::new("recovery")?;
        let file = dir.0.join("recovery.json");
        let vault_a = dir.0.join("vault-a");
        let vault_b = dir.0.join("vault-b");
        fs::create_dir_all(&vault_a)?;
        fs::create_dir_all(&vault_b)?;

        // Missing file = no leftovers.
        assert!(load_recovery(&file).entries.is_empty());

        let content = "---\ntitle: x\n---\nunsaved \u{2014} text\n";
        sync_recovery(&file, Some(&vault_a), vec![entry("Foo", content)])?;
        let loaded = load_recovery(&file);
        assert_eq!(loaded.version, RECOVERY_VERSION);
        let for_a = entries_for_vault(&loaded, Some(&vault_a));
        assert_eq!(for_a.len(), 1);
        assert_eq!(for_a[0].content, content);
        assert_eq!(for_a[0].rel_path.as_deref(), Some("Foo.md"));
        assert!(entries_for_vault(&loaded, Some(&vault_b)).is_empty());

        // Syncing another vault preserves vault A's leftovers.
        sync_recovery(&file, Some(&vault_b), vec![entry("Bar", "b\n")])?;
        let loaded = load_recovery(&file);
        assert_eq!(entries_for_vault(&loaded, Some(&vault_a)).len(), 1);
        assert_eq!(entries_for_vault(&loaded, Some(&vault_b)).len(), 1);

        // Clean shutdown of vault A clears only A.
        sync_recovery(&file, Some(&vault_a), Vec::new())?;
        let loaded = load_recovery(&file);
        assert!(entries_for_vault(&loaded, Some(&vault_a)).is_empty());
        assert_eq!(entries_for_vault(&loaded, Some(&vault_b)).len(), 1);

        // Untitled buffers (no vault, no path) round-trip too.
        let mut untitled = entry("Untitled", "draft\n");
        untitled.rel_path = None;
        sync_recovery(&file, None, vec![untitled])?;
        let loaded = load_recovery(&file);
        let for_none = entries_for_vault(&loaded, None);
        assert_eq!(for_none.len(), 1);
        assert_eq!(for_none[0].content, "draft\n");
        assert_eq!(for_none[0].rel_path, None);
        Ok(())
    }

    #[test]
    fn future_dated_snapshot_does_not_block_new_snapshots() -> io::Result<()> {
        // Clock skew: the newest snapshot is dated a year ahead. It
        // must not throttle automatic snapshots until then.
        let vault = TempDir::new("skew")?;
        let relative = Path::new("Foo.md");
        let year_ms = 365 * 24 * 60 * 60 * 1000;
        take_snapshot(
            &vault.0,
            relative,
            "from the future\n",
            SnapshotKind::Save,
            1_000 + year_ms,
            false,
        )?;
        // An automatic snapshot at real "now" still lands…
        assert!(matches!(
            take_snapshot(
                &vault.0,
                relative,
                "present day\n",
                SnapshotKind::Save,
                2_000,
                false
            )?,
            SnapshotOutcome::Written(_)
        ));
        // …and dedupe looks past the future snapshot: re-snapshotting
        // the present-day content is recognised as unchanged even
        // though it is not the (future-dated) newest.
        assert_eq!(
            take_snapshot(
                &vault.0,
                relative,
                "present day\n",
                SnapshotKind::Save,
                3_000,
                false
            )?,
            SnapshotOutcome::SkippedUnchanged
        );
        // Retention still bounds the store and keeps the future file:
        // age pruning never deletes a future-dated snapshot.
        let listed = list_snapshots(&vault.0, relative);
        assert_eq!(listed.len(), 2);
        assert_eq!(read_snapshot(&listed[0])?, "from the future\n");
        Ok(())
    }

    #[test]
    fn unicode_note_snapshot_and_recovery_round_trip() -> io::Result<()> {
        let vault = TempDir::new("unicode")?;
        let relative = Path::new("\u{645}\u{644}\u{627}\u{62d}\u{638}\u{627}\u{62a} \u{1f600}.md");
        let content = "# \u{645}\u{631}\u{62d}\u{628}\u{627} \u{5e9}\u{5dc}\u{5d5}\u{5dd}\n";
        take_snapshot(
            &vault.0,
            relative,
            content,
            SnapshotKind::Manual,
            1_000,
            true,
        )?;
        let listed = list_snapshots(&vault.0, relative);
        assert_eq!(listed.len(), 1);
        assert_eq!(read_snapshot(&listed[0])?, content);

        let file = vault.0.join("recovery.json");
        let mut e = entry("unicode", content);
        e.rel_path = Some(relative.to_string_lossy().into_owned());
        sync_recovery(&file, Some(&vault.0), vec![e])?;
        let loaded = load_recovery(&file);
        let entries = entries_for_vault(&loaded, Some(&vault.0));
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].content, content);
        assert_eq!(
            entries[0].rel_path.as_deref(),
            Some(relative.to_string_lossy().as_ref())
        );
        Ok(())
    }

    #[test]
    fn corrupt_recovery_file_is_moved_aside_not_discarded() -> io::Result<()> {
        let dir = TempDir::new("corrupt")?;
        let file = dir.0.join("recovery.json");
        fs::write(&file, "{not json")?;
        assert!(load_recovery(&file).entries.is_empty());
        assert!(!file.exists());
        let aside: Vec<String> = fs::read_dir(&dir.0)?
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(aside.len(), 1);
        assert!(aside[0].starts_with("recovery.json.corrupt-"), "{aside:?}");
        Ok(())
    }

    #[test]
    fn oversized_recovery_file_is_moved_aside_unread() -> io::Result<()> {
        let dir = TempDir::new("oversized")?;
        let file = dir.0.join("recovery.json");
        // Sparse: claims to be huge without allocating it.
        fs::File::create(&file)?.set_len(MAX_RECOVERY_BYTES + 1)?;
        assert!(load_recovery(&file).entries.is_empty());
        assert!(!file.exists());
        let aside: Vec<PathBuf> = fs::read_dir(&dir.0)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .collect();
        assert_eq!(aside.len(), 1);
        // Preserved byte-for-byte (well, length-for-length) for salvage.
        assert_eq!(fs::metadata(&aside[0])?.len(), MAX_RECOVERY_BYTES + 1);
        Ok(())
    }
}
