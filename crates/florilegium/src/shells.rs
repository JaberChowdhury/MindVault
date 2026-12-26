//! Shells, ported from upstream florilegium-shell.lua +
//! florilegium-species.lua SHKINDS: Raup planispirals (ammonite /
//! nautilus: whorl bands tiling the disc, ribs forking or knobbed,
//! frilled septa on a mold, keel, flame stripes), bivalve valves
//! (scallop/cockle/mussel/clam/oyster: beak-tangent outline, ribs,
//! ears, ridges, layers, nacre inside), gastropods (whelk/turret/
//! topshell: coiled-tube whorls, canal, mouth, cords/ribs/nodes)
//! and the cowrie. Genome sampled per kind from upstream tables;
//! navy/pale tones, white highlights, delicate grouped linework.
use crate::visitors::*;
use crate::*;
use std::f32::consts::{PI, TAU};

#[allow(dead_code)] // modular asset helper, kept for new species/themes
pub(crate) fn col_of(pal: &Palette) -> Paint {
    pal.mid
}

/// Fit local (y-up) bounds into a disc of radius r at c: returns xf.
fn fit(c: Pt, r: f32, pts: &[(f32, f32)]) -> impl Fn(f32, f32) -> Pt {
    let (mut x0, mut x1, mut y0, mut y1) = (1e9f32, -1e9f32, 1e9f32, -1e9f32);
    for &(x, y) in pts {
        x0 = x0.min(x);
        x1 = x1.max(x);
        y0 = y0.min(y);
        y1 = y1.max(y);
    }
    let sc = (1.92 * r / (x1 - x0).max(1e-6)).min(1.92 * r / (y1 - y0).max(1e-6));
    let (mx, my) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    move |x, y| Pt::new(c.x + (x - mx) * sc, c.y - (y - my) * sc)
}
fn xpts(xf: &impl Fn(f32, f32) -> Pt, v: &[(f32, f32)]) -> Vec<Pt> {
    v.iter().map(|&(x, y)| xf(x, y)).collect()
}
fn ground_shell(rng: &mut Rng, table: &[(i32, u32)]) -> Ground {
    // 0 ink 1 pale(+.25) 2 dark(-.12) — shells use dt directly
    match wpick(rng, table) {
        1 => Ground {
            copper: false,
            dt: 0.25,
        },
        2 => Ground {
            copper: false,
            dt: -0.12,
        },
        _ => Ground {
            copper: false,
            dt: 0.0,
        },
    }
}

impl Painter<'_> {
    pub(crate) fn shell(&mut self, kind: usize, c: Pt, r: f32, rng: &mut Rng) {
        match kind % 6 {
            0 => self.planispiral(false, c, r, rng),
            1 => self.planispiral(true, c, r, rng),
            2 => self.bivalve(c, r, rng),
            3 => self.gastropod(0, c, r, rng), // whelk
            4 => self.cowrie(c, r, rng),
            _ => {
                // turret / topshell
                if rng.chance(0.5) {
                    self.gastropod(1, c, r, rng)
                } else {
                    self.gastropod(2, c, r, rng)
                }
            }
        }
    }

    // -------------------------------------------------------- planispiral
    fn planispiral(&mut self, nautilus: bool, c: Pt, r: f32, rng: &mut Rng) {
        let fine = r > 15.0;
        // genome
        let (g, mut t, whorls, w_exp, umb, sculpture, ribs, keel, preservation, broken) =
            if nautilus {
                (
                    ground_shell(rng, &[(1, 3), (0, 1)]),
                    rng.range(0.28, 0.42) - 0.04,
                    rng.range(3.0, 3.6),
                    rng.range(3.1, 3.6),
                    rng.range(0.02, 0.06),
                    0,
                    0,
                    0,
                    if rng.chance(1.0 / 7.0) { 3 } else { 0 },
                    false,
                )
            } else {
                let inv = wpick(rng, &[(0, 3), (1, 3), (2, 2)]); // evolute intermediate involute
                let (wh, we, um) = match inv {
                    0 => (
                        rng.range(5.0, 8.0),
                        rng.range(1.5, 1.9),
                        rng.range(0.30, 0.45),
                    ),
                    1 => (
                        rng.range(4.0, 6.0),
                        rng.range(1.8, 2.3),
                        rng.range(0.15, 0.30),
                    ),
                    _ => (
                        rng.range(3.5, 5.0),
                        rng.range(2.2, 3.0),
                        rng.range(0.02, 0.15),
                    ),
                };
                let sc = wpick(rng, &[(1, 4), (2, 3), (3, 2), (0, 1)]); // ribs branching tubercles smooth
                (
                    ground_shell(rng, &[(0, 3), (1, 2)]),
                    rng.range(0.28, 0.42) - 0.04,
                    wh,
                    we,
                    um,
                    sc,
                    if sc == 0 { 0 } else { rng.int(18, 48) },
                    wpick(rng, &[(0, 3), (1, 2), (2, 1)]), // none keel grooved
                    wpick(rng, &[(0, 3), (1, 3), (2, 1), (3, 1)]), // shell mold pyrite nacre
                    rng.chance(0.2),
                )
            };
        let mold = preservation == 1;
        let pyrite = preservation == 2;
        if g.dt > 0.0 {
            t = (t + 0.25).min(0.72);
        }
        if g.dt < 0.0 {
            t -= 0.12;
        }
        if mold {
            t = (t + 0.16).min(0.74);
        }
        if pyrite {
            t += 0.04;
        }
        let g = Ground {
            copper: pyrite,
            dt: 0.0,
        };
        let septa_kind = if mold {
            wpick(rng, &[(2, 3), (1, 1), (0, 1)])
        } else {
            0
        }; // ammonitic ceratitic goniatitic
        let y0 = (1.0 + umb) / (1.0 - umb);
        let sense = if rng.chance(0.5) { 1.0 } else { -1.0 };
        let ph = rng.range(20.0, 80.0).to_radians();
        let tm = if broken {
            -rng.range(40.0, 110.0).to_radians()
        } else {
            0.0
        };
        let tmin = tm - TAU * whorls;
        let rad = |th: f32, fr: f32| -> f32 { w_exp.powf(th / TAU) * (y0 - 1.0 + 2.0 * fr) };
        let pt = |th: f32, rr: f32| -> (f32, f32) {
            let a = ph + sense * th;
            (rr * a.cos(), rr * a.sin())
        };
        let vout = |th: f32, k: i32| -> f32 {
            if k == 0 {
                rad(th, 1.0)
            } else {
                rad(th + TAU, 0.0)
            }
        };
        struct Band {
            k: i32,
            t0: f32,
            t1: f32,
            th: Vec<f32>,
            i: Vec<(f32, f32)>,
            o: Vec<(f32, f32)>,
            w: Vec<f32>,
            l: Vec<f32>,
        }
        let jn = whorls.ceil() as i32;
        let mut bands: Vec<Band> = Vec::new();
        for k in 0..jn {
            let t1 = tm - TAU * k as f32;
            let t0 = tmin.max(t1 - TAU);
            let n = (((t1 - t0) / 0.175).ceil() as usize).max(2);
            let mut b = Band {
                k,
                t0,
                t1,
                th: vec![],
                i: vec![],
                o: vec![],
                w: vec![],
                l: vec![],
            };
            for i in 0..=n {
                let th = t0 + (t1 - t0) * i as f32 / n as f32;
                let (ri, ro) = (rad(th, 0.0), vout(th, k));
                b.th.push(th);
                b.i.push(pt(th, ri));
                b.o.push(pt(th, ro));
                b.w.push(ro - ri);
                b.l.push((ph + sense * th - 2.356).cos());
            }
            bands.push(b);
        }
        let xf = fit(c, r, &bands[0].o);
        let pen = (0.028 * r).clamp(0.45, 1.1);
        let chamber = rng.range(180.0, 260.0).to_radians();
        // inside out
        for b in bands.iter().rev() {
            let k = b.k;
            let gk = if preservation == 3 && k >= 1 {
                Ground {
                    copper: true,
                    dt: 0.0,
                }
            } else {
                g
            };
            let tk = t + rng.sym(0.03);
            let mut poly_pts = xpts(&xf, &b.o);
            poly_pts.extend(xpts(&xf, &b.i).iter().rev());
            fill(&mut self.out, closed(&poly_pts), gt(self.pal, gk, tk));
            let bw_px = b.w[b.w.len() - 1] * (xf(1.0, 0.0).x - xf(0.0, 0.0).x).abs();
            if bw_px < 2.0 {
                continue;
            }
            // shading: shadow along outer + inner edge, light on flank
            let unit = (xf(1.0, 0.0).x - xf(0.0, 0.0).x).abs();
            // edge shading inset (no clip: centred ribbons would halo)
            let across = |fr: f32| -> Vec<Pt> {
                (0..b.i.len())
                    .map(|i| {
                        xf(
                            b.i[i].0 + fr * (b.o[i].0 - b.i[i].0),
                            b.i[i].1 + fr * (b.o[i].1 - b.i[i].1),
                        )
                    })
                    .collect()
            };
            fill(
                &mut self.out,
                ribbon(
                    &across(0.88),
                    0.10 * b.w[0] * unit,
                    0.10 * b.w[b.w.len() - 1] * unit,
                ),
                gt(self.pal, gk, 0.08).alpha(0.28),
            );
            fill(
                &mut self.out,
                ribbon(
                    &across(0.12),
                    0.06 * b.w[0] * unit,
                    0.06 * b.w[b.w.len() - 1] * unit,
                ),
                gt(self.pal, gk, 0.10).alpha(0.16),
            );
            if k <= 2 && !mold {
                // longest lit run
                let (mut b0, mut b1, mut c0) = (0usize, 0usize, None::<usize>);
                for (i, &l) in b.l.iter().enumerate() {
                    if l > 0.15 {
                        let start = *c0.get_or_insert(i);
                        if i - start > b1 - b0 {
                            b0 = start;
                            b1 = i;
                        }
                    } else {
                        c0 = None;
                    }
                }
                if b1 > b0 + 2 {
                    let mid: Vec<Pt> = (b0..=b1)
                        .map(|i| {
                            xf(
                                b.i[i].0 + 0.42 * (b.o[i].0 - b.i[i].0),
                                b.i[i].1 + 0.42 * (b.o[i].1 - b.i[i].1),
                            )
                        })
                        .collect();
                    fill(
                        &mut self.out,
                        swell(&mid, 0.085 * b.w[(b0 + b1) / 2] * unit),
                        white(self.pal).alpha(if k == 0 { 0.5 } else { 0.35 }),
                    );
                }
            }
            // nautilus flame stripes
            if nautilus && k == 0 {
                let nfl = rng.int(10, 14);
                let span = TAU * 0.62;
                let mut flames = Vec::new();
                for j in 0..nfl {
                    let th = b.t0
                        + TAU * 0.38
                        + span * 0.62 * (j as f32 + rng.range(0.3, 0.7)) / nfl as f32;
                    if th > b.t1 {
                        continue;
                    }
                    let fade = 1.0 - (th - b.t0) / span;
                    let pts: Vec<Pt> = (0..=5)
                        .map(|i| {
                            let u = 0.04 + 0.92 * i as f32 / 5.0;
                            let a = th + 0.07 * u + rng.sym(0.044);
                            let (ri, ro) = (rad(a, 0.0), vout(a, 0));
                            let p = pt(a, ri + u * (ro - ri));
                            xf(p.0, p.1)
                        })
                        .collect();
                    let gap = rad(th, 1.0) * (span / nfl as f32) * unit;
                    flames.push((pts, gap, fade));
                }
                for (pts, gap, fade) in flames {
                    fill(
                        &mut self.out,
                        ribbon(&pts, 0.05 * gap, gap * rng.range(0.2, 0.32)),
                        gt(self.pal, gk, t - 0.36).alpha((0.35 + 0.5 * 0.7) * (0.3 + 0.7 * fade)),
                    );
                }
            }
            // ribs (grouped lines + white crest offset)
            if ribs > 0 {
                let d = TAU / ribs as f32;
                let mid = b.o.len() / 2;
                let rout = (b.o[mid].0.powi(2) + b.o[mid].1.powi(2)).sqrt();
                let gap = rout * d * unit;
                if gap > 1.6 {
                    let lean = 0.45 * d;
                    let ribpts = |th: f32, u0: f32, u1: f32, ln: f32, turn: f32| -> Vec<Pt> {
                        (0..=3)
                            .map(|i| {
                                let u = u0 + (u1 - u0) * i as f32 / 3.0;
                                let a = th
                                    + ln * (u.powf(1.6) - 0.25 * (PI * u).sin())
                                    + turn * ((u - u0) / (u1 - u0).max(1e-6)).powf(1.5);
                                let (ri, ro) = (rad(a, 0.0), vout(a, k));
                                let p = pt(a, ri + u * (ro - ri));
                                xf(p.0, p.1)
                            })
                            .collect()
                    };
                    let mut dark: Vec<Vec<Pt>> = Vec::new();
                    let mut light: Vec<Vec<Pt>> = Vec::new();
                    let mut knobs: Vec<Seg> = Vec::new();
                    let mut th = b.t1 - d * (0.5 + rng.range(0.0, 0.4));
                    while th > b.t0 + 0.2 * d {
                        if sculpture == 2 {
                            dark.push(ribpts(th, 0.0, 0.5, lean, 0.0));
                            if fine && !mold {
                                light.push(ribpts(th - 0.22 * d, 0.05, 0.5, lean, 0.0));
                            }
                            let fa = th + lean * (0.5f32.powf(1.6) - 0.25);
                            for side in [-1.0, 1.0] {
                                dark.push(ribpts(fa, 0.5, 1.0, lean * 0.5, side * 0.2 * d));
                                if fine && !mold {
                                    light.push(ribpts(
                                        fa - 0.18 * d,
                                        0.5,
                                        1.0,
                                        lean * 0.5,
                                        side * 0.2 * d,
                                    ));
                                }
                            }
                        } else {
                            dark.push(ribpts(th, 0.0, 1.0, lean, 0.0));
                            if fine && !mold {
                                light.push(ribpts(th - 0.25 * d, 0.05, 1.0, lean, 0.0));
                            }
                            if sculpture == 3 {
                                for u in [0.3f32, if k == 0 { 0.85 } else { -1.0 }] {
                                    if u < 0.0 {
                                        continue;
                                    }
                                    let a = th + lean * u.powf(1.3);
                                    let (ri, ro) = (rad(a, 0.0), vout(a, k));
                                    let p = pt(a, ri + u * (ro - ri));
                                    let kr = gap * rng.range(0.26, 0.36) * 0.5;
                                    knobs.extend(circle_path(xf(p.0, p.1), kr));
                                }
                            }
                        }
                        th -= d * rng.range(0.85, 1.15);
                    }
                    let op = if mold { 0.3 } else { 0.42 };
                    lines(
                        &mut self.out,
                        &dark,
                        gt(self.pal, gk, t - 0.18).alpha(op),
                        (gap * 0.13).clamp(0.4, 3.2),
                    );
                    lines(
                        &mut self.out,
                        &light,
                        white(self.pal).alpha(0.4),
                        (gap * 0.07).clamp(0.3, 1.8),
                    );
                    fill(
                        &mut self.out,
                        knobs,
                        gt(self.pal, gk, t - 0.2).alpha(op + 0.1),
                    );
                }
            }
            // septa suture lines on a mold
            if mold && fine && bw_px > 10.0 {
                let d = TAU / 12.0;
                let (f1, f2) = (rng.range(0.0, TAU), rng.range(0.0, TAU));
                let mut segs: Vec<Vec<Pt>> = Vec::new();
                let mut th = b.t1.min(tm - chamber) - d * rng.range(0.2, 0.8);
                while th > b.t0 + 0.3 * d {
                    let hw = vout(th, k) - rad(th, 0.0);
                    let npts = 40;
                    let pts: Vec<Pt> = (0..=npts)
                        .map(|i| {
                            let u = i as f32 / npts as f32;
                            let base = (TAU * 2.5 * u).sin();
                            let mut w = if base > 0.0 {
                                0.75 * base.powf(0.7)
                            } else {
                                -1.15 * (-base).powf(1.3)
                            };
                            match septa_kind {
                                0 => {
                                    if base < 0.0 {
                                        w = -1.2 * (1.0 - (-base).acos() / (PI / 2.0));
                                    }
                                }
                                1 => {
                                    if base < 0.0 {
                                        w += 0.25 * (TAU * 12.5 * u + f1).sin() * (-base);
                                    }
                                }
                                _ => {
                                    let fr = 0.3 * (TAU * 10.0 * u + f1).sin()
                                        + 0.14 * (TAU * 27.5 * u + f2).sin();
                                    w += fr * (0.35 + 0.65 * base.abs());
                                }
                            }
                            let ri0 = rad(th, 0.0);
                            let a = th + 0.16 * hw * w / (ri0 + u * hw);
                            let (ri, ro) = (rad(a, 0.0), vout(a, k));
                            let p = pt(a, ri + u * (ro - ri));
                            xf(p.0, p.1)
                        })
                        .collect();
                    segs.push(pts);
                    th -= d * rng.range(0.85, 1.15);
                }
                lines(
                    &mut self.out,
                    &segs,
                    gt(self.pal, gk, 0.06).alpha(0.65),
                    pen * 0.6,
                );
            }
        }
        // suture lines, keel, outer edge
        for b in bands.iter().rev() {
            if fine || b.k <= 1 {
                stroke(
                    &mut self.out,
                    curve_path(&xpts(&xf, &b.i)),
                    gt(self.pal, g, 0.06).alpha(0.75),
                    pen * if b.k == 0 { 0.75 } else { 0.6 },
                );
            }
        }
        let last = &bands[0];
        if keel > 0 && fine {
            for fr in if keel == 2 {
                vec![0.94, 0.88]
            } else {
                vec![0.94]
            } {
                let pts: Vec<Pt> = (0..last.i.len())
                    .map(|i| {
                        xf(
                            last.i[i].0 + fr * (last.o[i].0 - last.i[i].0),
                            last.i[i].1 + fr * (last.o[i].1 - last.i[i].1),
                        )
                    })
                    .collect();
                stroke(
                    &mut self.out,
                    curve_path(&pts),
                    gt(self.pal, g, 0.08).alpha(0.6),
                    pen * 0.45,
                );
            }
        }
        stroke(
            &mut self.out,
            curve_path(&xpts(&xf, &last.o)),
            gt(self.pal, g, 0.05).alpha(0.85),
            pen,
        );
        // mouth
        let nb = 6;
        let mouth: Vec<Pt> = (0..=nb)
            .map(|i| {
                let u = i as f32 / nb as f32;
                let a = if broken {
                    tm + if i > 0 && i < nb { rng.sym(0.087) } else { 0.0 }
                } else if nautilus {
                    tm - 0.157 * u * u
                } else {
                    tm + 0.061 * (PI * u).sin()
                };
                let p = pt(a, rad(a, 0.0) + u * (rad(a, 1.0) - rad(a, 0.0)));
                xf(p.0, p.1)
            })
            .collect();
        if !broken {
            let hw = rad(tm, 1.0) - rad(tm, 0.0);
            let a = ph + sense * tm;
            let (tx, ty) = (-a.sin() * sense, a.cos() * sense);
            let unit = (xf(1.0, 0.0).x - xf(0.0, 0.0).x).abs();
            let mut inside: Vec<Pt> = mouth.clone();
            for i in (0..=nb).rev() {
                let u = i as f32 / nb as f32;
                let h = hw * 0.1 * (PI * u).sin() * (0.35 + 0.65 * u) * unit;
                inside.push(Pt::new(mouth[i].x + h * tx, mouth[i].y - h * ty));
            }
            fill(
                &mut self.out,
                closed(&inside),
                gt(self.pal, g, 0.16).alpha(0.8),
            );
            stroke(
                &mut self.out,
                curve_path(&mouth),
                gt(self.pal, g, 0.05).alpha(0.85),
                pen * 1.1,
            );
            if fine {
                let lip: Vec<Pt> = (0..=nb)
                    .map(|i| {
                        let u = i as f32 / nb as f32;
                        let a = tm - 0.044
                            + if nautilus {
                                -0.157 * u * u
                            } else {
                                0.061 * (PI * u).sin()
                            };
                        let p = pt(a, rad(a, 0.0) + u * (rad(a, 1.0) - rad(a, 0.0)));
                        xf(p.0, p.1)
                    })
                    .collect();
                fill(
                    &mut self.out,
                    swell(&lip, 0.0125 * hw * unit),
                    white(self.pal).alpha(0.45),
                );
            }
        } else {
            stroke(
                &mut self.out,
                poly(&mouth),
                gt(self.pal, g, 0.05).alpha(0.85),
                pen * 0.9,
            );
        }
        // centre
        let unit = (xf(1.0, 0.0).x - xf(0.0, 0.0).x).abs();
        if nautilus {
            let rr = rad(tm - TAU, 0.04);
            fill(
                &mut self.out,
                ellipse_path(xf(0.0, 0.0), rr * unit, rr * 0.9 * unit, 0.0),
                gt(self.pal, g, 0.1).alpha(0.6),
            );
        } else {
            fill(
                &mut self.out,
                circle_path(xf(0.0, 0.0), rad(tmin, 1.0) * unit),
                gt(self.pal, g, t - 0.1),
            );
        }
    }
}

// ----------------------------------------------------------------- bivalve
impl Painter<'_> {
    fn bivalve(&mut self, c: Pt, r: f32, rng: &mut Rng) {
        let fine = r > 15.0;
        // kind: 0 scallop 1 cockle 2 mussel 3 clam 4 oyster (margin weights)
        let kind = wpick(rng, &[(0, 3), (1, 2), (2, 2), (3, 2), (4, 1)]);
        let (g, mut t, aspect, beak, ribs, ridges, pattern, ears_unequal, inside) = match kind {
            0 => (
                ground_shell(rng, &[(0, 3), (1, 2), (2, 1)]),
                rng.range(0.28, 0.42) - 0.04,
                rng.range(0.9, 1.05),
                0.5,
                rng.int(12, 24),
                0,
                wpick(rng, &[(0, 3), (1, 1), (2, 1), (3, 1), (4, 1)]),
                rng.chance(0.6),
                rng.chance(0.25),
            ),
            1 => (
                ground_shell(rng, &[(1, 3), (0, 2)]),
                rng.range(0.28, 0.42) - 0.04,
                rng.range(0.85, 1.0),
                rng.range(0.42, 0.5),
                rng.int(18, 34),
                0,
                wpick(rng, &[(0, 3), (1, 1)]),
                false,
                rng.chance(0.25),
            ),
            2 => (
                ground_shell(rng, &[(2, 3), (0, 1)]),
                rng.range(0.28, 0.42) - 0.04,
                rng.range(0.4, 0.55),
                rng.range(0.0, 0.06),
                0,
                0,
                0,
                false,
                rng.chance(0.25),
            ),
            3 => {
                let ridged = rng.chance(0.75);
                (
                    ground_shell(rng, &[(1, 3), (0, 2)]),
                    rng.range(0.28, 0.42) - 0.04,
                    rng.range(0.65, 0.82),
                    rng.range(0.25, 0.4),
                    0,
                    if ridged { rng.int(6, 14) } else { 0 },
                    wpick(rng, &[(0, 2), (2, 2), (3, 1)]),
                    false,
                    rng.chance(0.25),
                )
            }
            _ => (
                ground_shell(rng, &[(1, 2), (0, 2)]),
                rng.range(0.28, 0.42) - 0.04,
                rng.range(0.7, 1.2),
                rng.range(0.05, 0.25),
                0,
                rng.int(4, 8),
                0,
                false,
                rng.chance(0.5),
            ),
        };
        if g.dt > 0.0 {
            t = (t + 0.25).min(0.72);
        }
        if g.dt < 0.0 {
            t -= 0.12;
        }
        if inside {
            t = (t + 0.26).min(0.8);
        }
        let inflation = if kind == 1 {
            rng.range(0.5, 0.8)
        } else {
            rng.range(0.2, 0.6)
        };
        let m = if rng.chance(0.5) { 1.0 } else { -1.0 };
        // valve shape: ellipse + beak tangents
        let (a, b, bx, by) = if kind == 2 {
            (0.5, aspect / 2.0, (-0.64 + beak) * m, -0.7 * aspect / 2.0)
        } else {
            let u = match kind {
                0 => 0.2 * aspect,
                4 => 0.12,
                3 => 0.06,
                _ => 0.035,
            };
            let lean = match kind {
                0 => 0.0,
                1 => 0.6,
                _ => 0.9,
            };
            (
                0.5,
                (aspect - u) / 2.0,
                (beak - 0.5) * lean * m,
                (aspect - u) / 2.0 + u,
            )
        };
        let hgt = aspect.max(2.0 * b);
        let (uu, vv) = (bx / a, by / b);
        let ph = vv.atan2(uu);
        let de = (1.0 / (uu * uu + vv * vv).sqrt()).acos();
        let (t1, t2) = (ph + de, ph - de + TAU);
        let n = (((t2 - t1) / 0.07).ceil() as usize).max(8);
        let (p1, p2, p3, p4) = (
            rng.range(0.0, TAU),
            rng.range(0.0, TAU),
            rng.range(0.0, TAU),
            rng.range(0.0, TAU),
        );
        let mut arc: Vec<(f32, f32)> = Vec::new();
        let mut light: Vec<f32> = Vec::new();
        for i in 0..=n {
            let th = t1 + (t2 - t1) * i as f32 / n as f32;
            let (mut x, mut y) = (a * th.cos(), b * th.sin());
            if kind == 4 {
                let k = 1.0
                    + 0.06 * (3.0 * th + p1).sin()
                    + 0.04 * (5.0 * th + p2).sin()
                    + 0.02 * (11.0 * th + p3).sin()
                    + 0.012 * (23.0 * th + p4).sin();
                x *= k;
                y *= k;
            }
            arc.push((x, y));
            light.push(((th.sin() / b).atan2(th.cos() / a) - 2.356).cos());
        }
        // rib-scalloped margin
        let acc: Vec<f32> = {
            let mut v = vec![0.0];
            for i in 1..arc.len() {
                let d =
                    ((arc[i].0 - arc[i - 1].0).powi(2) + (arc[i].1 - arc[i - 1].1).powi(2)).sqrt();
                v.push(v[i - 1] + d);
            }
            v
        };
        let total = acc[acc.len() - 1];
        let gap = if ribs > 0 { total / ribs as f32 } else { 0.0 };
        let outward = |p: (f32, f32), d: f32| -> (f32, f32) {
            let (dx, dy) = (p.0 - bx, p.1 - by);
            let l = (dx * dx + dy * dy).sqrt().max(1e-9);
            (p.0 + d * dx / l, p.1 + d * dy / l)
        };
        let marc: Vec<(f32, f32)> = if ribs > 0 {
            arc.iter()
                .enumerate()
                .map(|(i, &p)| {
                    let cc = (TAU * (acc[i] - 0.5 * gap) / gap).cos();
                    outward(p, (if kind == 0 { 0.1 } else { 0.08 }) * gap * cc)
                })
                .collect()
        } else {
            arc.clone()
        };
        let outline_of = |arc_pts: &[(f32, f32)]| -> Vec<(f32, f32)> {
            let mut pts = vec![(bx, by)];
            pts.extend(arc_pts.iter().copied());
            pts
        };
        let outline = outline_of(&marc);
        // scallop ears
        let mut wings: Vec<(Vec<(f32, f32)>, f32, f32)> = Vec::new(); // pts, e, side
        if kind == 0 {
            let (front, back) = if ears_unequal {
                (0.3, 0.2)
            } else {
                (0.25, 0.25)
            };
            for side in [-1.0, 1.0] {
                let e = if side == -m { front } else { back };
                let tt = if side < 0.0 {
                    arc[0]
                } else {
                    arc[arc.len() - 1]
                };
                let tt = if (tt.0 - bx) * side < 0.0 {
                    if side < 0.0 {
                        arc[arc.len() - 1]
                    } else {
                        arc[0]
                    }
                } else {
                    tt
                };
                let fr = (0.17 * hgt / (by - tt.1).max(1e-6)).min(0.9);
                let q = (bx + fr * (tt.0 - bx), by + fr * (tt.1 - by));
                let mut pts = vec![
                    (bx, by),
                    (bx + side * e, by + 0.01 * hgt),
                    (bx + side * e * 0.9, by - 0.1 * hgt),
                ];
                if ears_unequal && side == -m {
                    pts.push((bx + side * e * 0.62, by - 0.075 * hgt));
                    pts.push((bx + side * e * 0.5, by - 0.11 * hgt));
                }
                pts.push(q);
                wings.push((pts, e, side));
            }
        }
        let mut bound_pts = outline.clone();
        for w in &wings {
            bound_pts.extend(w.0.iter().copied());
        }
        let xf = fit(c, r, &bound_pts);
        let unit = (xf(1.0, 0.0).x - xf(0.0, 0.0).x).abs();
        let pen = (0.028 * r).clamp(0.45, 1.1);
        let tobeak =
            |p: (f32, f32), k: f32| -> (f32, f32) { (bx + k * (p.0 - bx), by + k * (p.1 - by)) };
        let shrink = |pts: &[(f32, f32)], k: f32| -> Vec<Pt> {
            pts.iter()
                .map(|&p| {
                    let q = tobeak(p, k);
                    xf(q.0, q.1)
                })
                .collect()
        };
        let along = |d: f32| -> (f32, f32) {
            for i in 1..acc.len() {
                if acc[i] >= d || i == acc.len() - 1 {
                    let fr = ((d - acc[i - 1]) / (acc[i] - acc[i - 1]).max(1e-9)).clamp(0.0, 1.0);
                    return (
                        marc[i - 1].0 + fr * (marc[i].0 - marc[i - 1].0),
                        marc[i - 1].1 + fr * (marc[i].1 - marc[i - 1].1),
                    );
                }
            }
            marc[marc.len() - 1]
        };
        // ears behind valve
        for (pts, e, side) in &wings {
            let wp = xpts(&xf, pts);
            fill(&mut self.out, poly(&wp), gt(self.pal, g, t + rng.sym(0.02)));
            if fine {
                let mut segs = Vec::new();
                for k in 1..=2 {
                    let y = by - 0.045 * hgt * k as f32;
                    segs.push(vec![xf(bx, y), xf(bx + side * e * 0.95, y)]);
                }
                for k in 1..=4 {
                    let x = bx + side * e * k as f32 / 4.5;
                    segs.push(vec![xf(bx, by), xf(x, by - 0.14 * hgt)]);
                }
                lines(
                    &mut self.out,
                    &segs,
                    gt(self.pal, g, 0.09).alpha(0.27),
                    pen * 0.3,
                );
            }
            stroke(
                &mut self.out,
                poly(&wp),
                gt(self.pal, g, 0.05).alpha(0.85),
                pen * 0.8,
            );
        }
        // valve wash
        let out_pts = xpts(&xf, &outline);
        fill(&mut self.out, closed(&out_pts), gt(self.pal, g, t));
        if kind == 4 {
            // oyster layers toward beak
            for j in 1..=ridges {
                let tj = 1.0 - 0.62 * j as f32 / (ridges + 1) as f32;
                let pts: Vec<(f32, f32)> = marc
                    .iter()
                    .map(|&p| {
                        let q = tobeak(p, tj);
                        (q.0 + rng.sym(0.012 * hgt), q.1 + rng.sym(0.012 * hgt))
                    })
                    .collect();
                let layer = outline_of(&pts);
                fill(
                    &mut self.out,
                    closed(&xpts(&xf, &layer)),
                    gt(self.pal, g, t + if j % 2 == 0 { 0.05 } else { -0.03 }).alpha(0.5),
                );
                if fine {
                    stroke(
                        &mut self.out,
                        curve_path(&xpts(&xf, &pts)),
                        gt(self.pal, g, 0.08).alpha(0.5),
                        pen * 0.4,
                    );
                }
            }
        }
        let nacre = inside && (kind == 4 || kind == 2);
        if nacre {
            let inner = outline_of(&marc.iter().map(|&p| tobeak(p, 0.86)).collect::<Vec<_>>());
            fill(
                &mut self.out,
                closed(&xpts(&xf, &inner)),
                copper(self.pal, t + 0.1).alpha(0.6),
            );
        }
        if fine {
            // dome shadow along margin, highlight toward beak
            let (mut b0, mut b1, mut c0) = (0usize, 0usize, None::<usize>);
            for (i, &l) in light.iter().enumerate() {
                let dark = if inside { l > 0.2 } else { l < -0.2 };
                if dark {
                    let start = *c0.get_or_insert(i);
                    if i - start > b1 - b0 {
                        b0 = start;
                        b1 = i;
                    }
                } else {
                    c0 = None;
                }
            }
            if b1 > b0 + 2 {
                let seg: Vec<Pt> = marc[b0..=b1]
                    .iter()
                    .map(|&p| {
                        let q = tobeak(p, 0.94);
                        xf(q.0, q.1)
                    })
                    .collect();
                let w = hgt
                    * if inside {
                        0.14
                    } else {
                        0.08 + 0.18 * inflation
                    };
                fill(
                    &mut self.out,
                    ribbon(&seg, 0.15 * w * unit, 0.35 * w * unit),
                    gt(self.pal, g, 0.08).alpha(if inside { 0.28 } else { 0.18 + 0.3 * inflation }),
                );
            }
            let li = (0..light.len())
                .min_by(|&i, &j| {
                    let (x, y) = if inside {
                        (light[i], light[j])
                    } else {
                        (-light[i], -light[j])
                    };
                    x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal)
                })
                .unwrap_or(0);
            let lit = arc[li];
            let hl: Vec<Pt> = (0..=4)
                .map(|i| {
                    let q = tobeak(lit, 0.18 + 0.5 * i as f32 / 4.0);
                    xf(q.0, q.1)
                })
                .collect();
            fill(
                &mut self.out,
                swell(&hl, 0.05 * hgt * unit),
                white(self.pal).alpha(if inside { 0.35 } else { 0.42 }),
            );
            // pattern (outside): 1 bands 2 rays 3 zigzags 4 dots
            if !inside && pattern > 0 {
                match pattern {
                    1 => {
                        let nb = rng.int(2, 4);
                        for j in 0..nb {
                            let ta = 0.3 + 0.65 * (j as f32 + 0.5) / nb as f32;
                            let tb = ta + rng.range(0.04, 0.09);
                            let mut pts = shrink(&marc, tb.min(1.0));
                            pts.extend(shrink(&marc, ta).iter().rev());
                            fill(
                                &mut self.out,
                                closed(&pts),
                                gt(self.pal, g, t - 0.22).alpha(0.5),
                            );
                        }
                    }
                    2 => {
                        let nr = rng.int(3, 6);
                        for j in 0..nr {
                            let d0 = total * (j as f32 + rng.range(0.05, 0.25)) / nr as f32;
                            let d1 = d0 + total * rng.range(0.05, 0.1);
                            let mut pts = vec![xf(bx, by)];
                            for i in 0..=4 {
                                let p = along(d0 + (d1 - d0) * i as f32 / 4.0);
                                pts.push(xf(p.0, p.1));
                            }
                            fill(
                                &mut self.out,
                                poly(&pts),
                                gt(self.pal, g, t - 0.2).alpha(0.42),
                            );
                        }
                    }
                    3 => {
                        let mut segs = Vec::new();
                        for j in 1..=4 {
                            let tj = 0.35 + 0.6 * j as f32 / 4.5;
                            let z: Vec<Pt> = marc
                                .iter()
                                .step_by(2)
                                .enumerate()
                                .map(|(i, &p)| {
                                    let q = tobeak(p, tj + if i % 2 == 0 { 0.035 } else { -0.035 });
                                    xf(q.0, q.1)
                                })
                                .collect();
                            segs.push(z);
                        }
                        lines(
                            &mut self.out,
                            &segs,
                            gt(self.pal, g, t - 0.26).alpha(0.55),
                            pen * 0.6,
                        );
                    }
                    _ => {
                        let mut dots: Vec<Seg> = Vec::new();
                        for _ in 0..rng.int(14, 29) {
                            let p = tobeak(along(rng.range(0.0, total)), rng.range(0.3, 0.95));
                            dots.extend(circle_path(
                                xf(p.0, p.1),
                                hgt * rng.range(0.018, 0.035) * unit,
                            ));
                        }
                        fill(&mut self.out, dots, gt(self.pal, g, t - 0.24).alpha(0.6));
                    }
                }
            }
            // ribs: groove + white crest, grouped
            if ribs > 0 && gap * unit > 1.6 {
                let mut grooves: Vec<Vec<Pt>> = Vec::new();
                let mut crests: Vec<Vec<Pt>> = Vec::new();
                for j in 1..=ribs {
                    let p = along((j as f32 - 0.5) * gap);
                    if j < ribs {
                        let q = outward(
                            along(j as f32 * gap),
                            -(if kind == 0 { 0.1 } else { 0.08 }) * gap,
                        );
                        grooves.push(
                            [0.06, 0.37, 0.68, 1.0]
                                .iter()
                                .map(|&k| {
                                    let pp = tobeak(q, k);
                                    xf(pp.0, pp.1)
                                })
                                .collect(),
                        );
                    }
                    if !inside {
                        crests.push(
                            (0..=4)
                                .map(|i| {
                                    let pp = tobeak(p, 0.15 + 0.8 * i as f32 / 4.0);
                                    xf(pp.0, pp.1)
                                })
                                .collect(),
                        );
                    }
                }
                lines(
                    &mut self.out,
                    &grooves,
                    gt(self.pal, g, t - 0.2).alpha(if inside { 0.15 } else { 0.36 }),
                    (gap * unit * 0.3).clamp(0.4, 3.0),
                );
                // crests as swell ribbons would be many shapes; grouped thin lines
                lines(
                    &mut self.out,
                    &crests,
                    white(self.pal).alpha(0.32),
                    (gap * unit * 0.14).clamp(0.3, 1.6),
                );
            }
            // concentric ridges / growth lines
            if ridges > 0 && kind == 3 {
                let mut dark: Vec<Vec<Pt>> = Vec::new();
                let mut lite: Vec<Vec<Pt>> = Vec::new();
                for j in 1..=ridges {
                    let tj = 0.22 + 0.76 * (j as f32 / (ridges as f32 + 0.6)).powf(0.8);
                    dark.push(shrink(&marc, tj));
                    lite.push(shrink(&marc, tj + 0.012));
                }
                for seg in &dark {
                    stroke(
                        &mut self.out,
                        curve_path(seg),
                        gt(self.pal, g, t - 0.2).alpha(0.42),
                        pen * 0.45,
                    );
                }
                for seg in &lite {
                    stroke(
                        &mut self.out,
                        curve_path(seg),
                        white(self.pal).alpha(0.25),
                        pen * 0.4,
                    );
                }
            } else if kind != 4 {
                for tj in [0.94, 0.87, 0.78, 0.66] {
                    let seg = shrink(&marc, tj + rng.sym(0.015));
                    if t < 0.32 {
                        stroke(
                            &mut self.out,
                            curve_path(&seg),
                            white(self.pal).alpha(0.22),
                            pen * 0.3,
                        );
                    } else {
                        stroke(
                            &mut self.out,
                            curve_path(&seg),
                            gt(self.pal, g, t - 0.15).alpha(0.25),
                            pen * 0.3,
                        );
                    }
                }
            }
            if inside {
                // pallial line + muscle scars
                if kind != 0 && kind != 4 {
                    stroke(
                        &mut self.out,
                        curve_path(&shrink(&marc, 0.8)),
                        gt(self.pal, g, 0.1).alpha(0.35),
                        pen * 0.45,
                    );
                }
                let scars: Vec<(f32, f32, f32)> = match kind {
                    0 | 4 => vec![(0.12 * m, -0.05, 0.11)],
                    2 => vec![(0.22 * m, 0.04 * hgt, 0.1), (-0.38 * m, -0.1 * hgt, 0.04)],
                    _ => vec![(-0.3 * m, 0.25 * hgt, 0.07), (0.3 * m, 0.25 * hgt, 0.08)],
                };
                for (sx, sy, sr) in scars {
                    fill(
                        &mut self.out,
                        ellipse_path(
                            xf(sx, sy),
                            0.8 * sr * hgt * unit,
                            0.6 * sr * hgt * unit,
                            0.0,
                        ),
                        gt(self.pal, g, t - 0.16).alpha(0.26),
                    );
                }
            }
        }
        stroke(
            &mut self.out,
            closed(&out_pts),
            gt(self.pal, g, 0.05).alpha(0.85),
            pen,
        );
        if fine && kind != 2 {
            let rr = 0.035 * hgt;
            let path = vec![
                Seg::Move(xf(bx - m * rr, by - 0.6 * rr)),
                Seg::Cubic(
                    xf(bx - m * 0.3 * rr, by + 0.4 * rr),
                    xf(bx + m * 0.5 * rr, by + 0.3 * rr),
                    xf(bx, by),
                ),
            ];
            stroke(
                &mut self.out,
                path,
                gt(self.pal, g, 0.05).alpha(0.7),
                pen * 0.7,
            );
        }
    }
}

// --------------------------------------------------------------- gastropod
impl Painter<'_> {
    /// kind: 0 whelk, 1 turret, 2 topshell
    fn gastropod(&mut self, kind: i32, c: Pt, r: f32, rng: &mut Rng) {
        let fine = r > 15.0;
        // genome (SHKINDS gastropod rows)
        let (
            g,
            mut t,
            whorls,
            w_exp,
            spire,
            aperture,
            pattern,
            sculpture,
            ribs,
            cords,
            shoulder,
            canal,
            lip,
        ) = match kind {
            0 => {
                let sc = wpick(rng, &[(1, 2), (2, 2), (3, 1), (4, 2), (0, 1)]); // ribs cords cancellate nodes smooth
                (
                    ground_shell(rng, &[(1, 2), (0, 2)]),
                    rng.range(0.28, 0.42) - 0.04,
                    rng.range(5.0, 8.0),
                    rng.range(1.7, 2.1),
                    rng.range(2.0, 3.2),
                    rng.range(1.3, 1.6),
                    wpick(rng, &[(0, 2), (1, 2), (2, 2)]),
                    sc,
                    match sc {
                        1 | 3 => rng.int(8, 14),
                        4 => rng.int(7, 11),
                        _ => 0,
                    },
                    match sc {
                        2 => rng.int(3, 7),
                        3 => rng.int(3, 6),
                        _ => 0,
                    },
                    wpick(rng, &[(0, 2), (1, 2), (2, 2)]), // none rounded angular
                    wpick(rng, &[(2, 2), (1, 2)]),         // long short
                    wpick(rng, &[(1, 2), (0, 2), (2, 1)]),
                ) // thick plain flared
            }
            1 => {
                let sc = wpick(rng, &[(2, 3), (1, 2), (3, 1), (0, 1)]);
                (
                    ground_shell(rng, &[(0, 2), (1, 2), (2, 1)]),
                    rng.range(0.28, 0.42) - 0.04,
                    rng.range(9.0, 15.0),
                    rng.range(1.15, 1.3),
                    rng.range(3.0, 5.0),
                    rng.range(0.95, 1.2),
                    wpick(rng, &[(0, 2), (1, 1), (2, 1)]),
                    sc,
                    match sc {
                        1 => rng.int(14, 24),
                        3 => rng.int(14, 22),
                        _ => 0,
                    },
                    match sc {
                        2 => rng.int(2, 5),
                        3 => rng.int(2, 4),
                        _ => 0,
                    },
                    wpick(rng, &[(0, 3), (2, 1)]),
                    0,
                    0,
                )
            }
            _ => {
                let sc = wpick(rng, &[(2, 3), (0, 2), (4, 1)]);
                (
                    ground_shell(rng, &[(0, 2), (1, 1)]),
                    rng.range(0.28, 0.42) - 0.04,
                    rng.range(6.0, 9.0),
                    rng.range(1.5, 1.7),
                    rng.range(1.8, 2.4),
                    rng.range(0.8, 0.95),
                    wpick(rng, &[(2, 2), (1, 1), (3, 1), (0, 1)]),
                    sc,
                    if sc == 4 { rng.int(10, 16) } else { 0 },
                    if sc == 2 { rng.int(3, 6) } else { 0 },
                    wpick(rng, &[(0, 3), (2, 1)]),
                    0,
                    0,
                )
            }
        };
        // pattern: 0 none 1 bands 2 flammules 3 dots
        if g.dt > 0.0 {
            t = (t + 0.15).min(0.55);
        }
        if g.dt < 0.0 {
            t -= 0.12;
        }
        let back = rng.chance(0.25);
        let sinistral = rng.chance(0.02);
        let hx = (if sinistral { -1.0 } else { 1.0 }) * (if back { -1.0 } else { 1.0 });
        let umb = rng.range(0.0, 0.06);
        let y0 = (1.0 + umb) / (1.0 - umb);
        let x0 = spire * y0;
        let ph = rng.range(18.0, 30.0).to_radians();
        let flatbase = kind == 2;
        let egg = kind == 0;
        // ring point: psi 0 away from axis, 90deg up; shoulder/flatbase/egg
        let gc = |psi: f32| -> (f32, f32) {
            let (mut x, mut y) = (psi.cos(), aperture * psi.sin());
            if shoulder == 2 && y > 0.55 * aperture {
                y = 0.55 * aperture + 0.3 * (y - 0.55 * aperture);
                x *= 1.06;
            } else if shoulder == 1 && y > 0.7 * aperture {
                y = 0.7 * aperture + 0.6 * (y - 0.7 * aperture);
            }
            if flatbase && y < -0.45 * aperture {
                y = -0.45 * aperture + 0.12 * (y + 0.45 * aperture);
            }
            if egg && psi.sin() < 0.0 {
                let k = -psi.sin();
                y *= 1.0 + 0.35 * k;
                x *= 1.0 - 0.18 * k;
            }
            (x, y)
        };
        let gp = |th: f32, psi: f32| -> (f32, f32) {
            let lam = w_exp.powf(th / TAU);
            let (gx, gy) = gc(psi);
            (hx * (y0 + gx) * lam * (ph - th).cos(), (gy - x0) * lam)
        };
        struct Wh {
            j: i32,
            tb: f32,
            ab: f32,
            top: Vec<(f32, f32)>,
            bot: Vec<(f32, f32)>,
            rcap: Vec<(f32, f32)>,
            lcap: Vec<(f32, f32)>,
            h: f32,
        }
        let jn = whorls.ceil() as i32;
        let mut whs: Vec<Wh> = Vec::new();
        for j in 0..jn {
            let tb = if j == 0 { 0.0 } else { ph - TAU * j as f32 };
            let ta = ph - PI - TAU * j as f32;
            let mut wh = Wh {
                j,
                tb,
                ab: if j == 0 { ph } else { 0.0 },
                top: vec![],
                bot: vec![],
                rcap: vec![],
                lcap: vec![],
                h: 0.0,
            };
            for i in 0..=18 {
                let th = ta + (tb - ta) * i as f32 / 18.0;
                wh.top.push(gp(th, PI / 2.0));
                wh.bot.push(gp(th, -PI / 2.0));
            }
            for i in 0..=12 {
                wh.rcap.push(gp(tb, PI / 2.0 - PI * i as f32 / 12.0));
                wh.lcap.push(gp(ta, -PI / 2.0 + PI * i as f32 / 12.0));
            }
            wh.h = wh.top[9].1 - wh.bot[9].1;
            whs.push(wh);
        }
        let canal_len = (if canal == 2 { 1.5 } else { 0.6 }) * aperture;
        let canal_tip = {
            let b = gp(0.0, -PI / 2.0);
            (b.0 - hx * 0.3, b.1 - canal_len)
        };
        let mut bound_pts: Vec<(f32, f32)> = vec![(0.0, 0.0)];
        for wh in &whs {
            bound_pts.extend(wh.top.iter().copied());
            bound_pts.extend(wh.bot.iter().copied());
            bound_pts.extend(wh.rcap.iter().copied());
            bound_pts.extend(wh.lcap.iter().copied());
        }
        if canal > 0 {
            bound_pts.push(canal_tip);
        }
        let xf = fit(c, r, &bound_pts);
        let unit = (xf(1.0, 0.0).x - xf(0.0, 0.0).x).abs();
        let pen = (0.028 * r).clamp(0.45, 1.1);
        let gth = |wh: &Wh, a: f32| -> f32 { wh.tb + wh.ab - a };
        let galong = |wh: &Wh, psi: f32, a0: f32, a1: f32| -> Vec<Pt> {
            let (a0, a1) = (a0.max(wh.ab), a1.max(wh.ab));
            (0..=12)
                .map(|i| {
                    let p = gp(gth(wh, a0 + (a1 - a0) * i as f32 / 12.0), psi);
                    xf(p.0, p.1)
                })
                .collect()
        };
        // canal behind body whorl
        if canal > 0 {
            let a_pt = whs[0].lcap[2];
            let o_pt = gp(0.0, -0.7);
            let mid = (
                0.45 * a_pt.0 + 0.55 * canal_tip.0 + hx * 0.1,
                0.5 * (a_pt.1 + canal_tip.1),
            );
            let mid2 = (
                0.5 * (o_pt.0 + canal_tip.0) + hx * 0.05,
                0.45 * o_pt.1 + 0.55 * canal_tip.1,
            );
            let path_pts = xpts(&xf, &[a_pt, mid, canal_tip, mid2, o_pt]);
            fill(
                &mut self.out,
                closed(&path_pts),
                gt(self.pal, g, t + rng.sym(0.02)),
            );
            fill(
                &mut self.out,
                ribbon(
                    &xpts(&xf, &[o_pt, mid2, canal_tip]),
                    0.17 * unit,
                    0.025 * unit,
                ),
                gt(self.pal, g, 0.08).alpha(0.3),
            );
            fill(
                &mut self.out,
                swell(&xpts(&xf, &[a_pt, mid, canal_tip]), 0.06 * unit),
                white(self.pal).alpha(0.3),
            );
            stroke(
                &mut self.out,
                closed(&path_pts),
                gt(self.pal, g, 0.05).alpha(0.85),
                pen * 0.9,
            );
        }
        // whorls oldest first
        for wh in whs.iter().rev() {
            let h_px = wh.h.abs() * unit;
            if h_px < 1.2 && wh.j != 0 {
                continue;
            }
            let mut poly_pts = xpts(&xf, &wh.rcap);
            poly_pts.extend(xpts(&xf, &wh.bot).iter().rev());
            poly_pts.extend(xpts(&xf, &wh.lcap));
            poly_pts.extend(xpts(&xf, &wh.top));
            fill(
                &mut self.out,
                closed(&poly_pts),
                gt(self.pal, g, t + rng.sym(0.03)),
            );
            if fine && h_px > 5.0 {
                let h = wh.h.abs();
                // suture shadow, underside, dark cap, lit side
                let cen = xf(
                    (wh.top[9].0 + wh.bot[9].0) / 2.0,
                    (wh.top[9].1 + wh.bot[9].1) / 2.0,
                );
                let inset = |pts: &[Pt], k: f32| -> Vec<Pt> {
                    pts.iter().map(|p| cen.add(p.sub(cen).scale(k))).collect()
                };
                let bot_rev: Vec<Pt> = xpts(&xf, &wh.bot).into_iter().rev().collect();
                let darkcap = if hx > 0.0 { &wh.rcap } else { &wh.lcap };
                let mut shade_path = ribbon(
                    &inset(&xpts(&xf, &wh.top), 0.92),
                    0.06 * h * unit,
                    0.08 * h * unit,
                );
                shade_path.extend(ribbon(
                    &inset(&bot_rev, 0.92),
                    0.07 * h * unit,
                    0.11 * h * unit,
                ));
                shade_path.extend(ribbon(
                    &inset(&xpts(&xf, darkcap), 0.9),
                    0.09 * h * unit,
                    0.09 * h * unit,
                ));
                fill(&mut self.out, shade_path, gt(self.pal, g, 0.08).alpha(0.25));
                let lit = if hx > 0.0 {
                    galong(wh, 0.44, 2.88, 1.75)
                } else {
                    galong(wh, 0.44, 0.26, 1.40)
                };
                fill(
                    &mut self.out,
                    swell(&lit, 0.11 * h * unit),
                    white(self.pal).alpha(if wh.j == 0 { 0.45 } else { 0.35 }),
                );
                if h_px > 18.0 {
                    mottle(&mut self.out, &poly_pts, gt(self.pal, g, t), rng, 1);
                }
                // pattern
                match pattern {
                    1 => {
                        for b in 1..=2 {
                            let p0 = (50.0 - 35.0 * b as f32).to_radians();
                            let mut pts = galong(wh, p0, 0.0, PI);
                            pts.extend(galong(wh, p0 - 0.28, 0.0, PI).iter().rev());
                            fill(
                                &mut self.out,
                                closed(&pts),
                                gt(self.pal, g, t - 0.22).alpha(0.5),
                            );
                        }
                    }
                    2 => {
                        let mut flam: Vec<Seg> = Vec::new();
                        for k in 0..7 {
                            let a = PI * (k as f32 + rng.range(0.3, 0.7)) / 7.0;
                            let pts: Vec<Pt> = (0..=4)
                                .map(|i| {
                                    let p = gp(
                                        gth(wh, a.max(wh.ab)) - rng.sym(0.1),
                                        1.4 - 2.8 * i as f32 / 4.0,
                                    );
                                    xf(p.0, p.1)
                                })
                                .collect();
                            flam.extend(ribbon(
                                &pts,
                                0.02 * h * unit,
                                0.06 * h * unit * rng.range(0.7, 1.3),
                            ));
                        }
                        fill(&mut self.out, flam, gt(self.pal, g, t - 0.26).alpha(0.5));
                    }
                    3 => {
                        let mut dots: Vec<Seg> = Vec::new();
                        for _ in 0..rng.int(6, 11) {
                            let p = gp(
                                gth(wh, rng.range(0.26f32.max(wh.ab), 2.88)),
                                rng.range(-1.05, 1.05),
                            );
                            dots.extend(circle_path(
                                xf(p.0, p.1),
                                h * rng.range(0.04, 0.07) * unit,
                            ));
                        }
                        fill(&mut self.out, dots, gt(self.pal, g, t - 0.26).alpha(0.6));
                    }
                    _ => {}
                }
                // sculpture
                let lam = w_exp.powf(wh.tb / TAU);
                if (sculpture == 1 || sculpture == 3 || sculpture == 4) && ribs > 0 {
                    let half = ribs as f32 / 2.0;
                    let gap = y0 * lam * (PI / half) * unit;
                    if gap > 1.6 {
                        let wide = if sculpture == 3 { 0.14 } else { 0.22 };
                        let mut dark: Vec<Vec<Pt>> = Vec::new();
                        let mut lite: Vec<Vec<Pt>> = Vec::new();
                        let mut knobs: Vec<Seg> = Vec::new();
                        for k in 1..=(half + 0.5) as i32 {
                            let a = (PI * (k as f32 - 0.5) / half).max(wh.ab);
                            let th = gth(wh, a);
                            let fr = a.sin().max(0.15);
                            if sculpture == 4 {
                                let p = gp(th, 1.08);
                                knobs.extend(circle_path(xf(p.0, p.1), 0.3 * gap * fr * 0.5));
                            } else {
                                let across: Vec<Pt> = [1.4, 0.49, -0.49, -1.4]
                                    .iter()
                                    .map(|&psi| {
                                        let p = gp(th, psi);
                                        xf(p.0, p.1)
                                    })
                                    .collect();
                                dark.push(across);
                                let across2: Vec<Pt> = [1.4, 0.49, -0.49, -1.4]
                                    .iter()
                                    .map(|&psi| {
                                        let p = gp(th + hx * 0.07, psi);
                                        xf(p.0, p.1)
                                    })
                                    .collect();
                                lite.push(across2);
                                let _ = (wide, fr);
                            }
                        }
                        lines(
                            &mut self.out,
                            &dark,
                            gt(self.pal, g, t - 0.2).alpha(0.32),
                            (gap * 0.2).clamp(0.4, 2.6),
                        );
                        lines(
                            &mut self.out,
                            &lite,
                            white(self.pal).alpha(0.35),
                            (gap * 0.09).clamp(0.3, 1.4),
                        );
                        fill(&mut self.out, knobs, gt(self.pal, g, t - 0.2).alpha(0.45));
                    }
                }
                if (sculpture == 2 || sculpture == 3) && cords > 0 && h_px > 8.0 {
                    let mut dark: Vec<Vec<Pt>> = Vec::new();
                    let mut lite: Vec<Vec<Pt>> = Vec::new();
                    for cc in 1..=cords {
                        let psi = 1.31 - 2.62 * cc as f32 / (cords + 1) as f32;
                        dark.push(galong(wh, psi, 0.05, 3.09));
                        lite.push(galong(wh, psi + 0.087, 0.05, 3.09));
                    }
                    lines(
                        &mut self.out,
                        &dark,
                        gt(self.pal, g, t - 0.2).alpha(0.32),
                        pen * 0.45,
                    );
                    lines(
                        &mut self.out,
                        &lite,
                        white(self.pal).alpha(0.26),
                        pen * 0.35,
                    );
                }
            }
            stroke(
                &mut self.out,
                closed(&poly_pts),
                gt(self.pal, g, 0.05).alpha(0.85),
                pen * if wh.j == 0 { 1.0 } else { 0.75 },
            );
        }
        // apex tip
        let apex = gp(-TAU * jn as f32, PI / 2.0);
        fill(
            &mut self.out,
            circle_path(xf(apex.0, apex.1), (0.02 * unit).max(0.8)),
            gt(self.pal, g, 0.08).alpha(0.8),
        );
        if !back {
            // mouth face-on: porcelain inside, deep/glow, columella, lip
            let ring: Vec<(f32, f32)> = (0..24).map(|i| gp(0.0, TAU * i as f32 / 24.0)).collect();
            let cen = {
                let lam = 1.0;
                (hx * y0 * lam * ph.cos(), -x0 * lam)
            };
            if lip == 2 {
                let flange: Vec<Pt> = (-5..=5)
                    .map(|i| {
                        let p = gp(0.0, 0.244 * i as f32);
                        xf(cen.0 + 1.2 * (p.0 - cen.0), cen.1 + 1.06 * (p.1 - cen.1))
                    })
                    .collect();
                let mut pts = flange.clone();
                pts.extend((-5..=5).rev().map(|i| {
                    let p = gp(0.0, 0.244 * i as f32);
                    xf(p.0, p.1)
                }));
                fill(&mut self.out, closed(&pts), gt(self.pal, g, t + 0.06));
                stroke(
                    &mut self.out,
                    curve_path(&flange),
                    gt(self.pal, g, 0.05).alpha(0.85),
                    pen * 0.8,
                );
            }
            let ring_pts = xpts(&xf, &ring);
            fill(
                &mut self.out,
                closed(&ring_pts),
                gt(self.pal, g, (t + 0.17).min(0.78)),
            );
            if fine {
                let deep: Vec<Pt> = (0..=6)
                    .map(|i| {
                        let p = gp(0.0, 1.66 + 1.92 * i as f32 / 6.0);
                        xf(cen.0 + 0.72 * (p.0 - cen.0), cen.1 + 0.75 * (p.1 - cen.1))
                    })
                    .collect();
                fill(
                    &mut self.out,
                    swell(&deep, 0.25 * unit),
                    gt(self.pal, g, 0.12).alpha(0.45),
                );
                fill(
                    &mut self.out,
                    swell(&deep, 0.12 * unit),
                    gt(self.pal, g, 0.08).alpha(0.35),
                );
                let glow: Vec<Pt> = (0..=6)
                    .map(|i| {
                        let p = gp(0.0, -1.05 + 2.09 * i as f32 / 6.0);
                        xf(cen.0 + 0.72 * (p.0 - cen.0), cen.1 + 0.78 * (p.1 - cen.1))
                    })
                    .collect();
                fill(
                    &mut self.out,
                    swell(&glow, 0.15 * unit),
                    white(self.pal).alpha(0.45),
                );
                let col: Vec<Pt> = (0..=6)
                    .map(|i| {
                        let p = gp(0.0, 2.18 + 1.92 * i as f32 / 6.0);
                        xf(cen.0 + 0.82 * (p.0 - cen.0), cen.1 + 0.88 * (p.1 - cen.1))
                    })
                    .collect();
                fill(
                    &mut self.out,
                    swell(&col, 0.11 * unit),
                    white(self.pal).alpha(0.35),
                );
                if lip == 1 {
                    let lip_pts: Vec<Pt> = (-5..=5)
                        .map(|i| {
                            let p = gp(0.0, 0.244 * i as f32);
                            xf(cen.0 + 0.9 * (p.0 - cen.0), cen.1 + 0.94 * (p.1 - cen.1))
                        })
                        .collect();
                    fill(
                        &mut self.out,
                        swell(&lip_pts, 0.08 * unit),
                        white(self.pal).alpha(0.55),
                    );
                }
            }
            // outline only the outer (right) arc of the mouth
            let arc_pts: Vec<Pt> = (0..=12)
                .map(|i| {
                    let p = gp(0.0, PI / 2.0 - PI * i as f32 / 12.0);
                    xf(p.0, p.1)
                })
                .collect();
            stroke(
                &mut self.out,
                curve_path(&arc_pts),
                gt(self.pal, g, 0.05).alpha(0.85),
                pen,
            );
            if canal > 0 {
                // open channel from mouth down canal
                let b = gp(0.0, -PI / 2.0);
                let chan = xpts(
                    &xf,
                    &[
                        b,
                        (
                            0.5 * (b.0 + canal_tip.0) + hx * 0.06,
                            0.5 * (b.1 + canal_tip.1),
                        ),
                        (canal_tip.0 + hx * 0.03, canal_tip.1 + 0.12 * canal_len),
                    ],
                );
                fill(
                    &mut self.out,
                    ribbon(&chan, 0.16 * unit, 0.02 * unit),
                    gt(self.pal, g, (t + 0.17).min(0.78)),
                );
                let edge = xpts(
                    &xf,
                    &[
                        (b.0 - hx * 0.12, b.1 + 0.05),
                        (
                            0.5 * (b.0 + canal_tip.0) - hx * 0.02,
                            0.5 * (b.1 + canal_tip.1),
                        ),
                        (canal_tip.0 + hx * 0.03, canal_tip.1 + 0.12 * canal_len),
                    ],
                );
                stroke(
                    &mut self.out,
                    curve_path(&edge),
                    gt(self.pal, g, 0.08).alpha(0.7),
                    pen * 0.6,
                );
            }
        }
    }

    // ---------------------------------------------------------------- cowrie
    fn cowrie(&mut self, c: Pt, r: f32, rng: &mut Rng) {
        let fine = r > 15.0;
        let g = ground_shell(rng, &[(0, 2), (2, 1), (1, 1)]);
        let mut t = rng.range(0.28, 0.42) - 0.04;
        let aspect = rng.range(0.55, 0.72);
        let pattern = wpick(rng, &[(3, 3), (1, 1), (0, 1)]); // dots bands none
        let under = rng.chance(0.25);
        if g.dt > 0.0 {
            t = (t + 0.25).min(0.72);
        }
        if g.dt < 0.0 {
            t -= 0.12;
        }
        if under {
            t = (t + 0.22).min(0.78);
        }
        let egg: Vec<(f32, f32)> = (0..36)
            .map(|i| {
                let u = TAU * i as f32 / 36.0;
                (
                    0.5 * u.cos(),
                    0.5 * aspect * u.sin() * (1.0 + 0.08 * u.cos()),
                )
            })
            .collect();
        let xf = fit(c, r, &egg);
        let unit = (xf(1.0, 0.0).x - xf(0.0, 0.0).x).abs();
        let pen = (0.028 * r).clamp(0.45, 1.1);
        let egg_pts = xpts(&xf, &egg);
        fill(&mut self.out, closed(&egg_pts), gt(self.pal, g, t));
        if fine {
            // lower edge shadow
            let lower: Vec<Pt> = egg[20..33]
                .iter()
                .map(|&(x, y)| xf(x * 0.95, y * 0.92))
                .collect();
            fill(
                &mut self.out,
                ribbon(&lower, 0.02 * aspect * unit, 0.06 * aspect * unit),
                gt(self.pal, g, 0.08).alpha(0.3),
            );
            if under {
                stroke(
                    &mut self.out,
                    closed(&egg_pts),
                    gt(self.pal, g, t - 0.3).alpha(0.35),
                    0.1 * aspect * unit,
                );
                let slit: Vec<Pt> = (0..=8)
                    .map(|i| {
                        xf(
                            -0.46 + 0.92 * i as f32 / 8.0,
                            0.04 * aspect * (PI * i as f32 / 8.0).sin() - 0.02 * aspect,
                        )
                    })
                    .collect();
                fill(
                    &mut self.out,
                    swell(&slit, 0.03 * aspect * unit),
                    gt(self.pal, g, 0.08).alpha(0.9),
                );
                let mut teeth = Vec::new();
                for k in 0..16 {
                    let x = -0.4 + 0.8 * (k as f32 + 0.5) / 16.0;
                    let y = 0.04 * aspect * (PI * (x + 0.46) / 0.92).sin() - 0.02 * aspect;
                    for side in [-1.0, 1.0] {
                        teeth.push(vec![
                            xf(x, y + side * 0.035 * aspect),
                            xf(x, y + side * 0.11 * aspect),
                        ]);
                    }
                }
                lines(
                    &mut self.out,
                    &teeth,
                    gt(self.pal, g, t - 0.25).alpha(0.55),
                    pen * 0.5,
                );
            } else {
                if pattern == 3 {
                    let mut dots: Vec<Seg> = Vec::new();
                    for _ in 0..rng.int(18, 33) {
                        let (x, y) = (rng.range(-0.4, 0.4), rng.range(-0.38, 0.38) * aspect);
                        // keep inside egg approx
                        if (x / 0.5).powi(2) + (y / (0.5 * aspect)).powi(2) > 0.85 {
                            continue;
                        }
                        dots.extend(circle_path(
                            xf(x, y),
                            aspect * rng.range(0.025, 0.06) * unit,
                        ));
                    }
                    fill(&mut self.out, dots, gt(self.pal, g, t - 0.28).alpha(0.65));
                } else if pattern == 1 {
                    for b in 0..3 {
                        let x = -0.3 + 0.3 * b as f32;
                        let stripe = xpts(
                            &xf,
                            &[(x, -0.45 * aspect), (x + 0.02, 0.0), (x, 0.45 * aspect)],
                        );
                        fill(
                            &mut self.out,
                            ribbon(&stripe, 0.05 * unit, 0.05 * unit),
                            gt(self.pal, g, t - 0.24).alpha(0.5),
                        );
                    }
                }
                let ml: Vec<Pt> = (0..=6)
                    .map(|i| {
                        xf(
                            -0.42 + 0.84 * i as f32 / 6.0,
                            0.1 * aspect + 0.015 * (TAU * i as f32 / 6.0).sin(),
                        )
                    })
                    .collect();
                stroke(
                    &mut self.out,
                    poly(&ml),
                    white(self.pal).alpha(0.5),
                    pen * 0.6,
                );
                let gl: Vec<Pt> = (0..=4)
                    .map(|i| {
                        xf(
                            -0.3 + 0.45 * i as f32 / 4.0,
                            0.22 * aspect + 0.03 * aspect * (PI * i as f32 / 4.0).sin(),
                        )
                    })
                    .collect();
                fill(
                    &mut self.out,
                    swell(&gl, 0.045 * aspect * unit),
                    white(self.pal).alpha(0.45),
                );
            }
        }
        stroke(
            &mut self.out,
            closed(&egg_pts),
            gt(self.pal, g, 0.05).alpha(0.85),
            pen,
        );
        for side in [-1.0, 1.0] {
            let seg = vec![
                xf(side * 0.5, 0.03 * aspect),
                xf(side * 0.45, 0.0),
                xf(side * 0.5, -0.03 * aspect),
            ];
            stroke(
                &mut self.out,
                poly(&seg),
                gt(self.pal, g, 0.05).alpha(0.8),
                pen * 0.7,
            );
        }
    }
}
