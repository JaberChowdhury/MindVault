use crate::*;
use std::f32::consts::{PI, TAU};

impl Painter<'_> {
    /// Raup-style coiled shell: logarithmic spiral tube with chambers.

    pub(crate) fn shell_spiral(&mut self, c: Pt, r: f32, rng: &mut Rng) {
        let turns = rng.range(2.6, 3.4);
        let mut outer = Vec::new();
        let steps = 90;
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let a = t * turns * TAU;
            let rad = r * (0.08 + 0.92 * t.powf(1.6));
            outer.push(Pt::new(c.x + rad * a.cos(), c.y + rad * a.sin()));
        }
        // Tube walls: offset spirals either side of the centreline.
        for side in [-1.0, 1.0] {
            let pts: Vec<Pt> = outer
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let t = i as f32 / steps as f32;
                    let tube = r * 0.34 * t.powf(1.6);
                    let d = p.sub(c).norm();
                    p.add(d.scale(side * tube))
                })
                .collect();
            self.out.push(Shape::stroked(
                curve_path(&pts),
                self.pal.ink.alpha(0.65),
                0.9,
            ));
        }
        // Chamber walls across the tube.
        for i in (6..steps).step_by(5) {
            let t = i as f32 / steps as f32;
            let tube = r * 0.34 * t.powf(1.6);
            let d = outer[i].sub(c).norm();
            self.out.push(Shape::stroked(
                curve_path(&[
                    outer[i].add(d.scale(-tube)),
                    outer[i].add(d.scale(tube * 0.4)),
                    outer[i].add(d.scale(tube)),
                ]),
                self.pal.ink.alpha(0.5),
                0.7,
            ));
        }
        wash(
            &mut self.out,
            &circle_path(c, r * 0.98),
            self.pal.pale.alpha(0.55),
            self.pal.ink,
            rng,
        );
    }

    pub(crate) fn shell(&mut self, kind: usize, c: Pt, r: f32, rng: &mut Rng) {
        let ink = self.pal.ink;
        match kind % 6 {
            0 | 1 => self.shell_spiral(c, r, rng), // ammonite / nautilus
            2 => {
                // Bivalve: fan with ribs.
                let hinge = Pt::new(c.x, c.y + r * 0.75);
                let mut path = vec![Seg::Move(hinge)];
                for i in 0..=16 {
                    let a = -1.25 + i as f32 / 16.0 * 2.5;
                    let rr = r * (1.0 + 0.06 * (a * 9.0).sin());
                    path.push(Seg::Line(polar(hinge, rr, a)));
                }
                path.push(Seg::Close);
                wash(&mut self.out, &path, self.pal.pale.mix(col_of(self.pal), 0.4), ink, rng);
                for i in 0..9 {
                    let a = -1.15 + i as f32 / 8.0 * 2.3;
                    self.out.push(Shape::stroked(
                        vec![Seg::Move(hinge), Seg::Line(polar(hinge, r * 0.97, a))],
                        ink.alpha(0.45),
                        0.7,
                    ));
                }
                for ring in [0.4, 0.65, 0.85] {
                    let pts: Vec<Pt> = (0..=16)
                        .map(|i| polar(hinge, r * ring, -1.2 + i as f32 / 16.0 * 2.4))
                        .collect();
                    self.out.push(Shape::stroked(
                        curve_path(&pts),
                        ink.alpha(0.35),
                        0.6,
                    ));
                }
            }
            3 => {
                // Whelk: stacked whorls tapering to a spire.
                let mut y = c.y - r;
                let mut w = r * 0.22;
                for i in 0..6 {
                    let h = r * (0.3 + i as f32 * 0.07);
                    wash(
                        &mut self.out,
                        &ellipse_path(Pt::new(c.x, y + h * 0.5), w, h * 0.62, 0.0),
                        self.pal.pale.mix(col_of(self.pal), 0.35),
                        ink,
                        rng,
                    );
                    y += h * 0.82;
                    w *= 1.32;
                }
                let lip = petal_path(
                    Pt::new(c.x - w * 0.4, y),
                    Pt::new(c.x + w * 0.15, y + r * 0.55),
                    r * 0.3,
                    0.5,
                );
                wash(&mut self.out, &lip, self.pal.pale, ink, rng);
            }
            4 => {
                // Cowrie: glossy oval, toothed slit.
                wash(
                    &mut self.out,
                    &ellipse_path(c, r * 0.72, r * 0.95, 0.25),
                    self.pal.pale.mix(self.pal.accent, 0.25),
                    ink,
                    rng,
                );
                self.out.push(Shape::stroked(
                    curve_path(&[
                        Pt::new(c.x - r * 0.18, c.y - r * 0.8),
                        Pt::new(c.x, c.y),
                        Pt::new(c.x + r * 0.18, c.y + r * 0.8),
                    ]),
                    ink.alpha(0.7),
                    1.2,
                ));
                for i in 0..9 {
                    let t = i as f32 / 8.0;
                    let p = Pt::new(c.x - r * 0.18 + t * r * 0.36, c.y - r * 0.8 + t * r * 1.6);
                    self.out.push(Shape::stroked(
                        vec![
                            Seg::Move(Pt::new(p.x - r * 0.16, p.y)),
                            Seg::Line(Pt::new(p.x + r * 0.16, p.y)),
                        ],
                        ink.alpha(0.55),
                        0.8,
                    ));
                }
            }
            _ => {
                // Turret: tall spire of whorls.
                let mut y = c.y + r;
                let mut w = r * 0.55;
                for _ in 0..7 {
                    let h = r * 0.34;
                    wash(
                        &mut self.out,
                        &ellipse_path(Pt::new(c.x, y - h * 0.5), w, h * 0.6, 0.0),
                        self.pal.pale.mix(col_of(self.pal), 0.4),
                        ink,
                        rng,
                    );
                    y -= h * 0.8;
                    w *= 0.82;
                }
            }
        }
    }
}

pub(crate) fn col_of(pal: &Palette) -> Paint {
    pal.mid
}
