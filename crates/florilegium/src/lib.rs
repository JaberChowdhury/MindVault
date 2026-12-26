//! Procedural Delft-blue page margins — Rust port of
//! [florilegium](https://github.com/kevinraymond/florilegium) (MIT, see
//! `NOTICE` in this crate).
//!
//! Plants, visitors, shells and Gothic tracery are sampled from
//! genomes and grown into whatever free space a page leaves by a
//! greedy largest-free-disc loop, then painted like watercolor:
//! layered translucent washes with a darker ink edge. Everything is
//! computed from a seed — no images, no imported paths — and emitted
//! as vector [`Shape`]s in page points, top-left origin, y down.
//!
//! A document gets eight species (see [`species`]); each page grows
//! four of them, so they recur through the document the way plants
//! recur through a garden. With aging on, the garden runs from buds
//! on the first page to fruit and seed heads on the last.

use std::f32::consts::{PI, TAU};

// ---------------------------------------------------------------- RNG

/// Deterministic RNG (SplitMix64 seeding + xoshiro256** core).
/// Same seed, same garden, on every platform.
pub struct Rng(u64, u64, u64, u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut next = || {
            z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut x = z;
            x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            x ^ (x >> 31)
        };
        Self(next(), next(), next(), next())
    }

    pub fn u64(&mut self) -> u64 {
        let result = (self.1.wrapping_mul(5)).rotate_left(7).wrapping_mul(9);
        let t = self.1 << 17;
        self.2 ^= self.0;
        self.3 ^= self.1;
        self.1 ^= self.2;
        self.0 ^= self.3;
        self.2 ^= t;
        self.3 = self.3.rotate_left(45);
        result
    }

    /// Uniform in [0, 1).
    pub fn f32(&mut self) -> f32 {
        (self.u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    pub fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + self.f32() * (hi - lo)
    }

    pub fn usize(&mut self, n: usize) -> usize {
        (self.u64() % n.max(1) as u64) as usize
    }

    pub fn chance(&mut self, p: f32) -> bool {
        self.f32() < p
    }

    pub fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[self.usize(xs.len())]
    }
}

/// Mix a document seed with a stream index (page, species, …).
pub fn mix(seed: u64, stream: u64) -> u64 {
    let mut z = seed ^ stream.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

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
    fn add(self, o: Pt) -> Pt {
        Pt::new(self.x + o.x, self.y + o.y)
    }
    fn sub(self, o: Pt) -> Pt {
        Pt::new(self.x - o.x, self.y - o.y)
    }
    fn scale(self, s: f32) -> Pt {
        Pt::new(self.x * s, self.y * s)
    }
    fn len(self) -> f32 {
        (self.x * self.x + self.y * self.y).sqrt()
    }
    fn norm(self) -> Pt {
        let l = self.len().max(1e-6);
        self.scale(1.0 / l)
    }
    fn rot(self, a: f32) -> Pt {
        let (s, c) = a.sin_cos();
        Pt::new(self.x * c - self.y * s, self.x * s + self.y * c)
    }
    fn dist(self, o: Pt) -> f32 {
        self.sub(o).len()
    }
}

/// Polar offset: angle 0 = up, positive clockwise (screen y down).
fn polar(c: Pt, r: f32, a: f32) -> Pt {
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

// ---------------------------------------------------------------- paint

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Paint {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Paint {
    pub fn rgb(r: f32, g: f32, b: f32) -> Self {
        Self { r, g, b, a: 1.0 }
    }
    pub fn alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }
    /// Mix toward white (t > 0) or black (t < 0).
    pub fn shade(self, t: f32) -> Self {
        if t >= 0.0 {
            Self::rgb(
                self.r + (1.0 - self.r) * t,
                self.g + (1.0 - self.g) * t,
                self.b + (1.0 - self.b) * t,
            )
            .alpha(self.a)
        } else {
            Self::rgb(self.r * (1.0 + t), self.g * (1.0 + t), self.b * (1.0 + t)).alpha(self.a)
        }
    }
    pub fn mix(self, o: Paint, t: f32) -> Self {
        Self::rgb(
            self.r + (o.r - self.r) * t,
            self.g + (o.g - self.g) * t,
            self.b + (o.b - self.b) * t,
        )
        .alpha(self.a + (o.a - self.a) * t)
    }
    pub fn from_hex(hex: &str) -> Option<Self> {
        let h = hex.trim().trim_start_matches('#');
        if h.len() != 6 {
            return None;
        }
        let v = u32::from_str_radix(h, 16).ok()?;
        Some(Self::rgb(
            ((v >> 16) & 0xff) as f32 / 255.0,
            ((v >> 8) & 0xff) as f32 / 255.0,
            (v & 0xff) as f32 / 255.0,
        ))
    }
    pub fn to_hex(self) -> String {
        format!(
            "#{:02x}{:02x}{:02x}",
            (self.r.clamp(0.0, 1.0) * 255.0).round() as u8,
            (self.g.clamp(0.0, 1.0) * 255.0).round() as u8,
            (self.b.clamp(0.0, 1.0) * 255.0).round() as u8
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
    fn filled(path: Vec<Seg>, fill: Paint) -> Self {
        Self {
            path,
            fill: Some(fill),
            stroke: None,
            width: 0.0,
        }
    }
    fn stroked(path: Vec<Seg>, stroke: Paint, width: f32) -> Self {
        Self {
            path,
            fill: None,
            stroke: Some(stroke),
            width,
        }
    }
}

/// Watercolor: the same closed path washed three times with jittered
/// translucent layers, then an ink edge. This is the Delft look —
/// pigment pooling darker at the rim, paper showing through.
fn wash(out: &mut Vec<Shape>, path: &[Seg], base: Paint, ink: Paint, rng: &mut Rng) {
    let centre = path_centre(path);
    for (scale, alpha) in [(1.0, 0.30), (0.93, 0.26), (0.82, 0.22)] {
        let jx = rng.range(-0.6, 0.6);
        let jy = rng.range(-0.6, 0.6);
        let p: Vec<Seg> = path
            .iter()
            .map(|s| map_seg(*s, |pt| {
                centre.add(pt.sub(centre).scale(scale)).add(Pt::new(jx, jy))
            }))
            .collect();
        out.push(Shape::filled(p, base.alpha(alpha)));
    }
    out.push(Shape {
        path: path.to_vec(),
        fill: None,
        stroke: Some(ink.alpha(0.55)),
        width: 0.7,
    });
}

fn map_seg(s: Seg, f: impl Fn(Pt) -> Pt) -> Seg {
    match s {
        Seg::Move(p) => Seg::Move(f(p)),
        Seg::Line(p) => Seg::Line(f(p)),
        Seg::Cubic(a, b, c) => Seg::Cubic(f(a), f(b), f(c)),
        Seg::Close => Seg::Close,
    }
}

fn path_centre(path: &[Seg]) -> Pt {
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

/// Closed petal/leaf outline from base to tip with two cubic sides.
fn petal_path(base: Pt, tip: Pt, width: f32, bulge: f32) -> Vec<Seg> {
    let axis = tip.sub(base);
    let side = Pt::new(-axis.y, axis.x).norm();
    let c1 = base.add(axis.scale(bulge)).add(side.scale(width));
    let c2 = base.add(axis.scale(1.0 - bulge)).add(side.scale(width * 0.55));
    let c3 = base.add(axis.scale(1.0 - bulge)).add(side.scale(-width * 0.55));
    let c4 = base.add(axis.scale(bulge)).add(side.scale(-width));
    vec![
        Seg::Move(base),
        Seg::Cubic(c1, c2, tip),
        Seg::Cubic(c3, c4, base),
        Seg::Close,
    ]
}

fn circle_path(c: Pt, r: f32) -> Vec<Seg> {
    ellipse_path(c, r, r, 0.0)
}

fn ellipse_path(c: Pt, rx: f32, ry: f32, rot: f32) -> Vec<Seg> {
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
fn curve_path(pts: &[Pt]) -> Vec<Seg> {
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

// --------------------------------------------------------------- options

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    Species,
    Geometric,
    Math,
    Shells,
    Glass,
    Chemistry,
}

impl Theme {
    pub const ALL: [Self; 6] = [
        Self::Species,
        Self::Geometric,
        Self::Math,
        Self::Shells,
        Self::Glass,
        Self::Chemistry,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Species => "Species garden",
            Self::Geometric => "Geometric",
            Self::Math => "Math",
            Self::Shells => "Shells",
            Self::Glass => "Glass",
            Self::Chemistry => "Chemistry",
        }
    }
    pub fn id(self) -> &'static str {
        match self {
            Self::Species => "species",
            Self::Geometric => "geometric",
            Self::Math => "math",
            Self::Shells => "shells",
            Self::Glass => "glass",
            Self::Chemistry => "chemistry",
        }
    }
    pub fn from_id(id: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|t| t.id() == id)
            .unwrap_or(Self::Species)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    pub seed: u64,
    pub theme: Theme,
    /// Base ink; Delft blue by default, any hue works.
    pub ink: Paint,
    /// 0.2 (sparse) .. 1.6 (lush). 1.0 is the upstream density.
    pub density: f32,
    pub visitors: bool,
    pub shells: bool,
    pub tracery: bool,
    pub aging: bool,
    pub section_flowers: bool,
    pub decorated_initial: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            seed: 6,
            theme: Theme::Species,
            ink: Paint::rgb(0.106, 0.227, 0.612), // Delft #1b3a9c
            density: 1.0,
            visitors: true,
            shells: true,
            tracery: false,
            aging: false,
            section_flowers: true,
            decorated_initial: false,
        }
    }
}

/// Where a page sits in its document.
#[derive(Clone, Debug)]
pub struct PageCtx {
    pub page: usize,
    pub pages: usize,
    /// Heading baselines on this page, points from page top.
    pub heading_ys: Vec<f32>,
}

impl PageCtx {
    /// 0 = spring buds, 1 = autumn fruit (only meaningful with aging).
    pub fn season(&self, aging: bool) -> f32 {
        if !aging || self.pages <= 1 {
            0.45
        } else {
            self.page as f32 / (self.pages - 1) as f32
        }
    }
    pub fn is_last(&self) -> bool {
        self.page + 1 >= self.pages
    }
}

// ---------------------------------------------------------------- genome

/// Fifteen body plans. A plan keeps botany's rules: a lily has its
/// parts in threes, a pea flower is two-sided with a pod.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BodyPlan {
    Rose,
    Lily,
    Pea,
    Umbellifer,
    Mustard,
    Daisy,
    Bell,
    Orchid,
    Iris,
    Poppy,
    Heath,
    Vine,
    Grass,
    Thistle,
    Foxglove,
}

impl BodyPlan {
    pub const ALL: [Self; 15] = [
        Self::Rose,
        Self::Lily,
        Self::Pea,
        Self::Umbellifer,
        Self::Mustard,
        Self::Daisy,
        Self::Bell,
        Self::Orchid,
        Self::Iris,
        Self::Poppy,
        Self::Heath,
        Self::Vine,
        Self::Grass,
        Self::Thistle,
        Self::Foxglove,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Rose => "rose",
            Self::Lily => "lily",
            Self::Pea => "pea",
            Self::Umbellifer => "umbellifer",
            Self::Mustard => "mustard",
            Self::Daisy => "daisy",
            Self::Bell => "bellflower",
            Self::Orchid => "orchid",
            Self::Iris => "iris",
            Self::Poppy => "poppy",
            Self::Heath => "heath",
            Self::Vine => "vine",
            Self::Grass => "grass",
            Self::Thistle => "thistle",
            Self::Foxglove => "foxglove",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlowerForm {
    Wheel,
    Cup,
    Bell,
    Pea,
    Lily,
    Rose,
    Umbel,
    Spike,
    Composite,
    Tube,
    Star,
    Orchid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeafShape {
    Oval,
    Lance,
    Round,
    Heart,
    Lobed,
    Needle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fruit {
    Berries,
    Pod,
    Nutlets,
    Hip,
    Capsule,
    SeedHead,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisitorKind {
    Butterfly,
    Moth,
    Bee,
    Hoverfly,
    Dragonfly,
    Ladybird,
    Beetle,
    Caterpillar,
    Snail,
    Bird,
    Hummingbird,
    Hawkmoth,
}

impl VisitorKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Butterfly => "butterfly",
            Self::Moth => "moth",
            Self::Bee => "bee",
            Self::Hoverfly => "hoverfly",
            Self::Dragonfly => "dragonfly",
            Self::Ladybird => "ladybird",
            Self::Beetle => "beetle",
            Self::Caterpillar => "caterpillar",
            Self::Snail => "snail",
            Self::Bird => "bird",
            Self::Hummingbird => "hummingbird",
            Self::Hawkmoth => "hawkmoth",
        }
    }
}

/// A species: traits sampled in a fixed order from its body plan.
/// (Upstream samples 62 traits; this port samples the ~30 that drive
/// the drawing — see crate NOTICE.)
#[derive(Clone, Debug, PartialEq)]
pub struct Species {
    pub plan: BodyPlan,
    pub form: FlowerForm,
    pub petals: usize,
    pub petal_len: f32,
    pub petal_width: f32,
    pub petal_notch: bool,
    pub centre_r: f32,
    pub stamens: usize,
    pub cluster: usize,
    pub leaf: LeafShape,
    pub leaflets: usize,
    pub leaf_len: f32,
    pub leaf_width: f32,
    pub serrated: bool,
    pub hairy: bool,
    pub tendrils: bool,
    pub thorns: bool,
    pub stem_curve: f32,
    pub branch_angle: f32,
    pub fruit: Fruit,
    pub visitor: VisitorKind,
    /// 0 = ink hue, 1 = fully natural colour.
    pub naturalness: f32,
    pub hue_shift: f32,
}

impl Species {
    pub fn sample(rng: &mut Rng) -> Self {
        let plan = *rng.pick(&BodyPlan::ALL);
        Self::sample_plan(rng, plan)
    }

    pub fn sample_plan(rng: &mut Rng, plan: BodyPlan) -> Self {
        use BodyPlan as B;
        use FlowerForm as F;
        let (form, petals, leaf, fruit, visitor) = match plan {
            B::Rose => (F::Rose, 5, LeafShape::Oval, Fruit::Hip, VisitorKind::Bee),
            B::Lily => (F::Lily, 6, LeafShape::Lance, Fruit::Capsule, VisitorKind::Hawkmoth),
            B::Pea => (F::Pea, 5, LeafShape::Oval, Fruit::Pod, VisitorKind::Bee),
            B::Umbellifer => (F::Umbel, 5, LeafShape::Lobed, Fruit::SeedHead, VisitorKind::Hoverfly),
            B::Mustard => (F::Wheel, 4, LeafShape::Oval, Fruit::Pod, VisitorKind::Bee),
            B::Daisy => (F::Composite, 13, LeafShape::Lance, Fruit::SeedHead, VisitorKind::Butterfly),
            B::Bell => (F::Bell, 5, LeafShape::Heart, Fruit::Capsule, VisitorKind::Bee),
            B::Orchid => (F::Orchid, 6, LeafShape::Oval, Fruit::Capsule, VisitorKind::Moth),
            B::Iris => (F::Lily, 6, LeafShape::Needle, Fruit::Capsule, VisitorKind::Bee),
            B::Poppy => (F::Cup, 4, LeafShape::Lobed, Fruit::Capsule, VisitorKind::Beetle),
            B::Heath => (F::Bell, 4, LeafShape::Needle, Fruit::Berries, VisitorKind::Bee),
            B::Vine => (F::Star, 5, LeafShape::Heart, Fruit::Berries, VisitorKind::Bird),
            B::Grass => (F::Spike, 3, LeafShape::Needle, Fruit::SeedHead, VisitorKind::Caterpillar),
            B::Thistle => (F::Composite, 21, LeafShape::Lobed, Fruit::SeedHead, VisitorKind::Butterfly),
            B::Foxglove => (F::Tube, 5, LeafShape::Oval, Fruit::Capsule, VisitorKind::Bee),
        };
        Self {
            plan,
            form,
            petals,
            petal_len: rng.range(0.75, 1.3),
            petal_width: rng.range(0.3, 0.62),
            petal_notch: rng.chance(0.35),
            centre_r: rng.range(0.14, 0.3),
            stamens: 3 + rng.usize(9),
            cluster: 1 + rng.usize(7),
            leaf,
            leaflets: match plan {
                B::Rose | B::Pea => 3 + 2 * rng.usize(3),
                B::Umbellifer => 5 + rng.usize(6),
                _ => 1,
            },
            leaf_len: rng.range(0.8, 1.5),
            leaf_width: rng.range(0.22, 0.5),
            serrated: rng.chance(0.4),
            hairy: rng.chance(0.3),
            tendrils: plan == B::Pea || plan == B::Vine || rng.chance(0.15),
            thorns: plan == B::Rose || plan == B::Thistle,
            stem_curve: rng.range(0.15, 0.6),
            branch_angle: rng.range(0.45, 0.95),
            fruit,
            visitor,
            naturalness: rng.range(0.0, 0.35),
            hue_shift: rng.range(-0.12, 0.12),
        }
    }

    /// The species can describe itself, as upstream's do.
    pub fn describe(&self) -> String {
        let form = match self.form {
            FlowerForm::Wheel => "wheel",
            FlowerForm::Cup => "cup",
            FlowerForm::Bell => "bell",
            FlowerForm::Pea => "pea flower",
            FlowerForm::Lily => "lily",
            FlowerForm::Rose => "rose",
            FlowerForm::Umbel => "umbel",
            FlowerForm::Spike => "spike",
            FlowerForm::Composite => "composite head",
            FlowerForm::Tube => "tube",
            FlowerForm::Star => "star",
            FlowerForm::Orchid => "orchid",
        };
        let leaf = match self.leaf {
            LeafShape::Oval => "oval",
            LeafShape::Lance => "lance-shaped",
            LeafShape::Round => "round",
            LeafShape::Heart => "heart-shaped",
            LeafShape::Lobed => "lobed",
            LeafShape::Needle => "needle",
        };
        let fruit = match self.fruit {
            Fruit::Berries => "berries",
            Fruit::Pod => "pods",
            Fruit::Nutlets => "nutlets",
            Fruit::Hip => "hips",
            Fruit::Capsule => "capsules",
            Fruit::SeedHead => "seed heads",
        };
        format!(
            "A {} of {} petals, for {}s; {}{} {} leaves{}; then {}.",
            form,
            self.petals,
            self.visitor.label(),
            if self.hairy { "hairy, " } else { "" },
            if self.serrated { "serrated" } else { "smooth-edged" },
            leaf,
            if self.tendrils {
                ", climbing by tendrils"
            } else {
                ""
            },
            fruit
        )
    }
}

/// The document's eight species, sampled once from the seed.
pub fn species(seed: u64) -> Vec<Species> {
    let mut rng = Rng::new(mix(seed, 0x5eed));
    (0..8).map(|_| Species::sample(&mut rng)).collect()
}

// ---------------------------------------------------------------- palette

struct Palette {
    ink: Paint,
    deep: Paint,
    mid: Paint,
    pale: Paint,
    leaf: Paint,
    accent: Paint,
}

impl Palette {
    fn new(opts: &Options) -> Self {
        let ink = opts.ink;
        // Leaf green is the ink rotated toward green, kept Delft-ish:
        // mostly ink, a breath of green, unless the theme is shells.
        let green = Paint::rgb(0.16, 0.42, 0.24);
        let copper = Paint::rgb(0.72, 0.35, 0.16);
        Self {
            ink,
            deep: ink.shade(-0.25),
            mid: ink.shade(0.18),
            pale: ink.shade(0.55),
            leaf: ink.mix(green, 0.45),
            accent: copper,
        }
    }
    fn flower(&self, sp: &Species) -> Paint {
        // Slight per-species variation around the ink, a little
        // natural colour bleeding in.
        let natural = Paint::rgb(0.75, 0.35, 0.45);
        self.mid
            .mix(natural, sp.naturalness * 0.5)
            .shade(sp.hue_shift)
    }
}

// ---------------------------------------------------------------- drawing

struct Painter<'a> {
    out: Vec<Shape>,
    pal: &'a Palette,
    theme: Theme,
}

impl Painter<'_> {
    fn stem(&mut self, pts: &[Pt], width: f32, rng: &mut Rng) {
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

    fn leaf(&mut self, base: Pt, angle: f32, len: f32, sp: &Species, rng: &mut Rng) {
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
                        self.pal.deep.alpha(0.45),
                        0.6,
                    ));
                }
            }
        }
    }

    /// One flower (or bud / fruit, by season) centred at `c`, radius r.
    fn flower(&mut self, c: Pt, r: f32, sp: &Species, season: f32, rng: &mut Rng) {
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

    fn simple_flower(&mut self, c: Pt, r: f32, petals: usize, col: Paint, rng: &mut Rng) {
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
            wash(&mut self.out, &path, col, self.pal.ink, rng);
        }
        wash(
            &mut self.out,
            &circle_path(c, r * 0.2),
            self.pal.accent.mix(self.pal.ink, 0.35),
            self.pal.ink,
            rng,
        );
    }

    fn stamens(&mut self, c: Pt, r: f32, sp: &Species, rng: &mut Rng) {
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

    fn bell(&mut self, top: Pt, r: f32, col: Paint, rng: &mut Rng) {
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

    fn bud(&mut self, c: Pt, r: f32, sp: &Species, rng: &mut Rng) {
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

    fn fruit(&mut self, c: Pt, r: f32, sp: &Species, rng: &mut Rng) {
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

    fn tendril(&mut self, from: Pt, angle: f32, len: f32, rng: &mut Rng) {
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

fn serrated_leaf(base: Pt, tip: Pt, width: f32) -> Vec<Seg> {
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

// ---------------------------------------------------------------- visitors

impl Painter<'_> {
    fn visitor(&mut self, kind: VisitorKind, c: Pt, r: f32, flip: f32, rng: &mut Rng) {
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
            VisitorKind::Bee | VisitorKind::Hoverfly => {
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
            VisitorKind::Dragonfly => {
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
    fn shell_spiral(&mut self, c: Pt, r: f32, rng: &mut Rng) {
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

    fn shell(&mut self, kind: usize, c: Pt, r: f32, rng: &mut Rng) {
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

fn col_of(pal: &Palette) -> Paint {
    pal.mid
}

// ---------------------------------------------------------------- tracery

impl Painter<'_> {
    /// Gothic headpiece: a screen of lights under a flat arch, foils
    /// in the spandrels. `rect` is the band to fill.
    fn headpiece(&mut self, rect: Rect, rng: &mut Rng) {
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

    fn rose_window(&mut self, c: Pt, r: f32, rng: &mut Rng) {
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
    fn molecule(&mut self, c: Pt, r: f32, rng: &mut Rng) {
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
    fn glass_shard(&mut self, c: Pt, r: f32, rng: &mut Rng) {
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

    fn crystal(&mut self, c: Pt, r: f32, rng: &mut Rng) {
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

// ---------------------------------------------------------------- growth

/// Occupied discs; the loop always asks for the largest free disc.
struct Field {
    rect: Rect,
    discs: Vec<(Pt, f32)>,
}

impl Field {
    fn new(rect: Rect) -> Self {
        Self {
            rect,
            discs: Vec::new(),
        }
    }
    fn occupy(&mut self, c: Pt, r: f32) {
        self.discs.push((c, r));
    }
    fn free_radius(&self, p: Pt) -> f32 {
        let mut r = (p.x - self.rect.x)
            .min(self.rect.right() - p.x)
            .min(p.y - self.rect.y)
            .min(self.rect.bottom() - p.y);
        for (c, cr) in &self.discs {
            r = r.min(p.dist(*c) - cr);
        }
        r
    }
    /// Largest free disc, searched on a jittered grid (big holes
    /// first, small ones last — the upstream loop's character).
    fn largest_free(&self, rng: &mut Rng) -> Option<(Pt, f32)> {
        let step = 7.0;
        let mut best: Option<(Pt, f32)> = None;
        let mut y = self.rect.y + step * 0.5;
        while y < self.rect.bottom() {
            let mut x = self.rect.x + step * 0.5;
            while x < self.rect.right() {
                let p = Pt::new(x + rng.range(-2.0, 2.0), y + rng.range(-2.0, 2.0));
                let r = self.free_radius(p);
                if best.is_none_or(|(_, br)| r > br) {
                    best = Some((p, r));
                }
                x += step;
            }
            y += step;
        }
        best
    }
    fn coverage(&self) -> f32 {
        // Sampled fraction of the rect inside some disc.
        let (mut hit, mut total) = (0, 0);
        let mut y = self.rect.y + 3.0;
        while y < self.rect.bottom() {
            let mut x = self.rect.x + 3.0;
            while x < self.rect.right() {
                total += 1;
                if self
                    .discs
                    .iter()
                    .any(|(c, r)| Pt::new(x, y).dist(*c) <= *r)
                {
                    hit += 1;
                }
                x += 6.0;
            }
            y += 6.0;
        }
        if total == 0 {
            0.0
        } else {
            hit as f32 / total as f32
        }
    }
}

/// Grow one page's margin garden.
///
/// `margin` is the free strip (points, top-left origin); `text` is
/// the text block, used for section flowers and the decorated
/// initial frame. Returns vector shapes in page coordinates.
pub fn grow_page(opts: &Options, page: &PageCtx, margin: Rect, text: Rect) -> Vec<Shape> {
    let pal = Palette::new(opts);
    let mut p = Painter {
        out: Vec::new(),
        pal: &pal,
        theme: opts.theme,
    };
    if margin.w < 24.0 || margin.h < 60.0 {
        return p.out;
    }
    let season = page.season(opts.aging);
    let mut rng = Rng::new(mix(opts.seed, 0x9a6e + page.page as u64));
    let doc_species = species(opts.seed);
    // Four of the document's eight species grow on this page.
    let start = rng.usize(8);
    let page_species: Vec<&Species> = (0..4)
        .map(|i| &doc_species[(start + i * 2) % 8])
        .collect();

    let mut field = Field::new(margin.inset(3.0));

    // Tracery headpiece band across the top of the margin.
    let mut garden_top = margin.y;
    if opts.tracery {
        let band_h = (margin.h * 0.14).clamp(46.0, 92.0);
        let band = Rect::new(margin.x + 2.0, margin.y + 2.0, margin.w - 4.0, band_h);
        p.headpiece(band, &mut rng);
        field.occupy(
            Pt::new(margin.x + margin.w / 2.0, margin.y + band_h / 2.0),
            margin.w * 0.62,
        );
        garden_top = margin.y + band_h + 6.0;
    }

    if opts.theme == Theme::Shells {
        grow_shells(&mut p, &mut field, opts, garden_top, &mut rng);
    } else {
        grow_plants(
            &mut p,
            &mut field,
            opts,
            &page_species,
            season,
            garden_top,
            page.is_last(),
            &mut rng,
        );
    }

    // Visitors fly in, each to a hole of its own.
    if opts.visitors && opts.theme != Theme::Shells {
        let want = (3.0 * opts.density).round() as usize;
        for i in 0..want {
            let Some((c, r)) = field.largest_free(&mut rng) else {
                break;
            };
            if r < 9.0 {
                break;
            }
            let sp = page_species[i % page_species.len()];
            let kind = if i == 0 {
                sp.visitor
            } else {
                *rng.pick(&[
                    VisitorKind::Butterfly,
                    VisitorKind::Bee,
                    VisitorKind::Dragonfly,
                    VisitorKind::Ladybird,
                    VisitorKind::Bird,
                    VisitorKind::Snail,
                    VisitorKind::Caterpillar,
                ])
            };
            let flip = if rng.chance(0.5) { 1.0 } else { -1.0 };
            p.visitor(kind, c, (r * 0.72).min(30.0), flip, &mut rng);
            field.occupy(c, r * 0.9);
        }
    }

    // Shells on the ground at the foot of the plants.
    if opts.shells && opts.theme != Theme::Shells && page.page % 3 == 2 {
        let n = 2 + rng.usize(2);
        for i in 0..n {
            let cx = margin.x + margin.w * (0.22 + 0.28 * i as f32) + rng.range(-6.0, 6.0);
            let cy = margin.bottom() - rng.range(14.0, 26.0);
            p.shell(rng.usize(6), Pt::new(cx, cy), rng.range(11.0, 17.0), &mut rng);
        }
    }

    // Copper flower beside each heading, in the margin's inner edge.
    if opts.section_flowers {
        for (i, y) in page.heading_ys.iter().enumerate() {
            let sp = page_species[i % page_species.len()];
            let c = Pt::new(margin.right() - 13.0, *y);
            let mut copper = Painter {
                out: Vec::new(),
                pal: &pal,
                theme: opts.theme,
            };
            copper.flower(c, 10.0, sp, 0.45, &mut rng);
            // Recolour toward copper: the way headings were once
            // picked out in red.
            for shape in &mut copper.out {
                if let Some(f) = &mut shape.fill {
                    *f = f.mix(pal.accent, 0.55);
                }
                if let Some(s) = &mut shape.stroke {
                    *s = s.mix(pal.accent, 0.45);
                }
            }
            p.out.extend(copper.out);
        }
    }

    // Decorated initial frame at the text block's top-left; the
    // caller draws the letter itself inside it.
    if opts.decorated_initial && page.page == 0 {
        let box_r = Rect::new(text.x, text.y, 52.0, 52.0);
        initial_frame(&mut p, box_r, &page_species[0], &mut rng);
    }

    p.out
}

fn grow_plants(
    p: &mut Painter,
    field: &mut Field,
    opts: &Options,
    page_species: &[&Species],
    season: f32,
    garden_top: f32,
    last_page: bool,
    rng: &mut Rng,
) {
    let rect = field.rect;
    let density = opts.density.clamp(0.2, 1.6);
    // Main stems rise from the foot of the margin.
    let stems = 3 + rng.usize(2);
    let mut tips: Vec<(Pt, usize)> = Vec::new();
    for i in 0..stems {
        let sp = page_species[i % page_species.len()];
        let root_x = rect.x + rect.w * (i as f32 + 0.5) / stems as f32 + rng.range(-8.0, 8.0);
        let top_y = garden_top + rng.range(0.0, rect.h * 0.22);
        let sway = rng.range(-1.0, 1.0) * rect.w * 0.42 * sp.stem_curve;
        let mut pts = Vec::new();
        let nodes = 7;
        for n in 0..=nodes {
            let t = n as f32 / nodes as f32;
            let y = rect.bottom() - t * (rect.bottom() - top_y);
            let x = root_x + sway * (t * PI * 0.9).sin() + rng.range(-2.5, 2.5);
            pts.push(Pt::new(x.clamp(rect.x + 6.0, rect.right() - 6.0), y));
        }
        p.stem(&pts, 1.7, rng);
        // Leaves open as the tip passes their nodes; thorns for roses.
        for (n, at) in pts.iter().enumerate().skip(1).take(nodes - 1) {
            let side = if n % 2 == 0 { 1.0 } else { -1.0 };
            let len = rect.w * 0.34 * sp.leaf_len * rng.range(0.75, 1.1);
            p.leaf(*at, side * rng.range(0.85, 1.25), len, sp, rng);
            field.occupy(
                polar(*at, len * 0.55, side * 1.05),
                len * 0.34,
            );
            if sp.thorns {
                let thorn = petal_path(
                    *at,
                    polar(*at, 9.0, -side * 1.9),
                    2.6,
                    0.4,
                );
                wash(&mut p.out, &thorn, p.pal.deep, p.pal.ink, rng);
            }
            if sp.tendrils && n % 3 == 0 {
                p.tendril(*at, side * 1.2, rect.w * 0.3, rng);
            }
        }
        let tip = *pts.last().unwrap_or(&Pt::new(root_x, top_y));
        p.flower(tip, (rect.w * 0.21).clamp(13.0, 30.0), sp, season, rng);
        field.occupy(tip, rect.w * 0.24);
        tips.push((tip, i % page_species.len()));
    }

    // Greedy loop: largest free disc first; a branch grows to it and
    // ends in a flower, leaf cluster or theme ornament. Small holes
    // last, until the margin is full or density says stop.
    let min_r = (11.5 / density).max(6.5);
    let mut guard = 0;
    while guard < 220 {
        guard += 1;
        let Some((c, r)) = field.largest_free(rng) else {
            break;
        };
        if r < min_r {
            break;
        }
        // Branch from the nearest stem tip / occupied edge.
        let from = nearest_anchor(field, c).unwrap_or(Pt::new(c.x, rect.bottom()));
        let mid = from.add(c).scale(0.5).add(Pt::new(
            rng.range(-10.0, 10.0),
            rng.range(-6.0, 14.0),
        ));
        p.stem(&[from, mid, c], 1.1, rng);
        let sp = page_species[rng.usize(page_species.len())];
        let size = (r * 0.92).min(34.0);
        match opts.theme {
            Theme::Geometric if rng.chance(0.4) => p.crystal(c, size, rng),
            Theme::Glass => p.glass_shard(c, size, rng),
            Theme::Chemistry if rng.chance(0.55) => p.molecule(c, size, rng),
            Theme::Math if rng.chance(0.35) => {
                // Golden spiral ornament.
                let mut pts = Vec::new();
                for i in 0..=60 {
                    let t = i as f32 / 60.0;
                    let a = t * 4.5 * TAU;
                    let rad = size * t;
                    pts.push(Pt::new(c.x + rad * a.cos(), c.y + rad * a.sin()));
                }
                p.out.push(Shape::stroked(
                    curve_path(&pts),
                    p.pal.ink.alpha(0.7),
                    1.1,
                ));
                p.simple_flower(c, size * 0.4, 5, p.pal.flower(sp), rng);
            }
            _ => {
                if rng.chance(0.72) {
                    p.flower(c, size, sp, season, rng);
                } else {
                    for k in 0..3 {
                        let a = k as f32 / 3.0 * TAU + rng.range(-0.3, 0.3);
                        p.leaf(c, a, size * 1.15, sp, rng);
                    }
                }
            }
        }
        field.occupy(c, r * 0.94);
    }

    // Last page: the garden fills the space below the text too —
    // caller passes a taller margin; a ground vine ties it off.
    if last_page {
        let y = rect.bottom() - 8.0;
        let pts: Vec<Pt> = (0..=8)
            .map(|i| {
                let t = i as f32 / 8.0;
                Pt::new(
                    rect.x + t * rect.w,
                    y - (t * PI * 3.0).sin().abs() * 7.0,
                )
            })
            .collect();
        p.stem(&pts, 1.2, rng);
        let sp = page_species[0];
        for i in 0..5 {
            let at = pts[i * 2];
            p.leaf(at, if i % 2 == 0 { 0.7 } else { -0.7 }, 20.0, sp, rng);
        }
    }
}

fn nearest_anchor(field: &Field, c: Pt) -> Option<Pt> {
    field
        .discs
        .iter()
        .map(|(dc, r)| {
            let d = c.dist(*dc).max(1.0);
            dc.add(c.sub(*dc).scale((r / d).min(1.0)))
        })
        .min_by(|a, b| {
            a.dist(c)
                .partial_cmp(&b.dist(c))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
}

fn grow_shells(p: &mut Painter, field: &mut Field, opts: &Options, garden_top: f32, rng: &mut Rng) {
    let density = opts.density.clamp(0.2, 1.6);
    // Strands of wrack first.
    for _ in 0..5 {
        let x = field.rect.x + rng.range(0.1, 0.9) * field.rect.w;
        let pts: Vec<Pt> = (0..=6)
            .map(|i| {
                let t = i as f32 / 6.0;
                Pt::new(
                    x + (t * PI * 2.2).sin() * 12.0,
                    garden_top + t * (field.rect.bottom() - garden_top),
                )
            })
            .collect();
        p.stem(&pts, 1.0, rng);
    }
    let min_r = (17.0 / density).max(9.0);
    let mut guard = 0;
    while guard < 120 {
        guard += 1;
        let Some((c, r)) = field.largest_free(rng) else {
            break;
        };
        if r < min_r {
            break;
        }
        p.shell(rng.usize(6), c, (r * 0.9).min(38.0), rng);
        field.occupy(c, r * 0.94);
    }
}

/// Vine-wound frame for a decorated initial.
fn initial_frame(p: &mut Painter, rect: Rect, sp: &Species, rng: &mut Rng) {
    let ink = p.pal.ink;
    // Double rule.
    for inset in [0.0, 3.5] {
        let r = rect.inset(inset);
        p.out.push(Shape::stroked(
            vec![
                Seg::Move(Pt::new(r.x, r.y)),
                Seg::Line(Pt::new(r.right(), r.y)),
                Seg::Line(Pt::new(r.right(), r.bottom())),
                Seg::Line(Pt::new(r.x, r.bottom())),
                Seg::Close,
            ],
            ink.alpha(0.8),
            1.1,
        ));
    }
    // Vine winding round the frame, leaves at the corners.
    let corners = [
        Pt::new(rect.x, rect.y),
        Pt::new(rect.right(), rect.y),
        Pt::new(rect.right(), rect.bottom()),
        Pt::new(rect.x, rect.bottom()),
    ];
    for (i, corner) in corners.iter().enumerate() {
        p.leaf(*corner, i as f32 * PI / 2.0 + 0.6, 17.0, sp, rng);
        p.flower(
            *corner,
            7.5,
            sp,
            0.45,
            rng,
        );
    }
    p.tendril(Pt::new(rect.right(), rect.y + 8.0), 1.4, 26.0, rng);
}

/// Headpiece band alone (for section headings in the text block).
pub fn headpiece(opts: &Options, rect: Rect) -> Vec<Shape> {
    let pal = Palette::new(opts);
    let mut p = Painter {
        out: Vec::new(),
        pal: &pal,
        theme: opts.theme,
    };
    let mut rng = Rng::new(mix(opts.seed, 0x7ace));
    p.headpiece(rect, &mut rng);
    p.out
}

/// One species portrait strip — used by previews/tests.
pub fn specimen(opts: &Options, rect: Rect) -> Vec<Shape> {
    let page = PageCtx {
        page: 2,
        pages: 3,
        heading_ys: Vec::new(),
    };
    grow_page(opts, &page, rect, Rect::new(rect.right(), rect.y, 10.0, rect.h))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page() -> (Options, PageCtx, Rect, Rect) {
        (
            Options::default(),
            PageCtx {
                page: 0,
                pages: 4,
                heading_ys: vec![180.0, 420.0],
            },
            Rect::new(24.0, 40.0, 150.0, 760.0),
            Rect::new(196.0, 40.0, 360.0, 760.0),
        )
    }

    #[test]
    fn deterministic_same_seed_same_garden() {
        let (opts, page, margin, text) = page();
        let a = grow_page(&opts, &page, margin, text);
        let b = grow_page(&opts, &page, margin, text);
        assert_eq!(a, b);
        assert!(a.len() > 200, "garden too sparse: {}", a.len());
        let mut other = opts;
        other.seed = 7;
        assert_ne!(a, grow_page(&other, &page, margin, text));
    }

    #[test]
    fn genome_validity() {
        for seed in 0..40 {
            for sp in species(seed) {
                assert!(sp.petals >= 3);
                assert!((0.5..1.6).contains(&sp.petal_len));
                assert!(!sp.describe().is_empty());
                match sp.plan {
                    BodyPlan::Lily | BodyPlan::Iris => assert_eq!(sp.petals % 3, 0),
                    BodyPlan::Mustard | BodyPlan::Poppy => assert_eq!(sp.petals, 4),
                    BodyPlan::Pea => assert_eq!(sp.fruit, Fruit::Pod),
                    _ => {}
                }
            }
        }
        assert_eq!(species(6).len(), 8);
    }

    #[test]
    fn growth_fills_margin() {
        // The greedy loop fills most of the strip with discs.
        let mut field = Field::new(Rect::new(0.0, 0.0, 140.0, 740.0));
        let mut rng = Rng::new(6);
        while let Some((c, r)) = field.largest_free(&mut rng) {
            if r < 12.0 {
                break;
            }
            field.occupy(c, r * 0.94);
        }
        assert!(field.coverage() > 0.55, "coverage {}", field.coverage());
        let (opts, page, margin, text) = page();
        let shapes = grow_page(&opts, &page, margin, text);
        // Shapes stay near the margin strip; the PDF overlay clips
        // to the strip, so overshoot never reaches the text.
        for s in &shapes {
            for seg in &s.path {
                let pt = match seg {
                    Seg::Move(p) | Seg::Line(p) => Some(*p),
                    Seg::Cubic(_, _, p) => Some(*p),
                    Seg::Close => None,
                };
                if let Some(pt) = pt {
                    assert!(pt.x < margin.right() + 70.0, "shape far from margin: {pt:?}");
                    assert!(pt.x > margin.x - 60.0 && pt.y > margin.y - 60.0);
                    assert!(pt.y < margin.bottom() + 30.0);
                }
            }
        }
    }

    #[test]
    fn themes_and_toggles() {
        let (mut opts, page, margin, text) = page();
        for theme in Theme::ALL {
            opts.theme = theme;
            let shapes = grow_page(&opts, &page, margin, text);
            assert!(shapes.len() > 80, "{theme:?} too sparse: {}", shapes.len());
        }
        opts.theme = Theme::Species;
        opts.visitors = false;
        opts.shells = false;
        let plain = grow_page(&opts, &page, margin, text);
        opts.visitors = true;
        let with = grow_page(&opts, &page, margin, text);
        assert!(with.len() > plain.len());
    }

    #[test]
    fn aging_changes_season() {
        let (mut opts, mut page, margin, text) = page();
        opts.aging = true;
        page.page = 0;
        let spring = grow_page(&opts, &page, margin, text);
        page.page = 3;
        let autumn = grow_page(&opts, &page, margin, text);
        assert_ne!(spring, autumn);
        assert_eq!(page.season(true), 1.0);
    }

    #[test]
    fn perf_budget_per_page() {
        let (opts, page, margin, text) = page();
        let start = std::time::Instant::now();
        let shapes = grow_page(&opts, &page, margin, text);
        let elapsed = start.elapsed();
        assert!(
            elapsed.as_millis() < 250,
            "grow_page took {elapsed:?} for {} shapes",
            shapes.len()
        );
    }
}
