//! Apple HIG tokens the rest of Bezel was missing: elevation,
//! focus ring, control metrics and material roles in one place.
//! Values follow macOS HIG (materials, depth, focus, controls);
//! call sites name a role, never a number.

use gpui::{BoxShadow, Hsla, hsla, point, px};

use crate::{Appearance, Material, SurfaceStyle, Theme, paint::current_appearance};

/// Depth ladder. HIG: separation is contact shadow + ambient
/// shadow, stronger in light (white planes need it) than dark.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Elevation {
    Card,
    Popover,
    Dialog,
    Drag,
}

impl Elevation {
    pub fn shadows(self) -> Vec<BoxShadow> {
        let (y, blur, spread, a) = match self {
            Self::Card => (1.0, 4.0, 0.0, 0.10),
            Self::Popover => (8.0, 24.0, -4.0, 0.18),
            Self::Dialog => (16.0, 48.0, -8.0, 0.24),
            Self::Drag => (12.0, 32.0, -4.0, 0.28),
        };
        let a = match current_appearance() {
            Appearance::Light => a,
            Appearance::Dark => a * 1.6,
        };
        vec![
            // contact
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, a * 0.7),
                offset: point(px(0.0), px(y / 4.0)),
                blur_radius: px(blur / 4.0),
                spread_radius: px(spread / 2.0),
                inset: false,
            },
            // ambient
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, a),
                offset: point(px(0.0), px(y)),
                blur_radius: px(blur),
                spread_radius: px(spread),
                inset: false,
            },
        ]
    }
}

/// HIG keyboard focus: a 3pt accent ring outside the control,
/// not a recoloured hairline border.
pub struct FocusRing;

impl FocusRing {
    pub const WIDTH: f32 = 3.0;
    pub const OFFSET: f32 = 1.0;
    pub fn shadows(theme: &Theme) -> Vec<BoxShadow> {
        vec![BoxShadow {
            color: Hsla {
                a: 0.55,
                ..theme.ring
            },
            offset: point(px(0.0), px(0.0)),
            blur_radius: px(0.0),
            spread_radius: px(Self::WIDTH),
            inset: false,
        }]
    }
}

/// macOS control sizes (mini/small/regular/large), HIG metrics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlMetric {
    Mini,
    Small,
    Regular,
    Large,
}

impl ControlMetric {
    pub const fn height(self) -> f32 {
        match self {
            Self::Mini => 16.0,
            Self::Small => 20.0,
            Self::Regular => 24.0,
            Self::Large => 28.0,
        }
    }
    pub const fn pad_x(self) -> f32 {
        match self {
            Self::Mini => 6.0,
            Self::Small => 8.0,
            Self::Regular => 12.0,
            Self::Large => 14.0,
        }
    }
    pub fn radius(self) -> f32 {
        match self {
            Self::Mini | Self::Small => Theme::control_radius(),
            Self::Regular | Self::Large => Theme::button_radius(),
        }
    }
    /// Minimum pointer hit target around any glyph-only control.
    pub const HIT_TARGET: f32 = 28.0;
    /// 8pt spacing grid.
    pub const SPACE: [f32; 6] = [4.0, 8.0, 12.0, 16.0, 20.0, 24.0];
}

/// Which material a chrome role paints (HIG materials guidance:
/// thinner where content shows through, thicker where text sits).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaterialRole {
    Sidebar,
    Toolbar,
    Popover,
    Sheet,
    Hud,
}

impl MaterialRole {
    pub const fn style(self) -> SurfaceStyle {
        SurfaceStyle::Material(match self {
            Self::Sidebar => Material::Thin,
            Self::Toolbar | Self::Sheet => Material::Regular,
            Self::Popover => Material::Thick,
            Self::Hud => Material::UltraThin,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ladder_and_metrics() {
        assert!(ControlMetric::Mini.height() < ControlMetric::Large.height());
        assert_eq!(ControlMetric::Regular.height(), Theme::BUTTON_HEIGHT);
        assert_eq!(Elevation::Dialog.shadows().len(), 2);
        assert!(MaterialRole::Popover.style() != MaterialRole::Hud.style());
        assert_eq!(FocusRing::WIDTH, 3.0);
    }
}
