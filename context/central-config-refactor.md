# Central config/theme refactor — audit + plan

MD 2026-12-26: "refactor our app for central source of theme and
configs instead of hardcoded values… show them in settings…
description to dedicated ? icon… change should be live, dont
require restarting". Trigger: line height hardcoded 1.5, no setting.

## Audit (2026-12-26, main 80b6064, app/src + crates/, non-test .rs)

| Category | Sites before | Where |
|---|---|---|
| `theme.*` token uses (already central) | 2,615 | app 1,849, ui 347, markdown 217 |
| `px(N)` literals | 2,545 | app 1,992, ui 293, markdown 153 |
| Hex colours | 298 | app 169 (mostly user_themes/platform/iconize palettes), markdown 48, theme 40 (theme definitions = the central source), ui 29 |
| `rgb/hsla` literals | 105 | theme 50 (definitions), app 18, ui 12, terminal 10 (ANSI palette) |
| Duration literals | 126 | app 82, vault-sync 25 (protocol timing — stays), ui 12 |
| Radius literals | 67 | app 52, markdown 13 |
| `.text_size(px(N))` literals | 41 | app 30, diff_view 9, markdown 2 |

Already central before this patch: `Theme` (colours, surfaces,
corner curve, glass), `Typography` metrics ladder, `ui_tokens`
chrome text/icon sizes, `FontSettings` (families/sizes/zoom/icon
scale, persisted + live), settings store (write-through), custom
theme sliders, MCP `settings_set` dotted keys over the same files.

## Migrated in this patch

- **Central registry** `app/src/config_registry.rs`: typed
  declarations (id/label/description/range/step/default) for
  numeric appearance settings, extending `FontSettings` — no
  parallel store. Settings rows + ? tooltips + search derive
  from it; values persist as `fonts.*` (MCP-visible), apply live
  to every open editor, defaults = old hardcoded values exactly.
- **Line height** 1.2–2.2 step 0.05 default 1.5 (was hardcoded
  in `Typography`), live in Reading/Live Preview/Block/Source.
- **Paragraph spacing** (1.0em), **list spacing** (0.35em),
  **heading spacing** (×1.0): were hardcoded em tokens in
  `Typography::block_gap/list_gap/heading_*`; now
  `DocumentTypography` fields with Settings steppers, live.
- **Icon size** row now registry-generated (same value/range).
- **Chrome text sizes**: remaining `.text_size(px(N))` literals
  in app/src (30 sites, 6 files + settings 26px) → `ui_tokens`
  rungs, values identical. Left: 2 canvas zoom-scaled sizes
  (computed, not constants).
- **Settings ? icons**: every `setting_row` (129 call sites),
  disclosure rows, group headers and font-slot rows — inline
  description text removed, description preserved verbatim in
  the ? tooltip; search still matches by title/group/keywords.
- **Settings search jump**: result click / Enter opens the tab,
  expands disclosure sections, scrolls the exact row into view
  (row anchor canvas + content scroll handle), highlight flash.
- **Inline title**: frameless plain heading text (h1 metrics
  from central typography), click edits in place, Enter/blur
  renames file, Esc cancels — no input box.
- **Vault switcher**: status-bar/ribbon click opens an anchored
  dropdown (recent vaults, current checked, remove-from-list,
  Open/Add vault), not the Settings modal.

## Stays hardcoded, deliberately (not settings)

- Protocol/crypto/file-format constants: vault-sync wire timing
  and chunk sizes, Noise/handshake params, `.todo` schema,
  update manifest shape, MCP tool schemas.
- Palette definitions themselves: theme definitions in
  `crates/theme`, terminal ANSI palette, mermaid/chart series
  palettes, iconize colour choices — these *are* the central
  definitions users pick from; exposing every swatch as a
  setting is not a user need.
- Layout geometry: pane widths, row heights, hit boxes
  (`px(N)` bulk). Tokenising all 2,545 is churn with regression
  risk; migrate per-surface when a surface is next touched, or
  when MD wants that knob in Settings.
- Math/animation constants inside renderers (graph physics,
  easing curves in `crates/motion`).

## Remaining clusters (honest list, next slices)

1. `px(N)` layout literals by surface (settings/modal/shell
   first — they share the most values).
2. Radius literals → `theme::corner::radius` everywhere
   (67 sites; some already route through it).
3. Duration literals in app (82) → motion tokens, except
   debounce/poll intervals that are behaviour, not feel.
4. diff_view/markdown text-size literals (11) → their crates'
   token modules.
5. Hex colours in app outside palette modules (~60) → theme
   tokens case by case (some are brand/file-type colours).

## Live / restart audit

Every Settings control writes through and applies live except:
- **Window frame style** (own titlebar vs OS frame): window
  decorations are chosen at window creation; applies to new
  windows/restart. Genuinely cannot restyle a live window
  cross-platform today.
- **Custom app icon**: writes the desktop entry/launcher icon;
  the OS shell caches it — restart of the shell may be needed.
  Not an app restart.
- **MCP `settings_set`**: writes the same files; a running GUI
  picks changes up on next launch/vault reload (documented in
  the tool description) — live-apply from MCP is a follow-up.
- App updates restart only on MD's explicit "Restart now".

## No-break gates

Defaults identical (registry defaults == old constants, pinned
by tests), existing config files load unchanged (new fields
serde-default), full tests + clippy, screenshot matrix
(settings tabs + ? tooltip, line height 1.5 vs 1.9, search
jump, inline title rest/editing, vault dropdown, dark+light).

## Layout-literal migration (2027-01-02, `muse/central-config`)

The `px(N)` bulk (remaining cluster 1 above, plus radius/font
clusters 2/4) is migrated. Counter: `script/layout-literals.py`
(scope `app/src` + painting crates, excluding token definitions,
vendored Bezel, `crates/icons` which has no theme dependency,
test modules and examples). Before: 2,795 literals (spacing
1,928, width 284, length 245, height 177, radius 92, size 34,
font 25, border 10). After: 0 literals, 2,795 token uses.

Tokens live in `crates/theme/src/layout.rs` (`theme::layout`),
category rungs with the value in the name (`SPACE_8`,
`RADIUS_6`, `TEXT_12_5`, `HEIGHT_28`, `WIDTH_240`, `SIZE_14`,
`BORDER_1`, `LENGTH_320`, `RADIUS_PILL`), exact values of the
literals they replaced — default density paints bit-identical
layout (before/after headless screenshots dark+light).
Radius rungs deliberately do not route through the corner-curve
transform: those sites never did, and doing so would change the
default look; curve-following corners use `Theme::*_radius()`.

New registry citizen: **Interface density** (80–125%, default
100%, `fonts.layout_density`, serde-default so old configs load
unchanged). Chrome spacing (`app`, `crates/ui`) reads
`theme::layout::space_*()`, which multiplies the rung by the
density, stamped wherever fonts apply — Settings stepper is
live, no restart. Document rendering uses the `SPACE_*`
constants so note layout never moves with chrome density.

Still literal, deliberately: token definition files themselves
(`crates/theme`, `app/src/ui_tokens.rs`), `crates/icons` (1 site,
no theme dependency), test modules, and non-`px()` geometry
(fractions, ratios, physics/easing constants).
