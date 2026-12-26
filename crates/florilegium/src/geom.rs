use crate::*;
use std::f32::consts::{PI, TAU};

// ------------------------------------------------------------- geometry

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pt {
    pub x: f32,
    pub y: f32,
}

impl Pt {
    pub fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
    pub(crate) fn add(self, o: Pt) -> Pt {
        Pt::new(self.x + o.x, self.y + o.y)
    }
    pub(crate) fn sub(self, o: Pt) -> Pt {
        Pt::new(self.x - o.x, self.y - o.y)
    }
    pub(crate) fn scale(self, s: f32) -> Pt {
        Pt::new(self.x * s, self.y * s)
    }
    pub(crate) fn len(self) -> f32 {
        (self.x * self.x + self.y * self.y).sqrt()
    }
    pub(crate) fn norm(self) -> Pt {
        let l = self.len().max(1e-6);
        self.scale(1.0 / l)
    }
    pub(crate) fn rot(self, a: f32) -> Pt {
        let (s, c) = a.sin_cos();
        Pt::new(self.x * c - self.y * s, self.x * s + self.y * c)
    }
    pub(crate) fn dist(self, o: Pt) -> f32 {
        self.sub(o).len()
    }
}

/// Polar offset: angle 0 = up, positive clockwise (screen y down).
pub(crate) fn polar(c: Pt, r: f32, a: f32) -> Pt {
    Pt::new(c.x + r * a.sin(), c.y - r * a.cos())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn inset(&self, d: f32) -> Rect {
        Rect::new(
            self.x + d,
            self.y + d,
            (self.w - 2.0 * d).max(0.0),
            (self.h - 2.0 * d).max(0.0),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seg {
    Move(Pt),
    Line(Pt),
    Cubic(Pt, Pt, Pt),
    Close,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub path: Vec<Seg>,
    pub fill: Option<Paint>,
    pub stroke: Option<Paint>,
    pub width: f32,
}

impl Shape {
    pub(crate) fn filled(path: Vec<Seg>, fill: Paint) -> Self {
        Self {
            path,
            fill: Some(fill),
            stroke: None,
            width: 0.0,
        }
    }
    pub(crate) fn stroked(path: Vec<Seg>, stroke: Paint, width: f32) -> Self {
        Self {
            path,
            fill: None,
            stroke: Some(stroke),
            width,
        }
    }
}

/// Watercolor, upstream layering: flat opaque flood, mottled
/// blotches multiplied over, pooling stroke at the rim (inner half
/// shows), no hard outline. Blotches merge into one dark + one light
/// multi-subpath shape (was 3 shapes); small paths skip mottle.
/// Pooling is tone(0.08)-dark, derived from the base, width scaled
/// by path size like upstream 1.6 * unit(cm).
#[allow(dead_code)] // modular asset helper, kept for new species/themes
pub(crate) fn wash(out: &mut Vec<Shape>, path: &[Seg], base: Paint, _ink: Paint, rng: &mut Rng) {
    out.push(Shape::filled(path.to_vec(), base.alpha(1.0)));
    let centre = path_centre(path);
    let size = path
        .iter()
        .filter_map(|sg| match sg {
            Seg::Move(p) | Seg::Line(p) => Some(*p),
            Seg::Cubic(_, _, p) => Some(*p),
            Seg::Close => None,
        })
        .map(|p| p.dist(centre))
        .fold(0.0f32, f32::max);
    if size > 9.0 {
        // Mottle: darker/lighter blobs inside, shrunk toward the
        // centre as the clip (no clip path in Shape).
        let (mut dark, mut light) = (Vec::new(), Vec::new());
        for i in 0..4 {
            let scale = rng.range(0.35, 0.8);
            let jx = rng.range(-0.18, 0.18) * size;
            let jy = rng.range(-0.18, 0.18) * size;
            let blob = ellipse_path(
                centre.add(Pt::new(jx, jy)),
                size * scale * 0.8,
                size * scale * 0.55,
                rng.range(0.0, PI),
            );
            if i < 3 {
                dark.extend(blob);
            } else {
                light.extend(blob);
            }
        }
        out.push(Shape::filled(dark, base.shade(-0.38).alpha(0.16)));
        out.push(Shape::filled(light, base.shade(0.34).alpha(0.18)));
    }
    out.push(Shape {
        path: path.to_vec(),
        fill: None,
        stroke: Some(base.shade(-0.62).alpha(0.30)),
        width: (size * 0.055).clamp(0.7, 1.9),
    });
}

#[allow(dead_code)] // modular asset helper, kept for new species/themes
pub(crate) fn map_seg(s: Seg, f: impl Fn(Pt) -> Pt) -> Seg {
    match s {
        Seg::Move(p) => Seg::Move(f(p)),
        Seg::Line(p) => Seg::Line(f(p)),
        Seg::Cubic(a, b, c) => Seg::Cubic(f(a), f(b), f(c)),
        Seg::Close => Seg::Close,
    }
}

pub(crate) fn path_centre(path: &[Seg]) -> Pt {
    let (mut sx, mut sy, mut n) = (0.0, 0.0, 0.0);
    for s in path {
        let p = match s {
            Seg::Move(p) | Seg::Line(p) => Some(*p),
            Seg::Cubic(_, _, p) => Some(*p),
            Seg::Close => None,
        };
        if let Some(p) = p {
            sx += p.x;
            sy += p.y;
            n += 1.0;
        }
    }
    if n == 0.0 {
        Pt::default()
    } else {
        Pt::new(sx / n, sy / n)
    }
}

/// Petal/leaf outline, upstream blade(): spine sampled, half-width
/// round_half (obovate: narrow claw, widest at 0.62, elliptical cap)
/// or pointed lanceolate. `width` is max half-width in points.
#[allow(dead_code)] // modular asset helper, kept for new species/themes
pub(crate) fn petal_path(base: Pt, tip: Pt, width: f32, _bulge: f32) -> Vec<Seg> {
    blade_path(base, tip, width, false)
}

#[allow(dead_code)] // modular asset helper, kept for new species/themes
pub(crate) fn blade_path(base: Pt, tip: Pt, width: f32, pointed: bool) -> Vec<Seg> {
    let axis = tip.sub(base);
    let len = axis.len().max(0.001);
    let dir = axis.scale(1.0 / len);
    let side = Pt::new(-dir.y, dir.x);
    let half = |v: f32| -> f32 {
        if pointed {
            width * (2.0 / 1.5) * (PI * v.powf(0.8)).sin().max(0.0).powf(0.85) * (1.0 - 0.3 * v)
        } else if v < 0.62 {
            width * (0.16 + 0.84 * (PI / 2.0 * v / 0.62).sin().max(0.0).powf(1.3))
        } else {
            let q = (v - 0.62) / 0.38;
            width * (1.0 - q * q).max(0.0).sqrt()
        }
    };
    let n = 6;
    let mut pts = Vec::new();
    for i in 0..=n {
        let v = i as f32 / n as f32;
        pts.push(base.add(axis.scale(v)).add(side.scale(half(v))));
    }
    for i in (1..n).rev() {
        let v = i as f32 / n as f32;
        pts.push(base.add(axis.scale(v)).sub(side.scale(half(v))));
    }
    let mut path = curve_path(&pts);
    path.push(Seg::Close);
    path
}

pub(crate) fn circle_path(c: Pt, r: f32) -> Vec<Seg> {
    ellipse_path(c, r, r, 0.0)
}

pub(crate) fn ellipse_path(c: Pt, rx: f32, ry: f32, rot: f32) -> Vec<Seg> {
    let k = 0.5523;
    let p = |x: f32, y: f32| c.add(Pt::new(x, y).rot(rot));
    vec![
        Seg::Move(p(rx, 0.0)),
        Seg::Cubic(p(rx, k * ry), p(k * rx, ry), p(0.0, ry)),
        Seg::Cubic(p(-k * rx, ry), p(-rx, k * ry), p(-rx, 0.0)),
        Seg::Cubic(p(-rx, -k * ry), p(-k * rx, -ry), p(0.0, -ry)),
        Seg::Cubic(p(k * rx, -ry), p(rx, -k * ry), p(rx, 0.0)),
        Seg::Close,
    ]
}

/// Smooth open curve through points (Catmull-Rom as cubics).
pub(crate) fn curve_path(pts: &[Pt]) -> Vec<Seg> {
    if pts.len() < 2 {
        return Vec::new();
    }
    let mut out = vec![Seg::Move(pts[0])];
    for i in 0..pts.len() - 1 {
        let p0 = if i == 0 { pts[0] } else { pts[i - 1] };
        let p1 = pts[i];
        let p2 = pts[i + 1];
        let p3 = if i + 2 < pts.len() { pts[i + 2] } else { p2 };
        let c1 = p1.add(p2.sub(p0).scale(1.0 / 6.0));
        let c2 = p2.sub(p3.sub(p1).scale(1.0 / 6.0));
        out.push(Seg::Cubic(c1, c2, p2));
    }
    out
}

// ------------------------------------------------- tapered ribbons etc.
/// Merge several subpaths into one shape's path (one Shape, many
/// subpaths: streaks/blotches/specks cost one shape, not dozens).
pub(crate) fn merge(paths: Vec<Vec<Seg>>) -> Vec<Seg> {
    paths.into_iter().flatten().collect()
}

/// Irregular blob (upstream ink.blob): n-gon with radial jitter,
/// smoothed. Radii rx/ry, rotated.
pub(crate) fn blob_path(c: Pt, rx: f32, ry: f32, rot: f32, rng: &mut Rng) -> Vec<Seg> {
    let n = 6;
    let mut pts = Vec::new();
    for i in 0..n {
        let a = i as f32 / n as f32 * TAU;
        let j = rng.range(0.72, 1.0);
        pts.push(c.add(Pt::new(rx * j * a.cos(), ry * j * a.sin()).rot(rot)));
    }
    pts.push(pts[0]);
    let mut path = curve_path(&pts);
    path.push(Seg::Close);
    path
}

/// Sample a cubic Bezier.
pub(crate) fn cubic_pts(p0: Pt, p1: Pt, p2: Pt, p3: Pt, n: usize) -> Vec<Pt> {
    (0..=n)
        .map(|i| {
            let t = i as f32 / n as f32;
            let u = 1.0 - t;
            Pt::new(
                u * u * u * p0.x
                    + 3.0 * u * u * t * p1.x
                    + 3.0 * u * t * t * p2.x
                    + t * t * t * p3.x,
                u * u * u * p0.y
                    + 3.0 * u * u * t * p1.y
                    + 3.0 * u * t * t * p2.y
                    + t * t * t * p3.y,
            )
        })
        .collect()
}

/// Tapered filled ribbon along points (upstream streak/stem: a
/// filled shape, not a stroke, so it tapers). Widths are full
/// widths at the ends; the first 12% swells in like upstream streak.
pub(crate) fn ribbon_path(pts: &[Pt], w0: f32, w1: f32) -> Vec<Seg> {
    if pts.len() < 2 {
        return Vec::new();
    }
    let n = pts.len();
    let mut left = Vec::new();
    let mut right = Vec::new();
    for i in 0..n {
        let u = i as f32 / (n - 1) as f32;
        let w = (w0 + (w1 - w0) * u) * if u < 0.12 { 0.4 + 5.0 * u } else { 1.0 } * 0.5;
        let a = pts[i.saturating_sub(1)];
        let b = pts[(i + 1).min(n - 1)];
        let d = b.sub(a).norm();
        let side = Pt::new(-d.y, d.x);
        left.push(pts[i].add(side.scale(w)));
        right.push(pts[i].sub(side.scale(w)));
    }
    let mut outline = left;
    outline.extend(right.into_iter().rev());
    outline.push(outline[0]);
    let mut path = curve_path(&outline);
    path.push(Seg::Close);
    path
}

/// Tapered ribbon along one cubic (upstream streak3).
pub(crate) fn streak_path(p0: Pt, p1: Pt, p2: Pt, p3: Pt, w0: f32, w1: f32) -> Vec<Seg> {
    ribbon_path(&cubic_pts(p0, p1, p2, p3, 4), w0, w1)
}

/// Blade with bent spine, wavy margin and optional tip notch
/// (upstream M.petal outline): spine bends `bend` (points, sideways
/// at the tip, quadratic), half(v) gives half-width, wave is margin
/// noise amplitude (points), notch depth fraction at the tip.
pub(crate) fn blade2(
    base: Pt,
    tip: Pt,
    bend: f32,
    notch: f32,
    wave: f32,
    phase: f32,
    half: impl Fn(f32) -> f32,
) -> Vec<Seg> {
    let axis = tip.sub(base);
    let len = axis.len().max(0.001);
    let dir = axis.scale(1.0 / len);
    let side = Pt::new(-dir.y, dir.x);
    let spine = |v: f32| base.add(axis.scale(v)).add(side.scale(bend * v * v));
    let n = 11;
    let mut pts = Vec::new();
    for i in 0..=n {
        let v = i as f32 / n as f32;
        let e =
            wave * (v * 19.0 + phase).sin() * v + wave * 0.6 * (v * 43.0 + phase * 2.7).sin() * v;
        let nt = if notch > 0.0 && v > 0.9 {
            notch * len * (v - 0.9) * 10.0 * (1.0 - (v - 0.9) * 10.0)
        } else {
            0.0
        };
        pts.push(spine(v).add(side.scale(half(v) + e)).sub(dir.scale(nt)));
    }
    for i in (1..n).rev() {
        let v = i as f32 / n as f32;
        let e = wave * (v * 19.0 + phase + 40.0).sin() * v
            + wave * 0.6 * (v * 43.0 + phase * 1.3).sin() * v;
        let nt = if notch > 0.0 && v > 0.9 {
            notch * len * (v - 0.9) * 10.0 * (1.0 - (v - 0.9) * 10.0)
        } else {
            0.0
        };
        pts.push(spine(v).sub(side.scale(half(v) + e)).sub(dir.scale(nt)));
    }
    let mut path = curve_path(&pts);
    path.push(Seg::Close);
    path
}

/// Obovate petal half-width (upstream round_half): narrow claw,
/// widest W at v=0.62, elliptical cap.
pub(crate) fn round_half(w: f32, v: f32) -> f32 {
    if v < 0.62 {
        w * (0.16 + 0.84 * (PI / 2.0 * v / 0.62).sin().max(0.0).powf(1.3))
    } else {
        let q = (v - 0.62) / 0.38;
        w * (1.0 - q * q).max(0.0).sqrt()
    }
}

/// Pointed petal half-width (upstream): W*2*sin(pi v^0.8)^0.85*(1-0.3v).
pub(crate) fn pointed_half(w: f32, v: f32) -> f32 {
    w * 2.0 * (PI * v.powf(0.8)).sin().max(0.0).powf(0.85) * (1.0 - 0.3 * v)
}

/// Leaf envelope half-width (upstream M.leaf): W*2.3*v^0.55*(1-v)^0.95,
/// max ~0.85W near v=0.37. Leaflet: W*2.2*v^0.5*(1-v)^0.9.
pub(crate) fn leaf_half(w: f32, v: f32, leaflet: bool) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if leaflet {
        w * 2.2 * v.powf(0.5) * (1.0 - v).powf(0.9)
    } else {
        w * 2.3 * v.powf(0.55) * (1.0 - v).powf(0.95)
    }
}
