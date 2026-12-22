# Tab-overflow audit (Wave 6, for Wave 11 re-audit)

Stress: headless `shot` example, lavapipe, dark, 1920×1120 unless noted.
Seed: `SHOT_TABS=<count>[:<active position>]` (in-memory long-title notes,
every third dirty, active defaults to last tab — the worst case),
`SHOT_WIDTH/SHOT_HEIGHT` for narrow windows, `SHOT_SPLIT=right` for panes.
Shots: `~/workspace/your_files/wave6-shots/tabs-overflow-{5,15,30,60,narrow,split}.png`
(final, post-fix; baseline described below was overwritten by the re-shoot).

## Baseline verdict (pre-fix, commit 2f5ae58 + seed hooks only): BROKEN at every count

- 5 tabs: only ~2.5 tabs visible; active tab (05) off-strip; `+` hard
  against the third tab's truncated label; most of the titlebar empty.
- 15 / 30 / 60 tabs: pixel-identical strip to 5 — first ~2.5 tabs, active
  tab never visible, no shrink, scroll offset never moved.
- Narrow (900×700, 15 tabs): one partial tab visible, active invisible.
- Split (30 tabs): unfocused pane's strip likewise stranded at tab 01.
- Window controls and the tabs-dropdown chevron were never pushed off
  (they sit in a `flex_none` row), and close buttons were hover/active
  only as intended — those parts were already right.

Root causes:
1. Titlebar middle row held `tab_strip (flex_1) + spacer (flex_1) +
   grip (flex_1)`, so the strip got ~⅓ of the bar regardless of tab count.
2. Bezel tabs were `flex_none` at up to `MAX_WIDTH` (180px): no shrink
   stage before scrolling.
3. Nothing ever scrolled the active tab into view (`ScrollHandle` was
   wheel-only), so opening/cycling/restoring past the fold hid it.

## Fix

- App: spacer removed from the titlebar (grip alone takes the slack);
  `tab_strip` is content-sized but shrinkable, `+` is `flex_none` right
  after the bar; split-pane headers get a spacer so close-pane stays
  pinned right and `flex_none`.
- Bezel `ui::tabs`: plain tabs shrink to `MIN_WIDTH` (80px, labels
  truncate, dirty mark + close reserve survive), then the bar scrolls.
- Bezel `Reorder` bar: active tab is scrolled into view whenever
  activation or strip width changes (open/cycle/close/restore/resize);
  a manual wheel scroll away is not yanked back. The existing chevron
  tab-list dropdown remains the overflow menu.

## Post-fix verdict (re-shot, same seeds): PASS at every count

- 5: all tabs full-width (180px cap), active 05 highlighted with close ×,
  dirty dot on 03, `+` right after the last tab.
- 15: all 15 shrunk to ~85px and visible, active 15 + close + dirty dot
  visible, `+`/chevron/window controls pinned.
- 30 / 60: tabs at the 80px floor, strip scrolled so the active last tab
  is fully visible with its close ×; `+` and window controls unmoved;
  no layout break below the titlebar.
- Narrow (900×700, 15): strip scrolled to active tab, `+`/controls pinned.
- Split (30): unfocused pane scrolled to its active tab, `+` and
  close-pane pinned; focused pane's tabs full-width.
- Known cosmetic: at the 80px floor the symmetric close reserve (58px)
  leaves only 1–2 label characters ("O…", dirty tabs "… •"). Legible
  enough to tell tabs apart by dirty state only — Wave 11 may want a
  higher floor or an asymmetric reserve.

## Wave 11 re-audit checklist

- Re-shoot 5/15/30/60 + narrow + split with the seed above; active tab
  fully visible in every shot, `+`/chevron/window controls on-screen.
- Hover a resting tab at MIN_WIDTH: close × reachable, label not under it.
- Dirty dot visible at MIN_WIDTH; long titles truncate with ellipsis.
- Drag-reorder while scrolled (carry past the fold); version-history
  trailing tab under overflow; glass theme contrast of shrunken tabs.
- Track-style strips (`on_track`, currently unused by the app) still
  shrink to `TRACK_MIN_WIDTH` and follow the active tab.

## Wave 11 re-audit (2026-12-22, layout worker)

Shots: `~/workspace/your_files/wave11-shots/layout-{before,after}-tabs-{5,15,30,60,narrow,split}.png`
(1920×1120; narrow 900×700 ×15; split right ×8). Seed vault recreated
after a VM restart wiped /tmp — same recipe, active note differs.

- 5 / 15 / 30 / 60: PASS. Active tab fully visible with close × at
  every count, `+`/chevron/window controls pinned, no layout break.
- Narrow (900×700, 15): PASS. Strip scrolled to active, editor keeps
  its 360px floor (sidebars shrink instead — see responsive sidebars).
- Split: PASS, both strips' active tabs visible, close-pane pinned.
- Known cosmetic FIXED: `MIN_WIDTH` 80→88 and the close reserve is
  now asymmetric (only on the close edge, `CLOSE_LEADS`-aware) in
  `crates/ui/src/tabs.rs`. At the floor labels now read "Overfl…" /
  dirty "Ove… •" instead of "O…" / "… •".
- Not re-verified headlessly (needs pointer): hover close × at
  MIN_WIDTH, drag-reorder past the fold, version-history trailing
  tab under overflow. Dragging a tab *between panes* is new this
  wave (`ui::docking` surface in `paint.rs`, semantics in
  `panes.rs::drop_tab`, unit-tested) — same pointer caveat.
