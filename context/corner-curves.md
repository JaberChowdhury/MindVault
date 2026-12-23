# Corner curves G0–G3 (default G2)

Settings → Appearance → Corners. Persisted global `corner_curve`
(`g0|g1|g2|g3`, default `g2`), applied live.

- **G0** sharp, **G1** circular arc, **G2** curvature-continuous
  squircle (superellipse n=4), **G3** smoother (n=6).
- Geometry + continuity proofs: `crates/theme/src/corner.rs`
  (`CornerCurve`, `corner_points`, `curvature`, tests: G1 curvature
  jumps 0→1/r at the edge join, G2/G3 ramp from 0).
- Application: every `.rounded(..)` site in app/ui/editor and every
  theme radius token routes through `theme::corner::radius(r)`.

## Honest limit

bezel-gpui 0.4.1 paints styled quads (bg/border/shadow/clip/image)
with a circular-arc SDF in its wgpu/metal/d3d11 shaders and exposes
no corner-shape parameter; glass backdrop blur and native materials
also take a circular radius. So app-wide, `radius(r)` maps the
nominal radius to the circular radius matching the superellipse's
diagonal inset (G2 ×1.28, G3 ×1.45, G0 = 0, G1 = r): the fuller
squircle silhouette everywhere, exact at G0/G1, but the painted arc
stays circular until bezel-gpui grows a shape parameter (then only
`corner::radius` + the quad call sites need revisiting). Path-painted
surfaces (Settings preview swatches) draw the true superellipse.
Markdown/canvas/mermaid diagram shapes keep their own geometry —
they are document content, not app chrome.
