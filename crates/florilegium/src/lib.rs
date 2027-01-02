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

pub mod genome;
pub mod ink;
pub mod themes;

pub(crate) mod flora;
pub(crate) mod geom;
pub(crate) mod grow;
pub(crate) mod shells;
pub(crate) mod tracery;
pub(crate) mod visitors;

pub(crate) use flora::Painter;
pub use genome::{
    BodyPlan, FlowerForm, Fruit, LeafShape, SPECIES_TRAITS, Species, TraitDef, TraitKind,
    TraitValue, VisitorKind, sample_genome, species,
};
pub(crate) use geom::*;
pub use geom::{Pt, Rect, Seg, Shape};
pub use grow::{grow_fill, grow_page, headpiece, specimen};
pub(crate) use ink::Palette;
pub use ink::{Paint, Rng, mix};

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
            ink: Paint::rgb(
                0x24 as f32 / 255.0,
                0x56 as f32 / 255.0,
                0xC4 as f32 / 255.0,
            ), // upstream ink #2456C4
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

/// Segment/shape counts for density comparisons against upstream
/// (its SVG output can be counted the same way: paths + path
/// commands). `filled_area` is the summed absolute shoelace area
/// of filled shapes in pt² (overlaps double-counted — a density
/// proxy, not coverage).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DensityStats {
    pub shapes: usize,
    pub segments: usize,
    pub filled: usize,
    pub stroked: usize,
    pub filled_area: f32,
}

pub fn density_stats(shapes: &[Shape]) -> DensityStats {
    let mut stats = DensityStats {
        shapes: shapes.len(),
        ..Default::default()
    };
    for shape in shapes {
        stats.segments += shape.path.len();
        if shape.fill.is_some() {
            stats.filled += 1;
            // Shoelace over flattened subpaths (cubics sampled).
            let mut pts: Vec<Pt> = Vec::new();
            let mut at = Pt::new(0.0, 0.0);
            let mut start = at;
            for seg in &shape.path {
                match *seg {
                    Seg::Move(p) => {
                        at = p;
                        start = p;
                        pts.push(p);
                    }
                    Seg::Line(p) => {
                        at = p;
                        pts.push(p);
                    }
                    Seg::Cubic(a, b, c) => {
                        for i in 1..=8 {
                            let t = i as f32 / 8.0;
                            let u = 1.0 - t;
                            pts.push(Pt::new(
                                u * u * u * at.x
                                    + 3.0 * u * u * t * a.x
                                    + 3.0 * u * t * t * b.x
                                    + t * t * t * c.x,
                                u * u * u * at.y
                                    + 3.0 * u * u * t * a.y
                                    + 3.0 * u * t * t * b.y
                                    + t * t * t * c.y,
                            ));
                        }
                        at = c;
                    }
                    Seg::Close => pts.push(start),
                }
            }
            let mut area = 0.0f32;
            for w in pts.windows(2) {
                area += w[0].x * w[1].y - w[1].x * w[0].y;
            }
            stats.filled_area += area.abs() / 2.0;
        }
        if shape.stroke.is_some() {
            stats.stroked += 1;
        }
    }
    stats
}
