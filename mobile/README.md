# MindVault mobile

MindVault for Android and iOS, built as an **isolated crate** so the desktop
app is never migrated, re-depended, or behaviour-changed by mobile work.

## Architecture

- `mobile/` is its own Cargo workspace (own `Cargo.lock`), listed in the
  root workspace's `exclude`. The desktop workspace, its `Cargo.lock`, and
  Bezel gpui 0.4.1 are untouched by anything here.
- UI: official **gpui 0.3.0** + **gpui-mobile** (git rev `a6d4262`,
  `default-features = false`, only `path_provider` + `url_launcher`
  packages). gpui-mobile provides real Android (Vulkan/GL, cargo-ndk +
  Gradle) and iOS (Metal, XcodeGen) `Platform` implementations with touch,
  pinch, momentum scroll, safe-area insets, and multistage IME.
  Parallax was rejected: pre-alpha, never run on a real phone, single
  author, and it forks gpui.
- UI design: **Material 3 / Material You** over the Obsidian-mobile layout
  (explorer drawer, icon bottom bar, pull-down switcher, editor toolbar).
  Color comes from `gpui-kit-material-color` 0.1.1 (MIT AND Apache-2.0),
  the GPUI-free dynamic-color crate of gpui-kit-material: HCT seed schemes,
  color roles, state-layer blends. The full `gpui-kit-material` component
  crate targets gpui-kit 1.x (gpui-fast/gpui-pre element types, ~800
  transitive packages, desktop/web platforms) and cannot compose into
  gpui 0.3.0 + gpui-mobile's tree, so components (navigation bar, FAB,
  snackbar, switch, search pill, tonal list, seed picker) are implemented
  here against its color system and M3 tokens. Seed is user-pickable in
  Settings; dark/light regenerates the scheme.
- The one reused desktop piece is the pure document model:
  `crates/markdown` with `default-features = false`. Verified with
  `cargo tree`: that pulls `bezel-gpui-shared-string` (a leaf) and
  `pulldown-cmark`, **not** Bezel gpui/theme/ui. Workspace inheritance in
  that crate resolves against the desktop workspace root, so no vendoring
  was needed. If that ever breaks, vendor the minimal parse logic here
  rather than letting mobile join the desktop workspace.
- Vault: plain `.md` files in the app-private documents directory
  (`path_provider` → `…/MindVault`), seeded with sample notes on first run.
  Same file shape as a desktop vault. Saves are atomic (temp + fsync +
  rename); delete moves to `.trash/`, never permanent.
- `src/layout.rs`, `src/vault.rs`, `src/markdown_view.rs`,
  `src/text_buffer.rs` are pure and host-unit-tested (breakpoints, 44pt
  targets, keyboard/safe-area math, swipe-back/long-press/pinch rules,
  search, atomic save). `src/app.rs` is the gpui shell; `src/lib.rs` holds
  the Android `android_main` / iOS registration entry points.

## UI

Obsidian-mobile-shaped: file-list rows (no cards), left drawer =
file-explorer tree with vault name + settings gear at the bottom, right
drawer = outline + backlinks, icon-only bottom bar (back / forward /
centre + quick switcher / tabs count / menu sheet), pull-down quick
switcher + command palette, editor formatting toolbar above the
keyboard, real vector (SVG path) icons throughout, 44pt+ targets,
safe-area + keyboard insets, edge swipe-back, long-press menus, pinch
zoom, momentum scrolling. At ≥700pt it splits into list + note panes.

Reading renders headings, paragraphs, bullets, ordered lists, tasks
(tap to toggle, saved to source), code fences, quotes, rules, and inline
bold/italic/strike/code/links. Editing is a monospace source editor fed by
the platform IME with autosave.

## Honest limits / stubs

Labelled in the UI where they appear:

- **External vaults are not supported.** Android SAF folders and iCloud
  containers need a real folder API; gpui-mobile's file picker imports
  *copies*, and a copy is not your vault. Notes live in the app-private
  vault until that exists. No sync.
- Mermaid diagrams, tables, math, and raw HTML render as labelled source,
  not painted. Images/bookmarks are link rows; local attachments don't
  open yet. Wikilinks don't navigate yet.
- Editor is source-only (no live preview), caret moves by keyboard/IME
  only (no tap-to-place or selection handles yet).
- Android is arm64-only (`arm64-v8a`, API 26+). iOS project has no signing
  team configured; CI cargo-checks the iOS target and claims no archive.

## Build

Prerequisites: Rust stable (1.100+; gpui-macros 0.3.0 needs it).

Host checks/tests (no device):

```sh
cd mobile
cargo test --locked
cargo check --locked
```

Android (SDK + NDK r25+, JDK 21, `cargo install cargo-ndk`):

```sh
rustup target add aarch64-linux-android
cd mobile
cargo ndk -t arm64-v8a -P 26 -o android/app/src/main/jniLibs build --locked --release
cd android && ./gradlew assembleDebug
# APK: app/build/outputs/apk/debug/app-debug.apk
```

The Gradle host is adapted from the gpui-mobile example. Its one Java
file, `GpuiInputActivity.java` (the IME/accessibility host activity), is
vendored unmodified from gpui-mobile rev `a6d4262` under the Apache-2.0
option of its license, so Gradle doesn't depend on Cargo's git-checkout
path. No AndroidX dependencies.

iOS (macOS + Xcode 15+, `brew install xcodegen`):

```sh
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
cd mobile/ios && xcodegen generate
open MindVault.xcodeproj   # set your signing team, then run
```

The Xcode pre-build script cargo-builds the Rust static lib and
force-loads it; the Swift host (`App.swift`) pins the GPUI view to the
safe area above the keyboard.

CI: `.github/workflows/mobile.yml` — host tests, Android cargo check +
debug APK artifact, iOS cargo check on macOS (no signing claim).
