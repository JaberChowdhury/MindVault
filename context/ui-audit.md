# Wave 11 — UI/UX audit (consolidated)

Wave 11 was UI/UX only: seven workers (layout, nav, settings, cmd,
keys, theme, a11y), each auditing its surface against the Obsidian
reference screenshots (`~/workspace/notes/obsidian-reference/`),
ranking papercuts big → minor, fixing, and screenshot-verifying
before/after. This file consolidates their ranked lists, what was
fixed, and what is deferred (mostly W14 polish / W12 platform).
Per-worker detail: `context/wave11-nav.md`,
`context/wave11-command-surfaces.md`, `context/theme-glass-audit.md`,
`context/wave11-a11y-motion-diff-audit.md`, `context/bindings-audit.md`.

Screenshot gallery: `~/workspace/your_files/wave11-shots/`
(372 PNGs consolidated at integration from
`~/workspace/projects/wave11-shots/` and the worker worktrees;
sources kept). Prefixes: `layout-` (36), `nav-` (17),
`settings-` (80), `cmd-` (8), `keys-` (9), `theme-` (212, every
theme def + glass backdrops), `a11y-`/`diff-` (10), plus
`theme-audit-{before,after}.{txt,csv}` contrast tables.

## Layout & responsive (worker: layout)

Ranked papercuts → fixed:

1. Tabs could not move between panes; no edge-drop split. →
   `ui::docking` drop targets on editor panes: centre joins the
   other pane, edge splits (unsplit) or moves + re-axes (split).
   Two panes is the model; nested >2 explicitly not supported.
   Pin/group state travels; emptied source pane collapses.
2. Sidebars clipped/crushed the editor at narrow widths. →
   Responsive shell: sidebars shrink proportionally, then auto-hide
   right-then-left before the editor drops below 360px (two 220px
   panes side by side); stored widths/open flags untouched, so
   widening restores. Window min 720×480.
3. Ribbon clipped below ~820px height. → Top cluster scrolls,
   bottom cluster pinned, items compact in short windows.
4. Squeeze class: explorer header, editor nav, inspector controls,
   titlebar switcher, status bar clipped instead of degrading. →
   All degrade (icon-only inspector tabs with tooltips, control
   shrink at the ~168px floor, truncating vault/workspace pills).
5. Search/tags paint caps (500 rows) hid content. → Search on
   `ui::list` VariableList (cursor kept visible), tags/tag-notes
   on `virtual_list`; caps removed. Explorer was already virtual.
6. Shrunken tabs showed one label character. → Asymmetric close
   reserve + MIN_WIDTH 80→88.

Deferred: nested split panes (model decision, not a papercut);
ribbon overflow beyond scroll+compact.

## Explorer & navigation (worker: nav)

1. No Navigator explorer mode. → Tree/Navigator segmented switch
   (explorer header, Settings → General, palette command),
   per-vault write-through, folder counts, note previews from live
   buffer/index, empty-folder state.
2. Three date UIs; date properties free-text. → One Bezel
   `ui::date::Calendar` via `calendar_view::make_picker`: calendar
   jump-to-date, date property edit/add, task dialog. Pane grid
   stays on `month_grid` for dots/week numbers.
3. Vault pill: tooltip "Vault", click toggled sidebar, no chevron.
   → Full path + file/folder counts, chevron, click opens vault
   switcher (truncate + chevron kept at integration).
4. Deep nesting pushed labels out of the sidebar. →
   `ui::tree::guide_widths`: full 14px steps to depth 7,
   compressed 4px to depth 15, capped after (layout's
   `MAX_INDENT_DEPTH` cap retained for tag rows). Path tooltips on
   deep/long rows.
5. Empty/error states conflated. → Distinct no-vault / empty-vault
   / everything-hidden states, each with its CTA.
6. Outline grey bookmark column on every row, blank headings. →
   Bookmark only on current row, indent guides, "(untitled
   heading)", muted deeper levels, tab-named no-note hint.
7. Table header indistinct. → Raised fill + stronger divider.
8. Name-only tooltips where a hotkey exists. → Name+hotkey
   (`shell::command_tip`) across titlebar/sidebar/inspector/status;
   chevrons/toggles gained tooltips.
9. Icon-size drift (ribbon 34×32 vs sidebar 32×32). → Ribbon back
   to shell 32×32 (responsive `item_h` sizing retained).

## Settings (worker: settings)

1. Settings unsearchable; tabs missing vs Obsidian. → Cross-tab
   search over a tested registry; grouped nav (Options / Core
   plugins / Community plugins); narrow icon-rail nav with search
   kept atop content.
2. No Files & links tab. → Default file, focus new tabs, new-note
   location, attachments/drawings folders, wikilink-vs-Markdown +
   path style wired into `[[` insertion and explorer drags,
   auto-update-links, show-all-file-types, excluded files,
   confirm-delete, delete-attachments ask/always/never with orphan
   computation.
3. Core plugins not toggleable. → 27-module registry; disabling
   removes palette rows, ribbon buttons, pane opens, command
   execution (notice names the module).
4. No Canvas settings. → Default folder, snap-to-objects, card
   names, zoom threshold. Wheel/Ctrl-drag switches not offered
   (one gesture set; tab says so).
5. Editor/Appearance gaps. → Default view/editing mode, inline
   title, properties-in-document, status-bar mode toggle;
   Appearance in Obsidian order, ribbon + tab-title-bar toggles.
6. Hotkeys: no conflict/filter view. → Conflicts (live count) /
   All / Assigned / Assigned by me / Unassigned chips, text
   filter, conflict rows naming the other command, Blank pills.
   (Unified with the keys worker's focusable chips at integration:
   one `commands::HotkeyFilter`, counts + danger state + text
   query + keyboard focus.)
7. Per-vault vs global unclear. → "This vault" / "All vaults"
   scope pills, General explainer, About with version, last
   startup, config paths, no-HW-accel-toggle rationale.

Partial / deferred (roadmap left unticked): Appearance settings
(native menus, translucent window still open), About/updates
(check-for-updates/changelog), slow-startup breakdown, Canvas
wheel/Ctrl-drag gestures.

## Command surfaces (worker: cmd)

1. No formatting toolbar; formatting only as editor chords. →
   Toolbar (block label, H1–H3, bold/italic/strike/highlight/
   underline/code, lists, quote, wikilink/embed), lit from Bezel
   editor `Formatting`, runs registered commands (also in
   palette/Hotkeys); toggle persisted, hidden in reading view,
   disabled-with-reason in source mode.
2. Commander ribbon-only, unlabelled pin, no reorder/macros. →
   Pins for ribbon (8) / titlebar (6) / status bar (6) / palette
   (12), R/T/S/P toggles + ＋ macro draft on every Hotkeys row,
   per-surface reorder/unpin, macros ≤12×≤8 steps validated, run
   from palette/settings. Legacy `pinned_commands` migrated +
   mirrored. Macro steps run immediately (dialog step doesn't
   pause — honest limit).
3. Palette: no pins, registry order, 520px, no ✕/footer. →
   Pinned first (pin order, glyph), then alphabetical; pinned
   boosted while searching; macros as rows; 640px shell matching
   switcher; "Select a command…" placeholder, ✕, footer, truncation.
4. Copy path flat absolute, no confirmation. → `Copy path ▸`
   submenu (app URL `mindvault://open?…`, vault-relative,
   absolute) in note/explorer/attachment/folder menus + palette;
   confirmation notice; honest refusals. URI handler stays W12.
5. Note ⋮ menu enabled with no note, Delete not red, no shortcuts.
   → Reordered to reference #16 grouping, effective-chord
   shortcuts, disabled rows carry reason tooltips, red Delete,
   Print & export ▸ submenu. Explorer menu gains New drawing;
   tab-list/tab-context menus iconed + disabled-with-reason.
   Explorer rows show no shortcuts (registry chords act on the
   active note — printing them would document a lie).
6. Palette inventory gaps. → `create-note-to-right` (unbound;
   Ctrl+Shift+N is Obsidian's create-note-in-new-tab), `close-tab-group`, `close-window`
   (Ctrl+Shift+W), formatting commands; registry 175→194.
7. Switcher rows didn't truncate. → Truncated, create-row keys
   stated. Ribbon Calendar glyph distinct from Daily note.

Deferred: create-in-popout variants, full `Category: Title`
namespacing (category column kept), macro recording/editing +
macro hotkeys, pin icon customisation, `mindvault://` handler (W12).

## Keyboard (worker: keys)

1. Default bindings drifted from Obsidian. → Final audit
   (`context/bindings-audit.md`): Ctrl+1–9 tabs, Ctrl+Shift+N,
   Ctrl+K link, Ctrl+/ comment, Ctrl+; property, Ctrl+L checkbox,
   Ctrl+Shift+K delete line, Ctrl+]/[ indent, Ctrl+E reading
   unshadowed, mac Cmd+Opt+F replace alias; table pinned by test.
2. No which-key hints. → Hold-Ctrl/Cmd which-key panel (registry
   truth) + Bezel `ui::pending` mounted for multi-stroke sequences.
3. Tab traversal dead outside editor; modals leaked focus. → One
   `ui::focus::traversal` on the root frame (a11y worker mounted
   the same; integration kept one), modal Tab traps
   (settings/delete/help, paint-order keys incl. Commander
   toggles), keyboard-first entry (Settings nav, delete Cancel),
   focus rings contrast-floored ≥3:1, Esc stack complete.
4. Hotkey rows mouse-only. → Chips, chord buttons, Commander
   toggles and macro-add are Tab stops with Enter/Space activation
   (unified with settings chips, above).

## Theme & glass (worker: theme; MD-flagged)

Method: `theme_audit` example measures all 94 defs (29 families)
as installed; glass composited over white/black/grey/saturated
backdrops with no blur assumed (worst case). Full numbers in
`context/theme-glass-audit.md` + gallery CSVs.

How glass composites: two layers everywhere (root `window_bg`
under `sidebar_bg`/`content_bg`), so effective cover is
`1-(1-v)²` / `1-(1-v)(1-c)`, not the slider alpha. On Linux the
window is transparent/client-decorated; glass requests
`ext-background-effect`/`kde-blur` (KWin) — where neither exists
(GNOME/X11) it is plain translucency over the raw desktop, so
alphas are tuned to stay readable unblurred. Perf cost is
compositor-side (full-window blur + blending, no opaque region);
opt-in per theme, stats overlay is the on-hardware check.
Reduce-transparency fallback = non-glass def or slider 0 (now
honestly solid).

Ranked papercuts → fixed:

1. `SHOT_APPEARANCE=light` rendered persisted dark; no way to
   photograph a named theme. → `SHOT_THEME`/`SHOT_GLASS_OPACITY`/
   `SHOT_BACKDROP` install after restore; persist stands down.
2. Glass editor too transparent (muted 2.86:1, body 2.30:1 over
   white). → Separate vibrancy/content curves on effective cover:
   default editor ≈0.92 dark / 0.94 light, chrome ≈0.84/0.88;
   max glass editor ≈0.80/0.86; slider 0 solid. After: MindVault Default
   Dark Glass over white text 9.98, muted 5.79 (was 5.96/2.86).
3. Muted/faint ink under floor in every family. → Ink floors
   (muted ≥0.70, faint ≥0.52); a11y worker additionally ships
   `Ink::ACCESSIBLE`. Remaining sub-4.5 muted is palette-intrinsic
   (Solarized Light body text itself 4.13:1).
4. Dark input plate became a white slab in glass. → Washes stay
   washes (α≤0.12); dialog/overlay/raised alphas derive from
   content opacity.
5. Hairlines/state washes vanished over backdrops. → Glass double
   ink, capped (border ≤0.30, active ≤0.26).
6. Theme cards lied (current theme's colours, glass previewed
   opaque). → Preview as installed, painted in preview colours,
   glass card translucent, hover ring in preview accent.
7. Empty-state hint used faint for a panel's only copy. → Muted.
8. Status bar had no fill (single translucent layer in glass). →
   Paints `sidebar_bg()`; opaque tone unchanged.
9. Glass detection by name substring. → Def's `glass` flag; slider
   copy states compositor-blur dependence.

Deferred (W14 / recorded): typography tokenisation (387 hardcoded
`text_size` sites bypass the font-size slider), icon-size tokens,
family-intrinsic contrast (Solarized, Tokyo Night Light, Ayu Light
accent, syntax comments — upstream palettes), PDF `minimal` ≈
`default` (upstream markdown2pdf config). Roadmap **Glass/native
window chrome** and **Appearance settings** deliberately NOT
ticked: vibrancy/blur is wired, but system accent colour and
native menus are not (W12 platform).

## Accessibility, motion, diff/history (worker: a11y)

1. A11y tree nearly empty for chrome (408 `on_click`, zero
   role/label in app). → Bezel catalog controls carry role+name
   (+selected/toggled): buttons, segmented, swatch/picture/select,
   `shell::icon`/`caption_button` humanised names, settings
   switches (Switch role), diff/history chips + commit rows +
   load-more, explorer git badge tooltip+name. Automation tree
   test added.
2. Tab went nowhere between controls; no focus ring. → Traversal
   installed (see Keyboard; one mount kept at integration).
3. Reduced motion unreachable. → Settings → Appearance →
   Accessibility **Reduce motion** toggle, write-through, applied
   live + on startup; caret holds lit.
4. Faint text ~2:1. → `Ink::ACCESSIBLE` shipped in palettes +
   Brand default (muted ≥4.5:1, faint ≥3:1), with theme worker's
   ink floors.
5. Diff long lines unreachable (nowrap+ellipsis). → **Wrap**
   toggle in history + git-diff headers (persisted `diff_wrap`);
   unified diff gains word highlights (split already had them).
6. Git merge conflict: no banner, markers mangled. → Conflict
   banner with "Open Git panel".
7. Non-git history text-only. → "Initialise repository" CTA.
8. Minor: staged/unstaged badge ●/○ unexplained → legend/tooltip.

Deferred: per-control tab stops for all 408 div-buttons (named
tree + traversal is this wave's step), OS reduced-motion detection
(no gpui surface), diff expand-context / prev-next change /
search-in-diff / whitespace toggle / copy-hash.

## Integration notes (finisher)

- Union resolutions: nav+layout (virtualized tags + nav row
  tooltips/indent; responsive ribbon/inspector sizing + command
  tooltips + tab hotkeys; `guide_widths` + `MAX_INDENT_DEPTH`),
  settings+cmd (Commander canonical, legacy pins migrated;
  formatting bar inside dock pane; disabled-core-plugin filtering
  in palette/ribbon), settings+keys (one hotkey-filter
  implementation: focusable counted chips + text query + conflict
  names; focusable Commander toggles; narrow settings nav +
  focusable nav items), theme (shot overrides after restore +
  glass backdrop + keys focus entry), a11y+keys (single traversal
  mount + modal traps; Accessibility settings group without
  duplicating fonts/theme sections).
- Roadmap: only complete items ticked. Glass/native chrome and
  Appearance remain open (above); settings partials (About,
  slow-startup) remain open with notes.

## Deferred summary for W14 (polish) / W12 (platform)

- W14: typography + icon-size tokens; per-control tab stops for
  remaining div-buttons; family-intrinsic contrast calls; diff
  expand-context/search/whitespace/copy-hash; macro
  recording/editing/hotkeys; palette `Category: Title`; graph
  hover-dim/label-fade parity (roadmap, W11-tagged, not done).
- W12: system accent colour, native menus/window frame, custom
  app icon, settings in own window, `mindvault://` URI handler,
  create-in-popout, check-for-updates/changelog.
