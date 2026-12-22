# Wave 11 — Command surfaces (Commander, formatting toolbar, menus, palette, switcher)

Branch `muse/wave-11-cmd` off `muse/wave-11` @ 35b1f5e. Reference:
`~/workspace/notes/obsidian-reference/INDEX.md` #5 (ribbon config),
#14 (pinned palette commands), #16 (note ⋮ menu), #18 (copy-path
submenu), #19 (explorer menu), #20 (tab list), #22 (command
palette), #25 (quick switcher). Before/after shots:
`~/workspace/projects/wave11-shots/cmd-{before,after}-*.png`
(`SHOT_CMD=main|palette|hotkeys` seeds pins/macro in memory).

## Ranked papercuts found (before)

1. No formatting toolbar; bold/italic/code/strike/highlight existed
   only as editor chords — not in palette, menus, or any bar.
2. Commander was ribbon-only, behind an unlabelled pin icon in
   Settings → Hotkeys; no titlebar/statusbar/palette pins, no
   reorder, no macros; pins spliced mid-ribbon with no separator.
3. No pinned palette commands (#14); palette empty query was
   registry order (not #22 alphabetical), 520px vs switcher 640px,
   "Type a command…" placeholder, no ✕, no footer, no truncation.
4. Copy path was one flat absolute path (#18 wants app URL / vault
   / system submenu), no confirmation, unsaved note silently
   copied its title.
5. Note ⋮ menu: `has_note/has_path` computed then discarded —
   Rename/Move/Delete/Export enabled with no note; Delete not red;
   no shortcuts shown; Find/Replace missing; New drawing missing;
   9-row print/export tail flat; order unlike #16.
6. Explorer note menu (#19): no New drawing; flat Copy path
   (attachment/folder too).
7. Tab-list dropdown (#20): pane actions first; "Close all" no
   icon and enabled with 0 tabs; tab rows iconless, "(pinned)" text.
8. Tab context menu: Close other/right/all iconless and enabled
   when they would close nothing.
9. Palette inventory (#22): no Close tab group, Create note to the
   right, or Close window.
10. Quick switcher (#25): shell width differed from palette; row
    title/detail didn't truncate; create row understated its keys.
11. Ribbon: Daily note and Calendar shared one glyph.
12. Status bar vault item: tooltip "Vault", click toggled sidebar.

## What changed

- **Commander** (`commands::Commander`, persisted in global state,
  write-through; legacy `pinned_commands` migrated in and mirrored
  back out): pins for ribbon (8), titlebar (6), status bar (6),
  palette (12); macros ≤12 × ≤8 steps, name unique, steps validated
  (real commands, no nested macros), run from palette/settings.
  Management in Settings → Hotkeys: R/T/S/P toggles + ＋ (macro
  draft) on every command row with tooltips; per-surface lists
  with reorder/unpin and counts; macro list with run/delete;
  draft name field + step chips. Cap/validation failures land in
  the Hotkeys message line. Honest macro limit: steps run
  immediately in order; a dialog-opening step does not pause it.
- **Palette**: pinned first on empty query (pin order, pin glyph),
  then alphabetical; pinned boosted while searching; macros as
  rows (category "Macro"); 640px shell matching the switcher,
  "Select a command…" placeholder, ✕, footer hints/count,
  truncated titles, empty-state guidance.
- **Formatting toolbar** (`app/formatting_pane.rs`): block-kind
  label, H1–H3, bold/italic/strike/highlight/underline/code,
  bullet/numbered/task/quote, wikilink/embed, hide ✕. Lit from
  Bezel editor `Formatting`; buttons run registered commands
  (`toggle-bold`, `heading-1`, … — also in palette/Hotkeys, no
  default chords so editor chords keep their context; tooltips
  name the editor chord). Toggle persisted (on by default) via
  note menu, Settings → Editor, palette. Hidden in reading view;
  visible-but-disabled with reason in source mode.
- **Copy path ▸** submenu (#18) in note/explorer/attachment/folder
  menus + palette commands: `mindvault://open?vault=…&file=…`
  (percent-encoded; URI handler stays W12), vault-relative,
  absolute. Confirmation notice; unsaved and outside-vault
  refusals say why. Pure spelling in `commands::copy_path_text`
  (tested).
- **Menus**: note ⋮ reordered to #16 grouping (view → split →
  file → find/replace → copy path → history/linked view → system
  → red Delete → New drawing/create → tabs → view toggles →
  Print & export ▸ submenu); effective-chord shortcuts printed
  (`commands::menu_keystroke`); disabled rows carry the reason
  as tooltip. Explorer note menu gains New drawing (#19 order).
  Tab-list dropdown reordered to #20 with icons/disabled honesty;
  tab context menu close rows iconed + disabled-with-reason.
  Explorer rows deliberately show no shortcuts: registry chords
  act on the active note, not the row's note, so printing them
  there would document a lie.
- **New commands**: formatting set above, `create-note-to-right`
  (unbound at integration: Ctrl+Shift+N is Obsidian create-note-in-new-tab), `close-tab-group` (pinned members kept, group
  kept with them), `close-window` (Ctrl+Shift+W),
  `copy-path-app-url`, `copy-path-vault`,
  `toggle-formatting-toolbar`. Registry 175 → 194.
- **Switcher**: truncated rows, create-row keys stated fully.
  Ribbon Calendar glyph distinct from Daily note; ribbon pins set
  off by a hairline; status-bar vault tooltip honest.

## Deferred / not done (honest)

- Popout-window variants of create commands (#22): open-in-new-
  window exists per note; create-in-popout does not.
- Full `Category: Title` namespacing in palette: category column
  kept (our categories are generic, Obsidian's are plugin names).
- Ribbon overflow on short windows: layout worker's surface.
- Hotkey conflicts/filter chips (#8): keyboard worker's surface;
  Commander section shares `render_hotkeys` — merge carefully.
- Macro recording/editing existing macros, macro hotkeys, pin
  icons customisation (Commander plugin parity beyond this).
- `mindvault://` handler: W12 URI scheme; spelling fixed now.
