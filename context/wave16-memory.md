# Wave 16 — memory optimisation (worker B)

Branch `muse/wave16-memory` off dev `03f6613`. Baseline (given):
release laptop, L1 2,032 notes — idle RSS 112–117 MiB, shot 154 MiB,
graph 182 MiB; VM debug idle 212–238 MiB.

Scope honoured: no `Cargo.toml` profile, `.github`,
`context/wave16-bundle.md`, `app/src/app/paint.rs` or `graph_view.rs`
changes. Four commits, each a bounded-memory fix with tests.

## What was actually retaining memory

The big retentions were not the vault index bodies (by design,
~vault text size, same trade as Obsidian) but *derived* structures
re-allocating strings per document:

1. **Search BM25 stats**: `HashMap<String, f32>` term map per
   document — every vocabulary word allocated once per document
   containing it (~80 B/(doc,term) with hash-table + allocator
   overhead) — plus postings keyed by cloned term strings, a cloned
   sorted vocabulary, and each rel path retained **four** times
   (stats key, `DocStats::rel_path`, `slots`, `slot_of` key).
2. **Semantic (TF-IDF) index**: retained a second full copy of
   every note body plus the same per-document `HashMap<String,f32>`
   vectors. Built lazily on first AI-panel use, then kept.
3. **Dataview pages**: cloned every note body in the vault on each
   query build (transient whole-vault copy).
4. **Count-capped raster caches**: 32 PDF embed rasters (~3 MiB
   each at 720 px wide ⇒ ~94 MiB worst), 32 excalidraw previews
   (~4 MiB each), 64 transcluded `Doc`s, 64 mermaid diagrams
   (several MiB of raster each). Entry-count caps hid byte size.
5. **Undo**: 100 snapshots × `Vec<SharedBlock>`; over a
   10,000-block note that is ~8 MiB of `Arc` pointers + anchors.

## Fixes (commits)

| # | Fix | Bound after |
|---|---|---|
| 1 | Search terms interned to `u32` ids, one shared vocabulary (`Arc<str>` + id map), docs as `Vec` parallel to sorted `Box<str>` slots (binary-search lookup, no `slot_of` map), postings `Vec<Vec<(u32,f32)>>`, stale-vocab compaction after mass deletes, persisted index v2 stores vocab once (cache-only; v1 file re-tokenises once), persisted-load size guard 256 MiB | ~16 B/(doc,term) all-in vs ~80+16 B before; rel path once |
| 2 | New `byte_cache::ByteCache` LRU bounded by bytes: PDF embeds 16 MiB, excalidraw previews 16 MiB, transclusions 4 MiB of source; mermaid completed-drawing cache evicts by estimated raster bytes under 64 MiB (64-count cap kept) | hard byte ceilings; oversized entries shown, not retained |
| 3 | `IndexedNote.body: Arc<str>` shared by semantic index + dataview pages (no body copies); semantic stems interned to `(u32,f32)` vectors; vault-index Vecs `shrink_to_fit` after parse, entry map after build | bodies retained once; semantic vectors 8 B/(doc,stem) |
| 4 | Undo snapshots weight-capped: total retained block refs ≤ 262,144 (~2 MiB pointers), oldest dropped, newest always kept | normal notes keep 100 steps; huge notes keep fewer |

`retained_bytes()` yardsticks added to `SearchEngine`,
`SemanticIndex` and `VaultIndex` so future regressions are
measurable in tests/diagnostics instead of guessed from RSS.

## Estimated retained bytes (before → after)

Assumptions, stated so they can be challenged: mean body
1.5 KiB; ~64 distinct indexed terms/doc (derived from the L1
persisted index: 1.87 MiB JSON v1 ≈ 130k (doc,term) pairs at
2,032 notes); vocabulary 8k/25k/60k terms at 233/2,032/10k notes.
Estimates, not measurements — `retained_bytes()` is the tool to
replace them with numbers on a real vault.

| Structure | 233 notes | 2,032 notes | 10k notes | When retained |
|---|---|---|---|---|
| Search engine | ~2.0 → ~0.7 MiB | ~16 → ~4 MiB | ~55 → ~13 MiB | after first search |
| Semantic index | ~1.5 → ~0.4 MiB | ~11 → ~2 MiB | ~55 → ~6 MiB | after first AI-panel use |
| Dataview page build (transient) | 0.35 → ~0 MiB | ~3 → ~0 MiB | ~15 → ~0 MiB | per query build |
| Vault index bodies+metadata | ~0.6 MiB | ~5 MiB | ~25 MiB | always (by design; shrink slack only) |
| PDF embed cache (worst) | 94 → 16 MiB | same | same | after viewing PDF embeds |
| Excalidraw previews (worst) | ~128 → 16 MiB | same | same | after viewing drawings |
| Transclusion cache (worst) | tens → 4 MiB src | same | same | after embeds paint |
| Mermaid diagrams (worst) | hundreds → 64 MiB est | same | same | after diagrams paint |
| Undo, 10k-block note | 8 → 2 MiB ptrs | same | same | while editing |

## Honest floor / what this does not fix

- Search and semantic indexes build **lazily**, so cold idle RSS
  (112–117 MiB) barely moves from fixes 1/3; the win is
  retained-after-use and every subsequent idle minute, plus
  shot/graph sessions that search. The vault-index shrink is a
  small always-on win.
- Remaining idle mass is most plausibly GPUI/window/font/GPU
  buffers, binary mappings, the vault index and note metadata.
  Getting to "tens of MiB" needs a heap profile (heaptrack /
  massif / dhat) on the laptop release build, not more guessing;
  that is the recommended next step, with `retained_bytes()`
  covering the structures above.
- **Allocator**: no mimalloc/jemalloc in tree. Not added: without
  an A/B RSS measurement it is +binary size and a new dependency
  for an unproven win (glibc arenas may or may not dominate).
  Measure first (leak_check A/B), then decide. `malloc_trim`
  after index build is the cheaper experiment in the same vein.
- Audited, left as-is: terminal scrollback 10,000 lines
  (worst ~29 MiB/terminal at 120 cols — user-visible behaviour,
  change only with a settings decision); plugin JS heap already
  capped 32 MiB/plugin; recovery snapshots are disk-bounded
  (50/note, 8 MiB); `disk_hashes` ~0.2 MiB at 2,032 notes; nav
  history capped at 200 ids; closed-tab state dropped in
  `tab_state`; icon cache holds `&'static` slices.
- Dataview/tasks/plugin-fence result caches (16/…/32 entries) can
  still hold vault-sized row sets; byte-capping them via
  `ByteCache` is a small follow-up, not done here to keep this
  wave integrable.

## Verification

Targeted tests (VM, flock-serialised, `-j2`): search (incl. new
interning bound + stale-vocab compaction tests), semantic,
byte_cache eviction, vault_index, dataview, embeds, pdf_viewer,
excalidraw, ui history weight cap, editor history. Results in the
worker report; full gate is the coordinator's.
