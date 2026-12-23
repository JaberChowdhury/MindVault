//! Sidebar open/close animation state (MD 2026-12-23: toggling a
//! sidebar should slide it, Obsidian/Zed-style, not snap).
//!
//! Pure state machine: a fraction in `0.0..=1.0` of the stored
//! sidebar width, eased with the motion catalog's ease-out curve
//! over [`DURATION`]. The app syncs the target from `left_open` /
//! `right_open` once per render, so every entry point (titlebar
//! toggle, keyboard shortcut, command palette, ribbon buttons,
//! focus mode) animates through this one path without each call
//! site knowing about animation.
//!
//! Interruptible by construction: retargeting re-anchors `from` at
//! the fraction on screen right now and scales the duration by
//! the remaining distance, so a rapid toggle reverses smoothly
//! from mid-flight and can never stick half-open. Reduced motion
//! (or a distance of zero) snaps instantly. A held fraction exists
//! only for the `SHOT_SIDEBAR_ANIM` screenshot seed, freezing a
//! mid-animation frame for the headless shot example.

use std::time::{Duration, Instant};

/// Full open/close travel. In the 200–250ms band Obsidian/Zed
/// use; the motion catalog's `RESIZE` spec is the same family.
pub(crate) const DURATION: Duration = Duration::from_millis(220);

#[derive(Debug, Clone, Copy)]
pub(crate) struct SidebarAnim {
    /// Fraction the current run started from.
    from: f32,
    /// Fraction the current run is heading to (0 closed, 1 open).
    to: f32,
    /// When the current run started; `None` = settled (or held).
    started: Option<Instant>,
    /// Span of the current run, scaled by travel distance so a
    /// reversal from halfway takes half the time, not a full run
    /// at half speed.
    span: Duration,
    /// Screenshot seed: freeze at `from` regardless of target.
    held: bool,
}

impl SidebarAnim {
    pub(crate) fn new(open: bool) -> Self {
        let fraction = if open { 1.0 } else { 0.0 };
        Self {
            from: fraction,
            to: fraction,
            started: None,
            span: Duration::ZERO,
            held: false,
        }
    }

    /// The open/closed state this animation is settled at or
    /// heading toward (asserted in tests; paint reads fraction).
    #[cfg(test)]
    pub(crate) fn target_open(&self) -> bool {
        self.to >= 0.5
    }

    /// Eased fraction on screen at `now`.
    pub(crate) fn fraction(&self, now: Instant) -> f32 {
        if self.held {
            return self.from;
        }
        let Some(started) = self.started else {
            return self.to;
        };
        if self.span.is_zero() {
            return self.to;
        }
        let raw = now.saturating_duration_since(started).as_secs_f32() / self.span.as_secs_f32();
        if raw >= 1.0 {
            return self.to;
        }
        let eased = motion::EASE_OUT.eval(raw.clamp(0.0, 1.0));
        self.from + (self.to - self.from) * eased
    }

    pub(crate) fn animating(&self, now: Instant) -> bool {
        !self.held
            && self
                .started
                .is_some_and(|started| now.saturating_duration_since(started) < self.span)
    }

    /// Point the animation at `open`. Returns true when a run is
    /// now in flight (the caller leases animation frames).
    /// Re-anchoring at the current fraction is what makes rapid
    /// toggles reverse from where the panel actually is.
    pub(crate) fn set_target(&mut self, open: bool, now: Instant, reduced_motion: bool) -> bool {
        let to = if open { 1.0 } else { 0.0 };
        if !self.held && (self.to - to).abs() < f32::EPSILON {
            return self.animating(now);
        }
        let current = self.fraction(now);
        self.held = false;
        self.from = current;
        self.to = to;
        let distance = (to - current).abs();
        if reduced_motion || distance < 0.001 {
            self.from = to;
            self.started = None;
            self.span = Duration::ZERO;
            return false;
        }
        self.span = DURATION.mul_f32(distance);
        self.started = Some(now);
        true
    }

    /// Jump straight to `open` with no animation: layout/vault
    /// restore and drag-resize, where animating would fight the
    /// state being applied.
    pub(crate) fn snap(&mut self, open: bool) {
        let fraction = if open { 1.0 } else { 0.0 };
        self.from = fraction;
        self.to = fraction;
        self.started = None;
        self.span = Duration::ZERO;
        self.held = false;
    }

    /// Freeze at `fraction` (screenshot seed only).
    pub(crate) fn hold(&mut self, fraction: f32, open: bool) {
        self.from = fraction.clamp(0.0, 1.0);
        self.to = if open { 1.0 } else { 0.0 };
        self.started = None;
        self.span = Duration::ZERO;
        self.held = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(base: Instant, ms: u64) -> Instant {
        base + Duration::from_millis(ms)
    }

    #[test]
    fn opens_eased_over_duration_then_settles() {
        let base = Instant::now();
        let mut anim = SidebarAnim::new(false);
        assert_eq!(anim.fraction(base), 0.0);
        assert!(anim.set_target(true, base, false));
        assert!(anim.animating(at(base, 100)));
        let mid = anim.fraction(at(base, 110));
        // Ease-out: past halfway at half time, not yet done.
        assert!(mid > 0.5 && mid < 1.0, "mid={mid}");
        assert_eq!(anim.fraction(at(base, 220)), 1.0);
        assert!(!anim.animating(at(base, 220)));
        assert!(anim.target_open());
    }

    #[test]
    fn rapid_toggle_reverses_from_current_position() {
        let base = Instant::now();
        let mut anim = SidebarAnim::new(true);
        anim.set_target(false, base, false);
        let closing = anim.fraction(at(base, 80));
        assert!(closing < 1.0 && closing > 0.0);
        // Reverse mid-flight: no jump at the reversal instant.
        anim.set_target(true, at(base, 80), false);
        assert!((anim.fraction(at(base, 80)) - closing).abs() < 0.001);
        // Span scaled by remaining distance: settles before a
        // full-duration run from the reversal would.
        assert_eq!(anim.fraction(at(base, 80 + 220)), 1.0);
        assert!(!anim.animating(at(base, 80 + 220)));
        // And closing again from settled still works (no stuck state).
        anim.set_target(false, at(base, 400), false);
        assert_eq!(anim.fraction(at(base, 400 + 220)), 0.0);
        assert!(!anim.target_open());
    }

    #[test]
    fn reduced_motion_and_snap_are_instant() {
        let base = Instant::now();
        let mut anim = SidebarAnim::new(false);
        assert!(!anim.set_target(true, base, true));
        assert_eq!(anim.fraction(base), 1.0);
        assert!(!anim.animating(base));
        anim.snap(false);
        assert_eq!(anim.fraction(base), 0.0);
        // Same-target retarget is a no-op, not a restart.
        assert!(!anim.set_target(false, base, false));
        assert_eq!(anim.fraction(at(base, 500)), 0.0);
    }

    #[test]
    fn hold_freezes_fraction_for_screenshots() {
        let base = Instant::now();
        let mut anim = SidebarAnim::new(true);
        anim.hold(0.5, true);
        assert_eq!(anim.fraction(base), 0.5);
        assert_eq!(anim.fraction(at(base, 10_000)), 0.5);
        assert!(!anim.animating(base));
        // A real toggle releases the hold and animates from there.
        assert!(anim.set_target(false, base, false));
        assert!((anim.fraction(base) - 0.5).abs() < 0.001);
        assert_eq!(anim.fraction(at(base, 110)), 0.0);
    }
}
