#![allow(clippy::unwrap_used)]
// Density proof: cargo run -p florilegium --example density -- [outdir]
// Prints shape/segment counts per seed at density 1.0 (upstream
// default) for a standard margin, and writes SVGs for side-by-side
// comparison with upstream gallery renders.
use florilegium::*;
use std::fmt::Write as _;

fn svg(shapes: &[Shape], w: f32, h: f32) -> String {
    let mut s = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='{w}' height='{h}' viewBox='0 0 {w} {h}'><rect width='100%' height='100%' fill='white'/>"
    );
    for sh in shapes {
        let mut d = String::new();
        for seg in &sh.path {
            match seg {
                Seg::Move(p) => {
                    let _ = write!(d, "M{:.1} {:.1}", p.x, p.y);
                }
                Seg::Line(p) => {
                    let _ = write!(d, "L{:.1} {:.1}", p.x, p.y);
                }
                Seg::Cubic(a, b, c) => {
                    let _ = write!(
                        d,
                        "C{:.1} {:.1} {:.1} {:.1} {:.1} {:.1}",
                        a.x, a.y, b.x, b.y, c.x, c.y
                    );
                }
                Seg::Close => d.push('Z'),
            }
        }
        let f = sh
            .fill
            .map(|p| {
                format!(
                    "fill='rgb({},{},{})' fill-opacity='{:.2}'",
                    (p.r * 255.) as u8,
                    (p.g * 255.) as u8,
                    (p.b * 255.) as u8,
                    p.a
                )
            })
            .unwrap_or_else(|| "fill='none'".into());
        let st = sh.stroke.map(|p| format!(
            "stroke='rgb({},{},{})' stroke-opacity='{:.2}' stroke-width='{:.2}' stroke-linecap='round'",
            (p.r * 255.) as u8, (p.g * 255.) as u8, (p.b * 255.) as u8, p.a, sh.width
        )).unwrap_or_default();
        let _ = write!(s, "<path d='{d}' {f} {st}/>");
    }
    s.push_str("</svg>");
    s
}

fn main() {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "/tmp/fl-density".into());
    std::fs::create_dir_all(&out).unwrap();
    let page = PageCtx {
        page: 1,
        pages: 4,
        heading_ys: vec![],
    };
    // Upstream default page: A4-ish, left margin column ~6cm wide.
    let margin = Rect::new(10., 10., 170., 780.);
    let text = Rect::new(200., 10., 380., 780.);
    for density in [0.5f32, 1.0, 1.35] {
        let mut totals = DensityStats::default();
        for seed in 1..=8u64 {
            let mut o = Options::default();
            o.seed = seed;
            o.density = density;
            let shapes = grow_page(&o, &page, margin, text);
            let stats = density_stats(&shapes);
            totals.shapes += stats.shapes;
            totals.segments += stats.segments;
            totals.filled += stats.filled;
            totals.stroked += stats.stroked;
            totals.filled_area += stats.filled_area;
            if density == 1.0 {
                std::fs::write(
                    format!("{out}/margin-seed{seed}.svg"),
                    svg(&shapes, 220., 800.),
                )
                .unwrap();
            }
        }
        let n = 8.0;
        println!(
            "density {density}: shapes {:.0} segments {:.0} filled {:.0} stroked {:.0} filled_area {:.0}pt2 (mean of 8 seeds)",
            totals.shapes as f32 / n,
            totals.segments as f32 / n,
            totals.filled as f32 / n,
            totals.stroked as f32 / n,
            totals.filled_area / n,
        );
    }
}
