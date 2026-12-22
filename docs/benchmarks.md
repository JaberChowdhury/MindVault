# Benchmarks — instant everything, measured

MindVault's speed claims are only worth what the harness can re-run.
Every number below comes from `script/stress.py` over seeded,
deterministic vaults (same seed → same vault), and the budgets are
enforced in CI so they stay true:

- **CI `perf-10k`**: L2 vault (10,036 notes) through the CLI — process
  startup, vault scan+index, cold search p50/p95, tags, backlinks,
  indexed == generated, vault-hash data-loss check.
- **CI `stress-smoke`**: L0 (100 notes), same checks.
- **Locally**: `script/stress.py perf` adds the GUI surfaces CI cannot
  run headless reliably — main/graph shot wall + peak RSS, parked
  idle CPU, footprint — and prints the table below.
- **Visual regression**: `script/visual-regression.py` renders a
  fixed fixture vault per theme/mode (dark/light/glass, palette,
  search) through the same headless `shot` path and diffs against
  committed goldens (`script/visual-regression-goldens/`) with a
  perceptual tolerance (changed-pixel %, mean abs delta, average
  hash) that absorbs lavapipe/font variance across machines. CI:
  `.github/workflows/visual-regression.yml` (PR + manual, diff
  artifacts). Same-machine re-renders are byte-identical
  (6/6 variants, changed 0.0%); dark-vs-light scores 99.7% changed
  and dark-vs-dark-glass fails on mean_abs (4.82 > 3.0 budget), so
  the tolerance still catches theme-level regressions.
- **In-process**: `MV_SCALE_VAULT=<vault> cargo test -p markdown-editor
  --lib scale_bench -- --ignored --nocapture` for warm search,
  incremental sync, graph build/layout timings.

## How to read these numbers

- **Cold CLI search** = process start + vault scan/index + BM25 sync +
  query, per invocation. It is *not* in-app search latency: in the app
  the index is live and a keystroke only runs the query (warm numbers
  from `scale_bench` below).
- **Shot wall** = headless GUI (lavapipe software Vulkan) including a
  1.5 s settle; it is an upper bound on startup-to-first-frame, and
  its peak RSS is the dev build + software renderer unless labelled
  release.
- Every run is labelled with host and profile. VM numbers (shared
  vCPUs, sibling workers) are regression guards, not marketing;
  laptop numbers are the user-facing ones. No Obsidian comparison is
  claimed until it is measured on the same vault/machine — the
  harness vaults are seeded so that comparison can be run honestly.

## Results

<!-- NUMBERS: filled from the Wave 13 gate run; keep host/profile labels. -->

### Wave 13 gate — VM, debug build, contended (load ~3–4, sibling workers)

Seeded vaults, `script/stress.py run/perf --quick`, headless lavapipe.
All budgets pass at L0/L1/L2 (L2 second run shown; a first run at higher load took scan 3.42 s / search p95 11.24 s, still inside budget — contention moves these numbers ~2×). Shot wall includes 1.5 s settle
and 5/20/60 seeded tabs, so it bounds startup rather than equalling it.

| level | notes | startup | scan+index | cold search p50/p95 | shot main RSS | graph shot RSS | leak slope |
|---|---|---|---|---|---|---|---|
| L0 | 100 | 0.024 s | 0.032 s | 0.068 / 0.126 s | 366 MiB | — | +0.1 MiB |
| L1 | 2,032 | 0.012 s | 0.569 s | 1.214 / 2.023 s | 376 MiB | 447 MiB | +0.2 MiB |
| L2 | 10,036 | 0.006 s | 2.124 s | 4.612 / 5.122 s | 400 MiB | 495 MiB | −4.0 MiB |

Wave 11 L1 reference (scan 0.40 s, search p95 1.39 s, RSS 375 MiB):
RSS is unchanged (376 MiB); scan/search are ~40% slower in this run,
which was taken on the shared VM under sibling-worker load in a debug
build — the laptop run below is the like-for-like check, and no
code-path regression was found (warm-search timings match the
Wave 6.5 debug ranges).

In-process warm numbers at 10k notes (`scale_bench`, VM debug,
contended): vault scan 251 ms, index build 3.19 s, cold BM25 sync
2.92 s, unchanged re-sync 124 ms, one-edit incremental sync
171–205 ms, watcher storm (1,000 files) reindex 587 ms, graph build
427 ms (10,050 nodes), graph cap-to-500 39 ms, layout settle
(500 nodes) 2.75 s / 4 steps 24 ms. Warm search p50: rare term
98 ms, phrase 85 ms, common term 476 ms, `path:` 4 ms — debug-build
numbers; the <100 ms warm-search budget is a release-build claim and
is not asserted from these.

Footprint (debug): CLI binary 137.6 MiB, persisted search index
10.0 MiB at 10k notes (1.9 MiB at 2k), CLI RSS 47–57 MiB at 10k,
GUI peak RSS 400 MiB (main) / 495 MiB (graph) at 10k. Parked idle
CPU 0.00% of one core over 5 s (`leak_check` soak tail, 40 notes);
idle RSS ~226 MiB in that harness. Release binary/RSS are smaller —
see the laptop run.

### Wave 14 gate — VM, debug build, heavily contended (load ~6–10, sibling workers)

`script/stress.py run --level L0/L1 --quick --idle`, seeded vaults,
headless lavapipe, binaries built from `a4428bb`. All budgets pass
at L0 and L1. Absolute times are ~2× the Wave 13 run at the same
levels — the VM was running several sibling cargo builds (load
average 5.9–9.9 on 4 vCPUs during L1) — so this run is a budget
gate, not a speed claim; RSS, which contention does not inflate,
matches Wave 13 (shot main 380 vs 376 MiB at L1, graph 451 vs
447 MiB), i.e. no memory regression.

| level | notes | startup | scan+index | cold search p50/p95 | shot main RSS | graph shot RSS | leak slope |
|---|---|---|---|---|---|---|---|
| L0 | 100 | 0.055 s | 0.088 s | 0.110 / 0.371 s | 367 MiB | — | 0.0 MiB |
| L1 | 2,032 | 0.012 s | 1.106 s | 1.998 / 3.582 s | 380 MiB | 451 MiB | +0.1 MiB |

Footprint (debug, VM): CLI binary 139.0 MiB, persisted search
index 0.09 MiB at 100 notes / 1.87 MiB at 2,032 notes, CLI peak
RSS 19–25 MiB (L0) / 25–60 MiB (L1, search), GUI shot peak RSS
367–380 MiB main / 451 MiB graph. Parked idle: **0.00% of one
core** over 5 s in both runs; idle RSS 212–228 MiB in the
`leak_check` soak harness (40 notes, debug build + lavapipe
software renderer). That is hundreds of MiB, not the tens-of-MiB
idle the roadmap wants — see `context/footprint.md` for the
verdict and what would move it. Release-profile numbers were not
measured in this run (fat-LTO release build not run on the
contended VM); no release or Obsidian-comparison claim is made
from debug numbers.

### Laptop

TBD — filled from the laptop run of the same harness; until then no
release or Obsidian-comparison claim is made.

## Why it stays fast

- **Virtualised explorer**: the file tree paints through Bezel
  `ui::list::virtual_list` (gpui `uniform_list`) — only the visible
  row range is built, however many notes the vault has
  (`app/src/app/paint.rs` `files_tree`). Row *data* is memoised behind
  a linear fingerprint; per-paint work is O(notes) hash-set building,
  not O(notes) elements. Tags, bases rows, inspector lists and the
  git panel use the same virtual list; the navigator explorer is
  capped (500 folder rows / 200 note previews) instead.
- **Incremental index**: search statistics are kept per document,
  keyed by content hash and persisted to
  `.mindvault/search-index.json`. A watcher edit re-tokenises exactly
  the changed note; unchanged notes keep their statistics, vanished
  notes are dropped, and persisting the (megabytes at 10k) index is
  debounced. Verified by
  `incremental_sync_retokenises_only_the_changed_note` and the
  `scale_bench` one-edit sync timing.
- **Idle cost**: the performance overlay is mounted only while its
  toggle is on; a parked app should burn ~0% CPU. `stress.py perf`
  samples parked CPU/RSS over a settled window (battery proxy) and
  budgets it at 5% of one core.
- **Footprint**: binary size, persisted search-index size and peak
  RSS per level are reported by the harness (`footprint` step).
