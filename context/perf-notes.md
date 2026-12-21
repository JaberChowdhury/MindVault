# Performance notes (Wave 4)

## Performance overlay

- Bezel `ui::stats` meter (FPS / CPU / GPU / MEM) in a draggable
  `ui::floating` panel (`app/src/perf.rs`), mounted only while the
  developer toggle is on, so it costs no frames when off.
- Toggle: Settings -> General -> Developer -> "Performance overlay",
  or the "Toggle performance overlay" command. Persisted as
  `show_stats` in the global state (`~/.config/mindvault/state.json`),
  written through immediately on toggle, restored at startup.
- Linux MEM: upstream `ui::stats` had no Linux arm (dash); local patch
  in `crates/ui/src/stats.rs` reads `VmRSS` from `/proc/self/status`
  and samples once at construction so the first frame is real.
  GPU still reads a dash on Linux (nothing measures it there).
- Screenshot hook: `SHOT_STATS=1` (shows overlay without flipping the
  persisted toggle) plus `SHOT_SETTLE_MS=900` in the `shot` example.
  Verified headless: FPS 5, CPU 9.1%, GPU -, MEM 160 MB over a 2-note
  vault (dev build).

## Leak check

`cargo run -p markdown-editor --example leak_check -- --notes N --rounds R --kb K`

Seeds a throwaway vault + throwaway HOME (RUSTUP_HOME/CARGO_HOME kept
pointing at the real toolchain homes), mounts the real `NotesApp`
headlessly, and per round opens every note as a tab, draws, closes
every tab, draws, printing RSS (`VmRSS`) plus retained-source bytes,
history length and attachment-target count.

Dev build, 2026-12-21, laptop (i5-1240P):

    40 notes x ~64 KiB, 5 rounds
    round 0 baseline   rss 164.5 MiB  open 1  retained 0 B  history 1   targets 1
    round 1 open-all   rss 182.8 MiB  open 40 retained 0 B  history 40  targets 40
    round 1 close-all  rss 182.9 MiB  open 0  retained 0 B  history 40  targets 0
    rounds 2-5         rss 182.9 MiB flat, open/close identical,
                       history caps at 200, targets return to 0
    round 6 reopen-all rss 182.9 MiB  open 40

    100 notes x ~16 KiB, 4 rounds: baseline 162.6 MiB,
    open-all 178.9 MiB, then flat at 178.9 MiB every round.

Reading: one allocator step when the working set first grows, then
no round-over-round growth. RSS does not shrink on close (allocator
retention), but it does not grow either, and the app-level accounting
(retained source 0 B, targets 0) shows nothing is held.

## Soak mode (Wave 6.5, L5)

`cargo run -p markdown-editor --example leak_check -- --soak-minutes 10 --cycles 100000`
(or `--cycles N` alone; whichever budget hits first ends the run).
Per cycle (`NotesApp::leak_check_cycle`): open a rotating window of
3 notes, toggle-edit the active note through the real document path
(undo step, dirty, save-on-close), run a search through the real
engine, close oldest tabs back to six, and every tenth cycle leave
the global graph open for the draw. Samples RSS, fd count
(`/proc/self/fd`), retained source, undo depth, history, attachment
targets, disk-hash count and snapshot-store size. Ends with a
least-squares RSS slope (warm-up quarter excluded; only growth
fails — shrinking is allocator arena return) against a 256 KiB/min
plateau budget, an fd delta, and a 5 s parked idle-CPU sample.
Exit code is non-zero on non-plateau or fd growth > 8 (CI-gateable).

VM run 2026-12-21 (dev build, lavapipe, other Wave 6.5 workers
compiling concurrently; 40 notes x ~16 KiB):

    baseline rss 197.6 MiB
    296 cycles in 606.6s (0.49 cycles/s under contention)
    rss start 202.2 MiB peak 206.8 MiB end 103.3 MiB
    fds 8 -> 8 (delta +0), retained-source 0 B throughout,
    undo 2, history capped 200, targets = open tabs (6),
    disk-hashes 40 (= notes), snapshots 0 -> 4.6 MiB
    idle cpu 0.20% of one core over 5s parked

RSS stepped *down* in allocator-sized chunks (207 -> 200 -> 120 ->
107 -> 103 MiB) and was flat between steps: no growth trend. The
first verdict code failed this as "growing" (|slope| test); fixed
to fail only on positive slope, with a regression test. Snapshot
store grows ~16 KiB per save until the per-note retention cap
(50/note) binds — bounded, but a 10-minute soak does not reach it;
retention itself is unit-tested in `recovery.rs`.

Headless VM gotchas: needs `VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json`;
linking examples needs `libxkbcommon-x11` (absent on the VM — an
empty stub `.so` on `LIBRARY_PATH` links and runs, nothing calls
into it headless); `/tmp` is a 512 MiB tmpfs that fills up, so set
`TMPDIR` to workspace disk for soak runs.

## Cap audit (Wave 6.5)

Already bounded before this wave: undo 100 steps/document (blocks
Arc-shared, redo only grows by popping undo), snapshots 50/note +
30 days + 8 MiB/file, navigation history 200, closed tabs 20,
attachment queues 256/32, embed extraction cache 64, excalidraw
previews 32, mermaid cache 64, dataview 16 / tasks / plugin-fence
32, plugin log 200 lines + notices 20 + 32 MiB JS heap + call
deadlines, MCP read 2 MiB / write 8 MiB, search index 20k notes +
1 MiB body + PDF text 1 MiB (retained set pruned on sync), terminal
scrollback 10k lines/tab, graph 500 nodes.

Fixed this wave (unbounded growth):
- Watcher own-write registry: removals/renames only pruned when a
  watcher batch arrived; now pruned on record like writes.
- Vault-config last-written-bytes cache: one entry per state file
  ever written, forever; now capped at 16 (clear-all).
- Iconize icon cache: one entry per icon name in vault config;
  now capped at 512 (clear-all).

Known bounded-but-large / gaps: `disk_hashes` grows to one entry
per note touched (bounded by the 20k vault cap, cleared on vault
switch); terminal tabs are user-created with no count cap (10k
scrollback lines each); plugin `written` list is bounded only by
the 1 s call deadline; decoded-image cache is gpui's asset cache
(framework-owned, not audited here); undo steps hold a
`Vec<SharedBlock>` each, so a 50k-block note's 100 steps retain
~40 MiB of block pointers per open editor.

## Top offenders fixed

Memory (grew with distinct notes/editors ever visited):
- Closed notes kept body + frontmatter resident forever. Now evicted
  on tab close when the file is on disk (`evict_closed_source`);
  untitled/missing/conflicted notes keep theirs. `ensure_loaded`
  reads back on reopen; search/backlinks/tags use the vault index.
- Attachment target registry never unregistered editors. All
  `open.remove`/`clear` paths now go through `drop_open`/`clear_open`.
- Navigation history uncapped -> capped at 200.
- Attachment created/failure queues and watcher own-write map
  unbounded -> bounded/pruned on insert.

Per-frame CPU:
- Explorer rows rebuilt twice per frame, quadratic in vault size
  (folder rescans + lowercase-per-comparison sorts). Unfiltered rows
  memoized behind a linear, allocation-free fingerprint.
- Tags pane cloned every note tag list and re-aggregated per frame.
  Memoized on index revision + note identity + live-buffer hashes.
- Status bar cloned the whole document and scanned it twice per
  frame for word/char counts. Cached by (note, document revision).
- Tag extraction allocated a `String` per line; now borrows `&str`.
- Graph labels cloned into a new `SharedString` per paint; the
  `SharedString` is built once in the paint node.

Correctness found on the way:
- `install_theme` persisted state during construction/restore,
  writing not-yet-restored defaults over the global state file.
  Split into `install_theme_inner` (no persist) for construction and
  restore; only user picks write through.

## Build gotcha

Shared `CARGO_TARGET_DIR` across worktrees can silently reuse a stale
rlib from another worktree (fingerprint mtime): the first overlay
screenshot showed MEM as a dash because `bezel-ui` was reused from a
worktree without the Linux `VmRSS` arm. `touch` the patched file (or
check `strings <bin> | grep VmRSS`) when a change seems missing.

## Not done / gaps

- No release-build or real-compositor numbers; all figures are the
  dev profile, headless. Baseline RSS ~163 MiB is mostly the dev
  binary + fonts/GPU-less renderer, not vault data.
- Filtered explorer rows (search typing) are not cached.
- RSS plateaus rather than shrinking after close-all; if that ever
  matters, allocator trimming (malloc_trim) is the lever, not app code.
