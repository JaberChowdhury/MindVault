# Data safety guarantees

MindVault's data-safety promises, stated as guarantees and backed by
automated tests. This doc is the contract: Settings → About renders the
same list from `app/src/data_safety.rs` (`GUARANTEES`), and the test
`guarantees_doc_names_every_guarantee_and_its_tests` fails if this doc
and that list drift apart — a guarantee cannot be advertised without
naming the tests that prove it. Bounds and exceptions are part of each
guarantee, not fine print.

## Atomic saves

Every save writes a temp file in the note's own directory, fsyncs it,
then renames it over the original (`app/src/save.rs`). A crash or a
full disk mid-save leaves the previous version untouched, never a
truncated file; a failed save is reported, never silently swallowed.
Existing permissions and symlinks are preserved (the link target is
replaced, not the link). The same atomic write backs note saves,
config/state files, snapshots, crash recovery, and exports that
overwrite an existing file.

Proven by: `disk_full_mid_write_is_an_error_not_a_partial_success`,
`errors_in_an_unwritable_directory_and_keeps_the_original`,
`concurrent_saves_never_leave_a_torn_file`,
`leaves_no_temp_file_behind` (plus `preserves_existing_permissions`,
`writes_through_a_symlink_instead_of_replacing_it`).

## Snapshots before overwrite

Before a save replaces a note, the version being replaced is
snapshotted as a plain markdown file under
`<vault>/.mindvault/snapshots/`, mirroring the note's path — inspectable
and recoverable with nothing but a file manager (`app/src/recovery.rs`).
Ordering matters: the snapshot is taken *before* the overwrite lands,
so there is no crash window where the previous version exists only in
memory. Bounds, so the store cannot grow without limit: at most one
automatic snapshot per minute per note, content identical to the newest
snapshot is never re-snapshotted, at most 50 snapshots and 30 days of
history per note (the newest is always kept), and notes over 8 MiB are
not snapshotted (they still save, and crash recovery still covers
them). Manual snapshots and vault-wide replace take snapshots too, and
restoring a snapshot first snapshots the current buffer, so a restore
is itself undoable. Snapshots follow a note renamed inside the app; a
rename outside the app orphans them under the old name (still on disk,
just not listed).

Proven by: `snapshot_is_taken_before_the_overwrite_it_protects`,
`snapshot_write_list_and_read_back_exactly`,
`retention_caps_count_and_age` (plus
`unchanged_content_is_never_resnapshotted`,
`future_dated_snapshot_does_not_block_new_snapshots`).

## Crash recovery of unsaved buffers

Unsaved edits are written (throttled, atomically) to
`~/.config/mindvault/recovery.json` as you type, so a crash or
`kill -9` loses at most about a second of typing. A clean shutdown
rewrites it with whatever is still dirty — normally nothing — so
leftovers on startup unambiguously mean the previous session did not
finish saving, and they are offered back per vault. A corrupt or
implausibly large recovery file is renamed aside
(`recovery.json.corrupt-<millis>`) for manual salvage, never deleted.
Recovery data has no size cap: an unsaved buffer is exactly the thing
that must not be dropped for being large.

Proven by: `recovery_sync_load_and_clear_round_trip`,
`corrupt_recovery_file_is_moved_aside_not_discarded` (plus
`oversized_recovery_file_is_moved_aside_unread`).

## Deletes go to the trash

Deleting a note or folder moves it to the operating system's trash /
recycle bin (Finder Trash, Recycle Bin, freedesktop.org trash),
recoverable until you empty it yourself (`app/src/trash.rs`). There is
no fallback to permanent deletion: if the trash mechanism fails, the
file stays where it was and the error is surfaced. Paths with no final
component (`/`, `..`, empty) are refused outright, so an upstream bug
can never trash a parent directory. This includes discarding an
untracked file from the Git panel.

Proven by: `trashes_a_file`,
`trashed_file_is_recoverable_from_the_trash`,
`root_and_parent_paths_are_refused`, `repo_round_trip` (Git discard of
an untracked file goes to the trash; plus
`trashes_a_folder_with_its_contents`, `trashes_a_dangling_symlink`).

## External changes become conflicts, never silent overwrites

If a note changes on disk while you have unsaved edits — another
editor, a sync client, a script — saving is refused and a banner over
the editor offers **Reload from disk** or **Keep mine (overwrite)**.
Neither version is touched until you choose; a bare touch that left
the bytes identical is not a conflict. Keep mine snapshots the on-disk
version before overwriting it (see above), so resolving a conflict
destroys nothing either. A file deleted on disk while open keeps its
buffer and offers Recreate / Close tab instead of vanishing.

Proven by: `save_decision_refuses_external_change`,
`decide_action_covers_note_states`,
`conflict_keeps_both_versions_until_resolved` (plus
`own_writes_suppress_only_matching_echoes`).

## Markdown round-trips without drift

Opening and saving a note cannot progressively rewrite it:
parse-serialize-parse is a fixed point for the markdown model
(`crates/markdown`), fuzz-tested over generated and mutated documents,
so an edit/save cycle never drifts and never drops content. Honestly
scoped: this is a fixed point, not byte-identity for arbitrarily
nested CommonMark — the first edit may normalize spelling, after which
it is stable.

Proven by: `serializing_a_parse_is_a_fixed_point`,
`mutated_markdown_reaches_a_fixed_point` (plus
`the_fixed_point_holds_over_generated_documents`).

## Frontmatter is preserved byte-for-byte

YAML frontmatter is split off on load and rejoined verbatim on every
write (`app/src/frontmatter.rs`) — fences, spacing, key order,
comments and line endings exactly as they were. Nothing on the save
path parses the YAML, so even corrupt frontmatter (tabs, duplicate
keys, unclosed quotes) survives an edit untouched; an unterminated
block is shown in the editor rather than hidden or dropped.

Proven by: `round_trip_is_identity`,
`corrupted_yaml_is_preserved_verbatim`,
`edited_body_keeps_frontmatter_bytes_exactly`.

## Open formats, no account required

A vault is a plain folder of markdown files. No account, no server and
no proprietary database stand between you and your notes: delete the
`.mindvault` state folder and every note is still there,
byte-identical, readable by any editor — snapshots are plain markdown
too. Sync, publish, MCP and plugins are opt-in and off until you turn
them on; nothing phones home to make editing work.

Proven by: `vault_is_plain_files_and_survives_removing_mindvault_state`,
`core_save_snapshot_recovery_cycle_needs_no_account_or_config`.

## Where to see it in the app

Settings → About → **Data safety** lists these guarantees with the
live snapshot status for the open vault (snapshot count, notes covered,
store size, newest snapshot) and how many unsaved buffers crash
recovery is holding. Per-note history is in the file-recovery dialog
(snapshot browser) on each note.
