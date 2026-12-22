//! Multi-window shared vault model (Wave 13).
//!
//! Before this module every window was a full replica: "Open new
//! window" constructed a fresh `NotesApp` and called
//! `load_vault_from_path`, so each window re-scanned the vault,
//! rebuilt the whole vault index on a background thread, started
//! its own filesystem watcher, and only learned about a sibling
//! window's saves when that watcher reported them back as
//! "external" changes after the debounce — with each window's
//! `own_writes` suppression blind to the others.
//!
//! What is shared now, per vault, through one [`SharedVault`] hub
//! (an `Arc` handed to every window on that vault):
//!
//! - **Window registry** — every live `NotesApp` registers itself
//!   (id, vault, active note, dirty count) and unregisters on
//!   close/release, so siblings can be found and close semantics
//!   (watcher promotion, last-window) are explicit.
//! - **One watcher per vault** — the first window on a vault owns
//!   the filesystem watcher and broadcasts debounced external
//!   changes to siblings, which apply them through the same
//!   `handle_external_change` path an external edit takes. Later
//!   windows do not start a watcher. When the owner closes, the
//!   longest-lived sibling is promoted and starts one.
//! - **Instant in-app reflection** — saves, creations, deletes and
//!   renames made in one window are broadcast to siblings
//!   immediately (no watcher debounce, no "external change"
//!   misclassification), reusing the same apply path, so a clean
//!   sibling reloads and a dirty sibling gets the existing
//!   conflict banner instead of a silent overwrite.
//! - **Live dirty buffers** — an edit publishes the note's full
//!   source to the hub; siblings holding the note clean adopt it
//!   live, siblings holding it dirty are flagged conflicted, and
//!   a newly opened window seeds from the shared buffers instead
//!   of the stale bytes on disk.
//! - **Shared index snapshot + deltas** — when a window's index
//!   build lands it publishes an `Arc<VaultIndex>` snapshot to
//!   the hub; every later broadcast records a delta. A new window
//!   clones the snapshot and replays the deltas against disk
//!   instead of re-scanning/re-parsing the whole vault. If the
//!   delta log overflows its cap the snapshot is invalidated and
//!   the new window rebuilds (correct, just slower).
//!
//! What is deliberately *not* shared yet (documented in
//! `context/multi-window.md`): the `notes`/`folders` explorer
//! vectors and each tab's editor `Document` remain per-window
//! replicas kept in step by the broadcasts above. Folding those
//! into one `Arc<RwLock<…>>` model touches every render path
//! that borrows `&Note`/`&IndexedNote`; the hub is the seam that
//! refactor can grow behind without changing window behaviour.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use gpui::WeakEntity;

use crate::app::NotesApp;
use crate::vault_index::VaultIndex;
use crate::watcher::VaultChange;

/// Identity of one app window for the session. Distinct from
/// GPUI's `WindowId`: a window is registered when its `NotesApp`
/// is constructed (before any GPUI window exists in headless
/// mounts) and unregistered when the entity is released.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct AppWindowId(pub(crate) u64);

/// Cap on index deltas kept after a snapshot. Past this a new
/// window rebuilds its index rather than replaying a long log;
/// 512 single-file re-indexes is still far cheaper than a vault
/// scan, and the cap bounds hub memory.
const MAX_INDEX_DELTAS: usize = 512;

/// One note's unsaved state as published by the window editing it.
#[derive(Clone, Debug)]
pub(crate) struct SharedBuffer {
    /// Complete file contents (frontmatter + body), so a seeding
    /// window reconstructs exactly what a save would write.
    pub(crate) full_source: String,
    #[allow(dead_code)] // mirror identity for future conflict checks
    pub(crate) hash: u64,
    pub(crate) origin: AppWindowId,
}

struct SharedVaultInner {
    /// Bumped on every published change (buffer, broadcast,
    /// snapshot). Windows compare it to tell whether the hub has
    /// moved since they last looked.
    revision: u64,
    buffers: HashMap<PathBuf, SharedBuffer>,
    index_snapshot: Option<Arc<VaultIndex>>,
    index_deltas: Vec<VaultChange>,
    watcher_owner: Option<AppWindowId>,
}

/// The one vault model every window on `path` shares. Cheap to
/// clone (`Arc`); all state is behind one mutex because windows
/// are GPUI entities on one thread but the hub is also read from
/// index-build completion callbacks.
pub(crate) struct SharedVault {
    path: PathBuf,
    inner: Mutex<SharedVaultInner>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // A poisoned hub mutex means some window panicked mid-publish;
    // the hub state is still structurally sound (plain maps), and
    // wedging every other window would be worse than continuing.
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

impl SharedVault {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            inner: Mutex::new(SharedVaultInner {
                revision: 0,
                buffers: HashMap::new(),
                index_snapshot: None,
                index_deltas: Vec::new(),
                watcher_owner: None,
            }),
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    #[cfg(test)]
    pub(crate) fn revision(&self) -> u64 {
        lock(&self.inner).revision
    }

    /// Publish (or replace) the dirty buffer for `path`. Returns
    /// the new hub revision.
    pub(crate) fn publish_buffer(&self, path: PathBuf, buffer: SharedBuffer) -> u64 {
        let mut inner = lock(&self.inner);
        inner.buffers.insert(path, buffer);
        inner.revision += 1;
        inner.revision
    }

    /// Drop the shared buffer for `path` (saved, discarded or
    /// deleted). Only the origin window may clear its own buffer,
    /// so a sibling saving a stale copy cannot erase a newer
    /// unsaved edit from the hub.
    pub(crate) fn clear_buffer(&self, path: &Path, origin: AppWindowId) {
        let mut inner = lock(&self.inner);
        if inner
            .buffers
            .get(path)
            .is_some_and(|buffer| buffer.origin == origin)
        {
            inner.buffers.remove(path);
            inner.revision += 1;
        }
    }

    #[cfg(test)]
    pub(crate) fn buffer(&self, path: &Path) -> Option<SharedBuffer> {
        lock(&self.inner).buffers.get(path).cloned()
    }

    /// Every shared dirty buffer, for seeding a new window.
    pub(crate) fn buffers(&self) -> Vec<(PathBuf, SharedBuffer)> {
        lock(&self.inner)
            .buffers
            .iter()
            .map(|(path, buffer)| (path.clone(), buffer.clone()))
            .collect()
    }

    /// Record one broadcast change as an index delta and bump the
    /// revision. Overflowing the delta cap invalidates the
    /// snapshot (a new window then rebuilds its index).
    pub(crate) fn record_delta(&self, change: VaultChange) -> u64 {
        let mut inner = lock(&self.inner);
        inner.revision += 1;
        if inner.index_snapshot.is_some() {
            inner.index_deltas.push(change);
            if inner.index_deltas.len() > MAX_INDEX_DELTAS {
                inner.index_snapshot = None;
                inner.index_deltas.clear();
            }
        }
        inner.revision
    }

    /// Publish a freshly built index as the shared snapshot,
    /// discarding deltas it already reflects.
    pub(crate) fn publish_index_snapshot(&self, index: Arc<VaultIndex>) {
        let mut inner = lock(&self.inner);
        inner.index_snapshot = Some(index);
        inner.index_deltas.clear();
        inner.revision += 1;
    }

    /// The shared snapshot plus the deltas recorded since it was
    /// taken, if a snapshot exists. The caller clones the index
    /// and replays the deltas against disk.
    pub(crate) fn index_snapshot(&self) -> Option<(Arc<VaultIndex>, Vec<VaultChange>)> {
        let inner = lock(&self.inner);
        inner
            .index_snapshot
            .clone()
            .map(|snapshot| (snapshot, inner.index_deltas.clone()))
    }

    /// Claim watcher ownership for `window`. True when this
    /// window now owns the vault's one watcher (it was unowned or
    /// already owned by this window); false when a sibling owns
    /// it and this window must not start another.
    pub(crate) fn claim_watcher(&self, window: AppWindowId) -> bool {
        let mut inner = lock(&self.inner);
        match inner.watcher_owner {
            None => {
                inner.watcher_owner = Some(window);
                true
            }
            Some(owner) => owner == window,
        }
    }

    #[cfg(test)]
    pub(crate) fn watcher_owner(&self) -> Option<AppWindowId> {
        lock(&self.inner).watcher_owner
    }

    /// Release watcher ownership if `window` holds it. Returns
    /// whether it did (so the caller knows a sibling must be
    /// promoted).
    pub(crate) fn release_watcher(&self, window: AppWindowId) -> bool {
        let mut inner = lock(&self.inner);
        if inner.watcher_owner == Some(window) {
            inner.watcher_owner = None;
            true
        } else {
            false
        }
    }
}

/// What the registry knows about one live window.
#[derive(Clone, Debug)]
pub(crate) struct WindowInfo {
    pub(crate) id: AppWindowId,
    pub(crate) vault: Option<PathBuf>,
    pub(crate) active_path: Option<PathBuf>,
    pub(crate) dirty_count: usize,
}

/// Outcome of unregistering a window, so the closer can run the
/// close semantics: promote a sibling to watcher owner, and know
/// whether it was the last window on its vault / overall.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct UnregisterOutcome {
    pub(crate) was_registered: bool,
    /// Vault whose watcher this window owned, if any.
    pub(crate) watcher_vault: Option<PathBuf>,
    /// Longest-lived remaining window on that vault, to promote.
    pub(crate) promote: Option<AppWindowId>,
    pub(crate) remaining_on_vault: usize,
    pub(crate) remaining_total: usize,
}

/// Pure registry core (no GPUI), so the bookkeeping is unit
/// testable without mounting windows.
#[derive(Default)]
struct RegistryCore {
    next_id: u64,
    /// Registration order is kept: promotion picks the
    /// longest-lived sibling, which is the first match.
    windows: Vec<WindowInfo>,
}

impl RegistryCore {
    fn register(&mut self) -> AppWindowId {
        self.next_id += 1;
        let id = AppWindowId(self.next_id);
        self.windows.push(WindowInfo {
            id,
            vault: None,
            active_path: None,
            dirty_count: 0,
        });
        id
    }

    fn set_vault(&mut self, id: AppWindowId, vault: Option<PathBuf>) {
        if let Some(info) = self.windows.iter_mut().find(|info| info.id == id) {
            info.vault = vault;
            info.active_path = None;
        }
    }

    fn update(&mut self, id: AppWindowId, active_path: Option<PathBuf>, dirty_count: usize) {
        if let Some(info) = self.windows.iter_mut().find(|info| info.id == id) {
            info.active_path = active_path;
            info.dirty_count = dirty_count;
        }
    }

    fn siblings(&self, id: AppWindowId, vault: &Path) -> Vec<AppWindowId> {
        self.windows
            .iter()
            .filter(|info| info.id != id && info.vault.as_deref() == Some(vault))
            .map(|info| info.id)
            .collect()
    }

    fn count_on_vault(&self, vault: &Path) -> usize {
        self.windows
            .iter()
            .filter(|info| info.vault.as_deref() == Some(vault))
            .count()
    }

    fn unregister(&mut self, id: AppWindowId) -> Option<WindowInfo> {
        let position = self.windows.iter().position(|info| info.id == id)?;
        Some(self.windows.remove(position))
    }

    fn infos(&self) -> Vec<WindowInfo> {
        self.windows.clone()
    }
}

#[derive(Default)]
struct Global {
    core: RegistryCore,
    /// Window that last installed itself as the process-global
    /// wikilink/task/mermaid host. Those hosts are single slots
    /// in the markdown/editor crates, so the *active* window
    /// re-claims them (see `claim_global_host`); without this,
    /// opening a second window silently rerouted the first
    /// window's link clicks and suggestions to the second.
    host_owner: Option<AppWindowId>,
    entities: HashMap<AppWindowId, WeakEntity<NotesApp>>,
    hubs: HashMap<PathBuf, Arc<SharedVault>>,
}

fn global() -> &'static Mutex<Global> {
    static GLOBAL: OnceLock<Mutex<Global>> = OnceLock::new();
    GLOBAL.get_or_init(|| Mutex::new(Global::default()))
}

/// Register a freshly constructed window. Called from
/// `NotesApp::new`; the matching [`unregister_window`] runs from
/// the entity's release hook and the close guard.
pub(crate) fn register_window(entity: WeakEntity<NotesApp>) -> AppWindowId {
    let mut global = lock(global());
    let id = global.core.register();
    global.entities.insert(id, entity);
    id
}

/// Point a window at a vault (or none, mid-switch), returning
/// that vault's shared hub. Hubs are keyed by the vault path as
/// given; windows opened from the same vault share the exact
/// path, and a picker-opened duplicate spelling would get its
/// own hub rather than corrupting another vault's.
pub(crate) fn set_window_vault(
    id: AppWindowId,
    vault: Option<PathBuf>,
) -> Option<Arc<SharedVault>> {
    let mut global = lock(global());
    global.core.set_vault(id, vault.clone());
    vault.map(|path| {
        global
            .hubs
            .entry(path.clone())
            .or_insert_with(|| Arc::new(SharedVault::new(path)))
            .clone()
    })
}

pub(crate) fn update_window(id: AppWindowId, active_path: Option<PathBuf>, dirty_count: usize) {
    lock(global()).core.update(id, active_path, dirty_count);
}

/// Sibling windows on the same vault, with their entities, for
/// broadcasting. Dead entities are pruned lazily by
/// [`unregister_window`]; a weak handle that no longer upgrades
/// simply fails its update and is skipped by the caller.
pub(crate) fn siblings(id: AppWindowId, vault: &Path) -> Vec<(AppWindowId, WeakEntity<NotesApp>)> {
    let global = lock(global());
    global
        .core
        .siblings(id, vault)
        .into_iter()
        .filter_map(|sibling| {
            global
                .entities
                .get(&sibling)
                .cloned()
                .map(|entity| (sibling, entity))
        })
        .collect()
}

pub(crate) fn entity(id: AppWindowId) -> Option<WeakEntity<NotesApp>> {
    lock(global()).entities.get(&id).cloned()
}

/// Claim the process-global host slots for `id`. True when the
/// owner changed and the caller must reinstall the hosts.
pub(crate) fn claim_global_host(id: AppWindowId) -> bool {
    let mut global = lock(global());
    if global.host_owner == Some(id) {
        false
    } else {
        global.host_owner = Some(id);
        true
    }
}

pub(crate) fn window_infos() -> Vec<WindowInfo> {
    lock(global()).core.infos()
}

/// Unregister a closing/released window and compute the close
/// semantics. Idempotent: the close guard and the release hook
/// may both call it, only the first does anything. When the
/// window owned its vault's watcher, ownership is released here
/// and the outcome names the sibling to promote; when the last
/// window on a vault goes, its hub is dropped so a later reopen
/// starts from disk truth, not stale buffers.
pub(crate) fn unregister_window(id: AppWindowId) -> UnregisterOutcome {
    let mut global = lock(global());
    let Some(info) = global.core.unregister(id) else {
        return UnregisterOutcome {
            remaining_total: global.core.windows.len(),
            ..UnregisterOutcome::default()
        };
    };
    global.entities.remove(&id);
    if global.host_owner == Some(id) {
        global.host_owner = None;
    }
    let mut outcome = UnregisterOutcome {
        was_registered: true,
        remaining_total: global.core.windows.len(),
        ..UnregisterOutcome::default()
    };
    if let Some(vault) = &info.vault {
        outcome.remaining_on_vault = global.core.count_on_vault(vault);
        if let Some(hub) = global.hubs.get(vault).cloned() {
            // Buffers this window originated die with it unless a
            // sibling has since republished them as its own.
            for (path, buffer) in hub.buffers() {
                if buffer.origin == id {
                    hub.clear_buffer(&path, id);
                }
            }
            if hub.release_watcher(id) {
                outcome.watcher_vault = Some(vault.clone());
                outcome.promote = global.core.siblings(id, vault).into_iter().next();
            }
        }
        if outcome.remaining_on_vault == 0 {
            global.hubs.remove(vault);
        }
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::watcher::ChangeKind;

    fn vault() -> PathBuf {
        PathBuf::from("/vault")
    }

    #[test]
    fn registry_tracks_siblings_and_promotion_order() {
        let mut core = RegistryCore::default();
        let first = core.register();
        let second = core.register();
        let third = core.register();
        core.set_vault(first, Some(vault()));
        core.set_vault(second, Some(vault()));
        core.set_vault(third, Some(PathBuf::from("/other")));
        assert_eq!(core.siblings(first, &vault()), vec![second]);
        assert_eq!(core.siblings(third, &vault()), vec![first, second]);
        assert_eq!(core.count_on_vault(&vault()), 2);
        let removed = core.unregister(first);
        assert_eq!(removed.map(|info| info.id), Some(first));
        assert_eq!(core.siblings(second, &vault()), Vec::new());
        assert!(core.unregister(first).is_none(), "unregister is idempotent");
    }

    #[test]
    fn watcher_ownership_is_exclusive_and_releasable() {
        let hub = SharedVault::new(vault());
        let (a, b) = (AppWindowId(1), AppWindowId(2));
        assert!(hub.claim_watcher(a));
        assert!(hub.claim_watcher(a), "re-claim by owner is a no-op");
        assert!(!hub.claim_watcher(b), "sibling must not double-watch");
        assert!(!hub.release_watcher(b));
        assert!(hub.release_watcher(a));
        assert!(hub.claim_watcher(b), "promoted sibling can claim");
        assert_eq!(hub.watcher_owner(), Some(b));
    }

    #[test]
    fn buffers_only_cleared_by_origin() {
        let hub = SharedVault::new(vault());
        let (a, b) = (AppWindowId(1), AppWindowId(2));
        let path = vault().join("Note.md");
        hub.publish_buffer(
            path.clone(),
            SharedBuffer {
                full_source: "unsaved".into(),
                hash: 7,
                origin: a,
            },
        );
        hub.clear_buffer(&path, b);
        assert!(hub.buffer(&path).is_some(), "sibling cannot clear");
        hub.clear_buffer(&path, a);
        assert!(hub.buffer(&path).is_none());
    }

    #[test]
    fn index_deltas_replay_and_overflow_invalidates_snapshot() {
        let hub = SharedVault::new(vault());
        // Deltas before any snapshot are not recorded.
        hub.record_delta(VaultChange {
            path: vault().join("A.md"),
            kind: ChangeKind::Modified,
        });
        assert!(hub.index_snapshot().is_none());
        hub.publish_index_snapshot(Arc::new(VaultIndex::default()));
        hub.record_delta(VaultChange {
            path: vault().join("A.md"),
            kind: ChangeKind::Modified,
        });
        let (_, deltas) = hub.index_snapshot().expect("snapshot present");
        assert_eq!(deltas.len(), 1);
        for n in 0..=MAX_INDEX_DELTAS {
            hub.record_delta(VaultChange {
                path: vault().join(format!("N{n}.md")),
                kind: ChangeKind::Created,
            });
        }
        assert!(
            hub.index_snapshot().is_none(),
            "overflow invalidates rather than growing unboundedly"
        );
    }

    #[test]
    fn revision_moves_on_every_publish() {
        let hub = SharedVault::new(vault());
        let start = hub.revision();
        hub.publish_buffer(
            vault().join("A.md"),
            SharedBuffer {
                full_source: "x".into(),
                hash: 1,
                origin: AppWindowId(1),
            },
        );
        hub.record_delta(VaultChange {
            path: vault().join("A.md"),
            kind: ChangeKind::Modified,
        });
        assert_eq!(hub.revision(), start + 2);
    }
}
