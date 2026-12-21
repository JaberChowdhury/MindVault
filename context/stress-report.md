# Stress harness + first numbers (Wave 6.5, harness worker)

Harness: `script/stress.py` (python3 stdlib only).

    script/stress.py gen    --level L0..L4 [--force] [--git] [--verify]
    script/stress.py run    --level L0..L4 [--quick] [--out DIR]
                            [--shots DIR] [--no-shot] [--no-leak]
                            [--bin-dir DIR]
    script/stress.py report --out DIR   # combine L*.json -> report.md

Seeded/deterministic vaults (same seed -> same content hash, verified
for L0), cached under `/tmp/mv-stress/<level>/vault` with
`manifest.json` (counts/bytes/sha256) beside it; cache hits are
verified by file count + bytes (`--verify` rehashes). Levels:

- **L0** 100 notes, 5 attachments, 5 tabs.
- **L1** 2k notes, 200 attachments, daily+templates, 20 tabs.
- **L2** 10k notes (5k with Bases properties + `Library.base`), 1MB
  note, 100x20 table, 500-wikilink hub, canvas 500 cards, kanban
  1k cards, 60 tabs.
- **L3** 50k notes, 5MB/50k-line note, 20-deep nesting, 100 tabs,
  optional `--git` repo.
- **L4** hostile: corrupt frontmatter + corrupt `.mindvault/state.json`,
  read-only file/dir, symlink loop + linked note, 256MiB sparse binary,
  unicode/RTL/emoji names, invalid UTF-8, BOM/CRLF, empty, 200k-char
  line, 180-char filename.

Runner (watchdog timeout per step; hang = killed + FAIL): CLI
`stats` (= scan+index; every CLI invocation rebuilds the index),
`list`, `tags`, `backlinks`, search (common/rare/tag/phrase, repeated
cold invocations, p50/p95; query-only estimate = median search −
median stats, since cold CLI includes process start + index build
unlike in-app search), headless `shot` wall + peak RSS (VmHWM from
`/proc`, no `/usr/bin/time` on the VM; lavapipe, `SHOT_TABS` per
level, stats overlay on; search/graph/canvas/kanban/base variants at
higher levels), `leak_check` close-all RSS slope, and a vault
content-hash data-loss check (excluding `.mindvault/`) around the
whole run. Output JSON + markdown table per level, budgets pass/fail,
exit 1 on any failure. CI: `stress-smoke` job runs L0 gen + CLI-only
run (no GUI shot in CI: lavapipe/fonts on hosted runners are
slow/flaky; CLI covers index/search regressions deterministically).

## First run (VM, dev build, 2026-12-21; other workers contending)

Numbers below are from `run --quick`; shot wall includes 1.5s settle
and dev-binary startup under load, so treat wall as an upper bound.
Peak RSS is the dev build + lavapipe, not a release figure.

CLI-only quick runs (all PASS except L2 search budget):

| level | notes | gen | index (stats median) | cold search p50/p95 | engine+query est | CLI RSS |
|---|---|---|---|---|---|---|
| L0 | 100 | 0.08s | 0.09s | 0.19s / 0.26s | 103ms | ~12-14 MiB |
| L1 | 2,032 | 0.6s | 1.20s | 3.08s / 3.30s | 1,881ms | ~18-39 MiB |
| L2 | 10,036 | 5.5s | 5.72s | 16.7s / 18.1s ❌ (>15s budget) | 10,970ms | ~39-144 MiB |
| L4 | 71 hostile | 0.09s | 0.10s | 0.22s / 0.47s | 117ms | ~13-14 MiB |

Indexed notes == generated at every level; vault hash unchanged by
every run (zero data loss). L4 hostile fixtures (corrupt state,
symlink loop, read-only, invalid UTF-8, 256MiB sparse) neither hang
nor crash the CLI.

Finding for the index/search worker: cold CLI search is dominated by
BM25 engine build (tokenising every body per invocation; ~11s of the
~17s at L2, ~1.9s of ~3.1s at L1, dev build under load). The CLI
never writes the persisted `.mindvault/search-index.json`, so a
vault the app has never opened pays full engine build on every CLI
search. In-app warm search is a different (unmeasured here) number.

GUI shot + leak (`run --quick`, wall incl. 1.5s settle + dev startup
under contention, so wall is an upper bound; RSS is the signal):

| level | shot main | shot search | leak close-all slope |
|---|---|---|---|
| L0 (5 tabs) | 17.0s, peak RSS 343 MiB | — | +0.1 MiB (204.4->204.5) |
| L1 (20 tabs) | 22.7s, 346 MiB ✅ (<400 budget) | 23.7s, 369 MiB | +0.1 MiB |
| L2 (60 tabs) | 24.5s, 381 MiB | 45.9s, 501 MiB | -2.8 MiB |

Screenshots: `~/workspace/your_files/wave6-5-shots/` (l0-main,
l1-main/search, l2-main/search; L2 search shows 104 ranked results,
overlay MEM 403 MB). Note: `SHOT_TABS` seeds in-memory "Overflow
probe" notes, so the active tab is a probe, not a vault note;
explorer/search/index are the real vault. L2 canvas/kanban/base/
graph shots run in non-quick mode (not yet captured).

Harness bug found+fixed during first L1 run: `list`/`backlinks
--json` output >64KiB deadlocked against an undrained pipe (watchdog
killed at 60s); runner now redirects to temp files.

## Known gaps / for other workers

- In-app search/keystroke/scroll latency is not measurable headless;
  only the cold-CLI proxy + derived query-only estimate. Keystroke
  <16ms and scroll fps budgets need a compositor or an in-app bench.
- L5 soak (2h) not in this harness; `leak_check` slope is the mini
  version. Full soak belongs to the memory/leak worker.
- L3 index truncation: `MAX_INDEXED_NOTES = 20_000` silently caps a
  50k vault (scenario audit already flagged the missing notice); the
  harness reports generated-vs-indexed instead of failing, fix crew
  owns the cap/notice decision.
- L4 generation exists; hostile *behaviour* assertions (kill-9,
  disk-full, watcher storm, read-only save) are the data-safety
  worker's — the harness only proves gen + CLI/shot don't hang and
  don't mutate the vault.
- Release-build and laptop numbers still to collect (plan asks for
  both); budgets in `script/stress.py` are initial, tune from these.

## Wave 6.5 final integration (2026-12-21, VM dev build unless labelled)

All six workers merged into `muse/wave-6-5`: harness, hostile (L4),
diff/git, editor/render, memory/leak, index/search/graph.

Final harness re-run on merged code (VM, 4 vCPU, debug; laptop was
reachable earlier — merged branch `cargo check` passed there in 54.6s
at load ~1.2→4.4, nice/flock/-j6 — then became unreachable before
laptop stress numbers could be taken; laptop L0–L3 + release search
p95 remain pending sync, NOT claimed):

| level | scan+index median | cold CLI search p50/p95 | verdict |
|---|---|---|---|
| L0 100 | 0.048s | 0.071 / 0.23s | ✅ (shot/leak: lavapipe wiped by VM restart, see below) |
| L1 2,032 | 0.673s | 1.151 / 1.884s | ✅ |
| L2 10,036 | 2.731s (was 5.72s pre-fix) | 6.095 / 11.179s (was 16.7/18.1s, budget 15s) | ✅ cold-CLI budget |
| L4 hostile | — | — | ✅ `script/hostile-checks.py` 9/9 pass, zero data loss |
| L5 soak | 296 cycles/606s (memory worker) | RSS 202→103MiB plateau-down, fd Δ0, idle CPU 0.0–0.2% | ✅ |

Indexed == generated and vault hash unchanged at every level.
Shot/leak steps in the final re-run failed to start ("No usable
headless GPU adapter") because a VM restart wiped lavapipe
(`/usr/share/vulkan/icd.d/` absent); screenshots in
`~/workspace/your_files/wave6-5-shots/` are from the harness/editor/
diff workers' earlier runs on this branch's code. Restore lavapipe
before W11 gate re-run.

Budgets: L1 RSS 346MiB <400 ✅ (harness run); idle CPU ~0 ✅;
zero data loss L4 ✅; graceful caps ✅ (graph/diff/table/editor/
scan/index, all surfaced). Warm in-app search p95 <100ms at L2:
**not verified** — needs release build (VM fat-LTO too slow,
laptop offline at gate time); debug warm term search 68–92ms p50
at 10k suggests plausible, not claimed. Keystroke <16ms: not
measured headless. L3 50k: index/graph/search measured by index
worker (scan cap exact 20k+30k skipped, index 12.3s, graph 1.86s);
full L3 harness run pending laptop.

Verification: lib tests 451 passed (markdown-editor 430 +
bezel-markdown 16 + diff-view 5, 1 ignored scale bench);
`./script/clippy` workspace --all-targets -D warnings clean;
unwrap-ratchet ok (owned 0, vendored 125 ≤ baseline).

Deferred with owners: release/laptop numbers + warm-search budget
(W11 gate), intra-block virtualisation + wikilink candidate cache
(W13), diff expand-context/wrap/prev-next + restore async (W11),
bounded watcher channel + temp-file cleanup (W11), terminal tab cap
(W11), trigram search index (W13).
