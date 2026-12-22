# Multi-window done right (Wave 13)

## Verified behaviour before this change

"Open new window" (`open_window_with` in `app/src/app/vault_changes.rs`)
constructed a brand-new `NotesApp` and called `load_vault_from_path` on
it. Every window therefore:

- re-scanned the vault (`read_vault`),
- rebuilt the whole vault index on a background thread
  (`start_index_build`),
- started its own filesystem watcher (`start_watcher`),
- learned about a sibling window's saves only when its watcher
  reported them as *external* changes after the debounce, with
  `own_writes` suppression blind to sibling windows,
- overwrote the process-global wikilink / tasks-fence / mermaid /
  writing / spellcheck host slots, so the first window's link clicks
  and suggestions were answered by whichever window was constructed
  last.

## What is shared now

One `SharedVault` hub per vault (`app/src/multi_window.rs`, an `Arc`
held by every window on that vault) plus a process-wide window
registry. `NotesApp`-side publish/apply lives in
`app/src/app/multi_window.rs`.

- **Window registry** — each `NotesApp` registers on construction
  (id, vault, active note, dirty count), unregisters on close-guard
  success or entity release (idempotent). Sibling lookup, promotion
  order (longest-lived first) and last-window state come from here.
- **One watcher per vault** — the first window owns it and broadcasts
  debounced external changes to siblings, which apply them through
  the existing `handle_external_change` path. Later windows start no
  watcher. Owner closes or switches vault → longest-lived sibling is
  promoted and starts one. Watcher start failure releases the claim.
- **Instant in-app reflection** — saves (`save_note`,
  `write_note_to_disk`), deletes, renames/moves and link-rewrite file
  writes broadcast to siblings immediately, reusing the external-
  change apply path: clean copies reload, dirty copies get the
  existing conflict banner, creations appear in the explorer,
  deletions settle (open/dirty → missing, clean/closed → removed).
  Broadcast renames do not re-run link rewriting in siblings (the
  originator already did); echoes are suppressed by an
  `applying_shared_change` flag.
- **Live dirty buffers** — every edit publishes the note's full
  source to the hub and mirrors it into siblings: clean copies adopt
  it live, dirty copies with different text are flagged conflicted
  (neither side overwritten). A newly opened window seeds from the
  shared buffers instead of stale disk bytes. Seeded/mirrored copies
  are not dirty in the receiving window — the originating window
  owns save/discard; its save or discard-close broadcast settles the
  mirrors (discard → siblings reload from disk). Only the origin
  window can clear its hub buffer.
- **Shared index snapshot + deltas** — a finished index build
  publishes an `Arc<VaultIndex>` snapshot; every broadcast records a
  delta (cap 512, overflow invalidates the snapshot). A new window
  clones the snapshot and replays deltas against disk instead of
  re-scanning/re-parsing the vault; with no snapshot it builds and
  publishes as before.
- **Global host slots** — the active window re-claims the wikilink /
  tasks / mermaid / writing / spellcheck hosts on activation
  (render), so each window's clicks/suggestions are answered by
  itself.
- **Close semantics** — closing one of several windows never quits
  the app and never touches siblings' dirty state; the existing
  per-window dirty guard (autosave flush, else two-step discard)
  still decides. Closing the watcher owner promotes a sibling.
  Closing the last window on a vault drops its hub, so a later
  reopen starts from disk truth. App quit still flushes every
  window via each entity's `on_app_quit`.

## Honest limits / deferred

- The `notes`/`folders` explorer vectors and each tab's editor
  `Document` are still per-window replicas, kept in step by the
  broadcasts above — not one `Arc<RwLock<…>>` model. Folding those in
  touches every render path borrowing `&Note`/`&IndexedNote`
  (~35 index read sites return references; a lock-based index would
  force clones or lifetime churn across panes owned by other work).
  The hub is the seam that refactor can grow behind.
- Live mirroring reloads the receiving tab's document, resetting its
  undo history and caret (same as an external reload today). Sharing
  the `Document` entity itself per note is the follow-up.
- Canvas/drawing/attachment files are not broadcast in-app; they
  still arrive through the one shared watcher.
- Hubs are keyed by vault path as given; opening the same vault via
  a differently-spelled path (symlink, trailing slash) gets its own
  hub rather than merging — safe, just less sharing.
- The explorer scan (`read_vault`) still runs per window; it is a
  directory walk with lazy note bodies, unlike the index build it no
  longer repeats.

## Verification

- Unit tests in `app/src/multi_window.rs`: registry siblings /
  promotion order / idempotent unregister, watcher ownership
  exclusivity, buffer origin-only clearing, index delta replay cap
  invalidation, revision bumps.
- Screenshot: `SHOT_SECOND_WINDOW=1` in `app/examples/shot.rs`
  mounts a second `NotesApp` window on the same vault and captures
  `<stem>-window2.png` beside the first window's shot.
