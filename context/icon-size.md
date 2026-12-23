# Icon size scaling

MD (2026-12-23): icons should change with user intent, and with
Ctrl + / Ctrl − alongside the font size.

## Behaviour

- **Ctrl/Cmd + / − / = / 0** keep their existing meaning (document
  zoom in points, persisted), and now icons scale with the zoom
  factor proportionally — the Obsidian convention, where zoom
  scales the interface, not only the text. Ctrl+0 returns icons
  to the user's chosen size.
- **Settings → Appearance → Fonts → Icon size** is a stepper,
  75–150% in 5% steps, default 100%, applied live and persisted
  (global, with the font settings in `fonts.rs`). The row shows
  the effective percentage when zoom is also moving icons.
- The two compose multiplicatively:
  `scale = clamp(user × clamp(zoom_factor, 0.75, 1.50), 0.60, 1.90)`.
  The zoom contribution is clamped because the full zoom range
  (−8…+20pt on a 16pt base = 50–225% text) would shrink glyphs
  past legibility or blow them out of their hit boxes; within
  the clamp icons track zoom exactly.

## What scales, what does not

Scales: all app chrome — ribbon, explorer (incl. file-type
icons), tabs, toolbar/titlebar, menus, status bar, settings,
panels, palette, editor block/fold handles. Icon-button hit
boxes scale too, clamped (never below 87.5% of nominal, never
above 150%), so targets stay usable and the ribbon does not
balloon.

Does not scale: document content — mermaid/canvas/excalidraw
drawings and callout glyphs inside a note belong to the
document, which scales with its own font size/zoom. Window
traffic-light marks, toggle/slider knobs, colour swatches and
group dots are platform/control geometry, not icons.

## Implementation

- `crates/theme/src/icon_scale.rs` — the composed scale as
  process-wide mirrors (user factor, zoom factor), like the
  base-radius mirror; `size(nominal)` is the one funnel.
- `app/src/fonts.rs` — `FontSettings.icon_scale` (persisted,
  sanitised to 5% steps), `zoom_factor()`,
  `effective_icon_scale()`, `apply_icon_scale()`.
- `NotesApp::apply_zoom` stamps both factors — the funnel Ctrl
  +/−, Ctrl+0, the editor's own chords, the Settings stepper
  and restore all pass through.
- Glyph sites route through `theme::icon_scale::size(..)`
  (ui/editor components, `theme.icon_at`), the app's
  `ui_tokens::icon_*()` functions (nominal size in the name =
  size at 100%), and `ui_tokens::icon_box(..)` for hit boxes.
- Screenshot seeds: `SHOT_ICON_SCALE=<percent>`,
  `SHOT_ZOOM=<points>` (in memory only, never persisted).
