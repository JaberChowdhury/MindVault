# Bezel sync process — vendoring, version pins, dependency audit

MindVault vendors the Bezel framework instead of depending on it from
crates.io, because our markdown/editor changes (wikilinks, tags, tables,
embeds) are not upstream — a crates.io dependency would fork anyway. This
document is the standing process for keeping that vendoring safe and current.
The per-sync log is `context/bezel-sync-notes.md`; append to it every sync.

## Current pins (as of Wave 6, 2026-12-21)

| Component | Pin | Where |
| --- | --- | --- |
| Bezel vendored crates | **0.3.2**, upstream `crabtalk/bezel` main @ `61a31d7` | `crates/*`, `workspace.package.version` |
| `bezel-gpui` | **`=0.4.1`** (exact) | workspace `Cargo.toml` |
| `bezel-gpui-platform` | **`=0.4.1`** (exact) | workspace `Cargo.toml` |
| `bezel-gpui-shared-string` | **`=0.4.1`** (exact) | workspace `Cargo.toml` |
| usvg / resvg | 0.49 (gpui's rasterizer version) | workspace `Cargo.toml` |
| Rust toolchain | stable, edition 2024, rustfmt + clippy | `rust-toolchain.toml` |

Vendored workspace members: `theme`, `motion`, `ui`, `icons`, `markdown`,
`mermaid`, `editor`, `syntax`, `canvas`, `terminal`, `agent`, and the
`bezel` facade. Not vendored: upstream `crates/browser` (Linux-disabled
upstream; drags wry/webview2/objc2). Not upstream: `crates/diff_view` and
`app/` are MindVault's own.

## Version-pinning rules

1. **gpui family is exact-pinned (`=x.y.z`), always.** The pin is the version
   in upstream Bezel's own `Cargo.lock` at the synced commit — the only gpui
   that Bezel release was tested against. A caret requirement floats (0.4.1 →
   0.4.5+) and silently changes the platform layer under us. The gpui pin
   moves **only** as part of a Bezel sync, never on its own, and Dependabot
   is configured to ignore these three crates.
2. **Vendored crates move as a set.** Never cherry-pick a single vendored
   crate to a newer upstream version; sync the whole tree to one upstream
   commit and record that commit + version in `bezel-sync-notes.md` and in
   the table above.
3. **Everything else floats within caret ranges**, resolved by the committed
   `Cargo.lock`. CI builds with `--locked`, so a lockfile change is always a
   deliberate, reviewed diff (Dependabot PR or a manual `cargo update -p …`).
4. **usvg/resvg track gpui's versions**, not the latest release — mermaid
   fences draw with gpui's rasterizer, and mismatched versions duplicate the
   dependency tree. Bump them when the gpui pin moves.
5. New upstream workspace dependencies (e.g. `url`, `alacritty_terminal`)
   get a `[workspace.dependencies]` entry only when a vendored/app crate
   actually uses them — pre-wiring entries causes unused-dependency noise.

## Checking upstream

- **Cadence:** check for a new Bezel release monthly, and whenever a
  `cargo audit` advisory or a GPUI bug makes it urgent. Sync per upstream
  **minor** release; patch releases only if they fix something we hit.
- **Where:** tags/releases on `github.com/crabtalk/bezel`, and the
  `bezel-gpui` version in upstream's `Cargo.lock` at that tag (that becomes
  our new exact pin). Also skim upstream commits touching `crates/markdown`
  and `crates/editor` — those carry our heaviest local changes, so upstream
  churn there predicts merge cost.
- **Security:** vendored crates are path dependencies, so `cargo audit` and
  Dependabot cannot see them. When checking upstream, scan the changelog /
  commit log for security fixes in vendored code; a fix there is a reason to
  sync (or cherry-pick the single fix, recorded in the notes) out of cadence.

## Sync procedure

Proven in the 0.2.35 → 0.3.2 sync (details in `bezel-sync-notes.md`):

1. Branch off the current wave/dev branch (`muse/bezel-sync-<version>`).
2. Clone upstream at the target tag/commit. Diff our vendored crates against
   the **previously synced tag** to enumerate the local-change set — this is
   the list that must survive the sync.
3. Replace each vendored crate with the upstream version; restore
   local-only files (e.g. `crates/editor/src/wikilink.rs`, `tag.rs`,
   `crates/markdown/tests/wikilinks.rs`, tracked icon `assets/` SVGs).
4. Three-way merge every locally-modified file:
   `git merge-file <local> <old-tag> <upstream>`. Expect a handful of
   conflicts; resolve as unions unless upstream deliberately changed the
   behaviour our change relied on.
5. Update pins: `workspace.package.version`, vendored crate versions, the
   gpui exact pin (from upstream's lockfile), usvg/resvg if gpui moved.
   `cargo update` only as needed to satisfy the new pins.
6. Fix the semantic breaks the textual merge cannot see (API signature
   changes, new required fields, feature renames). This is the real porting
   work; budget for it.
7. Gate, in order: `cargo check --workspace --all-targets`,
   `cargo test --workspace`, `./script/clippy` (`-D warnings`,
   `--all-features`), `cargo fmt --check`, and a headless screenshot
   (`cargo run -p markdown-editor --example shot`) to prove the frame still
   renders. CI (`.github/workflows/ci.yml`) re-runs build/test/clippy/fmt on
   Linux/macOS/Windows — all three OSes must be green before merge, since
   gpui platform code is exactly what a sync churns.
8. Record the sync in `bezel-sync-notes.md` (versions, upstream commit,
   local changes preserved, semantic fixes, known gaps) and update the pin
   table at the top of this file. Merge only with the notes included.

## Dependency audit & security updates

- **`.github/workflows/audit.yml`** runs `cargo audit` (RustSec DB) on every
  dependency-changing push/PR and weekly on Mondays, so new advisories
  surface even in quiet weeks. It fails on any known vulnerability.
  Unmaintained/yanked/unsound warnings are reported, not fatal, until the
  current warning set is triaged; then tighten to `--deny warnings`.
- **Dependabot** (`.github/dependabot.yml`) opens weekly grouped
  minor/patch Cargo PRs, single major PRs, and grouped GitHub Actions PRs.
  CI must be green on all three OSes before merging any of them. The
  bezel-gpui family is ignored (rule 1 above).
- **Triage:** a vulnerability advisory gets a fix PR within a week
  (`cargo update -p <crate>`, or a pin bump if semver blocks it); if no fixed
  version exists, record the exposure and mitigation in
  `bezel-sync-notes.md` and re-check weekly. Never silence an advisory with
  an ignore entry without a written reason and a revisit date.
- **Vendored code** is covered only by the upstream check above — audit
  tooling is blind to path dependencies. That blind spot is the price of
  vendoring; the monthly upstream check is how we pay it.
