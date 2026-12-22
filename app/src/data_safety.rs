//! Data safety as a feature: the guarantees MindVault makes about a
//! user's notes, in one place, each backed by an automated test.
//!
//! The human-readable version is `context/data-safety.md`; the test
//! `guarantees_doc_names_every_guarantee_and_its_tests` below fails if
//! the doc and this list drift apart, so a guarantee cannot be
//! advertised here (Settings → About renders [`GUARANTEES`]) without
//! the doc naming the tests that prove it.
//!
//! This module also owns the one save ordering the guarantees depend
//! on — snapshot the previous version *before* overwriting it
//! ([`save_preserving_previous`]) — and the snapshot/recovery status
//! shown beside the guarantees.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::recovery::{self, SnapshotKind};

/// One data-safety guarantee: what the user is promised, and the tests
/// (by name, wherever they live) that prove it.
pub struct Guarantee {
    pub title: &'static str,
    pub detail: &'static str,
    /// Proving tests, by name. Read by the doc-mapping test (and
    /// `context/data-safety.md`), not by the UI.
    #[allow(dead_code)]
    pub tests: &'static [&'static str],
}

/// The guarantees, in the order Settings → About and
/// `context/data-safety.md` present them. Wording is deliberately
/// scoped to what the code actually does — bounds and exceptions are
/// part of the guarantee, not fine print.
pub const GUARANTEES: &[Guarantee] = &[
    Guarantee {
        title: "Atomic saves",
        detail: "Every save writes a temp file beside the note, fsyncs it, \
                 then renames it over the original. A crash or a full disk \
                 mid-save leaves the previous version untouched, never a \
                 truncated file.",
        tests: &[
            "disk_full_mid_write_is_an_error_not_a_partial_success",
            "errors_in_an_unwritable_directory_and_keeps_the_original",
            "concurrent_saves_never_leave_a_torn_file",
            "leaves_no_temp_file_behind",
        ],
    },
    Guarantee {
        title: "Snapshots before overwrite",
        detail: "Before a save replaces a note, the version being replaced \
                 is snapshotted as a plain markdown file in \
                 .mindvault/snapshots/ inside the vault (at most once a \
                 minute per note, 50 versions / 30 days kept, notes over \
                 8 MiB skipped). Restoring a snapshot first snapshots the \
                 current buffer, so a restore is itself undoable.",
        tests: &[
            "snapshot_is_taken_before_the_overwrite_it_protects",
            "snapshot_write_list_and_read_back_exactly",
            "retention_caps_count_and_age",
        ],
    },
    Guarantee {
        title: "Crash recovery of unsaved buffers",
        detail: "Unsaved edits are written to a recovery file as you type, \
                 so a crash or kill loses at most about a second of \
                 typing. A clean shutdown clears it; leftovers on startup \
                 are offered back, and a corrupt recovery file is moved \
                 aside for salvage, never deleted.",
        tests: &[
            "recovery_sync_load_and_clear_round_trip",
            "corrupt_recovery_file_is_moved_aside_not_discarded",
        ],
    },
    Guarantee {
        title: "Deletes go to the trash",
        detail: "Deleting a note or folder moves it to the operating \
                 system's trash / recycle bin, recoverable until you \
                 empty it yourself. MindVault never permanently deletes \
                 a note as a fallback, and refuses paths like / or .. \
                 outright.",
        tests: &[
            "trashes_a_file",
            "trashed_file_is_recoverable_from_the_trash",
            "root_and_parent_paths_are_refused",
            "repo_round_trip",
        ],
    },
    Guarantee {
        title: "External changes become conflicts, never silent overwrites",
        detail: "If a note changes on disk while you have unsaved edits, \
                 saving is refused and a banner offers Reload from disk \
                 or Keep mine. Neither version is touched until you \
                 choose, and Keep mine snapshots the on-disk version \
                 before overwriting it.",
        tests: &[
            "save_decision_refuses_external_change",
            "decide_action_covers_note_states",
            "conflict_keeps_both_versions_until_resolved",
        ],
    },
    Guarantee {
        title: "Markdown round-trips without drift",
        detail: "Opening and saving a note cannot progressively rewrite \
                 it: parse-serialize-parse is a fixed point, fuzz-tested \
                 over generated and mutated markdown, so an edit/save \
                 cycle never drifts or drops content.",
        tests: &[
            "serializing_a_parse_is_a_fixed_point",
            "mutated_markdown_reaches_a_fixed_point",
        ],
    },
    Guarantee {
        title: "Frontmatter is preserved byte-for-byte",
        detail: "YAML frontmatter is split off on load and rejoined \
                 verbatim on save — fences, spacing, key order, comments \
                 and line endings exactly as they were. It is never \
                 parsed on the save path, so even corrupt YAML survives \
                 an edit untouched.",
        tests: &[
            "round_trip_is_identity",
            "corrupted_yaml_is_preserved_verbatim",
            "edited_body_keeps_frontmatter_bytes_exactly",
        ],
    },
    Guarantee {
        title: "Open formats, no account required",
        detail: "A vault is a plain folder of markdown files. No account, \
                 no server and no proprietary database stand between you \
                 and your notes: delete the .mindvault state folder and \
                 every note is still there, byte-identical, readable by \
                 any editor. Sync, publish and plugins are opt-in and \
                 off until you turn them on.",
        tests: &[
            "vault_is_plain_files_and_survives_removing_mindvault_state",
            "core_save_snapshot_recovery_cycle_needs_no_account_or_config",
        ],
    },
];

/// Outcome of [`save_preserving_previous`]: the save landed, and
/// `snapshot_error` says whether the previous version could not be
/// snapshotted first (the caller surfaces it; the save is not failed
/// retroactively, matching the long-standing best-effort policy).
pub struct PreservingSave {
    pub snapshot_error: Option<String>,
}

/// Write `contents` to `path` atomically, snapshotting the version
/// being overwritten *before* the write lands.
///
/// Ordering is the guarantee: snapshotting after the rename (the old
/// wiring) left a crash window in which the previous version existed
/// only in memory. Snapshotting first is safe when the write then
/// fails — the snapshot is a copy of the still-current version, and
/// dedupe stops it accumulating. Notes outside the vault, unchanged
/// contents and brand-new files have nothing to snapshot.
pub fn save_preserving_previous(
    vault: Option<&Path>,
    path: &Path,
    contents: &str,
) -> io::Result<PreservingSave> {
    save_preserving_previous_with(vault, path, contents, |path, contents| {
        crate::save::atomic_write(path, contents)
    })
}

fn save_preserving_previous_with(
    vault: Option<&Path>,
    path: &Path,
    contents: &str,
    write: impl FnOnce(&Path, &str) -> io::Result<()>,
) -> io::Result<PreservingSave> {
    let mut snapshot_error = None;
    if let Some(vault) = vault
        && let Some(previous) = fs::read_to_string(path).ok().filter(|old| old != contents)
        && let Some(relative) = recovery::relative_note_path(vault, path)
        && let Err(error) = recovery::take_snapshot(
            vault,
            &relative,
            &previous,
            SnapshotKind::Save,
            recovery::now_ms(),
            false,
        )
    {
        snapshot_error = Some(error.to_string());
    }
    write(path, contents)?;
    Ok(PreservingSave { snapshot_error })
}

/// What the snapshot store and crash recovery currently hold for a
/// vault, for Settings → About.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SafetyStatus {
    /// Snapshot files in `<vault>/.mindvault/snapshots/`.
    pub snapshot_count: usize,
    /// Distinct notes those snapshots belong to.
    pub notes_with_snapshots: usize,
    pub snapshot_bytes: u64,
    /// Newest snapshot's timestamp (unix millis), if any.
    pub newest_snapshot_ms: Option<u64>,
    /// Unsaved buffers waiting in crash recovery for this vault.
    pub recovery_entries: usize,
}

/// Walk the snapshot store. Only files that parse as snapshot names
/// count — foreign files in the store are ignored, exactly as the
/// restore list ignores them. Iterative, so a deep vault cannot blow
/// the stack; unreadable directories are skipped, not fatal.
pub fn snapshot_status(vault: &Path) -> SafetyStatus {
    let store = vault.join(".mindvault").join("snapshots");
    let mut status = SafetyStatus::default();
    let mut note_dirs: HashSet<PathBuf> = HashSet::new();
    let mut stack = vec![store];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let name = entry.file_name();
            let Some((taken_at_ms, _, _)) = recovery::parse_snapshot_name(&name.to_string_lossy())
            else {
                continue;
            };
            status.snapshot_count += 1;
            status.snapshot_bytes += entry.metadata().map(|meta| meta.len()).unwrap_or(0);
            status.newest_snapshot_ms = Some(
                status
                    .newest_snapshot_ms
                    .map_or(taken_at_ms, |newest| newest.max(taken_at_ms)),
            );
            note_dirs.insert(dir.clone());
        }
    }
    status.notes_with_snapshots = note_dirs.len();
    status
}

/// Full status for the About tab, cached briefly: the tab re-renders
/// per frame, and walking the store (or parsing the recovery file)
/// per frame would tax exactly the large vaults snapshots protect.
pub fn safety_status(vault: Option<&Path>) -> SafetyStatus {
    static CACHE: Mutex<Option<(Option<PathBuf>, Instant, SafetyStatus)>> = Mutex::new(None);
    let key = vault.map(Path::to_path_buf);
    if let Ok(cache) = CACHE.lock()
        && let Some((cached_key, at, status)) = &*cache
        && *cached_key == key
        && at.elapsed() < Duration::from_secs(5)
    {
        return status.clone();
    }
    let mut status = vault.map(snapshot_status).unwrap_or_default();
    status.recovery_entries = recovery_entry_count(vault);
    if let Ok(mut cache) = CACHE.lock() {
        *cache = Some((key, Instant::now(), status.clone()));
    }
    status
}

/// Unsaved buffers in crash recovery for `vault`. Read-only: unlike
/// [`recovery::load_recovery`] this never moves a corrupt file aside —
/// rendering Settings must not mutate anything. An unreadable or
/// corrupt file counts as zero here; startup already handled it.
fn recovery_entry_count(vault: Option<&Path>) -> usize {
    let Some(path) = recovery::recovery_file_path() else {
        return 0;
    };
    let Ok(bytes) = fs::read(&path) else {
        return 0;
    };
    let Ok(file) = serde_json::from_slice::<recovery::RecoveryFile>(&bytes) else {
        return 0;
    };
    recovery::entries_for_vault(&file, vault).len()
}

/// `512 B`, `12.3 KiB`, `4.0 MiB` — status-line sizes.
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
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

/// `just now`, `5 min ago`, `3 h ago`, `12 d ago` for a unix-millis
/// timestamp. A future timestamp (clock skew) reads as `just now`
/// rather than a negative age.
pub fn format_age(then_ms: u64, now_ms: u64) -> String {
    let seconds = now_ms.saturating_sub(then_ms) / 1000;
    match seconds {
        0..=59 => "just now".to_string(),
        60..=3599 => format!("{} min ago", seconds / 60),
        3600..=86_399 => format!("{} h ago", seconds / 3600),
        _ => format!("{} d ago", seconds / 86_400),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> io::Result<Self> {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "mindvault-datasafety-test-{label}-{}-{n}",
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

    /// The doc is the contract: every guarantee the app advertises
    /// must appear in `context/data-safety.md` together with the
    /// tests that prove it, so neither can silently outrun the other.
    #[test]
    fn guarantees_doc_names_every_guarantee_and_its_tests() {
        let doc = include_str!("../../context/data-safety.md");
        for guarantee in GUARANTEES {
            assert!(
                doc.contains(guarantee.title),
                "context/data-safety.md is missing guarantee {:?}",
                guarantee.title
            );
            assert!(
                !guarantee.tests.is_empty(),
                "guarantee {:?} names no proving test",
                guarantee.title
            );
            for test in guarantee.tests {
                assert!(
                    doc.contains(test),
                    "context/data-safety.md does not name test {test} \
                     for guarantee {:?}",
                    guarantee.title
                );
            }
        }
    }

    #[test]
    fn snapshot_is_taken_before_the_overwrite_it_protects() -> io::Result<()> {
        let vault = TempDir::new("ordering")?;
        let note = vault.0.join("Foo.md");
        fs::write(&note, "previous version\n")?;

        // The injected writer stands in for the atomic rename: at the
        // moment it runs, the previous version must already be safe
        // in the snapshot store — then it fails, as a crash or a full
        // disk would, and both copies must survive.
        let vault_path = vault.0.clone();
        let result = save_preserving_previous_with(
            Some(&vault.0),
            &note,
            "new version\n",
            |path, _contents| {
                let snapshots = recovery::list_snapshots(&vault_path, Path::new("Foo.md"));
                assert_eq!(snapshots.len(), 1, "snapshot must precede the write");
                assert_eq!(
                    recovery::read_snapshot(&snapshots[0]).unwrap_or_default(),
                    "previous version\n"
                );
                assert_eq!(
                    fs::read_to_string(path).unwrap_or_default(),
                    "previous version\n",
                    "original still in place when the write starts"
                );
                Err(io::Error::from_raw_os_error(28)) // ENOSPC
            },
        );
        assert!(result.is_err());
        assert_eq!(fs::read_to_string(&note)?, "previous version\n");
        assert_eq!(
            recovery::list_snapshots(&vault.0, Path::new("Foo.md")).len(),
            1
        );

        // And the happy path: new content lands, previous is kept.
        let outcome = save_preserving_previous(Some(&vault.0), &note, "new version\n")?;
        assert!(outcome.snapshot_error.is_none());
        assert_eq!(fs::read_to_string(&note)?, "new version\n");
        let snapshots = recovery::list_snapshots(&vault.0, Path::new("Foo.md"));
        assert_eq!(snapshots.len(), 1);
        assert_eq!(
            recovery::read_snapshot(&snapshots[0])?,
            "previous version\n"
        );
        Ok(())
    }

    #[test]
    fn conflict_keeps_both_versions_until_resolved() -> io::Result<()> {
        use crate::watcher::{SaveDecision, content_hash, disk_hash, save_decision};
        let vault = TempDir::new("conflict")?;
        let note = vault.0.join("Foo.md");
        fs::write(&note, "loaded version\n")?;
        let baseline = disk_hash(&note);

        // Another editor (or a sync client) rewrites the file while
        // our buffer holds unsaved edits.
        fs::write(&note, "their external edit\n")?;
        let mine = "my unsaved edit\n";
        assert_eq!(
            save_decision(baseline, disk_hash(&note), false),
            SaveDecision::RefuseChangedOnDisk,
            "an unforced save must refuse, so neither version is lost"
        );
        // Refused means untouched: theirs on disk, mine in the buffer.
        assert_eq!(fs::read_to_string(&note)?, "their external edit\n");
        assert_eq!(
            content_hash(mine.as_bytes()),
            content_hash(b"my unsaved edit\n")
        );

        // Keep mine (forced): the external version is snapshotted
        // before the overwrite, so resolving the conflict destroys
        // nothing either.
        assert_eq!(
            save_decision(baseline, disk_hash(&note), true),
            SaveDecision::Allow
        );
        let outcome = save_preserving_previous(Some(&vault.0), &note, mine)?;
        assert!(outcome.snapshot_error.is_none());
        assert_eq!(fs::read_to_string(&note)?, mine);
        let snapshots = recovery::list_snapshots(&vault.0, Path::new("Foo.md"));
        assert_eq!(snapshots.len(), 1);
        assert_eq!(
            recovery::read_snapshot(&snapshots[0])?,
            "their external edit\n"
        );
        Ok(())
    }

    #[test]
    fn vault_is_plain_files_and_survives_removing_mindvault_state() -> io::Result<()> {
        let vault = TempDir::new("open-format")?;
        let note = vault.0.join("notes").join("Foo.md");
        fs::create_dir_all(note.parent().unwrap_or(&vault.0))?;
        let contents = "---\ntags: [a]\n---\n# Foo\n\nplain markdown\n";
        crate::save::atomic_write(&note, contents)?;
        // MindVault state appears beside the notes…
        save_preserving_previous(Some(&vault.0), &note, "# Foo v2\n")?;
        assert!(vault.0.join(".mindvault/snapshots").is_dir());
        // …and removing all of it loses no note content: the vault is
        // just files, readable without MindVault.
        fs::remove_dir_all(vault.0.join(".mindvault"))?;
        assert_eq!(fs::read_to_string(&note)?, "# Foo v2\n");
        Ok(())
    }

    #[test]
    fn core_save_snapshot_recovery_cycle_needs_no_account_or_config() -> io::Result<()> {
        // No config dir, no credentials, no network: a bare temp
        // folder is a working vault for save + snapshot + recovery.
        let vault = TempDir::new("no-account")?;
        let note = vault.0.join("Foo.md");
        save_preserving_previous(Some(&vault.0), &note, "v1\n")?;
        save_preserving_previous(Some(&vault.0), &note, "v2\n")?;
        assert_eq!(fs::read_to_string(&note)?, "v2\n");
        assert_eq!(
            recovery::list_snapshots(&vault.0, Path::new("Foo.md")).len(),
            1
        );
        let recovery_file = vault.0.join("recovery.json");
        recovery::sync_recovery(
            &recovery_file,
            Some(&vault.0),
            vec![recovery::RecoveryEntry {
                vault_path: None,
                rel_path: Some("Foo.md".to_string()),
                abs_path: None,
                title: "Foo".to_string(),
                content: "unsaved v3\n".to_string(),
                base_hash: None,
                saved_at_ms: 1,
            }],
        )?;
        let loaded = recovery::load_recovery(&recovery_file);
        assert_eq!(
            recovery::entries_for_vault(&loaded, Some(&vault.0)).len(),
            1
        );
        Ok(())
    }

    #[test]
    fn snapshot_status_counts_only_real_snapshots() -> io::Result<()> {
        let vault = TempDir::new("status")?;
        // Empty vault: a zero status, not an error.
        assert_eq!(snapshot_status(&vault.0), SafetyStatus::default());

        recovery::take_snapshot(
            &vault.0,
            Path::new("Foo.md"),
            "foo v1\n",
            SnapshotKind::Save,
            1_000,
            false,
        )?;
        recovery::take_snapshot(
            &vault.0,
            Path::new("sub/Bar.md"),
            "bar v1 longer\n",
            SnapshotKind::Manual,
            2_000,
            true,
        )?;
        // Foreign files in the store are not snapshots.
        let foo_dir = vault.0.join(".mindvault/snapshots/Foo");
        fs::write(foo_dir.join("README.txt"), "not a snapshot")?;
        fs::write(foo_dir.join("junk-save.md"), "also not")?;

        let status = snapshot_status(&vault.0);
        assert_eq!(status.snapshot_count, 2);
        assert_eq!(status.notes_with_snapshots, 2);
        assert_eq!(status.snapshot_bytes, 7 + 14);
        assert_eq!(status.newest_snapshot_ms, Some(2_000));
        Ok(())
    }

    #[test]
    fn status_formatting_is_human() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1536), "1.5 KiB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MiB");
        assert_eq!(format_age(1_000, 2_000), "just now");
        assert_eq!(format_age(0, 5 * 60_000), "5 min ago");
        assert_eq!(format_age(0, 3 * 3_600_000), "3 h ago");
        assert_eq!(format_age(0, 12 * 86_400_000), "12 d ago");
        // Clock skew: a future snapshot is not a negative age.
        assert_eq!(format_age(10_000, 1_000), "just now");
    }
}
