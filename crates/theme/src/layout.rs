//! Central layout tokens: the one place layout numbers are named.
//!
//! Before this module, ~2,800 `px(N)` literals were scattered
//! across `app/src` and the painting crates (audit:
//! `context/central-config-refactor.md`, counter:
//! `script/layout-literals.py`). Every literal now routes through
//! a category rung here — spacing, radius, font size, control
//! height, panel width, square size, border, geometry length —
//! with the value in the name, the same convention
//! `app::ui_tokens` already used for icon sizes: a rung is chosen
//! against its neighbours, and `SPACE_8` says more at the call
//! site than an adjective would. Named role tokens
//! (`Theme::HEADER_HEIGHT`, `Theme::button_radius`, ...) stay
//! where they are; these rungs are the scale underneath them.
//!
//! Values are exactly the literals they replaced: at the default
//! interface density (100%) nothing paints differently, which the
//! before/after headless screenshots pin down.
//!
//! Spacing in app chrome (`app`, `crates/ui`) reads through the
//! `space_*()` functions, which multiply the rung by the user's
//! interface-density setting (Settings → Appearance → Fonts →
//! Interface density, persisted with the font settings, live —
//! no restart). Document rendering (markdown/editor/diff) uses
//! the `SPACE_*` constants, so note layout never moves with
//! chrome density; document rhythm has its own settings.
//!
//! Radius rungs are exact values on purpose: the sites they
//! replaced never went through the corner-curve transform
//! (`crate::corner`), and routing them through it would change
//! the default look. Corners that should follow the curve use
//! the `Theme::*_radius()` role tokens instead.

use std::sync::atomic::{AtomicU32, Ordering};

/// Settings range for interface density, as a factor.
pub const DENSITY_RANGE: (f32, f32) = (0.80, 1.25);

static DENSITY: AtomicU32 = AtomicU32::new(1.0f32.to_bits());

/// Stamp the user's interface-density factor. Called wherever
/// font settings are applied, so the Settings stepper and
/// restore-on-launch both land; document zoom never touches it.
pub fn set_density(factor: f32) {
    DENSITY.store(clamp_density(factor).to_bits(), Ordering::Relaxed);
}

pub fn density() -> f32 {
    f32::from_bits(DENSITY.load(Ordering::Relaxed))
}

/// Clamp a density factor into range. Pure, so the clamping is
/// testable without the global.
pub fn clamp_density(factor: f32) -> f32 {
    if factor.is_finite() {
        factor.clamp(DENSITY_RANGE.0, DENSITY_RANGE.1)
    } else {
        1.0
    }
}

/// A spacing rung at the current interface density. At the 100%
/// default this is the rung itself, bit for bit.
pub fn scaled(nominal: f32) -> f32 {
    nominal * density()
}

// ---- spacing ----

pub const SPACE_0: f32 = 0.0;
pub const SPACE_1: f32 = 1.0;
pub const SPACE_2: f32 = 2.0;
pub const SPACE_3: f32 = 3.0;
pub const SPACE_4: f32 = 4.0;
pub const SPACE_5: f32 = 5.0;
pub const SPACE_6: f32 = 6.0;
pub const SPACE_7: f32 = 7.0;
pub const SPACE_8: f32 = 8.0;
pub const SPACE_9: f32 = 9.0;
pub const SPACE_10: f32 = 10.0;
pub const SPACE_12: f32 = 12.0;
pub const SPACE_14: f32 = 14.0;
pub const SPACE_16: f32 = 16.0;
pub const SPACE_18: f32 = 18.0;
pub const SPACE_19: f32 = 19.0;
pub const SPACE_20: f32 = 20.0;
pub const SPACE_21: f32 = 21.0;
pub const SPACE_22: f32 = 22.0;
pub const SPACE_23: f32 = 23.0;
pub const SPACE_24: f32 = 24.0;
pub const SPACE_26: f32 = 26.0;
pub const SPACE_28: f32 = 28.0;
pub const SPACE_30: f32 = 30.0;
pub const SPACE_32: f32 = 32.0;
pub const SPACE_34: f32 = 34.0;
pub const SPACE_36: f32 = 36.0;
pub const SPACE_38: f32 = 38.0;
pub const SPACE_40: f32 = 40.0;
pub const SPACE_48: f32 = 48.0;
pub const SPACE_52: f32 = 52.0;
pub const SPACE_54: f32 = 54.0;
pub const SPACE_56: f32 = 56.0;
pub const SPACE_64: f32 = 64.0;
pub const SPACE_76: f32 = 76.0;
pub const SPACE_92: f32 = 92.0;
pub const SPACE_96: f32 = 96.0;
pub const SPACE_180: f32 = 180.0;
pub const SPACE_240: f32 = 240.0;
pub const SPACE_420: f32 = 420.0;

/// Density-scaled spacing for app chrome: same rungs,
/// multiplied by the user's interface-density setting
/// (100% default = the values above, exactly). Document
/// rendering uses the `SPACE_*` constants instead, so note
/// layout never moves with chrome density.
pub fn space_0() -> f32 {
    scaled(SPACE_0)
}
pub fn space_1() -> f32 {
    scaled(SPACE_1)
}
pub fn space_2() -> f32 {
    scaled(SPACE_2)
}
pub fn space_3() -> f32 {
    scaled(SPACE_3)
}
pub fn space_4() -> f32 {
    scaled(SPACE_4)
}
pub fn space_5() -> f32 {
    scaled(SPACE_5)
}
pub fn space_6() -> f32 {
    scaled(SPACE_6)
}
pub fn space_7() -> f32 {
    scaled(SPACE_7)
}
pub fn space_8() -> f32 {
    scaled(SPACE_8)
}
pub fn space_9() -> f32 {
    scaled(SPACE_9)
}
pub fn space_10() -> f32 {
    scaled(SPACE_10)
}
pub fn space_12() -> f32 {
    scaled(SPACE_12)
}
pub fn space_14() -> f32 {
    scaled(SPACE_14)
}
pub fn space_16() -> f32 {
    scaled(SPACE_16)
}
pub fn space_18() -> f32 {
    scaled(SPACE_18)
}
pub fn space_19() -> f32 {
    scaled(SPACE_19)
}
pub fn space_20() -> f32 {
    scaled(SPACE_20)
}
pub fn space_21() -> f32 {
    scaled(SPACE_21)
}
pub fn space_22() -> f32 {
    scaled(SPACE_22)
}
pub fn space_23() -> f32 {
    scaled(SPACE_23)
}
pub fn space_24() -> f32 {
    scaled(SPACE_24)
}
pub fn space_26() -> f32 {
    scaled(SPACE_26)
}
pub fn space_28() -> f32 {
    scaled(SPACE_28)
}
pub fn space_30() -> f32 {
    scaled(SPACE_30)
}
pub fn space_32() -> f32 {
    scaled(SPACE_32)
}
pub fn space_34() -> f32 {
    scaled(SPACE_34)
}
pub fn space_36() -> f32 {
    scaled(SPACE_36)
}
pub fn space_38() -> f32 {
    scaled(SPACE_38)
}
pub fn space_40() -> f32 {
    scaled(SPACE_40)
}
pub fn space_48() -> f32 {
    scaled(SPACE_48)
}
pub fn space_52() -> f32 {
    scaled(SPACE_52)
}
pub fn space_54() -> f32 {
    scaled(SPACE_54)
}
pub fn space_56() -> f32 {
    scaled(SPACE_56)
}
pub fn space_64() -> f32 {
    scaled(SPACE_64)
}
pub fn space_76() -> f32 {
    scaled(SPACE_76)
}
pub fn space_92() -> f32 {
    scaled(SPACE_92)
}
pub fn space_96() -> f32 {
    scaled(SPACE_96)
}
pub fn space_180() -> f32 {
    scaled(SPACE_180)
}
pub fn space_240() -> f32 {
    scaled(SPACE_240)
}
pub fn space_420() -> f32 {
    scaled(SPACE_420)
}

// ---- radius ----

/// Fully-round pill/circle corner (clamped by gpui).
pub const RADIUS_PILL: f32 = 999.0;

pub const RADIUS_1: f32 = 1.0;
pub const RADIUS_2: f32 = 2.0;
pub const RADIUS_3_5: f32 = 3.5;
pub const RADIUS_4: f32 = 4.0;
pub const RADIUS_5: f32 = 5.0;
pub const RADIUS_6: f32 = 6.0;
pub const RADIUS_7: f32 = 7.0;
pub const RADIUS_8: f32 = 8.0;
pub const RADIUS_9: f32 = 9.0;
pub const RADIUS_10: f32 = 10.0;
pub const RADIUS_12: f32 = 12.0;

// ---- font ----

pub const TEXT_8: f32 = 8.0;
pub const TEXT_9: f32 = 9.0;
pub const TEXT_11: f32 = 11.0;
pub const TEXT_12: f32 = 12.0;
pub const TEXT_12_5: f32 = 12.5;
pub const TEXT_13: f32 = 13.0;
pub const TEXT_16: f32 = 16.0;
pub const TEXT_18: f32 = 18.0;
pub const TEXT_19: f32 = 19.0;
pub const TEXT_24: f32 = 24.0;
pub const TEXT_34: f32 = 34.0;

// ---- height ----

pub const HEIGHT_0: f32 = 0.0;
pub const HEIGHT_1: f32 = 1.0;
pub const HEIGHT_2: f32 = 2.0;
pub const HEIGHT_2_4: f32 = 2.4;
pub const HEIGHT_3: f32 = 3.0;
pub const HEIGHT_4: f32 = 4.0;
pub const HEIGHT_5: f32 = 5.0;
pub const HEIGHT_6: f32 = 6.0;
pub const HEIGHT_8: f32 = 8.0;
pub const HEIGHT_9: f32 = 9.0;
pub const HEIGHT_10: f32 = 10.0;
pub const HEIGHT_13: f32 = 13.0;
pub const HEIGHT_14: f32 = 14.0;
pub const HEIGHT_16: f32 = 16.0;
pub const HEIGHT_18: f32 = 18.0;
pub const HEIGHT_20: f32 = 20.0;
pub const HEIGHT_22: f32 = 22.0;
pub const HEIGHT_24: f32 = 24.0;
pub const HEIGHT_26: f32 = 26.0;
pub const HEIGHT_28: f32 = 28.0;
pub const HEIGHT_30: f32 = 30.0;
pub const HEIGHT_32: f32 = 32.0;
pub const HEIGHT_34: f32 = 34.0;
pub const HEIGHT_36: f32 = 36.0;
pub const HEIGHT_38: f32 = 38.0;
pub const HEIGHT_40: f32 = 40.0;
pub const HEIGHT_42: f32 = 42.0;
pub const HEIGHT_44: f32 = 44.0;
pub const HEIGHT_48: f32 = 48.0;
pub const HEIGHT_52: f32 = 52.0;
pub const HEIGHT_56: f32 = 56.0;
pub const HEIGHT_60: f32 = 60.0;
pub const HEIGHT_72: f32 = 72.0;
pub const HEIGHT_84: f32 = 84.0;
pub const HEIGHT_104: f32 = 104.0;
pub const HEIGHT_120: f32 = 120.0;
pub const HEIGHT_160: f32 = 160.0;
pub const HEIGHT_168: f32 = 168.0;
pub const HEIGHT_176: f32 = 176.0;
pub const HEIGHT_220: f32 = 220.0;
pub const HEIGHT_240: f32 = 240.0;
pub const HEIGHT_260: f32 = 260.0;
pub const HEIGHT_280: f32 = 280.0;
pub const HEIGHT_300: f32 = 300.0;
pub const HEIGHT_320: f32 = 320.0;
pub const HEIGHT_340: f32 = 340.0;
pub const HEIGHT_360: f32 = 360.0;
pub const HEIGHT_420: f32 = 420.0;
pub const HEIGHT_430: f32 = 430.0;
pub const HEIGHT_480: f32 = 480.0;
pub const HEIGHT_560: f32 = 560.0;
pub const HEIGHT_600: f32 = 600.0;
pub const HEIGHT_640: f32 = 640.0;
pub const HEIGHT_700: f32 = 700.0;
pub const HEIGHT_760: f32 = 760.0;

// ---- width ----

pub const WIDTH_0: f32 = 0.0;
pub const WIDTH_1: f32 = 1.0;
pub const WIDTH_2: f32 = 2.0;
pub const WIDTH_3: f32 = 3.0;
pub const WIDTH_4: f32 = 4.0;
pub const WIDTH_5: f32 = 5.0;
pub const WIDTH_8: f32 = 8.0;
pub const WIDTH_9: f32 = 9.0;
pub const WIDTH_10: f32 = 10.0;
pub const WIDTH_13: f32 = 13.0;
pub const WIDTH_14: f32 = 14.0;
pub const WIDTH_15: f32 = 15.0;
pub const WIDTH_16: f32 = 16.0;
pub const WIDTH_18: f32 = 18.0;
pub const WIDTH_20: f32 = 20.0;
pub const WIDTH_22: f32 = 22.0;
pub const WIDTH_24: f32 = 24.0;
pub const WIDTH_26: f32 = 26.0;
pub const WIDTH_28: f32 = 28.0;
pub const WIDTH_30: f32 = 30.0;
pub const WIDTH_32: f32 = 32.0;
pub const WIDTH_34: f32 = 34.0;
pub const WIDTH_36: f32 = 36.0;
pub const WIDTH_38: f32 = 38.0;
pub const WIDTH_40: f32 = 40.0;
pub const WIDTH_44: f32 = 44.0;
pub const WIDTH_46: f32 = 46.0;
pub const WIDTH_48: f32 = 48.0;
pub const WIDTH_52: f32 = 52.0;
pub const WIDTH_56: f32 = 56.0;
pub const WIDTH_64: f32 = 64.0;
pub const WIDTH_72: f32 = 72.0;
pub const WIDTH_82: f32 = 82.0;
pub const WIDTH_92: f32 = 92.0;
pub const WIDTH_104: f32 = 104.0;
pub const WIDTH_110: f32 = 110.0;
pub const WIDTH_120: f32 = 120.0;
pub const WIDTH_130: f32 = 130.0;
pub const WIDTH_132: f32 = 132.0;
pub const WIDTH_140: f32 = 140.0;
pub const WIDTH_150: f32 = 150.0;
pub const WIDTH_160: f32 = 160.0;
pub const WIDTH_180: f32 = 180.0;
pub const WIDTH_190: f32 = 190.0;
pub const WIDTH_200: f32 = 200.0;
pub const WIDTH_208: f32 = 208.0;
pub const WIDTH_220: f32 = 220.0;
pub const WIDTH_240: f32 = 240.0;
pub const WIDTH_250: f32 = 250.0;
pub const WIDTH_260: f32 = 260.0;
pub const WIDTH_264: f32 = 264.0;
pub const WIDTH_280: f32 = 280.0;
pub const WIDTH_300: f32 = 300.0;
pub const WIDTH_320: f32 = 320.0;
pub const WIDTH_340: f32 = 340.0;
pub const WIDTH_360: f32 = 360.0;
pub const WIDTH_380: f32 = 380.0;
pub const WIDTH_420: f32 = 420.0;
pub const WIDTH_440: f32 = 440.0;
pub const WIDTH_460: f32 = 460.0;
pub const WIDTH_480: f32 = 480.0;
pub const WIDTH_520: f32 = 520.0;
pub const WIDTH_560: f32 = 560.0;
pub const WIDTH_640: f32 = 640.0;
pub const WIDTH_680: f32 = 680.0;
pub const WIDTH_704: f32 = 704.0;
pub const WIDTH_760: f32 = 760.0;
pub const WIDTH_768: f32 = 768.0;
pub const WIDTH_820: f32 = 820.0;
pub const WIDTH_860: f32 = 860.0;
pub const WIDTH_880: f32 = 880.0;
pub const WIDTH_920: f32 = 920.0;
pub const WIDTH_960: f32 = 960.0;
pub const WIDTH_980: f32 = 980.0;
pub const WIDTH_1080: f32 = 1080.0;
pub const WIDTH_1100: f32 = 1100.0;
pub const WIDTH_1160: f32 = 1160.0;
pub const WIDTH_1500: f32 = 1500.0;

// ---- size ----

pub const SIZE_6: f32 = 6.0;
pub const SIZE_8: f32 = 8.0;
pub const SIZE_9: f32 = 9.0;
pub const SIZE_10: f32 = 10.0;
pub const SIZE_12: f32 = 12.0;
pub const SIZE_14: f32 = 14.0;
pub const SIZE_15: f32 = 15.0;
pub const SIZE_16: f32 = 16.0;
pub const SIZE_18: f32 = 18.0;
pub const SIZE_20: f32 = 20.0;
pub const SIZE_22: f32 = 22.0;
pub const SIZE_24: f32 = 24.0;
pub const SIZE_26: f32 = 26.0;
pub const SIZE_28: f32 = 28.0;
pub const SIZE_36: f32 = 36.0;
pub const SIZE_44: f32 = 44.0;

// ---- border ----

pub const BORDER_1: f32 = 1.0;
pub const BORDER_2: f32 = 2.0;

// ---- length ----

pub const LENGTH_0: f32 = 0.0;
pub const LENGTH_0_5: f32 = 0.5;
pub const LENGTH_1: f32 = 1.0;
pub const LENGTH_1_5: f32 = 1.5;
pub const LENGTH_2: f32 = 2.0;
pub const LENGTH_3: f32 = 3.0;
pub const LENGTH_4: f32 = 4.0;
pub const LENGTH_4_5: f32 = 4.5;
pub const LENGTH_5: f32 = 5.0;
pub const LENGTH_7: f32 = 7.0;
pub const LENGTH_8: f32 = 8.0;
pub const LENGTH_9: f32 = 9.0;
pub const LENGTH_10: f32 = 10.0;
pub const LENGTH_10_5: f32 = 10.5;
pub const LENGTH_12: f32 = 12.0;
pub const LENGTH_13: f32 = 13.0;
pub const LENGTH_16: f32 = 16.0;
pub const LENGTH_18: f32 = 18.0;
pub const LENGTH_19: f32 = 19.0;
pub const LENGTH_20: f32 = 20.0;
pub const LENGTH_24: f32 = 24.0;
pub const LENGTH_25: f32 = 25.0;
pub const LENGTH_28: f32 = 28.0;
pub const LENGTH_40: f32 = 40.0;
pub const LENGTH_48: f32 = 48.0;
pub const LENGTH_52: f32 = 52.0;
pub const LENGTH_64: f32 = 64.0;
pub const LENGTH_72: f32 = 72.0;
pub const LENGTH_96: f32 = 96.0;
pub const LENGTH_120: f32 = 120.0;
pub const LENGTH_160: f32 = 160.0;
pub const LENGTH_180: f32 = 180.0;
pub const LENGTH_200: f32 = 200.0;
pub const LENGTH_240: f32 = 240.0;
pub const LENGTH_280: f32 = 280.0;
pub const LENGTH_320: f32 = 320.0;
pub const LENGTH_400: f32 = 400.0;
pub const LENGTH_420: f32 = 420.0;
pub const LENGTH_560: f32 = 560.0;
pub const LENGTH_640: f32 = 640.0;
pub const LENGTH_760: f32 = 760.0;
pub const LENGTH_800: f32 = 800.0;
pub const LENGTH_940: f32 = 940.0;
pub const LENGTH_980: f32 = 980.0;
pub const LENGTH_1080: f32 = 1080.0;
pub const LENGTH_1200: f32 = 1200.0;
pub const LENGTH_1480: f32 = 1480.0;
pub const LENGTH_1500: f32 = 1500.0;
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn density_defaults_clamps_and_scales() {
        assert_eq!(clamp_density(1.0), 1.0);
        assert_eq!(clamp_density(0.9), 0.9);
        assert_eq!(clamp_density(99.0), DENSITY_RANGE.1);
        assert_eq!(clamp_density(0.1), DENSITY_RANGE.0);
        assert_eq!(clamp_density(f32::NAN), 1.0);
        assert_eq!(clamp_density(f32::INFINITY), 1.0);
        set_density(1.0);
        // Default density is the identity, exactly: the migrated
        // literals paint the values they always did.
        assert_eq!(space_8(), SPACE_8);
        assert_eq!(space_0(), 0.0);
        set_density(1.25);
        assert_eq!(density(), 1.25);
        assert_eq!(space_8(), 10.0);
        set_density(f32::NAN);
        assert_eq!(density(), 1.0);
        set_density(1.0);
    }

    #[test]
    fn rungs_are_the_values_in_their_names() {
        assert_eq!(SPACE_8, 8.0);
        assert_eq!(RADIUS_PILL, 999.0);
        assert_eq!(TEXT_12_5, 12.5);
        assert_eq!(HEIGHT_28, 28.0);
        assert_eq!(WIDTH_240, 240.0);
        assert_eq!(BORDER_1, 1.0);
        assert!(SPACE_2 < SPACE_4 && SPACE_4 < SPACE_8 && SPACE_8 < SPACE_16);
    }
}
