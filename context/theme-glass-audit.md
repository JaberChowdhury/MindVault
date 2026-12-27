# Theme & glassmorphic audit (Wave 11)

MD-flagged deep audit of the glass theme and every bundled family.
Method: `cargo run -p markdown-editor --example theme_audit`
measures all 94 theme defs (29 families) as installed
(`build_custom` + `brand_for` + `Brand::apply`): WCAG contrast of
text/muted/faint/dim/accent/danger/warning/success/syntax-comment
over the content stack, sidebar stack, dialog (scrim + overlay)
and input plate. Glass is composited over white, black, mid-grey
and saturated blue/yellow backdrops with **no blur assumed** —
the worst case a compositor without behind-window blur presents;
blur only moves a backdrop toward its local average, never past
these extremes. Screenshots: `wave11-shots/theme-before-*.png` /
`theme-after-*.png` (every def, same seed vault, 1440×900;
`SHOT_THEME` selects the def, `SHOT_BACKDROP` paints a desktop
behind the window since the headless capture is opaque).

## How glass actually composites

- The shell paints **two layers everywhere**: root `window_bg`
  (vibrancy tone at `vibrancy_alpha`) under `sidebar_bg` (same
  again) in the chrome, or under `content_bg` (bg at
  `content_opacity`) in the editor. Effective cover is
  `1-(1-v)²` / `1-(1-v)(1-c)`, not the slider alpha.
- Linux: the window is client-decorated and transparent; a glass
  theme sets `WindowBackgroundAppearance::Blurred`, and GPUI's
  Wayland backend asks for `ext-background-effect` blur (KDE
  Plasma ≥6.7) or the older `kde-blur` protocol. Where neither
  exists (GNOME, X11, older compositors) glass is **plain
  translucency over the raw desktop** — no blur, full detail
  behind text. `window_blur` (60) is macOS-only; the compositor
  picks the radius on Linux. Bezel's `behind_window_blending()`
  returns false on Linux, but MindVault forces `Vibrancy::On`
  for glass defs, which is what makes KWin blur reachable at
  all; the fallback cost is the unblurred case, so the alphas
  are tuned to stay readable there.
- Perf: in-app paint is identical (same quads, alpha differs).
  The cost is compositor-side: a full-window blur pass plus
  blending every frame the window damages, and no opaque-region
  promise (client frame ⇒ `set_opaque_region(None)` even for
  opaque themes). On integrated GPUs at 4K that is the most
  expensive thing the app asks for; it is opt-in per theme and
  the stats overlay (SHOT_STATS shots) is the way to see it on
  real hardware — headless lavapipe FPS is not representative.
  Reduce-transparency fallback = pick the non-glass def or
  slider 0 (now honestly solid).

## Ranked papercuts (before → fix)

1. **Headless light quirk**: `SHOT_APPEARANCE=light` rendered the
   persisted dark theme — restore reinstalled the saved theme
   over the shot override, and there was no way to photograph a
   named theme at all. Fixed: `SHOT_THEME` /
   `SHOT_GLASS_OPACITY` install after restore, win over
   persisted state, and `persist_state` stands down while an
   override is in force.
2. **Glass editor too transparent**: one alpha for chrome and
   editor (0.51 dark at default 65) ⇒ editor cover 0.76, muted
   text 2.86:1 over a white backdrop (MindVault Default Dark Glass),
   body text as low as 2.30:1 (Solarized Dark Glass over
   white), accent links 1.31:1 (Sentry Dark Glass over white).
   Fixed: separate vibrancy/content curves tuned on effective
   cover — default editor ≈0.92 dark / 0.94 light, chrome
   ≈0.84 / 0.88; max glass editor still ≈0.80 / 0.86; slider 0
   is solid (was 0.90). Light runs heavier than dark.
3. **Muted/faint ink under floor in every family**: AppKit
   alphas (muted 0.55/0.50, faint 0.25/0.26) on family
   backgrounds measured muted 2.0–3.6:1, faint 1.7–2.6:1
   opaque, worse over glass. Fixed: ink floors in `brand_for`
   (muted ≥0.70, faint ≥0.52). Remaining sub-4.5 muted rows are
   families whose body text itself is <4.5:1 (Solarized Light
   text 4.13:1) — palette-intrinsic, no alpha fixes them.
4. **Dark input plate became a white slab in glass**:
   `input_bg` is a white wash (α≈0.03) in dark families; the
   old curve raised it to α≈0.38 (input text 2.2:1 over white).
   Fixed: washes stay washes (α≤0.12), opaque plates (light)
   take plate alpha. Dialog/overlay/raised/card alphas now
   derive from content opacity (dialog text was 3.2:1 worst).
5. **Hairlines/state washes vanish over backdrops**: border
   1.10–1.20:1 even opaque; hover/active washes calibrated for
   an opaque field. Fixed in glass: double ink, capped
   (border ≤0.30, active ≤0.26).
6. **Theme cards lied**: card text took the *current* theme's
   colours, so light families were pale-on-pale (≈1.5:1) in a
   dark UI; glass cards previewed opaque; hover wash stranded
   the label. Fixed: preview as installed (Brand applied),
   card painted in preview colours, glass card bg is
   `sidebar_bg()` translucent over the settings surface, hover
   rings in the preview accent, active name semibold.
7. **Empty-state hint role**: `shell::hint` used faint for a
   panel's only copy; `theme.empty_state` uses muted. Aligned
   to muted.
8. **Status bar had no fill**: Bezel's `status_bar` paints no
   background, so in glass the muted counts sat on the root's
   single translucent layer over the raw desktop. Now paints
   `sidebar_bg()` (chrome cover); opaque tone unchanged.
9. **Glass detection by substring**: settings used
   `theme_name.contains("Glass")`; now the def's `glass` flag.
   Slider copy now states the compositor-blur dependence.

## Not fixed here (recorded)

- **Typography**: 387 hardcoded `text_size(px(..))` sites in
  `app/src` (144×12, 111×11, 82×13 — Bezel Callout/Subheadline/
  Body sizes) bypass `set_base_text_size`, so the custom-theme
  font-size slider moves editor/role text but not most chrome.
  Converting is mechanical but changes line boxes everywhere;
  it wants its own wave with per-pane screenshot review.
- **Icon sizing**: shell icons 32×32 (ribbon 34×32), caption
  24×24 with 14px glyph, tree/file icons 12–16px mixed. No
  single token; alignment reads fine in shots, sizes drift by
  pane. Same mechanical-token treatment as typography.
- **Family-intrinsic contrast**: Solarized (text 4.13–4.75:1),
  Tokyo Night Light (4.52), Ayu Light accent 2.29:1, syntax
  comments 2.3–2.5:1 in One/Nord/Solarized — upstream palette
  choices; changing them rebrands the family. The a11y worker
  owns the call.
- **PDF `minimal` ≈ `default`**: both names pass through to
  markdown2pdf's bundled config (`load_config_strict_with_
  overrides`); the similarity is upstream config, not app code.
  Not trivially fixable here without forking the PDF themes.
- **System accent / native menus** (roadmap Glass/native
  chrome, Appearance settings): still open. Vibrancy/native
  blur is wired (above); accent-from-system and native menus
  are not.

## Numbers

Before (glass slider 65): see `theme-audit-before.txt/csv` in
wave11-shots. Headlines: MindVault Default Dark Glass over white — text
5.96, muted 2.86, faint 2.30, sidebar muted 3.00, border 1.14;
MindVault Default Light opaque — muted 3.63, faint 2.55.

After (same slider/backdrops, `theme-audit-after.txt/csv`):
MindVault Default Dark Glass over white — text 9.98, muted 5.79, faint
3.94, sidebar muted 5.09, border 1.41; MindVault Default Light Glass over
black — text 12.46, muted 5.18, faint 3.12, sidebar muted 4.59,
border 1.43; MindVault Default Light opaque — muted 5.56, faint 3.25.
Rows under floor across all defs/backdrops: content text
23 → 14, muted 230 → 67, faint 204 → 76, dialog text 18 → 12,
input text 22 → 10. The remaining failures concentrate in
Solarized/Tokyo Night Light (body text itself <4.5:1) and in
accent/semantic/syntax-comment tokens that are palette-intrinsic
(accent 122 rows, comment 260 rows under 4.5:1 — comments are
deliberately de-emphasised in every upstream palette).

Verification: `cargo test -p markdown-editor --lib themes::`
14 passed (incl. glass curve/plates/ink-floor/shot-override
tests); `./script/clippy -p markdown-editor` clean. Both ran in
a private CARGO_TARGET_DIR: the shared target was contaminated
mid-wave by a parallel worker's `WikilinkSuggestion` change
(different lock file), which broke unrelated builds with a
missing-field error. Laptop was reachable and idle at wave
start, unreachable later (SSH banner timeout), so no real-GPU
blur/FPS numbers: the stats-overlay shots are lavapipe and only
prove the overlay renders in glass.
