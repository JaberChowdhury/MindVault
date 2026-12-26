//! Visitors, ported from upstream florilegium-native.lua (the visitor
//! section) + florilegium-species.lua VKINDS trait tables: each kind
//! samples its genome (ground, wing apex/edge/tails, the nymphalid
//! groundplan pattern systems, bands, hair, spots, shell coil, bill…)
//! from the same weighted distributions, then paints in the kind's
//! local unit (y up, head toward +y) with upstream outlines.
//! No clip paths in Shape: pattern geometry is inset/clipped by
//! construction; veins, net, fur and ribs are single multi-subpath
//! shapes so counts stay sane at margin size.

use crate::*;
use std::f32::consts::{PI, TAU};

// ---------------------------------------------------------------- frame
#[derive(Clone, Copy)]
pub(crate) struct Frame {
    pub c: Pt,
    pub s: f32,
    pub fx: f32, // mirror x (facing / handedness)
}
impl Frame {
    pub(crate) fn new(c: Pt, s: f32, fx: f32) -> Self {
        Self { c, s, fx }
    }
    pub(crate) fn p(&self, x: f32, y: f32) -> Pt {
        Pt::new(self.c.x + self.fx * x * self.s, self.c.y - y * self.s)
    }
    pub(crate) fn pts(&self, v: &[(f32, f32)]) -> Vec<Pt> {
        v.iter().map(|&(x, y)| self.p(x, y)).collect()
    }
}

/// Closed Catmull-Rom through points.
pub(crate) fn closed(pts: &[Pt]) -> Vec<Seg> {
    let n = pts.len();
    if n < 3 {
        return curve_path(pts);
    }
    let mut out = vec![Seg::Move(pts[0])];
    for i in 0..n {
        let p0 = pts[(i + n - 1) % n];
        let p1 = pts[i];
        let p2 = pts[(i + 1) % n];
        let p3 = pts[(i + 2) % n];
        out.push(Seg::Cubic(
            p1.add(p2.sub(p0).scale(1.0 / 6.0)),
            p2.sub(p3.sub(p1).scale(1.0 / 6.0)),
            p2,
        ));
    }
    out.push(Seg::Close);
    out
}
pub(crate) fn poly(pts: &[Pt]) -> Vec<Seg> {
    let mut out = Vec::with_capacity(pts.len() + 1);
    for (i, p) in pts.iter().enumerate() {
        out.push(if i == 0 { Seg::Move(*p) } else { Seg::Line(*p) });
    }
    out.push(Seg::Close);
    out
}
/// Tapered ribbon along pts, half-widths wa->wb (upstream taper/streak).
pub(crate) fn ribbon(pts: &[Pt], wa: f32, wb: f32) -> Vec<Seg> {
    let n = pts.len();
    if n < 2 {
        return Vec::new();
    }
    let ws: Vec<f32> = (0..n)
        .map(|i| wa + (wb - wa) * i as f32 / (n - 1) as f32)
        .collect();
    ribbon_w(pts, &ws)
}
pub(crate) fn ribbon_w(pts: &[Pt], ws: &[f32]) -> Vec<Seg> {
    let n = pts.len();
    if n < 2 {
        return Vec::new();
    }
    let mut left = Vec::with_capacity(n);
    let mut right = Vec::with_capacity(n);
    for i in 0..n {
        let d = if i == 0 {
            pts[1].sub(pts[0])
        } else if i == n - 1 {
            pts[n - 1].sub(pts[n - 2])
        } else {
            pts[i + 1].sub(pts[i - 1])
        };
        let d = d.norm();
        let nor = Pt::new(-d.y, d.x).scale(ws[i]);
        left.push(pts[i].add(nor));
        right.push(pts[i].sub(nor));
    }
    let mut all = left;
    all.extend(right.iter().rev());
    closed(&all)
}
/// Ribbon thin at both ends, w half-width in the middle (upstream swell).
pub(crate) fn swell(pts: &[Pt], w: f32) -> Vec<Seg> {
    let n = pts.len();
    if n < 2 {
        return Vec::new();
    }
    let ws: Vec<f32> = (0..n)
        .map(|i| w * (PI * i as f32 / (n - 1) as f32).sin().max(0.04))
        .collect();
    ribbon_w(pts, &ws)
}
pub(crate) fn fill(out: &mut Vec<Shape>, path: Vec<Seg>, col: Paint) {
    if !path.is_empty() {
        out.push(Shape::filled(path, col));
    }
}
pub(crate) fn stroke(out: &mut Vec<Shape>, path: Vec<Seg>, col: Paint, w: f32) {
    if !path.is_empty() {
        out.push(Shape::stroked(path, col, w.max(0.15)));
    }
}
/// Many open polylines as ONE stroked shape.
pub(crate) fn lines(out: &mut Vec<Shape>, segs: &[Vec<Pt>], col: Paint, w: f32) {
    let mut path = Vec::new();
    for s in segs {
        if s.len() < 2 {
            continue;
        }
        path.push(Seg::Move(s[0]));
        for p in &s[1..] {
            path.push(Seg::Line(*p));
        }
    }
    stroke(out, path, col, w);
}
pub(crate) fn ell_pts(f: &Frame, cx: f32, cy: f32, rx: f32, ry: f32, n: usize) -> Vec<Pt> {
    (0..n)
        .map(|i| {
            let a = TAU * i as f32 / n as f32;
            f.p(cx + rx * a.cos(), cy + ry * a.sin())
        })
        .collect()
}
pub(crate) fn blob_pts(
    rng: &mut Rng,
    f: &Frame,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    jit: f32,
    n: usize,
) -> Vec<Pt> {
    (0..n)
        .map(|i| {
            let a = TAU * i as f32 / n as f32;
            let k = 1.0 + rng.sym(jit);
            f.p(cx + rx * k * a.cos(), cy + ry * k * a.sin())
        })
        .collect()
}
/// Translucent mottling inside a closed outline (shrunk toward centroid).
pub(crate) fn mottle(out: &mut Vec<Shape>, pts: &[Pt], base: Paint, rng: &mut Rng, n: usize) {
    if pts.is_empty() {
        return;
    }
    let cen = pts
        .iter()
        .fold(Pt::default(), |a, p| a.add(*p))
        .scale(1.0 / pts.len() as f32);
    for _ in 0..n {
        let sc = rng.range(0.4, 0.72);
        let off = Pt::new(rng.sym(0.12), rng.sym(0.12)).scale((pts[0].dist(cen)).max(1.0));
        let blob: Vec<Pt> = pts
            .iter()
            .map(|p| cen.add(p.sub(cen).scale(sc)).add(off))
            .collect();
        let c = if rng.chance(0.6) {
            base.shade(-0.2)
        } else {
            base.shade(0.24)
        };
        fill(out, closed(&blob), c.alpha(rng.range(0.10, 0.22)));
    }
}
pub(crate) fn wpick(rng: &mut Rng, table: &[(i32, u32)]) -> i32 {
    let tot: u32 = table.iter().map(|t| t.1).sum();
    let mut x = (rng.u() * tot as f32) as u32;
    for &(v, w) in table {
        if x < w {
            return v;
        }
        x -= w;
    }
    table[table.len() - 1].0
}

// Ground: 0 ink, 1 pale, 2 dark, 3 copper (upstream pen.accent ramp).
#[derive(Clone, Copy)]
pub(crate) struct Ground {
    pub copper: bool,
    pub dt: f32, // tone shift from pale/dark
}
pub(crate) fn tone(pal: &Palette, t: f32) -> Paint {
    pal.tone(t.clamp(0.02, 0.97))
}
pub(crate) fn copper(pal: &Palette, t: f32) -> Paint {
    // Copper ramp anchored like the ink ramp: t .32 ~ base accent.
    pal.accent.shade(((t - 0.32) * 1.5).clamp(-0.62, 0.72))
}
pub(crate) fn gt(pal: &Palette, g: Ground, t: f32) -> Paint {
    if g.copper {
        copper(pal, t + g.dt)
    } else {
        tone(pal, t + g.dt)
    }
}
pub(crate) fn white(pal: &Palette) -> Paint {
    tone(pal, 0.93)
}
fn ground_of(rng: &mut Rng, table: &[(i32, u32)]) -> Ground {
    match wpick(rng, table) {
        1 => Ground {
            copper: false,
            dt: 0.30,
        },
        2 => Ground {
            copper: false,
            dt: -0.12,
        },
        3 => Ground {
            copper: true,
            dt: 0.0,
        },
        _ => Ground {
            copper: false,
            dt: 0.0,
        },
    }
}
const INK: i32 = 0;
const PALE: i32 = 1;
const DARK: i32 = 2;
const COPPER: i32 = 3;

impl Painter<'_> {
    pub(crate) fn visitor(&mut self, kind: VisitorKind, c: Pt, r: f32, flip: f32, rng: &mut Rng) {
        let fx = if flip < 0.0 { -1.0 } else { 1.0 };
        match kind {
            VisitorKind::Butterfly | VisitorKind::Moth | VisitorKind::Hawkmoth => {
                self.lepid(kind, c, r, fx, rng)
            }
            VisitorKind::Bee
            | VisitorKind::Bumblebee
            | VisitorKind::SolitaryBee
            | VisitorKind::Hoverfly => self.bee(kind, c, r, fx, rng),
            VisitorKind::Dragonfly | VisitorKind::Damselfly => self.odo(kind, c, r, fx, rng),
            VisitorKind::Ladybird | VisitorKind::Beetle => self.beetle(kind, c, r, fx, rng),
            VisitorKind::Caterpillar => self.caterpillar(c, r, fx, rng),
            VisitorKind::Snail => self.snail(c, r, fx, rng),
            VisitorKind::Bird | VisitorKind::Hummingbird => self.bird(kind, c, r, fx, rng),
        }
    }
}

// ------------------------------------------------------------ lepidoptera
// Wing outlines + apex variants, upstream WSHAPE/APEX (half-span units).
const FW: [(f32, f32); 8] = [
    (0.05, 0.10),
    (0.30, 0.45),
    (0.65, 0.68),
    (0.92, 0.66),
    (1.0, 0.50),
    (0.88, 0.25),
    (0.55, 0.05),
    (0.15, -0.02),
];
const HW: [(f32, f32); 7] = [
    (0.06, -0.02),
    (0.45, -0.02),
    (0.72, -0.22),
    (0.70, -0.50),
    (0.50, -0.72),
    (0.25, -0.70),
    (0.08, -0.35),
];

struct Lepid {
    g: Ground,
    t: f32,
    apex: i32,
    dep: f32,
    tails: i32,
    basal: bool,
    central: i32,
    discal: bool,
    border: i32,
    eyes: i32,
    rings: i32,
    parafocal: bool,
    lunules: i32,
    veins: bool,
    antenna: i32, // 0 club 1 thread 2 feathery
    bands: i32,
    hair: f32,
    pose: i32, // 0 open 1 closed 2 tent 3 flat 4 hover
    fw: Vec<(f32, f32)>,
    hw: Vec<(f32, f32)>,
    cw: f32,
    cj: f32,
}

impl Painter<'_> {
    fn lepid(&mut self, kind: VisitorKind, c: Pt, r: f32, fx: f32, rng: &mut Rng) {
        let fine = r > 15.0;
        let mut l = match kind {
            VisitorKind::Butterfly => Lepid {
                g: ground_of(rng, &[(INK, 5), (COPPER, 3), (PALE, 2), (DARK, 1)]),
                t: rng.range(0.26, 0.40),
                apex: wpick(rng, &[(0, 4), (1, 3), (2, 1)]),
                dep: match wpick(rng, &[(0, 5), (1, 3), (2, 1)]) {
                    1 => 0.045,
                    2 => 0.09,
                    _ => 0.0,
                },
                tails: wpick(rng, &[(0, 7), (1, 2), (2, 1)]),
                basal: rng.chance(0.5),
                central: wpick(rng, &[(0, 3), (1, 2), (2, 1)]),
                discal: rng.chance(0.5),
                border: wpick(rng, &[(2, 3), (1, 2), (3, 1), (0, 2)]), // 2 eyes 1 spots 3 band 0 none
                eyes: 0,
                rings: 0,
                parafocal: false,
                lunules: rng.int(0, 2),
                veins: rng.chance(0.75),
                antenna: 0,
                bands: 0,
                hair: 0.0,
                pose: if rng.chance(0.6) { 0 } else { 1 },
                fw: vec![],
                hw: vec![],
                cw: 0.0,
                cj: 0.0,
            },
            VisitorKind::Moth => Lepid {
                g: ground_of(rng, &[(PALE, 4), (DARK, 3), (INK, 2), (COPPER, 1)]),
                t: rng.range(0.30, 0.50),
                apex: wpick(rng, &[(0, 3), (1, 2)]),
                dep: if rng.chance(0.2) { 0.045 } else { 0.0 },
                tails: 0,
                basal: rng.chance(0.5),
                central: wpick(rng, &[(1, 3), (2, 1), (0, 1)]),
                discal: rng.chance(0.75),
                border: wpick(rng, &[(3, 2), (1, 2), (2, 1), (0, 1)]),
                eyes: 0,
                rings: 0,
                parafocal: false,
                lunules: rng.int(0, 2),
                veins: rng.chance(0.33),
                antenna: if rng.chance(0.6) { 1 } else { 2 },
                bands: 0,
                hair: rng.range(0.3, 0.8),
                pose: if rng.chance(0.6) { 2 } else { 3 },
                fw: vec![],
                hw: vec![],
                cw: 0.0,
                cj: 0.0,
            },
            _ => Lepid {
                // hawkmoth
                g: ground_of(rng, &[(DARK, 2), (PALE, 1), (COPPER, 1)]),
                t: rng.range(0.30, 0.48),
                apex: 3,
                dep: 0.0,
                tails: 0,
                basal: rng.chance(0.5),
                central: wpick(rng, &[(1, 2), (0, 1)]),
                discal: rng.chance(0.5),
                border: wpick(rng, &[(3, 2), (0, 1)]),
                eyes: 0,
                rings: 0,
                parafocal: false,
                lunules: rng.int(0, 1),
                veins: rng.chance(0.33),
                antenna: 1,
                bands: rng.int(3, 6),
                hair: rng.range(0.4, 0.8),
                pose: 4,
                fw: vec![],
                hw: vec![],
                cw: 0.0,
                cj: 0.0,
            },
        };
        if l.border == 2 {
            l.eyes = rng.int(1, 6);
            l.rings = rng.int(1, 3);
            l.parafocal = rng.chance(0.5);
        } else if l.border == 1 {
            l.eyes = rng.int(3, 7);
        }
        // wing shapes with apex + jitter
        l.fw = FW.to_vec();
        l.hw = HW.to_vec();
        match l.apex {
            1 => {
                l.fw[2] = (0.66, 0.70);
                l.fw[3] = (1.0, 0.72);
                l.fw[4] = (0.98, 0.52);
            }
            2 => {
                l.fw[2] = (0.66, 0.72);
                l.fw[3] = (1.04, 0.78);
                l.fw[4] = (0.90, 0.55);
            }
            3 => {
                l.fw = vec![
                    (0.05, 0.08),
                    (0.35, 0.36),
                    (0.72, 0.42),
                    (1.0, 0.38),
                    (0.97, 0.28),
                    (0.70, 0.16),
                    (0.38, 0.04),
                    (0.12, -0.02),
                ];
                l.hw = vec![
                    (0.06, -0.02),
                    (0.40, -0.02),
                    (0.55, -0.12),
                    (0.52, -0.28),
                    (0.38, -0.38),
                    (0.20, -0.36),
                    (0.07, -0.20),
                ];
            }
            _ => {}
        }
        for w in [&mut l.fw, &mut l.hw] {
            for p in w.iter_mut() {
                p.0 += rng.sym(0.03);
                p.1 += rng.sym(0.03);
            }
        }
        l.cw = rng.range(0.07, 0.11);
        l.cj = rng.sym(0.04);
        if l.pose == 1 {
            l.t = (l.t + 0.12).min(0.8);
        }

        let f = Frame::new(Pt::new(c.x, c.y + r * 0.02), r, fx);
        let (sides, xs, rf, rh, passes): (i32, f32, f32, f32, i32) = match l.pose {
            1 => (1, 0.52, 18.0, 18.0, 1),  // closed, side view
            2 => (2, 0.8, -58.0, -38.0, 1), // tent
            3 => (2, 1.0, -18.0, -10.0, 1), // flat
            4 => (2, 1.0, 14.0, 14.0, 2),   // hover blur
            _ => (2, 1.0, 0.0, 0.0, 1),
        };
        for side in 0..sides {
            let sx = if sides == 1 || side == 0 { 1.0 } else { -1.0 };
            for pass in 0..passes {
                let (rf, rh) = if passes == 2 {
                    let a = if pass == 0 { 14.0 } else { -14.0 };
                    (a, a)
                } else {
                    (rf, rh)
                };
                let op = if passes == 2 { 0.42 } else { 1.0 };
                // hindwing first, then forewing (closed: fore first)
                let order: [(bool, f32); 2] = if sides == 1 {
                    [(true, rf), (false, rh)]
                } else {
                    [(false, rh), (true, rf)]
                };
                for (is_fw, rot) in order {
                    self.wing(&f, &l, is_fw, sx, xs, rot, op, fine, rng);
                }
            }
        }
        self.lepid_body(&f, &l, kind, sides, fine, rng);
    }

    #[allow(clippy::too_many_arguments)]
    fn wing(
        &mut self,
        f: &Frame,
        l: &Lepid,
        is_fw: bool,
        sx: f32,
        xs: f32,
        rot_deg: f32,
        op: f32,
        fine: bool,
        rng: &mut Rng,
    ) {
        let src = if is_fw { &l.fw } else { &l.hw };
        let (m0, m1) = if is_fw {
            (3usize, 5usize)
        } else {
            (2usize, 5usize)
        }; // edge pt range (0-based)
        // outline with scalloped/toothed edge + swallowtail
        let mut pts: Vec<(f32, f32)> = Vec::new();
        for (i, p) in src.iter().enumerate() {
            pts.push(*p);
            if !is_fw && l.tails == 1 && i == 4 {
                let (hx, hy) = src[4];
                for q in [
                    (-0.05, -0.04),
                    (-0.06, -0.19),
                    (-0.10, -0.25),
                    (-0.15, -0.20),
                    (-0.13, -0.04),
                ] {
                    pts.push((hx + q.0, hy + q.1));
                }
            }
            if l.dep > 0.0 && i >= m0 && i < m1 {
                let b = src[i + 1];
                for j in 1..4 {
                    let t = j as f32 / 4.0;
                    let (mut x, mut y) = (p.0 + (b.0 - p.0) * t, p.1 + (b.1 - p.1) * t);
                    if j % 2 == 1 {
                        x *= 1.0 - l.dep;
                        y *= 1.0 - l.dep;
                    }
                    pts.push((x, y));
                }
            }
        }
        // transform: rotate about root (0.04,0), mirror, x-scale
        let rot = rot_deg.to_radians();
        let xf = |x: f32, y: f32| -> Pt {
            let (dx, dy) = (x - 0.04, y);
            let (rx, ry) = (
                0.04 + dx * rot.cos() - dy * rot.sin(),
                dx * rot.sin() + dy * rot.cos(),
            );
            f.p(sx * rx * xs, ry)
        };
        let wpts: Vec<Pt> = pts.iter().map(|&(x, y)| xf(x, y)).collect();
        let t = if is_fw { l.t } else { l.t + 0.06 };
        let base = gt(self.pal, l.g, t);
        fill(&mut self.out, closed(&wpts), base.alpha(op));
        if op < 1.0 {
            return;
        } // hover blur: no pattern
        mottle(&mut self.out, &wpts, base, rng, if fine { 4 } else { 2 });
        let cen = wpts
            .iter()
            .fold(Pt::default(), |a, p| a.add(*p))
            .scale(1.0 / wpts.len() as f32);
        let inset =
            |k: f32| -> Vec<Pt> { wpts.iter().map(|p| cen.add(p.sub(cen).scale(k))).collect() };
        // basal darkening
        if l.basal {
            let (bx, by) = if is_fw { (0.12, 0.12) } else { (0.12, -0.12) };
            let b = blob_pts(
                rng,
                &Frame::new(Pt::default(), 1.0, 1.0),
                0.0,
                0.0,
                0.2,
                0.15,
                0.3,
                9,
            );
            let b: Vec<Pt> = b.iter().map(|p| xf(bx + p.x, by - p.y)).collect();
            fill(
                &mut self.out,
                closed(&b),
                gt(self.pal, l.g, t - 0.18).alpha(0.45),
            );
        }
        // central band / spots + discal spot (groundplan)
        if l.central == 1 {
            let band: Vec<Pt> = if is_fw {
                vec![
                    xf(0.50, 0.66),
                    xf(0.47 + l.cj, 0.45),
                    xf(0.42 + l.cj, 0.25),
                    xf(0.36, 0.04),
                ]
            } else {
                vec![
                    xf(0.42, -0.02),
                    xf(0.37 + l.cj, -0.20),
                    xf(0.28 + l.cj, -0.38),
                    xf(0.14, -0.55),
                ]
            };
            // keep band inside wing: pull ends toward centroid a touch
            let band: Vec<Pt> = band
                .iter()
                .map(|p| cen.add(p.sub(cen).scale(0.94)))
                .collect();
            fill(
                &mut self.out,
                ribbon(&band, l.cw * f.s * 0.5, l.cw * f.s * 0.4),
                gt(self.pal, l.g, t - 0.20).alpha(0.6),
            );
        } else if l.central == 2 {
            let (xa, xb, ya, yb) = if is_fw {
                (0.47 + l.cj, 0.42 + l.cj, 0.45, 0.25)
            } else {
                (0.37 + l.cj, 0.28 + l.cj, -0.20, -0.38)
            };
            for (x, y, rr) in [
                (xa, ya, 0.045),
                (xb, yb, 0.045),
                ((xa + xb) / 2.0, (ya + yb) / 2.0, 0.04),
            ] {
                fill(
                    &mut self.out,
                    circle_path(xf(x, y), rr * f.s),
                    gt(self.pal, l.g, t - 0.22).alpha(0.65),
                );
            }
        }
        if l.discal {
            let (x, y) = if is_fw {
                (0.47 + l.cj * 0.5, 0.42)
            } else {
                (0.34 + l.cj * 0.5, -0.27)
            };
            fill(
                &mut self.out,
                ellipse_path(xf(x, y), 0.03 * f.s, 0.045 * f.s, 0.0),
                gt(self.pal, l.g, t - 0.25).alpha(0.75),
            );
        }
        // border band + pooled rim (inset strokes stay inside)
        if l.border == 3 {
            stroke(
                &mut self.out,
                closed(&inset(0.90)),
                gt(self.pal, l.g, t - 0.22).alpha(0.55),
                0.075 * f.s,
            );
        }
        stroke(
            &mut self.out,
            closed(&inset(0.965)),
            gt(self.pal, l.g, 0.05).alpha(0.55),
            0.042 * f.s,
        );
        // edge point helper (upstream wgat)
        let wgat = |s: f32, k: f32| -> Pt {
            let m = (m1 - m0) as f32;
            let q = (s * m).min(m - 0.001);
            let i = m0 + q.floor() as usize;
            let fr = q - q.floor();
            let a = src[i];
            let b = src[i + 1];
            xf((a.0 + (b.0 - a.0) * fr) * k, (a.1 + (b.1 - a.1) * fr) * k)
        };
        if l.border == 1 {
            let rr = if is_fw { 0.030 } else { 0.034 };
            for b in 0..l.eyes {
                let p = wgat((b as f32 + 0.5) / l.eyes as f32, 0.86);
                fill(
                    &mut self.out,
                    circle_path(p, rr * f.s),
                    gt(self.pal, l.g, 0.06).alpha(0.8),
                );
            }
        }
        if l.border == 2 {
            let (ne, er, es, ed) = if is_fw {
                (if l.eyes > 2 { 1 } else { 0 }, 0.065, 0.22, 0.0)
            } else {
                (
                    l.eyes,
                    (0.34 / l.eyes as f32).min(0.1),
                    0.5 / l.eyes as f32,
                    1.0 / l.eyes as f32,
                )
            };
            for b in 0..ne {
                let p = wgat(es + b as f32 * ed, 0.78);
                self.eyespot(p, er * f.s, l);
            }
        }
        // lunules: white arcs along edge
        if l.lunules > 0 && fine {
            let nc = 2 * (m1 - m0);
            for k in 0..l.lunules {
                let fk = 0.95 - 0.07 * k as f32;
                for b in 0..nc {
                    let a = wgat((b as f32 + 0.15) / nc as f32, fk);
                    let bb = wgat((b as f32 + 0.85) / nc as f32, fk);
                    let mid = a.add(bb).scale(0.5);
                    let mid = cen.add(mid.sub(cen).scale(0.96));
                    fill(
                        &mut self.out,
                        ribbon(&[a, mid, bb], 0.008 * f.s, 0.003 * f.s),
                        white(self.pal).alpha(0.42),
                    );
                }
            }
        }
        // white veins fanning from root
        if l.veins {
            let (rx, ry) = (0.04, if is_fw { 0.04 } else { -0.04 });
            for (i, p) in src.iter().enumerate() {
                let fr = rng.range(0.7, 0.88);
                let (ex, ey) = (rx + (p.0 - rx) * fr, ry + (p.1 - ry) * fr);
                let vein = vec![
                    xf(rx, ry),
                    xf(rx + (ex - rx) * 0.3, ry + (ey - ry) * 0.4),
                    xf(rx + (ex - rx) * 0.7, ry + (ey - ry) * 0.75),
                    xf(ex, ey),
                ];
                fill(
                    &mut self.out,
                    ribbon(&vein, 0.013 * f.s, 0.002 * f.s),
                    white(self.pal).alpha(rng.range(0.35, 0.6)),
                );
                if l.border == 0 && fine && i > 0 && i + 1 < src.len() {
                    let dp = xf(rx + (p.0 - rx) * 0.9, ry + (p.1 - ry) * 0.9);
                    fill(
                        &mut self.out,
                        circle_path(dp, rng.range(0.025, 0.04) * f.s),
                        white(self.pal).alpha(0.8),
                    );
                }
            }
        }
        // thread tails
        if l.tails == 2 && !is_fw {
            let (xb, yb) = src[4];
            for (dx, len) in [(-0.05, 0.26), (-0.14, 0.20)] {
                let tail = vec![
                    xf(xb + dx, yb - 0.02),
                    xf(xb + dx + 0.01, yb - len * 0.5),
                    xf(xb + dx + 0.03, yb - len),
                ];
                fill(
                    &mut self.out,
                    ribbon(&tail, 0.011 * f.s, 0.003 * f.s),
                    gt(self.pal, l.g, 0.08).alpha(0.9),
                );
            }
        }
    }

    fn eyespot(&mut self, p: Pt, r: f32, l: &Lepid) {
        fill(
            &mut self.out,
            circle_path(p, r),
            gt(self.pal, l.g, 0.08).alpha(0.85),
        );
        if l.rings > 1 {
            fill(
                &mut self.out,
                circle_path(p, r * 0.68),
                white(self.pal).alpha(0.85),
            );
        }
        fill(
            &mut self.out,
            circle_path(p, r * if l.rings > 2 { 0.46 } else { 0.34 }),
            copper(self.pal, 0.32),
        );
        if l.rings > 2 {
            fill(
                &mut self.out,
                circle_path(p, r * 0.22),
                gt(self.pal, l.g, 0.06),
            );
            fill(
                &mut self.out,
                circle_path(Pt::new(p.x + r * 0.1, p.y - r * 0.1), r * 0.08),
                white(self.pal).alpha(0.9),
            );
        }
        if l.parafocal {
            // arc outside the eye, away from body (approx: upper arc)
            let arc: Vec<Pt> = (0..=6)
                .map(|i| {
                    let a = PI * (0.15 + 0.7 * i as f32 / 6.0);
                    Pt::new(p.x + r * 1.55 * a.cos(), p.y - r * 1.55 * a.sin())
                })
                .collect();
            fill(
                &mut self.out,
                ribbon(&arc, r * 0.11, r * 0.11),
                gt(self.pal, l.g, 0.08).alpha(0.6),
            );
        }
    }

    fn lepid_body(
        &mut self,
        f: &Frame,
        l: &Lepid,
        kind: VisitorKind,
        sides: i32,
        fine: bool,
        rng: &mut Rng,
    ) {
        let (mut aw, mut al, mut tw, mut hr) = (0.05, 0.62, 0.075, 0.06);
        if kind == VisitorKind::Moth {
            aw = 0.075;
            tw = 0.095;
            hr = 0.07;
        }
        if kind == VisitorKind::Hawkmoth {
            aw = 0.075;
            al = 0.85;
            tw = 0.09;
            hr = 0.07;
        }
        if sides == 1 {
            aw *= 0.8;
        }
        // abdomen
        let mut pts: Vec<Pt> = Vec::new();
        for i in 0..=10 {
            let v = i as f32 / 10.0;
            let h = aw * (PI * v.powf(0.7)).sin();
            pts.push(f.p(-h, -al + al * v));
        }
        for i in (1..10).rev() {
            let v = i as f32 / 10.0;
            let h = aw * (PI * v.powf(0.7)).sin();
            pts.push(f.p(h, -al + al * v));
        }
        fill(&mut self.out, closed(&pts), gt(self.pal, l.g, 0.06));
        for b in 1..=l.bands {
            let y = -al * b as f32 / (l.bands + 1) as f32;
            let band = vec![f.p(-aw * 0.9, y), f.p(0.0, y), f.p(aw * 0.9, y)];
            fill(
                &mut self.out,
                ribbon(&band, 0.015 * f.s, 0.015 * f.s),
                white(self.pal).alpha(0.45),
            );
        }
        // thorax + hair, head
        fill(
            &mut self.out,
            closed(&ell_pts(f, 0.0, 0.08, tw, 0.13, 14)),
            gt(self.pal, l.g, 0.04),
        );
        if l.hair > 0.0 && fine {
            let n = (4.0 + 12.0 * l.hair) as usize;
            let mut hairs = Vec::new();
            for _ in 0..n {
                let a = rng.range(0.0, TAU);
                let t = rng.range(0.03, 0.06);
                hairs.push(vec![
                    f.p(tw * a.cos(), 0.08 + 0.13 * a.sin()),
                    f.p((tw + t) * a.cos(), 0.08 + (0.13 + t) * a.sin()),
                ]);
            }
            lines(
                &mut self.out,
                &hairs,
                gt(self.pal, l.g, 0.12).alpha(0.7),
                0.014 * f.s,
            );
        }
        fill(
            &mut self.out,
            circle_path(f.p(0.0, 0.27), hr * f.s),
            gt(self.pal, l.g, 0.04),
        );
        // antennae
        let lw = (0.008 * f.s).max(0.5);
        for b in 0..2 {
            let sx = if sides == 1 || b == 1 { 1.0 } else { -1.0 };
            let (mut ex, mut ey) = match l.antenna {
                0 => (rng.range(0.22, 0.30), rng.range(0.78, 0.90)),
                2 => (rng.range(0.24, 0.32), rng.range(0.62, 0.72)),
                _ => (rng.range(0.26, 0.36), rng.range(0.72, 0.88)),
            };
            if sides == 1 && b == 1 {
                ex *= 0.8;
                ey *= 0.95;
            }
            ex *= sx;
            let (xa, xb, xc, yc) = (sx * 0.02, sx * 0.05, ex * 0.6, ey * 0.9);
            let ant = vec![
                Seg::Move(f.p(xa, 0.31)),
                Seg::Cubic(f.p(xb, 0.5), f.p(xc, yc), f.p(ex, ey)),
            ];
            stroke(&mut self.out, ant, gt(self.pal, l.g, 0.08), lw);
            if l.antenna == 0 {
                fill(
                    &mut self.out,
                    circle_path(f.p(ex, ey), 0.025 * f.s),
                    gt(self.pal, l.g, 0.06),
                );
            }
            if l.antenna == 2 && fine {
                let mut barbs = Vec::new();
                for k in 3..10 {
                    let v = k as f32 / 10.0;
                    let u = 1.0 - v;
                    let x = u * u * u * xa
                        + 3.0 * u * u * v * xb
                        + 3.0 * u * v * v * xc
                        + v * v * v * ex;
                    let y = u * u * u * 0.31
                        + 3.0 * u * u * v * 0.5
                        + 3.0 * u * v * v * yc
                        + v * v * v * ey;
                    let rr = 0.05 * (1.1 - v);
                    barbs.push(vec![f.p(x - rr, y + rr * 0.4), f.p(x + rr, y - rr * 0.4)]);
                }
                lines(&mut self.out, &barbs, gt(self.pal, l.g, 0.08), lw * 0.55);
            }
        }
        if sides == 1 {
            let mut legs = Vec::new();
            for b in 0..3 {
                let y = 0.16 - 0.08 * b as f32;
                legs.push(vec![
                    f.p(-0.03, y),
                    f.p(-0.12, y + 0.03),
                    f.p(-0.20, y - 0.12),
                ]);
            }
            lines(&mut self.out, &legs, gt(self.pal, l.g, 0.08), lw);
        }
        if fine && kind == VisitorKind::Butterfly {
            let hl = vec![
                f.p(-0.015, -0.55),
                f.p(-0.02, -0.35),
                f.p(-0.02, -0.10),
                f.p(-0.01, 0.0),
            ];
            fill(
                &mut self.out,
                ribbon(&hl, 0.008 * f.s, 0.002 * f.s),
                white(self.pal).alpha(0.45),
            );
        }
    }
}

// ------------------------------------------------------------------- bees
const BGW: [(f32, f32); 8] = [
    (0.02, 0.0),
    (0.15, 0.55),
    (0.45, 0.95),
    (0.80, 0.85),
    (1.0, 0.25),
    (0.92, -0.45),
    (0.60, -0.80),
    (0.25, -0.55),
];

impl Painter<'_> {
    fn bee(&mut self, kind: VisitorKind, c: Pt, r: f32, fx: f32, rng: &mut Rng) {
        let fine = r > 14.0;
        let hover = kind == VisitorKind::Hoverfly;
        let bumble = kind == VisitorKind::Bumblebee;
        // genome (VKINDS bee rows)
        let (g, t0, bands, hair, pollen, build, paletail, pose) = match kind {
            VisitorKind::Bee => (
                ground_of(rng, &[(INK, 3), (COPPER, 1)]),
                rng.range(0.30, 0.42),
                rng.int(4, 6),
                rng.range(0.2, 0.4),
                rng.chance(0.5),
                rng.range(0.40, 0.45),
                false,
                if rng.chance(0.33) { 1 } else { 0 },
            ),
            VisitorKind::Bumblebee => (
                ground_of(rng, &[(INK, 3), (COPPER, 2)]),
                rng.range(0.28, 0.40),
                rng.int(1, 4),
                rng.range(0.7, 1.0),
                rng.chance(0.5),
                rng.range(0.50, 0.60),
                rng.chance(0.67),
                if rng.chance(0.33) { 1 } else { 0 },
            ),
            VisitorKind::SolitaryBee => (
                ground_of(rng, &[(DARK, 3), (INK, 2), (COPPER, 1)]),
                rng.range(0.34, 0.50),
                rng.int(0, 3),
                rng.range(0.1, 0.4),
                rng.chance(0.33),
                rng.range(0.28, 0.34),
                false,
                if rng.chance(0.33) { 1 } else { 0 },
            ),
            _ => (
                ground_of(rng, &[(INK, 3), (COPPER, 2)]),
                rng.range(0.30, 0.42),
                rng.int(3, 4),
                rng.range(0.0, 0.3),
                false,
                rng.range(0.30, 0.45),
                false,
                if rng.chance(0.4) { 2 } else { 0 },
            ), // 2 hover, 0 rest, 1 fly
        };
        let s = r * 1.62;
        let f = Frame::new(c, s, fx);
        // params per kind (upstream bee())
        let (mut rx, mut ry, mut sq, mut egg) = (0.48 * build, 0.30, 1.0, 1.12);
        let (mut tr, mut hx, mut hr) = (0.13, 0.09, 0.075);
        let (mut fl, mut fw, mut hl, hw) = (0.52, 0.12, 0.38, 0.08);
        let (mut abt, mut tt, ht) = (t0, 0.06, 0.04);
        if kind == VisitorKind::Bee {
            tt = (t0 - 0.24).max(0.06);
        }
        if bumble {
            egg = 1.0;
            tr = 0.16;
            hx = 0.10;
            fl = 0.48;
            fw = 0.11;
            hl = 0.34;
            abt = 0.06;
            tt = 0.05;
        }
        if kind == VisitorKind::SolitaryBee {
            ry = 0.32;
            tr = 0.11;
            hx = 0.08;
            abt = (t0 - 0.24).max(0.05);
        }
        if hover {
            rx = 0.42 * build;
            sq = 0.8;
            egg = 1.2;
            tr = 0.12;
            hx = 0.13;
            hr = 0.085;
            fl = 0.62;
            hl = 0.0;
            abt = 0.08;
            tt = 0.08;
        }
        let ty = 0.15;
        let at = ty - tr + 0.09;
        let la = ry * (1.0 + 0.98 * egg);
        let ay = at - ry;
        let tip = at - la;
        let hy = ty + tr + 0.04;
        let pt = if g.copper { 0.60 } else { 0.74 }; // pale band tone

        // dotted flight trail
        if pose == 1 {
            let (tc, tn) = (rng.range(0.16, 0.22), rng.range(1.0, 1.3));
            let sx = if rng.chance(0.5) { 1.0 } else { -1.0 };
            let mut dots = Vec::new();
            for i in 0..=26 {
                let a = i as f32 / 26.0 * tn * TAU;
                let p = f.p(
                    sx * 0.32 * a.sin(),
                    tip - 0.06 - tc * a + 0.192 * (a.cos() - 1.0),
                );
                dots.extend(circle_path(p, (0.006 * s).max(0.7)));
            }
            fill(&mut self.out, dots, tone(self.pal, 0.18).alpha(0.7));
        }
        // legs (+pollen)
        let legs_table: [[(f32, f32); 3]; 3] = if pose == 0 {
            [
                [(0.05, 0.06), (0.17, 0.10), (0.20, 0.22)],
                [(0.06, 0.0), (0.23, -0.03), (0.30, -0.15)],
                [(0.06, -0.06), (0.28, -0.16), (0.32, -0.42)],
            ]
        } else {
            [
                [(0.05, 0.04), (0.13, 0.0), (0.15, -0.10)],
                [(0.06, 0.0), (0.17, -0.08), (0.18, -0.24)],
                [(0.06, -0.05), (0.21, -0.16), (0.22, -0.44)],
            ]
        };
        let lx = 0.6 + 2.0 * rx;
        for sx in [-1.0, 1.0] {
            let mut legs = Vec::new();
            let mut hind = [(0.0, 0.0); 3];
            for (i, leg) in legs_table.iter().enumerate() {
                let p: Vec<Pt> = leg.iter().map(|&(x, y)| f.p(sx * x * lx, ty + y)).collect();
                if i == 2 {
                    hind = [
                        (leg[0].0, leg[0].1),
                        (leg[1].0, leg[1].1),
                        (leg[2].0, leg[2].1),
                    ];
                }
                legs.push(p);
            }
            lines(
                &mut self.out,
                &legs,
                gt(self.pal, g, 0.08),
                (0.016 * s).max(0.6),
            );
            if pollen {
                let (kx, ky) = (hind[1].0 * lx, ty + hind[1].1);
                let (fx2, fy2) = (hind[2].0 * lx, ty + hind[2].1);
                let p = f.p(sx * (kx + 0.45 * (fx2 - kx)), ky + 0.45 * (fy2 - ky));
                fill(
                    &mut self.out,
                    ellipse_path(p, 0.045 * s, 0.065 * s, sx * 0.5),
                    copper(self.pal, 0.32),
                );
                fill(
                    &mut self.out,
                    circle_path(Pt::new(p.x - sx * 0.015 * s, p.y - 0.02 * s), 0.012 * s),
                    white(self.pal).alpha(0.6),
                );
            }
        }
        // abdomen: squared egg
        let ab: Vec<Pt> = (0..16)
            .map(|i| {
                let a = (22.5 * i as f32 - 11.25).to_radians();
                let (ct, st) = (a.cos(), a.sin());
                f.p(
                    rx * ct.signum() * ct.abs().powf(sq),
                    ay + ry * st * if st < 0.0 { egg } else { 1.0 },
                )
            })
            .collect();
        fill(&mut self.out, closed(&ab), gt(self.pal, g, abt));
        // half-width of abdomen at y (for clipped bands)
        let hw_at = |y: f32| -> f32 {
            let v = ((y - ay) / ry).clamp(-1.0, 1.0);
            let vv = if v < 0.0 { v / egg } else { v };
            rx * (1.0 - vv * vv).max(0.0).sqrt().powf(sq)
        };
        let band = |out: &mut Vec<Shape>, y_hi: f32, y_lo: f32, col: Paint| {
            let bow = 0.02;
            let pts = vec![
                f.p(-hw_at(y_hi), y_hi),
                f.p(0.0, y_hi - bow),
                f.p(hw_at(y_hi), y_hi),
                f.p(hw_at(y_lo), y_lo),
                f.p(0.0, y_lo - bow),
                f.p(-hw_at(y_lo), y_lo),
            ];
            fill(out, closed(&pts), col);
        };
        match kind {
            VisitorKind::Bee => {
                let gap = la / (bands as f32 + 0.6);
                let bt = 0.42 * gap;
                for b in 1..=bands {
                    let ya = at - gap * (b as f32 + 0.15) + bt / 2.0;
                    band(
                        &mut self.out,
                        ya,
                        ya - bt,
                        gt(self.pal, g, 0.05).alpha(0.88),
                    );
                }
            }
            VisitorKind::Bumblebee => {
                // pale bands: thorax/abdomen slots upstream bp/bh/bl
                let bh = [ty + tr + 0.03, at - 0.3 * la, ty - 0.5 * tr, at + 0.03];
                let bl = [ty + 0.4 * tr, at - 0.5 * la, ty - tr - 0.03, at - 0.17 * la];
                let bp = [0, 1, 0, 1]; // 0 thorax 1 abdomen
                for b in 0..(bands as usize).min(4) {
                    if bp[b] == 1 {
                        band(&mut self.out, bh[b], bl[b], gt(self.pal, g, pt).alpha(0.95));
                    }
                }
                if paletail {
                    band(&mut self.out, at - 0.7 * la, tip + 0.01, white(self.pal));
                }
            }
            VisitorKind::SolitaryBee => {
                for b in 1..=bands {
                    let ya = at - la * (0.12 + 0.17 * b as f32);
                    band(&mut self.out, ya, ya - 0.035, white(self.pal).alpha(0.6));
                }
            }
            _ => {
                // hoverfly broken bands
                let gap = la / (bands as f32 + 0.5);
                let col = if g.copper {
                    copper(self.pal, 0.42)
                } else {
                    tone(self.pal, (t0 + 0.4).min(0.86))
                };
                for b in 1..=bands {
                    let y = at - gap * (b as f32 - 0.2);
                    let wa = (if b == 1 { 0.3 } else { 0.42 }) * gap;
                    for sx in [-1.0, 1.0] {
                        let pts = vec![
                            f.p(sx * 0.03, y + 0.01),
                            f.p(sx * rx * 0.4, y + 0.03),
                            f.p(sx * rx * 0.75, y),
                            f.p(sx * rx * 0.98, y - 0.04),
                        ];
                        fill(
                            &mut self.out,
                            ribbon(&pts, wa * 0.5 * s, 0.15 * gap * 0.5 * s),
                            col.alpha(0.92),
                        );
                    }
                }
            }
        }
        mottle(&mut self.out, &ab, gt(self.pal, g, abt), rng, 2);
        stroke(
            &mut self.out,
            closed(&ab),
            gt(self.pal, g, 0.05).alpha(0.4),
            (0.012 * s).max(0.5),
        );
        let hl_pts = vec![
            f.p(-0.55 * rx, ay - 0.55 * ry),
            f.p(-0.68 * rx, ay - 0.15 * ry),
            f.p(-0.62 * rx, ay + 0.28 * ry),
            f.p(-0.42 * rx, ay + 0.62 * ry),
        ];
        fill(
            &mut self.out,
            ribbon(&hl_pts, 0.02 * s, 0.004 * s),
            white(self.pal).alpha(0.5),
        );
        if !hover && !bumble {
            fill(
                &mut self.out,
                poly(&[
                    f.p(-0.022, tip + 0.04),
                    f.p(0.0, tip - 0.05),
                    f.p(0.022, tip + 0.04),
                ]),
                gt(self.pal, g, 0.05),
            );
        }
        // fur on abdomen (bumble) — grouped by band colour
        if bumble && fine {
            self.fur(
                &f,
                g,
                ay,
                rx,
                ry,
                ry * egg,
                (24.0 + 60.0 * hair) as usize,
                &[(at - 0.3 * la, at - 0.5 * la, pt)],
                if paletail { Some(at - 0.7 * la) } else { None },
                rng,
            );
        }
        // thorax (+bumble pale band), fur, head, eyes, feelers
        let th = blob_pts(rng, &f, 0.0, ty, tr, tr * 0.93, 0.1, 12);
        fill(&mut self.out, closed(&th), gt(self.pal, g, tt));
        if bumble && bands >= 1 {
            let bh = ty + tr + 0.03;
            let bl = ty + 0.4 * tr;
            let pts = vec![
                f.p(-tr * 0.92, bh - 0.04),
                f.p(0.0, bh),
                f.p(tr * 0.92, bh - 0.04),
                f.p(tr * 0.98, bl),
                f.p(0.0, bl - 0.02),
                f.p(-tr * 0.98, bl),
            ];
            fill(&mut self.out, closed(&pts), gt(self.pal, g, pt).alpha(0.95));
        }
        if fine {
            let fd = if bumble { 0.08 } else { t0 };
            let g2 = Ground {
                copper: g.copper,
                dt: 0.0,
            };
            self.fur_tone(
                &f,
                g2,
                fd,
                ty,
                tr,
                tr * 0.93,
                tr * 0.93,
                (6.0 + 40.0 * hair) as usize,
                rng,
            );
        }
        fill(
            &mut self.out,
            closed(&ell_pts(&f, 0.0, hy, hx, hr, 14)),
            gt(self.pal, g, ht),
        );
        let (xa, xb, yb) = if hover {
            (0.055, 0.068, 0.08)
        } else {
            (hx - 0.022, 0.028, 0.05)
        };
        for sx in [-1.0, 1.0] {
            fill(
                &mut self.out,
                closed(&ell_pts(&f, sx * xa, hy + 0.008, xb, yb, 12)),
                gt(self.pal, g, 0.02),
            );
            if fine {
                fill(
                    &mut self.out,
                    circle_path(f.p(sx * (xa - 0.3 * xb), hy + 0.008 + 0.35 * yb), 0.011 * s),
                    white(self.pal).alpha(0.7),
                );
            }
        }
        let lw = (0.014 * s).max(0.5);
        if hover {
            let mut feelers = Vec::new();
            for sx in [-1.0, 1.0] {
                feelers.push(vec![f.p(sx * 0.02, hy + 0.07), f.p(sx * 0.035, hy + 0.11)]);
                if fine {
                    feelers.push(vec![f.p(sx * 0.035, hy + 0.11), f.p(sx * 0.075, hy + 0.14)]);
                }
                fill(
                    &mut self.out,
                    circle_path(f.p(sx * 0.035, hy + 0.11), 0.014 * s),
                    gt(self.pal, g, 0.06),
                );
            }
            lines(&mut self.out, &feelers, gt(self.pal, g, 0.06), lw);
        } else {
            let mut feelers = Vec::new();
            for sx in [-1.0, 1.0] {
                feelers.push(vec![
                    f.p(sx * 0.03, hy + 0.05),
                    f.p(sx * rng.range(0.05, 0.08), hy + rng.range(0.11, 0.15)),
                    f.p(sx * rng.range(0.11, 0.17), hy + rng.range(0.17, 0.23)),
                ]);
            }
            lines(&mut self.out, &feelers, gt(self.pal, g, 0.06), lw);
        }
        // wings over body
        let (af, ah, blur, dl) = match pose {
            1 => (14.0, -4.0, true, 16.0),
            2 => (10.0, 0.0, true, 22.0),
            _ if hover => (-45.0, 0.0, false, 0.0),
            _ => (-70.0, -78.0, false, 0.0),
        };
        for sx in [-1.0, 1.0] {
            if blur {
                for b in -1..=1 {
                    if hl > 0.0 {
                        self.bee_wing(
                            &f,
                            sx,
                            0.06,
                            ty - 0.01,
                            ah + b as f32 * dl,
                            hl,
                            hw,
                            0.16,
                            false,
                            hover,
                            rng,
                        );
                    }
                    self.bee_wing(
                        &f,
                        sx,
                        0.06,
                        ty + 0.05,
                        af + b as f32 * dl,
                        fl,
                        fw,
                        0.16,
                        false,
                        hover,
                        rng,
                    );
                }
            } else {
                if hl > 0.0 {
                    self.bee_wing(&f, sx, 0.06, ty - 0.01, ah, hl, hw, 0.55, true, hover, rng);
                }
                self.bee_wing(&f, sx, 0.06, ty + 0.05, af, fl, fw, 0.55, true, hover, rng);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn bee_wing(
        &mut self,
        f: &Frame,
        sx: f32,
        x0: f32,
        y0: f32,
        rot_deg: f32,
        l: f32,
        w: f32,
        op: f32,
        rim: bool,
        hover: bool,
        rng: &mut Rng,
    ) {
        let rot = rot_deg.to_radians();
        let xf = |x: f32, y: f32| -> Pt {
            f.p(
                sx * (x0 + x * rot.cos() - y * rot.sin()),
                y0 + x * rot.sin() + y * rot.cos(),
            )
        };
        let pts: Vec<Pt> = BGW
            .iter()
            .map(|&(x, y)| xf(x * l + rng.sym(0.012), y * w + rng.sym(0.012)))
            .collect();
        fill(&mut self.out, closed(&pts), tone(self.pal, 0.85).alpha(op));
        if rim {
            stroke(
                &mut self.out,
                closed(&pts),
                tone(self.pal, 0.15).alpha(0.75),
                (0.008 * f.s).max(0.45),
            );
            // veins (upstream BGV f/v; hindwing single)
            let veins: &[&[(f32, f32)]] = if hover {
                &[
                    &[(0.03, 0.35), (0.5, 0.8), (0.85, 0.62)],
                    &[(0.03, 0.0), (0.5, 0.1), (0.78, 0.22), (0.92, 0.05)],
                    &[(0.05, -0.2), (0.45, -0.32), (0.72, -0.28), (0.86, -0.08)],
                    &[(0.5, 0.8), (0.5, 0.1), (0.45, -0.32)],
                ]
            } else if l > 0.44 {
                &[
                    &[(0.03, 0.3), (0.35, 0.72), (0.62, 0.78)],
                    &[(0.03, 0.05), (0.3, 0.2), (0.62, 0.25), (0.85, 0.32)],
                    &[(0.05, -0.15), (0.35, -0.25), (0.6, -0.3)],
                    &[(0.62, 0.78), (0.62, 0.25), (0.6, -0.3)],
                ]
            } else {
                &[&[(0.03, 0.05), (0.55, 0.15)]]
            };
            let segs: Vec<Vec<Pt>> = veins
                .iter()
                .map(|v| v.iter().map(|&(x, y)| xf(x * l, y * w)).collect())
                .collect();
            lines(
                &mut self.out,
                &segs,
                tone(self.pal, 0.2).alpha(0.6),
                (0.006 * f.s).max(0.35),
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn fur(
        &mut self,
        f: &Frame,
        g: Ground,
        cy: f32,
        rx: f32,
        ra: f32,
        rb: f32,
        n: usize,
        pale_bands: &[(f32, f32, f32)],
        white_below: Option<f32>,
        rng: &mut Rng,
    ) {
        let mut groups: [Vec<Vec<Pt>>; 3] = [Vec::new(), Vec::new(), Vec::new()];
        for _ in 0..n {
            let a = rng.range(0.0, TAU);
            let t = rng.range(0.02, 0.045) * 1.4 + 0.014;
            let v = a.sin();
            let rr = (if v < 0.0 { rb } else { ra }) - 0.014;
            let (xa, ya) = ((rx - 0.014) * a.cos(), cy + rr * v);
            let b = rng.sym(0.44);
            let gi = if white_below.map(|w| ya < w).unwrap_or(false) {
                2
            } else if pale_bands.iter().any(|&(hi, lo, _)| ya < hi && ya > lo) {
                1
            } else {
                0
            };
            groups[gi].push(vec![
                f.p(xa, ya),
                f.p(xa + t * (a + b).cos(), ya + t * (a + b).sin()),
            ]);
        }
        lines(
            &mut self.out,
            &groups[0],
            gt(self.pal, g, 0.08).alpha(0.8),
            (0.007 * f.s).max(0.4),
        );
        let pt = pale_bands.first().map(|b| b.2).unwrap_or(0.74);
        lines(
            &mut self.out,
            &groups[1],
            gt(self.pal, g, pt).alpha(0.9),
            (0.007 * f.s).max(0.4),
        );
        lines(
            &mut self.out,
            &groups[2],
            white(self.pal).alpha(0.9),
            (0.007 * f.s).max(0.4),
        );
    }
    #[allow(clippy::too_many_arguments)]
    fn fur_tone(
        &mut self,
        f: &Frame,
        g: Ground,
        tone: f32,
        cy: f32,
        rx: f32,
        ra: f32,
        rb: f32,
        n: usize,
        rng: &mut Rng,
    ) {
        let mut hairs = Vec::new();
        for _ in 0..n {
            let a = rng.range(0.0, TAU);
            let t = rng.range(0.02, 0.045) + 0.014;
            let v = a.sin();
            let rr = (if v < 0.0 { rb } else { ra }) - 0.014;
            let (xa, ya) = ((rx - 0.014) * a.cos(), cy + rr * v);
            let b = rng.sym(0.44);
            hairs.push(vec![
                f.p(xa, ya),
                f.p(xa + t * (a + b).cos(), ya + t * (a + b).sin()),
            ]);
        }
        lines(
            &mut self.out,
            &hairs,
            gt(self.pal, g, tone).alpha(0.8),
            (0.007 * f.s).max(0.4),
        );
    }
}

// -------------------------------------------------------------- dragonflies
const ODW_F: [(f32, f32); 10] = [
    (0.01, 0.35),
    (0.12, 0.75),
    (0.45, 0.95),
    (0.80, 0.90),
    (0.97, 0.55),
    (1.0, 0.10),
    (0.93, -0.45),
    (0.70, -0.75),
    (0.35, -0.85),
    (0.08, -0.60),
];
const ODW_H: [(f32, f32); 10] = [
    (0.01, 0.35),
    (0.15, 0.80),
    (0.50, 0.95),
    (0.85, 0.85),
    (1.0, 0.30),
    (0.96, -0.35),
    (0.75, -0.75),
    (0.45, -1.0),
    (0.20, -1.45),
    (0.04, -0.80),
];
const ODW_D: [(f32, f32); 10] = [
    (0.0, 0.10),
    (0.20, 0.20),
    (0.45, 0.80),
    (0.78, 0.98),
    (0.98, 0.60),
    (1.0, 0.0),
    (0.94, -0.60),
    (0.75, -0.90),
    (0.45, -0.60),
    (0.20, -0.20),
];
const ODV_F: [[f32; 3]; 6] = [
    [1.3, 1.3, 1.3],
    [0.45, 0.72, 0.5],
    [0.15, 0.3, 0.05],
    [-0.1, -0.3, -0.45],
    [-0.3, -0.7, -0.8],
    [-1.6, -1.6, -1.6],
];
const ODV_D: [[f32; 3]; 6] = [
    [1.3, 1.3, 1.3],
    [0.06, 0.6, 0.4],
    [0.02, 0.2, 0.0],
    [-0.02, -0.25, -0.4],
    [-0.06, -0.5, -0.7],
    [-1.6, -1.6, -1.6],
];

impl Painter<'_> {
    fn odo(&mut self, kind: VisitorKind, c: Pt, r: f32, fx: f32, rng: &mut Rng) {
        let damsel = kind == VisitorKind::Damselfly;
        let fine = r > 16.0;
        let g = if damsel {
            ground_of(rng, &[(INK, 4), (COPPER, 1)])
        } else {
            ground_of(rng, &[(INK, 4), (COPPER, 1), (DARK, 1)])
        };
        let t = rng.range(0.28, 0.42);
        let bands = rng.int(0, 8);
        let tinted = rng.chance(if damsel { 0.4 } else { 0.2 });
        let stigma = rng.chance(0.75);
        let spread = damsel && rng.chance(0.25);
        let s = r * 1.5;
        let f = Frame::new(Pt::new(c.x, c.y - r * 0.12), s, fx);
        let (aw, bul, at, tip) = if damsel {
            (0.016, 0.5, 0.20, -0.66)
        } else {
            (0.032, 0.7, 0.16, -0.62)
        };
        let (ty, tr, th) = if damsel {
            (0.26, 0.04, 0.058)
        } else {
            (0.235, 0.066, 0.08)
        };
        let (hy, hx, hr, ex, ey, er) = if damsel {
            (0.34, 0.075, 0.028, 0.058, 0.0, 0.026)
        } else {
            (0.34, 0.075, 0.048, 0.038, 0.006, 0.046)
        };
        // legs (LG.o)
        let leg_table: [[(f32, f32); 4]; 3] = [
            [(0.025, 0.03), (0.06, 0.06), (0.07, 0.11), (0.065, 0.15)],
            [(0.03, 0.0), (0.075, 0.02), (0.095, 0.07), (0.095, 0.10)],
            [(0.03, -0.03), (0.085, -0.03), (0.11, 0.01), (0.115, 0.045)],
        ];
        let lscale = if damsel { 0.75 } else { 1.0 };
        for sx in [-1.0, 1.0] {
            let legs: Vec<Vec<Pt>> = leg_table
                .iter()
                .map(|leg| {
                    leg.iter()
                        .map(|&(x, y)| f.p(sx * x * lscale, ty + y * lscale))
                        .collect()
                })
                .collect();
            lines(
                &mut self.out,
                &legs,
                gt(self.pal, g, 0.06),
                (0.008 * s).max(0.5),
            );
        }
        // abdomen
        let mut ab: Vec<Pt> = Vec::new();
        for i in 0..=11 {
            let v = i as f32 / 11.0;
            let h =
                aw * (1.0 + bul * (-(v * v / 0.012).min(9.0)).exp()) * ((1.04 - v) * 5.0).min(1.0);
            ab.push(f.p(h, at + (tip - at) * v));
        }
        for i in (0..=11).rev() {
            let v = i as f32 / 11.0;
            let h =
                aw * (1.0 + bul * (-(v * v / 0.012).min(9.0)).exp()) * ((1.04 - v) * 5.0).min(1.0);
            ab.push(f.p(-h, at + (tip - at) * v));
        }
        fill(&mut self.out, closed(&ab), gt(self.pal, g, t));
        let seg = |e: f32| if e < 1.0 { 0.0 } else { (e / 10.0).powf(1.12) };
        if bands > 0 {
            for b in 1..=bands {
                let n = (10 - bands + b) as f32;
                let (sa, sv) = (seg(n - 1.0), seg(n));
                let y_hi = at + (tip - at) * (sa + 0.6 * (sv - sa));
                let y_lo = at + (tip - at) * sv - 0.01;
                let pts = vec![
                    f.p(-aw * 1.02, y_hi),
                    f.p(0.0, y_hi - 0.004),
                    f.p(aw * 1.02, y_hi),
                    f.p(aw * 1.02, y_lo),
                    f.p(0.0, y_lo - 0.004),
                    f.p(-aw * 1.02, y_lo),
                ];
                fill(
                    &mut self.out,
                    closed(&pts),
                    gt(self.pal, g, 0.04).alpha(0.85),
                );
            }
        }
        if fine {
            let joints: Vec<Vec<Pt>> = (1..10)
                .map(|b| {
                    let y = at + (tip - at) * seg(b as f32);
                    vec![f.p(-aw * 1.0, y), f.p(aw * 1.0, y)]
                })
                .collect();
            lines(
                &mut self.out,
                &joints,
                gt(self.pal, g, 0.05).alpha(0.5),
                (0.006 * s).max(0.4),
            );
            let hl = vec![
                f.p(-0.4 * aw, at + 0.06 * (tip - at)),
                f.p(-0.45 * aw, at + 0.3 * (tip - at)),
                f.p(-0.45 * aw, at + 0.6 * (tip - at)),
                f.p(-0.35 * aw, at + 0.85 * (tip - at)),
            ];
            fill(
                &mut self.out,
                ribbon(&hl, 0.25 * aw * s, 0.002 * s),
                white(self.pal).alpha(0.45),
            );
            // claspers
            let cl = vec![
                vec![f.p(-0.5 * aw, tip + 0.012), f.p(-0.9 * aw, tip - 0.022)],
                vec![f.p(0.5 * aw, tip + 0.012), f.p(0.9 * aw, tip - 0.022)],
            ];
            lines(
                &mut self.out,
                &cl,
                gt(self.pal, g, 0.05),
                (0.006 * s).max(0.4),
            );
        }
        stroke(
            &mut self.out,
            closed(&ab),
            gt(self.pal, g, 0.05).alpha(0.35),
            (0.008 * s).max(0.45),
        );
        // thorax + head/eyes
        let th_pts = blob_pts(rng, &f, 0.0, ty, tr, th, 0.06, 10);
        fill(
            &mut self.out,
            closed(&th_pts),
            gt(self.pal, g, (t - 0.08).max(0.05)),
        );
        if fine {
            for sx in [-1.0, 1.0] {
                let pts = vec![
                    f.p(sx * 0.3 * tr, ty + 0.75 * th),
                    f.p(sx * 0.6 * tr, ty - 0.45 * th),
                ];
                fill(
                    &mut self.out,
                    ribbon(&pts, 0.15 * tr * s, 0.06 * tr * s),
                    white(self.pal).alpha(0.35),
                );
            }
        }
        stroke(
            &mut self.out,
            closed(&th_pts),
            gt(self.pal, g, 0.05).alpha(0.4),
            (0.008 * s).max(0.45),
        );
        fill(
            &mut self.out,
            closed(&ell_pts(&f, 0.0, hy, hx, hr, 14)),
            gt(self.pal, g, 0.06),
        );
        for sx in [-1.0, 1.0] {
            fill(
                &mut self.out,
                circle_path(f.p(sx * ex, hy + ey), er * s),
                gt(self.pal, g, (t - 0.1).max(0.06)),
            );
            if fine {
                fill(
                    &mut self.out,
                    circle_path(
                        f.p(sx * (ex - 0.35 * er), hy + ey + 0.4 * er),
                        0.22 * er * s,
                    ),
                    white(self.pal).alpha(0.7),
                );
            }
        }
        // wings
        let (fl, mut fw2, hl2, mut hw2, af, ah, rx0, fd, hd) = if damsel {
            if spread {
                (0.5, 0.06, 0.48, 0.06, -38.0, -50.0, 0.012, 0.02, 0.02)
            } else {
                (0.5, 0.045, 0.48, 0.045, -84.0, -88.0, 0.012, 0.02, 0.02)
            }
        } else {
            (0.62, 0.065, 0.60, 0.075, 8.0, -6.0, 0.02, 0.03, 0.035)
        };
        if damsel && !spread {
            fw2 = 0.045;
            hw2 = 0.045;
        }
        for sx in [-1.0, 1.0] {
            let (hk, fk) = if damsel {
                (&ODW_D, &ODW_D)
            } else {
                (&ODW_H, &ODW_F)
            };
            self.odo_wing(
                &f,
                sx,
                rx0,
                ty - hd,
                ah,
                hk,
                hl2,
                hw2,
                tinted,
                stigma,
                fine,
                rng,
            );
            self.odo_wing(
                &f,
                sx,
                rx0,
                ty + fd,
                af,
                fk,
                fl,
                fw2,
                tinted,
                stigma,
                fine,
                rng,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn odo_wing(
        &mut self,
        f: &Frame,
        sx: f32,
        x0: f32,
        y0: f32,
        rot_deg: f32,
        shape: &[(f32, f32); 10],
        l: f32,
        w: f32,
        tinted: bool,
        stigma: bool,
        fine: bool,
        rng: &mut Rng,
    ) {
        let rot = rot_deg.to_radians();
        let xf = |x: f32, y: f32| -> Pt {
            f.p(
                sx * (x0 + x * rot.cos() - y * rot.sin()),
                y0 + x * rot.sin() + y * rot.cos(),
            )
        };
        let pts: Vec<Pt> = shape
            .iter()
            .map(|&(x, y)| xf(x * l + rng.sym(0.008), y * w + rng.sym(0.008)))
            .collect();
        let (wt, wo) = if tinted { (0.70, 0.42) } else { (0.88, 0.34) };
        fill(&mut self.out, closed(&pts), tone(self.pal, wt).alpha(wo));
        if tinted {
            let tp: Vec<Pt> = (0..12)
                .map(|i| {
                    let a = TAU * i as f32 / 12.0;
                    xf(0.1 * l + 0.2 * l * a.cos(), -0.2 * w + 1.1 * w * a.sin())
                })
                .collect();
            // keep tint inside-ish: shrink toward wing centroid line
            fill(&mut self.out, closed(&tp), tone(self.pal, 0.45).alpha(0.22));
        }
        if stigma {
            let q = vec![
                xf(0.83 * l, 0.62 * w),
                xf(0.91 * l, 0.62 * w),
                xf(0.91 * l, 0.18 * w),
                xf(0.83 * l, 0.18 * w),
            ];
            fill(&mut self.out, poly(&q), tone(self.pal, 0.06).alpha(0.9));
        }
        if fine {
            let odv = if shape[1].1 < 0.5 { &ODV_D } else { &ODV_F };
            let vat = |k: usize, u: f32| -> f32 {
                let v = odv[k];
                if u < 0.5 {
                    v[0] + (v[1] - v[0]) * 2.0 * u
                } else {
                    v[1] + (v[2] - v[1]) * (2.0 * u - 1.0)
                }
            };
            let mut segs: Vec<Vec<Pt>> = Vec::new();
            for k in 1..5 {
                segs.push(vec![
                    xf(0.0, odv[k][0] * w),
                    xf(0.5 * l, odv[k][1] * w),
                    xf(0.98 * l, odv[k][2] * w),
                ]);
            }
            lines(
                &mut self.out,
                &segs,
                tone(self.pal, 0.15).alpha(0.6),
                (0.005 * f.s).max(0.35),
            );
            if f.s > 55.0 {
                // net between veins, one shape
                let mut net: Vec<Vec<Pt>> = Vec::new();
                for k in 1..5 {
                    for d in 0..22 {
                        let u = (d as f32 + 0.5 + rng.sym(0.3)) / 22.0 * 0.96 + 0.02;
                        net.push(vec![
                            xf(u * l, vat(k - 1, u) * w),
                            xf((u + rng.sym(0.01)) * l, vat(k, u) * w),
                        ]);
                    }
                }
                lines(
                    &mut self.out,
                    &net,
                    tone(self.pal, 0.2).alpha(0.45),
                    (0.0035 * f.s).max(0.3),
                );
            }
            stroke(
                &mut self.out,
                closed(&pts),
                tone(self.pal, 0.15).alpha(0.7),
                (0.006 * f.s).max(0.4),
            );
        }
    }
}

// ----------------------------------------------------------------- beetles
impl Painter<'_> {
    fn beetle(&mut self, kind: VisitorKind, c: Pt, r: f32, fx: f32, rng: &mut Rng) {
        let lady = kind == VisitorKind::Ladybird;
        let fine = r > 14.0;
        let (g, t0, build, pattern, spots, spotsize, antenna) = if lady {
            (
                ground_of(rng, &[(COPPER, 5), (DARK, 1)]),
                rng.range(0.30, 0.45),
                rng.range(0.8, 0.9),
                2,
                wpick(rng, &[(2, 2), (7, 4), (10, 1), (14, 1), (22, 1), (0, 1)]),
                rng.range(0.08, 0.20),
                1,
            )
        } else {
            let pat = wpick(rng, &[(0, 3), (1, 2), (2, 2)]); // plain stripes spots
            (
                ground_of(rng, &[(DARK, 3), (INK, 2), (COPPER, 1)]),
                rng.range(0.30, 0.50),
                rng.range(0.45, 0.70),
                pat,
                if pat == 2 { rng.int(2, 8) } else { 0 },
                if pat == 2 { rng.range(0.08, 0.16) } else { 0.0 },
                wpick(rng, &[(0, 3), (1, 1), (2, 1)]),
            ) // thread club comb
        };
        let t = if lady && g.dt < 0.0 { 0.06 } else { t0 };
        let s = r * 1.62;
        let f = Frame::new(Pt::new(c.x, c.y + r * 0.08), s, fx);
        let ew = 0.5 * build;
        let (et, tip, rt, sq) = if lady {
            (0.22, -0.50, 0.36, 1.0)
        } else {
            (0.14, -0.56, 0.12, 0.7)
        };
        let (pb, pf, pl, so, sw) = if lady {
            (0.6 * ew, 0.4 * ew, 0.05, 0.075, 0.92)
        } else {
            (0.88 * ew, 0.62 * ew, 0.17, 0.012, 1.02)
        };
        let (hx, hr, hy, fs) = if lady {
            (0.3 * ew, 0.055, 0.27, 0.45)
        } else {
            (0.36 * ew, 0.065, 0.36, 1.0)
        };
        let ey = et - rt;
        let rb = ey - tip;
        // legs (LG.b)
        let leg_table: [[(f32, f32); 4]; 3] = [
            [(0.06, 0.08), (-0.06, 0.13), (0.02, 0.27), (0.04, 0.34)],
            [(0.08, -0.04), (0.0, -0.02), (0.10, -0.10), (0.15, -0.14)],
            [(0.08, -0.12), (-0.02, -0.24), (0.06, -0.42), (0.08, -0.50)],
        ];
        let (lscale, lex, ly) = if lady {
            (0.7, 0.8 * ew, et - 0.12)
        } else {
            (1.0, ew, et)
        };
        for sx in [-1.0, 1.0] {
            let legs: Vec<Vec<Pt>> = leg_table
                .iter()
                .map(|leg| {
                    leg.iter()
                        .map(|&(x, y)| f.p(sx * (x * lscale + lex), ly + y * lscale))
                        .collect()
                })
                .collect();
            lines(
                &mut self.out,
                &legs,
                gt(self.pal, g, 0.05),
                (0.018 * s).max(0.6),
            );
        }
        // antennae
        let lw = (0.014 * s).max(0.5);
        for sx in [-1.0, 1.0] {
            let (xa, ya) = (0.35 * hx, hy + 0.6 * hr);
            let (xb, yb, xc, yc) = match antenna {
                1 => (
                    rng.range(0.06, 0.08),
                    rng.range(0.06, 0.08),
                    rng.range(0.10, 0.13),
                    rng.range(0.12, 0.15),
                ),
                2 => (
                    rng.range(0.08, 0.10),
                    rng.range(0.08, 0.10),
                    rng.range(0.16, 0.20),
                    rng.range(0.18, 0.22),
                ),
                _ => (
                    rng.range(0.10, 0.14),
                    rng.range(0.10, 0.14),
                    rng.range(0.20, 0.28),
                    rng.range(0.24, 0.32),
                ),
            };
            let (xb, yb, xc, yc) = (xa + xb * fs, ya + yb * fs, xa + xc * fs, ya + yc * fs);
            lines(
                &mut self.out,
                &[vec![f.p(sx * xa, ya), f.p(sx * xb, yb), f.p(sx * xc, yc)]],
                gt(self.pal, g, 0.05),
                lw,
            );
            if antenna == 1 {
                fill(
                    &mut self.out,
                    ellipse_path(f.p(sx * xc, yc), 0.02 * fs * s, 0.034 * fs * s, sx * 0.6),
                    gt(self.pal, g, 0.05),
                );
            }
            if antenna == 2 && fine {
                let mut teeth = Vec::new();
                for k in 1..=6 {
                    let v = k as f32 / 6.0;
                    let (xd, yd) = (xb + v * (xc - xb), yb + v * (yc - yb));
                    teeth.push(vec![
                        f.p(sx * xd, yd),
                        f.p(sx * (xd + 0.03 * fs), yd - 0.02 * fs),
                    ]);
                }
                lines(&mut self.out, &teeth, gt(self.pal, g, 0.05), lw * 0.6);
            }
        }
        // head
        let ht = if lady { 0.04 } else { (t - 0.1).max(0.04) };
        fill(
            &mut self.out,
            closed(&ell_pts(&f, 0.0, hy, hx, hr, 14)),
            gt(self.pal, g, ht),
        );
        if lady {
            if fine {
                for sx in [-1.0, 1.0] {
                    fill(
                        &mut self.out,
                        circle_path(f.p(sx * 0.45 * hx, hy + 0.3 * hr), 0.22 * hx * s),
                        white(self.pal).alpha(0.9),
                    );
                }
            }
        } else {
            for sx in [-1.0, 1.0] {
                fill(
                    &mut self.out,
                    closed(&ell_pts(
                        &f,
                        sx * 0.82 * hx,
                        hy + 0.1 * hr,
                        0.24 * hx,
                        0.42 * hr,
                        10,
                    )),
                    gt(self.pal, g, 0.02),
                );
                if fine {
                    let jaw = vec![
                        f.p(sx * 0.4 * hx, hy + 0.8 * hr),
                        f.p(sx * 0.5 * hx, hy + 1.25 * hr),
                        f.p(sx * 0.3 * hx, hy + 1.55 * hr),
                        f.p(sx * 0.08 * hx, hy + 1.6 * hr),
                    ];
                    fill(
                        &mut self.out,
                        ribbon(&jaw, 0.15 * hx * s, 0.002 * s),
                        gt(self.pal, g, 0.05),
                    );
                }
            }
        }
        // elytra
        let el: Vec<Pt> = (0..16)
            .map(|i| {
                let a = (22.5 * i as f32 - 11.25).to_radians();
                let (ct, st) = (a.cos(), a.sin());
                f.p(
                    ew * ct.signum() * ct.abs().powf(sq),
                    ey + st * if st < 0.0 { rb } else { rt },
                )
            })
            .collect();
        fill(&mut self.out, closed(&el), gt(self.pal, g, t));
        let mark = if g.dt < 0.0 && !g.copper {
            if lady {
                copper(self.pal, 0.32)
            } else {
                tone(self.pal, 0.8)
            }
        } else if g.copper {
            tone(self.pal, 0.04) // black spots/stripes on a copper ground
        } else {
            gt(self.pal, g, 0.04)
        };
        if pattern == 1 {
            for b in 0..4 {
                let x = [0.36, 0.72, -0.36, -0.72][b] * ew;
                let len = et - tip;
                let pts = vec![
                    f.p(x, et - 0.03),
                    f.p(x * 1.04, et - 0.35 * len),
                    f.p(x * 0.9, et - 0.7 * len),
                    f.p(x * 0.35, tip + 0.06),
                ];
                fill(
                    &mut self.out,
                    ribbon(&pts, 0.022 * s, 0.006 * s),
                    mark.alpha(0.8),
                );
            }
        }
        if pattern == 2 && spots > 0 {
            let m = spots / 2;
            let rr = spotsize * ew * 1.6 / (m.max(1) as f32).sqrt();
            let cols = if m < 4 {
                1
            } else if m < 8 {
                2
            } else {
                3
            };
            let rows = (m + cols - 1) / cols.max(1);
            let top = et - so;
            let hw_at = |y: f32| -> f32 {
                let v = (y - ey) / if y > ey { rt } else { rb };
                ew * (1.0 - v * v).max(0.0).sqrt()
            };
            if spots - 2 * m > 0 {
                fill(
                    &mut self.out,
                    closed(&blob_pts(
                        rng,
                        &f,
                        0.0,
                        top - 0.6 * rr,
                        1.15 * rr,
                        1.06 * rr,
                        0.1,
                        8,
                    )),
                    mark.alpha(0.95),
                );
            }
            for b in 0..m {
                let row = b / cols;
                let col = b - cols * row;
                let v = (row as f32 + 0.5) / rows as f32 + rng.sym(0.04);
                let mut u = if cols == 1 {
                    if m == 1 {
                        0.5
                    } else if row == 1 {
                        0.4
                    } else {
                        0.62
                    }
                } else if cols == 2 {
                    if col == 0 {
                        if b == m - 1 { 0.5 } else { 0.33 }
                    } else {
                        0.7
                    }
                } else {
                    0.2 + 0.3 * col as f32
                };
                u += rng.sym(0.05);
                let y = top - 0.04 - v * (top - tip - 0.08);
                let x = u * hw_at(y);
                for sx in [-1.0, 1.0] {
                    let sr = rr * rng.range(0.85, 1.1);
                    fill(
                        &mut self.out,
                        closed(&blob_pts(rng, &f, sx * x, y, sr, sr * 0.92, 0.1, 8)),
                        mark.alpha(0.95),
                    );
                }
            }
        }
        mottle(&mut self.out, &el, gt(self.pal, g, t), rng, 2);
        stroke(
            &mut self.out,
            closed(&el),
            gt(self.pal, g, 0.04).alpha(0.35),
            (0.014 * s).max(0.5),
        );
        if fine {
            let ln = (et - tip) * if lady { 0.55 } else { 1.0 };
            let top = et - so;
            for (sx, op) in [(-1.0, 0.55), (1.0, 0.3)] {
                let pts = vec![
                    f.p(sx * 0.5 * ew, top - 0.06 * ln),
                    f.p(sx * 0.56 * ew, top - 0.23 * ln),
                    f.p(sx * 0.54 * ew, top - 0.43 * ln),
                    f.p(sx * 0.45 * ew, top - 0.6 * ln),
                ];
                fill(
                    &mut self.out,
                    ribbon(&pts, 0.07 * ew * s, 0.005 * s),
                    white(self.pal).alpha(op),
                );
            }
        }
        lines(
            &mut self.out,
            &[vec![f.p(0.0, et), f.p(0.0, tip)]],
            gt(self.pal, g, 0.04).alpha(0.8),
            lw,
        );
        // pronotum shield
        let sa = et - so;
        let sb = et + pl;
        let sl = sb - sa;
        let pn = f.pts(&[
            (0.55 * pb, sa - 0.01),
            (pb, sa),
            (sw * pb, sa + 0.45 * sl),
            (pf, sb - 0.15 * sl),
            (0.5 * pf, sb),
            (-0.5 * pf, sb),
            (-pf, sb - 0.15 * sl),
            (-sw * pb, sa + 0.45 * sl),
            (-pb, sa),
            (-0.55 * pb, sa - 0.01),
        ]);
        let ptone = if lady { 0.04 } else { (t - 0.06).max(0.04) };
        fill(&mut self.out, closed(&pn), gt(self.pal, g, ptone));
        if lady {
            for sx in [-1.0, 1.0] {
                fill(
                    &mut self.out,
                    closed(&ell_pts(
                        &f,
                        sx * 0.66 * pb,
                        sa + 0.52 * sl,
                        0.2 * pb,
                        0.3 * sl,
                        10,
                    )),
                    white(self.pal).alpha(0.95),
                );
            }
        }
        if fine {
            let pts = vec![
                f.p(-0.55 * pb, sa + 0.3 * sl),
                f.p(-0.4 * pb, sa + 0.62 * sl),
                f.p(-0.2 * pb, sa + 0.8 * sl),
            ];
            fill(
                &mut self.out,
                ribbon(&pts, 0.06 * sl * s, 0.003 * s),
                white(self.pal).alpha(0.4),
            );
        }
        stroke(
            &mut self.out,
            closed(&pn),
            gt(self.pal, g, 0.03).alpha(0.35),
            (0.011 * s).max(0.45),
        );
        if !lady {
            fill(
                &mut self.out,
                poly(&[
                    f.p(-0.035, et + 0.004),
                    f.p(0.035, et + 0.004),
                    f.p(0.0, et - 0.05),
                ]),
                gt(self.pal, g, ptone),
            );
        }
    }
}

// ------------------------------------------------------------- caterpillar
impl Painter<'_> {
    fn caterpillar(&mut self, c: Pt, r: f32, fx: f32, rng: &mut Rng) {
        let fine = r > 14.0;
        let g = ground_of(rng, &[(INK, 3), (PALE, 1), (COPPER, 1)]);
        let mut t = rng.range(0.28, 0.45);
        if g.dt > 0.0 {
            t = (t + 0.22).min(0.6);
        }
        let pose = wpick(rng, &[(0, 3), (1, 2), (2, 2)]); // straight loop curl
        let build = rng.range(0.10, 0.15);
        let stripes = wpick(rng, &[(0, 2), (1, 2), (2, 1)]); // none side back
        let tufts = rng.chance(0.25);
        let horn = rng.chance(0.25);
        let s = r * 1.12;
        let f = Frame::new(Pt::new(c.x, c.y + 0.68 * s), s, fx);
        // host leaf with bites
        let (hl, hw2, hb) = (1.5, 0.36, rng.sym(0.12));
        let hfw =
            |v: f32| -> (f32, f32) { (hw2 * (PI * v.powf(0.8)).sin().powf(0.85), hb * v * v) };
        let nb = if rng.chance(0.5) { 3 } else { 2 };
        let mut bites = Vec::new();
        let mut by = rng.range(0.55, 0.85);
        for _ in 0..nb {
            let br = rng.range(0.07, 0.11);
            let (h, x) = hfw(by / hl);
            bites.push((x + h + 0.3 * br, by, br));
            by = (by + rng.range(0.15, 0.22)).min(1.38);
        }
        let mut leaf: Vec<Pt> = vec![f.p(0.0, 0.0)];
        for i in 1..24 {
            let v = i as f32 / 24.0;
            let (h, x) = hfw(v);
            let y = v * hl;
            let mut xa = x + h;
            for &(bx, byy, br) in &bites {
                let d = (y - byy).abs();
                if d < br {
                    xa = xa.min(bx - (br * br - d * d).max(0.0).sqrt());
                }
            }
            leaf.push(f.p(xa, y));
        }
        leaf.push(f.p(hb, hl));
        for i in (1..24).rev() {
            let v = i as f32 / 24.0;
            let (h, x) = hfw(v);
            leaf.push(f.p(x - h, v * hl));
        }
        // stalk + leaf wash (plain ink tones, never copper)
        fill(
            &mut self.out,
            ribbon(
                &[f.p(0.0, -0.14), f.p(0.0, -0.05), f.p(0.0, 0.02)],
                0.014 * s,
                0.010 * s,
            ),
            tone(self.pal, 0.2),
        );
        fill(&mut self.out, closed(&leaf), tone(self.pal, 0.66));
        // darker half
        let mut half: Vec<Pt> = (0..=8)
            .map(|i| {
                let v = i as f32 / 8.0;
                f.p(hfw(v).1, v * hl)
            })
            .collect();
        for i in (1..8).rev() {
            let v = i as f32 / 8.0;
            let (h, x) = hfw(v);
            half.push(f.p(x - h * 0.97, v * hl));
        }
        fill(
            &mut self.out,
            closed(&half),
            tone(self.pal, 0.54).alpha(0.35),
        );
        mottle(&mut self.out, &leaf, tone(self.pal, 0.66), rng, 3);
        if fine {
            let mid = vec![
                f.p(0.0, 0.0),
                f.p(hfw(0.33).1, 0.33 * hl),
                f.p(hfw(0.67).1, 0.67 * hl),
                f.p(hfw(0.97).1, 0.97 * hl),
            ];
            fill(
                &mut self.out,
                ribbon(&mid, 0.011 * s, 0.002 * s),
                white(self.pal).alpha(0.5),
            );
            let mut veins = Vec::new();
            for a in 0..10 {
                let sx = if a % 2 == 0 { 1.0 } else { -1.0 };
                let v = 0.1 + 0.15 * (a / 2) as f32;
                let (h, x) = hfw(v);
                veins.push(vec![
                    f.p(x, v * hl),
                    f.p(x + sx * 0.5 * h, v * hl + 0.05 * hl),
                    f.p(x + sx * 0.85 * h, v * hl + 0.09 * hl),
                ]);
            }
            for v in &veins {
                fill(
                    &mut self.out,
                    ribbon(v, 0.007 * s, 0.001 * s),
                    white(self.pal).alpha(0.4),
                );
            }
        }
        stroke(
            &mut self.out,
            closed(&leaf),
            tone(self.pal, 0.06).alpha(0.4),
            (0.009 * s).max(0.45),
        );

        // body spine (ctangle integration, length 1)
        let (wa, ph) = (rng.range(3.0, 7.0), rng.range(0.0, TAU));
        let angle = |sv: f32| -> f32 {
            match pose {
                1 => (105.0 * (PI * sv).cos()).to_radians(),
                2 => (150.0 - 300.0 * sv).to_radians(),
                _ => (wa * (3.0 * PI * sv + ph).sin()).to_radians(),
            }
        };
        let w_half = build / 2.0 * 1.6;
        let mut spine: Vec<(f32, f32)> = vec![(0.0, 0.0)];
        for k in 1..27 {
            let h = angle((k as f32 - 0.5) / 26.0);
            let prev = spine[k - 1];
            spine.push((prev.0 + h.cos() / 26.0, prev.1 + h.sin() / 26.0));
        }
        let width_at = |k: usize| -> f32 {
            let v = k as f32 / 26.0;
            w_half
                * (0.7 + 0.3 * (PI * (1.6 * v).min(1.0)).sin())
                * if v > 0.92 {
                    1.0 - (v - 0.92) * 2.5
                } else {
                    1.0
                }
        };
        // place: straight/loop along right edge heading up; curl on leaf
        let (ox, oy, rot, mirror): (f32, f32, f32, f32) = match pose {
            2 => (0.02, 0.42, 0.15, 1.0),
            1 => (0.02, 0.50, 0.60, -1.0),
            _ => (0.26, 0.16, 1.38, -1.0),
        };
        let bp = |x: f32, y: f32| -> Pt {
            let y = y * mirror;
            f.p(
                ox + x * rot.cos() - y * rot.sin(),
                oy + x * rot.sin() + y * rot.cos(),
            )
        };
        let at = |k: usize, fr: f32, gl: f32| -> Pt {
            let h = angle(k as f32 / 26.0);
            let (nx, ny) = (-h.sin(), h.cos());
            let w = width_at(k);
            bp(
                spine[k].0 + fr * w * nx + gl * w * ny,
                spine[k].1 + fr * w * ny - gl * w * nx,
            )
        };
        // legs first
        let leg_col = gt(self.pal, g, (t - 0.08).max(0.05));
        let mut prolegs = Vec::new();
        for (i, &k) in [1usize, 9, 11, 13, 15].iter().enumerate() {
            if pose == 1 && i > 1 {
                continue;
            }
            prolegs.push(vec![at(k, -0.5, 0.0), at(k, -1.45, -0.1)]);
        }
        lines(
            &mut self.out,
            &prolegs,
            leg_col,
            (0.45 * w_half * s).max(0.6),
        );
        let truelegs: Vec<Vec<Pt>> = (0..3)
            .map(|i| vec![at(21 + 2 * i, -0.6, 0.0), at(21 + 2 * i, -1.55, 0.35)])
            .collect();
        lines(
            &mut self.out,
            &truelegs,
            gt(self.pal, g, 0.08),
            (0.18 * w_half * s).max(0.45),
        );
        // body outline
        let mut body: Vec<Pt> = (0..27).map(|k| at(k, -1.0, 0.0)).collect();
        body.extend((0..27).rev().map(|k| at(k, 1.0, 0.0)));
        fill(&mut self.out, closed(&body), gt(self.pal, g, t));
        // darker side
        let mut side: Vec<Pt> = (0..27).map(|k| at(k, 0.0, 0.0)).collect();
        side.extend((0..27).rev().map(|k| at(k, -1.0, 0.0)));
        fill(
            &mut self.out,
            closed(&side),
            gt(self.pal, g, t - 0.12).alpha(0.35),
        );
        if stripes == 1 {
            let line: Vec<Pt> = (0..13).map(|i| at(1 + 2 * i, -0.2, 0.0)).collect();
            fill(
                &mut self.out,
                ribbon(&line, 0.22 * w_half * s, 0.15 * w_half * s),
                white(self.pal).alpha(0.6),
            );
            if fine {
                for i in 0..9 {
                    let p = at(3 + 2 * i, 0.08, 0.0);
                    fill(
                        &mut self.out,
                        ellipse_path(p, 0.09 * w_half * s, 0.13 * w_half * s, 0.0),
                        gt(self.pal, g, 0.04).alpha(0.85),
                    );
                }
            }
        } else if stripes == 2 {
            let line: Vec<Pt> = (0..13).map(|i| at(1 + 2 * i, 0.72, 0.0)).collect();
            fill(
                &mut self.out,
                ribbon(&line, 0.21 * w_half * s, 0.15 * w_half * s),
                gt(self.pal, g, 0.05).alpha(0.7),
            );
        }
        if fine {
            let joints: Vec<Vec<Pt>> = (1..13)
                .map(|i| vec![at(2 * i, -1.0, 0.0), at(2 * i, 1.0, 0.0)])
                .collect();
            lines(
                &mut self.out,
                &joints,
                gt(self.pal, g, 0.05).alpha(0.4),
                (0.007 * s).max(0.4),
            );
            let hl2: Vec<Pt> = (0..12).map(|i| at(2 + 2 * i, 0.45, 0.0)).collect();
            fill(
                &mut self.out,
                ribbon(&hl2, 0.15 * w_half * s, 0.002 * s),
                white(self.pal).alpha(0.4),
            );
        }
        stroke(
            &mut self.out,
            closed(&body),
            gt(self.pal, g, 0.05).alpha(0.6),
            (0.009 * s).max(0.45),
        );
        // head
        let head_c = at(26, 0.0, 0.5);
        fill(
            &mut self.out,
            ellipse_path(head_c, 0.92 * w_half * s, 0.85 * w_half * s, 0.0),
            gt(self.pal, g, (t - 0.16).max(0.05)),
        );
        if fine {
            fill(
                &mut self.out,
                circle_path(at(26, 0.35, 0.65), 0.13 * w_half * s),
                gt(self.pal, g, 0.02),
            );
            fill(
                &mut self.out,
                circle_path(at(26, -0.25, 0.95), 0.10 * w_half * s),
                white(self.pal).alpha(0.6),
            );
        }
        if horn {
            let pts = vec![
                at(5, 0.8, 0.0),
                at(5, 1.7, 0.0),
                at(5, 2.4, -0.7),
                at(5, 2.4, -1.6),
            ];
            fill(
                &mut self.out,
                ribbon(&pts, 0.25 * w_half * s, 0.025 * w_half * s),
                gt(self.pal, g, 0.08),
            );
        }
        if tufts && fine {
            let mut white_hairs = Vec::new();
            for a in 1..=4 {
                for b in 0..9 {
                    let k = 9 + 2 * a;
                    let base = at(k, 0.85, rng.sym(0.25));
                    let len = rng.range(1.2, 1.8) * w_half * s;
                    let ang = -PI / 2.0 + (b as f32 - 4.0) * 0.14;
                    white_hairs.push(vec![
                        base,
                        Pt::new(base.x + len * ang.cos() * fx, base.y + len * ang.sin()),
                    ]);
                }
            }
            lines(
                &mut self.out,
                &white_hairs,
                white(self.pal).alpha(0.9),
                (0.05 * w_half * s).max(0.4),
            );
            let mut dark_hairs = Vec::new();
            for (k, dir) in [(24usize, 1.0f32), (2, -1.0)] {
                for i in 0..5 {
                    let base = at(k, 0.85, 0.0);
                    let len = rng.range(2.0, 3.0) * w_half * s;
                    let ang = -PI / 2.0 + dir * (0.5 + i as f32 * 0.12);
                    dark_hairs.push(vec![
                        base,
                        Pt::new(base.x + len * ang.cos() * fx, base.y + len * ang.sin()),
                    ]);
                }
            }
            lines(
                &mut self.out,
                &dark_hairs,
                gt(self.pal, g, 0.08).alpha(0.9),
                (0.05 * w_half * s).max(0.4),
            );
        }
    }
}

// ------------------------------------------------------------------- snail
impl Painter<'_> {
    fn snail(&mut self, c: Pt, r: f32, fx: f32, rng: &mut Rng) {
        let fine = r > 14.0;
        // genome (VKINDS snail)
        let g = ground_of(rng, &[(INK, 3), (PALE, 1), (COPPER, 1)]);
        let t0 = rng.range(0.28, 0.42);
        let whorls = rng.range(3.5, 6.0);
        let expansion = rng.range(1.6, 3.2);
        let spire = rng.range(0.1, 1.2);
        let hand = if rng.chance(0.05) { -1.0 } else { 1.0 };
        let shellbands = wpick(rng, &[(0, 3), (5, 2), (1, 1), (2, 1), (3, 1)]);
        let lip = rng.chance(0.5);
        let extension = rng.range(0.4, 1.0);
        let aperture = rng.range(0.85, 1.3);
        let suture = rng.range(0.15, 0.8);
        let sculpture = wpick(rng, &[(0, 5), (1, 3), (2, 2)]); // smooth ribs cords
        let ribs = if sculpture == 1 { rng.int(12, 24) } else { 0 };
        let withdrawn = rng.chance(0.3);
        let s = r * 1.02;
        let f = Frame::new(Pt::new(c.x, c.y + 0.13 * s), s, fx * hand);
        let tn = {
            let mut tn = t0 - 0.06;
            if g.dt > 0.0 {
                tn = (tn + 0.25).min(0.72);
            }
            tn
        };
        let mut tb = 0.55;
        if !withdrawn {
            // foot (GSBODY), plain ink tones
            const BODY: [(f32, f32); 11] = [
                (0.0, -0.78),
                (-0.01, -0.30),
                (0.0, 0.30),
                (0.04, 0.58),
                (0.12, 0.70),
                (0.22, 0.66),
                (0.24, 0.50),
                (0.20, 0.32),
                (0.17, 0.0),
                (0.12, -0.45),
                (0.05, -0.70),
            ];
            let pts: Vec<Pt> = BODY
                .iter()
                .map(|&(x, y)| {
                    f.p(
                        x * (1.0 + rng.sym(0.08)),
                        y * if y < 0.0 {
                            0.5 + 0.5 * extension
                        } else {
                            0.75 + 0.3 * extension
                        },
                    )
                })
                .collect();
            tb = rng.range(0.5, 0.6);
            fill(&mut self.out, closed(&pts), tone(self.pal, tb));
            mottle(&mut self.out, &pts, tone(self.pal, tb), rng, 3);
            let shadow = vec![
                f.p(0.0, -0.72),
                f.p(0.01, -0.2),
                f.p(0.03, 0.3),
                f.p(0.08, 0.62),
            ];
            fill(
                &mut self.out,
                ribbon(&shadow, 0.035 * s, 0.05 * s),
                tone(self.pal, 0.15).alpha(0.22),
            );
            stroke(
                &mut self.out,
                closed(&pts),
                tone(self.pal, 0.08).alpha(0.4),
                (0.008 * s).max(0.45),
            );
            // feelers
            let feeler = |out: &mut Vec<Shape>,
                          x0: f32,
                          y0: f32,
                          x1: f32,
                          y1: f32,
                          w: f32,
                          col: Paint|
             -> Pt {
                let ya = y0 * (0.75 + 0.3 * extension);
                let t = 0.55 + 0.5 * extension;
                let (xd, yd) = (x0 + (x1 - x0) * t, ya + (y1 - y0) * t);
                let path = vec![
                    Seg::Move(f.p(x0, ya)),
                    Seg::Cubic(
                        f.p(x0 + 0.02, ya + 0.12),
                        f.p(xd - 0.04, yd - 0.1),
                        f.p(xd, yd),
                    ),
                ];
                stroke(out, path, col, w);
                f.p(xd, yd)
            };
            let lw = (0.016 * s).max(0.55);
            let p1 = feeler(
                &mut self.out,
                0.17,
                0.66,
                0.36,
                1.02,
                lw,
                tone(self.pal, 0.12),
            );
            fill(
                &mut self.out,
                circle_path(p1, 0.028 * s),
                tone(self.pal, 0.05),
            );
            let p2 = feeler(
                &mut self.out,
                0.10,
                0.70,
                0.18,
                1.04,
                lw,
                tone(self.pal, 0.12),
            );
            fill(
                &mut self.out,
                circle_path(p2, 0.028 * s),
                tone(self.pal, 0.05),
            );
            feeler(
                &mut self.out,
                0.05,
                0.68,
                0.0,
                0.84,
                lw * 0.8,
                tone(self.pal, 0.12),
            );
        }
        // shell: Raup coiled tube (gsshell), whorl bands painted mouth-in
        let w_exp = expansion;
        let d = 0.03;
        let y0 = (1.0 + d) / (1.0 - d);
        let x0 = 3.0 * spire / w_exp * y0;
        let k_log = w_exp.ln() / TAU;
        let al = rng.range(34.0, 50.0).to_radians();
        let (ca, sa) = (al.cos(), al.sin());
        let ph = (-35.0f32).to_radians();
        let (w1, w2) = (rng.range(0.0, TAU), rng.range(0.0, TAU));
        // ring centre + outer-edge offset at growth angle th (radians, 0 = mouth)
        let ring = |th: f32| -> (f32, f32, f32, f32) {
            let lam = w_exp.powf(th / TAU);
            let a = th + ph;
            let (co, si) = (a.cos(), a.sin());
            let (u0, v0) = (y0 * co, y0 * si * ca - x0 * sa);
            let (tx, ty) = (k_log * u0 - y0 * si, k_log * v0 + y0 * co * ca);
            let l = (tx * tx + ty * ty).sqrt();
            let (p, q) = ((ty * co - tx * si * ca) / l, -tx * aperture * sa / l);
            let h = (p * p + q * q).sqrt();
            let w = lam * (1.0 + 0.025 * (3.0 * a + w1).sin() + 0.018 * (5.0 * a + w2).sin()) / h;
            (
                lam * u0,
                lam * v0,
                w * co * p,
                w * (si * ca * p + aperture * sa * q),
            )
        };
        let jn = whorls.ceil() as i32;
        const STEP: usize = 18;
        struct Whorl {
            o: Vec<(f32, f32)>,
            i: Vec<(f32, f32)>,
            su: Vec<(f32, f32)>,
        }
        let mut whorl_list: Vec<Whorl> = Vec::new();
        for j in 1..=jn {
            let t1 = -TAU * (j - 1) as f32;
            let t0 = (-TAU * whorls).max(-TAU * j as f32);
            let mut wh = Whorl {
                o: vec![],
                i: vec![],
                su: vec![],
            };
            for b in 0..=STEP {
                let th = t0 + (t1 - t0) * b as f32 / STEP as f32;
                let (cx, cy, ex, ey) = ring(th);
                wh.o.push((cx + ex, cy + ey));
                wh.i.push((cx - ex, cy - ey));
                let (sx2, sy2, fx2, fy2) = ring(th - TAU);
                wh.su.push((sx2 + fx2, sy2 + fy2));
            }
            whorl_list.push(wh);
        }
        // frame: rotate -130deg, scale to 0.98 across, centre (0.4,-0.03)
        let rot = (-130.0f32).to_radians();
        let rotp = |p: (f32, f32)| -> (f32, f32) {
            (
                p.0 * rot.cos() - p.1 * rot.sin(),
                p.0 * rot.sin() + p.1 * rot.cos(),
            )
        };
        let (mut bx0, mut bx1, mut by0, mut by1) = (1e9f32, -1e9f32, 1e9f32, -1e9f32);
        let (mut bu0, mut bu1, mut bv0, mut bv1) = (1e9f32, -1e9f32, 1e9f32, -1e9f32);
        for wh in &whorl_list {
            for &p in &wh.o {
                let q = rotp(p);
                bx0 = bx0.min(q.0);
                bx1 = bx1.max(q.0);
                by0 = by0.min(q.1);
                by1 = by1.max(q.1);
                bu0 = bu0.min(p.0);
                bu1 = bu1.max(p.0);
                bv0 = bv0.min(p.1);
                bv1 = bv1.max(p.1);
            }
        }
        let sc = 1.18 / (bu1 - bu0).max(0.7 * (bv1 - bv0));
        let xf = |p: (f32, f32)| -> Pt {
            let q = rotp(p);
            f.p(
                0.45 + (q.0 - (bx0 + bx1) / 2.0) * sc,
                0.10 + (q.1 - (by0 + by1) / 2.0) * sc,
            )
        };
        for (ji, wh) in whorl_list.iter().enumerate() {
            let j = ji + 1;
            let mut poly_pts: Vec<Pt> = wh.o.iter().map(|&p| xf(p)).collect();
            poly_pts.extend(wh.i.iter().rev().map(|&p| xf(p)));
            let t = tn + rng.sym(0.03);
            fill(&mut self.out, closed(&poly_pts), gt(self.pal, g, t));
            if j <= 3 {
                // suture shadow + shoulder light + bands, along whorl
                let su: Vec<Pt> = wh.su.iter().map(|&p| xf(p)).collect();
                let band_w = {
                    let mut acc = 0.0;
                    for b in 0..=STEP {
                        let (o, q) = (wh.o[b], wh.su[b]);
                        acc += ((o.0 - q.0).powi(2) + (o.1 - q.1).powi(2)).sqrt();
                    }
                    acc / (STEP + 1) as f32 * sc * s
                };
                fill(
                    &mut self.out,
                    ribbon(
                        &su,
                        band_w * (0.08 + 0.15 * suture),
                        band_w * (0.08 + 0.15 * suture),
                    ),
                    gt(self.pal, g, 0.08).alpha(0.12 + 0.2 * suture),
                );
                let mid: Vec<Pt> = (0..=STEP)
                    .map(|b| {
                        let (o, q) = (wh.o[b], wh.su[b]);
                        xf((q.0 + 0.62 * (o.0 - q.0), q.1 + 0.62 * (o.1 - q.1)))
                    })
                    .collect();
                fill(
                    &mut self.out,
                    swell(&mid, band_w * 0.09),
                    white(self.pal).alpha(if j == 1 { 0.5 } else { 0.35 }),
                );
                if j <= 2 && shellbands > 0 {
                    for a in 1..=shellbands {
                        let fr = 0.15 + 0.7 * a as f32 / (shellbands + 1) as f32;
                        let line: Vec<Pt> = (0..=STEP)
                            .map(|b| {
                                let (o, q) = (wh.o[b], wh.su[b]);
                                xf((q.0 + fr * (o.0 - q.0), q.1 + fr * (o.1 - q.1)))
                            })
                            .collect();
                        fill(
                            &mut self.out,
                            ribbon(
                                &line,
                                band_w * 0.35 / (shellbands + 1) as f32,
                                band_w * 0.35 / (shellbands + 1) as f32,
                            ),
                            gt(self.pal, g, 0.06).alpha(0.38),
                        );
                    }
                }
                if sculpture == 1 && ribs > 0 && fine {
                    let mut segs = Vec::new();
                    for rb in 0..ribs {
                        let b = ((rb as f32 + 0.5) / ribs as f32 * STEP as f32) as usize;
                        segs.push(vec![xf(wh.su[b.min(STEP)]), xf(wh.o[b.min(STEP)])]);
                    }
                    lines(
                        &mut self.out,
                        &segs,
                        gt(self.pal, g, 0.05).alpha(0.3),
                        (0.006 * s).max(0.4),
                    );
                } else if sculpture == 2 && fine {
                    for a in 1..=3 {
                        let fr = a as f32 / 4.0;
                        let line: Vec<Pt> = (0..=STEP)
                            .map(|b| {
                                let (o, q) = (wh.o[b], wh.su[b]);
                                xf((q.0 + fr * (o.0 - q.0), q.1 + fr * (o.1 - q.1)))
                            })
                            .collect();
                        stroke(
                            &mut self.out,
                            curve_path(&line),
                            gt(self.pal, g, 0.05).alpha(0.35),
                            (0.006 * s).max(0.4),
                        );
                    }
                }
            }
            let outer: Vec<Pt> = wh.o.iter().map(|&p| xf(p)).collect();
            stroke(
                &mut self.out,
                curve_path(&outer),
                gt(self.pal, g, 0.05).alpha(0.55),
                (0.010 * s).max(0.5),
            );
        }
        // mouth: ellipse ring at th=0, inner body / pale seal, lip
        let (mcx, mcy, _, _) = ring(0.0);
        let mouth: Vec<Pt> = (0..12)
            .map(|i| {
                let fr = TAU * i as f32 / 12.0;
                xf((
                    mcx + fr.cos() * ph.cos(),
                    mcy + fr.cos() * ph.sin() * ca + fr.sin() * aperture * sa,
                ))
            })
            .collect();
        let inner: Vec<Pt> = mouth
            .iter()
            .map(|p| {
                let cen = xf((mcx, mcy));
                cen.add(p.sub(cen).scale(0.7))
            })
            .collect();
        if withdrawn {
            fill(
                &mut self.out,
                closed(&inner),
                tone(self.pal, 0.9).alpha(0.95),
            );
        } else {
            fill(&mut self.out, closed(&inner), tone(self.pal, tb - 0.18));
        }
        stroke(
            &mut self.out,
            closed(&inner),
            gt(self.pal, g, 0.05).alpha(0.55),
            (0.008 * s).max(0.45),
        );
        if lip {
            stroke(
                &mut self.out,
                closed(&mouth),
                white(self.pal).alpha(0.8),
                (0.012 * s).max(0.5),
            );
        }
    }
}

// -------------------------------------------------------------------- bird
impl Painter<'_> {
    fn bird(&mut self, kind: VisitorKind, c: Pt, r: f32, fx: f32, rng: &mut Rng) {
        let hum = kind == VisitorKind::Hummingbird;
        let fine = r > 15.0;
        let g = if hum {
            ground_of(rng, &[(INK, 3), (COPPER, 2)])
        } else {
            ground_of(rng, &[(INK, 3), (DARK, 1), (COPPER, 1)])
        };
        let t = rng.range(0.28, 0.42);
        let crest = rng.chance(if hum { 1.0 / 6.0 } else { 0.2 });
        let tail_len = rng.range(0.3, if hum { 0.45 } else { 0.5 });
        let hover = hum && rng.chance(0.33);
        let curved = hum && rng.chance(0.67);
        let s = r * 1.85;
        let f = Frame::new(Pt::new(c.x, c.y + 0.34 * s), s, fx);
        // hover tilt 22deg about (0.05,0.35): bake into point transform
        let tilt = if hover { 22.0f32.to_radians() } else { 0.0 };
        let bp = |x: f32, y: f32| -> Pt {
            let (dx, dy) = (x - 0.05, y - 0.35);
            f.p(
                0.05 + dx * tilt.cos() - dy * tilt.sin(),
                0.35 + dx * tilt.sin() + dy * tilt.cos(),
            )
        };
        let bpts = |v: &[(f32, f32)]| -> Vec<Pt> { v.iter().map(|&(x, y)| bp(x, y)).collect() };
        // tail feathers
        let fan = if hover { 14.0 } else { 7.0 };
        for a in 1..=4 {
            let len = rng.range(tail_len - 0.03, tail_len + 0.03);
            let ang = (rng.range(-150.0, -140.0) + fan * a as f32 - 90.0).to_radians();
            let mut feather: Vec<Pt> = Vec::new();
            for (i, v) in [0.0f32, 0.12, 0.35, 0.6, 0.82, 0.95, 1.0]
                .iter()
                .enumerate()
            {
                let hw = if i == 0 || i == 6 {
                    0.0
                } else {
                    0.055 * (PI * (*v).powf(0.4)).sin().powf(0.6)
                };
                feather.push(bp(
                    -0.26 + (hw * ang.cos() - v * len * ang.sin()),
                    0.28 + (hw * ang.sin() + v * len * ang.cos()),
                ));
            }
            for v in [0.95f32, 0.82, 0.6, 0.35, 0.12].iter() {
                let hw = 0.055 * (PI * (*v).powf(0.4)).sin().powf(0.6);
                feather.push(bp(
                    -0.26 + (-hw * ang.cos() - v * len * ang.sin()),
                    0.28 + (-hw * ang.sin() + v * len * ang.cos()),
                ));
            }
            fill(
                &mut self.out,
                closed(&feather),
                gt(self.pal, g, 0.12 + 0.05 * a as f32),
            );
            stroke(
                &mut self.out,
                closed(&feather),
                gt(self.pal, g, 0.05).alpha(0.5),
                (0.007 * s).max(0.45),
            );
        }
        // body
        const BODY: [(f32, f32); 11] = [
            (0.37, 0.56),
            (0.30, 0.665),
            (0.15, 0.64),
            (-0.03, 0.54),
            (-0.22, 0.40),
            (-0.31, 0.30),
            (-0.27, 0.22),
            (-0.08, 0.12),
            (0.12, 0.12),
            (0.27, 0.27),
            (0.35, 0.42),
        ];
        let body: Vec<Pt> = BODY
            .iter()
            .map(|&(x, y)| bp(x + rng.sym(0.012), y + rng.sym(0.012)))
            .collect();
        fill(&mut self.out, closed(&body), gt(self.pal, g, t));
        // pale breast
        for a in 1..=4 {
            let blob: Vec<Pt> = (0..9)
                .map(|i| {
                    let ang = TAU * i as f32 / 9.0;
                    bp(
                        0.16 + (0.06 + 0.03 * a as f32) * ang.cos(),
                        0.30 + (0.045 + 0.022 * a as f32) * ang.sin(),
                    )
                })
                .collect();
            fill(&mut self.out, closed(&blob), white(self.pal).alpha(0.16));
        }
        mottle(&mut self.out, &body, gt(self.pal, g, t), rng, 3);
        if hum {
            let throat: Vec<Pt> = (0..8)
                .map(|i| {
                    let ang = TAU * i as f32 / 8.0;
                    bp(0.305 + 0.055 * ang.cos(), 0.50 + 0.038 * ang.sin())
                })
                .collect();
            fill(
                &mut self.out,
                closed(&throat),
                copper(self.pal, 0.32).alpha(0.85),
            );
            if fine {
                fill(
                    &mut self.out,
                    ellipse_path(bp(0.31, 0.49), 0.03 * s, 0.016 * s, 0.0),
                    white(self.pal).alpha(0.5),
                );
            }
        } else if fine {
            for _ in 0..14 {
                let (x, y) = (rng.range(0.08, 0.30), rng.range(0.16, 0.42));
                fill(
                    &mut self.out,
                    ellipse_path(bp(x, y), 0.012 * s, 0.022 * s, rng.range(-0.35, 0.35)),
                    gt(self.pal, g, 0.1).alpha(0.7),
                );
            }
        }
        // cap
        let cap: Vec<Pt> = (0..9)
            .map(|i| {
                let ang = TAU * i as f32 / 9.0;
                bp(0.24 + 0.15 * ang.cos(), 0.66 + 0.08 * ang.sin())
            })
            .collect();
        // cap clipped approx: only upper part shows over body edge; shrink
        let cap: Vec<Pt> = cap
            .iter()
            .map(|p| {
                let cen = bp(0.24, 0.615);
                cen.add(p.sub(cen).scale(0.68))
            })
            .collect();
        fill(
            &mut self.out,
            closed(&cap),
            gt(self.pal, g, 0.08).alpha(0.32),
        );
        stroke(
            &mut self.out,
            closed(&body),
            gt(self.pal, g, 0.05).alpha(0.5),
            (0.009 * s).max(0.45),
        );
        if crest {
            let mut segs = Vec::new();
            for a in 1..=4 {
                let len = rng.range(0.08, 0.12);
                let (x, y) = (0.26 - 0.04 * a as f32, 0.65 - 0.01 * a as f32);
                let ang = (140.0 + 8.0 * a as f32).to_radians();
                segs.push(vec![bp(x, y), bp(x + len * ang.cos(), y + len * ang.sin())]);
            }
            lines(
                &mut self.out,
                &segs,
                gt(self.pal, g, 0.1),
                (0.012 * s).max(0.55),
            );
        }
        // wing: folded, or hover blur
        if hover {
            const HOVER: [(f32, f32); 8] = [
                (0.0, 0.02),
                (0.12, 0.07),
                (0.32, 0.085),
                (0.50, 0.05),
                (0.56, 0.0),
                (0.48, -0.03),
                (0.28, -0.045),
                (0.08, -0.03),
            ];
            for a in 1..=3 {
                let rot = (70.0 + 25.0 * a as f32).to_radians();
                let pts: Vec<Pt> = HOVER
                    .iter()
                    .map(|&(x, y)| {
                        bp(
                            0.06 + x * rot.cos() - y * rot.sin(),
                            0.50 + x * rot.sin() + y * rot.cos(),
                        )
                    })
                    .collect();
                fill(
                    &mut self.out,
                    closed(&pts),
                    gt(self.pal, g, t - 0.1).alpha(if a == 2 { 0.4 } else { 0.18 }),
                );
                if a == 2 {
                    stroke(
                        &mut self.out,
                        closed(&pts),
                        gt(self.pal, g, 0.05).alpha(0.4),
                        (0.008 * s).max(0.45),
                    );
                }
            }
        } else {
            const WING: [(f32, f32); 12] = [
                (0.17, 0.47),
                (0.04, 0.52),
                (-0.12, 0.45),
                (-0.28, 0.33),
                (-0.44, 0.22),
                (-0.35, 0.23),
                (-0.38, 0.19),
                (-0.26, 0.21),
                (-0.28, 0.17),
                (-0.12, 0.23),
                (0.05, 0.31),
                (0.15, 0.40),
            ];
            let wing = bpts(&WING);
            fill(&mut self.out, closed(&wing), gt(self.pal, g, t - 0.1));
            mottle(&mut self.out, &wing, gt(self.pal, g, t - 0.1), rng, 2);
            for a in 1..=5 {
                let y = 0.28 + 0.04 * a as f32;
                let pts = vec![
                    bp(0.12, y + 0.05),
                    bp(0.0, y + 0.03),
                    bp(-0.15, y - 0.03),
                    bp(-0.30 - 0.02 * a as f32, y - 0.10 - 0.01 * a as f32),
                ];
                fill(
                    &mut self.out,
                    ribbon(&pts, 0.012 * s, 0.0015 * s),
                    white(self.pal).alpha(rng.range(0.45, 0.7)),
                );
            }
            stroke(
                &mut self.out,
                closed(&wing),
                gt(self.pal, g, 0.04).alpha(0.5),
                (0.008 * s).max(0.45),
            );
        }
        // bill
        if !hum {
            fill(
                &mut self.out,
                poly(&bpts(&[(0.355, 0.585), (0.47, 0.545), (0.36, 0.51)])),
                gt(self.pal, g, 0.05),
            );
            lines(
                &mut self.out,
                &[vec![bp(0.36, 0.548), bp(0.45, 0.546)]],
                white(self.pal).alpha(0.6),
                (0.006 * s).max(0.4),
            );
        } else if curved {
            let pts = vec![
                bp(0.35, 0.556),
                bp(0.46, 0.562),
                bp(0.58, 0.535),
                bp(0.66, 0.475),
            ];
            fill(
                &mut self.out,
                ribbon(&pts, 0.018 * s, 0.003 * s),
                gt(self.pal, g, 0.05),
            );
        } else {
            fill(
                &mut self.out,
                poly(&bpts(&[(0.35, 0.575), (0.69, 0.55), (0.352, 0.538)])),
                gt(self.pal, g, 0.05),
            );
        }
        // eye
        fill(
            &mut self.out,
            circle_path(bp(0.285, 0.585), 0.03 * s),
            white(self.pal).alpha(0.95),
        );
        fill(
            &mut self.out,
            circle_path(bp(0.29, 0.585), 0.018 * s),
            gt(self.pal, g, 0.03),
        );
        fill(
            &mut self.out,
            circle_path(bp(0.284, 0.592), 0.006 * s),
            white(self.pal),
        );
        if !hover {
            let legs = vec![
                vec![bp(0.02, 0.14), bp(0.0, 0.0)],
                vec![bp(-0.05, 0.0), bp(0.05, 0.005)],
                vec![bp(0.10, 0.14), bp(0.08, 0.0)],
                vec![bp(0.03, 0.0), bp(0.13, 0.005)],
            ];
            lines(
                &mut self.out,
                &legs,
                gt(self.pal, g, 0.06),
                (0.010 * s).max(0.55),
            );
        }
    }
}
#[cfg(test)]
mod specimen_dump {
    use super::*;
    use std::fmt::Write as _;
    fn svg(shapes: &[Shape], w: f32, h: f32) -> String {
        let mut s = format!(
            "<svg xmlns='http://www.w3.org/2000/svg' width='{w}' height='{h}' viewBox='0 0 {w} {h}'><rect width='100%' height='100%' fill='white'/>"
        );
        for sh in shapes {
            let mut d = String::new();
            for seg in &sh.path {
                match seg {
                    Seg::Move(p) => {
                        let _ = write!(d, "M{:.1} {:.1}", p.x, p.y);
                    }
                    Seg::Line(p) => {
                        let _ = write!(d, "L{:.1} {:.1}", p.x, p.y);
                    }
                    Seg::Cubic(a, b, c) => {
                        let _ = write!(
                            d,
                            "C{:.1} {:.1} {:.1} {:.1} {:.1} {:.1}",
                            a.x, a.y, b.x, b.y, c.x, c.y
                        );
                    }
                    Seg::Close => d.push('Z'),
                }
            }
            let f = sh
                .fill
                .map(|p| {
                    format!(
                        "fill='rgb({},{},{})' fill-opacity='{:.2}'",
                        (p.r * 255.) as u8,
                        (p.g * 255.) as u8,
                        (p.b * 255.) as u8,
                        p.a
                    )
                })
                .unwrap_or("fill='none'".into());
            let st = sh.stroke.map(|p| format!("stroke='rgb({},{},{})' stroke-opacity='{:.2}' stroke-width='{:.2}' stroke-linecap='round'", (p.r*255.) as u8, (p.g*255.) as u8, (p.b*255.) as u8, p.a, sh.width)).unwrap_or_default();
            let _ = write!(s, "<path d='{d}' {f} {st}/>");
        }
        s.push_str("</svg>");
        s
    }
    /// FL_SPECIMEN_DIR=<dir> cargo test -p florilegium specimen_dump -- --ignored --nocapture
    #[test]
    #[ignore]
    fn dump() {
        let dir = std::env::var("FL_SPECIMEN_DIR").unwrap_or("/tmp/fl-specimens".into());
        std::fs::create_dir_all(&dir).unwrap();
        let pal = Palette::new(&Options::default());
        // visitors: 5 cols x 3 rows, two seeds each kind row-block
        let kinds = [
            VisitorKind::Butterfly,
            VisitorKind::Moth,
            VisitorKind::Hawkmoth,
            VisitorKind::Bee,
            VisitorKind::Bumblebee,
            VisitorKind::SolitaryBee,
            VisitorKind::Hoverfly,
            VisitorKind::Dragonfly,
            VisitorKind::Damselfly,
            VisitorKind::Beetle,
            VisitorKind::Ladybird,
            VisitorKind::Caterpillar,
            VisitorKind::Snail,
            VisitorKind::Bird,
            VisitorKind::Hummingbird,
        ];
        for (sheet, seed0) in [(0u64, 11u64), (1, 101)] {
            let mut p = Painter {
                out: Vec::new(),
                pal: &pal,
                theme: Theme::Species,
                lift: 0.0,
            };
            for (i, k) in kinds.iter().enumerate() {
                let c = Pt::new(90.0 + (i % 5) as f32 * 180.0, 95.0 + (i / 5) as f32 * 190.0);
                let before = p.out.len();
                p.visitor(*k, c, 58.0, 1.0, &mut Rng::new(seed0 + i as u64 * 17));
                println!("visitor {} shapes={}", k.label(), p.out.len() - before);
            }
            println!("visitors sheet{sheet} total={}", p.out.len());
            std::fs::write(
                format!("{dir}/visitors{sheet}.svg"),
                svg(&p.out, 900.0, 570.0),
            )
            .unwrap();
        }
        // shells: 6 kinds x 4 seeds
        let mut p = Painter {
            out: Vec::new(),
            pal: &pal,
            theme: Theme::Shells,
            lift: 0.0,
        };
        for kind in 0..6 {
            for j in 0..6 {
                let c = Pt::new(85.0 + j as f32 * 170.0, 90.0 + kind as f32 * 175.0);
                let before = p.out.len();
                p.shell(
                    kind,
                    c,
                    62.0,
                    &mut Rng::new(31 + (kind * 6 + j) as u64 * 13),
                );
                println!("shell kind{kind} seed{j} shapes={}", p.out.len() - before);
            }
        }
        println!("shells total={}", p.out.len());
        std::fs::write(format!("{dir}/shells.svg"), svg(&p.out, 1020.0, 1050.0)).unwrap();
    }
}
