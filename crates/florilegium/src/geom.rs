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
/// shows), no hard outline. `base` is a tone() colour.
pub(crate) fn wash(out: &mut Vec<Shape>, path: &[Seg], base: Paint, ink: Paint, rng: &mut Rng) {
    out.push(Shape::filled(path.to_vec(), base.alpha(1.0)));
    // Mottle: darker/lighter blobs inside, clipped by shrinking
    // toward the centre (no clip path in Shape; shrink is the clip).
    let centre = path_centre(path);
    for _ in 0..7 {
        let scale = rng.range(0.45, 0.85);
        let jx = rng.range(-3.0, 3.0);
        let jy = rng.range(-3.0, 3.0);
        let blob: Vec<Seg> = path.iter().map(|sg| map_seg(*sg, |pt| {
            centre.add(pt.sub(centre).scale(scale)).add(Pt::new(jx, jy))
        })).collect();
        let c = if rng.chance(0.6) { base.shade(-0.18) } else { base.shade(0.22) };
        out.push(Shape::filled(blob, c.alpha(rng.range(0.10, 0.24))));
    }
    // Pooling at the edge.
    out.push(Shape {
        path: path.to_vec(),
        fill: None,
        stroke: Some(ink.alpha(0.30)),
        width: 1.4,
    });
}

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
pub(crate) fn petal_path(base: Pt, tip: Pt, width: f32, _bulge: f32) -> Vec<Seg> {
    blade_path(base, tip, width, false)
}

pub(crate) fn blade_path(base: Pt, tip: Pt, width: f32, pointed: bool) -> Vec<Seg> {
    let axis = tip.sub(base);
    let len = axis.len().max(0.001);
    let dir = axis.scale(1.0 / len);
    let side = Pt::new(-dir.y, dir.x);
    let half = |v: f32| -> f32 {
        if pointed {
            width * 2.0 * (PI * v.powf(0.8)).sin().powf(0.85) * (1.0 - 0.3 * v) * 0.5
        } else if v < 0.62 {
            width * (0.16 + 0.84 * (PI / 2.0 * v / 0.62).sin().powf(1.3))
        } else {
            let q = (v - 0.62) / 0.38;
            width * (1.0 - q * q).max(0.0).sqrt()
        }
    };
    let n = 18;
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

