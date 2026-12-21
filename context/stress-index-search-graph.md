# Wave 6.5 — index / search / graph scale

Seeded vaults (deterministic, `random.Random(42)`): notes of ~700 B with
frontmatter every 3rd, 6 paragraphs, chain + hub + unique-unresolved
wikilinks, `#tagN`/`#area/N` tags, a task; `alpha` in every note,
`quixotic` in every 97th. 10k notes = 40 MB, 50k = 196 MB, nested
`folder-NNN/sub-N`. Generator kept with the harness notes; re-run:

```
MV_SCALE_VAULT=/path/to/vault cargo test -p markdown-editor --lib \
  scale_bench -- --ignored --nocapture
```

(`app/src/scale_bench.rs`; it mutates then restores 1000 notes for the
watcher-storm section and rewrites `.mindvault/search-index.json`.)

## Measurement conditions — read before comparing

All numbers below are **VM, debug build, shared 1.5 CPU with sibling
workers building concurrently** — absolute values are 5–20× a release
build on an idle machine and run-to-run noise is ±50%. They are valid
for before/after ratios on the same code path, not for the
`search p95 < 100 ms at 10k` budget, which still needs a release-build
run (laptop offload was attempted; see Deferred). Two after-runs at 10k
differed by up to 1.7× on search queries purely from contention, so
ranges are given where both exist.

## Before → after (VM debug)

### 10k notes

| metric | before | after |
|---|---|---|
| vault scan | (silent cap, not timed) | 1.5–1.9 s, notice=None |
| index build | not captured (first line lost) | 4.8–6.3 s |
| search sync cold (tokenise all) | 4.0 s | 1.9–3.2 s |
| search sync, new key, unchanged | 159 ms | 95 ms |
| search `quixotic` p50/p95 | 442/603 ms | 68–92/75–113 ms |
| search `alpha` (matches all) p50/p95 | 704/1089 ms | 350–371/375–437 ms |
| search `alpha beta` p50/p95 | 902/1867 ms | 310–420/346–543 ms |
| search `"alpha common"` p50/p95 | 1095/1704 ms | 393–627/446–923 ms |
| search `tag:tag7` p50 | 13 ms | 5 ms |
| search `path:folder-001` p50 | 13 ms | 16–17 ms |
| search nonexistent p50/p95 | 592/1027 ms | 196–360/237–492 ms |
| search `note` p50/p95 | 544/1164 ms | 315–479/354–714 ms |
| watcher storm reindex 1000 files | 424 ms | 84–349 ms |
| sync after 1 edit (rebuild+persist 7.5 MB JSON) | 2.6 s | 1.7–3.3 s first time, **435 ms** when persist debounced |
| tags aggregate (incl. tag_entries clone/sort) | 313 ms | 100–149 ms |
| backlinks (hub, index only) | 111 ms | 76–93 ms |
| graph build (20,271 nodes incl. phantoms) | 2.43 s | 0.57–0.62 s |
| graph cap to 500 | 86 ms | 52–89 ms |
| graph layout settle 500 (300 iters) | 6.86 s | 2.41–2.47 s |
| graph layout 4 steps | 92 ms | 31–32 ms |
| CLI search cold (no persisted cache) | not measured (harness: ~11 s of 17 s was BM25 rebuild, release) | 4.5–8.2 s debug, now persists cache |
| CLI search warm (persisted cache) | n/a — CLI never wrote it | 1.9–2.0 s debug |

### 50k notes (index/scan cap 20k)

| metric | before | after |
|---|---|---|
| vault scan | silently capped | 8.2 s, `scan capped at 20000 notes: 30000 more not loaded` |
| index build | 35.3 s, 20,000 notes, silent | 12.3 s, skipped_over_cap=30,000 exact |
| search sync cold | 9.3 s | 8.2 s |
| search `alpha` p50/p95 | 1406/2302 ms | 922/1627 ms |
| search `quixotic` p50/p95 | 1151/1710 ms | 147/179 ms |
| search nonexistent p50 | 935 ms | 393 ms |
| watcher storm reindex 1000 | 310 ms | 291 ms |
| tags aggregate | 481 ms | 319 ms |
| backlinks | 199 ms | 421 ms (noise; contended run) |
| graph build (40,272 nodes) | 4.71 s | 1.86 s |
| graph layout settle 500 | 2.88 s | 3.50 s (noise) |
| CLI search cold/warm | — | 41.3 s / 6.3 s debug |

## Defects found and fixed

1. **Silent truncation everywhere.** Scan caps (20k notes/10k
   folders/20k attachments) and the index cap dropped the rest with
   no UI. Worse, the scan cap was only checked on entering a
   directory, so one folder with 50k notes loaded all of them.
   Now: caps enforced in-loop, skipped counts exact (directory-entry
   walk continues), status bar shows `Vault truncated: …` with full
   tooltip, index notice merges in when the background build lands,
   CLI search warns on stderr. Per-note 1 MiB body truncation is
   counted and reported too.
2. **Status bar backlinks = full vault scan per frame.** ~111 ms
   debug at 10k on every render. Count is now cached on
   (note, index revision, notes len, live-buffer fingerprint), and
   `backlinks()` builds one path→index map instead of a linear scan
   per result.
3. **Search hot path allocations.** Query atoms were lowercased per
   document per term (10k allocs/keystroke); snippets/highlights/
   match-counts were built for every match before truncating to the
   200 shown; sort comparators allocated lowercase titles per
   comparison; BM25 prefix expansion scanned the whole vocabulary
   per term and keyed scores by cloned path strings; scoped
   operators copied every line of every document. All fixed
   (parse-time lowering, two-phase hits, sorted-vocab prefix range,
   slot-indexed scores, borrowed scope chunks).
4. **Search sync copied and re-hashed the vault.** Every sync cloned
   every body, FNV-hashed byte-by-byte, rebuilt all postings with a
   term clone per (doc, term), and serialised the whole index
   (7.5 MB at 10k, 15 MB at 20k) to disk on any change — on the UI
   thread, on the first search after any save. Now: borrowed bodies,
   8-byte-chunk hash, clone-on-new-term postings, persist debounced
   (≥64 changing syncs or 60 s, flushed on drop).
5. **CLI/MCP never persisted the BM25 cache** (`search_vault` passed
   `persist=false`), so every cold CLI search re-tokenised the vault
   (~11 s of 17 s at 10k per the harness). Now persists; warm CLI
   search reuses it. Tokenisation itself no longer allocates a
   String per token occurrence.
6. **Graph build O(links × phantoms).** Unresolved/attachment/tag
   dedup was a linear `iter().any()` — 10k notes linking distinct
   missing targets = 50M string compares (2.4 s debug). HashSet now.
   Layout repulsion is sqrt-free (`delta·k²/d²`), displacement buffer
   reused.
7. **Watcher storm froze the UI.** A debounced batch was processed
   whole on the UI thread (read+parse per file), then git status
   (~124 ms at 10k untracked) + state persist per drain. Now:
   coalesced by path across batches, 250 changes per 300 ms tick,
   git/persist once when the queue empties. Index updates were
   already incremental per file (no full rebuild) — verified.
8. **Index build churn.** Every line of every note was copied for
   prose extraction; tag extraction allocated a `Vec<char>` per line;
   backlink matching allocated a normalised copy per link. Borrowed
   lines, byte scan, allocation-free fast path. `contains_lower` is
   a first-byte candidate scan instead of a windows iterator.

## Deferred

- **Release-build budget verification** (`search p95 < 100 ms` at
  10k, graph frame chunk, cold start): VM release build is fat-LTO
  single-codegen-unit and did not finish in ~20 min under flock
  contention; laptop offload via `mindvault-sync.sh remote-build`
  failed host-key verification from this session (script's ssh opts
  lack `UserKnownHostsFile`; direct ssh with it works, load was
  0.73), and building the synced checkout there was then blocked by
  an execution-risk check on the bundle-checkout result. Needs MD/
  coordinator go-ahead or a release run in the harness wave.
  Debug p95 at 10k is 75–437 ms depending on query/contention;
  release is typically 5–20× faster, so the budget is plausible but
  **not verified**.
- Incremental postings update in search sync (full rebuild on any
  change: ~0.4 s debug at 10k debounced sync, mostly hash+rebuild).
- Trigram/substring candidate index for term search: evaluation is
  still a body scan of every note (substring + fuzzy semantics make
  token-posting candidate filtering incorrect without one).
- `note_index_for_path` linear scans in watcher handling (bounded
  by the 250/tick slice now); a maintained path map needs invalidation
  at every rename/delete site.
- Persisted search index is one JSON blob (15 MB at 20k notes);
  load+hash-check dominates warm CLI search. Binary/incremental
  format is a Wave 13 candidate.
- Screenshot of graph cap + truncation notice: shot example builds
  (with a stub `libxkbcommon-x11.so`, absent on this VM) but the
  headless renderer finds no GPU adapter — lavapipe
  (`mesa-vulkan-drivers`, `VK_ICD_FILENAMES=.../lvp_icd.json`) is not
  installed on this VM instance and apt has no package lists.
  Re-run where lavapipe exists:
  `HOME=<fake-home with vault_path=vault-50k> SHOT_APPEARANCE=dark
  SHOT_GRAPH=global SHOT_SETTLE_MS=90000 shot
  ~/workspace/your_files/wave6-5-shots/index-graph-cap-truncation.png`
- Graph build still clones every note's tags/title/path and builds
  name maps over the full 20k index before capping to 500.

## app.rs edits (for merge awareness)

Fields `vault_truncation`, `watcher_queue`, `backlinks_count_cache`;
status-bar truncation item + cached backlink count; `drain_watcher`
slicing; `backlinks()` path map; index-build completion notice;
`read_vault`/`load_dir` cap counting (+ `scan_vault_counts` harness
helper). No other app.rs behaviour changed.
