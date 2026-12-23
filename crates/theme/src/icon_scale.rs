//! Chrome icon scaling: the user's icon-size setting composed with
//! the document zoom (`Ctrl/Cmd +/-/0`).
//!
//! Before this, zoom moved document text only and every glyph in
//! the ribbon, explorer, tabs, menus and panels stayed at its
//! nominal size, so at 150% zoom the chrome icons read as tiny
//! beside the text (MD, 2026-12-23). Now every app-chrome glyph
//! routes its nominal size through [`size`], which multiplies by
//! the composed scale:
//!
//! ```text
//! scale = clamp(user × clamp(zoom_factor), 0.60, 1.90)
//! ```
//!
//! * `user` is Settings → Appearance → Icon size (75–150%,
//!   default 100%), persisted with the font settings.
//! * `zoom_factor` is the document zoom as a ratio (effective
//!   reading size ÷ configured reading size), clamped to
//!   0.75–1.50 for icons: the full zoom range (−8…+20pt) would
//!   shrink glyphs to half or blow them past their hit boxes,
//!   and chrome must stay usable at the extremes. Within the
//!   clamp icons track zoom proportionally, Obsidian-style.
//!
//! Document content is deliberately NOT scaled here: mermaid /
//! canvas / excalidraw drawings and callout glyphs inside a note
//! belong to the document, which already scales with its own
//! font size and zoom. File-type icons in the explorer are
//! chrome and do scale.
//!
//! Process-wide mirrors, like the base-radius / corner-curve
//! mirrors: element builders that size a glyph are free functions
//! with no `cx` in scope, and the scale is one choice for the
//! whole app. The app stamps both factors whenever fonts or zoom
//! change (`NotesApp::apply_zoom`).

use std::sync::atomic::{AtomicU32, Ordering};

/// Settings slider range for the user's icon size, as a factor.
pub const USER_RANGE: (f32, f32) = (0.75, 1.50);
/// How far document zoom may move icons, as a factor.
pub const ZOOM_RANGE: (f32, f32) = (0.75, 1.50);
/// The composed scale's hard limits, whatever the inputs.
pub const TOTAL_RANGE: (f32, f32) = (0.60, 1.90);

static USER: AtomicU32 = AtomicU32::new(1.0f32.to_bits());
static ZOOM: AtomicU32 = AtomicU32::new(1.0f32.to_bits());

fn load(slot: &AtomicU32) -> f32 {
    f32::from_bits(slot.load(Ordering::Relaxed))
}

fn store(slot: &AtomicU32, value: f32, range: (f32, f32)) {
    let value = if value.is_finite() {
        value.clamp(range.0, range.1)
    } else {
        1.0
    };
    slot.store(value.to_bits(), Ordering::Relaxed);
}

/// Stamp the user's icon-size factor (Settings → Appearance).
pub fn set_user_scale(factor: f32) {
    store(&USER, factor, USER_RANGE);
}

/// Stamp the document-zoom factor (effective ÷ configured size).
pub fn set_zoom_scale(factor: f32) {
    store(&ZOOM, factor, ZOOM_RANGE);
}

pub fn user_scale() -> f32 {
    load(&USER)
}

pub fn zoom_scale() -> f32 {
    load(&ZOOM)
}

/// Compose a user factor and a zoom factor into the scale glyphs
/// paint at. Pure, so the clamping is testable without the globals.
pub fn compose(user: f32, zoom: f32) -> f32 {
    let user = if user.is_finite() {
        user.clamp(USER_RANGE.0, USER_RANGE.1)
    } else {
        1.0
    };
    let zoom = if zoom.is_finite() {
        zoom.clamp(ZOOM_RANGE.0, ZOOM_RANGE.1)
    } else {
        1.0
    };
    (user * zoom).clamp(TOTAL_RANGE.0, TOTAL_RANGE.1)
}

/// The scale chrome glyphs currently paint at.
pub fn scale() -> f32 {
    compose(user_scale(), zoom_scale())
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
    fn compose_defaults_and_multiplies() {
        assert_eq!(compose(1.0, 1.0), 1.0);
        assert!((compose(1.25, 1.2) - 1.5).abs() < 1e-6);
        assert!((compose(0.8, 1.0) - 0.8).abs() < 1e-6);
        // Zoom alone moves icons (the Ctrl +/- ask).
        assert!(compose(1.0, 1.375) > 1.37);
        assert!(compose(1.0, 0.875) < 0.88);
    }

    #[test]
    fn compose_clamps_extremes() {
        // Full zoom range (+20pt on 16 = 2.25x) stops at 1.50 for icons.
        assert_eq!(compose(1.0, 2.25), 1.50);
        assert_eq!(compose(1.0, 0.5), 0.75);
        // User max × zoom max would be 2.25; total caps at 1.90.
        assert_eq!(compose(1.5, 1.5), TOTAL_RANGE.1);
        assert_eq!(compose(0.75, 0.75), TOTAL_RANGE.0.max(0.75 * 0.75));
        assert_eq!(compose(f32::NAN, f32::INFINITY), 1.0);
        assert_eq!(compose(99.0, 1.0), USER_RANGE.1);
    }

    #[test]
    fn globals_round_trip_and_size_scales() {
        set_user_scale(1.25);
        set_zoom_scale(1.2);
        assert_eq!(user_scale(), 1.25);
        assert_eq!(zoom_scale(), 1.2);
        assert!((scale() - 1.5).abs() < 1e-6);
        assert!((size(14.0) - 21.0).abs() < 1e-6);
        set_user_scale(f32::NAN);
        assert_eq!(user_scale(), 1.0);
        // Restore defaults for any other test in this process.
        set_user_scale(1.0);
        set_zoom_scale(1.0);
        assert_eq!(size(14.0), 14.0);
    }
}
