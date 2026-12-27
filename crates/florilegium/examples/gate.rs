#![allow(clippy::unwrap_used)]
// Gate render harness: cargo run -p florilegium --example gate -- <outdir>
// Emits SVG + PPM (rasterized here, no external converter needed)
// per subsystem/theme/seed + shape counts. Convert PPM with PIL.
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
            .unwrap_or("fill='none'".into());
        let st = sh.stroke.map(|p| format!("stroke='rgb({},{},{})' stroke-opacity='{:.2}' stroke-width='{:.2}' stroke-linecap='round'", (p.r * 255.) as u8, (p.g * 255.) as u8, (p.b * 255.) as u8, p.a, sh.width)).unwrap_or_default();
        let _ = write!(s, "<path d='{d}' {f} {st}/>");
    }
    s.push_str("</svg>");
    s
}

// ---------------------------------------------------------- rasterizer
const SS: usize = 2; // supersample

fn flatten(sh: &Shape) -> Vec<Vec<(f32, f32)>> {
    let mut subs: Vec<Vec<(f32, f32)>> = Vec::new();
    let mut cur: Vec<(f32, f32)> = Vec::new();
    let mut at = (0.0f32, 0.0f32);
    for seg in &sh.path {
        match seg {
            Seg::Move(p) => {
                if cur.len() > 1 {
                    subs.push(std::mem::take(&mut cur));
                }
                at = (p.x, p.y);
                cur.push(at);
            }
            Seg::Line(p) => {
                at = (p.x, p.y);
                cur.push(at);
            }
            Seg::Cubic(a, b, c) => {
                let p0 = at;
                for i in 1..=14 {
                    let t = i as f32 / 14.0;
                    let u = 1.0 - t;
                    cur.push((
                        u * u * u * p0.0
                            + 3.0 * u * u * t * a.x
                            + 3.0 * u * t * t * b.x
                            + t * t * t * c.x,
                        u * u * u * p0.1
                            + 3.0 * u * u * t * a.y
                            + 3.0 * u * t * t * b.y
                            + t * t * t * c.y,
                    ));
                }
                at = (c.x, c.y);
            }
            Seg::Close => {
                if let Some(&first) = cur.first() {
                    cur.push(first);
                }
            }
        }
    }
    if cur.len() > 1 {
        subs.push(cur);
    }
    subs
}

fn blend(px: &mut [f32; 3], c: Paint) {
    let a = c.a.clamp(0.0, 1.0);
    px[0] = px[0] * (1.0 - a) + c.r * a;
    px[1] = px[1] * (1.0 - a) + c.g * a;
    px[2] = px[2] * (1.0 - a) + c.b * a;
}

fn ppm(shapes: &[Shape], w: f32, h: f32) -> Vec<u8> {
    let (iw, ih) = ((w as usize) * SS, (h as usize) * SS);
    let mut img = vec![[1.0f32; 3]; iw * ih];
    for sh in shapes {
        let subs = flatten(sh);
        if let Some(fill) = sh.fill {
            // scanline nonzero-winding fill over all subpaths
            let mut edges: Vec<(f32, f32, f32, f32)> = Vec::new();
            for sub in &subs {
                for pair in sub.windows(2) {
                    edges.push((pair[0].0, pair[0].1, pair[1].0, pair[1].1));
                }
                if sub.len() > 2 {
                    let (a, b) = (sub[sub.len() - 1], sub[0]);
                    edges.push((a.0, a.1, b.0, b.1));
                }
            }
            let ymin = edges.iter().map(|e| e.1.min(e.3)).fold(f32::MAX, f32::min);
            let ymax = edges.iter().map(|e| e.1.max(e.3)).fold(f32::MIN, f32::max);
            let y0 = ((ymin * SS as f32).floor() as i32).max(0);
            let y1 = ((ymax * SS as f32).ceil() as i32).min(ih as i32 - 1);
            for yi in y0..=y1 {
                let y = (yi as f32 + 0.5) / SS as f32;
                let mut xs: Vec<(f32, i32)> = Vec::new();
                for &(x0, ey0, x1, ey1) in &edges {
                    if (ey0 <= y && ey1 > y) || (ey1 <= y && ey0 > y) {
                        let t = (y - ey0) / (ey1 - ey0);
                        xs.push((x0 + t * (x1 - x0), if ey1 > ey0 { 1 } else { -1 }));
                    }
                }
                xs.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
                let mut wind = 0i32;
                for pair in xs.windows(2) {
                    wind += pair[0].1;
                    if wind != 0 {
                        let xa = ((pair[0].0 * SS as f32).round() as i32).max(0);
                        let xb = ((pair[1].0 * SS as f32).round() as i32).min(iw as i32);
                        for xi in xa..xb {
                            blend(&mut img[yi as usize * iw + xi as usize], fill);
                        }
                    }
                }
            }
        }
        if let Some(stroke) = sh.stroke {
            let r = (sh.width * 0.5).max(0.3);
            for sub in &subs {
                for pair in sub.windows(2) {
                    let (x0, y0) = pair[0];
                    let (x1, y1) = pair[1];
                    let len = ((x1 - x0).powi(2) + (y1 - y0).powi(2)).sqrt();
                    let steps = ((len / (r * 0.7)).ceil() as usize).max(1);
                    for i in 0..=steps {
                        let t = i as f32 / steps as f32;
                        let (cx, cy) = (x0 + (x1 - x0) * t, y0 + (y1 - y0) * t);
                        let rr = (r * SS as f32).ceil() as i32;
                        let (px, py) = ((cx * SS as f32) as i32, (cy * SS as f32) as i32);
                        for dy in -rr..=rr {
                            for dx in -rr..=rr {
                                if dx * dx + dy * dy <= rr * rr {
                                    let (xi, yi) = (px + dx, py + dy);
                                    if xi >= 0
                                        && yi >= 0
                                        && (xi as usize) < iw
                                        && (yi as usize) < ih
                                    {
                                        blend(&mut img[yi as usize * iw + xi as usize], stroke);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    // downsample + encode P6
    let (ow, oh) = (w as usize, h as usize);
    let mut out = format!("P6\n{ow} {oh}\n255\n").into_bytes();
    for y in 0..oh {
        for x in 0..ow {
            let mut acc = [0.0f32; 3];
            for dy in 0..SS {
                for dx in 0..SS {
                    let p = img[(y * SS + dy) * iw + x * SS + dx];
                    acc[0] += p[0];
                    acc[1] += p[1];
                    acc[2] += p[2];
                }
            }
            let n = (SS * SS) as f32;
            out.extend_from_slice(&[
                (acc[0] / n * 255.0) as u8,
                (acc[1] / n * 255.0) as u8,
                (acc[2] / n * 255.0) as u8,
            ]);
        }
    }
    out
}

fn emit(out: &str, name: &str, shapes: &[Shape], w: f32, h: f32) {
    println!(
        "{name} shapes={} segs={}",
        shapes.len(),
        shapes.iter().map(|s| s.path.len()).sum::<usize>()
    );
    std::fs::write(format!("{out}/{name}.svg"), svg(shapes, w, h)).unwrap();
    std::fs::write(format!("{out}/{name}.ppm"), ppm(shapes, w, h)).unwrap();
}

fn main() {
    let out = std::env::args().nth(1).unwrap_or("/tmp/fl-gates".into());
    std::fs::create_dir_all(&out).unwrap();
    let page = PageCtx {
        page: 1,
        pages: 4,
        heading_ys: vec![180., 420.],
    };
    for theme in Theme::ALL {
        let mut o = Options::default();
        o.theme = theme;
        o.tracery = true;
        let shapes = grow_page(
            &o,
            &page,
            Rect::new(10., 10., 170., 780.),
            Rect::new(200., 10., 380., 780.),
        );
        emit(&out, &format!("margin-{}", theme.id()), &shapes, 220., 800.);
        let fill = grow_fill(&o, &page, Rect::new(10., 10., 560., 420.));
        emit(&out, &format!("fill-{}", theme.id()), &fill, 580., 440.);
    }
    // Species margin across seeds (upstream seeds.png comparison)
    for seed in [1u64, 2, 3, 6] {
        let mut o = Options::default();
        o.seed = seed;
        let shapes = grow_page(
            &o,
            &page,
            Rect::new(10., 10., 170., 780.),
            Rect::new(200., 10., 380., 780.),
        );
        emit(&out, &format!("seed{seed}"), &shapes, 220., 800.);
        // last-page fill, wide
        let last = PageCtx {
            page: 3,
            pages: 4,
            heading_ys: vec![],
        };
        let fill = grow_fill(&o, &last, Rect::new(10., 10., 560., 560.));
        emit(&out, &format!("lastpage-seed{seed}"), &fill, 580., 580.);
    }
    let mut o = Options::default();
    o.tracery = true;
    let hp = headpiece(&o, Rect::new(10., 10., 420., 150.));
    emit(&out, "headpiece", &hp, 440., 170.);
}
