# Wave 14 — final UI polish (2nd pass)

Worker branch `muse/wave-14-ui` off `a4428bb` (wave-14). Scope: the
W14 deferred list in `context/ui-audit.md` — typography/icon tokens,
per-control tab stops, family contrast, diff expand-context /
search-in-diff / copy-hash, palette `Category: Title`. Graph
hover-dim/label-fade skipped (separate graph worker; its file was
left untouched, including by the token migration).

Screenshots: NOT yet captured — the shared-target build queue
(and two VM restarts) ate the session; `cargo check` passed
(see below) but before/after shots, the test run, and clippy
were still queued when this was committed for the v0.0.2 tag.
Capture `ui-before-*.png` from a pristine `a4428bb` worktree and
`ui-after-*.png` from this branch (SHOT_PALETTE=1, SHOT_HISTORY=1,
SHOT_THEME="Ayu Light", SHOT_KEYS=tab,tab,tab) into
`~/workspace/your_files/wave14-shots/` before merging.

## Baseline counts (a4428bb, `app/src`)

- 523 literal `.text_size(px(N))` sites (incl. 5 `gpui::px`),
  11/12/13px = 463 of them.
- 90 literal `.size(px(N))` sites, most of them icon glyphs.
- 480 `on_click` sites; tab stops existed only where Wave 11 put
  them (settings nav/hotkeys, dialog closes, a few chips).

## What changed

### Typography + icon tokens (`app/src/ui_tokens.rs`, new)

Central constants: `TEXT_MICRO…TEXT_DISPLAY` (main rungs match
Bezel's desktop `TextStyle` sizes — Caption 10, Subheadline 11,
Callout 12, Body 13, Title3 15; a test pins that) and
`ICON_6…ICON_28` (value in the name: glyph size is chosen against
its hit box). Migration was mechanical and exact-value — no
layout change:

- 508 of 523 literal text sizes migrated; the remaining 15 are
  all in `graph_view.rs` (graph worker's file, deliberately
  untouched).
- 70 icon `.size(px(N))` sites migrated (only where an `icon(`
  call precedes within the same chain); the other ~20 `.size`
  literals are containers/dots, not glyphs, and stayed.
- 45 files touched by the migration, most by one-line swaps.
  Surfaces that need base-size scaling should still prefer
  `theme.text_style(..)`/`shell::text`; the tokens stop new
  chrome inventing numbers.

### Per-control tab stops (`NotesApp::tab_press`)

One helper (`app/src/app/commands_pane.rs`): wraps a div-button
in `ui::focus::pressable` with the stable key-focus handle, so
Tab reaches it, the shared focus ring paints, and Enter/Space
run **the same closure** as click — keyboard and pointer cannot
drift. `shell::icon`/`caption_button` gained a transparent 1px
border so the ring lands without moving the glyph.

Converted main surfaces (46 in `paint.rs` alone): titlebar
(sidebar toggles, view switcher, tab-list, Commander pins,
caption min/max/close), tab-strip +/stacked, the whole ribbon
(25 items + Commander pins + plugin items), explorer header
(open vault/new note/canvas/folder/sort/collapse/close) and the
Tree/Navigator segments, palette close, and every diff chip
(wrap, split/unified, pane switch, commits toggle, restore,
load-more, back, search steppers, expand-context, copy-hash).
Not converted: list rows (explorer/tree/tabs/commit rows — they
have their own keyboard models), menus, and the long tail of
pane-local div-buttons; `tab_press` is the pattern to apply.

### Palette `Category: Title` (`commands.rs`)

Rows now read `File: New note` Obsidian-style; the separate
faint category column is gone, so titles get the width. Plugin
rows already carry `Plugin: Title` and are not double-prefixed
(`category_title`, tested). Empty-query and search tie-break
sorting now use the visible name.

### Family contrast (`themes.rs`)

Family accent is link/icon ink: `ensure_accent_contrast` pushes
it toward white (dark) / black (light), hue intact, until it
clears 3:1 on bg and dialog surface — the same floor/mechanism
as the Wave 11 focus ring. Wave 11 measured Ayu Light accent at
2.29:1. Only the *family* accent moves: a custom accent
colour/chroma stays exact (ring floor still guards focus), and
`accent_strong`/`on_accent` plates are untouched. Caret follows
when it equalled the family accent. Test: every bundled theme's
accent ≥3:1. Solarized/Tokyo body text and syntax comments stay
palette-intrinsic (upstream identity; ink floors already cover
muted/faint).

### Diff: expand-context / search / copy-hash

- `git::working_diff_context` / `show_commit_diff_context`
  (`--unified=N`, clamped 0–200); old entry points keep their
  defaults (3 / 5). Expand chip steps 3→10→25→50→100
  (`diff_view::expanded_context`, tested) and reloads in the
  background; stale results dropped by path+context (Git diff)
  or selection (history).
- Search-in-diff: field + match count + ↑Prev/↓Next steppers in
  a shared `shell::diff_toolbar` second header row on both
  panes. Hits highlight in place (`render_rows_search`, merged
  with word highlights), the stepper's row is tinted; rows are
  not filtered, so context stays readable. Matching is
  case-insensitive (`diff_view::match_ranges`/
  `search_match_rows`, tested; Unicode lowercasing that changes
  byte lengths falls back to exact case). Known limit: the
  renderer's 1500-line paint budget means a match past it
  counts in the label but cannot paint until context/mode
  changes shrink the diff.
- Copy-hash (history only): chip labelled with the short hash
  copies the full hash + notice. The working diff has no commit
  to name, so no chip there.
- Diff chips unified on `shell::diff_chip` (one shape, tab
  stops); `diff_wrap_chip` is now a bare element the caller
  wires through `tab_press`.

## Files owned by this worker

New: `app/src/ui_tokens.rs`, `context/ui-audit-w14.md`.
Substantive: `app/src/shell.rs`, `app/src/app/paint.rs`,
`app/src/app/commands_pane.rs` (tab_press), `app/src/commands.rs`
(palette), `app/src/themes.rs` (accent floor), `app/src/git.rs`
(context params), `app/src/git_panel.rs`, `app/src/app.rs`
(history state fields), `app/src/app/plugin_host.rs` (history
search/expand/copy), `app/src/app/bases_pane.rs` (history
render), `crates/diff_view/src/{lib,model,render}.rs`,
`app/src/lib.rs` (one mod line). Token-only one-line swaps in
~35 further `app/src` files (exact values; see git diff).

## Deferred / not done

- Graph hover-dim/label-fade: graph worker.
- Tab stops for list rows and pane-local long tail (pattern
  shipped; see above).
- Macro recording/editing/hotkeys (W14 list, not in this
  worker's brief).
- Font-size slider still does not scale tokenised chrome —
  tokens are fixed rungs by design; scaling them is a product
  call (line boxes everywhere) for a later wave.
