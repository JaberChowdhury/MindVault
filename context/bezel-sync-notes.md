# Bezel sync notes — 0.2.35 → 0.3.2 (Wave 4 Phase A, 2026-12-21)

Full sync done, not a partial port. Vendored crates now match upstream
`crabtalk/bezel` main at `61a31d7` (version 0.3.2) with MindVault's local
changes reapplied on top. bezel-gpui 0.3.34 → **=0.4.1** (exact pin: the
version in upstream's own Cargo.lock; a caret requirement floats to 0.4.5+,
which Bezel 0.3.2 was not tested against). usvg/resvg 0.46 → 0.49.

## Method (repeatable for the next sync)

1. Clone upstream; the old vendored version is a tag (`v0.2.35`).
2. Diff vendored crates against that tag → the local-change set (~35 files,
   mostly markdown/editor).
3. Replace each vendored crate with upstream, restore local-only files,
   and 3-way merge (`git merge-file` local / tag / upstream) every
   locally-modified file. This sync: 40 files merged, only 3 conflicted
   (4 hunks, all trivial unions — see below).
4. Fix the semantic breaks the textual merge can't see (list below),
   then gate: `cargo check --workspace --all-targets`,
   `cargo test -p markdown-editor -p bezel-markdown -p bezel-editor`
   (667 passed), `./script/clippy` (clean, `-D warnings`, all features).

Decision: **keep vendoring**. Local markdown/editor changes (wikilinks,
tags, tables) are not upstream, so crates.io deps would fork anyway.
Re-sync per upstream minor; the tag-diff method above makes it mechanical.

## New crates vendored (workspace members)

- `crates/canvas` (bezel-canvas) — JSON Canvas model + interactive view.
  Entry points: `canvas::Canvas` (model), `canvas::json_canvas`,
  `canvas::CanvasView` / `canvas::init(cx)` / `canvas::CanvasEditor`,
  `canvas::Document`, `canvas::Tool`, `canvas::Options`, `canvas::minimap`.
  Default feature `gpui`; model/json work without it. One local patch:
  its editor Chrome literal sets MindVault's `wikilink: false, tag: false`.
- `crates/terminal` (bezel-terminal) — alacritty-backed; `terminal::view`,
  `terminal::emulator`. Host supplies the PTY.
- `crates/agent` (bezel-agent) — orbs/avatars (`agent::avatar`, `agent::orbs`).
- `crates/bezel` — the facade (re-exports agent/icons/motion/theme/ui/gpui).
  Vendored as a member so it stays in sync; the app does not depend on it.
- **Not vendored: `crates/browser`** — Linux-disabled upstream (macOS/
  Windows/web only), and it drags wry/webview2/objc2 deps. Web viewer
  parity still needs its own decision.

Canvas/terminal are members only; add a `[workspace.dependencies]` entry
plus an app dependency when the app first uses one (unused-dep warnings
otherwise — that is why there is no pre-wired entry).

`crates/ui` gained `icon_picker` (`ui::icon_picker::IconPicker`, init is
already called from `ui::init`) and `tiled_image`. `split`, `docking`,
`color`, `stats`, `palette`, `date`, `table`, `keys`, `pending`,
`automation`, `hover_card`, `drag`, `floating`, `multi_select`,
`combobox`, `menubar`, `focus` are all present as before.

## Local changes preserved

- markdown: wikilink `Mark`/`Wikilink` + parse/serialize/render, embeds and
  block ids (`heading_section`, `block_section`, `without_block_ids`),
  `tables.rs` (advanced tables) + tests, mermaid fence PNG export
  (`image` png feature), link/html/media tweaks, `tests/wikilinks.rs`,
  `tests/tables.rs`. Local deletion of upstream's `tests/mermaid_fence.rs`
  kept (it was never vendored).
- editor: `wikilink.rs`/`tag.rs` sources + menus, `Chrome::{wikilink,tag}`,
  table paste (TSV/CSV), clipboard/menu/caret/typing tweaks, tests.
- ui: `menu::Item::danger()` destructive styling — merged with upstream's
  new `pinned` field (both kept); tabs reorder fix.
- theme: glass + palettes tweaks. mermaid: flowchart/state/theme tweaks +
  compat fixtures. syntax: extra grammars (sql/c/cpp/asm/mermaid/yaml/
  html/css/xml/java/csharp/lua/ruby/php) + query files. icons: `assets/`
  SVGs kept (upstream gitignores them; we track them).

## Semantic fixes after the merge (the actual porting work)

- `Doc::blocks` is `Vec<SharedBlock>`: `cleaned_doc` clones out of the
  shared blocks; clipboard table paste and two local tests wrap `Block`
  with `.into()`. Editor history is `Rc<Doc>` upstream — no app changes
  needed.
- gpui 0.4 `App::open_window` returns `Task<Result<WindowHandle>>` and the
  build closure must be `'static`: main + open-note-in-new-window now
  `.detach_and_log_err(cx)` (dropping the task would cancel the window;
  main no longer quits synchronously on open failure — it logs).
- `bezel-gpui-wgpu` is not published for 0.4.x (folded into the platform
  crates): `app/examples/shot.rs` uses
  `gpui_platform::current_text_system()` (dev-dep feature `text-system`)
  instead of `gpui_wgpu::CosmicTextSystem`. Screenshot smoke test renders.
- markdown `Cargo.toml`: merge duplicated the `mermaid` feature; kept
  upstream's (which now includes usvg/resvg/image/rustybuzz) plus the
  local `image` png feature.

## Known gaps / watch-outs

- Browser/web viewer: not vendored (above).
- gpui pinned `=0.4.1`; bump deliberately with the next Bezel sync, not
  by caret float.
- `cargo fmt --check` was already unclean before this sync (mostly
  `app/`); not reformatted here to keep the diff reviewable.
- Canvas/terminal/icon-picker are vendored and compile, but not yet
  integrated into the app UI — that is the following Wave 4 work.
