use crate::*;
use std::f32::consts::{PI, TAU};

// ---------------------------------------------------------------- drawing
// Painting ported from upstream florilegium-flora.lua (cm there,
// points here; 1cm = 28.35pt): flat wash at tone(t0), pale heart
// blobs, mottle blotches tone(t0-+0.2), dark brush strokes, pooling
// stroke tone(0.08) alpha 0.3, white streaks fanning from the base,
// fine dark veins. Repeated marks merge into single multi-subpath
// shapes, so a petal is ~7 shapes, not ~20.

pub(crate) const CM: f32 = 28.3465;
pub(crate) const WHITE: Paint = Paint {
    r: 1.0,
    g: 1.0,
    b: 1.0,
    a: 1.0,
};

pub(crate) struct Painter<'a> {
    pub(crate) out: Vec<Shape>,
    pub(crate) pal: &'a Palette,
    pub(crate) theme: Theme,
    /// Ghost lift (upstream set_lift): tones pulled toward pale.
    pub(crate) lift: f32,
}

impl<'a> Painter<'a> {
    pub(crate) fn new(pal: &'a Palette, theme: Theme) -> Self {
        Self {
            out: Vec::new(),
            pal,
            theme,
            lift: 0.0,
        }
    }
    pub(crate) fn tone(&self, t: f32) -> Paint {
        self.pal.tone_lift(t, self.lift)
    }
    fn fill(&mut self, path: Vec<Seg>, c: Paint) {
        if !path.is_empty() {
            self.out.push(Shape::filled(path, c));
        }
    }

    /// Tapered stem ribbon, tone(0.07) (upstream M.stem). Widths in
    /// points: main stems 0.085cm -> 0.028cm = 2.4 -> 0.8pt.
    pub(crate) fn stem(&mut self, pts: &[Pt], w0: f32, w1: f32) {
        if pts.len() < 2 {
            return;
        }
        let smooth = if pts.len() <= 4 {
            flatten_path(&curve_path(pts), 6)
        } else {
            pts.to_vec()
        };
        if self.theme == Theme::Glass {
            // Glass tubing (upstream theme-glass stem): navy walls,
            // pale bore, liquid thread — bore runs through branches.
            let path = curve_path(&smooth);
            let w = (w0 * 2.4).max(3.2);
            self.out
                .push(Shape::stroked(path.clone(), self.tone(0.07).alpha(0.9), w));
            self.out
                .push(Shape::stroked(path.clone(), self.tone(0.90), w * 0.62));
            self.out
                .push(Shape::stroked(path, self.tone(0.42).alpha(0.55), w * 0.28));
            return;
        }
        let c = self.tone(0.07);
        self.fill(ribbon_path(&smooth, w0, w1), c);
    }

    /// One painted petal: base at `base`, pointing along `angle`
    /// (0 = up), length `len`, half-width parameter `w` (fraction of
    /// len, upstream W), wash tone `t0`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn petal(
        &mut self,
        base: Pt,
        angle: f32,
        len: f32,
        w: f32,
        t0: f32,
        pointed: bool,
        heart: bool,
        sp: &Species,
        rng: &mut Rng,
    ) {
        let tip = polar(base, len, angle);
        let dir = Pt::new(angle.sin(), -angle.cos());
        let side = Pt::new(dir.y, -dir.x);
        let bend = rng.sym(0.08) * len;
        let notch = if !pointed && (sp.petal_notch || rng.chance(0.4)) {
            rng.range(0.03, 0.06)
        } else {
            0.0
        };
        let wave = (0.012 + sp.trait_num("petalamp", 0.03)) * len * if pointed { 0.4 } else { 1.0 };
        let phase = rng.range(0.0, 40.0);
        let half = |v: f32| {
            if pointed {
                pointed_half(w * len, v)
            } else {
                round_half(w * len, v)
            }
        };
        let outline = blade2(base, tip, bend, notch, wave, phase, half);
        self.fill(outline.clone(), self.tone(t0));
        let fine = len > 17.0 && self.lift < 0.3;
        let at = |v: f32, f: f32| {
            base.add(dir.scale(len * v))
                .add(side.scale(bend * v * v + f * half(v)))
        };
        if heart && len > 13.0 {
            // Pale heart: stacked white blobs at the base (upstream
            // 8 x alpha 0.1; merged into 3 layers here).
            for (k, a) in [(1.0f32, 0.26f32), (0.45, 0.32)] {
                let blobs: Vec<Vec<Seg>> = (0..1)
                    .map(|_| {
                        blob_path(
                            at(0.10 * k, rng.sym(0.2)),
                            w * len * 0.85 * k,
                            len * 0.30 * k,
                            angle,
                            rng,
                        )
                    })
                    .collect();
                self.fill(merge(blobs), WHITE.alpha(a));
            }
        }
        if fine {
            // Mottle dark/light + specks, merged (upstream 15 + 12).
            let mut dark = Vec::new();
            for _ in 0..5 {
                let v = rng.range(0.15, 0.92);
                let r = len * 0.12 * rng.range(0.5, 1.4);
                dark.push(blob_path(at(v, rng.sym(0.55)), r * 0.8, r, angle, rng));
            }
            for _ in 0..6 {
                let v = rng.range(0.1, 0.95);
                let r = len * rng.range(0.006, 0.016);
                dark.push(ellipse_path(
                    at(v, rng.sym(0.8)),
                    r,
                    r * 0.6,
                    rng.range(0.0, PI),
                ));
            }
            self.fill(merge(dark), self.tone(t0 - 0.20).alpha(0.17));
            let mut light = Vec::new();
            for _ in 0..3 {
                let v = rng.range(0.2, 0.95);
                let r = len * 0.12 * rng.range(0.5, 1.3);
                light.push(blob_path(at(v, rng.sym(0.55)), r * 0.8, r, angle, rng));
            }
            self.fill(merge(light), self.tone(t0 + 0.20).alpha(0.18));
            // Dark brush strokes running out from the base.
            let mut strokes = Vec::new();
            for _ in 0..rng.int(4, 6) {
                let f = rng.sym(0.9);
                let (v0, v1) = (rng.range(0.15, 0.4), rng.range(0.7, 1.0));
                strokes.push(streak_path(
                    at(v0, f * 0.8),
                    at(v0 + (v1 - v0) * 0.35, f * 0.85),
                    at(v0 + (v1 - v0) * 0.7, f * 0.9),
                    at(v1, f * 0.9),
                    len * rng.range(0.03, 0.07),
                    0.15,
                ));
            }
            self.fill(merge(strokes), self.tone(t0 - 0.25).alpha(0.20));
        }
        // Pooling at the rim (upstream tone(0.08), 1.6*unit bp, a0.3).
        if len > 14.0 {
            self.out.push(Shape {
                path: outline,
                fill: None,
                stroke: Some(self.tone(0.08).alpha(0.30)),
                width: (1.6 * len / CM).clamp(0.6, 2.2),
            });
        }
        if sp.trait_int("picotee", 0) == 1 {
            let inner = blade2(base, tip, bend, notch, wave, phase, |v| half(v) * 0.86);
            self.out.push(Shape {
                path: inner,
                fill: None,
                stroke: Some(WHITE.alpha(0.35)),
                width: (len * 0.03).clamp(0.5, 1.4),
            });
        }
        // White streaks fanning from the base (upstream 9-13 round,
        // 3-5 pointed; two alpha groups, merged).
        let ns = if pointed {
            rng.int(3, 5)
        } else {
            rng.int(9, 13)
        };
        let (mut s_hi, mut s_lo) = (Vec::new(), Vec::new());
        for k in 0..ns {
            let mut f = (k as f32 + 0.5) / ns as f32 * 2.0 - 1.0 + rng.sym(0.05);
            let mut slen = rng.range(0.35, 0.8) * (1.0 - 0.35 * f * f);
            if pointed && k == ns / 2 {
                f = 0.0;
                slen = rng.range(0.8, 0.92);
            }
            let wdt = (if pointed { 0.6 } else { 1.0 }) * rng.range(0.022, 0.045) * len;
            let path = streak_path(
                at(0.0, f * 0.06),
                at(slen * 0.3, f * 0.35),
                at(slen * 0.6, f * 0.6),
                at(slen, f * 0.85),
                wdt.max(0.5),
                0.06,
            );
            if k % 2 == 0 {
                s_hi.push(path)
            } else {
                s_lo.push(path)
            }
        }
        if len > 13.0 {
            self.fill(merge(s_hi), WHITE.alpha(0.82));
            self.fill(merge(s_lo), WHITE.alpha(0.58));
        } else {
            s_hi.extend(s_lo);
            self.fill(merge(s_hi), WHITE.alpha(0.72));
        }
    }

    /// White star heart + stamens + copper eye (upstream heart()).
    pub(crate) fn heart(&mut self, c: Pt, r: f32, np: usize, sp: &Species, rng: &mut Rng) {
        let np = np.max(3);
        let mut star = Vec::new();
        for k in 0..2 * np {
            let a = (k as f32 + 0.5) / (2 * np) as f32 * TAU + rng.sym(0.14);
            let len = rng.range(0.24, 0.36) * r;
            star.push(streak_path(
                c,
                polar(c, len * 0.35, a + 0.03),
                polar(c, len * 0.7, a - 0.03),
                polar(c, len, a),
                (0.06 * r).max(0.5),
                0.1,
            ));
        }
        self.fill(merge(star), WHITE.alpha(0.85));
        self.fill(circle_path(c, (0.13 * r).max(1.2)), WHITE.alpha(0.9));
        match sp.trait_choice("guides") {
            "dots" => {
                let n = sp.trait_int("guidecount", 4).clamp(2, 6);
                let dots: Vec<Vec<Seg>> = (0..n)
                    .map(|i| {
                        circle_path(
                            polar(c, 0.20 * r, i as f32 / n as f32 * TAU),
                            (0.035 * r).max(0.6),
                        )
                    })
                    .collect();
                self.fill(merge(dots), self.tone(0.06).alpha(0.85));
            }
            "blotch" => {
                self.fill(
                    blob_path(c, 0.20 * r, 0.16 * r, rng.range(0.0, PI), rng),
                    self.tone(0.10).alpha(0.45),
                );
            }
            "eye" => {
                self.out.push(Shape {
                    path: circle_path(c, 0.19 * r),
                    fill: None,
                    stroke: Some(self.tone(0.08).alpha(0.8)),
                    width: (r * 0.05).clamp(0.7, 1.8),
                });
            }
            _ => {}
        }
        if self.lift < 0.3 {
            let (mut lines, mut dots) = (Vec::new(), Vec::new());
            for _ in 0..14 {
                let tip = polar(c, rng.range(0.05, 0.12) * r, rng.range(0.0, TAU));
                lines.push(vec![Seg::Move(c), Seg::Line(tip)]);
                dots.push(circle_path(tip, (0.02 * r).max(0.45)));
            }
            self.out.push(Shape {
                path: merge(lines),
                fill: None,
                stroke: Some(self.tone(0.10).alpha(0.7)),
                width: 0.45,
            });
            self.fill(merge(dots), self.tone(0.05).alpha(0.9));
        }
        self.fill(
            circle_path(c, (0.042 * r).max(0.8)),
            self.pal.accent_k(-0.15),
        );
        self.fill(
            circle_path(c, (0.022 * r).max(0.45)),
            self.pal.accent_k(0.3),
        );
    }

    /// Front-facing wheel flower (upstream M.flower).
    pub(crate) fn simple_flower(
        &mut self,
        c: Pt,
        r: f32,
        petals: usize,
        t0: f32,
        sp: &Species,
        rng: &mut Rng,
    ) {
        let np = petals.max(3);
        let spin = rng.range(0.0, TAU / np as f32);
        let w = (sp.petal_width + sp.trait_num("overlap", 0.1) * 0.12).clamp(0.30, 0.48);
        let claw = sp.trait_num("claw", 0.05).clamp(0.0, 0.5) * r * 0.5;
        let cup = sp.trait_num("cup", 0.5);
        let bilateral = sp.trait_choice("symmetry") == "bilateral";
        if sp.trait_int("fused", 0) == 1 {
            self.fill(circle_path(c, r * 0.72), self.tone(t0));
        }
        for k in 0..np {
            let a = spin + k as f32 / np as f32 * TAU + rng.sym(0.10);
            let len = r
                * rng.range(0.9, 1.06)
                * (0.88 + 0.18 * cup)
                * if bilateral && a.cos().abs() < 0.4 {
                    0.82
                } else {
                    1.0
                };
            self.petal(
                polar(c, 0.04 * r + claw, a),
                a,
                len,
                w,
                t0 + rng.sym(0.04),
                false,
                true,
                sp,
                rng,
            );
        }
        self.heart(c, r, np, sp, rng);
    }

    pub(crate) fn is_glass(&self) -> bool {
        self.theme == Theme::Glass
    }

    /// Small round-petalled blossom (upstream M.blossom).
    pub(crate) fn blossom(&mut self, c: Pt, r: f32, sp: &Species, rng: &mut Rng) {
        if self.is_glass() {
            return self.molecule(c, r, rng);
        } // small molecule
        let t0 = (rng.range(0.30, 0.45) + sp.hue_shift).clamp(0.1, 0.8);
        let spin = rng.range(0.0, TAU / 5.0);
        for k in 0..5 {
            let a = spin + k as f32 / 5.0 * TAU + rng.sym(0.14);
            self.petal(
                c,
                a,
                r * rng.range(0.9, 1.08),
                rng.range(0.36, 0.44),
                t0 + rng.sym(0.05),
                false,
                true,
                sp,
                rng,
            );
        }
        self.fill(circle_path(c, 0.22 * r), WHITE.alpha(0.85));
        self.fill(circle_path(c, (0.09 * r).max(0.7)), self.tone(0.08));
    }

    /// Tiny floret (upstream M.floret): merged fill + white centre.
    pub(crate) fn floret(&mut self, c: Pt, r: f32, sp: &Species, rng: &mut Rng) {
        if self.is_glass() {
            // bubble
            self.fill(circle_path(c, r), self.tone(0.86).alpha(0.5));
            self.out.push(Shape::stroked(
                circle_path(c, r),
                self.tone(0.16).alpha(0.85),
                0.5,
            ));
            self.fill(
                circle_path(Pt::new(c.x - r * 0.32, c.y - r * 0.32), r * 0.24),
                WHITE.alpha(0.9),
            );
            return;
        }
        let star = rng.chance(0.5);
        let t0 = (rng.range(0.22, 0.42) + sp.hue_shift).clamp(0.1, 0.8);
        let ph = rng.range(0.0, TAU);
        let mut petals = Vec::new();
        for k in 0..5 {
            let a = ph + k as f32 / 5.0 * TAU + rng.sym(0.15);
            let len = r * rng.range(0.85, 1.1);
            petals.push(blade2(c, polar(c, len, a), 0.0, 0.0, 0.0, 0.0, |v| {
                if star {
                    pointed_half(0.14 * len, v)
                } else {
                    round_half(0.42 * len, v)
                }
            }));
        }
        self.fill(merge(petals), self.tone(t0));
        if r > 1.4 {
            self.fill(circle_path(c, 0.35 * r), WHITE.alpha(0.75));
        }
        self.fill(circle_path(c, (0.16 * r).max(0.5)), self.tone(0.05));
    }

    /// One flower (or bud / fruit, by season) centred at `c`, radius r.
    pub(crate) fn flower(&mut self, c: Pt, r: f32, sp: &Species, season: f32, rng: &mut Rng) {
        if self.is_glass() {
            // flask upright wherever tube arrives; salt in autumn
            if season > 0.82 {
                return self.crystal(c, r * 0.8, rng);
            }
            return self.glass_shard(c, r, rng);
        }
        let season = (season + sp.trait_num("phenology", 0.0)).clamp(0.0, 1.0);
        if season < 0.18 {
            return self.bud(c, r, sp, rng);
        }
        if season > 0.82 {
            return self.fruit(c, r, sp, rng);
        }
        let open = ((season - 0.18) / 0.25).clamp(0.35, 1.0);
        let r = r * sp.petal_len * open;
        let t0 = self.pal.flower_t(sp, Some(rng));
        match sp.form {
            FlowerForm::Composite => {
                let n = sp.petals.clamp(8, 24);
                let w = sp.petal_width.clamp(0.09, 0.20);
                for i in 0..n {
                    let a = i as f32 / n as f32 * TAU + rng.sym(0.05);
                    self.petal(
                        c,
                        a,
                        r * rng.range(0.92, 1.05),
                        w,
                        t0 + rng.sym(0.04),
                        true,
                        false,
                        sp,
                        rng,
                    );
                }
                let dr = r * sp.centre_r.max(0.17);
                self.fill(
                    circle_path(c, dr),
                    self.pal.accent_k(-0.25).mix(self.tone(0.25), 0.35),
                );
                let mut specks = Vec::new();
                for _ in 0..16 {
                    let p = polar(c, dr * 0.85 * rng.f32().sqrt(), rng.range(0.0, TAU));
                    specks.push(circle_path(p, (r * 0.03).max(0.5)));
                }
                self.fill(merge(specks), self.tone(0.05).alpha(0.65));
                self.fill(
                    circle_path(c, dr * 0.45),
                    self.pal.accent_k(0.05).alpha(0.8),
                );
            }
            FlowerForm::Umbel => self.umbel(c, r, sp, rng),
            FlowerForm::Spike => {
                let n = (sp.cluster + 4).clamp(5, 12);
                for i in 0..n {
                    let t = i as f32 / (n - 1) as f32;
                    let at = Pt::new(
                        c.x + (if i % 2 == 0 { 1.0 } else { -1.0 }) * r * 0.28 * (1.0 - t * 0.5),
                        c.y + r - t * 2.0 * r,
                    );
                    let s = r * (0.40 - t * 0.22);
                    self.out.push(Shape::stroked(
                        vec![Seg::Move(Pt::new(c.x, at.y + s * 0.4)), Seg::Line(at)],
                        self.tone(0.10).alpha(0.85),
                        0.5,
                    ));
                    if t > 0.85 {
                        self.fill(circle_path(at, s * 0.5), self.tone(t0 - 0.06));
                    } else {
                        self.floret(at, s, sp, rng);
                    }
                }
            }
            FlowerForm::Bell | FlowerForm::Tube => {
                let n = (2 + sp.cluster / 2).clamp(2, 5);
                for i in 0..n {
                    let t = if n > 1 {
                        i as f32 / (n - 1) as f32
                    } else {
                        0.5
                    };
                    let at = Pt::new(c.x + (t - 0.5) * 1.5 * r, c.y - r * 0.55 + t * r * 0.75);
                    self.bell(at, r * 0.48, t0, sp, rng);
                }
            }
            FlowerForm::Pea => {
                self.petal(c, rng.sym(0.15), r, 0.46, t0, false, true, sp, rng);
                for s in [-1.0, 1.0] {
                    self.petal(c, s * 1.45, r * 0.78, 0.38, t0 + 0.07, false, true, sp, rng);
                }
                self.petal(c, PI, r * 0.72, 0.30, t0 - 0.06, false, false, sp, rng);
                self.heart(c, r * 0.8, 5, sp, rng);
            }
            FlowerForm::Rose => {
                let t0 = t0.min(0.34);
                for ring in 0..3 {
                    let rr = r * (1.0 - ring as f32 * 0.26);
                    let n = 5 + ring * 2;
                    for i in 0..n {
                        let a = i as f32 / n as f32 * TAU + ring as f32 * 0.55 + rng.sym(0.08);
                        self.petal(
                            polar(c, rr * 0.22, a),
                            a,
                            rr * 0.82,
                            0.46,
                            t0 + ring as f32 * 0.05 + rng.sym(0.03),
                            false,
                            ring == 2,
                            sp,
                            rng,
                        );
                    }
                }
                self.fill(circle_path(c, 0.20 * r), WHITE.alpha(0.75));
                let (mut lines, mut dots) = (Vec::new(), Vec::new());
                for _ in 0..26 {
                    let tip = polar(c, r * rng.range(0.10, 0.30), rng.range(0.0, TAU));
                    lines.push(vec![Seg::Move(c), Seg::Line(tip)]);
                    dots.push(circle_path(tip, (r * 0.035).max(0.6)));
                }
                self.out.push(Shape {
                    path: merge(lines),
                    fill: None,
                    stroke: Some(self.tone(0.10).alpha(0.6)),
                    width: 0.45,
                });
                self.fill(merge(dots), self.pal.accent_k(-0.05).alpha(0.95));
                self.fill(circle_path(c, (0.05 * r).max(0.8)), self.pal.accent_k(-0.2));
            }
            FlowerForm::Orchid => {
                for i in 0..3 {
                    let a = i as f32 / 3.0 * TAU - PI / 2.0 + rng.sym(0.1);
                    self.petal(c, a, r, 0.26, t0 + 0.05, true, false, sp, rng);
                }
                for s in [-1.0, 1.0] {
                    self.petal(c, s * 2.15, r * 0.85, 0.44, t0, false, true, sp, rng);
                }
                self.petal(c, PI, r * 0.58, 0.40, t0 - 0.05, false, true, sp, rng);
                self.fill(
                    blob_path(polar(c, r * 0.28, PI), r * 0.13, r * 0.20, 0.0, rng),
                    self.pal.accent_k(0.1).alpha(0.85),
                );
                self.heart(c, r * 0.75, 3, sp, rng);
            }
            FlowerForm::Lily => self.lily(c, r, t0, sp, rng),
            _ => {
                let pointed = sp.form == FlowerForm::Star
                    || matches!(sp.trait_choice("petalshape"), "lanceolate" | "linear");
                if pointed {
                    let t0 = t0.min(0.40);
                    let np = sp.petals.max(3);
                    for i in 0..np {
                        let a = i as f32 / np as f32 * TAU + rng.sym(0.07);
                        self.petal(
                            c,
                            a,
                            r * 1.08,
                            0.15,
                            t0 + rng.sym(0.03),
                            true,
                            false,
                            sp,
                            rng,
                        );
                    }
                    self.heart(c, r, np, sp, rng);
                    self.stamens(c, r, sp, rng);
                } else {
                    self.simple_flower(c, r, sp.petals, t0, sp, rng);
                }
            }
        }
        if sp.trait_choice("spurs") == "all" {
            let mut spurs = Vec::new();
            for i in 0..5 {
                let a = i as f32 / 5.0 * TAU;
                spurs.push(streak_path(
                    c,
                    polar(c, r * 0.7, a + 0.5),
                    polar(c, r * 1.15, a + 0.9),
                    polar(c, r * 1.3, a + 1.25),
                    (r * 0.09).max(0.8),
                    0.15,
                ));
            }
            self.fill(merge(spurs), self.tone(t0 - 0.08).alpha(0.9));
        }
    }

    /// Star lily at a tilt (upstream M.lily).
    pub(crate) fn lily(&mut self, c: Pt, r: f32, t0: f32, sp: &Species, rng: &mut Rng) {
        if self.is_glass() {
            // funnel opening upward
            let _ = (t0, sp);
            let top = c.y - r * 0.9;
            let stem_b = c.y + r * 0.95;
            let outline = vec![
                Seg::Move(Pt::new(c.x - r * 0.85, top)),
                Seg::Line(Pt::new(c.x + r * 0.85, top)),
                Seg::Line(Pt::new(c.x + r * 0.14, c.y + r * 0.25)),
                Seg::Line(Pt::new(c.x + r * 0.14, stem_b)),
                Seg::Line(Pt::new(c.x - r * 0.14, stem_b)),
                Seg::Line(Pt::new(c.x - r * 0.14, c.y + r * 0.25)),
                Seg::Close,
            ];
            self.fill(outline.clone(), self.tone(0.93).alpha(0.55));
            self.fill(
                vec![
                    Seg::Move(Pt::new(c.x - r * 0.5, top + r * 0.35)),
                    Seg::Line(Pt::new(c.x + r * 0.5, top + r * 0.35)),
                    Seg::Line(Pt::new(c.x + r * 0.14, c.y + r * 0.25)),
                    Seg::Line(Pt::new(c.x - r * 0.14, c.y + r * 0.25)),
                    Seg::Close,
                ],
                self.tone(0.44).alpha(0.9),
            );
            self.out
                .push(Shape::stroked(outline, self.tone(0.07).alpha(0.9), 0.85));
            return;
        }
        let reflex = sp.trait_num("reflex", 0.0);
        let spin = rng.range(0.0, PI / 3.0);
        let mut order: Vec<f32> = (0..6)
            .map(|k| spin + k as f32 * PI / 3.0 + rng.sym(0.14))
            .collect();
        order.sort_by(|a, b| {
            b.cos()
                .partial_cmp(&a.cos())
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        for a in order {
            let back = a.cos();
            let len =
                r * rng.range(0.88, 1.05) * (1.0 - 0.38 * back.max(0.0)) * (1.0 + reflex / 220.0);
            self.petal(
                c,
                a,
                len,
                rng.range(0.11, 0.14),
                t0 - 0.08 * back + rng.sym(0.03),
                true,
                false,
                sp,
                rng,
            );
        }
        for (k, a) in [(1.0f32, 0.20f32), (0.6, 0.24)] {
            self.fill(
                blob_path(c, r * 0.22 * k, r * 0.16 * k, 0.0, rng),
                WHITE.alpha(a),
            );
        }
        self.stamens(c, r, sp, rng);
        self.fill(
            circle_path(c, (0.035 * r).max(0.7)),
            self.pal.accent_k(-0.2),
        );
    }

    pub(crate) fn stamens(&mut self, c: Pt, r: f32, sp: &Species, rng: &mut Rng) {
        let n = sp.stamens.max(3);
        let exserted = sp.trait_choice("stamens") == "exserted";
        let (mut lines, mut anthers, mut pollen) = (Vec::new(), Vec::new(), Vec::new());
        for i in 0..n {
            let a = (i as f32 - (n - 1) as f32 / 2.0) * 0.28 + rng.sym(0.1);
            let len = r * rng.range(0.3, 0.48) * if exserted { 1.25 } else { 0.85 };
            let tip = polar(c, len, a);
            lines.push(curve_path(&[c, polar(c, len * 0.55, a * 0.7), tip]));
            anthers.push(ellipse_path(
                tip,
                (r * 0.022).max(0.6),
                (r * 0.04).max(0.9),
                a,
            ));
            if rng.chance(0.5) {
                pollen.push(circle_path(
                    tip.add(Pt::new(rng.sym(1.5), rng.range(-2.5, -0.5))),
                    (r * 0.02).max(0.5),
                ));
            }
        }
        self.out.push(Shape {
            path: merge(lines),
            fill: None,
            stroke: Some(self.tone(0.12).alpha(0.85)),
            width: 0.55,
        });
        self.fill(merge(anthers), self.tone(0.05));
        if !pollen.is_empty() {
            self.fill(merge(pollen), self.pal.accent_k(0.0));
        }
    }

    /// Hanging bell (upstream M.bell).
    pub(crate) fn bell(&mut self, top: Pt, r: f32, t0: f32, sp: &Species, rng: &mut Rng) {
        if self.is_glass() {
            // receiver hanging from its mouth
            let _ = (t0, sp);
            return self.glass_shard(Pt::new(top.x, top.y + r * 0.8), r * 0.85, rng);
        }
        let t0 = t0.clamp(0.30, 0.44);
        let urn = sp.trait_choice("form") == "urceolate";
        let mouth = if urn { 0.21 } else { 0.30 };
        let mut pts = Vec::new();
        for i in 0..=8 {
            let v = i as f32 / 8.0;
            pts.push(Pt::new(
                top.x + r * (0.08 + (mouth - 0.08) * v.powf(1.4)),
                top.y + r * 1.55 * v,
            ));
        }
        for (fx, fy) in [
            (mouth, 1.62),
            (0.16, 1.5),
            (0.05, 1.66),
            (-0.06, 1.66),
            (-0.16, 1.5),
            (-mouth, 1.62),
        ] {
            pts.push(Pt::new(top.x + r * fx + rng.sym(0.02 * r), top.y + r * fy));
        }
        for i in (0..=8).rev() {
            let v = i as f32 / 8.0;
            pts.push(Pt::new(
                top.x - r * (0.08 + (mouth - 0.08) * v.powf(1.4)),
                top.y + r * 1.55 * v,
            ));
        }
        let mut outline = curve_path(&pts);
        outline.push(Seg::Close);
        self.fill(outline.clone(), self.tone(t0));
        let mut dark = Vec::new();
        for _ in 0..5 {
            dark.push(blob_path(
                Pt::new(top.x + rng.sym(0.16 * r), top.y + r * rng.range(0.3, 1.4)),
                r * 0.12,
                r * 0.3,
                0.0,
                rng,
            ));
        }
        self.fill(merge(dark), self.tone(t0 - 0.2).alpha(0.18));
        let (mut white_s, mut dark_s) = (Vec::new(), Vec::new());
        for k in -2..=2 {
            let x = k as f32 * 0.065 * r;
            let path = streak_path(
                Pt::new(top.x + x * 0.3, top.y + r * 0.08),
                Pt::new(top.x + x * 0.8, top.y + r * 0.6),
                Pt::new(top.x + x * 1.5, top.y + r * 1.1),
                Pt::new(top.x + x * 2.1, top.y + r * 1.55),
                (r * 0.035).max(0.5),
                (r * 0.02).max(0.35),
            );
            if k % 2 == 0 {
                white_s.push(path)
            } else {
                dark_s.push(path)
            }
        }
        self.fill(merge(white_s), WHITE.alpha(0.55));
        self.fill(merge(dark_s), self.tone(0.08).alpha(0.30));
        self.out.push(Shape {
            path: outline,
            fill: None,
            stroke: Some(self.tone(0.06).alpha(0.30)),
            width: (1.5 * r / CM).clamp(0.6, 2.0),
        });
        let mut sepals = Vec::new();
        for k in -1..=1 {
            sepals.push(blade2(
                Pt::new(top.x, top.y + r * 0.05),
                polar(top, r * 0.42, PI + k as f32 * 0.7),
                0.0,
                0.0,
                0.0,
                0.0,
                |v| pointed_half(r * 0.07, v),
            ));
        }
        self.fill(merge(sepals), self.tone(0.10));
    }

    pub(crate) fn bud(&mut self, c: Pt, r: f32, sp: &Species, rng: &mut Rng) {
        if self.is_glass() {
            let _ = sp;
            return self.glass_shard(c, r, rng);
        } // ampoule
        let t0 = (rng.range(0.30, 0.42) + sp.hue_shift).clamp(0.1, 0.8);
        let base = Pt::new(c.x, c.y + r * 0.55);
        let outline = blade2(
            base,
            Pt::new(c.x, c.y - r * 0.95),
            rng.sym(0.1) * r,
            0.0,
            r * 0.01,
            rng.range(0.0, 9.0),
            |v| r * 0.30 * (PI * v.powf(0.6)).sin().max(0.0).powf(0.8),
        );
        self.fill(outline.clone(), self.tone(t0));
        let mut dark = Vec::new();
        for _ in 0..4 {
            dark.push(blob_path(
                Pt::new(c.x + rng.sym(0.16 * r), c.y + rng.range(-0.6, 0.4) * r),
                r * 0.14,
                r * 0.2,
                0.0,
                rng,
            ));
        }
        self.fill(merge(dark), self.tone(t0 - 0.2).alpha(0.18));
        self.fill(
            streak_path(
                Pt::new(c.x - r * 0.08, c.y + r * 0.45),
                Pt::new(c.x - r * 0.12, c.y),
                Pt::new(c.x - r * 0.05, c.y - r * 0.5),
                Pt::new(c.x, c.y - r * 0.85),
                (r * 0.06).max(0.5),
                0.1,
            ),
            WHITE.alpha(0.7),
        );
        self.out.push(Shape {
            path: outline,
            fill: None,
            stroke: Some(self.tone(0.06).alpha(0.30)),
            width: (1.4 * r / CM).clamp(0.6, 1.8),
        });
        let mut sepals = Vec::new();
        for k in -1..=1 {
            sepals.push(blade2(
                base,
                polar(c, r * 0.8, PI + k as f32 * 0.65),
                0.0,
                0.0,
                0.0,
                0.0,
                |v| pointed_half(r * 0.06, v),
            ));
        }
        self.fill(merge(sepals), self.tone(0.14).alpha(0.92));
    }

    /// Leaf (upstream M.leaf / M.leaflet): narrow envelope, bent
    /// spine, darker folded half, mottle, white midrib + veins.
    pub(crate) fn leaf(&mut self, base: Pt, angle: f32, len: f32, sp: &Species, rng: &mut Rng) {
        match self.theme {
            Theme::Geometric => {
                let tip = polar(base, len, angle);
                let side = Pt::new(angle.cos(), angle.sin()).scale(len * 0.20);
                let mid = base.add(tip).scale(0.5);
                let path = vec![
                    Seg::Move(base),
                    Seg::Line(mid.add(side)),
                    Seg::Line(tip),
                    Seg::Line(mid.sub(side)),
                    Seg::Close,
                ];
                let t = self.pal.leaf_t(sp, rng, false);
                self.fill(path.clone(), self.tone(t));
                self.out.push(Shape {
                    path,
                    fill: None,
                    stroke: Some(self.tone(0.06).alpha(0.35)),
                    width: 0.8,
                });
                self.fill(streak_path(base, mid, mid, tip, 1.0, 0.1), WHITE.alpha(0.7));
            }
            Theme::Glass => {
                // Test tube mouth-up where leaf would be, delivery
                // tube from stem turning over into its mouth.
                let tip = polar(base, len * 0.82, angle);
                let c = Pt::new(tip.x, tip.y - len * 0.18);
                self.stem(
                    &[
                        base,
                        Pt::new(base.x + (tip.x - base.x) * 0.3, base.y - len * 0.35),
                        Pt::new(c.x, c.y - len * 0.55),
                    ],
                    1.1,
                    0.8,
                );
                self.glass_shard(c, (len * 0.42).clamp(9.0, 30.0), rng);
            }
            Theme::Math => {
                let tip = polar(base, len, angle);
                let t = self.pal.leaf_t(sp, rng, false);
                let outline = blade2(base, tip, 0.0, 0.0, 0.0, 0.0, |v| {
                    len * 0.20 * (PI * v).sin()
                });
                self.fill(outline, self.tone(t));
                let mid = base.add(tip).scale(0.5);
                self.fill(streak_path(base, mid, mid, tip, 1.0, 0.1), WHITE.alpha(0.7));
            }
            _ => self.leaf_species(base, angle, len, sp, rng),
        }
    }

    fn leaf_species(&mut self, base: Pt, angle: f32, len: f32, sp: &Species, rng: &mut Rng) {
        let dir = Pt::new(angle.sin(), -angle.cos());
        let side = Pt::new(-dir.y, dir.x);
        let petiole = match sp.trait_choice("attachment") {
            "petiolate" => len * 0.16,
            "clasping" | "sheathing" => len * 0.05,
            _ => 0.0,
        };
        if petiole > 1.0 {
            self.stem(&[base, base.add(dir.scale(petiole))], 1.1, 0.7);
        }
        let base = base.add(dir.scale(petiole));
        let len = (len - petiole).max(4.0);
        if sp.trait_choice("stipules") == "leafy" {
            for s in [-1.0, 1.0] {
                self.leaflet(base, angle + s * 1.15, len * 0.30, sp, rng);
            }
        }
        if sp.leaflets > 1 {
            return self.compound_leaf(base, angle, len, sp, rng);
        }
        let leaflet = len < 30.0;
        let t0 = self.pal.leaf_t(sp, rng, leaflet);
        // Envelope W: upstream leaf 0.20..0.27, leaflet 0.16..0.24.
        let w = (sp.leaf_width / 0.85).clamp(0.14, if leaflet { 0.32 } else { 0.38 });
        let bend = (sp.trait_num("curl", 0.1) * 0.7 + rng.sym(0.14)) * len;
        let dissection = sp.trait_num("dissection", 0.0);
        let lobed = !leaflet && dissection > 0.25;
        let teeth = sp.trait_int("teeth", 0).clamp(0, 28) as f32;
        let wave = if sp.serrated {
            len * 0.006 * (1.0 + teeth / 14.0)
        } else {
            len * 0.003
        };
        let phase = rng.range(0.0, 30.0);
        let spine = |v: f32| {
            base.add(dir.scale(len * v))
                .add(side.scale(bend * (v * v - 0.3 * v)))
        };
        let body_w = if lobed { 1.0 - 0.75 * dissection } else { 1.0 };
        let half = |v: f32| leaf_half(w * len, v, leaflet) * body_w;
        let mut shapes = vec![blade2(base, spine(1.0), bend * 0.7, 0.0, wave, phase, half)];
        let mut vein_pts: Vec<(Pt, Pt, Pt)> = Vec::new();
        if lobed {
            let lobes = (teeth as usize).clamp(3, 6);
            for s in [-1.0f32, 1.0] {
                for k in 0..lobes {
                    let v =
                        0.10 + 0.72 * (k as f32 + if s > 0.0 { 0.75 } else { 0.25 }) / lobes as f32;
                    let from = spine(v);
                    let reach = leaf_half(w * len, (v + 0.08).min(0.95), false);
                    let lobe_len = reach / 0.8 * 0.95;
                    let tip = polar(from, lobe_len, angle + s * rng.range(0.66, 1.01));
                    shapes.push(blade2(
                        from,
                        tip,
                        rng.sym(0.2) * lobe_len,
                        0.0,
                        wave,
                        phase + k as f32,
                        |t| lobe_len * 0.28 * (PI * t.powf(0.62)).sin().max(0.0).powf(0.75),
                    ));
                    vein_pts.push((
                        from,
                        from.add(tip.sub(from).scale(0.45)),
                        from.add(tip.sub(from).scale(0.92)),
                    ));
                }
            }
        }
        self.fill(merge(shapes.clone()), self.tone(t0));
        // Darker folded half (upstream tone(0.12) alpha 0.28).
        let sd = if rng.chance(0.5) { 1.0 } else { -1.0 };
        let mut half_poly: Vec<Pt> = (0..=12).map(|i| spine(i as f32 / 12.0)).collect();
        for i in (0..=12).rev() {
            let v = i as f32 / 12.0;
            half_poly.push(spine(v).add(side.scale(sd * half(v) * 0.98)));
        }
        half_poly.push(half_poly[0]);
        let mut hp = curve_path(&half_poly);
        hp.push(Seg::Close);
        self.fill(hp, self.tone(0.12).alpha(0.30));
        if !leaflet {
            let mut dark = Vec::new();
            for _ in 0..6 {
                let v = rng.range(0.1, 0.95);
                let r = len * 0.10 * rng.range(0.5, 1.3);
                dark.push(blob_path(
                    spine(v).add(side.scale(rng.sym(0.5) * half(v))),
                    r * 0.8,
                    r,
                    angle,
                    rng,
                ));
            }
            self.fill(merge(dark), self.tone(t0 - 0.20).alpha(0.16));
            let mut light = Vec::new();
            for _ in 0..3 {
                let v = rng.range(0.15, 0.9);
                let r = len * 0.10 * rng.range(0.5, 1.2);
                light.push(blob_path(
                    spine(v).add(side.scale(rng.sym(0.5) * half(v))),
                    r * 0.8,
                    r,
                    angle,
                    rng,
                ));
            }
            self.fill(merge(light), self.tone(t0 + 0.22).alpha(0.17));
            self.out.push(Shape {
                path: merge(shapes),
                fill: None,
                stroke: Some(self.tone(0.06).alpha(0.24)),
                width: (1.3 * len / CM).clamp(0.6, 1.9),
            });
        }
        // White midrib + veins (venation trait), merged.
        let mut veins = vec![ribbon_path(
            &(0..=8).map(|i| spine(i as f32 / 8.0)).collect::<Vec<_>>(),
            (len * 0.03).max(0.7),
            0.1,
        )];
        match sp.trait_choice("venation") {
            "parallel" => {
                for s in [-0.55f32, -0.28, 0.28, 0.55] {
                    veins.push(ribbon_path(
                        &(0..=6)
                            .map(|i| {
                                let v = i as f32 / 6.0;
                                spine(v).add(side.scale(s * half(v) * 0.9))
                            })
                            .collect::<Vec<_>>(),
                        0.55,
                        0.08,
                    ));
                }
            }
            "palmate" | "forked" => {
                for s in [-1.0f32, -0.5, 0.5, 1.0] {
                    let tip = spine(0.75).add(side.scale(s * half(0.55)));
                    veins.push(streak_path(
                        base,
                        spine(0.25),
                        spine(0.5).add(side.scale(s * half(0.5) * 0.6)),
                        tip,
                        0.6,
                        0.08,
                    ));
                }
            }
            _ => {
                if vein_pts.is_empty() {
                    for k in 1..=7 {
                        let v = (k as f32 - 0.3) / 8.0 * 0.9;
                        let s = if k % 2 == 0 { 1.0 } else { -1.0 };
                        let from = spine(v);
                        let tip = spine((v + 0.16).min(0.98))
                            .add(side.scale(s * half(v) * rng.range(0.75, 0.95)));
                        veins.push(streak_path(
                            from,
                            from.add(tip.sub(from).scale(0.4)),
                            from.add(tip.sub(from).scale(0.75)),
                            tip,
                            0.55,
                            0.08,
                        ));
                    }
                } else {
                    for (a, m, e) in vein_pts {
                        veins.push(streak_path(a, m, m.add(e.sub(m).scale(0.5)), e, 0.6, 0.08));
                    }
                }
            }
        }
        self.fill(merge(veins), WHITE.alpha(if leaflet { 0.65 } else { 0.74 }));
        if sp.hairy && !leaflet {
            let mut hairs = Vec::new();
            for i in 1..14 {
                let v = i as f32 / 14.0;
                for s in [-1.0f32, 1.0] {
                    let from = spine(v).add(side.scale(s * half(v)));
                    hairs.push(vec![
                        Seg::Move(from),
                        Seg::Line(
                            from.add(side.scale(s * len * 0.025))
                                .add(dir.scale(len * 0.015)),
                        ),
                    ]);
                }
            }
            self.out.push(Shape {
                path: merge(hairs),
                fill: None,
                stroke: Some(self.tone(0.10).alpha(0.5)),
                width: 0.4,
            });
        }
    }

    /// Small entire leaflet (upstream M.leaflet).
    pub(crate) fn leaflet(&mut self, base: Pt, angle: f32, len: f32, sp: &Species, rng: &mut Rng) {
        if self.is_glass() {
            // ampoule on short tube
            let tip = polar(base, len * 0.7, angle);
            self.stem(&[base, tip], 0.9, 0.6);
            return self.glass_shard(tip, (len * 0.4).clamp(7.0, 22.0), rng);
        }
        let mut sp2 = sp.clone();
        sp2.leaflets = 1;
        // A leaflet bears no stipules of its own (recursion guard).
        for (name, v) in sp2.genome.iter_mut() {
            if *name == "stipules" {
                *v = TraitValue::Choice("none");
            }
        }
        self.leaf_species(base, angle, len.min(29.0), &sp2, rng);
    }

    fn compound_leaf(&mut self, base: Pt, angle: f32, len: f32, sp: &Species, rng: &mut Rng) {
        // Upstream compoundleaf/pinnate/bipinnate/palmate/trifoliate
        // (florilegium-native.lua): leaflets are sized from the gap
        // between pairs (pmax formula) so neighbouring leaflets keep
        // white space between them instead of overlapping into a
        // solid chevron band. A frond is its own organ (M.frond):
        // pinnae cut into separated pinnules (fecomb), never a
        // stack of full leaflets.
        let t0 = self.pal.leaf_t(sp, rng, true);
        // Upstream grows a compound leaf longer so leaflets read.
        let len = len * 1.18;
        let mut outlines: Vec<Vec<Seg>> = Vec::new();
        let mut veins: Vec<Vec<Seg>> = Vec::new();
        let mut rachises: Vec<Vec<Pt>> = Vec::new();
        match sp.trait_choice("compound") {
            "frond" => self.frond(
                base,
                angle,
                len,
                sp,
                rng,
                &mut outlines,
                &mut veins,
                &mut rachises,
            ),
            "palmate" => {
                let pp = rng.range(0.30, 0.38);
                rachises.push(vec![base, polar(base, len * pp, angle)]);
                let n = sp.leaflets.clamp(3, 9);
                let hs = (20.0 * n as f32 - 10.0).min(135.0) * PI / 180.0;
                for q in 1..=n {
                    let j = if q % 2 == 1 {
                        q.div_ceil(2)
                    } else {
                        n + 1 - q / 2
                    };
                    let f = (j as f32 - (n as f32 + 1.0) / 2.0) / ((n as f32 - 1.0) / 2.0).max(1.0);
                    let ll = len * (1.0 - pp) * (1.0 - 0.45 * f * f);
                    Self::compound_leaflet(
                        &mut outlines,
                        &mut veins,
                        polar(base, len * pp, angle),
                        angle - f * hs + rng.sym(0.10),
                        ll,
                        sp,
                        rng,
                    );
                }
            }
            "trifoliate" => {
                let pp = rng.range(0.30, 0.40);
                let ps = rng.range(0.0, 0.10);
                rachises.push(vec![base, polar(base, len * (pp + ps), angle)]);
                for k in 0..3 {
                    let (a, ll, pv) = if k < 2 {
                        let s = if k == 0 { 1.0 } else { -1.0 };
                        (
                            angle + s * rng.range(0.84, 1.19),
                            len * 0.8 * (1.0 - pp),
                            pp,
                        )
                    } else {
                        (angle, len * (1.0 - pp - ps), pp + ps)
                    };
                    Self::compound_leaflet(
                        &mut outlines,
                        &mut veins,
                        polar(base, len * pv, angle),
                        a,
                        ll,
                        sp,
                        rng,
                    );
                }
            }
            "bipinnate" => {
                let bk = ((sp.leaflets + 1) / 3).clamp(2, 3);
                let bl = sp.leaflets.clamp(3, 7);
                rachises.push(vec![base, polar(base, len * 0.70, angle)]);
                for m in 1..=bk {
                    let v = 0.16 + 0.44 * (m - 1) as f32 / (bk - 1).max(1) as f32;
                    let s = 0.48 * (1.0 - 0.5 * (m - 1) as f32 / bk as f32);
                    let n = (bl + 1).saturating_sub(m).max(2);
                    for side in [-1.0f32, 1.0] {
                        let a = angle
                            + side * (rng.range(0.84, 1.12) - 0.21 * (m - 1) as f32 / bk as f32);
                        Self::pinnate(
                            &mut outlines,
                            &mut veins,
                            &mut rachises,
                            polar(base, len * v, angle),
                            a,
                            len * s,
                            n,
                            sp,
                            rng,
                        );
                    }
                }
                Self::pinnate(
                    &mut outlines,
                    &mut veins,
                    &mut rachises,
                    polar(base, len * 0.66, angle),
                    angle,
                    len * 0.34,
                    (bl - bk).max(2),
                    sp,
                    rng,
                );
            }
            _ => {
                let n = sp.leaflets.clamp(3, 7);
                Self::pinnate(
                    &mut outlines,
                    &mut veins,
                    &mut rachises,
                    base,
                    angle,
                    len,
                    n,
                    sp,
                    rng,
                );
            }
        }
        for r in &rachises {
            self.stem(r, 1.0, 0.45);
        }
        if outlines.is_empty() {
            return;
        }
        self.fill(merge(outlines.clone()), self.tone(t0));
        self.out.push(Shape {
            path: merge(outlines),
            fill: None,
            stroke: Some(self.tone(0.06).alpha(0.18)),
            width: 0.6,
        });
        self.fill(merge(veins), WHITE.alpha(0.55));
        if sp.trait_choice("sori") == "dots" {
            let tip = polar(base, len, angle);
            let mut dots = Vec::new();
            for _ in 0..14 {
                let t = rng.range(0.15, 0.95);
                let p = base
                    .add(tip.sub(base).scale(t))
                    .add(Pt::new(rng.sym(len * 0.16), rng.sym(len * 0.1)));
                dots.push(circle_path(p, 0.8));
            }
            self.fill(merge(dots), self.pal.accent_k(-0.1).alpha(0.8));
        }
    }

    fn compound_leaflet(
        outlines: &mut Vec<Vec<Seg>>,
        veins: &mut Vec<Vec<Seg>>,
        at: Pt,
        a: f32,
        ll: f32,
        sp: &Species,
        rng: &mut Rng,
    ) {
        if ll < 2.0 {
            return;
        }
        // Leaflet half-width from leafaspect (upstream plw), capped
        // so a leaflet stays a slender blade, not a filled wedge.
        let w = sp.leaf_width.clamp(0.13, 0.28);
        let bend = rng.sym(0.12) * ll;
        outlines.push(blade2(
            at,
            polar(at, ll, a),
            bend,
            0.0,
            ll * 0.003,
            rng.range(0.0, 20.0),
            |v| leaf_half(w * ll, v, true),
        ));
        veins.push(streak_path(
            at,
            polar(at, ll * 0.4, a),
            polar(at, ll * 0.75, a),
            polar(at, ll * 0.94, a),
            0.45,
            0.06,
        ));
    }

    /// Upstream pinnate(): n pairs along a rachis, leaflet length
    /// pmax derived from pair spacing and leaflet width, terminal
    /// leaflet; angles 50-68 degrees easing toward the tip.
    #[allow(clippy::too_many_arguments)]
    fn pinnate(
        outlines: &mut Vec<Vec<Seg>>,
        veins: &mut Vec<Vec<Seg>>,
        rachises: &mut Vec<Vec<Pt>>,
        base: Pt,
        angle: f32,
        len: f32,
        n: usize,
        sp: &Species,
        rng: &mut Rng,
    ) {
        let n = n.max(1);
        let plw = sp.leaf_width.clamp(0.035, 0.6);
        let pmax = 0.4f32.min(0.3465 / ((n - 1).max(1) as f32 * plw + 0.495));
        let pterm = 0.4f32.min(1.1 * pmax);
        let pend = 1.0 - pterm;
        let gap = (pend - 0.23) / (n - 1).max(1) as f32;
        rachises.push(vec![base, polar(base, len * pend, angle)]);
        for j in 1..=n {
            let v = 0.20 + gap * (j - 1) as f32;
            let ll = len * pmax * (0.72 + 0.28 * (PI * (j as f32 - 0.5) / n as f32).sin());
            for side in [-1.0f32, 1.0] {
                let a = angle + side * (rng.range(0.87, 1.19) - 0.24 * (j - 1) as f32 / n as f32);
                let at = polar(base, len * (v + rng.sym(0.015)), angle);
                Self::compound_leaflet(outlines, veins, at, a, ll, sp, rng);
            }
        }
        Self::compound_leaflet(
            outlines,
            veins,
            polar(base, len * pend, angle),
            angle,
            len * pterm,
            sp,
            rng,
        );
    }

    /// Upstream M.frond (unrolled): arching rachis, pinnae sized by
    /// the frond outline envelope, each pinna a comb of separated
    /// pinnules (fecomb, division > 1) or a toothed blade
    /// (fepinna). Pinna half-width FE.W comes from pinna spacing,
    /// so pinnae never merge into a solid band.
    #[allow(clippy::too_many_arguments)]
    fn frond(
        &mut self,
        base: Pt,
        angle: f32,
        len: f32,
        sp: &Species,
        rng: &mut Rng,
        outlines: &mut Vec<Vec<Seg>>,
        veins: &mut Vec<Vec<Seg>>,
        rachises: &mut Vec<Vec<Pt>>,
    ) {
        let stipe = sp.trait_num("stipe", 0.18).clamp(0.0, 0.6);
        let np = sp.trait_int("pinnae", 14).clamp(6, 30) as usize;
        let div = sp.trait_int("division", 2);
        let (bm, lo, kx, wr) = match sp.trait_choice("outline") {
            "oblong" => (0.12, 0.70, 0.35, 0.20),
            "ovate" => (0.20, 0.75, 0.90, 0.32),
            "deltoid" => (0.04, 0.90, 1.30, 0.42),
            _ => (0.30, 0.45, 0.80, 0.26),
        };
        let arch = rng.sym(1.0) * (0.35 + 1.22 * sp.trait_num("curl", 0.3));
        let spine = |s: f32| -> Pt {
            // Integrate the arching heading in 16 steps (upstream 32).
            let mut p = base;
            let steps = 16;
            for k in 1..=steps {
                let t = s * (k as f32 - 0.5) / steps as f32;
                p = polar(p, len * s / steps as f32, angle + arch * t.powf(1.5));
            }
            p
        };
        rachises.push((0..=12).map(|i| spine(i as f32 / 12.0)).collect());
        let pm = (1.0 - stipe) * wr * rng.range(0.9, 1.1);
        for g in 1..=np {
            for e in 0..2 {
                let b = 0.93 * ((g as f32 - 0.5 + 0.42 * e as f32) / np as f32).powf(0.85);
                let s = stipe + (1.0 - stipe) * b;
                let ee = if b < bm {
                    lo + (1.0 - lo) * (PI / 2.0 * b / bm).sin()
                } else {
                    ((PI / 2.0 * (b - bm) / (1.0 - bm)).cos().max(0.0001)).powf(kx)
                };
                let l = len * pm * ee * rng.range(0.92, 1.06);
                if l < 3.0 {
                    continue;
                }
                let al = (70.0 - 30.0 * b) * PI / 180.0 + rng.sym(0.07);
                let spacing = 0.93
                    * (1.0 - stipe)
                    * (((g as f32 + 0.5) / np as f32).powf(0.85)
                        - ((g as f32 - 0.5) / np as f32).powf(0.85));
                let w = (0.34 * spacing * al.sin() * len / l).clamp(0.10, 0.22);
                let side = if e == 0 { 1.0 } else { -1.0 };
                let a = angle + arch * s.powf(1.5) + side * al;
                Self::pinna(outlines, veins, spine(s), a, l, w, div, rng);
            }
        }
        // Pinna-like tip.
        let s = stipe + 0.91 * (1.0 - stipe);
        Self::pinna(
            outlines,
            veins,
            spine(s),
            angle + arch * s.powf(1.5),
            len * 0.10 * (1.0 - stipe),
            0.13,
            1,
            rng,
        );
    }

    /// One pinna: fecomb outline (pinnules separated by white
    /// notches reaching near the midrib) or fepinna toothed blade.
    /// Local +y along the pinna, half-width w * len.
    #[allow(clippy::too_many_arguments)]
    fn pinna(
        outlines: &mut Vec<Vec<Seg>>,
        veins: &mut Vec<Vec<Seg>>,
        base: Pt,
        angle: f32,
        len: f32,
        w: f32,
        div: i32,
        rng: &mut Rng,
    ) {
        if len < 3.0 {
            return;
        }
        let dir = Pt::new(angle.sin(), -angle.cos());
        let side = Pt::new(angle.cos(), angle.sin());
        let fb = rng.range(0.04, 0.14);
        let at = |x: f32, y: f32| {
            base.add(side.scale(x * len))
                .add(dir.scale(y * len))
                .add(side.scale(fb * y * y * len))
        };
        let mut pts: Vec<Pt> = Vec::new();
        if div > 1 {
            // fecomb: n pinnules a side, notch floor at 0.12W.
            let n = ((len / CM / 0.15) as usize).clamp(3, 9);
            let d = 0.9 / n as f32;
            let sd = 0.35 * d;
            let mut left: Vec<(f32, f32)> = vec![(0.0, 0.0)];
            for k in 1..=n {
                let v = 0.05 + d * (k as f32 - 0.5);
                let l = w * (1.0 - 0.72 * v.powf(1.5)) * rng.range(0.9, 1.06);
                if div > 2 {
                    left.push((-0.12 * w, v - 0.5 * d));
                    left.push((-0.5 * l, v - 0.4 * d + 0.3 * sd));
                    left.push((-0.62 * l, v - 0.2 * d + 0.55 * sd));
                    left.push((-l, v + sd));
                    left.push((-0.66 * l, v + 0.24 * d + 0.7 * sd));
                    left.push((-0.52 * l, v + 0.38 * d + 0.5 * sd));
                } else {
                    left.push((-0.12 * w, v - 0.5 * d));
                    left.push((-0.58 * l, v - 0.36 * d + 0.5 * sd));
                    left.push((-l, v + sd));
                    left.push((-0.62 * l, v + 0.36 * d + 0.6 * sd));
                }
            }
            for (x, y) in &left {
                pts.push(at(*x, *y));
            }
            pts.push(at(0.0, 1.0));
            for (x, y) in left.iter().skip(1).rev() {
                pts.push(at(-*x, *y));
            }
        } else {
            // fepinna: blade, alternating teeth pinch the margin.
            let n = 10usize;
            let nar = 0.15;
            for i in 0..=n {
                let v = i as f32 / n as f32;
                let mut hw = if v > 0.0 && v < 1.0 {
                    w * (v / 0.12).min(1.0).powf(0.45)
                        * (1.0 - v.powf(1.6)).max(0.0001).powf(0.9)
                        * (1.0 - nar * v)
                } else {
                    0.0
                };
                if i % 2 == 0 && i > 0 && i < n {
                    hw *= 0.74;
                }
                pts.push(at(-hw, v));
            }
            for i in (1..n).rev() {
                let v = i as f32 / n as f32;
                let mut hw = w
                    * (v / 0.12).min(1.0).powf(0.45)
                    * (1.0 - v.powf(1.6)).max(0.0001).powf(0.9)
                    * (1.0 - nar * v);
                if i % 2 == 0 {
                    hw *= 0.74;
                }
                pts.push(at(hw, v));
            }
        }
        let mut path = curve_path(&pts);
        path.push(Seg::Close);
        outlines.push(path);
        veins.push(streak_path(
            at(0.0, 0.0),
            at(0.0, 0.35),
            at(0.0, 0.65),
            at(0.0, 0.92),
            0.4,
            0.05,
        ));
    }

    /// Forget-me-not cyme (upstream M.cyme).
    pub(crate) fn cyme(&mut self, from: Pt, angle: f32, len: f32, sp: &Species, rng: &mut Rng) {
        if self.is_glass() {
            // serpentine coil + ampoule at end
            let _ = sp;
            let side = if rng.chance(0.5) { 1.0 } else { -1.0 };
            let pts: Vec<Pt> = (0..=36)
                .map(|i| {
                    let t = i as f32 / 36.0;
                    let a = angle + side * (t * 3.0 * TAU).sin() * 0.55;
                    polar(from, len * 0.85 * t, a)
                })
                .collect();
            self.stem(&pts, 1.3, 0.8);
            let end = pts.last().copied().unwrap_or(from);
            return self.glass_shard(end, (len * 0.16).clamp(7.0, 18.0), rng);
        }
        let side = if rng.chance(0.5) { 1.0 } else { -1.0 };
        self.cyme_curl(from, angle, len, side, sp, rng, 0.75);
        if rng.chance(0.45) {
            let fork = polar(from, len * 0.32, angle);
            self.cyme_curl(
                fork,
                angle - side * rng.range(0.5, 0.9),
                len * rng.range(0.45, 0.65),
                -side,
                sp,
                rng,
                0.5,
            );
        }
    }

    fn cyme_curl(
        &mut self,
        from: Pt,
        angle: f32,
        len: f32,
        side: f32,
        sp: &Species,
        rng: &mut Rng,
        w0: f32,
    ) {
        let coil = sp.trait_num("coil", 0.7).clamp(0.2, 1.0);
        let turn = rng.range(2.9, 4.7) * coil;
        let n = 30;
        let mut pts = Vec::new();
        let (mut p, mut a) = (from, angle);
        for i in 0..=n {
            pts.push(p);
            let t = i as f32 / n as f32;
            a = angle + side * turn * t.powf(2.3);
            p = polar(p, len / n as f32, a);
        }
        self.stem(&pts, w0, 0.2);
        let mut stalks = Vec::new();
        let count = rng.int(8, 11);
        for k in 1..=count {
            let f = 0.18 + 0.82 * (k as f32 / count as f32).powf(0.75);
            let at = pts[((f * n as f32) as usize).min(n)];
            let sg = if k % 2 == 0 { 1.0 } else { -1.0 };
            let stalk = (3.0 - 2.4 * f) * rng.range(0.7, 1.2);
            let q = polar(at, stalk, a + sg * PI / 2.0);
            if stalk > 0.9 {
                stalks.push(vec![Seg::Move(at), Seg::Line(q)]);
            }
            let r = (3.3 - 2.4 * f) * rng.range(0.85, 1.15) * (len / 55.0).clamp(0.7, 1.5);
            if f > 0.8 {
                self.fill(circle_path(q, r * 0.6), self.tone(0.28));
            } else {
                self.floret(q, r.max(1.6), sp, rng);
            }
        }
        if !stalks.is_empty() {
            self.out.push(Shape {
                path: merge(stalks),
                fill: None,
                stroke: Some(self.tone(0.12).alpha(0.9)),
                width: 0.45,
            });
        }
    }

    /// Wiry sprig (upstream M.sprig).
    pub(crate) fn sprig(&mut self, from: Pt, angle: f32, len: f32, sp: &Species, rng: &mut Rng) {
        if self.is_glass() {
            // tube with ampoules both sides + end
            let _ = sp;
            let end = polar(from, len * 0.85, angle);
            self.stem(&[from, from.add(end).scale(0.5), end], 1.2, 0.7);
            let mut side = 1.0;
            for t in [0.3, 0.55, 0.8] {
                side = -side;
                let at = polar(from, len * 0.85 * t, angle);
                let q = polar(at, len * 0.22, angle + side * 1.0);
                self.stem(&[at, q], 0.8, 0.5);
                self.glass_shard(q, (len * 0.13).clamp(6.0, 16.0), rng);
            }
            return self.glass_shard(end, (len * 0.15).clamp(7.0, 18.0), rng);
        }
        fn branch(
            p: &mut Painter,
            at: Pt,
            a: f32,
            len: f32,
            depth: i32,
            w: f32,
            sp: &Species,
            rng: &mut Rng,
        ) {
            let bend = rng.sym(0.35);
            let pts: Vec<Pt> = (0..=5)
                .map(|i| polar(at, len * i as f32 / 5.0, a + bend * i as f32 / 5.0))
                .collect();
            p.stem(&pts, w, w * 0.7);
            let end = pts[pts.len() - 1];
            let ea = a + bend;
            if depth == 0 {
                if rng.chance(0.7) {
                    p.floret(end, rng.range(1.6, 2.6), sp, rng);
                } else {
                    p.fill(circle_path(end, rng.range(0.7, 1.1)), p.tone(0.26));
                }
                return;
            }
            if depth >= 3 && rng.chance(0.45) {
                let sg = if rng.chance(0.5) { 1.0 } else { -1.0 };
                p.leaflet(
                    end,
                    ea + sg * rng.range(0.7, 1.2),
                    len * rng.range(0.5, 0.8),
                    sp,
                    rng,
                );
            }
            let kids = if rng.chance(0.25) { 3 } else { 2 };
            for k in 0..kids {
                let da = if kids == 2 {
                    (if k == 0 { -1.0 } else { 1.0 }) * rng.range(0.28, 0.6)
                } else {
                    (k as f32 - 1.0) * rng.range(0.38, 0.63)
                };
                branch(
                    p,
                    end,
                    ea + da,
                    len * rng.range(0.58, 0.74),
                    depth - 1,
                    w * 0.72,
                    sp,
                    rng,
                );
            }
        }
        let depth = 2 + i32::from(sp.trait_int("depth", 0) >= 1);
        branch(
            self,
            from,
            angle + rng.sym(0.14),
            len * 0.36,
            depth,
            0.7,
            sp,
            rng,
        );
    }

    /// Queen Anne's lace umbel (upstream M.umbel).
    pub(crate) fn umbel(&mut self, c: Pt, r: f32, sp: &Species, rng: &mut Rng) {
        if self.is_glass() {
            // fan of tubes ending in bulbs
            let _ = sp;
            let n = rng.int(4, 6);
            for k in 0..n {
                let a = (k as f32 - (n - 1) as f32 / 2.0) * (1.8 / n as f32);
                let end = polar(c, r * 0.82, a);
                self.stem(&[c, polar(c, r * 0.45, a * 0.7), end], 1.0, 0.6);
                self.fill(
                    circle_path(end, (r * 0.16).clamp(4.0, 12.0)),
                    self.tone(0.88).alpha(0.7),
                );
                self.out.push(Shape::stroked(
                    circle_path(end, (r * 0.16).clamp(4.0, 12.0)),
                    self.tone(0.07).alpha(0.85),
                    0.7,
                ));
            }
            return;
        }
        let rays_n = sp.trait_int("rays", 0);
        let nr = if rays_n > 0 {
            rays_n.clamp(6, 11)
        } else {
            rng.int(8, 11)
        };
        let mut rays = Vec::new();
        let mut heads = Vec::new();
        for k in 0..nr {
            let a = (k as f32 - (nr - 1) as f32 / 2.0) * (1.92 / nr as f32) + rng.sym(0.07);
            let len = r * rng.range(0.78, 1.0) * (1.0 - 0.15 * a.abs() / 0.96);
            let end = polar(c, len, a);
            rays.push(curve_path(&[c, polar(c, len * 0.5, a * 0.8), end]));
            heads.push((end, a));
        }
        self.out.push(Shape {
            path: merge(rays),
            fill: None,
            stroke: Some(self.tone(0.12).alpha(0.9)),
            width: 0.5,
        });
        let mut stalks = Vec::new();
        let mut florets = Vec::new();
        for (end, a) in heads {
            let ns = rng.int(2, 3);
            for j in 0..ns {
                let b = a + (j as f32 - (ns - 1) as f32 / 2.0) * 0.28 + rng.sym(0.09);
                let q = polar(end, r * rng.range(0.12, 0.2), b);
                stalks.push(vec![Seg::Move(end), Seg::Line(q)]);
                florets.push((q, (r * rng.range(0.05, 0.075)).max(1.5)));
            }
        }
        self.out.push(Shape {
            path: merge(stalks),
            fill: None,
            stroke: Some(self.tone(0.14).alpha(0.85)),
            width: 0.4,
        });
        for (q, fr) in florets {
            self.floret(q, fr, sp, rng);
        }
        for k in -1..=1 {
            self.leaflet(c, PI + k as f32 * 0.7, r * rng.range(0.2, 0.3), sp, rng);
        }
    }

    pub(crate) fn fruit(&mut self, c: Pt, r: f32, sp: &Species, rng: &mut Rng) {
        let t0 = self.pal.flower_t(sp, Some(rng));
        match sp.fruit {
            Fruit::Berries | Fruit::Nutlets => {
                let mut stalks = Vec::new();
                let mut berries = Vec::new();
                for i in 0..7 {
                    let a = i as f32 / 7.0 * TAU + rng.sym(0.2);
                    let p = polar(c, r * rng.range(0.4, 0.65), a);
                    stalks.push(vec![Seg::Move(c), Seg::Line(p)]);
                    berries.push(circle_path(p, r * rng.range(0.2, 0.3)));
                }
                self.out.push(Shape {
                    path: merge(stalks),
                    fill: None,
                    stroke: Some(self.tone(0.10).alpha(0.8)),
                    width: 0.55,
                });
                self.fill(merge(berries.clone()), self.tone(t0 - 0.08));
                let shine: Vec<Vec<Seg>> = berries
                    .iter()
                    .map(|b| {
                        circle_path(
                            path_centre(b).add(Pt::new(-r * 0.07, -r * 0.07)),
                            (r * 0.06).max(0.6),
                        )
                    })
                    .collect();
                self.fill(merge(shine), WHITE.alpha(0.65));
            }
            Fruit::Pod => {
                for s in [-0.35, 0.0, 0.35] {
                    let tip = polar(c, r * 1.5, PI + s);
                    let outline = blade2(c, tip, s * r * 0.3, 0.0, r * 0.01, 3.0, |v| {
                        r * 0.16 * (PI * v.powf(0.7)).sin().max(0.0).powf(0.8)
                    });
                    self.fill(outline, self.tone(0.30));
                    let seeds: Vec<Vec<Seg>> = (1..5)
                        .map(|i| circle_path(c.add(tip.sub(c).scale(i as f32 / 5.0)), r * 0.07))
                        .collect();
                    self.fill(merge(seeds), self.tone(0.08).alpha(0.5));
                }
            }
            Fruit::Hip => {
                self.fill(
                    ellipse_path(c, r * 0.5, r * 0.7, 0.0),
                    self.pal.accent_k(-0.1).mix(self.tone(0.3), 0.3),
                );
                self.fill(
                    ellipse_path(
                        c.add(Pt::new(-r * 0.16, -r * 0.24)),
                        r * 0.16,
                        r * 0.26,
                        0.4,
                    ),
                    WHITE.alpha(0.4),
                );
                for s in [-0.6, 0.0, 0.6] {
                    self.leaflet(Pt::new(c.x, c.y - r * 0.65), s, r * 0.55, sp, rng);
                }
            }
            Fruit::Capsule => {
                self.fill(ellipse_path(c, r * 0.55, r * 0.75, 0.0), self.tone(0.34));
                let mut ribs = Vec::new();
                for i in -2..=2 {
                    let x = c.x + i as f32 * r * 0.22;
                    ribs.push(curve_path(&[
                        Pt::new(x, c.y - r * 0.68),
                        Pt::new(x + i as f32 * r * 0.05, c.y),
                        Pt::new(x, c.y + r * 0.68),
                    ]));
                }
                self.out.push(Shape {
                    path: merge(ribs),
                    fill: None,
                    stroke: Some(self.tone(0.08).alpha(0.5)),
                    width: 0.55,
                });
            }
            Fruit::SeedHead => {
                let n = rng.int(26, 34);
                let gone = rng.range(0.0, TAU);
                let mut rays = Vec::new();
                for k in 0..n {
                    let a = TAU * (k as f32 + rng.sym(0.3)) / n as f32;
                    if (a - gone).sin().abs() < 0.45 && rng.chance(0.6) {
                        continue;
                    }
                    let tip = polar(c, r * rng.range(0.72, 0.86), a);
                    rays.push(vec![Seg::Move(polar(c, r * 0.1, a)), Seg::Line(tip)]);
                    for j in -2..=2 {
                        rays.push(vec![
                            Seg::Move(tip),
                            Seg::Line(polar(tip, r * 0.16, a + j as f32 * 0.32)),
                        ]);
                    }
                }
                self.out.push(Shape {
                    path: merge(rays),
                    fill: None,
                    stroke: Some(self.tone(0.16).alpha(0.85)),
                    width: 0.45,
                });
                self.fill(circle_path(c, r * 0.13), self.tone(0.12));
            }
        }
    }

    /// Tapered spiral tendril (upstream M.tendril).
    pub(crate) fn tendril(&mut self, from: Pt, angle: f32, len: f32, rng: &mut Rng) {
        let turns = rng.range(1.6, 2.3);
        let centre = polar(from, len * 0.55, angle);
        let pts: Vec<Pt> = (0..=40)
            .map(|i| {
                let t = i as f32 / 40.0;
                polar(
                    centre,
                    len * 0.55 * (1.0 - 0.92 * t).powf(1.6),
                    angle + PI + t * turns * TAU,
                )
            })
            .collect();
        self.stem(&pts, 0.65, 0.15);
    }

    /// Copper sparkle accent (upstream M.sparkle).
    pub(crate) fn sparkle(&mut self, c: Pt, r: f32) {
        let k = 0.12;
        let pts = [
            Pt::new(0.0, -r),
            Pt::new(k * r, -k * r),
            Pt::new(r * 0.75, 0.0),
            Pt::new(k * r, k * r),
            Pt::new(0.0, r),
            Pt::new(-k * r, k * r),
            Pt::new(-r * 0.75, 0.0),
            Pt::new(-k * r, -k * r),
        ];
        let mut path = vec![Seg::Move(c.add(pts[0]))];
        for p in &pts[1..] {
            path.push(Seg::Line(c.add(*p)));
        }
        path.push(Seg::Close);
        self.fill(path, self.pal.accent_k(0.0));
        self.out.push(Shape::stroked(
            vec![
                Seg::Move(Pt::new(c.x, c.y - r * 1.15)),
                Seg::Line(Pt::new(c.x, c.y - r * 1.7)),
                Seg::Move(Pt::new(c.x, c.y + r * 1.15)),
                Seg::Line(Pt::new(c.x, c.y + r * 1.7)),
            ],
            self.pal.accent_k(0.0).alpha(0.8),
            0.45,
        ));
    }

    pub(crate) fn rosette(&mut self, c: Pt, r: f32) {
        let rings: Vec<Vec<Seg>> = (0..4)
            .map(|k| circle_path(polar(c, r * 0.5, k as f32 * PI / 2.0 + PI / 4.0), r * 0.42))
            .collect();
        self.out.push(Shape {
            path: merge(rings),
            fill: None,
            stroke: Some(self.pal.accent_k(0.0).alpha(0.85)),
            width: 0.5,
        });
        self.fill(circle_path(c, (r * 0.14).max(0.5)), self.pal.accent_k(0.0));
    }
}

/// Flatten a path of cubics/lines into points (for stem ribbons).
pub(crate) fn flatten_path(path: &[Seg], per: usize) -> Vec<Pt> {
    let mut pts = Vec::new();
    let mut at = Pt::default();
    for seg in path {
        match seg {
            Seg::Move(p) | Seg::Line(p) => {
                at = *p;
                pts.push(at);
            }
            Seg::Cubic(a, b, c) => {
                pts.extend(cubic_pts(at, *a, *b, *c, per).into_iter().skip(1));
                at = *c;
            }
            Seg::Close => {}
        }
    }
    pts
}
