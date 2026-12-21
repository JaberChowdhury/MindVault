# Wave 7 architecture: stable note identity, app.rs split, round-trip fuzz

Branch `muse/wave-7-arch` off `muse/wave-7` @ 4842117. Three commits,
independently mergeable in order: fuzz harness + fixes, NoteId, split.

## Stable note identity (`app/src/note_id.rs`)

Decision: **opaque session-scoped `NoteId`** (monotonic counter, never
reused), minted when a note enters memory, carried on `Note`.

- Not vault-relative path: pathless notes are normal (untitled buffers,
  unsaved boards); a path id changes on every rename — recreating the
  remap problem at exactly the holders this protects; same relative
  path exists in two vaults.
- Not persisted UUID: frontmatter pollution (breaks Obsidian
  round-trips) or a sidecar path→uuid map (breaks on external rename /
  sync conflict, the cases that matter).
- Persistence already has a stable form: `.mindvault/state.json`
  stores open tabs/bookmarks as vault-relative paths, resolved to ids
  on restore. The id only needs session stability, so rename, move,
  external rename via watcher, and untitled→saved transitions are all
  identity-preserving by construction. A deleted note's id resolves to
  nothing and is pruned — it can never alias a different note.

Converted holders: both tab strips (`Strip<NoteId>`, incl. split pane
and reorder state), back/forward history, bookmarks, pending focus,
close guard, split-editor cache. Transient index code resolves via
`NotesApp::note_index` (validated cache, self-correcting after
structural changes) / `note_id` / `active_note_id`; `active_note()`
keeps its signature for the ~30 satellite callers.

Delete paths: tabs/history/bookmarks now prune ids (the ~150 lines of
index rebuilding are gone). Index remapping remains only for `open`,
`dirty`, `conflicts`, `missing`, `lint_suppressed`, autosave
deadlines — **the documented next migration step**; each can move to
`NoteId` keys independently. Folder delete previously did not remap
conflicts/missing/lint/autosave/close-guard at all (left pointing at
inherited indices); it does now (`Autosave::remap` added).

Not converted: folder/attachment indices, tree rows, menus
(`ExplorerMenu::Note(usize)` etc. are transient, rebuilt per paint),
`VersionHistoryState._note`, snapshot browser (still closed on
delete). These are short-lived or snapshot-verified; converting them
is mechanical follow-up, not correctness-critical.

## Split app.rs

19,250 → 2,245 lines. Fourteen submodules under `app/src/app/`
(settings_panes, commands_pane, panes, graph_kanban, canvas_drawings,
bases_pane, vault, vault_changes, plugin_host, links_tasks,
templates_capture, actions, paint, inspector), each one
`impl NotesApp` block holding whole pre-existing sections.
Verified mechanical: every removed line appears verbatim in the new
files modulo `fn` → `pub(super) fn` visibility widening (+ rustfmt
re-wrapping of lengthened signatures). Types, state, construction and
the `Render` impl stay in `app.rs`. No behaviour change intended;
app lib tests (431) pass unchanged.

Merge note: other Wave 7 branches editing inside the moved sections
will conflict on path; the move is line-verbatim, so re-applying a
patch into the corresponding `app/src/app/*.rs` file is mechanical.

## Markdown round-trip fuzz (`crates/markdown/tests/roundtrip_fuzz.rs`)

Seeded, dependency-free harness, two generators:

- Structured Obsidian markdown (headings, nested/task lists, tables,
  fences, callouts, wikilinks/embeds, footnotes, math, comments,
  reference links, …) with unique sentinels: property = fixed point
  **and no sentinel dropped** on first serialize.
- Mutation (markdown-alphabet soup + seed-corpus mutations):
  property = no panic + fixed point.

Bounded: 2k+2k cases default (~1.5s); env-scaled via
`MV_MD_FUZZ_CASES` / `MV_MD_FUZZ_MUTATION_CASES` / `MV_MD_FUZZ_SEED`.
CI job `markdown-fuzz` runs structured 10k + mutation 2k; defaults
also run under workspace tests.

Drift classes found and fixed:

1. **Wikilink alias leading escapes (unbounded growth)** —
   pulldown processes escapes inside an alias but not at its start,
   so a display starting with `]`/`*`/`\` gained a backslash on
   every save. Normalised at parse (`parse/state.rs`).
2. **Delimiter marks spanning a blank output line** — cannot be
   spelled inline; serializer now writes escaped literal delimiters
   instead of drifting one step per save. (Only when the line is
   blank in the *output*; markup between the newlines keeps the
   mark spellable — an existing 20k-case generative test guards
   this.)
3. **`escape_block_marker` segment-end** — a `#`/`-`/`+` at a mark
   boundary was over-escaped as if at line end, then un-escaped on
   the next save. The following character is now threaded through.

Known limit (documented in the harness): at ~15k mutation cases
(seeds 1/42/987654321) a few **one-step** normalisations remain —
marks spelled in contexts flanking rules won't re-form
(`![[a] ![[b]]`, trailing `_` italic). They converge on the second
serialize with no text loss, unlike class 1. Raise the mutation
count when fixing them; do not shrink the generator to hide them.

## Verification

- `cargo test -p bezel-markdown` — full suite pass, incl. existing
  20k-case generative fixed-point test and the new harness at CI
  counts (structured 10k + mutation 2k).
- `cargo test -p markdown-editor --lib` — 431 pass, 1 ignored.
- `cargo check/clippy -p markdown-editor -p bezel-markdown
  --all-targets` — clean (clippy targeted, not the workspace gate).
- No screenshot: architecture-only change, no visual surface altered
  (tab element keys now use the note id instead of its index, which
  is invisible). Coordinator may still want one shot after merge
  with the other Wave 7 branches.
