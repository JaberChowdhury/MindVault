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

## Results

(filled at integration: bundle / memory / fps worker reports)
