//! Stable note identity.
//!
//! Notes used to be referenced by their index into `NotesApp::notes`
//! everywhere — tabs, back/forward history, bookmarks — so deleting
//! one note renumbered the world and every holder needed a remap pass
//! (the delete paths carried ~150 lines of index fixing, and any
//! holder they missed silently pointed at the wrong note).
//!
//! [`NoteId`] is the fix for the long-lived holders: an opaque,
//! session-scoped identifier minted when a note enters memory and
//! carried on the note itself. It never changes for the life of the
//! note, so it is rename-safe by construction — renaming a file,
//! moving it between folders, an external rename arriving through the
//! watcher, or an untitled note acquiring its first path all leave
//! the id (and therefore every tab/history/bookmark naming it)
//! untouched. Deleting a note leaves a dangling id that resolves to
//! nothing and is pruned, instead of an index that now names a
//! different note.
//!
//! Why not the vault-relative path as the id? Pathless notes are
//! normal here (untitled buffers, unsaved boards), a path id changes
//! on every rename (recreating the remap problem at exactly the
//! holders this type exists to protect), and two vaults can hold the
//! same relative path. Why not a persisted UUID? It would have to
//! live in the note's frontmatter (polluting user files and breaking
//! Obsidian round-trips) or in a sidecar map keyed by path (which
//! breaks on external renames and sync conflicts — the cases that
//! matter). Persistence already has a stable form: the per-vault
//! state file stores open tabs and bookmarks as vault-relative paths
//! (see `vault_config`), resolved to ids on restore. The id only has
//! to be stable within the session, so it is minted from a monotonic
//! counter and never reused — a stale id can never alias a new note.
//!
//! Transient code (rendering a row, saving the active note) still
//! works with indices, resolved from an id at the point of use via
//! `NotesApp::note_index`. The remaining index-keyed collections
//! (`open`, `dirty`, `conflicts`, `missing`, autosave deadlines) are
//! the next migration step; they are all rebuilt/remapped in the
//! delete paths today, and each can move to `NoteId` keys
//! independently now that the resolver exists.

use std::sync::atomic::{AtomicU64, Ordering};

/// An opaque, never-reused identifier for one note in this session.
/// See the module docs for why it is neither a path nor a persisted
/// UUID.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct NoteId(u64);

static NEXT: AtomicU64 = AtomicU64::new(1);

impl std::fmt::Display for NoteId {
    /// The raw counter, for element keys and diagnostics. Not a
    /// persistent form: ids mean nothing across sessions.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl NoteId {
    /// Mint a fresh id. Unique across vault switches and for the
    /// whole process: the counter only moves forward, so an id left
    /// over from a deleted note or a previous vault can never be
    /// handed out again.
    pub(crate) fn next() -> Self {
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

#[cfg(test)]
mod tests {
    use super::NoteId;
    use std::collections::HashSet;

    #[test]
    fn minted_ids_are_unique_and_monotonic() {
        let ids: Vec<NoteId> = (0..1_000).map(|_| NoteId::next()).collect();
        assert_eq!(ids.iter().collect::<HashSet<_>>().len(), ids.len());
        assert!(ids.windows(2).all(|pair| pair[0] < pair[1]));
    }
}
