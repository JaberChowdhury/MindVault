//! Chrome icon scaling: the user's icon-size setting only.
//!
//! Every app-chrome glyph routes its nominal size through
//! [`size`], which multiplies by the user factor:
//!
//! ```text
//! scale = clamp(user, 0.75, 1.50)
//! ```
//!
//! * `user` is Settings → Appearance → Icon size (75–150%,
//!   default 100%), persisted with the font settings.
//! * Document zoom (`Ctrl/Cmd +/-/0`) deliberately does NOT
//!   move icons: zoom is for the note, and chrome glyphs
//!   ballooning with it read as ugly (MD, 2026-12-24, reversing
//!   the 2026-12-23 compose-with-zoom behaviour).
//!
//! Document content is deliberately NOT scaled here: mermaid /
//! canvas / excalidraw drawings and callout glyphs inside a note
//! belong to the document, which already scales with its own
//! font size and zoom. File-type icons in the explorer are
//! chrome and follow the user setting.
//!
//! Process-wide mirror, like the base-radius / corner-curve
//! mirrors: element builders that size a glyph are free functions
//! with no `cx` in scope, and the scale is one choice for the
//! whole app. The app stamps the factor whenever fonts change
//! (`FontSettings::apply_icon_scale`).

use std::sync::atomic::{AtomicU32, Ordering};

/// Settings slider range for the user's icon size, as a factor.
pub const USER_RANGE: (f32, f32) = (0.75, 1.50);

static USER: AtomicU32 = AtomicU32::new(1.0f32.to_bits());

/// Stamp the user's icon-size factor (Settings → Appearance).
pub fn set_user_scale(factor: f32) {
    let value = if factor.is_finite() {
        factor.clamp(USER_RANGE.0, USER_RANGE.1)
    } else {
        1.0
    };
    USER.store(value.to_bits(), Ordering::Relaxed);
}

pub fn user_scale() -> f32 {
    f32::from_bits(USER.load(Ordering::Relaxed))
}

/// Clamp a user factor into range. Pure, so the clamping is
/// testable without the global.
pub fn clamp_user(user: f32) -> f32 {
    if user.is_finite() {
        user.clamp(USER_RANGE.0, USER_RANGE.1)
    } else {
        1.0
    }
}

/// The scale chrome glyphs currently paint at.
pub fn scale() -> f32 {
    user_scale()
}

/// A nominal glyph size at the current scale. Every chrome icon
/// site routes through here (directly, or via the app's
/// `ui_tokens::icon_*` / `theme.icon_at`).
pub fn size(nominal: f32) -> f32 {
    nominal * scale()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_user_defaults_and_clamps() {
        assert_eq!(clamp_user(1.0), 1.0);
        assert_eq!(clamp_user(1.25), 1.25);
        assert_eq!(clamp_user(0.8), 0.8);
        assert_eq!(clamp_user(99.0), USER_RANGE.1);
        assert_eq!(clamp_user(0.1), USER_RANGE.0);
        assert_eq!(clamp_user(f32::NAN), 1.0);
        assert_eq!(clamp_user(f32::INFINITY), 1.0);
    }

    #[test]
    fn globals_round_trip_and_size_scales() {
        set_user_scale(1.25);
        assert_eq!(user_scale(), 1.25);
        assert_eq!(scale(), 1.25);
        assert!((size(14.0) - 17.5).abs() < 1e-6);
        set_user_scale(f32::NAN);
        assert_eq!(user_scale(), 1.0);
        // Restore defaults for any other test in this process.
        set_user_scale(1.0);
        assert_eq!(size(14.0), 14.0);
    }
}
