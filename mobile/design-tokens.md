# Mobile design tokens (measured from MD reference screenshots, 2026-12-25)

Reference device 945x2048 (~360dp wide, scale ~2.625). Colors sampled
from pixels; sizes converted px/2.625 and snapped to a 4/8 grid.
Claude-like neutral system, MindVault identity (no logo/trademark copy).

## Color (dark default)
- bg `#0b0b0b` · drawer `surface_low #111111` · composer/container `#191919`
- grouped card/row `surface #1f1f1f` · top disc/search `surface_high #2f2f2f`
- selected pill `secondary_bg #2b2b2b` · border `#2a2a2a`
- text `#f5f5f5` · secondary `#9c9c9c` · accent clay `#da7757` (sparing)
## Color (light)
- bg `#fafafa` · card `#ffffff` · container `#f0f0f0` · disc `#e8e8e8`
- text `#1f1f1f` · secondary `#6b6b6b` · accent `#c15f3c`
## Geometry (dp)
- screen padding 16 · group gap 12-24 · row padding 16
- card radius 24 · sheet radius 28 · search/composer pill radius full, h 52-56
- top circular button 44, icon 22 · bottom icon 22-28, selected pill 64x44
- settings row min-h 52, label 15, icon 20 · note row min-h 64 (title 15 + excerpt 12.5)
- drawer/plain row min-h 48, label 15 · title 22 medium · body 15 · caption 12-13
- bottom bar: no background, icons only, selected = dark pill only
