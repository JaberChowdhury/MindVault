use crate::*;
use std::f32::consts::PI;

// ---------------------------------------------------------------- RNG

/// mulberry32, 1:1 with upstream `florilegium-ink.lua` M.rng
/// (Tommy Ettinger, public domain): same seed, same draws.
pub struct Rng(u32);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed as u32)
    }
    pub fn u(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x6D2B_79F5);
        let mut t = self.0;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        (t ^ (t >> 14)) as f32 / 4294967296.0
    }
    pub fn u64(&mut self) -> u64 {
        ((self.u() * 4294967296.0) as u64) << 32 | (self.u() * 4294967296.0) as u64
    }
    pub fn f32(&mut self) -> f32 {
        self.u()
    }
    pub fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.u()
    }
    pub fn sym(&mut self, a: f32) -> f32 {
        a * (2.0 * self.u() - 1.0)
    }
    pub fn int(&mut self, a: i32, b: i32) -> i32 {
        a + ((b - a + 1) as f32 * self.u()) as i32
    }
    pub fn usize(&mut self, n: usize) -> usize {
        (self.u() * n.max(1) as f32) as usize % n.max(1)
    }
    pub fn chance(&mut self, p: f32) -> bool {
        self.u() < p
    }
    pub fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[self.usize(xs.len())]
    }
    pub fn normal(&mut self) -> f32 {
        (-2.0 * self.u().max(1e-12).ln()).sqrt() * (2.0 * PI * self.u()).cos()
    }
    pub fn fork(&mut self) -> Rng {
        Rng::new((self.u() * 4294967295.0) as u64)
    }
}

/// Mix a document seed with a stream index (page, species, …).
pub fn mix(seed: u64, stream: u64) -> u64 {
    let mut z = seed ^ stream.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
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

// ---------------------------------------------------------------- palette
// OKLCH tone ramp, 1:1 with upstream florilegium-ink.lua: tone(0)
// darkest navy, tone(1) palest mist, hue of ink drifting violet in
// darks, cyan in lights. Default ink #2456C4, accent copper.

fn srgb_dec(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}
fn srgb_enc(c: f32) -> f32 {
    if c <= 0.0031308 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

pub(crate) fn rgb_to_oklch(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let (r, g, b) = (srgb_dec(r), srgb_dec(g), srgb_dec(b));
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    let ll = 0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s;
    let a = 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s;
    let bb = 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s;
    let c = (a * a + bb * bb).sqrt();
    if c < 1e-4 {
        return (ll, c, 0.0);
    }
    (ll, c, bb.atan2(a).to_degrees())
}

fn oklch_to_rgb(l: f32, c: f32, h: f32) -> Option<Paint> {
    let (a, b) = (c * h.to_radians().cos(), c * h.to_radians().sin());
    let ll = (l + 0.3963377774 * a + 0.2158037573 * b).powi(3);
    let m = (l - 0.1055613458 * a - 0.0638541728 * b).powi(3);
    let s = (l - 0.0894841775 * a - 1.2914855480 * b).powi(3);
    let r = 4.0767416621 * ll - 3.3077115913 * m + 0.2309699292 * s;
    let g = -1.2684380046 * ll + 2.6097574011 * m - 0.3413193965 * s;
    let bb = -0.0041960863 * ll - 0.7034186147 * m + 1.7076147010 * s;
    if r < -1e-4 || g < -1e-4 || bb < -1e-4 || r > 1.0001 || g > 1.0001 || bb > 1.0001 {
        return None;
    }
    Some(Paint::rgb(
        srgb_enc(r.clamp(0.0, 1.0)),
        srgb_enc(g.clamp(0.0, 1.0)),
        srgb_enc(bb.clamp(0.0, 1.0)),
    ))
}

fn oklch_clamped(l: f32, c: f32, h: f32) -> Paint {
    if let Some(p) = oklch_to_rgb(l, c, h) {
        return p;
    }
    let (mut lo, mut hi) = (0.0f32, c);
    for _ in 0..18 {
        let mid = (lo + hi) / 2.0;
        if oklch_to_rgb(l, mid, h).is_some() {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    oklch_to_rgb(l, lo, h).unwrap_or(Paint::rgb(0.5, 0.5, 0.5))
}

/// (t, L, C, hue drift) — upstream STOPS.
const STOPS: [(f32, f32, f32, f32); 6] = [
    (0.00, 0.25, 0.105, 6.0),
    (0.18, 0.35, 0.150, 3.0),
    (0.38, 0.47, 0.175, 0.0),
    (0.58, 0.60, 0.145, -3.0),
    (0.80, 0.77, 0.080, -6.0),
    (1.00, 0.92, 0.030, -8.0),
];

pub(crate) struct Palette {
    pub(crate) ink: Paint,
    pub(crate) deep: Paint,
    pub(crate) mid: Paint,
    pub(crate) pale: Paint,
    pub(crate) leaf: Paint,
    pub(crate) accent: Paint,
    ramp: [Paint; 101],
}

impl Palette {
    pub(crate) fn new(opts: &Options) -> Self {
        let (_, c0, hue) = rgb_to_oklch(opts.ink.r, opts.ink.g, opts.ink.b);
        let chroma_k = if c0 < 1e-4 {
            0.0
        } else {
            (c0 / 0.175).clamp(0.15, 1.3)
        };
        let mut ramp = [Paint::rgb(0.0, 0.0, 0.0); 101];
        for (i, slot) in ramp.iter_mut().enumerate() {
            let t = i as f32 / 100.0;
            let mut k = 0;
            while k + 1 < STOPS.len() - 1 && STOPS[k + 1].0 < t {
                k += 1;
            }
            let (a, b) = (STOPS[k], STOPS[k + 1]);
            let u = (t - a.0) / (b.0 - a.0);
            *slot = oklch_clamped(
                a.1 + (b.1 - a.1) * u,
                (a.2 + (b.2 - a.2) * u) * chroma_k,
                hue + a.3 + (b.3 - a.3) * u,
            );
        }
        let mut pal = Self {
            ink: opts.ink,
            deep: Paint::rgb(0.0, 0.0, 0.0),
            mid: Paint::rgb(0.0, 0.0, 0.0),
            pale: Paint::rgb(0.0, 0.0, 0.0),
            leaf: Paint::rgb(0.0, 0.0, 0.0),
            accent: Paint::rgb(0.71, 0.40, 0.18),
            ramp,
        };
        // Upstream usage tones (florilegium-flora.lua): stems/pooling
        // tone(0.06..0.08), leaves 0.26..0.38, flowers 0.20..0.46.
        // The old 0.44/0.46 leaf/flower tones were the flat mid-blue.
        pal.deep = pal.tone(0.07);
        pal.ink = pal.tone(0.30);
        pal.mid = pal.tone(0.42);
        pal.leaf = pal.tone(0.32);
        pal.pale = pal.tone(0.85);
        pal
    }
    /// Upstream tone(t): point on the ramp.
    pub(crate) fn tone(&self, t: f32) -> Paint {
        self.ramp[(t.clamp(0.0, 1.0) * 100.0).round() as usize]
    }
    pub(crate) fn accent_k(&self, k: f32) -> Paint {
        if k >= 0.0 {
            self.accent.shade(k)
        } else {
            self.accent.shade(k)
        }
    }
    #[allow(dead_code)] // modular asset helper, kept for new species/themes
    pub(crate) fn flower(&self, sp: &Species) -> Paint {
        self.tone(self.flower_t(sp, None))
    }
    /// Upstream M.flower tone draw: 25% dark 0.20..0.28, else
    /// 0.30..0.46; species colour/hue_shift nudges it (white = pale).
    pub(crate) fn flower_t(&self, sp: &Species, rng: Option<&mut Rng>) -> f32 {
        let base = match rng {
            Some(r) => {
                if r.chance(0.25) {
                    r.range(0.20, 0.28)
                } else {
                    r.range(0.30, 0.46)
                }
            }
            None => 0.36,
        };
        (base + sp.hue_shift).clamp(0.10, 0.82)
    }
    /// Upstream leaf tone 0.26..0.38 (leaflet 0.20..0.34).
    pub(crate) fn leaf_t(&self, sp: &Species, rng: &mut Rng, leaflet: bool) -> f32 {
        let base = if leaflet {
            rng.range(0.20, 0.34)
        } else {
            rng.range(0.22, 0.35)
        };
        (base + sp.hue_shift * 0.5).clamp(0.08, 0.75)
    }
    /// Ghost lift: tone t -> t + (1-t)*lift (upstream set_lift).
    pub(crate) fn tone_lift(&self, t: f32, lift: f32) -> Paint {
        self.tone(t + (1.0 - t) * lift)
    }
}
