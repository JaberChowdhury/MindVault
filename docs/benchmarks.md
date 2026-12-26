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
- **Footprint record (Wave 15)**: `script/stress.py footprint
  --level L2 --profile release --label laptop --vk-icd system`
  measures shipped binary sizes (GUI/CLI/MCP, +gzip download proxy),
  cold CLI start (min/median), 10k open/search/graph, and parked
  idle RSS/CPU, and writes `footprint.json`/`footprint.md` labelled
  with host, profile, renderer, rev and load. `--profile` is searched
  first and a release run *fails* if the shipped binaries found are
  not release-profile (before Wave 15, debug always won the search,
  so a "release" run could silently measure debug). Debug/lavapipe/
  contended runs carry explicit warnings in the output.
- **Obsidian comparison**: only under
  [the comparison protocol](obsidian-comparison.md) — same vault
  copy, same machine/session, release vs release, ≥5 reps.
  `script/stress.py compare` tabulates a MindVault `footprint.json`
  against a hand-filled Obsidian record and banners mismatched
  vault/host or non-release runs NOT PUBLISHABLE.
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
- **Shot wall** = headless GUI (lavapipe software Vulkan unless
  `--vk-icd system`) including a 1.5 s settle; wall-minus-settle is
  reported separately and is an upper bound on
  startup-to-settled-frame, not a first-frame time. Its peak RSS is
  the measured profile + renderer, labelled as such.
- **Idle RSS** in the harness is the `leak_check` soak end (40
  notes, after open/edit/search/graph cycles, ≈ just before the 5 s
  parked CPU window) — a regression guard, not the 60 s parked
  real-desktop idle the comparison protocol defines.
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

### Wave 15 footprint prep — VM, **debug** build, lavapipe, contended

`script/stress.py footprint --level L2 --quick --profile debug
--label VM` at `f93065d` (binaries rebuilt that run), load average
6.10 on 4 vCPUs at start (sibling workers; 2.83 at end). All L2
budgets pass. This run exists to prove the new footprint record and
keep the regression guard current — it is **not** a release
footprint: a fat-LTO release build was deliberately not run on the
shared VM (it would monopolise the build lock), and no Obsidian
comparison is claimed. The release/laptop run under
[the comparison protocol](obsidian-comparison.md) is still pending,
so both roadmap items stay open.

| surface (10,036 notes unless stated) | VM debug, lavapipe |
|---|---|
| cold CLI start (`--version` min/median) | 0.006 / 0.007 s |
| vault scan+index (`stats` median) | 1.457 s |
| cold CLI search p50/p95 | 6.286 / 10.415 s |
| GUI shot main wall (minus 1.5 s settle) / peak RSS | 23.366 (21.866) s / 435.1 MiB |
| GUI shot graph wall (minus settle) / peak RSS | 43.1 (41.6) s / 530.8 MiB |
| parked idle CPU (5 s) / soak RSS start/peak/end (40 notes) | 0.00% of one core / 229.0 / 237.7 / 237.7 MiB, GROWING |
| shipped binaries GUI/CLI/MCP (debug, total) | 437.1 / 140.3 / 72.6 MiB (649.9 MiB) |
| same, gzip (download-size proxy) | 91.0 / 30.1 / 13.9 MiB (135.0 MiB) |
| persisted search index | 10.0 MiB |
| leak close-all slope (3 rounds) | +0.1 MiB |

Reading it honestly: times are ~2× the Wave 13 L2 run (search p95
10.4 vs 5.1 s) under higher load — contention, not a proven
regression. RSS is the number contention should not inflate, and it
is up vs Wave 13 (shot main 435 vs 400 MiB, graph 531 vs 495 MiB,
idle soak end 237.7 vs ~226 MiB, verdict GROWING again with
peak == end and a flat close-all slope). That may be binary growth
(CLI 140.3 vs 137.6 MiB), lavapipe variance, or real memory growth;
a quiet-machine release run is needed to tell, and until then this
is flagged, not explained away. Idle remains hundreds of MiB in
the measured profile — see `context/footprint.md`.

### Laptop — 2026-12-26, MindVault v0.0.8 vs Obsidian 1.16.2

First laptop release run. Hardware: CachyOS (kernel
7.4.0-3-cachyos), Intel i5-1240P (12C/16T), 15 GiB RAM, no swap,
Intel Iris Xe (ADL GT2), GNOME/Wayland. Load average stayed
0.05–0.9 during measurement (the owner's browser and MindVault
were running; nothing was closed). MindVault is the installed
v0.0.8 release (`~/.local/lib/mindvault`, GUI/CLI/MCP
107.0/17.3/56.5 MiB, 180.7 MiB total, 56.9 MiB gzip proxy).
Obsidian 1.16.2 was reinstalled as the official AppImage
(128.5 MiB download, ~299 MiB extracted, sha256
`f864abc0…b8b5`) in `~/.local/opt/obsidian` — portable because
passwordless sudo is not available; the Arch `extra` package is
the same version. Both apps only ever opened synthetic vault
copies under a synthetic `$HOME`; the owner's vaults/configs
were not touched, and MindVault remains the default markdown
handler.

Vaults are seeded synthetic notes (~3.1 KiB/note, 3 wikilinks and
2 tags each): 238 notes / 0.71 MiB (owner-sized), 1,000 / 3.0 MiB,
10,000 / 30.0 MiB. Medians of 3 reps unless stated; OS page cache
was warm (caches were not purged for either app).

**MindVault CLI (installed release, cold process per invocation)**

| surface | 238 notes | 1,000 | 10,000 |
|---|---|---|---|
| `stats` scan+index, cold (no persisted index) | 12 ms | 31 ms | 296 ms |
| `stats`, warm | 13 ms | 31 ms | 297 ms |
| `list` / `tags` / `backlinks` | 7 / 8 / 8 ms | 21 / 20 / 23 ms | 200 / 173 / 178 ms |
| cold search p50 (common/rare/tag/phrase) | 10 ms | 28 ms | 253 ms |
| cold search p95 | 23 ms | 87 ms | 887 ms |
| persisted search index | 0.13 MiB | 0.53 MiB | 5.3 MiB |

Cold search here is process start + vault scan + index + BM25
query every time — the in-app warm query is necessarily faster
than these numbers, and was not separately measured. The 10k
p95 is one first-ever search building the persisted index
(887 ms); steady-state 10k searches were 246–278 ms. Process
start alone: CLI `--version` 1.4 ms median (n=10), GUI
`--version` 3.7 ms (n=5). Export of a 361 KiB note (400
sections, tables, code fences): PDF 170 ms median (251 KiB out),
HTML 13 ms.

**MindVault GUI, headless `shot` (release build of `cd16ba0`,
real Intel Vulkan; wall includes PNG encode, so it bounds
startup-to-settled-frame rather than equalling first frame)**

| shot | 238 | 1,000 | 10,000 |
|---|---|---|---|
| main wall / peak RSS | 1.00 s / 158 MiB | 0.96 s / 146 MiB | 1.19 s / 200 MiB |
| graph wall / peak RSS | 1.24 s / 164 MiB | 2.70 s / 179 MiB | 3.24 s / 237 MiB |
| search-panel wall / peak RSS | 1.04 s / 158 MiB | 1.02 s / 146 MiB | — |

**Real-GUI launch + idle, both apps, same vault copies.**
Launch is time to CPU-quiet (<0.15 core for 2 s) — a proxy for
interactive+indexed with a ~1.5 s method floor, so small-vault
values at the floor mean "≤1.5 s", not an exact start time.
Memory is PSS summed over the process tree. MindVault ran on
the real Wayland display; Obsidian ran
`--ozone-platform=headless --disable-gpu` so no window disturbed
the owner's session (this favours Obsidian's memory number, if
anything). Fresh = first launch on a fresh copy/profile (index
creation included); reuse = relaunch on the indexed copy.
Idle = 60 s parked after settle.

| | MindVault v0.0.8 | Obsidian 1.16.2 |
|---|---|---|
| launch→quiet, 238 fresh / reuse | ≤1.5 s / ≤1.5 s | 1.6 s / 1.6 s |
| launch→quiet, 1k fresh / reuse | ≤1.5 s / — | 2.1 s / 1.6 s |
| launch→quiet, 10k fresh / reuse | ≤1.5 s / ≤1.5 s | 6.3–6.8 s / 2.1 s |
| PSS after launch, 238 / 1k / 10k fresh | 94 / 99 / 150 MiB | 331 / 369 / 633 MiB |
| idle PSS (60 s), 238 / 10k | 89 / 145 MiB | 301 / 378 MiB |
| idle CPU (60 s, % of one core), 238 / 10k | 0.28 / 0.28 | 0.63 / 1.12 |
| install size | 180.7 MiB (GUI+CLI+MCP) | 128.5 MiB AppImage (~299 MiB extracted) |

Reading it honestly: at owner scale (238 notes) both apps are
at the launch-method floor and the difference is memory —
MindVault idles at ~89 MiB PSS vs Obsidian's ~301 MiB. At 10k
notes the gap widens on every axis measured: MindVault launches
to CPU-quiet inside the 1.5 s floor even on a fresh copy and
idles at 145 MiB; Obsidian's fresh 10k launch took 6.3–6.8 s
(indexing) at 626–641 MiB PSS, settling to 378 MiB idle. Idle
CPU is small for both, MindVault's about half of Obsidian's.

**Not measured / protocol deviations** (see
[the comparison protocol](obsidian-comparison.md) — this run
does not fully satisfy it, so treat the table above as a laptop
record, not a publishable protocol comparison): reps are 2–3,
not ≥5; Obsidian was headless/GPU-disabled while MindVault used
the real display; Obsidian is the AppImage, not the pacman
package; typing latency/FPS and graph FPS were not measured for
either app (no UI automation; MindVault editor unit timings
from `editor_perf` release: parse 1.18 MB note 5.7 ms, 5.94 MB
32 ms, per-frame block hash 0.35/1.66 ms, 200-line fence
highlight 1.5 ms); Obsidian in-app search/graph were not
measured — seeding its workspace with graph/search leaves
headlessly was rewritten to a markdown leaf, so those launches
were indistinguishable from main and are not reported as graph
or search numbers; MindVault warm in-app search was not
measured (cold-CLI numbers above bound it). The `leak_check`
release example failed to build on the laptop (rustc SIGKILL,
OOM during parallel fat-LTO of three examples; `shot` and
`editor_perf` built fine) — idle above is the real GUI instead,
which is the better surface anyway.

### Laptop — 2026-12-26 evening, strengthened protocol (publishable run)

Re-run of the laptop comparison above with the protocol gaps closed as far
as automation allows. Same hardware (CachyOS kernel 7.4.0-3-cachyos,
i5-1240P 12C/16T, 15 GiB RAM no swap, Iris Xe, GNOME/Wayland), load
0.1–0.7 at start. MindVault = installed v0.0.8 release; Obsidian 1.16.2
official AppImage extracted once (299 MiB) and run from the extraction, so
launch does not include AppImage extraction. Seeded synthetic vaults
(~3.1 KiB/note, 3 wikilinks, 2 tags): 238 / 1,000 / 10,000 notes. **Every
rep**: fresh vault copy + fresh profile (`$HOME`), default settings, no
community plugins in either app, app order alternated per rep, **5 reps**
per app/size, medians reported. OS page cache warm (not purged for either
app). MindVault ran on the real Wayland display; Obsidian ran
`--ozone-platform=headless --disable-gpu`, which favours Obsidian's memory
if anything. The owner's own MindVault instance was running throughout
(PSS splits shared pages, so MindVault's PSS is if anything understated).

Launch = seconds from process start until process-tree CPU stayed below
0.15 of one core for a sustained 2 s window; the table reports the
**start** of that quiet window (raw harness values are +2.0 s). It is a
proxy for interactive + indexed, not a first-frame time. Memory = PSS
summed over the process tree at CPU-quiet. Idle = 60 s parked immediately
after CPU-quiet, reps 1–2 (median of 2; see deviations).

| | MindVault v0.0.8 | Obsidian 1.16.2 |
|---|---|---|
| launch→quiet, 238 notes (median of 5) | **1.1 s** | 1.8 s |
| launch→quiet, 1,000 | **1.3 s** | 2.6 s |
| launch→quiet, 10,000 | **1.6 s** | 7.2 s |
| PSS after launch, 238 / 1k / 10k | **86 / 90 / 141 MiB** | 331 / 366 / 610 MiB |
| idle PSS 60 s, 238 / 1k / 10k | **81 / 84 / 143 MiB** | 305 / 321 / 440 MiB |
| idle CPU 60 s (% of one core), 238 / 1k / 10k | 0.23 / 0.33 / 0.82 | 0.40 / 0.49 / 1.23 |

That is **3.9–4.3× less memory after launch** and 3.1–3.8× less idle, in
this test, on this machine. Raw reps (launch→quiet raw harness seconds,
i.e. quiet-start + 2.0; PSS MiB):

- MindVault 238: launch 3.6, 3.05, 3.04, 3.04, 3.56; PSS 73.2, 88.2, 85.8, 86.2, 86.1
- Obsidian 238: launch 3.82, 3.8, 4.09, 3.81, 4.09; PSS 332.1, 339.7, 328.9, 331.3, 329.6
- MindVault 1k: launch 3.56, 3.57, 3.3, 3.29, 3.3; PSS 76.5, 90.4, 89.9, 89.9, 90.6
- Obsidian 1k: launch 4.59, 4.32, 4.86, 4.6, 4.85; PSS 371.3, 365.8, 363.1, 365.4, 366.5
- MindVault 10k: launch 3.55, 3.56, 3.55, 3.55, 3.55; PSS 127.3, 140.8, 141.4, 140.8, 140.9
- Obsidian 10k: launch 7.69, 8.7, 9.21, 9.51, 9.23; PSS 663.8, 609.2, 609.9, 610.9, 606.0

MindVault CLI on the same vault copies (cold process per invocation,
median of 5; first rep builds the persisted index): `stats` scan+index
16 / 32 / 315 ms at 238 / 1k / 10k; cold search (common term) 16 / 32 /
315 ms; `tags` 8 / 32 / 165 ms. Cold-CLI search includes process start +
scan + index + query every time; in-app warm search is necessarily
faster and was not separately measured.

**Deviations / not measured, stated plainly:** idle is median of 2 reps,
not 5. MindVault 10k idle rep 1 exited cleanly (code 0) during the idle
window — cause not identified, no crash log — so its idle row uses rep 2
plus a re-run (140.8 MiB / 0.82% and 145.9 MiB; the re-run's first-minute
idle CPU was 5.32% of one core, i.e. 10k first-minute idle CPU is noisy,
likely background indexing, and the 0.82% table value should be read as
best-case; a follow-up 120 s parked run at 10k measured MindVault
0.46% CPU / 140.6 MiB vs Obsidian 0.78% / 437.6 MiB, n=1 each). Obsidian headless/GPU-disabled vs MindVault on the real
display (favours Obsidian). Typing latency/FPS and graph FPS not measured
for either app (no reliable UI automation). Obsidian in-app search/graph
not measured. One machine, synthetic vaults, warm page cache — your
mileage will vary. The earlier same-day run above is superseded by this
one for launch/memory; its CLI/export/headless-shot surfaces still stand.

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
- **Footprint**: shipped binary sizes (GUI/CLI/MCP + gzip proxy),
  persisted search-index size, peak RSS and idle RSS/CPU per level
  are reported by the harness (`footprint` command/step), with
  host/profile/renderer labels and honesty warnings.
