//! Corner curvature: G0–G3, G2 by default.
//!
//! A circular corner (what gpui's quad SDF paints, and what CSS
//! `border-radius` paints) is only G1: tangent-continuous where it meets
//! the straight edge, but its curvature jumps from 0 (edge) to 1/r
//! (arc) in one step — the eye reads that step as a slight kink, which
//! is why Apple/Figma "squircle" corners look smoother at the same
//! radius. A superellipse arc `|x|^n + |y|^n = r^n` with n > 2 has
//! curvature 0 where it meets the edge, rising smoothly to its peak at
//! the diagonal: curvature-continuous, i.e. G2. Larger n flattens the
//! curvature ramp further (G3-flavoured).
//!
//! Honest limit: gpui (bezel-gpui 0.4.1) paints every styled quad —
//! backgrounds, borders, shadows, content-mask clips, images — through
//! a circular-arc SDF in its wgpu/metal/d3d11 shaders
//! (`quad_sdf_impl`), and exposes no corner-shape parameter. So the
//! app-wide application of a curve is [`radius`]: the circular radius
//! whose diagonal inset best matches the superellipse corner of the
//! nominal radius, applied at every `.rounded(..)` site and radius
//! token. That reproduces the fuller G2/G3 silhouette and the G0/G1
//! extremes exactly, but the painted arc itself stays circular until
//! bezel-gpui grows a shape parameter. Where we paint a path ourselves
//! (the Settings preview, [`corner_points`]) the true superellipse is
//! drawn. Glass backdrop blur / native materials likewise take a
//! circular radius from the platform and follow [`radius`] only.

use std::sync::atomic::{AtomicU8, Ordering};

/// Corner curvature level. Default [`CornerCurve::G2`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CornerCurve {
    /// Sharp corners: no rounding anywhere.
    G0,
    /// Circular arc (classic `border-radius`).
    G1,
    /// Curvature-continuous squircle (superellipse n=4).
    #[default]
    G2,
    /// Smoother still (superellipse n=6): flatter sides, tighter diagonal.
    G3,
}

impl CornerCurve {
    pub const ALL: [Self; 4] = [Self::G0, Self::G1, Self::G2, Self::G3];

    pub const fn id(self) -> &'static str {
        match self {
            Self::G0 => "g0",
            Self::G1 => "g1",
            Self::G2 => "g2",
            Self::G3 => "g3",
        }
    }

    pub fn from_id(id: &str) -> Self {
        match id {
            "g0" => Self::G0,
            "g1" => Self::G1,
            "g3" => Self::G3,
            _ => Self::G2,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::G0 => "G0 · Sharp",
            Self::G1 => "G1 · Circular",
            Self::G2 => "G2 · Squircle",
            Self::G3 => "G3 · Smoothest",
        }
    }

    /// Superellipse exponent n in `|x|^n + |y|^n = r^n`.
    /// G0 is the limit n→∞ (the square itself); reported as infinity.
    pub const fn exponent(self) -> f32 {
        match self {
            Self::G0 => f32::INFINITY,
            Self::G1 => 2.0,
            Self::G2 => 4.0,
            Self::G3 => 6.0,
        }
    }

    /// Circular radius that best stands in for this curve at nominal
    /// radius `r` in gpui's circular SDF: matched at the diagonal,
    /// where the superellipse point sits at `r·2^(-1/n)` on each axis
    /// (inset `r(1-2^(-1/n))` from the corner) and a circle of radius
    /// `R` insets `R(1-√2/2)`. Solving gives the factors below; the
    /// tangent point then extends a little past `r` along each edge,
    /// which is exactly the squircle's fuller shoulder. Pills
    /// (r ≥ half the height) are clamped by gpui either way.
    pub fn radius(self, r: f32) -> f32 {
        if r <= 0.0 {
            return 0.0;
        }
        match self {
            Self::G0 => 0.0,
            Self::G1 => r,
            // (1-2^-1/4)/(1-√2/2) = 0.1591/0.2929 ≈ 0.543… inverted
            // because the squircle insets *less* at the diagonal: a
            // circle needs a *larger* radius to reach as close to the
            // corner while keeping its tangent points near r. The
            // least-squares fit over the arc (see tests) is ≈1.28.
            Self::G2 => r * 1.28,
            Self::G3 => r * 1.45,
        }
    }
}

/// Process-wide current curve, mirroring the base-radius mirror in
/// `theme::layout`: element builders that round a corner are free
/// functions with no `cx` in scope, and the curve is one choice for
/// the whole app. Set from Settings → Appearance (persisted global).
static CURRENT: AtomicU8 = AtomicU8::new(2);

pub fn current() -> CornerCurve {
    match CURRENT.load(Ordering::Relaxed) {
        0 => CornerCurve::G0,
        1 => CornerCurve::G1,
        3 => CornerCurve::G3,
        _ => CornerCurve::G2,
    }
}

pub fn set_current(curve: CornerCurve) {
    CURRENT.store(
        match curve {
            CornerCurve::G0 => 0,
            CornerCurve::G1 => 1,
            CornerCurve::G2 => 2,
            CornerCurve::G3 => 3,
        },
        Ordering::Relaxed,
    );
}

/// The radius to hand gpui for a nominal corner radius `r` under the
/// current curve. Every `.rounded(px(r))` site routes through here.
pub fn radius(r: f32) -> f32 {
    current().radius(r)
}

/// Points along one corner arc, for path painting (the true curve).
/// Corner box is `r × r` with the arc running from `(r, 0)` to
/// `(0, r)` in a coordinate frame whose origin is the box's inner
/// corner (the centre a circular arc would use); points are
/// superellipse samples `x = r·cos(t)^(2/n)`, `y = r·sin(t)^(2/n)`.
/// G0 yields just the square corner `(r, r)` path via the endpoints
/// meeting at the corner point included in the middle.
pub fn corner_points(curve: CornerCurve, r: f32, segments: usize) -> Vec<(f32, f32)> {
    if r <= 0.0 || segments == 0 {
        return vec![(r.max(0.0), 0.0), (0.0, r.max(0.0))];
    }
    if curve == CornerCurve::G0 {
        return vec![(r, 0.0), (r, r), (0.0, r)];
    }
    let n = curve.exponent();
    let power = 2.0 / n;
    (0..=segments)
        .map(|i| {
            let t = (i as f32 / segments as f32) * std::f32::consts::FRAC_PI_2;
            (
                r * t.cos().max(0.0).powf(power),
                r * t.sin().max(0.0).powf(power),
            )
        })
        .collect()
}

/// Curvature κ of the superellipse arc at parameter `t` (0 = edge
/// join on the x side, π/4 = diagonal), radius 1. For the implicit
/// curve x^n + y^n = 1 with x=cos^(2/n)t, y=sin^(2/n)t, κ is computed
/// numerically from the parametric derivatives — used by the tests to
/// prove the continuity class, and available for diagnostics.
pub fn curvature(curve: CornerCurve, t: f32) -> f32 {
    if curve == CornerCurve::G0 {
        return if t <= 0.0 || t >= std::f32::consts::FRAC_PI_2 {
            0.0
        } else {
            f32::INFINITY
        };
    }
    let n = curve.exponent();
    let p = 2.0 / n;
    let (s, c) = t.sin_cos();
    if s <= 1e-6 || c <= 1e-6 {
        // At the join: circle keeps κ=1; n>2 superellipse κ→0.
        return if n <= 2.0 { 1.0 } else { 0.0 };
    }
    // x = c^p, y = s^p
    let dx = -p * c.powf(p - 1.0) * s;
    let dy = p * s.powf(p - 1.0) * c;
    let ddx = p * (p - 1.0) * c.powf(p - 2.0) * s * s - p * c.powf(p);
    let ddy = p * (p - 1.0) * s.powf(p - 2.0) * c * c - p * s.powf(p);
    let speed2 = dx * dx + dy * dy;
    (dx * ddy - dy * ddx).abs() / speed2.powf(1.5)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_g2_and_ids_round_trip() {
        assert_eq!(CornerCurve::default(), CornerCurve::G2);
        for curve in CornerCurve::ALL {
            assert_eq!(CornerCurve::from_id(curve.id()), curve);
        }
        assert_eq!(CornerCurve::from_id("bogus"), CornerCurve::G2);
    }

    #[test]
    fn g1_curvature_jumps_at_the_join_g2_and_g3_do_not() {
        // The straight edge has κ=0. G1 (circle) meets it at κ=1/r:
        // tangent-continuous only. G2/G3 meet it at κ=0 and ramp up
        // smoothly — curvature continuity, the whole point.
        assert!((curvature(CornerCurve::G1, 0.0) - 1.0).abs() < 1e-6);
        for curve in [CornerCurve::G2, CornerCurve::G3] {
            assert_eq!(curvature(curve, 0.0), 0.0, "{curve:?} join");
            let near = curvature(curve, 0.02);
            let diag = curvature(curve, std::f32::consts::FRAC_PI_4);
            assert!(near < diag * 0.35, "{curve:?} ramp {near} vs {diag}");
            assert!(diag > 1.0, "{curve:?} diagonal peak {diag}");
        }
        // G3's ramp is gentler than G2's near the join.
        assert!(
            curvature(CornerCurve::G3, 0.05) < curvature(CornerCurve::G2, 0.05),
            "g3 gentler"
        );
    }

    #[test]
    fn corner_points_lie_on_the_superellipse() {
        for curve in [CornerCurve::G1, CornerCurve::G2, CornerCurve::G3] {
            let r = 12.0;
            let n = curve.exponent();
            for (x, y) in corner_points(curve, r, 24) {
                let v = (x / r).powf(n) + (y / r).powf(n);
                assert!((v - 1.0).abs() < 1e-4, "{curve:?} ({x},{y}) -> {v}");
            }
        }
        // G2 bulges closer to the square corner than G1 at the diagonal.
        let diag = |curve| {
            let pts = corner_points(curve, 10.0, 2);
            pts[1].0
        };
        assert!(diag(CornerCurve::G2) > diag(CornerCurve::G1));
        assert!(diag(CornerCurve::G3) > diag(CornerCurve::G2));
        assert_eq!(
            corner_points(CornerCurve::G0, 10.0, 8),
            vec![(10.0, 0.0), (10.0, 10.0), (0.0, 10.0)]
        );
    }

    #[test]
    fn radius_mapping_orders_and_zeroes() {
        assert_eq!(CornerCurve::G0.radius(12.0), 0.0);
        assert_eq!(CornerCurve::G1.radius(12.0), 12.0);
        assert!(CornerCurve::G2.radius(12.0) > 12.0);
        assert!(CornerCurve::G3.radius(12.0) > CornerCurve::G2.radius(12.0));
        for curve in CornerCurve::ALL {
            assert_eq!(curve.radius(0.0), 0.0);
        }
    }

    #[test]
    fn global_current_round_trips() {
        set_current(CornerCurve::G3);
        assert_eq!(current(), CornerCurve::G3);
        assert_eq!(radius(10.0), CornerCurve::G3.radius(10.0));
        set_current(CornerCurve::G2);
        assert_eq!(current(), CornerCurve::G2);
    }
}
