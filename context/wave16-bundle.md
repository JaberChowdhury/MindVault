# Wave 16 — bundle size (Zed-style)

## What changed

- `.cargo/bundle-config.toml` (new): size profile applied **only** by the
  release workflow via `cargo --config .cargo/bundle-config.toml build`.
  Plain `cargo build --release` is unchanged (root `Cargo.toml`:
  `lto="fat"`, `codegen-units=1`, `strip="symbols"`).
  - Workspace crates default `opt-level="z"`; all non-workspace deps
    (`"*"` — Cargo's `*` never matches workspace members) and the hot
    workspace crates stay `opt-level=3`. bezel-gpui/-platform are
    published crates, so the renderer/text/layout engine is opt-3 via `"*"`.
  - Hot (opt-3): `bezel-editor`, `bezel-markdown`, `bezel-ui`,
    `bezel-motion`, `bezel-syntax`, `diff-view` — typing, scrolling,
    markdown render, animation, highlighting.
  - Cold (opt-z): `markdown-editor` app shell (panels/menus/export/
    settings glue over the hot crates; biggest single win),
    `bezel-mermaid` (~81k lines, layout on demand + cached),
    `bezel-canvas` (geometry; pan/zoom is gpui transform math),
    `bezel-terminal` (PTY parsing is `alacritty_terminal`, a dep at
    opt-3), `bezel-agent`, `bezel-icons` (static tables), `bezel`.
    opt-z is still optimised code; frame time is dominated by
    gpui+editor+markdown+ui (all opt-3), so FPS risk is low. If a
    profile ever shows canvas/terminal paint hot, move that one crate
    to the opt-3 list — one line.
  - `markdown-editor = { codegen-units = 1 }` (as Zed does for `zed`).
  - Linux: `-fuse-ld=lld -Wl,--icf=safe` (safe identical-code folding).
  - macOS: `-Wl,-unexported_symbol,__R*` (hide Rust exports).
  - Windows/MSVC: `/OPT:REF,ICF` (already rustc's release default;
    stated explicitly).
- `.github/workflows/release.yml`: build step passes `--config
  .cargo/bundle-config.toml`; Linux apt list gains `lld` (ubuntu-latest
  does not guarantee it; `--icf` needs lld, and forcing it avoids
  silently depending on the runner's default linker — cf. Zed #65183
  "Fix incorrect LLD used when bundling").

Not done, deliberately: `panic="abort"` (plugin host / catch_unwind
risk, unmeasured), `-Zshare-generics` (nightly-only; Zed found it
*bloated* their binary, #64335), UPX-style packing (breaks signing/
antivirus/startup), trimming dep features (see audit below — the big
duplicates are pinned by third-party crates, not our feature flags).

## Zed research (verified 2026-12-23)

- #65168 "Reduce release binary sizes" (commit `976ab33`): bundle-config
  opt-z default + `"*"`/hot crates opt-3 + `zed` codegen-units=1 +
  macOS `-Wl,-unexported_symbol,__R*`. Editor exe: macOS arm64
  258,218,240 → 172,524,896 B (-33.19%), Linux x86_64 317,435,136 →
  295,344,952 (-6.96%), Windows 358,987,776 → 256,678,400 (-28.50%).
  Changelog: v1.25.2 "Reduced Zed's binary size by about 33% on macOS,
  28% on Windows, and 7% on Linux. (#65168)".
  https://zed.dev/releases/stable/1.25.2 ·
  https://github.com/zed-industries/zed/releases/tag/v1.25.2
- #65169 "Improve Linux binary size": safe ICF + strip unneeded symbols,
  Linux 295,344,952 → 225,907,112 B (-23.51%) on top of #65168.
  Changelog v1.24.2: "Reduced the Linux release binary size by about
  23% on x86_64. (#65169)".
  https://github.com/zed-industries/zed/releases/tag/v1.24.2
- #63429 strip local symbols macOS/Linux ≈ -25% installed size.
  MindVault already had `strip="symbols"`, so this win was already ours
  (and is why our expected ICF-only gain is smaller than Zed's -23.5%).
- #63432/#64260 share-generics, then #64335 disabled it: it bloated
  macOS +12.65% / Linux remote-server +14.08%. Nightly-only anyway.
- #64260 also trimmed unused `rodio` features — the feature-audit idea.
- Zed's current root profile: `[profile.release] debug="limited"`,
  `lto="thin"`, `codegen-units=1` (they keep limited debuginfo for
  Sentry symbolication, then strip for bundles). MindVault ships no
  crash-symbol service, so `strip="symbols"` + fat LTO stays better
  for size; fat vs thin is a build-time/size trade we already chose.
  https://zed.dev/docs/development/debuggers
- Cargo `"*"` semantics: all dependencies, *not* workspace members;
  named-package overrides win. https://doc.rust-lang.org/cargo/reference/profiles.html
- Reddit: searched `reddit zed binary size` and
  `site:reddit.com zed binary size smaller 33%` — no Reddit post found;
  the changelog entries above are the public record.

## Measured (Linux x86_64, MD's laptop, serialized -j6/nice/flock)

Same source (dev `03f6613` + this branch), same machine, sequential
single-binary builds (`-j3`, nice, flock, shared target; building all
three fat-LTO binaries at `-j6` OOM-killed the GUI link on the 15 GiB
no-swap laptop — CI runners build them in one invocation as before).
Baseline = plain `cargo build --release` (default linker);
bundle = `cargo --config .cargo/bundle-config.toml build --release`
(lld + ICF + strip-all). Bundle CLI smoke-tested (`--help`, exit 0);
no `.symtab` in bundle GUI.

| binary | baseline | bundle | Δ | gzip base → bundle |
|---|---:|---:|---:|---:|
| markdown-editor (GUI) | 119,114,144 | 108,303,648 | **-10,810,496 / -9.1%** | 39,552,967 → 35,443,323 (-10.4%) |
| mindvault (CLI) | 19,939,880 | 17,811,464 | **-2,128,416 / -10.7%** | 9,248,096 → 8,230,845 (-11.0%) |
| mindvault-mcp | 3,267,856 | 2,919,560 | **-348,296 / -10.7%** | 1,301,847 → 1,153,029 (-11.4%) |
| **total installed** | **142,321,880** | **129,034,672** | **-13,287,208 / -9.3%** | |

For scale: Zed's equivalent step was -7.0% on Linux (#65168) plus
-23.5% (#65169, mostly stripping symbols they still shipped; we
already stripped, so our combined -9.3% is the honest comparable).
macOS/Windows not measured here (no runners); expect ≥ Linux from
unexported-symbol hiding / ICF respectively, per Zed's -33%/-28%
(which included their previously-unstripped symbols).

Gotcha found by measuring: `strip = "symbols"` inside a `--config`
profile is silently ineffective — first bundle CLI kept a 2.9 MiB
`.symtab`/`.strtab` (`.text` was -16.6% yet the file was +4.1%).
Fixed with explicit `--strip-all` (Linux) / `-x` (macOS) link args.

## Dependency / asset audit (quick)

- `cargo tree -d -p markdown-editor`: ~922 unique crates in tree.
  Notable duplicate versions, all pinned transitively by third parties
  (fixing = upstream bumps, not our Cargo.toml): `usvg`/`resvg`
  0.45.1 (svg2pdf) + 0.47.0 (markdown2pdf) + 0.49.0 (ours/gpui),
  `zbus` 5.19 + 6.6, `brotli` 8 + 9, `base64` 0.22 + 0.23,
  `fontdb` 0.23 + 0.24, `tiny-skia` 0.11 + 0.12, `skrifa`/`read-fonts`
  ×5 versions, `hashbrown` ×3. The triple resvg/usvg stack
  (PDF export path) is the single biggest dedupe prize if
  markdown2pdf/svg2pdf ever align on 0.49.
- Embedded assets are small: dictionaries 1.1 MiB, Geist fonts
  720 KiB total, locales 36 KiB, app assets 8 KiB. No asset diet
  available worth doing.
