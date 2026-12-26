//! Theme registry: adding a theme = one entry here + its ornament
//! painter in `tracery.rs` (or a new module registered in grow).
//!
//! Forms/palettes follow upstream's theme files
//! (`florilegium-theme-{geometric,math,shells,glass,chemistry}.lua`):
//! every theme is the same Delft ink ramp (`tone(0)` navy ..
//! `tone(1)` mist) with copper kept as a rare accent — themes differ
//! in *form*, not hue. Where each theme is drawn today:
//!
//! - Species: `flora.rs` plants/visitors (the garden itself).
//! - Geometric: flat-facet leaves/flowers in `flora.rs`, crystals
//!   (`Painter::crystal`) in `tracery.rs`. Upstream is flat tones
//!   with white seams and no wash anywhere; flora still washes.
//! - Math: sine-lens leaves in `flora.rs`, golden-spiral ornament
//!   in `grow.rs`. Upstream is mostly drawn glyphs/figures
//!   (integrals, matrices, fractals) with no plant at all.
//! - Shells: `shells.rs` (own layout in `grow.rs`).
//! - Glass: glassware ornaments (`Painter::glass_shard` — vessels,
//!   ampoules, capillary coils) in `tracery.rs`; upstream grows the
//!   whole plant as glass tubing/vessels, flora stems still plant.
//! - Chemistry: glassware/molecules/atoms (`Painter::molecule`) in
//!   `tracery.rs`; upstream is separate figures with paper around
//!   them and no plant, grow still mixes in flowers.
use crate::Theme;

pub struct ThemeDef {
    pub theme: Theme,
    pub label: &'static str,
    pub id: &'static str,
    /// One-line description for settings UI, upstream's own summary.
    pub blurb: &'static str,
    /// What the theme's ornament painter draws in free discs.
    pub ornament: &'static str,
}

pub const REGISTRY: &[ThemeDef] = &[
    ThemeDef {
        theme: Theme::Species,
        label: "Species garden",
        id: "species",
        blurb: "Genome-sampled plants, visitors and shells in Delft blue",
        ornament: "flowers and leaf clusters",
    },
    ThemeDef {
        theme: Theme::Geometric,
        label: "Geometric",
        id: "geometric",
        blurb: "The same plant cut from flat shapes with straight edges",
        ornament: "Platonic crystals, flat-shaded like cut stones",
    },
    ThemeDef {
        theme: Theme::Math,
        label: "Math",
        id: "math",
        blurb: "Mathematical figures scattered largest-hole-first",
        ornament: "golden spirals",
    },
    ThemeDef {
        theme: Theme::Shells,
        label: "Shells",
        id: "shells",
        blurb: "Shells and sea things along a branching shore",
        ornament: "spiral and bivalve shells",
    },
    ThemeDef {
        theme: Theme::Glass,
        label: "Glass",
        id: "glass",
        blurb: "The plant blown in glass: tubing stems, flask flowers",
        ornament: "flasks, ampoules and capillary coils",
    },
    ThemeDef {
        theme: Theme::Chemistry,
        label: "Chemistry",
        id: "chemistry",
        blurb: "The laboratory: glassware, molecules and atoms",
        ornament: "glassware, ball-and-stick molecules, atoms",
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_covers_every_theme_once() {
        assert_eq!(REGISTRY.len(), Theme::ALL.len());
        for theme in Theme::ALL {
            let hits: Vec<_> = REGISTRY.iter().filter(|d| d.theme == theme).collect();
            assert_eq!(hits.len(), 1, "{}", theme.id());
            assert_eq!(hits[0].id, theme.id());
            assert_eq!(hits[0].label, theme.label());
        }
    }
}
