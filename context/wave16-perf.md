# Wave 16 — memory, FPS, bundle size

MD 2026-12-23: memory optimisation wave only, lowest memory possible,
maximum FPS (Zed 120, at least 100+), check Zed build config change
(PR + Reddit + commit + changelog) that achieved lowest bundle size.

## Zed research (verified sources)

The change is a series, headline PR **#65168 "Reduce release binary
sizes"** (commit `976ab33`, Kirill Bulatov):
- `.cargo/bundle-config.toml`: `[profile.release] opt-level = "z"`,
  `[profile.release.package] "*" = { opt-level = 3 }` (dependencies
  stay speed-optimised), hot workspace crates explicitly opt-level 3
  (editor, gpui*, language, rope, text, sum_tree, scheduler, project,
  multi_buffer, cli, remote_server), `zed = { codegen-units = 1 }`.
  Cold workspace crates fall to opt-z. That is the trick: size-optimise
  the long tail, never the frame path.
- macOS bundle: `cargo rustc -- -C link-arg=-Wl,-unexported_symbol,__R*`
  hides Rust exports.
- Measured: macOS ARM64 258,218,240 → 172,524,896 (-33.19%),
  Linux x86_64 317,435,136 → 295,344,952 (-6.96%),
  Windows x86_64 358,987,776 → 256,678,400 (-28.50%).
- Patch: https://forgejo.gdelaunay.fr/gdelaunay/zed/commit/976ab33fb4b262155f518713019e0a8e7b788c9e.patch
- Changelog (v1.25.2): "Reduced Zed's binary size by about 33% on
  macOS, 28% on Windows, and 7% on Linux. (#65168)" and "Reduced the
  Linux release binary size by about 23% on x86_64. (#65169)"
  https://aiticker.site/tools/zed/
- Coverage: https://www.linuxcompatible.org/story/zed-1252-release-smaller-binaries-and-safer-ai-agents-now-available/

Supporting PRs in the same series:
- #63429 strip local symbols macOS/Linux bundles (~-25% installed,
  ~100MB uncompressed; downloads shrink less, symbols compress ~7:1).
  MindVault already `strip = "symbols"`.
- #65169 Linux: safe identical-code folding (lld `--icf=safe`) +
  strip unneeded symbols: 295,344,952 → 225,907,112 (-23.51%).
- #63432 enable share-generics, then #64335 DISABLE it again:
  sharing bloated macOS +12.65% / Linux +2.42%. Lesson: measure,
  don't assume. MindVault does not enable share-generics. Good.
- #64260 trim unused rodio features + compress resources.
- Reddit post: not located via search (2026-12-23); PR/commit/
  changelog above are the primary sources.

Zed base profile (Cargo.toml): release `debug = "limited"`,
`lto = "thin"`, `codegen-units = 1`, release-fast inherits lto off.
MindVault already stronger: `lto = "fat"`, `codegen-units = 1`,
`strip = "symbols"`. Missing vs Zed: opt-z cold crates, Linux ICF,
macOS unexported symbols, per-crate opt split.

120 FPS: GPUI design goal "draw a new frame every 8ms" (120fps),
dedicated GPU shaders for primitives, instanced rendering; macOS
frame pacing via display link at display max rate, idle windows stop.
MindVault frame budget: 8.3ms. Known 60fps caps in tree:
graph timer 16ms (app/src/app/graph_kanban.rs), motion lease claims.

## Baseline (before Wave 16)

| measure | value | source |
|---|---|---|
| GUI release binary | 113.6 MiB | v0.0.3 laptop |
| CLI / MCP release | 19.0 / 3.1 MiB | v0.0.3 laptop |
| GUI/CLI/MCP debug | 438 / 141 / 73 MiB | VM target |
| Idle RSS L1 2,032 notes release | 112–117 MiB | Wave 15 laptop |
| Shot peak / graph RSS | 154 / 182 MiB | Wave 15 |
| Idle CPU | 0% | Wave 14/15 |
| Cold search p95 / scan+index | 0.106s / 0.037s | Wave 15 |
| VM debug idle RSS | 212–238 MiB | footprint.md (lavapipe) |

## Results (integrated muse/wave-16-perf)

### Bundle — measured, MD laptop, same source/machine
| binary | before | after | Δ |
|---|---:|---:|---:|
| GUI | 119,114,144 | 108,303,648 | -9.1% (gzip -10.4%) |
| CLI | 19,939,880 | 17,811,464 | -10.7% |
| MCP | 3,267,856 | 2,919,560 | -10.7% |
| total installed | 142.3MB | 129.0MB | **-9.3%** |

`.cargo/bundle-config.toml` (Zed #65168 pattern): workspace opt-z,
deps `"*"` opt-3, hot opt-3 (bezel-editor/markdown/ui/motion/syntax,
diff-view), cold opt-z (shell, mermaid, canvas, terminal, agent,
icons). Linux lld `--icf=safe --strip-all` (#65169; config
`strip=` silently ignored — caught by measuring, linker flags used),
macOS `-unexported_symbol,__R* -x`, Windows `/OPT:REF,ICF`.
release.yml wired + lld apt. Plain release build unaffected.
Detail: context/wave16-bundle.md. mac/win unmeasured, expect ≥Linux.
Rejected: share-generics (Zed #64335 bloated), UPX (startup/AV),
panic=abort (diagnostics), opt-z hot crates (FPS).

### Memory — retained-after-use (estimates, retained_bytes() added)
| structure | 2,032 notes | 10k |
|---|---|---|
| Search BM25 | ~16 → ~4 MiB | ~55 → ~13 MiB |
| Semantic TF-IDF | ~11 → ~2 MiB | ~55 → ~6 MiB |
| Dataview body clones | ~3 → ~0 | ~15 → ~0 |
| PDF/drawing/transclusion/mermaid caches | worst 94/128/tens/100s → caps 16/16/4/64 MiB | same |
| Undo 10k-block note | ~8 → ~2 MiB | same |

Interned terms/stems u32, Arc<str> shared bodies, byte-bounded LRU
caches, undo weight cap. Cold idle 112–117 MiB barely moves
(search/semantic lazy); floor is GPUI/font/GPU/binary — heap profile
on laptop release is next step, not guessing. mimalloc rejected
unmeasured. Detail: context/wave16-memory.md.

### FPS — caps raised to 120Hz, sim cheaper
GPUI vsync-driven; caps were ours: hover/drag lease 60→120,
graph timers 16→8.33ms, terminal poll 40→8.33ms flowing.
Graph sim tick: 233 nodes 0.294→0.184ms (-37%), 500 cap
0.834→0.575ms (-31%); sim/frame 500-node 10.0ms@60 → 3.5ms@120
(budget 8.3ms). Explorer/graph paint caches, stats p50/p95/p99.
Presented 120 not measured (needs laptop + overlay; lavapipe
not representative). Detail: context/wave16-fps.md.

### Gates
Bundle CLI smoke ok, no symtab. FPS: graph 22 + stats 3 + motion
tests, clippy clean. Memory targeted tests: see integration report.
Regression thresholds: bundle total ≤130MB Linux, graph sim
500-node ≤0.6ms/tick, caches byte caps above, idle CPU 0%.
