use crate::*;
use std::f32::consts::{PI, TAU};

// ---------------------------------------------------------------- visitors

impl Painter<'_> {
    pub(crate) fn visitor(&mut self, kind: VisitorKind, c: Pt, r: f32, flip: f32, rng: &mut Rng) {
        let ink = self.pal.ink;
        let col = self.pal.mid;
        match kind {
            VisitorKind::Butterfly | VisitorKind::Moth | VisitorKind::Hawkmoth => {
                let moth = kind != VisitorKind::Butterfly;
                for s in [-1.0, 1.0] {
                    // Forewing and hindwing.
                    let fore = petal_path(
                        c,
                        Pt::new(c.x + s * r * 1.05, c.y - r * if moth { 0.35 } else { 0.75 }),
                        r * 0.52,
                        0.5,
                    );
                    wash(&mut self.out, &fore, col, ink, rng);
                    let hind = petal_path(
                        c,
                        Pt::new(c.x + s * r * 0.85, c.y + r * 0.7),
                        r * 0.44,
                        0.5,
                    );
                    wash(&mut self.out, &hind, col.shade(0.18), ink, rng);
                    // Eyespot.
                    let eye = Pt::new(c.x + s * r * 0.68, c.y - r * 0.42);
                    wash(
                        &mut self.out,
                        &circle_path(eye, r * 0.17),
                        self.pal.accent.mix(ink, 0.3),
                        ink,
                        rng,
                    );
                    self.out.push(Shape::filled(
                        circle_path(eye, r * 0.07),
                        self.pal.deep.alpha(0.9),
                    ));
                    // Antenna with club.
                    let tip = Pt::new(c.x + s * r * 0.55, c.y - r * 1.05);
                    self.out.push(Shape::stroked(
                        curve_path(&[Pt::new(c.x, c.y - r * 0.55), Pt::new(c.x + s * r * 0.3, c.y - r * 0.9), tip]),
                        self.pal.deep.alpha(0.8),
                        0.8,
                    ));
                    self.out.push(Shape::filled(
                        circle_path(tip, r * 0.07),
                        self.pal.deep.alpha(0.9),
                    ));
                }
                wash(
                    &mut self.out,
                    &ellipse_path(c, r * 0.16, r * 0.72, 0.0),
                    self.pal.deep,
                    ink,
                    rng,
                );
            }
            VisitorKind::Bee | VisitorKind::Hoverfly | VisitorKind::Bumblebee | VisitorKind::SolitaryBee => {
                let hover = kind == VisitorKind::Hoverfly;
                for s in [-1.0, 1.0] {
                    let wing = ellipse_path(
                        Pt::new(c.x + s * r * 0.45, c.y - r * 0.55),
                        r * 0.62,
                        r * 0.26,
                        s * -0.6,
                    );
                    self.out.push(Shape {
                        path: wing,
                        fill: Some(self.pal.pale.alpha(0.4)),
                        stroke: Some(ink.alpha(0.5)),
                        width: 0.6,
                    });
                }
                wash(
                    &mut self.out,
                    &ellipse_path(c, r * 0.78, r * 0.52, flip * 0.3),
                    if hover {
                        self.pal.accent.mix(ink, 0.35)
                    } else {
                        self.pal.accent.mix(col, 0.45)
                    },
                    ink,
                    rng,
                );
                for i in -1..=1 {
                    let x = c.x + i as f32 * r * 0.34;
                    self.out.push(Shape::stroked(
                        curve_path(&[
                            Pt::new(x, c.y - r * 0.48),
                            Pt::new(x + r * 0.1, c.y),
                            Pt::new(x, c.y + r * 0.48),
                        ]),
                        self.pal.deep.alpha(0.75),
                        r * 0.14,
                    ));
                }
                wash(
                    &mut self.out,
                    &circle_path(Pt::new(c.x + flip * r * 0.85, c.y - r * 0.1), r * 0.3),
                    self.pal.deep,
                    ink,
                    rng,
                );
                for s in [-1.0, 1.0] {
                    self.out.push(Shape::stroked(
                        curve_path(&[
                            Pt::new(c.x - r * 0.2, c.y + r * 0.45),
                            Pt::new(c.x - r * 0.35, c.y + r * 0.85),
                            Pt::new(c.x + s * r * 0.15, c.y + r * 1.0),
                        ]),
                        self.pal.deep.alpha(0.8),
                        0.9,
                    ));
                }
            }
            VisitorKind::Dragonfly | VisitorKind::Damselfly => {
                for s in [-1.0, 1.0] {
                    for (dy, len) in [(-0.35, 1.25), (0.15, 1.05)] {
                        let wing = ellipse_path(
                            Pt::new(c.x + s * r * len * 0.62, c.y + r * dy),
                            r * len * 0.62,
                            r * 0.17,
                            s * dy * 0.8,
                        );
                        self.out.push(Shape {
                            path: wing,
                            fill: Some(self.pal.pale.alpha(0.35)),
                            stroke: Some(ink.alpha(0.55)),
                            width: 0.6,
                        });
                    }
                }
                wash(
                    &mut self.out,
                    &ellipse_path(Pt::new(c.x, c.y + r * 0.55), r * 0.13, r * 0.95, 0.0),
                    col,
                    ink,
                    rng,
                );
                wash(
                    &mut self.out,
                    &circle_path(Pt::new(c.x, c.y - r * 0.45), r * 0.24),
                    self.pal.deep,
                    ink,
                    rng,
                );
            }
            VisitorKind::Ladybird | VisitorKind::Beetle => {
                for s in [-1.0, 1.0] {
                    for i in 0..3 {
                        let y = c.y - r * 0.3 + i as f32 * r * 0.35;
                        self.out.push(Shape::stroked(
                            curve_path(&[
                                Pt::new(c.x + s * r * 0.5, y),
                                Pt::new(c.x + s * r * 0.95, y + r * 0.15),
                                Pt::new(c.x + s * r * 1.05, y + r * 0.5),
                            ]),
                            self.pal.deep.alpha(0.85),
                            1.0,
                        ));
                    }
                }
                wash(
                    &mut self.out,
                    &ellipse_path(c, r * 0.72, r * 0.85, 0.0),
                    if kind == VisitorKind::Ladybird {
                        self.pal.accent.mix(ink, 0.2)
                    } else {
                        col.shade(-0.1)
                    },
                    ink,
                    rng,
                );
                self.out.push(Shape::stroked(
                    vec![
                        Seg::Move(Pt::new(c.x, c.y - r * 0.8)),
                        Seg::Line(Pt::new(c.x, c.y + r * 0.85)),
                    ],
                    self.pal.deep.alpha(0.8),
                    1.0,
                ));
                for _ in 0..7 {
                    let p = Pt::new(
                        c.x + rng.range(-0.5, 0.5) * r,
                        c.y + rng.range(-0.6, 0.7) * r,
                    );
                    self.out.push(Shape::filled(
                        circle_path(p, r * 0.1),
                        self.pal.deep.alpha(0.85),
                    ));
                }
                wash(
                    &mut self.out,
                    &circle_path(Pt::new(c.x, c.y - r * 0.95), r * 0.3),
                    self.pal.deep,
                    ink,
                    rng,
                );
            }
            VisitorKind::Caterpillar => {
                let n = 8;
                for i in 0..n {
                    let t = i as f32 / (n - 1) as f32;
                    let p = Pt::new(
                        c.x + (t - 0.5) * 2.0 * r,
                        c.y - (t * PI).sin() * r * 0.45,
                    );
                    wash(
                        &mut self.out,
                        &circle_path(p, r * 0.3),
                        self.pal.leaf.mix(col, 0.3),
                        ink,
                        rng,
                    );
                    self.out.push(Shape::filled(
                        circle_path(Pt::new(p.x, p.y - r * 0.12), r * 0.07),
                        self.pal.accent.alpha(0.9),
                    ));
                }
            }
            VisitorKind::Snail => {
                // Foot and head.
                let foot = petal_path(
                    Pt::new(c.x - r * 0.9, c.y + r * 0.75),
                    Pt::new(c.x + r * 1.05, c.y + r * 0.55),
                    r * 0.3,
                    0.5,
                );
                wash(&mut self.out, &foot, self.pal.pale, ink, rng);
                for s in [-0.25, 0.25] {
                    let tip = Pt::new(c.x + r * (0.95 + s), c.y - r * 0.35);
                    self.out.push(Shape::stroked(
                        curve_path(&[Pt::new(c.x + r * 0.85, c.y + r * 0.4), tip]),
                        self.pal.deep.alpha(0.8),
                        1.0,
                    ));
                    self.out.push(Shape::filled(
                        circle_path(tip, r * 0.09),
                        self.pal.deep.alpha(0.9),
                    ));
                }
                self.shell_spiral(Pt::new(c.x - r * 0.25, c.y - r * 0.05), r * 0.85, rng);
            }
            VisitorKind::Bird | VisitorKind::Hummingbird => {
                let hum = kind == VisitorKind::Hummingbird;
                // Tail.
                for i in 0..3 {
                    let a = flip * (2.2 + i as f32 * 0.22);
                    let path = petal_path(c, polar(c, r * 1.25, a), r * 0.16, 0.5);
                    wash(&mut self.out, &path, col.shade(-0.05), ink, rng);
                }
                // Wing.
                let wing = petal_path(
                    c,
                    Pt::new(c.x - flip * r * 0.55, c.y - r * if hum { 1.0 } else { 0.75 }),
                    r * 0.42,
                    0.45,
                );
                wash(&mut self.out, &wing, col.shade(0.12), ink, rng);
                // Body + head.
                wash(
                    &mut self.out,
                    &ellipse_path(c, r * 0.72, r * 0.48, flip * -0.5),
                    col,
                    ink,
                    rng,
                );
                let head = Pt::new(c.x + flip * r * 0.78, c.y - r * 0.42);
                wash(&mut self.out, &circle_path(head, r * 0.36), col.shade(0.2), ink, rng);
                // Beak.
                let beak_len = if hum { r * 1.1 } else { r * 0.55 };
                let beak = vec![
                    Seg::Move(Pt::new(head.x + flip * r * 0.3, head.y - r * 0.1)),
                    Seg::Line(Pt::new(head.x + flip * (r * 0.3 + beak_len), head.y + r * 0.12)),
                    Seg::Line(Pt::new(head.x + flip * r * 0.3, head.y + r * 0.18)),
                    Seg::Close,
                ];
                wash(&mut self.out, &beak, self.pal.accent, ink, rng);
                self.out.push(Shape::filled(
                    circle_path(Pt::new(head.x + flip * r * 0.12, head.y - r * 0.08), r * 0.07),
                    self.pal.deep,
                ));
                // Breast blush.
                wash(
                    &mut self.out,
                    &ellipse_path(
                        Pt::new(c.x + flip * r * 0.35, c.y + r * 0.12),
                        r * 0.36,
                        r * 0.3,
                        flip * -0.5,
                    ),
                    self.pal.accent.mix(col, 0.45),
                    ink,
                    rng,
                );
            }
        }
    }

    /// Raup-style coiled shell: logarithmic spiral tube with chambers.
