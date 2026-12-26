use crate::*;
use std::f32::consts::{PI, TAU};

// ---------------------------------------------------------------- growth

/// Occupied discs; the loop always asks for the largest free disc.
pub(crate) struct Field {
    rect: Rect,
    discs: Vec<(Pt, f32)>,
}

impl Field {
    pub(crate) fn new(rect: Rect) -> Self {
        Self {
            rect,
            discs: Vec::new(),
        }
    }
    pub(crate) fn occupy(&mut self, c: Pt, r: f32) {
        self.discs.push((c, r));
    }
    pub(crate) fn free_radius(&self, p: Pt) -> f32 {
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
    pub(crate) fn largest_free(&self, rng: &mut Rng) -> Option<(Pt, f32)> {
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
    pub(crate) fn coverage(&self) -> f32 {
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

/// Grow into a wide free region below the text (the upstream
/// `\florilegiumtextend`: the garden fills the space the text
/// leaves free on the last page). `rect` is that free region in
/// page coordinates; plants root along its foot and rise to its
/// top, visitors and ground shells included, every theme.
pub fn grow_fill(opts: &Options, page: &PageCtx, rect: Rect) -> Vec<Shape> {
    let pal = Palette::new(opts);
    let mut p = Painter { out: Vec::new(), pal: &pal, theme: opts.theme };
    if rect.w < 60.0 || rect.h < 70.0 {
        return p.out;
    }
    let season = page.season(opts.aging);
    let mut rng = Rng::new(mix(opts.seed, 0xf111 + page.page as u64));
    let doc_species = species(opts.seed);
    let start = rng.usize(8);
    let page_species: Vec<&Species> = (0..4).map(|i| &doc_species[(start + i * 2) % 8]).collect();
    let mut field = Field::new(rect.inset(3.0));
    if opts.theme == Theme::Shells {
        grow_shells(&mut p, &mut field, opts, rect.y, &mut rng);
    } else {
        grow_plants(&mut p, &mut field, opts, &page_species, season, rect.y, true, &mut rng);
    }
    if opts.visitors && opts.theme != Theme::Shells {
        let want = (4.0 * opts.density).round() as usize;
        for i in 0..want {
            let Some((c, r)) = field.largest_free(&mut rng) else { break };
            if r < 9.0 { break; }
            let kind = if i == 0 { page_species[0].visitor } else {
                *rng.pick(&[VisitorKind::Butterfly, VisitorKind::Bee, VisitorKind::Dragonfly,
                    VisitorKind::Ladybird, VisitorKind::Bird, VisitorKind::Snail])
            };
            let flip = if rng.chance(0.5) { 1.0 } else { -1.0 };
            p.visitor(kind, c, (r * 0.72).min(30.0), flip, &mut rng);
            field.occupy(c, r * 0.9);
        }
    }
    if opts.shells && opts.theme != Theme::Shells {
        let n = 3 + rng.usize(3);
        for i in 0..n {
            let cx = rect.x + rect.w * (i as f32 + 0.5) / n as f32 + rng.range(-14.0, 14.0);
            let cy = rect.bottom() - rng.range(12.0, 24.0);
            p.shell(rng.usize(6), Pt::new(cx, cy), rng.range(11.0, 18.0), &mut rng);
        }
    }
    p.out
}

pub(crate) fn grow_plants(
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
    // Wide fill regions (below text) get more, slimmer stems.
    let stems = ((rect.w / 85.0).round() as usize).clamp(3, 7) + rng.usize(2);
    let mut tips: Vec<(Pt, usize)> = Vec::new();
    for i in 0..stems {
        let sp = page_species[i % page_species.len()];
        let root_x = rect.x + rect.w * (i as f32 + 0.5) / stems as f32 + rng.range(-8.0, 8.0);
        let top_y = garden_top + rng.range(0.0, rect.h * 0.22);
        let sway = rng.range(-1.0, 1.0) * rect.w.min(150.0) * 0.42 * sp.stem_curve;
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
            let len = (rect.w * 0.34).min(48.0) * sp.leaf_len * rng.range(0.75, 1.1);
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
                p.tendril(*at, side * 1.2, (rect.w * 0.3).min(42.0), rng);
            }
        }
        let tip = *pts.last().unwrap_or(&Pt::new(root_x, top_y));
        p.flower(tip, (rect.w * 0.21).clamp(13.0, 30.0), sp, season, rng);
        field.occupy(tip, (rect.w * 0.24).min(36.0));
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

pub(crate) fn nearest_anchor(field: &Field, c: Pt) -> Option<Pt> {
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

pub(crate) fn grow_shells(p: &mut Painter, field: &mut Field, opts: &Options, garden_top: f32, rng: &mut Rng) {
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
pub(crate) fn initial_frame(p: &mut Painter, rect: Rect, sp: &Species, rng: &mut Rng) {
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

    pub(crate) fn page() -> (Options, PageCtx, Rect, Rect) {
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
    pub(crate) fn deterministic_same_seed_same_garden() {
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
    pub(crate) fn genome_validity() {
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
    pub(crate) fn growth_fills_margin() {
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
    pub(crate) fn themes_and_toggles() {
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
    pub(crate) fn aging_changes_season() {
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
    pub(crate) fn perf_budget_per_page() {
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
    #[test]
    pub(crate) fn fill_grows_below_text_all_themes() {
        let (mut opts, page, _, _) = page();
        // Wide free region under a short text block.
        let rect = Rect::new(120.0, 300.0, 440.0, 500.0);
        for theme in Theme::ALL {
            opts.theme = theme;
            let shapes = grow_fill(&opts, &page, rect);
            assert!(shapes.len() > 150, "{theme:?} fill too sparse: {}", shapes.len());
            // Deterministic.
            assert_eq!(shapes, grow_fill(&opts, &page, rect));
            // Reaches across the width and down to the foot, and
            // (nearly) nothing rises into the text above.
            let (mut min_x, mut max_x, mut max_y, mut min_y) =
                (f32::MAX, f32::MIN, f32::MIN, f32::MAX);
            for s in &shapes {
                for seg in &s.path {
                    let pt = match seg {
                        Seg::Move(p) | Seg::Line(p) => Some(*p),
                        Seg::Cubic(_, _, p) => Some(*p),
                        Seg::Close => None,
                    };
                    if let Some(pt) = pt {
                        min_x = min_x.min(pt.x);
                        max_x = max_x.max(pt.x);
                        max_y = max_y.max(pt.y);
                        min_y = min_y.min(pt.y);
                    }
                }
            }
            assert!(min_x < rect.x + 90.0 && max_x > rect.right() - 90.0, "{theme:?} x {min_x}..{max_x}");
            assert!(max_y > rect.bottom() - 40.0, "{theme:?} max_y {max_y}");
            assert!(min_y > rect.y - 45.0, "{theme:?} rises into text: {min_y}");
        }
        // Too-small region grows nothing.
        assert!(grow_fill(&opts, &page, Rect::new(0.0, 0.0, 400.0, 40.0)).is_empty());
    }
}

