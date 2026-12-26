//! Gothic tracery + the theme ornament painters that live outside
//! `flora.rs` (chemistry / glass glassware, geometric crystals).
//!
//! Ported from upstream `florilegium-tracery.lua` and
//! `florilegium-chemistry.lua` / `florilegium-theme-{glass,chemistry,
//! geometric}.lua` (MIT): openings are washed a saturated mid tone
//! (darker toward the head), stone bars are paper-white with a navy
//! hairline on each edge (the `bars()` double stroke), outlines are
//! the pen's navy `tone(0.08)` at 0.3-0.6pt, and the hood mould is a
//! pale shaded roll with square stops at the springing. Glassware is
//! pale glass, navy outline, liquid at `tone(0.38..0.5)` with copper
//! in one vessel in six. Crystals are flat facets, no wash.
//!
//! Size: same-style subpaths are batched into one [`Shape`] (one PDF
//! path object), and openings take a flood + cap + one mottle blob
//! instead of `wash()`'s five copies of the path.

use crate::*;
use std::f32::consts::{PI, TAU};

/// Fill + stroke as two shapes: the PDF exporter emits only one
/// paint per shape (`fill.or(stroke)`), so a combined shape would
/// silently lose its outline in the PDF.
fn filled_stroked(out: &mut Vec<Shape>, path: Vec<Seg>, fill: Paint, stroke: Paint, width: f32) {
    out.push(Shape::filled(path.clone(), fill));
    out.push(Shape::stroked(path, stroke, width));
}

/// Merge subpaths of one style into a single shape.
fn batch(
    out: &mut Vec<Shape>,
    paths: Vec<Vec<Seg>>,
    fill: Option<Paint>,
    stroke: Option<Paint>,
    width: f32,
) {
    let mut path = Vec::new();
    for p in paths {
        path.extend(p);
    }
    if !path.is_empty() {
        out.push(Shape {
            path,
            fill,
            stroke,
            width,
        });
    }
}

/// Arc of circle (centre `c`, radius `r`) from angle `a0` to `a1`,
/// angles in the `polar` convention (0 = up, clockwise). Appends
/// cubics only; caller emits the initial Move/Line to the start.
fn arc_to(path: &mut Vec<Seg>, c: Pt, r: f32, a0: f32, a1: f32) {
    arc_to_step(path, c, r, a0, a1, PI / 2.0);
}

/// `arc_to` with a coarser step cap for small decorative arcs
/// (foil lobes: 135 degrees a cubic is plenty at ornament size).
fn arc_to_step(path: &mut Vec<Seg>, c: Pt, r: f32, a0: f32, a1: f32, max_step: f32) {
    let steps = ((a1 - a0).abs() / max_step).ceil().max(1.0) as usize;
    for i in 0..steps {
        let t0 = a0 + (a1 - a0) * i as f32 / steps as f32;
        let t1 = a0 + (a1 - a0) * (i + 1) as f32 / steps as f32;
        let k = 4.0 / 3.0 * ((t1 - t0) / 4.0).tan() * r;
        let p0 = polar(c, r, t0);
        let p1 = polar(c, r, t1);
        // Tangent of polar(): d/da (sin a, -cos a) = (cos a, sin a).
        let d0 = Pt::new(t0.cos(), t0.sin());
        let d1 = Pt::new(t1.cos(), t1.sin());
        path.push(Seg::Cubic(p0.add(d0.scale(k)), p1.sub(d1.scale(k)), p1));
    }
}

/// Foiled circle outline: `n` lobes tangent to the circle `(c, r)`
/// and to each other (upstream `foiled_path`), one lobe on top.
fn foiled_path(c: Pt, r: f32, n: usize) -> Vec<Seg> {
    let n = n.max(3);
    let s = (PI / n as f32).sin();
    let rf = r * s / (1.0 + s); // lobe radius
    let d = r - rf; // lobe centre distance
    let cusp_r = d * (PI / n as f32).cos();
    let mut path = vec![Seg::Move(polar(c, cusp_r, -PI / n as f32))];
    for k in 0..n {
        let a = k as f32 / n as f32 * TAU;
        let lc = polar(c, d, a);
        // Cusp angles seen from the lobe centre, polar convention.
        let cusp = |side: f32| {
            let p = polar(c, cusp_r, a + side * PI / n as f32);
            // Unwrap around the lobe axis so the arc sweeps the
            // major way, through the axis (cusps pinch inward).
            let rel = (p.x - lc.x).atan2(-(p.y - lc.y)) - a;
            a + (rel + PI).rem_euclid(TAU) - PI
        };
        arc_to_step(&mut path, lc, rf, cusp(-1.0), cusp(1.0), PI * 0.75);
    }
    path.push(Seg::Close);
    path
}

/// Small filled dot in 2 cubics instead of `circle_path`'s 4 —
/// bubbles/highlights/electrons are a few points across.
fn dot_path(c: Pt, r: f32) -> Vec<Seg> {
    // Two semicircles: control offset 0.5523 * diameter / 2 per side
    // is approximated with a single kappa for the half turn.
    let k = r * 1.1046;
    vec![
        Seg::Move(Pt::new(c.x - r, c.y)),
        Seg::Cubic(
            Pt::new(c.x - r, c.y - k),
            Pt::new(c.x + r, c.y - k),
            Pt::new(c.x + r, c.y),
        ),
        Seg::Cubic(
            Pt::new(c.x + r, c.y + k),
            Pt::new(c.x - r, c.y + k),
            Pt::new(c.x - r, c.y),
        ),
        Seg::Close,
    ]
}

impl Painter<'_> {
    fn navy(&self) -> Paint {
        self.pal.tone(0.08)
    }

    /// A washed opening: saturated flood, a darker cap toward the
    /// head (upstream's banded gradient, shrunk-path edition), one
    /// mottle blob, navy pen outline. `t` is upstream's wash tone
    /// (0.3..0.5); the flood sits at `t + 0.14`.
    fn opening(&mut self, path: &[Seg], t: f32, rng: &mut Rng) {
        self.out
            .push(Shape::filled(path.to_vec(), self.pal.tone(t + 0.14)));
        // Darker toward the head + one pale mottle: ellipses sized
        // from the opening's bbox, not copies of the whole path
        // (segment count is the PDF size).
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for seg in path {
            if let Seg::Move(p) | Seg::Line(p) | Seg::Cubic(_, _, p) = seg {
                x0 = x0.min(p.x);
                y0 = y0.min(p.y);
                x1 = x1.max(p.x);
                y1 = y1.max(p.y);
            }
        }
        let (w, h) = ((x1 - x0).max(1.0), (y1 - y0).max(1.0));
        // Only where the opening is wide enough to hold the ellipse
        // (rose sectors); narrow lights would spill a halo.
        if w > h * 0.8 {
            let cap = ellipse_path(
                Pt::new((x0 + x1) / 2.0, y0 + h * 0.36),
                w * 0.36,
                h * 0.38,
                0.0,
            );
            self.out
                .push(Shape::filled(cap, self.pal.tone(t - 0.04).alpha(0.14)));
        }
        let blob = dot_path(
            Pt::new(
                (x0 + x1) / 2.0 + rng.sym(w * 0.18),
                (y0 + y1) / 2.0 + rng.sym(h * 0.18),
            ),
            w.min(h) * rng.range(0.16, 0.26),
        );
        self.out
            .push(Shape::filled(blob, self.pal.tone(t + 0.38).alpha(0.07)));
        self.out
            .push(Shape::stroked(path.to_vec(), self.navy().alpha(0.9), 0.6));
    }

    /// Stone bars over openings (upstream `bars`): navy stroke a pen
    /// wider than the bar, then paper-white at the bar's width, so
    /// each bar reads as white stone edged in navy.
    fn bars(&mut self, paths: Vec<Vec<Seg>>, half: f32) {
        let navy = self.navy().alpha(0.9);
        batch(
            &mut self.out,
            paths.clone(),
            None,
            Some(navy),
            2.0 * half + 1.1,
        );
        batch(
            &mut self.out,
            paths,
            None,
            Some(Paint::rgb(1.0, 1.0, 1.0)),
            2.0 * half,
        );
    }

    // ---------------------------------------------------------- headpiece

    /// Gothic headpiece: a screen of cusped lights under a shallow
    /// segmental hood mould, foiled flowers in the spandrels, square
    /// stops at the springing, a vine up one jamb (upstream
    /// `window` with kind=headpiece, branch=screen).
    pub(crate) fn headpiece(&mut self, rect: Rect, rng: &mut Rng) {
        if rect.w < 40.0 || rect.h < 30.0 {
            return;
        }
        let navy = self.navy();
        let cx = rect.x + rect.w / 2.0;
        let lights = ((rect.w / 46.0).round() as usize).clamp(3, 8);
        let lw = rect.w / lights as f32;
        let bar = (lw * 0.09).clamp(1.6, 3.4); // half the mullion
        let rise = (rect.w * 0.055).min(rect.h * 0.24); // segmental arch
        let band = (rect.h * 0.085).clamp(3.5, 7.0); // hood roll depth
        let spring_y = rect.y + band + rise;
        // Inner arch line (underside of the hood), y at position x.
        let arch_y = |x: f32| {
            let u = ((x - cx) / (rect.w / 2.0)).clamp(-1.0, 1.0);
            rect.y + band + rise * u * u
        };
        let arch_pts = |dy: f32| -> Vec<Pt> {
            (0..=6)
                .map(|i| {
                    let x = rect.x + rect.w * i as f32 / 6.0;
                    Pt::new(x, arch_y(x) + dy)
                })
                .collect()
        };

        // Hood roll: pale shaded band between outer and inner arch,
        // jambs carried down to the sill at both ends.
        let mut roll = curve_path(&arch_pts(-band));
        roll.push(Seg::Line(Pt::new(rect.right(), spring_y)));
        roll.push(Seg::Line(Pt::new(rect.right(), rect.bottom())));
        roll.push(Seg::Line(Pt::new(rect.right() - band * 0.8, rect.bottom())));
        roll.push(Seg::Line(Pt::new(
            rect.right() - band * 0.8,
            spring_y - band * 0.4,
        )));
        let inner_rev: Vec<Pt> = arch_pts(0.0).into_iter().rev().collect();
        roll.extend(curve_path(&inner_rev).into_iter().skip(1));
        roll.push(Seg::Line(Pt::new(
            rect.x + band * 0.8,
            spring_y - band * 0.4,
        )));
        roll.push(Seg::Line(Pt::new(rect.x + band * 0.8, rect.bottom())));
        roll.push(Seg::Line(Pt::new(rect.x, rect.bottom())));
        roll.push(Seg::Close);
        self.out
            .push(Shape::filled(roll, self.pal.tone(0.90).alpha(0.85)));
        // Roll shading: a mid-tone line hugging the inner arch.
        self.out.push(Shape::stroked(
            curve_path(&arch_pts(-band * 0.45)),
            self.pal.tone(0.72).alpha(0.5),
            band * 0.4,
        ));
        // Orders: outer hood line heavy, inner lines delicate.
        let orders = vec![
            curve_path(&arch_pts(-band)),
            vec![
                Seg::Move(Pt::new(rect.x, spring_y - band)),
                Seg::Line(Pt::new(rect.x, rect.bottom())),
            ],
            vec![
                Seg::Move(Pt::new(rect.right(), spring_y - band)),
                Seg::Line(Pt::new(rect.right(), rect.bottom())),
            ],
        ];
        batch(&mut self.out, orders, None, Some(navy.alpha(0.9)), 0.9);
        let inner_orders = vec![
            curve_path(&arch_pts(0.0)),
            vec![
                Seg::Move(Pt::new(rect.x + band * 0.8, spring_y)),
                Seg::Line(Pt::new(rect.x + band * 0.8, rect.bottom())),
            ],
            vec![
                Seg::Move(Pt::new(rect.right() - band * 0.8, spring_y)),
                Seg::Line(Pt::new(rect.right() - band * 0.8, rect.bottom())),
            ],
        ];
        batch(
            &mut self.out,
            inner_orders,
            None,
            Some(navy.alpha(0.75)),
            0.55,
        );

        // Mullions first, as white stone bars: the lights painted
        // over them bury the bars' round caps and leave a navy
        // hairline edging each light.
        let head_h = (lw * 0.92).min(rect.h * 0.46);
        let head_top = spring_y + (rect.h * 0.07).clamp(4.0, 10.0);
        let mullions: Vec<Vec<Seg>> = (1..lights)
            .map(|i| {
                let x = rect.x + i as f32 * lw;
                vec![
                    Seg::Move(Pt::new(x, rect.bottom() - bar)),
                    Seg::Line(Pt::new(x, head_top)),
                ]
            })
            .collect();
        self.bars(mullions, bar * 0.95);

        // The screen of lights.
        let tone = rng.range(0.32, 0.46);
        for i in 0..lights {
            let x0 = rect.x + i as f32 * lw + bar;
            let x1 = rect.x + (i + 1) as f32 * lw - bar;
            let path = cusped_light(x0, x1, head_top, head_h, rect.bottom());
            self.opening(&path, tone + rng.sym(0.03), rng);
        }

        // Spandrel flowers between the heads, alternating ink and
        // copper quatrefoils where they fit under the arch.
        let fr = (lw * 0.17).clamp(3.5, 9.0);
        let mut foil_outlines = Vec::new();
        for i in 1..lights {
            let x = rect.x + i as f32 * lw;
            let y = head_top - fr * 0.55;
            if y - fr < arch_y(x) + 1.5 {
                continue;
            }
            let col = if i % 2 == 0 {
                self.pal.accent.shade(-0.05)
            } else {
                self.pal.tone(0.34)
            };
            let foil = foiled_path(Pt::new(x, y), fr, 4);
            foil_outlines.push(foil.clone());
            self.out.push(Shape::filled(foil, col));
            self.out.push(Shape::filled(
                dot_path(Pt::new(x, y), fr * 0.16),
                if i % 2 == 0 {
                    self.pal.tone(0.3)
                } else {
                    self.pal.accent
                },
            ));
        }

        batch(
            &mut self.out,
            foil_outlines,
            None,
            Some(navy.alpha(0.55)),
            0.45,
        );

        // Square stops at the springing.
        let q = (band * 0.8).clamp(3.0, 5.0);
        for x in [rect.x, rect.right()] {
            let sq = vec![
                Seg::Move(Pt::new(x - q, spring_y - q)),
                Seg::Line(Pt::new(x + q, spring_y - q)),
                Seg::Line(Pt::new(x + q, spring_y + q)),
                Seg::Line(Pt::new(x - q, spring_y + q)),
                Seg::Close,
            ];
            let col = if rng.chance(0.4) {
                self.pal.accent.shade(-0.1)
            } else {
                self.pal.tone(0.3)
            };
            filled_stroked(&mut self.out, sq, col, navy.alpha(0.9), 0.6);
        }

        // Sill.
        self.out.push(Shape::stroked(
            vec![
                Seg::Move(Pt::new(rect.x - q * 0.4, rect.bottom())),
                Seg::Line(Pt::new(rect.right() + q * 0.4, rect.bottom())),
            ],
            navy.alpha(0.9),
            1.1,
        ));

        self.jamb_vine(rect, spring_y, band, rng);
    }

    /// A vine twining up one jamb: navy stem, small filled leaves,
    /// a tendril curl at the springing (upstream `vine_passes`,
    /// front passes only).
    fn jamb_vine(&mut self, rect: Rect, spring_y: f32, band: f32, rng: &mut Rng) {
        let side = if rng.chance(0.5) { -1.0 } else { 1.0 };
        let jamb_x = if side < 0.0 {
            rect.x + band * 0.4
        } else {
            rect.right() - band * 0.4
        };
        let inward = -side;
        let top = spring_y + 4.0;
        let h = rect.bottom() - top;
        if h < 24.0 {
            return;
        }
        let at = |t: f32| {
            Pt::new(
                jamb_x + inward * (5.0 + (t * TAU * 1.6).sin() * 2.6),
                rect.bottom() - t * h,
            )
        };
        let pts: Vec<Pt> = (0..=10).map(|i| at(i as f32 / 10.0)).collect();
        self.out.push(Shape::stroked(
            curve_path(&pts),
            self.pal.tone(0.14).alpha(0.9),
            1.2,
        ));
        for i in 0..4 {
            let t = 0.16 + 0.72 * i as f32 / 4.0;
            let base = at(t);
            let dir = if i % 2 == 0 { inward } else { -inward * 0.4 };
            let tip = base.add(Pt::new(dir * 13.0, -7.0));
            let col = self.pal.tone(if i % 2 == 0 { 0.3 } else { 0.42 });
            let navy = self.navy().alpha(0.5);
            let axis = tip.sub(base);
            let side = Pt::new(-axis.y, axis.x).norm().scale(4.2);
            let mid = base.add(axis.scale(0.5));
            let leaf = vec![
                Seg::Move(base),
                Seg::Cubic(
                    mid.add(side),
                    tip.sub(axis.scale(0.25)).add(side.scale(0.4)),
                    tip,
                ),
                Seg::Cubic(
                    tip.sub(axis.scale(0.25)).sub(side.scale(0.4)),
                    mid.sub(side),
                    base,
                ),
                Seg::Close,
            ];
            filled_stroked(&mut self.out, leaf, col, navy, 0.45);
        }
        let c = Pt::new(jamb_x + inward * 7.0, top - 3.0);
        let spiral: Vec<Pt> = (0..=12)
            .map(|i| {
                let t = i as f32 / 12.0;
                polar(c, 5.5 * (1.0 - t * 0.75), t * TAU * 1.5 + side)
            })
            .collect();
        self.out.push(Shape::stroked(
            curve_path(&spiral),
            self.pal.tone(0.2).alpha(0.85),
            0.7,
        ));
    }

    // ---------------------------------------------------------- rose

    /// Rose window (upstream `rose`): washed sector lights between
    /// white spoke bars, a foiled eye, rim orders, copper boss.
    /// Not wired into `grow` yet (it used to overlap the headpiece's
    /// centre light); ready for grow to place as an ornament.
    #[allow(dead_code)]
    pub(crate) fn rose_window(&mut self, c: Pt, r: f32, rng: &mut Rng) {
        let navy = self.navy();
        let n = 8usize;
        let bar = (r * 0.055).clamp(0.9, 2.6);
        let ro = r - 1.5 * bar;
        let re = r * 0.24;
        let tone = rng.range(0.32, 0.44);
        for k in 0..n {
            let a0 = k as f32 / n as f32 * TAU;
            let a1 = (k + 1) as f32 / n as f32 * TAU;
            let g0 = bar / (re + bar);
            let g1 = bar / ro;
            let mut path = vec![Seg::Move(polar(c, re + bar, a0 + g0))];
            path.push(Seg::Line(polar(c, ro, a0 + g1)));
            arc_to(&mut path, c, ro, a0 + g1, a1 - g1);
            path.push(Seg::Line(polar(c, re + bar, a1 - g0)));
            arc_to(&mut path, c, re + bar, a1 - g0, a0 + g0);
            path.push(Seg::Close);
            self.opening(&path, tone + rng.sym(0.03), rng);
        }
        let spokes: Vec<Vec<Seg>> = (0..n)
            .map(|k| {
                let a = k as f32 / n as f32 * TAU;
                vec![
                    Seg::Move(polar(c, re - bar * 0.4, a)),
                    Seg::Line(polar(c, ro + bar * 0.4, a)),
                ]
            })
            .collect();
        self.bars(spokes, bar * 0.8);
        let eye = foiled_path(c, re - bar * 0.6, 6);
        self.opening(&eye, tone - 0.05, rng);
        self.out.push(Shape::filled(
            circle_path(c, (re * 0.3).max(bar)),
            self.pal.accent.shade(-0.05),
        ));
        batch(
            &mut self.out,
            vec![circle_path(c, r), circle_path(c, r + 1.2 * bar)],
            None,
            Some(navy.alpha(0.9)),
            0.8,
        );
        self.out.push(Shape::stroked(
            circle_path(c, ro + bar * 0.7),
            navy.alpha(0.7),
            0.55,
        ));
    }

    // ---------------------------------------------------------- glassware

    /// One vessel upright in disc `(c, r)`: pale glass, navy outline,
    /// liquid at tone 0.38..0.5 (copper one time in six), bubbles,
    /// a white highlight. Kinds after upstream chemistry figures.
    fn vessel(&mut self, c: Pt, r: f32, kind: usize, rng: &mut Rng) {
        let navy = self.navy();
        let base = c.y + r * 0.92;
        let top = c.y - r * 0.92;
        let h = base - top;
        let (outline, liquid, mouth) = match kind % 5 {
            0 => {
                // Conical (Erlenmeyer) flask.
                let neck = r * 0.20;
                let foot = r * 0.62;
                let shoulder = top + h * 0.34;
                let lvl = base - h * rng.range(0.28, 0.46);
                let w_at = |y: f32| {
                    if y <= shoulder {
                        neck
                    } else {
                        neck + (foot - neck) * (y - shoulder) / (base - shoulder)
                    }
                };
                (
                    vec![
                        Seg::Move(Pt::new(c.x - neck, top)),
                        Seg::Line(Pt::new(c.x + neck, top)),
                        Seg::Line(Pt::new(c.x + neck, shoulder)),
                        Seg::Line(Pt::new(c.x + foot, base)),
                        Seg::Line(Pt::new(c.x - foot, base)),
                        Seg::Line(Pt::new(c.x - neck, shoulder)),
                        Seg::Close,
                    ],
                    vec![
                        Seg::Move(Pt::new(c.x - w_at(lvl) + 1.0, lvl)),
                        Seg::Line(Pt::new(c.x + w_at(lvl) - 1.0, lvl)),
                        Seg::Line(Pt::new(c.x + foot - 1.0, base - 1.0)),
                        Seg::Line(Pt::new(c.x - foot + 1.0, base - 1.0)),
                        Seg::Close,
                    ],
                    neck,
                )
            }
            1 => {
                // Round-bottom flask.
                let neck = r * 0.19;
                let br = r * 0.60;
                let bc = Pt::new(c.x, base - br);
                let lvl = bc.y + br * rng.range(-0.15, 0.35);
                let half = (br * br - (lvl - bc.y) * (lvl - bc.y)).max(1.0).sqrt();
                let a = half.atan2(bc.y - lvl); // right liquid corner, polar
                let mut outline = vec![
                    Seg::Move(Pt::new(c.x - neck, top)),
                    Seg::Line(Pt::new(c.x + neck, top)),
                    Seg::Line(Pt::new(c.x + neck, bc.y - br * 0.82)),
                ];
                let start = (neck / br).asin();
                arc_to(&mut outline, bc, br, start, TAU - start);
                outline.push(Seg::Line(Pt::new(c.x - neck, top)));
                outline.push(Seg::Close);
                let mut liquid = vec![
                    Seg::Move(Pt::new(c.x - half + 1.0, lvl)),
                    Seg::Line(Pt::new(c.x + half - 1.0, lvl)),
                ];
                arc_to(&mut liquid, bc, br - 1.0, a, TAU - a);
                liquid.push(Seg::Close);
                (outline, liquid, neck)
            }
            2 => {
                // Beaker with a spout lip.
                let w = r * 0.52;
                let lvl = base - h * rng.range(0.3, 0.55);
                (
                    vec![
                        Seg::Move(Pt::new(c.x - w - r * 0.10, top)),
                        Seg::Line(Pt::new(c.x + w, top)),
                        Seg::Line(Pt::new(c.x + w * 0.92, base)),
                        Seg::Line(Pt::new(c.x - w * 0.92, base)),
                        Seg::Line(Pt::new(c.x - w, top + h * 0.10)),
                        Seg::Close,
                    ],
                    vec![
                        Seg::Move(Pt::new(c.x - w + 2.0, lvl)),
                        Seg::Line(Pt::new(c.x + w - 2.0, lvl)),
                        Seg::Line(Pt::new(c.x + w * 0.92 - 1.0, base - 1.0)),
                        Seg::Line(Pt::new(c.x - w * 0.92 + 1.0, base - 1.0)),
                        Seg::Close,
                    ],
                    w,
                )
            }
            3 => {
                // Test tube.
                let w = r * 0.30;
                let bc = Pt::new(c.x, base - w);
                let lvl = top + h * rng.range(0.45, 0.65);
                let mut outline = vec![
                    Seg::Move(Pt::new(c.x - w, top)),
                    Seg::Line(Pt::new(c.x + w, top)),
                    Seg::Line(Pt::new(c.x + w, bc.y)),
                ];
                arc_to(&mut outline, bc, w, PI / 2.0, PI * 1.5);
                outline.push(Seg::Close);
                let mut liquid = vec![
                    Seg::Move(Pt::new(c.x - w + 1.0, lvl)),
                    Seg::Line(Pt::new(c.x + w - 1.0, lvl)),
                    Seg::Line(Pt::new(c.x + w - 1.0, bc.y)),
                ];
                arc_to(&mut liquid, bc, w - 1.0, PI / 2.0, PI * 1.5);
                liquid.push(Seg::Close);
                (outline, liquid, w)
            }
            _ => {
                // Volumetric flask: bulb + long neck.
                let neck = r * 0.15;
                let br = r * 0.52;
                let bc = Pt::new(c.x, base - br);
                let mut outline = vec![
                    Seg::Move(Pt::new(c.x - neck, top)),
                    Seg::Line(Pt::new(c.x + neck, top)),
                    Seg::Line(Pt::new(c.x + neck, bc.y - br * 0.85)),
                ];
                let start = (neck / br).asin();
                arc_to(&mut outline, bc, br, start, TAU - start);
                outline.push(Seg::Line(Pt::new(c.x - neck, top)));
                outline.push(Seg::Close);
                let mut liquid = vec![
                    Seg::Move(Pt::new(c.x - br + 1.0, bc.y)),
                    Seg::Line(Pt::new(c.x + br - 1.0, bc.y)),
                ];
                arc_to(&mut liquid, bc, br - 1.0, PI / 2.0, PI * 1.5);
                liquid.push(Seg::Close);
                (outline, liquid, neck)
            }
        };
        self.out.push(Shape::filled(
            outline.clone(),
            self.pal.tone(0.93).alpha(0.55),
        ));
        let liquid_col = if rng.chance(1.0 / 6.0) {
            self.pal.accent.shade(-0.02)
        } else {
            self.pal.tone(rng.range(0.38, 0.5))
        };
        self.out.push(Shape::filled(liquid, liquid_col.alpha(0.92)));
        let bubbles: Vec<Vec<Seg>> = (0..3)
            .map(|_| {
                dot_path(
                    Pt::new(
                        c.x + rng.range(-0.3, 0.3) * r,
                        base - rng.range(0.06, 0.34) * h,
                    ),
                    rng.range(1.2, 2.8),
                )
            })
            .collect();
        batch(
            &mut self.out,
            bubbles,
            Some(Paint::rgb(1.0, 1.0, 1.0).alpha(0.65)),
            None,
            0.0,
        );
        self.out.push(Shape::stroked(
            vec![
                Seg::Move(Pt::new(c.x - mouth * 0.55, top + h * 0.12)),
                Seg::Cubic(
                    Pt::new(c.x - r * 0.42, top + h * 0.45),
                    Pt::new(c.x - r * 0.40, top + h * 0.7),
                    Pt::new(c.x - r * 0.30, base - h * 0.12),
                ),
            ],
            Paint::rgb(1.0, 1.0, 1.0).alpha(0.45),
            1.7,
        ));
        self.out
            .push(Shape::stroked(outline, navy.alpha(0.9), 0.85));
        filled_stroked(
            &mut self.out,
            ellipse_path(Pt::new(c.x, top), mouth, (mouth * 0.22).max(1.2), 0.0),
            self.pal.tone(0.88).alpha(0.8),
            navy.alpha(0.8),
            0.6,
        );
    }

    /// Chemistry ornament: glassware, ball-and-stick molecules,
    /// atoms, benzene (upstream chemistry figures, upright with
    /// paper around them).
    pub(crate) fn molecule(&mut self, c: Pt, r: f32, rng: &mut Rng) {
        let navy = self.navy();
        match rng.usize(20) {
            0..=6 => self.vessel(c, r, rng.usize(5), rng),
            7..=12 => {
                // Ball-and-stick: centre atom, arms at jittered
                // angles, balls in ink tones with one copper.
                let arms = 3 + rng.usize(2);
                let a0 = rng.range(0.0, TAU);
                let mut bonds = Vec::new();
                let mut balls: Vec<(Pt, f32, Paint)> = Vec::new();
                for i in 0..arms {
                    let a = a0 + i as f32 / arms as f32 * TAU + rng.sym(0.35);
                    let p = polar(c, r * rng.range(0.62, 0.85), a);
                    bonds.push(vec![Seg::Move(c), Seg::Line(p)]);
                    let col = if i == 0 {
                        self.pal.accent.shade(-0.05)
                    } else if i % 2 == 0 {
                        self.pal.tone(0.24)
                    } else {
                        self.pal.tone(0.46)
                    };
                    balls.push((p, r * rng.range(0.20, 0.30), col));
                }
                batch(&mut self.out, bonds, None, Some(navy.alpha(0.85)), 1.6);
                balls.push((c, r * 0.34, self.pal.tone(0.32)));
                let mut highlights = Vec::new();
                let mut outlines = Vec::new();
                for (p, br, col) in balls {
                    outlines.push(circle_path(p, br));
                    self.out.push(Shape::filled(circle_path(p, br), col));
                    highlights.push(dot_path(
                        Pt::new(p.x - br * 0.35, p.y - br * 0.35),
                        br * 0.28,
                    ));
                }
                batch(&mut self.out, outlines, None, Some(navy.alpha(0.6)), 0.55);
                batch(
                    &mut self.out,
                    highlights,
                    Some(Paint::rgb(1.0, 1.0, 1.0).alpha(0.8)),
                    None,
                    0.0,
                );
            }
            13..=16 => {
                // Atom: three tilted orbits, copper nucleus.
                let rot = rng.range(0.0, PI);
                let orbits: Vec<Vec<Seg>> = (0..3)
                    .map(|i| ellipse_path(c, r * 0.95, r * 0.38, rot + i as f32 * PI / 3.0))
                    .collect();
                batch(&mut self.out, orbits, None, Some(navy.alpha(0.75)), 0.8);
                let electrons: Vec<Vec<Seg>> = (0..3)
                    .map(|i| {
                        let a = rot + i as f32 * PI / 3.0;
                        let t = rng.range(0.0, TAU);
                        let p = Pt::new(r * 0.95 * t.cos(), r * 0.38 * t.sin())
                            .rot(a)
                            .add(c);
                        dot_path(p, r * 0.09)
                    })
                    .collect();
                batch(
                    &mut self.out,
                    electrons,
                    Some(self.pal.tone(0.26)),
                    None,
                    0.0,
                );
                filled_stroked(
                    &mut self.out,
                    circle_path(c, r * 0.20),
                    self.pal.accent.shade(-0.05),
                    navy.alpha(0.6),
                    0.55,
                );
            }
            _ => {
                // Benzene ring: hexagon, inner circle, vertex balls.
                let rot = rng.range(0.0, TAU);
                let pts: Vec<Pt> = (0..6)
                    .map(|i| polar(c, r * 0.72, rot + i as f32 / 6.0 * TAU))
                    .collect();
                let mut ring = vec![Seg::Move(pts[0])];
                ring.extend(pts[1..].iter().map(|p| Seg::Line(*p)));
                ring.push(Seg::Close);
                self.out.push(Shape::stroked(ring, navy.alpha(0.9), 1.5));
                self.out.push(Shape::stroked(
                    circle_path(c, r * 0.44),
                    navy.alpha(0.7),
                    1.1,
                ));
                for (i, p) in pts.iter().enumerate() {
                    if i % 2 == 0 {
                        let col = if i == 0 {
                            self.pal.accent.shade(-0.05)
                        } else {
                            self.pal.tone(0.3)
                        };
                        filled_stroked(
                            &mut self.out,
                            circle_path(*p, r * 0.17),
                            col,
                            navy.alpha(0.6),
                            0.55,
                        );
                    }
                }
            }
        }
    }

    /// Glass theme ornament: the plant blown in glass — a vessel
    /// standing upright where the branch ends, sometimes an ampoule
    /// or a coil of capillary (upstream theme-glass; the stems,
    /// leaves and flowers themselves are `flora.rs`).
    pub(crate) fn glass_shard(&mut self, c: Pt, r: f32, rng: &mut Rng) {
        match rng.usize(10) {
            0..=6 => self.vessel(c, r, rng.usize(5), rng),
            7..=8 => {
                // Ampoule: sealed bulb at an angle, liquid low.
                let a = rng.range(-0.7, 0.7);
                let axis = Pt::new(a.sin(), -a.cos());
                let side = Pt::new(axis.y, -axis.x);
                let tip = c.add(axis.scale(r * 0.95));
                let bulb = c.sub(axis.scale(r * 0.35));
                let w = r * 0.34;
                let outline = vec![
                    Seg::Move(tip),
                    Seg::Cubic(
                        tip.sub(axis.scale(r * 0.3)).add(side.scale(w * 0.4)),
                        bulb.add(axis.scale(r * 0.35)).add(side.scale(w)),
                        bulb.add(side.scale(w)),
                    ),
                    Seg::Cubic(
                        bulb.sub(axis.scale(w * 1.1)).add(side.scale(w * 0.7)),
                        bulb.sub(axis.scale(w * 1.1)).sub(side.scale(w * 0.7)),
                        bulb.sub(side.scale(w)),
                    ),
                    Seg::Cubic(
                        bulb.add(axis.scale(r * 0.35)).sub(side.scale(w)),
                        tip.sub(axis.scale(r * 0.3)).sub(side.scale(w * 0.4)),
                        tip,
                    ),
                    Seg::Close,
                ];
                self.out.push(Shape::filled(
                    outline.clone(),
                    self.pal.tone(0.93).alpha(0.55),
                ));
                self.out.push(Shape::filled(
                    circle_path(bulb, w * 0.82),
                    if rng.chance(1.0 / 6.0) {
                        self.pal.accent.alpha(0.9)
                    } else {
                        self.pal.tone(0.44).alpha(0.9)
                    },
                ));
                self.out
                    .push(Shape::stroked(outline, self.navy().alpha(0.9), 0.85));
            }
            _ => {
                // Serpentine coil of capillary tubing.
                let pts: Vec<Pt> = (0..=18)
                    .map(|i| {
                        let t = i as f32 / 18.0;
                        Pt::new(
                            c.x + (t * 3.0 * TAU).sin() * r * 0.55,
                            c.y - r * 0.9 + t * r * 1.8,
                        )
                    })
                    .collect();
                let path = curve_path(&pts);
                self.out
                    .push(Shape::stroked(path.clone(), self.navy().alpha(0.85), 3.6));
                self.out
                    .push(Shape::stroked(path.clone(), self.pal.tone(0.9), 2.4));
                self.out
                    .push(Shape::stroked(path, self.pal.tone(0.45).alpha(0.55), 1.4));
            }
        }
    }

    /// Math figure (upstream florilegium-figures.lua): Maurer rose,
    /// hypotrochoid, Lissajous, polyhedron, knot, Apollonian
    /// gasket, Koch, Hilbert, Vogel, chords. No plant.
    pub(crate) fn math_figure(&mut self, c: Pt, r: f32, rng: &mut Rng) {
        let navy = self.navy();
        let line = |p: &mut Self, pts: &[Pt], col: Paint, w: f32| {
            if pts.len() > 1 {
                p.out.push(Shape::stroked(curve_path(pts), col, w));
            }
        };
        match rng.usize(10) {
            0 => {
                // Maurer rose r=sin(k theta), d-degree steps
                let k = *rng.pick(&[2.0f32, 3.0, 4.0, 5.0, 6.0]);
                let d = *rng.pick(&[29.0f32, 47.0, 71.0, 97.0, 121.0]) * PI / 180.0;
                let pts: Vec<Pt> = (0..=180)
                    .map(|i| {
                        let t = i as f32 * d;
                        let rr = r * (k * t).sin();
                        Pt::new(c.x + rr * t.cos(), c.y + rr * t.sin())
                    })
                    .collect();
                line(self, &pts, navy.alpha(0.8), 0.7);
            }
            1 => {
                // hypotrochoid
                let (a, b, h) = (
                    rng.range(3.0, 7.0),
                    rng.range(1.0, 3.0),
                    rng.range(0.4, 0.9),
                );
                let pts: Vec<Pt> = (0..=220)
                    .map(|i| {
                        let t = i as f32 / 220.0 * TAU * 4.0;
                        Pt::new(
                            c.x + r
                                * 0.85
                                * ((1.0 - b / a) * t.cos() + h * b / a * ((a - b) / b * t).cos()),
                            c.y + r
                                * 0.85
                                * ((1.0 - b / a) * t.sin() - h * b / a * ((a - b) / b * t).sin()),
                        )
                    })
                    .collect();
                line(self, &pts, self.pal.tone(0.3).alpha(0.85), 0.7);
            }
            2 => {
                // Lissajous
                let (a, b) = (rng.range(2.0, 5.0).round(), rng.range(2.0, 5.0).round());
                let ph = rng.range(0.0, PI);
                let pts: Vec<Pt> = (0..=180)
                    .map(|i| {
                        let t = i as f32 / 180.0 * TAU;
                        Pt::new(
                            c.x + r * 0.9 * (a * t + ph).sin(),
                            c.y + r * 0.9 * (b * t).sin(),
                        )
                    })
                    .collect();
                line(self, &pts, navy.alpha(0.8), 0.8);
            }
            3 => self.crystal(c, r * 0.9, rng), // polyhedron
            4 => {
                // torus knot projection
                let (a, b) = (rng.range(2.0, 4.0).round(), rng.range(3.0, 7.0).round());
                let pts: Vec<Pt> = (0..=200)
                    .map(|i| {
                        let t = i as f32 / 200.0 * TAU;
                        let rr = r * (0.62 + 0.3 * (b * t).cos());
                        Pt::new(c.x + rr * (a * t).cos(), c.y + rr * (a * t).sin())
                    })
                    .collect();
                line(self, &pts, self.pal.tone(0.22).alpha(0.9), 1.1);
            }
            5 => {
                // Apollonian gasket: tangent circles
                fn pack(p: &mut Painter, c: Pt, r: f32, depth: i32, rng: &mut Rng) {
                    if depth == 0 || r < 2.5 {
                        return;
                    }
                    p.out
                        .push(Shape::stroked(circle_path(c, r), p.navy().alpha(0.75), 0.7));
                    let a = rng.range(0.0, TAU);
                    for k in 0..3 {
                        let ang = a + k as f32 * TAU / 3.0;
                        pack(
                            p,
                            Pt::new(c.x + r * 0.52 * ang.cos(), c.y + r * 0.52 * ang.sin()),
                            r * 0.46,
                            depth - 1,
                            rng,
                        );
                    }
                }
                pack(self, c, r * 0.95, 3, rng);
            }
            6 => {
                // Koch snowflake level 3
                fn koch(pts: &mut Vec<Pt>, a: Pt, b: Pt, depth: i32) {
                    if depth == 0 {
                        pts.push(b);
                        return;
                    }
                    let d = b.sub(a);
                    let p1 = a.add(d.scale(1.0 / 3.0));
                    let p2 = a.add(d.scale(2.0 / 3.0));
                    let mid = p1.add(
                        Pt::new(d.x * 0.5 - d.y * 0.2887, d.y * 0.5 + d.x * 0.2887)
                            .scale(1.0 / 3.0),
                    );
                    // apex: rotate (p2-p1) by -60deg about p1 (outward for CCW tri)
                    let v = p2.sub(p1);
                    let apex = Pt::new(
                        p1.x + v.x * 0.5 + v.y * 0.866,
                        p1.y + v.y * 0.5 - v.x * 0.866,
                    );
                    let _ = mid;
                    koch(pts, a, p1, depth - 1);
                    koch(pts, p1, apex, depth - 1);
                    koch(pts, apex, p2, depth - 1);
                    koch(pts, p2, b, depth - 1);
                }
                let tri: Vec<Pt> = (0..3)
                    .map(|i| polar(c, r * 0.95, i as f32 * TAU / 3.0))
                    .collect();
                let mut pts = vec![tri[0]];
                for i in 0..3 {
                    koch(&mut pts, tri[i], tri[(i + 1) % 3], 3);
                }
                let mut path = vec![Seg::Move(pts[0])];
                path.extend(pts[1..].iter().map(|q| Seg::Line(*q)));
                path.push(Seg::Close);
                self.out.push(Shape::stroked(path, navy.alpha(0.85), 0.8));
            }
            7 => {
                // Hilbert curve order 4
                fn hilb(
                    n: i32,
                    mut x: f32,
                    mut y: f32,
                    xi: f32,
                    xj: f32,
                    yi: f32,
                    yj: f32,
                    pts: &mut Vec<Pt>,
                ) {
                    if n == 0 {
                        pts.push(Pt::new(x + (xi + yi) / 2.0, y + (xj + yj) / 2.0));
                        return;
                    }
                    hilb(n - 1, x, y, yi / 2.0, yj / 2.0, xi / 2.0, xj / 2.0, pts);
                    hilb(
                        n - 1,
                        x + xi / 2.0,
                        y + xj / 2.0,
                        xi / 2.0,
                        xj / 2.0,
                        yi / 2.0,
                        yj / 2.0,
                        pts,
                    );
                    hilb(
                        n - 1,
                        x + xi / 2.0 + yi / 2.0,
                        y + xj / 2.0 + yj / 2.0,
                        xi / 2.0,
                        xj / 2.0,
                        yi / 2.0,
                        yj / 2.0,
                        pts,
                    );
                    hilb(
                        n - 1,
                        x + xi / 2.0 + yi,
                        y + xj / 2.0 + yj,
                        -yi / 2.0,
                        -yj / 2.0,
                        -xi / 2.0,
                        -xj / 2.0,
                        pts,
                    );
                    let _ = (&mut x, &mut y);
                }
                let mut pts = Vec::new();
                hilb(
                    4,
                    c.x - r * 0.9,
                    c.y - r * 0.9,
                    r * 1.8,
                    0.0,
                    0.0,
                    r * 1.8,
                    &mut pts,
                );
                let mut path = vec![Seg::Move(pts[0])];
                path.extend(pts[1..].iter().map(|q| Seg::Line(*q)));
                self.out
                    .push(Shape::stroked(path, self.pal.tone(0.28).alpha(0.9), 0.9));
            }
            8 => {
                // Vogel sunflower: golden-angle dots
                let n = 90;
                let mut dots = Vec::new();
                for i in 0..n {
                    let t = i as f32;
                    let a = t * 2.39996;
                    let rr = r * 0.95 * (t / n as f32).sqrt();
                    dots.push(dot_path(
                        Pt::new(c.x + rr * a.cos(), c.y + rr * a.sin()),
                        (r * 0.045).max(0.8),
                    ));
                }
                batch(&mut self.out, dots, Some(self.pal.tone(0.3)), None, 0.0);
            }
            _ => {
                // modular chords k -> m k mod n
                let n = 36;
                let m = *rng.pick(&[2.0f32, 3.0, 4.0, 5.0]);
                let mut chords = Vec::new();
                for k in 0..n {
                    let a = k as f32 / n as f32 * TAU;
                    let b = (k as f32 * m) % n as f32 / n as f32 * TAU;
                    chords.push(vec![
                        Seg::Move(Pt::new(c.x + r * 0.95 * a.cos(), c.y + r * 0.95 * a.sin())),
                        Seg::Line(Pt::new(c.x + r * 0.95 * b.cos(), c.y + r * 0.95 * b.sin())),
                    ]);
                }
                batch(&mut self.out, chords, None, Some(navy.alpha(0.55)), 0.55);
                self.out.push(Shape::stroked(
                    circle_path(c, r * 0.95),
                    navy.alpha(0.8),
                    0.8,
                ));
            }
        }
    }

    /// Math glyph drawn as strokes (upstream TeX glyphs: integral,
    /// sum, pi, infinity, sqrt, delta, phi, partial, approx...).
    pub(crate) fn math_glyph(&mut self, c: Pt, r: f32, rng: &mut Rng) {
        let col = if rng.chance(0.15) {
            self.pal.accent.shade(-0.05)
        } else {
            self.pal.tone(*rng.pick(&[0.06f32, 0.1, 0.22, 0.35, 0.5]))
        };
        let w = (r * 0.14).clamp(0.7, 2.2);
        let seg = |pts: &[(f32, f32)]| -> Vec<Seg> {
            let mut v = vec![Seg::Move(Pt::new(c.x + pts[0].0 * r, c.y + pts[0].1 * r))];
            v.extend(
                pts[1..]
                    .iter()
                    .map(|q| Seg::Line(Pt::new(c.x + q.0 * r, c.y + q.1 * r))),
            );
            v
        };
        let paths: Vec<Vec<Seg>> = match rng.usize(12) {
            0 => vec![curve_path(
                &[
                    (0.35, -0.9),
                    (-0.3, -0.5),
                    (0.3, 0.0),
                    (-0.3, 0.5),
                    (-0.35, 0.9),
                ]
                .iter()
                .map(|q| Pt::new(c.x + q.0 * r, c.y + q.1 * r))
                .collect::<Vec<_>>(),
            )], // integral
            1 => vec![seg(&[
                (0.6, -0.8),
                (-0.5, -0.8),
                (0.1, 0.0),
                (-0.5, 0.8),
                (0.6, 0.8),
            ])], // sum
            2 => vec![
                seg(&[(-0.7, -0.55), (0.7, -0.55)]),
                seg(&[(-0.4, -0.55), (-0.45, 0.8)]),
                seg(&[(0.4, -0.55), (0.45, 0.8)]),
            ], // pi
            3 => vec![
                ellipse_path(Pt::new(c.x - r * 0.38, c.y), r * 0.42, r * 0.3, 0.5),
                ellipse_path(Pt::new(c.x + r * 0.38, c.y), r * 0.42, r * 0.3, -0.5),
            ], // infinity
            4 => vec![seg(&[
                (-0.8, 0.2),
                (-0.45, 0.2),
                (-0.2, 0.8),
                (0.25, -0.85),
                (0.85, -0.85),
            ])], // sqrt
            5 => vec![seg(&[
                (0.0, -0.85),
                (-0.75, 0.75),
                (0.75, 0.75),
                (0.0, -0.85),
            ])], // delta
            6 => vec![
                ellipse_path(c, r * 0.5, r * 0.75, 0.0),
                seg(&[(0.0, -0.95), (0.0, 0.95)]),
            ], // phi
            7 => vec![curve_path(
                &[
                    (0.45, 0.85),
                    (-0.5, 0.6),
                    (-0.55, -0.3),
                    (0.1, -0.8),
                    (0.55, -0.35),
                    (0.0, 0.05),
                    (-0.45, 0.05),
                ]
                .iter()
                .map(|q| Pt::new(c.x + q.0 * r, c.y + q.1 * r))
                .collect::<Vec<_>>(),
            )], // partial
            8 => vec![
                curve_path(
                    &[(-0.8, -0.3), (-0.3, -0.65), (0.3, -0.0), (0.8, -0.35)]
                        .iter()
                        .map(|q| Pt::new(c.x + q.0 * r, c.y + q.1 * r))
                        .collect::<Vec<_>>(),
                ),
                curve_path(
                    &[(-0.8, 0.35), (-0.3, 0.0), (0.3, 0.65), (0.8, 0.3)]
                        .iter()
                        .map(|q| Pt::new(c.x + q.0 * r, c.y + q.1 * r))
                        .collect::<Vec<_>>(),
                ),
            ], // approx
            9 => vec![seg(&[
                (-0.65, 0.8),
                (-0.65, -0.8),
                (0.65, 0.8),
                (0.65, -0.8),
            ])], // N-ish / prod legs
            10 => vec![
                seg(&[(-0.7, -0.8), (0.7, -0.8)]),
                seg(&[(0.0, -0.8), (0.0, 0.8)]),
                seg(&[(-0.7, 0.8), (0.7, 0.8)]),
            ], // I / aleph-ish
            _ => vec![
                seg(&[(-0.6, 0.8), (0.0, -0.8), (0.6, 0.8)]),
                seg(&[(-0.35, 0.15), (0.35, 0.15)]),
            ], // lambda/A
        };
        batch(&mut self.out, paths, None, Some(col.alpha(0.92)), w);
    }

    /// Rising bubbles (chemistry filler).
    pub(crate) fn bubbles(&mut self, c: Pt, r: f32, rng: &mut Rng) {
        let n = rng.int(1, 3);
        let mut rings = Vec::new();
        let mut y = c.y + r;
        for i in 0..n {
            let br = r * (0.35 + 0.22 * i as f32);
            y -= br * 1.7;
            rings.push(circle_path(Pt::new(c.x + rng.sym(r * 0.3), y), br));
        }
        let navy = self.navy();
        batch(&mut self.out, rings, None, Some(navy.alpha(0.7)), 0.7);
    }

    // ---------------------------------------------------------- crystal

    /// Geometric crystal: a Platonic solid cut from flat facets,
    /// white seams, copper at the heart (upstream geometric theme:
    /// flat-shaded like cut stones, no wash or mottle).
    pub(crate) fn crystal(&mut self, c: Pt, r: f32, rng: &mut Rng) {
        let rot = rng.range(0.0, TAU);
        let (outer_n, inner_n, inner_r, inner_rot) = match rng.usize(3) {
            0 => (6, 6, 0.45, PI / 6.0), // octahedron-ish
            1 => (5, 5, 0.52, PI / 5.0), // icosahedron-ish
            _ => (6, 3, 0.5, 0.0),       // cube-ish
        };
        let outer: Vec<Pt> = (0..outer_n)
            .map(|i| polar(c, r, rot + i as f32 / outer_n as f32 * TAU))
            .collect();
        let inner: Vec<Pt> = (0..inner_n)
            .map(|i| {
                polar(
                    c,
                    r * inner_r,
                    rot + inner_rot + i as f32 / inner_n as f32 * TAU,
                )
            })
            .collect();
        let tones: Vec<Paint> = [0.24, 0.38, 0.52, 0.66, 0.44, 0.30]
            .iter()
            .map(|t| self.pal.tone(*t))
            .collect();
        let mut seams: Vec<Vec<Seg>> = Vec::new();
        let facet = |out: &mut Vec<Shape>, seams: &mut Vec<Vec<Seg>>, pts: &[Pt], k: usize| {
            let mut path = vec![Seg::Move(pts[0])];
            path.extend(pts[1..].iter().map(|p| Seg::Line(*p)));
            path.push(Seg::Close);
            seams.push(path.clone());
            out.push(Shape::filled(path, tones[k % tones.len()]));
        };
        for i in 0..outer_n {
            let a = outer[i];
            let b = outer[(i + 1) % outer_n];
            let mid_a = rot + (i as f32 + 0.5) / outer_n as f32 * TAU;
            let mut best = inner[0];
            let mut best_d = f32::MAX;
            for p in &inner {
                let d = p.dist(polar(c, r * inner_r, mid_a));
                if d < best_d {
                    best_d = d;
                    best = *p;
                }
            }
            facet(&mut self.out, &mut seams, &[a, b, best], i);
        }
        for i in 0..inner_n {
            let a = inner[i];
            let b = inner[(i + 1) % inner_n];
            facet(&mut self.out, &mut seams, &[a, b, c], i + 2);
        }
        batch(
            &mut self.out,
            seams,
            None,
            Some(Paint::rgb(1.0, 1.0, 1.0).alpha(0.9)),
            0.9,
        );
        let mut sil = vec![Seg::Move(outer[0])];
        sil.extend(outer[1..].iter().map(|p| Seg::Line(*p)));
        sil.push(Seg::Close);
        self.out
            .push(Shape::stroked(sil, self.navy().alpha(0.85), 0.8));
        self.out.push(Shape::filled(
            circle_path(c, (r * 0.09).max(1.4)),
            self.pal.accent.shade(-0.05),
        ));
    }
}

/// One screen light: jambs from the sill to the springing, then a
/// trefoil-cusped pointed head (centre lobe highest, side lobes
/// lower, cusps between). `head_top`/`head_h` place the head.
fn cusped_light(x0: f32, x1: f32, head_top: f32, head_h: f32, bottom: f32) -> Vec<Seg> {
    let cx = (x0 + x1) / 2.0;
    let hw = (x1 - x0) / 2.0;
    let spring = head_top + head_h;
    // Half-head profile (x in half-widths, y down from head_top in
    // head heights), apex to springing; mirrored for the other side.
    let half: [(f32, f32); 6] = [
        (0.0, 0.0),
        (0.32, 0.12),
        (0.54, 0.36), // centre lobe bulge
        (0.62, 0.54), // cusp pinch
        (0.88, 0.62), // side lobe
        (1.0, 1.0),
    ];
    let mut pts: Vec<Pt> = vec![Pt::new(x0, bottom), Pt::new(x0, spring)];
    for (fx, fy) in half.iter().rev().skip(1) {
        pts.push(Pt::new(cx - fx * hw, head_top + fy * head_h));
    }
    pts.push(Pt::new(cx, head_top));
    for (fx, fy) in half.iter().skip(1) {
        pts.push(Pt::new(cx + fx * hw, head_top + fy * head_h));
    }
    pts.push(Pt::new(x1, bottom));
    let mut path = curve_path(&pts);
    path.push(Seg::Close);
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    fn painter<'a>(pal: &'a Palette) -> Painter<'a> {
        Painter {
            out: Vec::new(),
            pal,
            theme: Theme::Species,
            lift: 0.0,
        }
    }

    fn bounds(shapes: &[Shape]) -> (f32, f32, f32, f32) {
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for sh in shapes {
            for seg in &sh.path {
                let pts: &[Pt] = match seg {
                    Seg::Move(p) | Seg::Line(p) => std::slice::from_ref(p),
                    Seg::Cubic(a, b, c) => {
                        // Control points may overshoot slightly; the
                        // endpoint is what must stay in bounds.
                        let _ = (a, b);
                        std::slice::from_ref(c)
                    }
                    Seg::Close => &[],
                };
                for p in pts {
                    x0 = x0.min(p.x);
                    y0 = y0.min(p.y);
                    x1 = x1.max(p.x);
                    y1 = y1.max(p.y);
                }
            }
        }
        (x0, y0, x1, y1)
    }

    #[test]
    fn foiled_path_reaches_its_circle() {
        for n in [3, 4, 5, 6, 8] {
            let path = foiled_path(Pt::new(50.0, 50.0), 20.0, n);
            let (x0, y0, x1, y1) = bounds(&[Shape::filled(path, Paint::rgb(0.0, 0.0, 0.0))]);
            // One lobe on top: apex at 30; width near the full 40.
            assert!(y0 > 29.0 && y0 < 34.0, "n={n} y0={y0}"); // apex is mid-cubic
            assert!(x1 - x0 > 30.0 && x1 - x0 < 40.6, "n={n} w={}", x1 - x0);
            assert!(y1 - y0 > 30.0 && y1 - y0 < 40.6, "n={n} h={}", y1 - y0);
        }
    }

    #[test]
    fn headpiece_stays_in_band_and_stays_lean() {
        let pal = Palette::new(&Options::default());
        for rect in [
            Rect::new(10.0, 10.0, 420.0, 150.0),
            Rect::new(12.0, 12.0, 162.0, 92.0),
        ] {
            let mut p = painter(&pal);
            p.headpiece(rect, &mut Rng::new(6));
            let (x0, y0, x1, y1) = bounds(&p.out);
            // Stops/sill/vine may kiss a few points past the band.
            assert!(x0 >= rect.x - 6.0 && x1 <= rect.right() + 6.0, "{x0}..{x1}");
            assert!(
                y0 >= rect.y - 1.0 && y1 <= rect.bottom() + 1.0,
                "{y0}..{y1}"
            );
            // Was 99 shapes for the wide band before the rewrite.
            assert!(p.out.len() < 75, "{} shapes", p.out.len());
        }
    }

    #[test]
    fn ornaments_stay_in_disc_and_stay_lean() {
        let pal = Palette::new(&Options::default());
        for seed in 0..40u64 {
            for which in 0..3 {
                let mut p = painter(&pal);
                let mut rng = Rng::new(seed * 7 + which);
                match which {
                    0 => p.molecule(Pt::new(50.0, 50.0), 25.0, &mut rng),
                    1 => p.glass_shard(Pt::new(50.0, 50.0), 25.0, &mut rng),
                    _ => p.crystal(Pt::new(50.0, 50.0), 25.0, &mut rng),
                }
                let (x0, y0, x1, y1) = bounds(&p.out);
                assert!(
                    x0 >= 22.0 && y0 >= 22.0 && x1 <= 78.0 && y1 <= 78.0,
                    "which={which} seed={seed} {x0},{y0}..{x1},{y1}"
                );
                assert!(p.out.len() <= 22, "which={which} {} shapes", p.out.len());
            }
        }
    }

    #[test]
    fn rose_is_lean() {
        let pal = Palette::new(&Options::default());
        let mut p = painter(&pal);
        p.rose_window(Pt::new(60.0, 60.0), 50.0, &mut Rng::new(6));
        assert!(p.out.len() < 45, "{} shapes", p.out.len());
    }
}
