# Icon size scaling

MD (2026-12-24): icons must NOT change size on Ctrl + / Ctrl − —
it looks ugly. (Reverses the 2026-12-23 compose-with-zoom
behaviour.) Only the user's icon-size setting sizes chrome icons.

## Behaviour

- **Ctrl/Cmd + / − / = / 0** zoom the document only; chrome
  icons stay exactly as set, even at 500% zoom.
- **Settings → Appearance → Fonts → Icon size** is a stepper,
  75–150% in 5% steps, default 100%, applied live and persisted
  (global, with the font settings in `fonts.rs`).
- `scale = clamp(user, 0.75, 1.50)` — no zoom factor anywhere.

## What scales, what does not

Scales (with the setting): all app chrome — ribbon, explorer
(incl. file-type icons), tabs, toolbar/titlebar, menus, status
bar, settings, panels, palette, editor block/fold handles.
Icon-button hit boxes scale too, clamped (never below 87.5% of
nominal, never above 150%).

Does not scale: document content — mermaid/canvas/excalidraw
drawings and callout glyphs inside a note belong to the
document, which scales with its own font size/zoom. Window
traffic-light marks, toggle/slider knobs, colour swatches and
group dots are platform/control geometry, not icons.

## Implementation

- `crates/theme/src/icon_scale.rs` — the user factor as a
  process-wide mirror, like the base-radius mirror;
  `size(nominal)` is the one funnel. No zoom input exists.
- `app/src/fonts.rs` — `FontSettings.icon_scale` (persisted,
  sanitised to 5% steps), `effective_icon_scale()`,
  `apply_icon_scale()` (stamps the user factor only).
- Glyph sites route through `theme::icon_scale::size(..)`
  (ui/editor components, `theme.icon_at`), the app's
  `ui_tokens::icon_*()` functions (nominal size in the name =
  size at 100%), and `ui_tokens::icon_box(..)` for hit boxes.
- Screenshot seeds: `SHOT_ICON_SCALE=<percent>`,
  `SHOT_ZOOM=<points>` (in memory only, never persisted).
