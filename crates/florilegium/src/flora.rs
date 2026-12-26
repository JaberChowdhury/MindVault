use crate::*;
use std::f32::consts::{PI, TAU};

// ---------------------------------------------------------------- drawing

pub(crate) struct Painter<'a> {
    pub(crate) out: Vec<Shape>,
    pub(crate) pal: &'a Palette,
    pub(crate) theme: Theme,
}

impl Painter<'_> {
    pub(crate) fn stem(&mut self, pts: &[Pt], width: f32, rng: &mut Rng) {
        if pts.len() < 2 {
            return;
        }
        let path = curve_path(pts);
        // Tapered feel: two passes, wide pale under narrow ink.
        self.out.push(Shape::stroked(
            path.clone(),
            self.pal.leaf.alpha(0.35),
            width * 1.9,
        ));
        self.out.push(Shape::stroked(
            path,
            self.pal.deep.alpha(0.75),
            width,
        ));
        let _ = rng;
    }

    pub(crate) fn leaf(&mut self, base: Pt, angle: f32, len: f32, sp: &Species, rng: &mut Rng) {
        let tip = polar(base, len, angle);
        match self.theme {
            Theme::Geometric => {
                let side = Pt::new(angle.cos(), angle.sin()).scale(len * 0.32);
                let mid = base.add(tip).scale(0.5);
                let path = vec![
                    Seg::Move(base),
                    Seg::Line(mid.add(side)),
                    Seg::Line(tip),
                    Seg::Line(mid.sub(side)),
                    Seg::Close,
                ];
                wash(&mut self.out, &path, self.pal.leaf, self.pal.ink, rng);
            }
            Theme::Math => {
                // Leaf as a sine lens.
                let mut pts = Vec::new();
                for i in 0..=12 {
                    let t = i as f32 / 12.0;
                    let w = (t * PI).sin() * len * 0.22;
                    let p = base.add(tip.sub(base).scale(t));
                    let side = Pt::new(angle.cos(), angle.sin());
                    pts.push(p.add(side.scale(w)));
                }
                for i in (0..=12).rev() {
                    let t = i as f32 / 12.0;
                    let w = (t * PI).sin() * len * 0.22;
                    let p = base.add(tip.sub(base).scale(t));
                    let side = Pt::new(angle.cos(), angle.sin());
                    pts.push(p.sub(side.scale(w)));
                }
                let mut path = curve_path(&pts);
                path.push(Seg::Close);
                wash(&mut self.out, &path, self.pal.leaf, self.pal.ink, rng);
            }
            _ => {
                if sp.leaflets > 1 {
                    // Compound leaf: leaflets along a rachis.
                    let n = sp.leaflets;
                    for i in 0..n {
                        let t = (i as f32 + 1.0) / (n as f32 + 0.5);
                        let at = base.add(tip.sub(base).scale(t));
                        let ll = len * 0.34 * (1.0 - t * 0.35);
                        for s in [-1.0, 1.0] {
                            let lt = polar(at, ll, angle + s * 0.85);
                            let path = petal_path(at, lt, ll * sp.leaf_width, 0.4);
                            wash(&mut self.out, &path, self.pal.leaf, self.pal.ink, rng);
                        }
                    }
                    let path = petal_path(
                        base.add(tip.sub(base).scale(0.82)),
                        tip,
                        len * 0.16,
                        0.4,
                    );
                    wash(&mut self.out, &path, self.pal.leaf, self.pal.ink, rng);
                    self.out.push(Shape::stroked(
                        vec![Seg::Move(base), Seg::Line(tip)],
                        self.pal.deep.alpha(0.6),
                        0.7,
                    ));
                } else {
                    let width = len
                        * match sp.leaf {
                            LeafShape::Needle => 0.07,
                            LeafShape::Round | LeafShape::Heart => 0.5,
                            LeafShape::Lobed => 0.42,
                            _ => sp.leaf_width,
                        };
                    let path = if sp.serrated {
                        serrated_leaf(base, tip, width)
                    } else {
                        petal_path(base, tip, width, 0.38)
                    };
                    wash(&mut self.out, &path, self.pal.leaf, self.pal.ink, rng);
                    // Midrib.
                    self.out.push(Shape::stroked(
                        curve_path(&[base, base.add(tip).scale(0.5), tip]),
                        Paint::rgb(1.0,1.0,1.0).alpha(0.78),
                        1.0,
                    ));
                }
            }
        }
    }

    /// One flower (or bud / fruit, by season) centred at `c`, radius r.
    pub(crate) fn flower(&mut self, c: Pt, r: f32, sp: &Species, season: f32, rng: &mut Rng) {
        if season < 0.18 {
            return self.bud(c, r, sp, rng);
        }
        if season > 0.82 {
            return self.fruit(c, r, sp, rng);
        }
        let open = ((season - 0.18) / 0.25).clamp(0.35, 1.0);
        let col = self.pal.flower(sp);
        match sp.form {
            FlowerForm::Composite => {
                let n = sp.petals;
                for i in 0..n {
                    let a = i as f32 / n as f32 * TAU + rng.range(-0.05, 0.05);
                    let tip = polar(c, r * open, a);
                    let path = petal_path(c, tip, r * 0.13, 0.5);
                    wash(&mut self.out, &path, col, self.pal.ink, rng);
                }
                wash(
                    &mut self.out,
                    &circle_path(c, r * 0.34),
                    self.pal.accent.mix(self.pal.ink, 0.45),
                    self.pal.ink,
                    rng,
                );
                for _ in 0..14 {
                    let p = polar(c, r * 0.26 * rng.f32().sqrt(), rng.range(0.0, TAU));
                    self.out.push(Shape::filled(
                        circle_path(p, r * 0.045),
                        self.pal.deep.alpha(0.7),
                    ));
                }
            }
            FlowerForm::Umbel => {
                let n = 9 + sp.cluster;
                for i in 0..n {
                    let a = (i as f32 / n as f32 - 0.5) * 2.4;
                    let tip = polar(c, r * rng.range(0.75, 1.0), a);
                    self.out.push(Shape::stroked(
                        vec![Seg::Move(c), Seg::Line(tip)],
                        self.pal.leaf.alpha(0.7),
                        0.7,
                    ));
                    self.simple_flower(tip, r * 0.2, 5, col, rng);
                }
            }
            FlowerForm::Spike => {
                for i in 0..7 {
                    let t = i as f32 / 6.0;
                    let at = Pt::new(c.x, c.y + r - t * 2.0 * r);
                    let s = r * (0.42 - t * 0.22);
                    self.simple_flower(at, s, 5, col, rng);
                }
            }
            FlowerForm::Bell | FlowerForm::Tube => {
                // Hanging bells along a short arch.
                let n = 3 + sp.cluster / 2;
                for i in 0..n {
                    let t = i as f32 / (n - 1).max(1) as f32;
                    let at = Pt::new(
                        c.x + (t - 0.5) * 1.7 * r,
                        c.y - r * 0.5 + (t * PI).sin() * -r * 0.35 + t * r * 0.8,
                    );
                    self.bell(at, r * 0.52 * open, col, rng);
                }
            }
            FlowerForm::Pea => {
                // Banner petal up, wings, keel below.
                let banner = petal_path(c, polar(c, r, 0.0), r * 0.55, 0.45);
                wash(&mut self.out, &banner, col, self.pal.ink, rng);
                for s in [-1.0, 1.0] {
                    let wing = petal_path(c, polar(c, r * 0.8, s * 1.5), r * 0.4, 0.45);
                    wash(&mut self.out, &wing, col.shade(0.15), self.pal.ink, rng);
                }
                let keel = petal_path(c, polar(c, r * 0.75, PI), r * 0.3, 0.5);
                wash(&mut self.out, &keel, col.shade(-0.1), self.pal.ink, rng);
            }
            FlowerForm::Rose => {
                for ring in 0..3 {
                    let rr = r * (1.0 - ring as f32 * 0.27) * open;
                    let n = 5 + ring * 2;
                    for i in 0..n {
                        let a = i as f32 / n as f32 * TAU + ring as f32 * 0.5;
                        let base = polar(c, rr * 0.25, a);
                        let tip = polar(c, rr, a);
                        let path = petal_path(base, tip, rr * 0.42, 0.55);
                        wash(
                            &mut self.out,
                            &path,
                            col.shade(ring as f32 * 0.12),
                            self.pal.ink,
                            rng,
                        );
                    }
                }
                wash(
                    &mut self.out,
                    &circle_path(c, r * 0.16),
                    self.pal.accent.mix(self.pal.ink, 0.4),
                    self.pal.ink,
                    rng,
                );
            }
            FlowerForm::Orchid => {
                for i in 0..3 {
                    let a = i as f32 / 3.0 * TAU - PI / 2.0;
                    let path = petal_path(c, polar(c, r, a), r * 0.3, 0.4);
                    wash(&mut self.out, &path, col.shade(0.1), self.pal.ink, rng);
                }
                for s in [-1.0, 1.0] {
                    let path = petal_path(c, polar(c, r * 0.85, s * 2.2), r * 0.48, 0.5);
                    wash(&mut self.out, &path, col, self.pal.ink, rng);
                }
                let lip = petal_path(c, polar(c, r * 0.55, PI), r * 0.34, 0.5);
                wash(
                    &mut self.out,
                    &lip,
                    self.pal.accent.mix(col, 0.4),
                    self.pal.ink,
                    rng,
                );
            }
            FlowerForm::Lily => {
                for i in 0..6 {
                    let a = i as f32 / 6.0 * TAU;
                    let tip = polar(c, r * 1.15 * open, a);
                    let path = petal_path(c, tip, r * 0.3, 0.35);
                    wash(&mut self.out, &path, col.shade(0.22), self.pal.ink, rng);
                }
                self.stamens(c, r, sp, rng);
            }
            _ => {
                self.simple_flower(c, r * open, sp.petals, col, rng);
                self.stamens(c, r, sp, rng);
            }
        }
    }

    pub(crate) fn simple_flower(&mut self, c: Pt, r: f32, petals: usize, col: Paint, rng: &mut Rng) {
        for i in 0..petals.max(3) {
            let a = i as f32 / petals.max(3) as f32 * TAU;
            let tip = polar(c, r, a);
            let path = match self.theme {
                Theme::Geometric => {
                    let side = Pt::new(a.cos(), a.sin()).scale(r * 0.3);
                    let mid = c.add(tip).scale(0.5);
                    vec![
                        Seg::Move(c),
                        Seg::Line(mid.add(side)),
                        Seg::Line(tip),
                        Seg::Line(mid.sub(side)),
                        Seg::Close,
                    ]
                }
                _ => petal_path(c, tip, r * 0.42, 0.45),
            };
            wash(&mut self.out, &path, col, self.pal.deep, rng);
            // White streaks lifted out, fanning from the base
            // (upstream petal: 9-13 streaks, alpha 0.55-0.9).
            if self.theme != Theme::Geometric {
                let ns = rng.int(9, 13);
                for k in 0..ns {
                    let f = (k as f32 + 0.5) / ns as f32 * 2.0 - 1.0 + rng.sym(0.05);
                    let len = rng.range(0.35, 0.8) * (1.0 - 0.35 * f * f);
                    let side = Pt::new(-a.sin(), a.cos());
                    let end = c.add(tip.sub(c).scale(len)).add(side.scale(f * r * 0.30 * len));
                    let mid = c.add(tip.sub(c).scale(len * 0.55)).add(side.scale(f * r * 0.16 * len));
                    self.out.push(Shape::stroked(
                        curve_path(&[c, mid, end]),
                        Paint::rgb(1.0, 1.0, 1.0).alpha(rng.range(0.55, 0.9)),
                        (r * 0.035).clamp(0.5, 1.4),
                    ));
                }
                // Pale heart blobs at the base.
                for k in 1..=4 {
                    self.out.push(Shape::filled(
                        circle_path(c.add(tip.sub(c).scale(0.05 * k as f32)), r * 0.07 * k as f32),
                        Paint::rgb(1.0, 1.0, 1.0).alpha(0.10),
                    ));
                }
            }
        }
        // Heart: white disc, stamens, copper eye (upstream heart()).
        self.out.push(Shape::filled(circle_path(c, r * 0.13), Paint::rgb(1.0,1.0,1.0).alpha(0.9)));
        for _ in 0..14 {
            let a = rng.range(0.0, TAU);
            let d = rng.range(0.05, 0.12) * r;
            let tip = polar(c, d, a);
            self.out.push(Shape::stroked(vec![Seg::Move(c), Seg::Line(tip)], self.pal.deep.alpha(0.7), 0.5));
            self.out.push(Shape::filled(circle_path(tip, (r*0.02).max(0.5)), self.pal.deep.alpha(0.9)));
        }
        self.out.push(Shape::filled(circle_path(c, r * 0.045), self.pal.accent_k(-0.15)));
        self.out.push(Shape::filled(circle_path(c, r * 0.024), self.pal.accent_k(0.3)));
    }

    pub(crate) fn stamens(&mut self, c: Pt, r: f32, sp: &Species, rng: &mut Rng) {
        for i in 0..sp.stamens {
            let a = i as f32 / sp.stamens as f32 * TAU + rng.range(-0.2, 0.2);
            let tip = polar(c, r * rng.range(0.4, 0.62), a);
            self.out.push(Shape::stroked(
                vec![Seg::Move(c), Seg::Line(tip)],
                self.pal.deep.alpha(0.65),
                0.6,
            ));
            self.out.push(Shape::filled(
                circle_path(tip, (r * 0.06).max(0.8)),
                self.pal.accent.alpha(0.85),
            ));
        }
    }

    pub(crate) fn bell(&mut self, top: Pt, r: f32, col: Paint, rng: &mut Rng) {
        let mouth_y = top.y + r * 1.5;
        let path = vec![
            Seg::Move(Pt::new(top.x - r * 0.25, top.y)),
            Seg::Cubic(
                Pt::new(top.x - r * 0.75, top.y + r * 0.7),
                Pt::new(top.x - r * 0.85, mouth_y - r * 0.3),
                Pt::new(top.x - r * 0.95, mouth_y),
            ),
            Seg::Cubic(
                Pt::new(top.x - r * 0.4, mouth_y + r * 0.28),
                Pt::new(top.x + r * 0.4, mouth_y + r * 0.28),
                Pt::new(top.x + r * 0.95, mouth_y),
            ),
            Seg::Cubic(
                Pt::new(top.x + r * 0.85, mouth_y - r * 0.3),
                Pt::new(top.x + r * 0.75, top.y + r * 0.7),
                Pt::new(top.x + r * 0.25, top.y),
            ),
            Seg::Close,
        ];
        wash(&mut self.out, &path, col, self.pal.ink, rng);
    }

    pub(crate) fn bud(&mut self, c: Pt, r: f32, sp: &Species, rng: &mut Rng) {
        let path = petal_path(
            Pt::new(c.x, c.y + r * 0.7),
            Pt::new(c.x, c.y - r * 0.9),
            r * 0.5,
            0.45,
        );
        wash(
            &mut self.out,
            &path,
            self.pal.flower(sp).mix(self.pal.leaf, 0.35),
            self.pal.ink,
            rng,
        );
        for s in [-1.0, 1.0] {
            let sepal = petal_path(
                Pt::new(c.x, c.y + r * 0.7),
                polar(c, r * 0.85, PI + s * 0.7),
                r * 0.2,
                0.4,
            );
            wash(&mut self.out, &sepal, self.pal.leaf, self.pal.ink, rng);
        }
    }

    pub(crate) fn fruit(&mut self, c: Pt, r: f32, sp: &Species, rng: &mut Rng) {
        match sp.fruit {
            Fruit::Berries | Fruit::Nutlets => {
                for i in 0..7 {
                    let a = i as f32 / 7.0 * TAU;
                    let p = polar(c, r * 0.55, a);
                    self.out.push(Shape::stroked(
                        vec![Seg::Move(c), Seg::Line(p)],
                        self.pal.deep.alpha(0.6),
                        0.7,
                    ));
                    wash(
                        &mut self.out,
                        &circle_path(p, r * 0.3),
                        self.pal.accent.mix(self.pal.ink, 0.3),
                        self.pal.ink,
                        rng,
                    );
                }
            }
            Fruit::Pod => {
                for s in [-0.35, 0.0, 0.35] {
                    let tip = polar(c, r * 1.5, PI + s);
                    let path = petal_path(c, tip, r * 0.2, 0.4);
                    wash(
                        &mut self.out,
                        &path,
                        self.pal.leaf.mix(self.pal.accent, 0.25),
                        self.pal.ink,
                        rng,
                    );
                    for i in 1..5 {
                        let p = c.add(tip.sub(c).scale(i as f32 / 5.0));
                        self.out.push(Shape::filled(
                            circle_path(p, r * 0.09),
                            self.pal.deep.alpha(0.55),
                        ));
                    }
                }
            }
            Fruit::Hip => {
                wash(
                    &mut self.out,
                    &ellipse_path(c, r * 0.55, r * 0.75, 0.0),
                    self.pal.accent.mix(self.pal.ink, 0.25),
                    self.pal.ink,
                    rng,
                );
                for s in [-0.6, 0.0, 0.6] {
                    let path = petal_path(
                        Pt::new(c.x, c.y - r * 0.7),
                        polar(c, r * 1.05, s),
                        r * 0.14,
                        0.4,
                    );
                    wash(&mut self.out, &path, self.pal.leaf, self.pal.ink, rng);
                }
            }
            Fruit::Capsule => {
                wash(
                    &mut self.out,
                    &ellipse_path(c, r * 0.6, r * 0.8, 0.0),
                    self.pal.leaf.mix(self.pal.accent, 0.35),
                    self.pal.ink,
                    rng,
                );
                for i in -2..=2 {
                    let x = c.x + i as f32 * r * 0.24;
                    self.out.push(Shape::stroked(
                        curve_path(&[
                            Pt::new(x, c.y - r * 0.72),
                            Pt::new(x + i as f32 * r * 0.06, c.y),
                            Pt::new(x, c.y + r * 0.72),
                        ]),
                        self.pal.deep.alpha(0.5),
                        0.6,
                    ));
                }
            }
            Fruit::SeedHead => {
                wash(
                    &mut self.out,
                    &circle_path(c, r * 0.42),
                    self.pal.accent.mix(self.pal.ink, 0.5),
                    self.pal.ink,
                    rng,
                );
                for i in 0..26 {
                    let a = i as f32 / 26.0 * TAU + rng.range(-0.08, 0.08);
                    let tip = polar(c, r * rng.range(0.85, 1.15), a);
                    self.out.push(Shape::stroked(
                        vec![Seg::Move(c), Seg::Line(tip)],
                        self.pal.pale.alpha(0.8),
                        0.55,
                    ));
                    self.out.push(Shape::filled(
                        circle_path(tip, 0.9),
                        self.pal.pale.alpha(0.9),
                    ));
                }
            }
        }
    }

    pub(crate) fn tendril(&mut self, from: Pt, angle: f32, len: f32, rng: &mut Rng) {
        let mut pts = Vec::new();
        let turns = rng.range(2.0, 3.5);
        for i in 0..=28 {
            let t = i as f32 / 28.0;
            let along = polar(from, len * t, angle);
            let curl_r = len * 0.16 * t;
            let a = t * turns * TAU;
            pts.push(along.add(Pt::new(curl_r * a.cos(), curl_r * a.sin())));
        }
        self.out.push(Shape::stroked(
            curve_path(&pts),
            self.pal.leaf.alpha(0.75),
            0.8,
        ));
    }
}

pub(crate) fn serrated_leaf(base: Pt, tip: Pt, width: f32) -> Vec<Seg> {
    let axis = tip.sub(base);
    let side = Pt::new(-axis.y, axis.x).norm();
    let mut path = vec![Seg::Move(base)];
    let teeth = 9;
    for i in 1..=teeth {
        let t = i as f32 / teeth as f32;
        let w = width * (t * PI).sin().max(0.05);
        let p = base.add(axis.scale(t));
        path.push(Seg::Line(p.add(side.scale(w))));
        if i < teeth {
            let t2 = (i as f32 + 0.5) / teeth as f32;
            let w2 = width * 0.72 * (t2 * PI).sin();
            path.push(Seg::Line(base.add(axis.scale(t2)).add(side.scale(w2))));
        }
    }
    for i in (1..=teeth).rev() {
        let t = i as f32 / teeth as f32;
        let w = width * (t * PI).sin().max(0.05);
        let p = base.add(axis.scale(t));
        path.push(Seg::Line(p.sub(side.scale(w))));
        if i > 1 {
            let t2 = (i as f32 - 0.5) / teeth as f32;
            let w2 = width * 0.72 * (t2 * PI).sin();
            path.push(Seg::Line(base.add(axis.scale(t2)).sub(side.scale(w2))));
        }
    }
    path.push(Seg::Close);
    path
}

