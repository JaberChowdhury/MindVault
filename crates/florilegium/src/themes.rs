//! Theme registry: adding a theme = one entry here + its ornament
//! painter in `tracery.rs` (or a new module registered in grow).
use crate::Theme;

pub struct ThemeDef {
    pub theme: Theme,
    pub label: &'static str,
    pub id: &'static str,
}

pub const REGISTRY: &[ThemeDef] = &[
    ThemeDef { theme: Theme::Species, label: "Species garden", id: "species" },
    ThemeDef { theme: Theme::Geometric, label: "Geometric", id: "geometric" },
    ThemeDef { theme: Theme::Math, label: "Math", id: "math" },
    ThemeDef { theme: Theme::Shells, label: "Shells", id: "shells" },
    ThemeDef { theme: Theme::Glass, label: "Glass", id: "glass" },
    ThemeDef { theme: Theme::Chemistry, label: "Chemistry", id: "chemistry" },
];
