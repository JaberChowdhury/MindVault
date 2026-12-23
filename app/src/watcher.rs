//! External change detection for the open vault.
//!
//! A `notify` watcher observes the vault root recursively. Raw OS events are
//! classified, filtered (only `.md` files outside hidden / skipped
//! directories, matching the vault scan in `app.rs`), debounced and
//! coalesced on a background thread, then delivered to the app as batches of
//! [`VaultChange`]s over a channel the GPUI loop drains.
//!
//! Two pieces of pure logic keep this safe and testable:
//!
//! * [`OwnWrites`] — the app records every write / rename / removal it makes
//!   itself (path + content hash). Events matching a recent record are the
//!   echo of our own save and are suppressed; an external edit to different
//!   content never matches, so it is never suppressed.
//! * [`decide_action`] / [`save_decision`] — what to do with a change given a
//!   note's state, and whether a save may proceed given the hash the note was
//!   loaded at versus what is on disk now. A dirty note whose file changed
//!   externally becomes a conflict: neither side is overwritten until the
//!   user picks reload or keep-mine.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use notify::event::{ModifyKind, RenameMode};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};

/// Quiet period after the last raw event before a batch is delivered.
const DEBOUNCE: Duration = Duration::from_millis(250);
/// Longest a batch may accumulate, however busy the vault is. Without
/// this, continuous external churn (a sync client, a build writing
/// into the vault, 1k changes/min) never goes quiet for [`DEBOUNCE`],
/// so no batch is ever delivered and the app silently stops seeing
/// external changes while the coalescer grows.
const MAX_BATCH_WINDOW: Duration = Duration::from_secs(2);
/// How long an own-write record suppresses matching events. The debounce is
/// far shorter; this only needs to cover slow event delivery.
const OWN_WRITE_WINDOW: Duration = Duration::from_secs(30);

/// FNV-1a 64-bit. Stable across runs and processes, which is all the
/// baseline comparison needs (this is change detection, not security).
pub(crate) fn content_hash(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Hash of what is currently on disk at `path`; `None` if unreadable/gone.
///
/// Streamed in chunks: this runs on every watcher batch and every save
/// conflict check, so a huge note (or a binary file renamed `.md`)
/// must not be slurped whole into RAM — least of all during an
/// external-change storm, when it runs per changed path.
pub(crate) fn disk_hash(path: &Path) -> Option<u64> {
    use std::io::Read as _;
    let mut file = std::fs::File::open(path).ok()?;
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => return Some(hash),
            Ok(read) => {
                for byte in &buffer[..read] {
                    hash ^= u64::from(*byte);
                    hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
                }
            }
            Err(_) => return None,
        }
    }
}

/// Directory names the vault scan skips (`should_skip_dir` in `app.rs`);
/// the watcher must not report files the explorer would never show.
pub(crate) fn is_skipped_dir(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "node_modules"
            | "target"
            | "dist"
            | "build"
            | "out"
            | ".git"
            | ".next"
            | ".nuxt"
            | ".turbo"
            | ".cache"
            | ".cargo"
            | ".gradle"
            | ".idea"
            | ".vscode"
            | "vendor"
            | "__pycache__"
            | ".venv"
            | "venv"
            | "coverage"
            | "tmp"
            | ".pnpm-store"
            | ".yarn"
    )
}

/// True when `path` is not a vault markdown file worth reporting: outside
/// the root, not `.md`, or under a hidden/skipped directory (relative to the
/// root, so a vault that itself lives in a hidden directory still works).
pub(crate) fn is_ignored_path(root: &Path, path: &Path) -> bool {
    is_ignored_with(root, path, false)
}

/// Like [`is_ignored_path`] but `.todo` boards count as worth
/// reporting: the watcher must see external board creation,
/// edits and renames (an external empty `.todo` appears in the
/// explorer as a board; `note.md -> board.todo` converts).
/// The note *index* keeps using the md-only predicate, so a
/// board is never indexed as a note.
pub(crate) fn is_watched_path(root: &Path, path: &Path) -> bool {
    !is_ignored_with(root, path, true)
}

fn is_ignored_with(root: &Path, path: &Path, include_todo: bool) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return true;
    };
    let is_markdown = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("md") || (include_todo && ext.eq_ignore_ascii_case("todo"))
        });
    if !is_markdown {
        return true;
    }
    let mut components = relative.components().peekable();
    while let Some(component) = components.next() {
        let Component::Normal(name) = component else {
            continue;
        };
        let Some(name) = name.to_str() else {
            return true;
        };
        // Every component but the last is a directory; the file name itself
        // is hidden when it starts with a dot (the scan skips those too).
        if name.starts_with('.') {
            return true;
        }
        if components.peek().is_some() && is_skipped_dir(name) {
            return true;
        }
    }
    false
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ChangeKind {
    Created,
    Modified,
    Removed,
    /// The file at `path` arrived by renaming `from` (within the vault).
    Renamed {
        from: PathBuf,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VaultChange {
    pub(crate) path: PathBuf,
    pub(crate) kind: ChangeKind,
}

/// A raw classified event before coalescing. Rename halves are separate
/// because some backends (inotify) report them as two events.
#[derive(Clone, Debug, PartialEq, Eq)]
enum RawChange {
    Created(PathBuf),
    Modified(PathBuf),
    Removed(PathBuf),
    RenameFrom(PathBuf),
    RenameTo(PathBuf),
}

/// Classify one `notify` event into raw changes, dropping ignored paths.
fn classify_event(root: &Path, event: &Event) -> Vec<RawChange> {
    let paths = || {
        event
            .paths
            .iter()
            .filter(|path| is_watched_path(root, path))
            .cloned()
    };
    match &event.kind {
        EventKind::Create(_) => paths().map(RawChange::Created).collect(),
        EventKind::Remove(_) => paths().map(RawChange::Removed).collect(),
        EventKind::Modify(ModifyKind::Name(mode)) => match mode {
            RenameMode::From => paths().map(RawChange::RenameFrom).collect(),
            RenameMode::To => paths().map(RawChange::RenameTo).collect(),
            RenameMode::Both => {
                let mut iter = event.paths.iter();
                match (iter.next(), iter.next()) {
                    (Some(from), Some(to)) if is_watched_path(root, to) => {
                        vec![
                            RawChange::RenameFrom(from.clone()),
                            RawChange::RenameTo(to.clone()),
                        ]
                    }
                    // Renamed out of the vault / into a skipped dir: the
                    // source file is simply gone from the explorer's view.
                    (Some(from), _) if is_watched_path(root, from) => {
                        vec![RawChange::Removed(from.clone())]
                    }
                    _ => Vec::new(),
                }
            }
            RenameMode::Any | RenameMode::Other => paths().map(RawChange::Modified).collect(),
        },
        // Data, metadata and imprecise modify events all mean "check the
        // file"; the app compares content hashes, so a bare touch is a no-op.
        EventKind::Modify(_) | EventKind::Any => paths().map(RawChange::Modified).collect(),
        EventKind::Access(_) | EventKind::Other => Vec::new(),
    }
}

/// Merge two kinds for the same path within one debounce window.
/// `None` means the pair cancels out (created then removed).
fn merge_kinds(existing: ChangeKind, next: ChangeKind) -> Option<ChangeKind> {
    use ChangeKind::{Created, Modified, Removed, Renamed};
    match (existing, next) {
        (Created, Removed) => None,
        (Created, _) => Some(Created),
        (Removed, Created | Modified) => Some(Modified),
        (Removed, next) => Some(next),
        (Modified, Removed) => Some(Removed),
        (Modified, _) => Some(Modified),
        // Renamed in, then deleted: `insert` rewrites this to a removal of
        // the original path, which is what the explorer still shows.
        (Renamed { .. }, Removed) => Some(Removed),
        (renamed @ Renamed { .. }, _) => Some(renamed),
    }
}

/// Coalesces raw changes within a debounce window: one entry per path,
/// first-seen order preserved, rename halves paired up.
#[derive(Default)]
struct Coalescer {
    order: Vec<PathBuf>,
    pending: HashMap<PathBuf, ChangeKind>,
    rename_from: Option<PathBuf>,
}

impl Coalescer {
    fn insert(&mut self, path: PathBuf, kind: ChangeKind) {
        // Renamed in then deleted within the window: the note the explorer
        // knows is still at the rename's source, so report that as removed.
        if kind == ChangeKind::Removed {
            if let Some(ChangeKind::Renamed { from }) = self.pending.get(&path).cloned() {
                self.pending.remove(&path);
                self.order.retain(|p| p != &path);
                self.insert(from, ChangeKind::Removed);
                return;
            }
        }
        match self.pending.remove(&path) {
            Some(existing) => match merge_kinds(existing, kind) {
                Some(merged) => {
                    self.pending.insert(path, merged);
                }
                None => self.order.retain(|p| p != &path),
            },
            None => {
                self.order.push(path.clone());
                self.pending.insert(path, kind);
            }
        }
    }

    fn push(&mut self, raw: RawChange) {
        match raw {
            RawChange::Created(path) => self.insert(path, ChangeKind::Created),
            RawChange::Modified(path) => self.insert(path, ChangeKind::Modified),
            RawChange::Removed(path) => self.insert(path, ChangeKind::Removed),
            RawChange::RenameFrom(path) => {
                // An unpaired earlier `from` was a move out of the vault.
                if let Some(previous) = self.rename_from.take() {
                    self.insert(previous, ChangeKind::Removed);
                }
                self.rename_from = Some(path);
            }
            RawChange::RenameTo(path) => match self.rename_from.take() {
                Some(from) if from != path => {
                    // If the source was itself created in this window, the
                    // net effect is a creation at the destination.
                    match self.pending.remove(&from) {
                        Some(ChangeKind::Created) => {
                            self.order.retain(|p| p != &from);
                            self.insert(path, ChangeKind::Created);
                        }
                        Some(_) => {
                            self.order.retain(|p| p != &from);
                            self.insert(path, ChangeKind::Renamed { from });
                        }
                        None => self.insert(path, ChangeKind::Renamed { from }),
                    }
                }
                _ => self.insert(path, ChangeKind::Created),
            },
        }
    }

    fn drain(&mut self) -> Vec<VaultChange> {
        if let Some(from) = self.rename_from.take() {
            self.insert(from, ChangeKind::Removed);
        }
        let order = std::mem::take(&mut self.order);
        let mut pending = std::mem::take(&mut self.pending);
        order
            .into_iter()
            .filter_map(|path| pending.remove(&path).map(|kind| VaultChange { path, kind }))
            .collect()
    }
}

/// What the app should do about one change, given the affected note's state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChangeAction {
    /// Clean note changed on disk: reload it.
    Reload,
    /// Dirty note changed on disk: flag a conflict, touch neither side.
    Conflict,
    /// Open or dirty note deleted on disk: keep the buffer, flag it missing.
    MarkMissing,
    /// Clean, unopened note deleted on disk: drop it from the explorer.
    RemoveFromExplorer,
    /// A markdown file the explorer does not know yet.
    AddToExplorer,
    /// A known note was renamed; update its path/title/folder.
    UpdatePath,
    Ignore,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct NoteState {
    pub(crate) known: bool,
    pub(crate) dirty: bool,
    pub(crate) open: bool,
}

pub(crate) fn decide_action(change: &VaultChange, state: NoteState) -> ChangeAction {
    match &change.kind {
        ChangeKind::Created | ChangeKind::Modified => {
            if !state.known {
                ChangeAction::AddToExplorer
            } else if state.dirty {
                ChangeAction::Conflict
            } else {
                ChangeAction::Reload
            }
        }
        ChangeKind::Removed => {
            if !state.known {
                ChangeAction::Ignore
            } else if state.open || state.dirty {
                ChangeAction::MarkMissing
            } else {
                ChangeAction::RemoveFromExplorer
            }
        }
        ChangeKind::Renamed { .. } => {
            if state.known {
                ChangeAction::UpdatePath
            } else {
                ChangeAction::AddToExplorer
            }
        }
    }
}

/// Whether a save may write `path` without silently overwriting an external
/// edit. `baseline` is the hash of the file as last loaded/saved by the app
/// (`None` when the app has never seen the file's contents); `current` is
/// the hash on disk right now (`None` when the file is gone — recreating it
/// from the buffer is the keep-mine resolution, so that is allowed).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SaveDecision {
    Allow,
    /// The file changed on disk since it was loaded; refuse unless forced.
    RefuseChangedOnDisk,
}

pub(crate) fn save_decision(
    baseline: Option<u64>,
    current: Option<u64>,
    force: bool,
) -> SaveDecision {
    if force {
        return SaveDecision::Allow;
    }
    match (baseline, current) {
        (Some(baseline), Some(current)) if baseline != current => SaveDecision::RefuseChangedOnDisk,
        _ => SaveDecision::Allow,
    }
}

#[derive(Default)]
struct OwnWritesInner {
    /// path -> (hash of what we wrote, when)
    writes: HashMap<PathBuf, (u64, Instant)>,
    /// path -> when we removed/renamed it away
    removals: HashMap<PathBuf, Instant>,
    /// (from, to, when) for renames we performed
    renames: Vec<(PathBuf, PathBuf, Instant)>,
}

/// Registry of the app's own filesystem mutations, shared between the app
/// (which records) and the watcher thread (which suppresses matching
/// events). Cheap to clone; all clones share one registry.
#[derive(Clone, Default)]
pub(crate) struct OwnWrites {
    inner: Arc<Mutex<OwnWritesInner>>,
}

impl OwnWrites {
    fn lock(&self) -> MutexGuard<'_, OwnWritesInner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn record_write(&self, path: &Path, hash: u64) {
        self.record_write_at(path, hash, Instant::now());
    }

    /// Drop records older than the suppression window once any map
    /// grows past a threshold. Called on every record path, not only
    /// in `should_suppress_at`: a session that mutates many distinct
    /// files without watcher echoes (bulk rename/delete) would
    /// otherwise retain every path it ever touched.
    fn prune(inner: &mut OwnWritesInner, now: Instant) {
        if inner.writes.len() > 1024 {
            inner
                .writes
                .retain(|_, (_, at)| now.duration_since(*at) <= OWN_WRITE_WINDOW);
        }
        if inner.removals.len() > 1024 {
            inner
                .removals
                .retain(|_, at| now.duration_since(*at) <= OWN_WRITE_WINDOW);
        }
        if inner.renames.len() > 1024 {
            inner
                .renames
                .retain(|(_, _, at)| now.duration_since(*at) <= OWN_WRITE_WINDOW);
        }
    }

    fn record_write_at(&self, path: &Path, hash: u64, now: Instant) {
        let mut inner = self.lock();
        Self::prune(&mut inner, now);
        inner.writes.insert(path.to_path_buf(), (hash, now));
    }

    pub(crate) fn record_removal(&self, path: &Path) {
        self.record_removal_at(path, Instant::now());
    }

    fn record_removal_at(&self, path: &Path, now: Instant) {
        let mut inner = self.lock();
        Self::prune(&mut inner, now);
        inner.removals.insert(path.to_path_buf(), now);
    }

    pub(crate) fn record_rename(&self, from: &Path, to: &Path, hash: Option<u64>) {
        self.record_rename_at(from, to, hash, Instant::now());
    }

    fn record_rename_at(&self, from: &Path, to: &Path, hash: Option<u64>, now: Instant) {
        let mut inner = self.lock();
        Self::prune(&mut inner, now);
        inner
            .renames
            .push((from.to_path_buf(), to.to_path_buf(), now));
        inner.removals.insert(from.to_path_buf(), now);
        if let Some(hash) = hash {
            inner.writes.insert(to.to_path_buf(), (hash, now));
        }
    }

    /// True when `change` is the echo of a mutation we recorded.
    /// `current_hash` is the hash of the file at `change.path` right now
    /// (`None` when it no longer exists).
    pub(crate) fn should_suppress(&self, change: &VaultChange, current_hash: Option<u64>) -> bool {
        self.should_suppress_at(change, current_hash, Instant::now())
    }

    fn should_suppress_at(
        &self,
        change: &VaultChange,
        current_hash: Option<u64>,
        now: Instant,
    ) -> bool {
        let mut inner = self.lock();
        inner
            .writes
            .retain(|_, (_, at)| now.duration_since(*at) <= OWN_WRITE_WINDOW);
        inner
            .removals
            .retain(|_, at| now.duration_since(*at) <= OWN_WRITE_WINDOW);
        inner
            .renames
            .retain(|(_, _, at)| now.duration_since(*at) <= OWN_WRITE_WINDOW);

        match &change.kind {
            ChangeKind::Created | ChangeKind::Modified => {
                // Suppress only when the bytes on disk are exactly the
                // bytes we wrote; a different hash is someone else's edit.
                match (inner.writes.get(&change.path), current_hash) {
                    (Some((written, _)), Some(current)) => *written == current,
                    _ => false,
                }
            }
            ChangeKind::Removed => inner.removals.contains_key(&change.path),
            ChangeKind::Renamed { from } => {
                inner
                    .renames
                    .iter()
                    .any(|(f, t, _)| f == from && t == &change.path)
                    || match (inner.writes.get(&change.path), current_hash) {
                        (Some((written, _)), Some(current)) => *written == current,
                        _ => false,
                    }
            }
        }
    }
}

/// A running vault watcher. Dropping it stops the OS watcher and, once the
/// raw-event channel closes, the debounce thread.
pub(crate) struct VaultWatcher {
    _watcher: RecommendedWatcher,
    batches: Receiver<Vec<VaultChange>>,
}

impl VaultWatcher {
    pub(crate) fn start(root: &Path, own_writes: OwnWrites) -> Result<Self, String> {
        let (raw_tx, raw_rx) = channel::<Event>();
        let mut watcher = notify::recommended_watcher(move |result: notify::Result<Event>| {
            if let Ok(event) = result {
                // A closed receiver means the app dropped the watcher.
                let _ = raw_tx.send(event);
            }
        })
        .map_err(|error| error.to_string())?;
        watcher
            .watch(root, RecursiveMode::Recursive)
            .map_err(|error| error.to_string())?;

        let (batch_tx, batches) = channel::<Vec<VaultChange>>();
        let thread_root = root.to_path_buf();
        std::thread::Builder::new()
            .name("mindvault-watcher".into())
            .spawn(move || debounce_loop(&thread_root, &raw_rx, &batch_tx, &own_writes))
            .map_err(|error| error.to_string())?;

        Ok(Self {
            _watcher: watcher,
            batches,
        })
    }

    /// Next debounced batch, if one is already waiting.
    pub(crate) fn try_recv_batch(&self) -> Option<Vec<VaultChange>> {
        self.batches.try_recv().ok()
    }
}

fn debounce_loop(
    root: &Path,
    raw_rx: &Receiver<Event>,
    batch_tx: &Sender<Vec<VaultChange>>,
    own_writes: &OwnWrites,
) {
    loop {
        // Block for the first event of a burst, then keep collecting until
        // the vault has been quiet for DEBOUNCE.
        let first = match raw_rx.recv() {
            Ok(event) => event,
            Err(_) => return,
        };
        let mut coalescer = Coalescer::default();
        for raw in classify_event(root, &first) {
            coalescer.push(raw);
        }
        let batch_deadline = Instant::now() + MAX_BATCH_WINDOW;
        loop {
            let wait = DEBOUNCE.min(batch_deadline.saturating_duration_since(Instant::now()));
            if wait.is_zero() {
                break;
            }
            match raw_rx.recv_timeout(wait) {
                Ok(event) => {
                    for raw in classify_event(root, &event) {
                        coalescer.push(raw);
                    }
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => {
                    deliver(coalescer, batch_tx, own_writes);
                    return;
                }
            }
        }
        if !deliver(coalescer, batch_tx, own_writes) {
            return;
        }
    }
}

/// Suppress own-write echoes and send the batch. False when the app is gone.
fn deliver(
    mut coalescer: Coalescer,
    batch_tx: &Sender<Vec<VaultChange>>,
    own_writes: &OwnWrites,
) -> bool {
    let batch: Vec<VaultChange> = coalescer
        .drain()
        .into_iter()
        .filter(|change| {
            let current = match change.kind {
                ChangeKind::Removed => None,
                ChangeKind::Created | ChangeKind::Modified | ChangeKind::Renamed { .. } => {
                    disk_hash(&change.path)
                }
            };
            !own_writes.should_suppress(change, current)
        })
        .collect();
    batch.is_empty() || batch_tx.send(batch).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{AccessKind, CreateKind, DataChange, EventKind, MetadataKind, RemoveKind};

    fn change(path: &str, kind: ChangeKind) -> VaultChange {
        VaultChange {
            path: PathBuf::from(path),
            kind,
        }
    }

    #[test]
    fn hash_is_stable_and_content_sensitive() {
        assert_eq!(content_hash(b"# Note\n"), content_hash(b"# Note\n"));
        assert_ne!(content_hash(b"# Note\n"), content_hash(b"# Note!\n"));
        assert_ne!(content_hash(b""), content_hash(b"\n"));
    }

    #[test]
    fn ignored_paths_match_vault_scan() {
        let root = Path::new("/vault");
        assert!(!is_ignored_path(root, Path::new("/vault/note.md")));
        assert!(!is_ignored_path(root, Path::new("/vault/sub/Note.MD")));
        assert!(is_ignored_path(root, Path::new("/vault/image.png")));
        // Boards are watched but never note-indexed.
        assert!(is_ignored_path(root, Path::new("/vault/Board.todo")));
        assert!(is_watched_path(root, Path::new("/vault/Board.todo")));
        assert!(is_watched_path(root, Path::new("/vault/sub/Board.TODO")));
        assert!(!is_watched_path(
            root,
            Path::new("/vault/.hidden/Board.todo")
        ));
        assert!(!is_watched_path(root, Path::new("/vault/image.png")));
        assert!(is_ignored_path(root, Path::new("/vault/.git/config.md")));
        assert!(is_ignored_path(root, Path::new("/vault/.hidden/note.md")));
        assert!(is_ignored_path(root, Path::new("/vault/.note.md")));
        assert!(is_ignored_path(
            root,
            Path::new("/vault/node_modules/pkg/readme.md")
        ));
        assert!(is_ignored_path(root, Path::new("/vault/target/doc.md")));
        assert!(is_ignored_path(root, Path::new("/elsewhere/note.md")));
        // A vault inside a hidden directory still watches its own files.
        let hidden_root = Path::new("/home/user/.vault");
        assert!(!is_ignored_path(
            hidden_root,
            Path::new("/home/user/.vault/note.md")
        ));
    }

    #[test]
    fn classify_filters_and_maps_kinds() {
        let root = Path::new("/vault");
        let created = Event::new(EventKind::Create(CreateKind::File))
            .add_path(PathBuf::from("/vault/a.md"))
            .add_path(PathBuf::from("/vault/b.txt"));
        assert_eq!(
            classify_event(root, &created),
            vec![RawChange::Created(PathBuf::from("/vault/a.md"))]
        );
        let modified = Event::new(EventKind::Modify(ModifyKind::Data(DataChange::Content)))
            .add_path(PathBuf::from("/vault/a.md"));
        assert_eq!(
            classify_event(root, &modified),
            vec![RawChange::Modified(PathBuf::from("/vault/a.md"))]
        );
        let metadata = Event::new(EventKind::Modify(ModifyKind::Metadata(MetadataKind::Any)))
            .add_path(PathBuf::from("/vault/a.md"));
        assert_eq!(
            classify_event(root, &metadata),
            vec![RawChange::Modified(PathBuf::from("/vault/a.md"))]
        );
        let removed =
            Event::new(EventKind::Remove(RemoveKind::File)).add_path(PathBuf::from("/vault/a.md"));
        assert_eq!(
            classify_event(root, &removed),
            vec![RawChange::Removed(PathBuf::from("/vault/a.md"))]
        );
        let access =
            Event::new(EventKind::Access(AccessKind::Read)).add_path(PathBuf::from("/vault/a.md"));
        assert!(classify_event(root, &access).is_empty());
        let renamed = Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
            .add_path(PathBuf::from("/vault/a.md"))
            .add_path(PathBuf::from("/vault/b.md"));
        assert_eq!(
            classify_event(root, &renamed),
            vec![
                RawChange::RenameFrom(PathBuf::from("/vault/a.md")),
                RawChange::RenameTo(PathBuf::from("/vault/b.md")),
            ]
        );
        // Renamed out of the vault reads as a removal.
        let moved_out = Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
            .add_path(PathBuf::from("/vault/a.md"))
            .add_path(PathBuf::from("/elsewhere/a.md"));
        assert_eq!(
            classify_event(root, &moved_out),
            vec![RawChange::Removed(PathBuf::from("/vault/a.md"))]
        );
    }

    fn coalesce(raw: Vec<RawChange>) -> Vec<VaultChange> {
        let mut coalescer = Coalescer::default();
        for item in raw {
            coalescer.push(item);
        }
        coalescer.drain()
    }

    #[test]
    fn coalescing_merges_bursts() {
        let a = PathBuf::from("/vault/a.md");
        // Editor save burst: create + several modifies = one creation.
        assert_eq!(
            coalesce(vec![
                RawChange::Created(a.clone()),
                RawChange::Modified(a.clone()),
                RawChange::Modified(a.clone()),
            ]),
            vec![change("/vault/a.md", ChangeKind::Created)]
        );
        // Create then remove in one window cancels out.
        assert!(
            coalesce(vec![
                RawChange::Created(a.clone()),
                RawChange::Removed(a.clone()),
            ])
            .is_empty()
        );
        // Remove then recreate is a modification.
        assert_eq!(
            coalesce(vec![
                RawChange::Removed(a.clone()),
                RawChange::Created(a.clone()),
            ]),
            vec![change("/vault/a.md", ChangeKind::Modified)]
        );
        // Modify then remove is a removal.
        assert_eq!(
            coalesce(vec![RawChange::Modified(a.clone()), RawChange::Removed(a),]),
            vec![change("/vault/a.md", ChangeKind::Removed)]
        );
    }

    #[test]
    fn coalescing_pairs_rename_halves() {
        assert_eq!(
            coalesce(vec![
                RawChange::RenameFrom(PathBuf::from("/vault/a.md")),
                RawChange::RenameTo(PathBuf::from("/vault/b.md")),
                RawChange::Modified(PathBuf::from("/vault/b.md")),
            ]),
            vec![change(
                "/vault/b.md",
                ChangeKind::Renamed {
                    from: PathBuf::from("/vault/a.md")
                }
            )]
        );
        // Unpaired halves degrade to remove / create.
        assert_eq!(
            coalesce(vec![RawChange::RenameFrom(PathBuf::from("/vault/a.md"))]),
            vec![change("/vault/a.md", ChangeKind::Removed)]
        );
        assert_eq!(
            coalesce(vec![RawChange::RenameTo(PathBuf::from("/vault/b.md"))]),
            vec![change("/vault/b.md", ChangeKind::Created)]
        );
        // Created then renamed within the window is a creation at the target.
        assert_eq!(
            coalesce(vec![
                RawChange::Created(PathBuf::from("/vault/tmp.md")),
                RawChange::RenameFrom(PathBuf::from("/vault/tmp.md")),
                RawChange::RenameTo(PathBuf::from("/vault/a.md")),
            ]),
            vec![change("/vault/a.md", ChangeKind::Created)]
        );
    }

    #[test]
    fn decide_action_covers_note_states() {
        let modified = change("/vault/a.md", ChangeKind::Modified);
        let created = change("/vault/a.md", ChangeKind::Created);
        let removed = change("/vault/a.md", ChangeKind::Removed);
        let renamed = change(
            "/vault/b.md",
            ChangeKind::Renamed {
                from: PathBuf::from("/vault/a.md"),
            },
        );
        let clean_open = NoteState {
            known: true,
            dirty: false,
            open: true,
        };
        let dirty_open = NoteState {
            known: true,
            dirty: true,
            open: true,
        };
        let clean_closed = NoteState {
            known: true,
            dirty: false,
            open: false,
        };
        let unknown = NoteState::default();

        assert_eq!(decide_action(&modified, clean_open), ChangeAction::Reload);
        assert_eq!(decide_action(&modified, dirty_open), ChangeAction::Conflict);
        assert_eq!(decide_action(&created, dirty_open), ChangeAction::Conflict);
        assert_eq!(
            decide_action(&created, unknown),
            ChangeAction::AddToExplorer
        );
        assert_eq!(
            decide_action(&modified, unknown),
            ChangeAction::AddToExplorer
        );
        assert_eq!(
            decide_action(&removed, dirty_open),
            ChangeAction::MarkMissing
        );
        assert_eq!(
            decide_action(&removed, clean_open),
            ChangeAction::MarkMissing
        );
        assert_eq!(
            decide_action(&removed, clean_closed),
            ChangeAction::RemoveFromExplorer
        );
        assert_eq!(decide_action(&removed, unknown), ChangeAction::Ignore);
        assert_eq!(
            decide_action(&renamed, clean_open),
            ChangeAction::UpdatePath
        );
        assert_eq!(
            decide_action(&renamed, unknown),
            ChangeAction::AddToExplorer
        );
    }

    #[test]
    fn save_decision_refuses_external_change() {
        assert_eq!(save_decision(Some(1), Some(1), false), SaveDecision::Allow);
        assert_eq!(
            save_decision(Some(1), Some(2), false),
            SaveDecision::RefuseChangedOnDisk
        );
        // Forced (keep-mine) always writes.
        assert_eq!(save_decision(Some(1), Some(2), true), SaveDecision::Allow);
        // No baseline (never loaded) or file deleted (recreate) is allowed.
        assert_eq!(save_decision(None, Some(2), false), SaveDecision::Allow);
        assert_eq!(save_decision(Some(1), None, false), SaveDecision::Allow);
    }

    #[test]
    fn own_writes_suppress_only_matching_echoes() {
        let own = OwnWrites::default();
        let path = Path::new("/vault/a.md");
        let now = Instant::now();
        own.record_write_at(path, content_hash(b"mine"), now);

        let modified = change("/vault/a.md", ChangeKind::Modified);
        assert!(own.should_suppress_at(&modified, Some(content_hash(b"mine")), now));
        // An external edit to different bytes is never suppressed.
        assert!(!own.should_suppress_at(&modified, Some(content_hash(b"theirs")), now));
        // Nor is a change after the suppression window.
        let later = now + OWN_WRITE_WINDOW + Duration::from_secs(1);
        assert!(!own.should_suppress_at(&modified, Some(content_hash(b"mine")), later));
        // A removal we did not perform is not suppressed by a write record.
        let removed = change("/vault/a.md", ChangeKind::Removed);
        assert!(!own.should_suppress_at(&removed, None, now));
    }

    #[test]
    fn own_removals_and_renames_are_suppressed() {
        let own = OwnWrites::default();
        own.record_removal(Path::new("/vault/gone.md"));
        assert!(own.should_suppress(&change("/vault/gone.md", ChangeKind::Removed), None));
        assert!(!own.should_suppress(&change("/vault/other.md", ChangeKind::Removed), None));

        own.record_rename(
            Path::new("/vault/a.md"),
            Path::new("/vault/b.md"),
            Some(content_hash(b"x")),
        );
        let renamed = change(
            "/vault/b.md",
            ChangeKind::Renamed {
                from: PathBuf::from("/vault/a.md"),
            },
        );
        assert!(own.should_suppress(&renamed, Some(content_hash(b"x"))));
        // The from-side removal half is suppressed too.
        assert!(own.should_suppress(&change("/vault/a.md", ChangeKind::Removed), None));
    }

    #[test]
    fn own_removals_and_renames_prune_on_record_without_watcher_echoes() {
        // No should_suppress calls at all: recording alone must bound
        // the maps once entries fall out of the suppression window.
        let own = OwnWrites::default();
        let start = Instant::now();
        for i in 0..1100 {
            own.record_removal_at(Path::new(&format!("/vault/gone-{i}.md")), start);
            own.record_rename_at(
                Path::new(&format!("/vault/from-{i}.md")),
                Path::new(&format!("/vault/to-{i}.md")),
                Some(i as u64),
                start,
            );
        }
        let later = start + OWN_WRITE_WINDOW + Duration::from_secs(1);
        own.record_removal_at(Path::new("/vault/fresh.md"), later);
        own.record_rename_at(
            Path::new("/vault/fresh-from.md"),
            Path::new("/vault/fresh-to.md"),
            Some(1),
            later,
        );
        let inner = own.lock();
        assert_eq!(inner.removals.len(), 2, "stale removals pruned on record");
        assert_eq!(inner.renames.len(), 1, "stale renames pruned on record");
        assert_eq!(inner.writes.len(), 1, "stale writes pruned on record");
    }

    /// End-to-end against the real OS backend: create, modify and remove a
    /// note in a temp vault and see debounced batches for each.
    #[test]
    fn watcher_reports_external_changes() {
        let dir = std::env::temp_dir().join(format!(
            "mindvault-watcher-test-{}-{}",
            std::process::id(),
            content_hash(format!("{:?}", Instant::now()).as_bytes())
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let own = OwnWrites::default();
        let watcher = VaultWatcher::start(&dir, own.clone()).unwrap();
        // Let the backend finish registering watches before mutating.
        std::thread::sleep(Duration::from_millis(300));

        let note = dir.join("note.md");
        std::fs::write(&note, "# One\n").unwrap();
        let batch = recv_batch(&watcher);
        assert!(
            batch
                .iter()
                .any(|c| c.path == note
                    && matches!(c.kind, ChangeKind::Created | ChangeKind::Modified)),
            "expected create for {note:?}, got {batch:?}"
        );

        std::fs::write(&note, "# Two\n").unwrap();
        let batch = recv_batch(&watcher);
        assert!(
            batch
                .iter()
                .any(|c| c.path == note && c.kind == ChangeKind::Modified),
            "expected modify for {note:?}, got {batch:?}"
        );

        // A write recorded as our own produces no batch.
        own.record_write(&note, content_hash(b"# Mine\n"));
        std::fs::write(&note, "# Mine\n").unwrap();
        assert!(
            watcher
                .batches
                .recv_timeout(Duration::from_millis(900))
                .is_err(),
            "own write should be suppressed"
        );

        std::fs::remove_file(&note).unwrap();
        let batch = recv_batch(&watcher);
        assert!(
            batch
                .iter()
                .any(|c| c.path == note && c.kind == ChangeKind::Removed),
            "expected remove for {note:?}, got {batch:?}"
        );

        drop(watcher);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn coalescer_storm_stays_bounded_per_path() {
        // Watcher storm: 20k raw events over 100 paths must coalesce
        // to at most one entry per path — memory follows distinct
        // paths, not event count — and the final kind per path wins.
        let mut raw = Vec::new();
        for round in 0..200 {
            for i in 0..100 {
                let path = PathBuf::from(format!("/vault/note-{i}.md"));
                raw.push(if round == 0 {
                    RawChange::Created(path)
                } else {
                    RawChange::Modified(path)
                });
            }
        }
        let batch = coalesce(raw);
        assert_eq!(batch.len(), 100);
        assert!(
            batch.iter().all(|c| c.kind == ChangeKind::Created),
            "create-then-modify stays Created: {batch:?}"
        );
    }

    #[test]
    fn disk_hash_matches_content_hash_for_large_files() {
        let dir = std::env::temp_dir().join(format!(
            "mindvault-disk-hash-test-{}-{}",
            std::process::id(),
            content_hash(format!("{:?}", Instant::now()).as_bytes())
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("big.md");
        // Larger than the streaming chunk, with a ragged tail.
        let bytes: Vec<u8> = (0..200_001u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(disk_hash(&path), Some(content_hash(&bytes)));
        assert_eq!(disk_hash(&dir.join("missing.md")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A symlink loop inside the vault must not hang or break the
    /// watcher: starting it returns, and ordinary notes still report.
    #[cfg(unix)]
    #[test]
    fn watcher_survives_a_symlink_loop() {
        let dir = std::env::temp_dir().join(format!(
            "mindvault-watcher-loop-test-{}-{}",
            std::process::id(),
            content_hash(format!("{:?}", Instant::now()).as_bytes())
        ));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        // sub/loop -> vault root, and a self-referential link.
        std::os::unix::fs::symlink(&dir, dir.join("sub/loop")).unwrap();
        std::os::unix::fs::symlink(dir.join("self"), dir.join("self")).unwrap();
        std::fs::write(dir.join("note.md"), "# Before\n").unwrap();

        let watcher = VaultWatcher::start(&dir, OwnWrites::default()).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        std::fs::write(dir.join("note.md"), "# After\n").unwrap();
        let batch = recv_batch(&watcher);
        assert!(
            batch.iter().any(|c| c.path == dir.join("note.md")),
            "expected the real note in {batch:?}"
        );
        drop(watcher);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn recv_batch(watcher: &VaultWatcher) -> Vec<VaultChange> {
        watcher
            .batches
            .recv_timeout(Duration::from_secs(10))
            .expect("watcher batch within 10s")
    }
}
