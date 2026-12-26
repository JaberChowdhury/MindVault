use crate::*;
use std::f32::consts::{PI, TAU};

// ---------------------------------------------------------------- tracery

impl Painter<'_> {
    /// Gothic headpiece: a screen of lights under a flat arch, foils
    /// in the spandrels. `rect` is the band to fill.
    pub(crate) fn headpiece(&mut self, rect: Rect, rng: &mut Rng) {
        let ink = self.pal.ink;
        let lights = ((rect.w / 46.0).round() as usize).clamp(2, 7);
        let lw = rect.w / lights as f32;
        // Hood mould + frame.
        self.out.push(Shape::stroked(
            vec![
                Seg::Move(Pt::new(rect.x, rect.bottom())),
                Seg::Line(Pt::new(rect.x, rect.y + 4.0)),
                Seg::Line(Pt::new(rect.right(), rect.y + 4.0)),
                Seg::Line(Pt::new(rect.right(), rect.bottom())),
            ],
            ink.alpha(0.8),
            1.6,
        ));
        for i in 0..lights {
            let x = rect.x + i as f32 * lw;
            let cx = x + lw / 2.0;
            let spring_y = rect.y + rect.h * 0.42;
            // Pointed arch (two-centred).
            let arch = vec![
                Seg::Move(Pt::new(x + 3.0, rect.bottom())),
                Seg::Line(Pt::new(x + 3.0, spring_y)),
                Seg::Cubic(
                    Pt::new(x + 3.0, rect.y + rect.h * 0.16),
                    Pt::new(cx - lw * 0.18, rect.y + 7.0),
                    Pt::new(cx, rect.y + 6.0),
                ),
                Seg::Cubic(
                    Pt::new(cx + lw * 0.18, rect.y + 7.0),
                    Pt::new(x + lw - 3.0, rect.y + rect.h * 0.16),
                    Pt::new(x + lw - 3.0, spring_y),
                ),
                Seg::Line(Pt::new(x + lw - 3.0, rect.bottom())),
            ];
            wash(
                &mut self.out,
                &{
                    let mut p = arch.clone();
                    p.push(Seg::Close);
                    p
                },
                self.pal.pale.alpha(0.8),
                ink,
                rng,
            );
            self.out
                .push(Shape::stroked(arch, ink.alpha(0.85), 1.3));
            // Foil in the arch head.
            let foil_c = Pt::new(cx, rect.y + rect.h * 0.3);
            let fr = (lw * 0.2).min(rect.h * 0.17);
            for k in 0..3 {
                let a = k as f32 / 3.0 * TAU - PI / 2.0;
                let p = polar(foil_c, fr * 0.62, a);
                self.out.push(Shape::stroked(
                    circle_path(p, fr * 0.62),
                    ink.alpha(0.7),
                    0.9,
                ));
            }
            // Mullion.
            self.out.push(Shape::stroked(
                vec![
                    Seg::Move(Pt::new(cx, rect.bottom())),
                    Seg::Line(Pt::new(cx, foil_c.y + fr)),
                ],
                ink.alpha(0.6),
                1.0,
            ));
        }
        // Rose in the centre spandrel when wide enough.
        if rect.w > 150.0 {
            self.rose_window(
                Pt::new(rect.x + rect.w / 2.0, rect.y + rect.h * 0.3),
                rect.h * 0.2,
                rng,
            );
        }
    }

    pub(crate) fn rose_window(&mut self, c: Pt, r: f32, rng: &mut Rng) {
        let ink = self.pal.ink;
        wash(&mut self.out, &circle_path(c, r), self.pal.pale, ink, rng);
        self.out
            .push(Shape::stroked(circle_path(c, r), ink.alpha(0.85), 1.4));
        self.out
            .push(Shape::stroked(circle_path(c, r * 0.72), ink.alpha(0.6), 0.9));
        let n = 8;
        for i in 0..n {
            let a = i as f32 / n as f32 * TAU;
            let p = polar(c, r * 0.52, a);
            self.out.push(Shape::stroked(
                circle_path(p, r * 0.24),
                ink.alpha(0.7),
                0.9,
            ));
            self.out.push(Shape::stroked(
                vec![Seg::Move(c), Seg::Line(polar(c, r * 0.97, a + PI / n as f32))],
                ink.alpha(0.5),
                0.8,
            ));
        }
        wash(
            &mut self.out,
            &circle_path(c, r * 0.2),
            self.pal.accent.mix(ink, 0.4),
            ink,
            rng,
        );
    }

    /// Chemistry theme ornament: molecule / flask in a free disc.
    pub(crate) fn molecule(&mut self, c: Pt, r: f32, rng: &mut Rng) {
        let ink = self.pal.ink;
        if rng.chance(0.3) {
            // Erlenmeyer flask with bubbles.
            let neck = r * 0.32;
            let path = vec![
                Seg::Move(Pt::new(c.x - neck, c.y - r)),
                Seg::Line(Pt::new(c.x + neck, c.y - r)),
                Seg::Line(Pt::new(c.x + neck, c.y - r * 0.25)),
                Seg::Line(Pt::new(c.x + r * 0.85, c.y + r * 0.9)),
                Seg::Line(Pt::new(c.x - r * 0.85, c.y + r * 0.9)),
                Seg::Line(Pt::new(c.x - neck, c.y - r * 0.25)),
                Seg::Close,
            ];
            wash(&mut self.out, &path, self.pal.pale, ink, rng);
            let liquid = vec![
                Seg::Move(Pt::new(c.x - r * 0.58, c.y + r * 0.35)),
                Seg::Line(Pt::new(c.x + r * 0.58, c.y + r * 0.35)),
                Seg::Line(Pt::new(c.x + r * 0.85, c.y + r * 0.9)),
                Seg::Line(Pt::new(c.x - r * 0.85, c.y + r * 0.9)),
                Seg::Close,
            ];
            wash(&mut self.out, &liquid, col_of(self.pal), ink, rng);
            for _ in 0..6 {
                let p = Pt::new(
                    c.x + rng.range(-0.4, 0.4) * r,
                    c.y + rng.range(0.45, 0.8) * r,
                );
                self.out.push(Shape::stroked(
                    circle_path(p, rng.range(1.5, 3.5)),
                    ink.alpha(0.6),
                    0.7,
                ));
            }
            return;
        }
        // Benzene-like ring with substituents.
        let n = 6;
        let pts: Vec<Pt> = (0..n)
            .map(|i| polar(c, r * 0.72, i as f32 / n as f32 * TAU))
            .collect();
        for i in 0..n {
            let a = pts[i];
            let b = pts[(i + 1) % n];
            self.out.push(Shape::stroked(
                vec![Seg::Move(a), Seg::Line(b)],
                ink.alpha(0.85),
                1.6,
            ));
            if i % 2 == 0 {
                let mid = a.add(b).scale(0.5);
                let inner_a = a.add(mid.sub(a).scale(0.18)).add(c.sub(mid).scale(0.16));
                let inner_b = b.add(mid.sub(b).scale(0.18)).add(c.sub(mid).scale(0.16));
                self.out.push(Shape::stroked(
                    vec![Seg::Move(inner_a), Seg::Line(inner_b)],
                    ink.alpha(0.7),
                    1.2,
                ));
            }
        }
        for (i, p) in pts.iter().enumerate() {
            if i % 2 == 0 {
                let out = polar(c, r * 1.15, i as f32 / n as f32 * TAU);
                self.out.push(Shape::stroked(
                    vec![Seg::Move(*p), Seg::Line(out)],
                    ink.alpha(0.85),
                    1.6,
                ));
                wash(
                    &mut self.out,
                    &circle_path(out, r * 0.2),
                    if i == 0 {
                        self.pal.accent.mix(ink, 0.3)
                    } else {
                        col_of(self.pal)
                    },
                    ink,
                    rng,
                );
            }
        }
    }

    /// Glass theme: leaded panes — translucent shards, dark leading.
    pub(crate) fn glass_shard(&mut self, c: Pt, r: f32, rng: &mut Rng) {
        let n = 5 + rng.usize(3);
        let mut path = Vec::new();
        for i in 0..n {
            let a = i as f32 / n as f32 * TAU + rng.range(-0.15, 0.15);
            let p = polar(c, r * rng.range(0.7, 1.0), a);
            path.push(if i == 0 { Seg::Move(p) } else { Seg::Line(p) });
        }
        path.push(Seg::Close);
        let tint = *rng.pick(&[
            self.pal.mid,
            self.pal.pale,
            self.pal.leaf,
            self.pal.accent.mix(self.pal.ink, 0.4),
        ]);
        self.out.push(Shape {
            path: path.clone(),
            fill: Some(tint.alpha(0.4)),
            stroke: Some(self.pal.deep.alpha(0.9)),
            width: 1.8,
        });
        // Leading spokes.
        for seg in &path {
            if let Seg::Line(p) | Seg::Move(p) = seg {
                self.out.push(Shape::stroked(
                    vec![Seg::Move(c), Seg::Line(*p)],
                    self.pal.deep.alpha(0.55),
                    1.0,
                ));
            }
        }
    }

    pub(crate) fn crystal(&mut self, c: Pt, r: f32, rng: &mut Rng) {
        let n = 6;
        for i in 0..n {
            let a = i as f32 / n as f32 * TAU;
            let tip = polar(c, r, a);
            let side = Pt::new(a.cos(), a.sin()).scale(r * 0.2);
            let mid = c.add(tip).scale(0.5);
            let path = vec![
                Seg::Move(c),
                Seg::Line(mid.add(side)),
                Seg::Line(tip),
                Seg::Line(mid.sub(side)),
                Seg::Close,
            ];
            wash(&mut self.out, &path, self.pal.pale, self.pal.ink, rng);
        }
        wash(
            &mut self.out,
            &circle_path(c, r * 0.18),
            col_of(self.pal),
            self.pal.ink,
            rng,
        );
    }
}

