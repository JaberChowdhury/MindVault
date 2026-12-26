# `.todo` board design specs (v2)

Numeric specs for rendering a `.todo` board — the format itself is
[todo-format.md](todo-format.md). Numbers, not adjectives: every size
below is in logical px at 100% and is a target to paint and to
screenshot-verify (dark + light, glass + non-glass, compact +
comfortable, fresh real board content). Where a number already ships
(column floor, ghost opacity, colour stripe) it is marked *(current)*;
the rest is the v2 target the board UI is built to.

## Principles

- **Theme tokens only.** Surfaces, text, borders, accent, danger,
  warning, success, ring and drop-target colours come from the active
  theme (`surface`, `surface_card`, `surface_raised`, `text`,
  `text_muted`, `text_faint`, `border`, `border_strong`, `accent`,
  `danger`, `warning`, `success`, `ring`, `drop_target`). No
  hard-coded surface/text hex anywhere on the board, so every bundled,
  custom and file theme — dark, light and glass — stays readable.
  Stored user colours (card/column `color`, `cover`, `background`
  `#hex`) are the only raw hues, and they are always tinted/clamped
  as specified below, never painted at full strength over text.
- **Cards match the app's theme surfaces; accent is a small extra.**
  A card is `surface_card` with a 1px `border`, not an accent-tinted
  panel. Colour appears as a 3px edge, a 6px cover strip, a 20px chip
  or an 8px dot — never as a full card fill.
- **G2 corners, central radius.** Corner *curvature* is the theme's
  G2 default (G0–G3 selectable in Settings); the radii below are the
  nominal G2 values. Do not fake curvature by inflating radius.
- **Density is per-board data** (`density` in the file, omitted =
  comfortable). Switching density repaints live and writes only that
  one field; it never reorders or resizes columns.
- **Icon size from Settings only.** Glyph sizes below are nominal at
  100% icon scale and scale with the icon-size setting; document zoom
  never moves board chrome. Text sizes are the `ui_tokens` ladder
  (caption 10, label 11, small 12, body 13, subhead 14).
- **Contrast floors.** Body/meta text ≥ 4.5:1 against its painted
  surface in both appearances; non-text indicators (edges, dots,
  rings, placeholder borders) ≥ 3:1. Tinted text is lightness-clamped
  like the existing `strong()` helper: HSL lightness 0.45–0.72 on
  dark, 0.32–0.58 on light, saturation floored at 0.35.

## Board and column layout

| Element | Spec |
| --- | --- |
| Column width | Flex to fill the pane, floor **280px** *(current)*; below that the board scrolls horizontally, columns never squeeze narrower |
| Column gap | 12px |
| Board padding | 16px sides/top, 12px bottom |
| Column padding | 10px sides, 10px bottom; header owns its own padding (below) |
| Column radius | 16px, G2 |
| Column surface | `surface` at 100% (non-glass); glass: see Glass |
| Column border | 1px `border` |
| Card gap inside column | 8px comfortable, 6px compact |
| Column scroll | Own vertical scroll per column; 12px bottom inset so the last card clears the column edge; scrollbar thumb 8px wide, radius 999, `text_faint` at 35% alpha, 55% on hover |
| Add-card row | Full column width, height 32px, radius 10px, dashed 1px `border`, `text_muted` 12px label; hover: `element_hover` fill, `border_strong`, `text` label |
| Collapsed column | 44px wide rail, title rotated, count pill centred; expanding restores the flex width (no stored width) |

Low-resolution rule: at the 280px floor with 4+ columns the board
scrolls sideways; header actions (menu, add) stay 28px targets and
the title truncates with ellipsis — layout never overlaps and
performance (per-column card cap + show-more) is unchanged.

## Column header: count and WIP pills

| Element | Spec |
| --- | --- |
| Header height | 36px, padding 8px 12px 6px 12px, gap 6px |
| Column colour dot | 8px circle, full-strength clamped colour; absent colour = no dot (no grey placeholder) |
| Title | 13px semibold, line-height 18px, `text`, single line, ellipsis |
| Count pill | Height 20px, min-width 24px, padding 0 7px, radius 999, 11px semibold, `text_muted` on `surface_raised`; shows visible (non-archived) card count |
| WIP pill | Height 20px, padding 0 7px, radius 999, 11px semibold, text `count/limit` (e.g. `3/2`); replaces the plain count pill when `wip_limit` is set — never both |
| WIP at limit | Fill `warning` at 16% alpha (light) / 20% (dark), text clamped `warning`, border 1px `warning` at 35% alpha |
| WIP over limit | Fill `danger` at 16% / 20% alpha, text clamped `danger`, border 1px `danger` at 40% alpha; header only — the column body is not tinted red |
| WIP under limit | Neutral like the count pill |
| Header buttons | 28×28px hit box, radius 8px, 14px glyph, `text_muted`; hover `element_hover` + `text`; focus ring (below) |
| Sticky behaviour | Header stays pinned while its column scrolls; pinned header gets the glass treatment below so cards slide under it legibly |

## Cards and density

| Element | Comfortable (default) | Compact |
| --- | --- | --- |
| Card padding | 12px sides, 10px top/bottom *(current ghost)* | 10px sides, 7px top/bottom |
| Card radius | 12px, G2 (`panel_radius`) | 12px, G2 |
| Internal gap (title → description → chips → meta) | 6px | 4px |
| Title | 14px semibold, line-height 18px, max 3 lines | 13px semibold, line-height 17px, max 2 lines |
| Description preview | 12px, line-height 16px, `text_muted`, max 3 lines | 12px, line-height 16px, max 2 lines |
| Chips row | Gap 5px, wraps | Gap 4px, wraps, max 2 rows then `+N` |
| Meta row height | 22px | 20px |
| Meta text / glyphs | 11px `text_muted`, 13px glyphs, item gap 10px | 11px, 12px glyphs, item gap 8px |
| Cover image height | 96px | 64px |
| Avatar | 24px | 22px |
| Rest shadow | `0 1px 2px` black 6% (light) / 24% (dark) | Same |

Meta row contents, left to right, each omitted when absent (no empty
slots, no placeholder icons): progress (`done/total` + bar, below),
subtask count, estimate/tracked (`1h 20m`; running timer gets a
pulsing 6px `success` dot, 1.2s period, static under reduced
motion), blocked-by (link-off glyph + open-blocker count, `warning`
text when > 0), recurrence (repeat glyph), note link (note glyph,
28px hit box), due pill, avatar pinned right. Archived/completed
cards: title `text_muted`, no edge, no hover lift.

Progress bar: height 4px, radius 999, track `text_faint` at 20%
alpha, fill `accent`; full width of the card content box, 4px below
the chips row; hidden when total = 0; fill `success` at 100%.

## Cover strip

| Cover kind | Spec |
| --- | --- |
| `#hex` colour | **6px** full-bleed strip across the card top, top corners inherit the card's 12px G2 radius, bottom corners square; colour clamped (lightness 0.45–0.72 dark / 0.32–0.58 light) |
| Image path | Full-bleed image at the density height above (96/64px), `cover` crop centred, same corner treatment; 1px `border` hairline under the image |
| Missing/unreadable image | No strip, no broken-image glyph, card layout identical to no-cover |
| Cover + priority edge | Both paint: strip on top, edge down the left; the edge starts below the strip (inset = strip height + 4px) |

## Label chips

| Element | Spec |
| --- | --- |
| Height / padding | 20px, padding 0 7px |
| Radius | 6px (chips are squarish; pills are for counts/dates) |
| Text | 11px medium, single line, max-width 120px, ellipsis |
| Fill | Label hue at 14% alpha (light) / 18% (dark) over the card surface; labels without a known hue use `accent` |
| Border | 1px, same hue at 24% alpha |
| Text colour | Clamped hue (contrast rules above) — never white-on-tint, never raw hue on light |
| Overflow | `+N` chip, identical box, neutral `surface_raised` fill, `text_muted` text |

## Due pill and the overdue coral

| Element | Spec |
| --- | --- |
| Box | Height 22px, padding 0 8px, radius 999, gap 4px |
| Text / glyph | 11px medium, 12px calendar glyph, format `Thu 24 Dec` *(current)* |
| Future | `surface_raised` fill, `text_muted` text, no border |
| Today | `accent` 14%/18% alpha fill, clamped `accent` text, 1px `accent` 30% alpha border |
| **Overdue** | **Coral**: base hue `#ff6b57`; fill coral at 16% alpha (light) / 20% (dark), border 1px coral at 40% alpha, text/glyph coral lightness-clamped (0.38–0.45 light, 0.62–0.72 dark) so it clears 4.5:1 on the tint in both appearances |
| Completed / archived | Neutral fill, `text_faint` text, no coral even if the date passed |
| Start + due set | Pill shows the due date; the range (`12 Dec → 24 Dec`) is in the tooltip/card modal, not squeezed into the pill |

Coral is reserved for overdue. It is not the accent, not the danger
token, and is not reused for priority, WIP or errors — those stay on
theme `danger`/`warning` so a custom theme can move them without
moving the overdue signal.

## Priority edge and card colour

| Element | Spec |
| --- | --- |
| Edge width | **3px** *(current colour stripe)*, radius 999 |
| Edge position | Absolute left 0, inset 10px top/bottom (below cover strip when present) |
| Urgent | `danger`, full strength |
| High | `warning`, full strength |
| Medium / Low / None | No edge (priority still in the card modal and sort) — no rainbow edges |
| Card `color` | Same 3px stripe in the clamped colour when there is no priority edge; when both are set the priority edge wins the stripe and the card colour demotes to an 8px dot before the title |

## Avatar initials

| Element | Spec |
| --- | --- |
| Size | 24px comfortable / 22px compact, circle |
| Initials | Max 2 letters (first + last word; one word = first two letters), 10px semibold, centred, uppercase |
| Fill / border | `accent` at 18% alpha over card surface, 1px `accent` at 30% alpha |
| Text | Clamped `accent` |
| Tooltip | Full assignee name; the avatar itself is not a button |
| Unassigned | Nothing painted (no empty circle, no `?` avatar on the board) |

One assignee per card in the format, so there is no avatar stack.

## Hover, focus, drag

| State | Spec |
| --- | --- |
| Card hover | Lift **−1px** (`translateY(-1px)`), shadow `0 6px 18px` black 10% (light) / 36% (dark), border → `border_strong`; 120ms ease-out; **no layout shift** — neighbours do not move |
| Card pressed | Lift 0, shadow back to rest, 60ms |
| Reduced motion | No lift, no timer pulse; shadow/border change still applies instantly |
| Focus-visible (card, header button, chip, pill-as-button) | **2px ring** in theme `ring`, offset 2px outside the element's radius (ring radius = element radius + 2px), plus rest shadow; ring contrast ≥ 3:1 against the column surface in both appearances (theme already pushes `ring` to ≥ 3:1 vs background) |
| Drag ghost | Full replica of the card at its exact source width *(current)*: cover, title, description, chips, meta, avatar, edge — not a label. Opacity **0.92** *(current)*, shadow `0 16px 40px` black 18% (light) / 44% (dark), radius 12px G2, rotation 0°, scale 1.0, cursor `grabbing` |
| Source card while dragging | Opacity 0.35, no shadow, no hover lift |
| Drop placeholder | Exact height of the dragged card, radius 12px, fill `drop_target`/`accent` at 8% alpha, border **1.5px dashed** `accent` at 55% alpha, no text inside; column gap is preserved around it so other cards displace smoothly (160ms ease-out) |
| Drop into empty/other column | Placeholder as above; target column border → `accent` at 45% alpha for the duration of the hover |
| Drag cancel | Ghost animates back over 160ms; placeholder collapses; no file write |

## Empty column

| Element | Spec |
| --- | --- |
| Box | Min-height 96px comfortable / 72px compact, full column content width, radius 12px G2 |
| Border / fill | 1px dashed `border`, transparent fill |
| Content | Centred: 20px glyph `text_faint`, 12px `text_muted` label ("No cards"), padding 16px, gap 6px |
| Filtered-empty (cards exist, filter hides all) | Same box, label "No matching cards", plus a 24px-high clear-filter text button, 12px `accent` |
| Drag-over | Fill `accent` 8% alpha, border 1.5px dashed `accent` 55% alpha (becomes the placeholder) |

## Board background: tint and gradient (theme-safe)

`background` in the file is a preset id (`tint-coral`,
`gradient-dusk`, …) or a `#hex`. It is a *hue suggestion*, never a
painted colour:

| Kind | Spec |
| --- | --- |
| `tint-*` preset | Preset hue mixed over theme `bg`: 7% alpha (light) / 11% (dark), flat fill |
| `gradient-*` preset | Linear, 135°, two preset hues at 10% → 4% alpha (light) / 14% → 6% (dark) over `bg`; no hard stops, no banding steps |
| `#hex` custom | Same as tint: hex hue at 8% (light) / 12% (dark) over `bg`; lightness of the result stays within 0.06 of `bg` lightness so text/column contrast is unchanged |
| Unknown preset id | No background (plain `bg`); value preserved in the file |
| Columns over background | Columns stay `surface` (or glass, below) — the background shows in the 12px gutters and board padding only, never behind card text |
| Switching appearance | Same stored value re-derives for dark/light; nothing is rewritten in the file |

## Column tint

| Element | Spec |
| --- | --- |
| Column `color` set | Column surface = `surface` with the colour at 8% alpha (light) / 12% (dark); border = colour at 22% alpha; header dot full clamped colour |
| Card surfaces inside | Unchanged `surface_card` — tint stops at the column, cards do not inherit it |
| Done column (no colour) | `success` at 5% (light) / 8% (dark) over `surface` |
| Colour + done | The explicit colour wins; done is already signalled by the header/checks |

## Glass

Applies only under a glass theme variant; non-glass is fully opaque
everywhere above.

| Element | Spec |
| --- | --- |
| Backdrop blur | **24px** radius, saturation 140%, applied once per column and once per pinned header — never per card (paint cost) |
| Column fill | `surface` at 72% alpha over the blurred backdrop |
| Pinned header fill | `surface` at 82% alpha, same blur, 1px bottom hairline `border` at 60% alpha |
| Card fill | `surface_card` at 92% alpha, no own blur — card text contrast is computed against this, not the backdrop |
| Chips/pills/avatar | Alpha fills above composite over the card fill; no extra blur |
| Border | 1px `border`; on glass add a 1px inner top highlight, white 8% (dark) / black 4% (light) |
| Fallback | If backdrop blur is unavailable, column/header alpha rises to 94% — never transparent-over-busy without blur |
| Board background + glass | Tint/gradient alphas unchanged; blur samples the tinted background, columns remain the legible layer |

## Swimlanes, calendar, timeline (v2 views)

| View | Spec |
| --- | --- |
| Swimlane header | Height 32px, padding 0 12px, 12px semibold `text`, count pill as column header, 1px `border` hairline below; lanes separated by 16px |
| Calendar cell | Min-height 88px, padding 6px, radius 10px G2, 1px `border_faint`; day number 11px semibold; today: 20px accent circle behind the number, `on_accent` text; card chips height 20px, 11px, radius 6px, max 3 + `+N` |
| Timeline bar | Height 22px, radius 999, `accent` 22% alpha fill, 1px `accent` 40% border, 11px label inside left, min-width 28px (one-day bar); overdue unfinished bar: coral fill/border as the due pill; row height 30px, row gap 4px |

## Verification checklist

A board change is not done from one screenshot. Check, with fresh
real content (labelled test board, not synthetic lorem):

1. Dark + light, glass + non-glass, compact + comfortable — same
   board, side by side.
2. Overdue coral pill, today pill, WIP at/over limit, priority edges
   (urgent/high/none), card colour + priority together, cover colour
   + cover image + missing image, avatar initials (two-word,
   one-word, unassigned), label overflow `+N`.
3. Hover lift with no neighbour shift, focus ring by keyboard only,
   drag ghost (full card) + placeholder + empty-column drop +
   cancel.
4. Board tint, gradient and custom `#hex` backgrounds in both
   appearances; column tint; unknown background preset falls back.
5. Narrow pane at the 280px column floor: horizontal scroll, header
   truncation, no overlap.
