//! Phone-first layout rules, kept pure so they are unit-tested on the host
//! (there is no headless mobile renderer to screenshot against).

/// Minimum touch target, points (Apple HIG / Material both land here).
pub const MIN_TARGET: f32 = 44.0;
/// Bottom navigation bar height, excluding the safe-area inset below it.
pub const BOTTOM_NAV_HEIGHT: f32 = 56.0;
/// Top app bar height, excluding the safe-area inset above it.
pub const APP_BAR_HEIGHT: f32 = 52.0;
/// Note-list row minimum height.
pub const ROW_HEIGHT: f32 = 64.0;
/// Width at or above which the layout splits into list + note panes
/// (tablet, or a phone in landscape).
pub const TWO_PANE_MIN_WIDTH: f32 = 700.0;
/// Width of the list pane in two-pane mode.
pub const LIST_PANE_WIDTH: f32 = 320.0;
/// Edge strip, points from the left edge, where a swipe-back may start.
pub const EDGE_SWIPE_WIDTH: f32 = 24.0;
/// Horizontal travel that commits a swipe-back.
pub const SWIPE_BACK_DISTANCE: f32 = 72.0;
/// Hold time that turns a press into a long-press (context menu).
pub const LONG_PRESS_MS: u64 = 450;
/// Movement beyond this cancels a long-press (it became a scroll/drag).
pub const LONG_PRESS_SLOP: f32 = 10.0;
/// Pinch zoom bounds for the note/diagram reading view.
pub const ZOOM_MIN: f32 = 0.7;
pub const ZOOM_MAX: f32 = 3.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutMode {
    /// Single column; the note replaces the list.
    Phone,
    /// List pane beside the note pane.
    TwoPane,
}

pub fn layout_mode(width: f32) -> LayoutMode {
    if width >= TWO_PANE_MIN_WIDTH {
        LayoutMode::TwoPane
    } else {
        LayoutMode::Phone
    }
}

/// Safe-area insets in logical points.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Insets {
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
    pub right: f32,
}

/// Bottom padding the content needs: the software keyboard covers the
/// bottom safe area, so take whichever is taller, never both.
pub fn bottom_obstruction(safe_bottom: f32, keyboard_height: f32) -> f32 {
    safe_bottom.max(keyboard_height.max(0.0))
}

/// Whether a press held for `held_ms` moving `moved` points is a long-press.
pub fn is_long_press(held_ms: u64, moved: f32) -> bool {
    held_ms >= LONG_PRESS_MS && moved <= LONG_PRESS_SLOP
}

/// Swipe-back recogniser state, fed pointer positions from the note view.
#[derive(Debug, Clone, Copy, Default)]
pub struct EdgeSwipe {
    start: Option<(f32, f32)>,
}

impl EdgeSwipe {
    /// Pointer down. Only a press starting in the left edge strip arms it.
    pub fn down(&mut self, x: f32, y: f32) {
        self.start = (x <= EDGE_SWIPE_WIDTH).then_some((x, y));
    }

    /// Pointer move; returns true once the gesture commits to going back.
    /// Mostly-vertical travel is a scroll, not a back swipe.
    pub fn moved(&mut self, x: f32, y: f32) -> bool {
        let Some((sx, sy)) = self.start else {
            return false;
        };
        let dx = x - sx;
        let dy = (y - sy).abs();
        if dy > dx.abs() && dy > LONG_PRESS_SLOP {
            self.start = None;
            return false;
        }
        if dx >= SWIPE_BACK_DISTANCE {
            self.start = None;
            return true;
        }
        false
    }

    pub fn up(&mut self) {
        self.start = None;
    }

    pub fn armed(&self) -> bool {
        self.start.is_some()
    }
}

/// Apply one pinch step (`delta` as gpui reports it: 0.1 = 10% zoom in).
pub fn pinch_zoom(current: f32, delta: f32) -> f32 {
    (current * (1.0 + delta)).clamp(ZOOM_MIN, ZOOM_MAX)
}

/// Font size for body text at a pinch zoom level.
pub fn body_font_size(zoom: f32) -> f32 {
    16.0 * zoom.clamp(ZOOM_MIN, ZOOM_MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breakpoints() {
        assert_eq!(layout_mode(390.0), LayoutMode::Phone); // iPhone portrait
        assert_eq!(layout_mode(699.9), LayoutMode::Phone);
        assert_eq!(layout_mode(700.0), LayoutMode::TwoPane);
        assert_eq!(layout_mode(834.0), LayoutMode::TwoPane); // iPad portrait
        assert_eq!(layout_mode(844.0), LayoutMode::TwoPane); // phone landscape
    }

    #[test]
    fn touch_targets_meet_minimum() {
        for h in [BOTTOM_NAV_HEIGHT, APP_BAR_HEIGHT, ROW_HEIGHT] {
            assert!(h >= MIN_TARGET, "{h} below {MIN_TARGET}");
        }
    }

    #[test]
    fn keyboard_covers_safe_area_not_adds() {
        assert_eq!(bottom_obstruction(34.0, 0.0), 34.0);
        assert_eq!(bottom_obstruction(34.0, 291.0), 291.0);
        assert_eq!(bottom_obstruction(0.0, -5.0), 0.0);
    }

    #[test]
    fn long_press_rules() {
        assert!(!is_long_press(449, 0.0));
        assert!(is_long_press(450, 10.0));
        assert!(!is_long_press(900, 11.0));
    }

    #[test]
    fn edge_swipe_commits_only_from_edge() {
        let mut s = EdgeSwipe::default();
        s.down(200.0, 400.0); // mid-screen: a scroll, never back
        assert!(!s.armed());
        assert!(!s.moved(320.0, 400.0));

        s.down(8.0, 400.0);
        assert!(s.armed());
        assert!(!s.moved(60.0, 404.0)); // not far enough yet
        assert!(s.moved(96.0, 406.0)); // committed
        assert!(!s.armed());
    }

    #[test]
    fn edge_swipe_vertical_travel_cancels() {
        let mut s = EdgeSwipe::default();
        s.down(8.0, 400.0);
        assert!(!s.moved(20.0, 470.0));
        assert!(!s.armed());
    }

    #[test]
    fn pinch_zoom_clamps() {
        assert!((pinch_zoom(1.0, 0.1) - 1.1).abs() < 1e-6);
        assert_eq!(pinch_zoom(2.9, 0.5), ZOOM_MAX);
        assert_eq!(pinch_zoom(0.8, -0.5), ZOOM_MIN);
        assert_eq!(body_font_size(1.0), 16.0);
    }
}
