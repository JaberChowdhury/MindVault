# Wave 11 — Explorer & navigation UX (worker: nav)

Branch `muse/wave-11-nav` off `muse/wave-11` @ 35b1f5e. UI/UX only.
Shots: `~/workspace/your_files/wave11-shots/nav-{before,after}-*.png`
(seeded vault `/tmp/mv-nav-vault`: 14-level nesting, Atlas note with
date properties + table + headings, Projects/Journal/empty folder).

## Ranked papercuts (before)

1. **No Navigator explorer mode** (roadmap): explorer is tree-only; no
   folder-tree + note-list-with-previews mode.
2. **Calendar pane / date properties don't use `ui::date::Calendar`**:
   pane hand-rolls on `month_grid` only (no jump-to-date picker);
   date properties are free-text `YYYY-MM-DD` (typo-prone, no picker).
   Tasks dialog already uses the Bezel picker — three date UIs.
3. **Vault pill** (status bar, reference #26): tooltip is just "Vault",
   no path, no file/folder counts; click toggles the sidebar instead
   of opening the vault switcher; no chevron.
4. **Deep nesting**: explorer indent uncapped (14px × depth in
   `ui::tree::tree_row`); at depth 14 the label is pushed out of a
   342px sidebar (scenario audit). Guides exist but faint; tags pane
   indent also uncapped.
5. **Explorer empty/error states**: no-vault = plain hint, no CTA;
   empty vault conflated with hidden-by-settings ("Nothing to show.
   Files may be hidden by…") even when the vault is simply empty;
   no distinct error state.
6. **Outline**: bookmark icon button on every row (grey clutter,
   reads as skeleton bars at a glance / in glass), empty-text
   headings paint blank rows, no indent guides, current row is a
   full-width grey bar; inspector with no note says "Open a note to
   see its outline" on every tab.
7. **Table header indistinct**: header row is bold-only, same
   hairline as body rows, no fill — hard to tell from row 1.
8. **Tooltips name-only where a hotkey exists**: titlebar
   Files/Search/Bookmarks, sidebar Collapse/Close, inspector tabs +
   close, status Help/Workspace/Backlinks, calendar prev/next/today.
   (Audit: 79 `shell::icon` sites, 167 `.tooltip` sites — coverage
   is good; the gap is name+hotkey consistency, plus a few
   chevron/toggle controls with none.)
9. **Ribbon/sidebar/status consistency**: ribbon Daily-note and
   Calendar share `CalendarDays`; sidebar header icon buttons 32px,
   ribbon 34×32, status help 22px; titlebar view switchers duplicate
   ribbon Files/Search/Bookmarks with different tooltips.

## Fixes

1. **Navigator mode** (`explorer_ops::ExplorerMode`, per-vault
   write-through `explorer_mode`): Tree/Navigator segmented switch
   in the explorer header, Settings → General → File explorer, and
   palette command `toggle-navigator-explorer`. Folder tree (shared
   expansion, direct-note counts, root row) above the selected
   folder's notes with previews (`note_preview`, live buffer or
   vault index, never disk-in-paint), active-note highlight,
   empty-folder state, 200-note paint cap with notice.
2. **One date picker**: `calendar_view::make_picker` builds Bezel
   `ui::date::Calendar` for the calendar pane's new jump-to-date
   control (moves pane month + opens the daily note), date property
   edit (pick commits) and add (pick fills the field), and the task
   dialog (deduplicated). Pane grid stays on `month_grid` for dots
   + week numbers. `SHOT_NAV=navigator|calendar|prop-date` hooks.
3. **Vault pill**: tooltip = full path + "N files, M folders"
   (`vault_pill_tooltip`, reference #26), chevron, click opens the
   vault switcher (was: toggle sidebar).
4. **Deep nesting**: `ui::tree::guide_widths` — full 14px steps to
   depth 7, compressed 4px steps to depth 15, capped after; guides
   preserved. Tags pane uses the same cap. Deep/long explorer rows
   get a vault-relative-path tooltip.
5. **Explorer empty/error**: no-vault (Open vault CTA), empty vault
   (New note CTA), and everything-hidden-by-settings (Open settings
   CTA) are distinct states in both tree and navigator.
6. **Outline**: per-row bookmark icon column removed (bookmark only
   on the current row, with hotkey tooltip) — the grey
   skeleton-bar column; indent guides; "(untitled heading)" for
   empty headings; deeper levels muted; no-headings empty state;
   inspector no-note hint names the actual tab.
7. **Table header**: raised-surface fill + stronger double divider
   under the header (theme tokens, light/dark/glass safe).
8. **Tooltips name+hotkey**: titlebar Files/Search/Bookmarks,
   sidebar/inspector close, inspector tabs, status
   Help/Workspace/Backlinks, navigator switch, outline bookmark;
   tag chevrons + calendar Today gained tooltips. Audit: 79
   `shell::icon` sites / 167 tooltip sites — coverage was already
   broad; this closes the name-only-where-bound gaps in nav chrome.
9. **Consistency**: ribbon icon buttons back to the shell 32×32
   (was 34×32 vs sidebar 32×32).

## Verification

- Clippy clean: `markdown-editor`, `bezel-ui`, `bezel-markdown`,
  all-targets, `-D warnings` (VM, flock, `-j 2`; laptop unreachable
  at verification time, so no remote build).
- Tests: 60 lib tests (explorer_ops / calendar_view / commands /
  vault_config / properties filters) + 7 `bezel-ui` tree tests incl.
  new `deep_nesting_indent_is_capped_but_ordered` — all pass.
  Full workspace suite left to the coordinator gate.
- Shots in `~/workspace/your_files/wave11-shots/`, seed vault with
  14-level nesting + Atlas note (date properties, table, headings):
  before `nav-before-{dark-wide,light-wide,glass-wide,dark-narrow,
  calendar-properties,empty,none}.png`; after mirrors plus
  `nav-after-{navigator,prop-date,vault-pill-tooltip}.png`.
  Visually verified: capped indent keeps deep labels readable,
  table header band distinct in dark/light/glass, outline grey
  bookmark column gone, navigator folder counts + note previews,
  calendar JUMP TO DATE picker face, date-property picker above the
  text field, distinct empty/no-vault states with CTAs, vault pill
  tooltip shows full path + "20 files, 17 folders".
- Shared-target caveat: with 7 parallel workers the shared
  `CARGO_TARGET_DIR` reuses stale rlibs; builds must `touch`
  vendored sources (`crates/ui/src/tree.rs`,
  `crates/editor/src/lib.rs`, `crates/markdown/src/render/table.rs`)
  *inside* the flock, and link needs
  `LIBRARY_PATH=~/workspace/.shot-libs` for `libxkbcommon-x11`.
  Instant "Finished" passes are not trustworthy.
