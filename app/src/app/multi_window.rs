//! `NotesApp` side of multi-window sharing (Wave 13): the hub and
//! registry live in `crate::multi_window`; this file is how one
//! window publishes to, and applies from, its siblings.

use super::*;
use crate::multi_window::{self, SharedBuffer};
use crate::watcher::{ChangeKind, VaultChange};

impl NotesApp {
    /// Install this window into the process-global host slots
    /// (wikilinks, tasks fence, mermaid viewer, writing aids,
    /// spellcheck). Those are single slots in the markdown/editor
    /// crates; the active window owns them and re-claims them on
    /// activation (render), so link clicks and suggestions in a
    /// window are answered by that window, not whichever window
    /// was constructed last.
    pub(super) fn install_global_hosts(&mut self, cx: &mut Context<Self>) {
        let handle = cx.entity().downgrade();
        let viewer_handle = handle.clone();
        markdown::fence::mermaid::set_viewer(cx, move |code, _, cx| {
            if let Some(app) = viewer_handle.upgrade() {
                app.update(cx, |this, cx| {
                    this.mermaid_viewer = Some(code);
                    this.mermaid_viewer_zoom = 1.0;
                    this.mermaid_viewer_fit = true;
                    this.mermaid_viewer_pan = gpui::Point::default();
                    this.mermaid_viewer_drag = None;
                    cx.notify();
                });
            }
        });
        crate::tasks::install(handle.clone(), cx);
        crate::wikilinks::install(handle.clone(), cx);
        crate::writing::install(handle.clone(), cx);
        crate::spellcheck::install(handle, cx);
    }

    /// Attach this window to `path`'s shared hub (vault load /
    /// switch). Leaving a previous vault releases its watcher
    /// and promotes the longest-lived sibling there, so the old
    /// vault never ends up unwatched while windows remain on it.
    pub(super) fn attach_shared_vault(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Some(old) = self.shared_vault.take()
            && old.path() != path
            && old.release_watcher(self.window_id)
        {
            promote_watcher_sibling(old.path(), self.window_id, cx);
        }
        self.shared_vault =
            multi_window::set_window_vault(self.window_id, Some(path.to_path_buf()));
    }

    /// Seed notes from siblings' unsaved buffers after a vault
    /// load: a new window on a note being edited elsewhere shows
    /// the live text, not the stale bytes on disk. Seeded notes
    /// are mirrors (not dirty here): the originating window owns
    /// saving/discarding, and its save/discard broadcasts settle
    /// this copy. A locally dirty (recovery-restored) note is
    /// never overwritten.
    pub(super) fn seed_shared_buffers(&mut self, cx: &mut Context<Self>) {
        let Some(hub) = self.shared_vault.clone() else {
            return;
        };
        for (path, buffer) in hub.buffers() {
            if buffer.origin == self.window_id {
                continue;
            }
            self.apply_shared_buffer(&path, &buffer, cx);
        }
    }

    /// Adopt one sibling's live buffer. Clean local copy: mirror
    /// it. Dirty local copy with different text: flag the
    /// existing conflict state instead of overwriting either
    /// side.
    pub(super) fn apply_shared_buffer(
        &mut self,
        path: &Path,
        buffer: &SharedBuffer,
        cx: &mut Context<Self>,
    ) {
        let Some(note) = self.note_index_for_path(path) else {
            return;
        };
        self.commit(note, cx);
        if self.notes[note].full_source() == buffer.full_source {
            return;
        }
        if self.dirty.contains(&note) {
            self.conflicts.insert(note);
            self.watcher_status = Some(format!(
                "\u{201c}{}\u{201d} is being edited in another window; your unsaved edits are kept.",
                self.notes[note].title
            ));
            cx.notify();
            return;
        }
        let (frontmatter, body) = frontmatter::split(&buffer.full_source);
        self.notes[note].frontmatter = frontmatter;
        self.notes[note].source = body.clone();
        if self.open.contains_key(&note) {
            // Reload resets the receiving tab's undo/caret; that
            // is the documented cost of live mirroring until
            // editor documents themselves are shared.
            self.reload_open_document(note, &body, cx);
        }
        cx.notify();
    }

    /// Publish this window's dirty buffer for `note` to the hub
    /// and mirror it into siblings live. Called on every edit;
    /// with no siblings it is one hash + map insert.
    pub(super) fn publish_shared_buffer(&mut self, note: usize, cx: &mut App) {
        if self.applying_shared_change {
            return;
        }
        let (Some(hub), Some(path)) = (
            self.shared_vault.clone(),
            self.notes.get(note).and_then(|n| n.path.clone()),
        ) else {
            return;
        };
        self.commit(note, cx);
        self.ensure_loaded(note);
        let full_source = self.notes[note].full_source();
        let buffer = SharedBuffer {
            hash: crate::watcher::content_hash(full_source.as_bytes()),
            full_source,
            origin: self.window_id,
        };
        hub.publish_buffer(path.clone(), buffer.clone());
        for (_, sibling) in multi_window::siblings(self.window_id, hub.path()) {
            let (path, buffer) = (path.clone(), buffer.clone());
            let _ = sibling.update(cx, |this, cx| {
                this.apply_shared_buffer(&path, &buffer, cx);
            });
        }
    }

    pub(super) fn clear_shared_buffer(&mut self, path: &Path) {
        if let Some(hub) = &self.shared_vault {
            hub.clear_buffer(path, self.window_id);
        }
    }

    /// Broadcast one vault change to every sibling window on this
    /// vault, immediately. Siblings apply it through the same
    /// path as an external change, so clean copies reload, dirty
    /// copies conflict, creations appear and deletions settle
    /// exactly as if the filesystem watcher had reported them —
    /// minus the debounce and the misclassification.
    pub(super) fn broadcast_shared_change(&mut self, change: VaultChange, cx: &mut App) {
        if self.applying_shared_change {
            return;
        }
        let Some(hub) = self.shared_vault.clone() else {
            return;
        };
        hub.record_delta(change.clone());
        for (_, sibling) in multi_window::siblings(self.window_id, hub.path()) {
            let change = change.clone();
            let _ = sibling.update(cx, |this, cx| {
                this.apply_shared_change(change, cx);
            });
        }
    }

    /// Queue a broadcast from a path with no `cx` at hand (link
    /// rewrites). Flushed on the next render / watcher drain.
    pub(super) fn queue_shared_broadcast(&mut self, change: VaultChange) {
        if self.applying_shared_change {
            return;
        }
        if let Some(slot) = self
            .pending_shared_broadcasts
            .iter_mut()
            .find(|queued| queued.path == change.path)
        {
            slot.kind = change.kind;
        } else {
            self.pending_shared_broadcasts.push(change);
        }
    }

    pub(super) fn flush_shared_broadcasts(&mut self, cx: &mut Context<Self>) {
        multi_window::update_window(self.window_id, self.active_note_path(), self.dirty.len());
        if self.pending_shared_broadcasts.is_empty() {
            return;
        }
        let queued = std::mem::take(&mut self.pending_shared_broadcasts);
        for change in queued {
            self.broadcast_shared_change(change, cx);
        }
    }

    /// Apply a sibling's broadcast. The flag suppresses echo
    /// broadcasts and the link rewriting the originator already
    /// performed for renames.
    pub(super) fn apply_shared_change(&mut self, change: VaultChange, cx: &mut Context<Self>) {
        // Only markdown notes ride the shared model; other files
        // (attachments, canvas) still arrive via the one watcher.
        if change.path.extension().is_none_or(|ext| ext != "md") {
            return;
        }
        self.applying_shared_change = true;
        let changed = self.handle_external_change(change, cx);
        self.applying_shared_change = false;
        if changed {
            self.refresh_git_status(cx);
            cx.notify();
        }
    }

    /// Close/release semantics: unregister, settle mirrors of
    /// buffers this window originated (siblings reload from disk
    /// — the discard path — or conflict if they edited meanwhile),
    /// and promote a sibling to watcher owner. Idempotent; both
    /// the close guard and the entity release hook call it.
    pub(super) fn unregister_from_registry(&mut self, cx: &mut App) {
        let Some(hub) = self.shared_vault.clone() else {
            multi_window::unregister_window(self.window_id);
            return;
        };
        let own_buffers: Vec<PathBuf> = hub
            .buffers()
            .into_iter()
            .filter(|(_, buffer)| buffer.origin == self.window_id)
            .map(|(path, _)| path)
            .collect();
        let siblings = multi_window::siblings(self.window_id, hub.path());
        let outcome = multi_window::unregister_window(self.window_id);
        if !outcome.was_registered {
            return;
        }
        for path in own_buffers {
            for (_, sibling) in &siblings {
                let change = VaultChange {
                    path: path.clone(),
                    kind: ChangeKind::Modified,
                };
                let _ = sibling.update(cx, |this, cx| {
                    this.apply_shared_change(change, cx);
                });
            }
        }
        if let Some(promote) = outcome.promote
            && let Some(entity) = multi_window::entity(promote)
        {
            let vault = hub.path().to_path_buf();
            let _ = entity.update(cx, |this, cx| {
                if this.vault_path.as_deref() == Some(vault.as_path()) {
                    this.start_watcher(vault, cx);
                }
            });
        }
    }

    /// Adopt the shared index snapshot (plus delta replay) for a
    /// newly loaded vault instead of rebuilding. True when
    /// adopted; false when no snapshot exists and the caller
    /// must build (and then publish).
    pub(super) fn adopt_shared_index(&mut self) -> bool {
        let Some(hub) = self.shared_vault.clone() else {
            return false;
        };
        let Some((snapshot, deltas)) = hub.index_snapshot() else {
            return false;
        };
        let mut index = (*snapshot).clone();
        index.set_excluded(self.excluded_files.clone());
        for delta in &deltas {
            match &delta.kind {
                ChangeKind::Created | ChangeKind::Modified => {
                    index.index_file(&delta.path);
                }
                ChangeKind::Removed => index.remove(&delta.path),
                ChangeKind::Renamed { from } => index.rename(from, &delta.path),
            }
        }
        self.index = index;
        self.index_building = false;
        self.index_pending.clear();
        if let Some(notice) = self.index.truncation_notice() {
            self.vault_truncation = Some(match self.vault_truncation.take() {
                Some(scan) => format!("{scan}; {notice}"),
                None => notice,
            });
        }
        true
    }

    pub(super) fn publish_shared_index(&mut self) {
        if let Some(hub) = &self.shared_vault {
            hub.publish_index_snapshot(std::sync::Arc::new(self.index.clone()));
        }
    }
}

/// Promote the longest-lived sibling on `vault` to watcher owner
/// after the previous owner left it (close or vault switch).
fn promote_watcher_sibling(vault: &Path, leaving: multi_window::AppWindowId, cx: &mut App) {
    let Some((_, sibling)) = multi_window::siblings(leaving, vault).into_iter().next() else {
        return;
    };
    let vault = vault.to_path_buf();
    let _ = sibling.update(cx, |this, cx| {
        if this.vault_path.as_deref() == Some(vault.as_path()) {
            this.start_watcher(vault, cx);
        }
    });
}
