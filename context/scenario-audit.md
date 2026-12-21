# Scenario stress audit (Wave 6 extra worker, 2026-12-21)

Seeded vaults generated in `/tmp/mv-scen` (script not committed; fixtures
are reproducible from the descriptions below). Screenshots + per-shot
wall/RSS logs: `~/workspace/your_files/wave6-shots/scenarios/`
(headless `examples/shot`, lavapipe, 1920×1120 unless stated; wall time
includes process start + `SHOT_SETTLE_MS`, RSS is peak via
`/usr/bin/time -v`). New shot hooks added for this audit:
`SHOT_HISTORY`, `SHOT_SEARCH=<q>`, `SHOT_TAGS`, `SHOT_SETTINGS`,
`SHOT_W`/`SHOT_H`.

Verdicts: ✅ ok · ⚠️ degraded · ❌ broken (fixed = fixed in this branch).

## Diff / history (priority)

| Scenario | Verdict | Evidence / notes |
|---|---|---|
| Huge diff, 10k lines rewritten, split | ❌→fixed | One change block became ONE `SplitBlock` display row, so the renderer's 1500-row cap never fired: 20k painted divs. Parse now caps stored lines at 6000 (counts stay exact, truncation notice appended), split blocks chunk at 200 paired rows, renderer budgets 1500 painted *lines*. `diff-huge-split.png` |
| Huge diff, unified | ⚠️→fixed | Row cap worked but parse stored all 20k rows and `git show` output was unbounded. Now 4 MiB cap in `git.rs` + parse cap. `diff-huge-unified.png` |
| Binary file change | ❌→fixed | `Binary files … differ` was skipped by the parser → blank pane. Now a "Binary file changed" notice. `diff-binary.png` |
| Renamed file | ❌→fixed | `git show <c> -- new.md` defeats rename detection and showed the file as brand-new (whole body "added"). `show_commit_diff` now checks `diff-tree -M` and re-runs with both pathspecs; parser emits `Renamed: old → new`. `diff-newname.png` |
| Deleted file (in history) | ⚠️→fixed | Diff painted but nothing said "deleted". Parser now notices `deleted file mode` (unit-tested; latest-commit shot is the recreate, `diff-phoenix.png`). |
| Long lines, no wrap | ⚠️ | Cells are `nowrap + ellipsis`: the tail of a 4.8k-char line is unreachable (horizontal scroll pane exists but ellipsis already cut the text). No wrap toggle. `diff-longline.png` → Wave 11 #3 |
| Word diff | ✅ | Split mode pairs lines, token-LCS highlights; >400 tokens or (new) >4 KiB lines skip safely. `diff-word.png`. Unified has no word highlights (GitHub does) → Wave 11 |
| Split vs unified | ✅ | Both paint; mode persists. Split gutter Bezier connector present. |
| 500+ commits history | ⚠️→partly fixed | Loads newest 200 only, not virtualised (200 divs, fine), but the total was *always* unknown: `git rev-list --count --follow` is invalid (`--follow` unsupported) and errored → `None`. Count now via `git log --follow`. Footer added: "Showing newest 200 of 551". No load-more → Wave 11. `diff-many.png` |
| Empty history (untracked note) | ❌→fixed | Blank pane. Empty rows now render "No textual diff for this commit." `diff-untracked.png` |
| Non-git vault | ✅/⚠️ | History opens, same empty notice; no "not a git repo" explanation and no CTA. `nongit-history.png` → Wave 11 |
| Dirty + staged + conflict | ⚠️ | Conflict markers render mangled in live preview (`<<<<<<< HEAD` merged with following lines, `=======`/`>>>>>>>` eaten) — editing there risks corrupting the merge; no conflict banner/UI. `conflict.png`.  Badges: M (unstaged), M (staged — indistinguishable), conflict `!`. No staged/unstaged distinction, no conflict resolution UI, no stage/unstage/commit (git panel worker's scope). `conflict.png`. Unicode/space paths lost badges entirely (porcelain C-quoting) → fixed with `-z` parsing. Folder badge derivation was O(folders×files) per frame → precomputed. `git status` runs synchronously on the UI thread at ~30 call sites: 124 ms measured on a 10k-untracked repo, i.e. a hitch per save → Wave 11/perf |
| Restore / checkout a version | ❌ missing | No restore/checkout/copy-hash anywhere in history UI (snapshot recovery exists separately). Safety-wise nothing destructive exists to guard; feature gap vs Obsidian Git / GitHub → Wave 11 #1 (restore must snapshot current buffer first + confirm) |
| Perf/memory, big diff | ⚠️→fixed | See huge-diff rows. Remaining: whole `git show` string + parsed rows + display rows triple-copy the text; display rows clone every line on mode toggle. |
| UI vs Obsidian/GitHub | ⚠️ | Missing: restore, expand-context, wrap toggle, whitespace toggle, prev/next change, search-in-diff, commit file list (single-file only), relative dates, copy hash, unified word-diff. Present and good: split+word-diff+connector, +/- counts, progress label, persisted mode/commits toggle. Loading notice was erased by `refresh_diff_display` (blank pane while loading) → fixed. |

## Explorer

| Scenario | Verdict | Notes |
|---|---|---|
| 5k files (50 folders × 100) | ✅ | Virtual list; tree rows memoised. `explorer-5k.png`, timing below. Vault scan caps 20k notes/10k folders/20k attachments — silently (no "vault truncated" notice) → Wave 11 |
| 20-level nesting | ⚠️ | Indent is uncapped per depth; deep rows push the label out of a 342px sidebar. No indent guides/cap. → Wave 11 |
| Long / unicode / emoji names | ✅/⚠️ | Paint with ellipsis; emoji/CJK/RTL names render. Git badges for such names fixed (above). |

## Editor

| Scenario | Verdict | Notes |
|---|---|---|
| 1.25 MB / 10k-line note | ⚠️ | Opens and paints; see timing/RSS. No large-file mode/warning. Scroll perf not measurable headless (single frame) → Wave 6.5 soak |
| 100×20 table | ⚠️ | Only 16 of 20 columns visible; rest cut off with no horizontal-scroll affordance. `editor-table.png` → Wave 11 |
| 500 wikilinks | ✅ | `editor-links.png` |
| Giant code fence (5k lines) | ⚠️ | Renders; slowest editor shot after big note (28s wall under contention, 364MB). `editor-fence.png` |
| Many embeds (50 missing + 50 note) | ⚠️ | Renders as plain link lines, neither missing-card nor note expansion (single missing embed does get a card, `missing.png`). `editor-embeds.png` → Wave 11 |
| RTL / emoji / CJK | ⚠️ | CJK fine; Arabic/Hebrew left-aligned (no RTL paragraph direction); some ZWJ emoji show tofu. `editor-rtl.png` → Wave 11 |

## Search / graph / tags

| Scenario | Verdict | Notes |
|---|---|---|
| 10k-note index | ✅ | Background build; per-note body cap 1 MiB, 20k-note cap. Timing below |
| Search matching everything | ❌→fixed | Result list painted one div per match (10k) and `matching_notes` was O(folders×notes) per keystroke/render. Paint capped at 200 + "refine" hint; matching is single-pass. `search-10k.png` |
| Graph 500+ cap | ✅ | `MAX_GRAPH_NODES=500`, highest-degree kept, hidden count surfaced in UI. `graph-10k.png` (10k chain) |
| 1k tags | ⚠️→fixed | Tag rows + per-tag note lists painted uncapped → capped at 500 + hint. `tags-1k.png` |

## Panes / window

| Scenario | Verdict | Notes |
|---|---|---|
| Min window (760×520) | ❌ layout break | No `window_min_size`; fixed sidebars squeeze the editor to a ~60px column, text wraps per word/character. `panes-small.png` → Wave 11 #4 (auto-collapse) |
| Inspector squeeze | ⚠️ | Right panel fixed width, no auto-collapse at small widths |
| Splits | ⚠️ | Layout model is first/second pane only — **no 2×2** (max 2 panes). `panes-split.png` |
| Settings at small height | ❌→fixed | Card was fixed 980×700 and clipped in small windows; now capped to viewport−32. Nav stays 240px (content squeezes at 560px wide). `settings-small.png`, `settings-tiny.png` |

## Empty / error

| Scenario | Verdict | Notes |
|---|---|---|
| Empty vault | ⚠️→fixed | Vault opened but editor said "No vault open"; copy now distinguishes no-vault / empty-vault / no-note-open. `empty.png` (before) |
| Corrupted `.mindvault/state.json` | ✅ | Renamed to `state.json.bak*`, falls back, note still opens. `corrupt.png` |
| Read-only vault | ⚠️ | Atomic save fails cleanly and `save_error` surfaces in the status bar (code-verified; not shot — needs an edit). Autosave will retry/fail repeatedly; no read-only banner → Wave 11 |
| Missing attachments / ghost links | ✅ | Explanatory embed card; `missing.png` |

## Timings / RSS

Debug build + lavapipe + 6 parallel workers compiling: absolute wall
times are inflated (empty-vault baseline 13.1s / 331MB RSS); use deltas.
Settle time included (1.5–4s). Peak RSS via `ru_maxrss`.

| Shot | Wall | Peak RSS |
|---|---|---|
| empty (baseline) | 13.1s | 331MB |
| corrupt / missing / nongit-history / conflict | 11–15s | 336–338MB |
| explorer-5k | 12.7s | 347MB |
| diff-huge-split (10k-line rewrite, after caps) | 23.2s | 405MB |
| search-10k / graph-10k / tags-1k | 24–28s | 361–370MB |
| editor-big (1.25MB note) | 42.7s | 401MB |
| panes-small / panes-split / settings (editor vault, big note open) | 34–46s | 277–393MB |

Before caps, the huge split diff painted all 20k lines
(`diff-huge-split-before.png`, ~80s wall under contention).
The 1.25MB note is the single biggest cost: opening the editor vault
roughly triples wall time vs baseline even for settings/panes shots.
Baseline RSS ~330MB (debug + software Vulkan) needs a release-build
measurement in Wave 6.5 before setting budgets.

Infra note: the shared `CARGO_TARGET_DIR` across worktrees silently
reused a stale `diff-view` rlib from another worktree (binary had new
`app.rs`, old `diff_view`); verified via `strings` and fixed by
touching sources. Wave builds should verify or use per-worktree
target dirs for final verification.

## Fixed in this branch

1. `crates/diff_view`: parse cap (6000 lines, exact counts, truncation
   notice), binary/rename/delete/mode/no-newline notices, empty-diff
   notice, split-block chunking (200), renderer line budget (1500),
   word-diff long-line guard. + unit tests (crate had none).
2. `app/src/git.rs`: `-z` status parsing (unicode/space paths),
   precomputed folder statuses, 4 MiB diff/snapshot cap, rename-aware
   `show_commit_diff`, working history count. + unit tests.
3. `app/src/app.rs`: loading-notice clobber, search paint cap +
   single-pass matching, tag paint caps, commit-list truncation
   footer, shot hooks.
4. `app/src/settings.rs`: settings card capped to viewport.
5. `app/examples/shot.rs`: `SHOT_W`/`SHOT_H`.

## Ranked for Wave 11 (UI/UX) / 6.5 (stress)

1. **Restore/checkout version** from history (snapshot current first,
   confirm, never lose dirty buffer) + copy hash + relative dates.
2. **Virtualised diff + commit list** with load-more (200-commit cap
   and 1500-line paint cap become scroll, not truncation); expand
   context; prev/next change; search in diff.
3. **Long-line handling**: wrap toggle (diff + editor), or true
   horizontal scroll without ellipsis.
4. **Small-window behaviour**: window min size, auto-collapse
   sidebars/inspector, settings nav collapse, explorer indent cap +
   guides for deep nesting.
5. **Git status off the UI thread** (debounced background refresh);
   staged vs unstaged badges; non-git/empty-history explanation + CTA.
6. **2×2 splits** (layout model is 2-pane) or explicitly document cap.
7. **Large-file editor mode** (>1 MiB warning / reduced rendering),
   scroll-perf + RSS soak in Wave 6.5 harness.
8. Silent caps get notices: vault scan 20k, index truncation,
   read-only vault banner.
9. Unified-mode word highlights; whitespace-ignore toggle.
