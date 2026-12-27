//! Quantitative theme audit (Wave 11): every bundled theme def,
//! installed exactly as the app installs it (`build_custom` +
//! `brand_for` + `Brand::apply`), measured for WCAG contrast of the
//! text roles over the surfaces they actually paint on.
//!
//! Glass defs are composited over the backdrops a translucent
//! window can sit on — white, black, mid grey, and two saturated
//! wallpapers — with no blur assumed: that is the worst case a
//! compositor without behind-window blur (or X11) presents, and
//! blur only moves the backdrop toward its local average, never
//! past these extremes. The layer stack mirrors the shell: the
//! root paints `window_bg`, side panes/titlebar/ribbon paint
//! `sidebar_bg` over it, the note pane paints `content_bg` over it.
//!
//! ```ignore
//! cargo run -p markdown-editor --example theme_audit            # summary
//! cargo run -p markdown-editor --example theme_audit -- --csv   # every row
//! cargo run -p markdown-editor --example theme_audit -- --glass 100
//! ```

#![allow(clippy::print_stdout)] // example binary: the report is stdout

use gpui::Hsla;
use markdown_editor::themes::{self, CustomTheme, ThemeDef};
use theme::Theme;

/// The theme as installed: palette builder output with the mirrored
/// Brand applied over it (ink alphas, vibrancy resolution), which
/// is what `cx.set_brand` does on every theme change.
fn installed(def: &ThemeDef, glass_opacity: u8) -> Theme {
    let custom = CustomTheme::default();
    let mut built = themes::build_custom(def, glass_opacity, &custom);
    let brand = themes::brand_for(&built, def, &custom);
    brand.apply(&mut built);
    built
}

fn ratio(fg: Hsla, surface: Hsla) -> f32 {
    theme::contrast_ratio(theme::flatten(fg, surface), surface)
}

struct Row {
    name: &'static str,
    glass: bool,
    backdrop: &'static str,
    vibrancy_alpha: f32,
    content_opacity: f32,
    /// Effective coverage of the sidebar/content stacks over the
    /// backdrop (root layer + pane layer).
    sidebar_cover: f32,
    content_cover: f32,
    text: f32,
    muted: f32,
    faint: f32,
    dim: f32,
    accent: f32,
    danger: f32,
    warning: f32,
    success: f32,
    comment: f32,
    sidebar_text: f32,
    sidebar_muted: f32,
    sidebar_faint: f32,
    border: f32,
    dialog_text: f32,
    input_text: f32,
}

fn measure(def: &ThemeDef, glass_opacity: u8, backdrop_name: &'static str, backdrop: Hsla) -> Row {
    let t = installed(def, glass_opacity);
    let sidebar = theme::stack(backdrop, [t.window_bg(), t.sidebar_bg()]);
    let content = theme::stack(backdrop, [t.window_bg(), t.content_bg()]);
    // A dialog floats on the scrim over the content pane; an input
    // plate sits on the content pane.
    let dialog = theme::stack(content, [t.scrim(), t.surface_dialog]);
    let input = theme::stack(content, [t.input_bg]);
    let cover = |layers: [Hsla; 2]| 1.0 - (1.0 - layers[0].a) * (1.0 - layers[1].a);
    Row {
        name: def.name,
        glass: def.glass,
        backdrop: backdrop_name,
        vibrancy_alpha: t.vibrancy_alpha,
        content_opacity: t.content_opacity,
        sidebar_cover: cover([t.window_bg(), t.sidebar_bg()]),
        content_cover: cover([t.window_bg(), t.content_bg()]),
        text: ratio(t.text, content),
        muted: ratio(t.text_muted, content),
        faint: ratio(t.text_faint, content),
        dim: ratio(t.text_dim, content),
        accent: ratio(t.accent, content),
        danger: ratio(t.danger, content),
        warning: ratio(t.warning, content),
        success: ratio(t.success, content),
        comment: ratio(t.syntax.comment, content),
        sidebar_text: ratio(t.text, sidebar),
        sidebar_muted: ratio(t.text_muted, sidebar),
        sidebar_faint: ratio(t.text_faint, sidebar),
        border: ratio(t.border, content),
        dialog_text: ratio(t.text, dialog),
        input_text: ratio(t.text, input),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let csv = args.iter().any(|a| a == "--csv");
    let glass_opacity = args
        .windows(2)
        .find(|w| w[0] == "--glass")
        .and_then(|w| w[1].parse::<u8>().ok())
        .unwrap_or(65)
        .min(100);

    let backdrops: [(&'static str, Hsla); 5] = [
        ("white", gpui::hsla(0.0, 0.0, 1.0, 1.0)),
        ("black", gpui::hsla(0.0, 0.0, 0.0, 1.0)),
        (
            "mid",
            themes::parse_hex("#808080").unwrap_or(gpui::hsla(0.0, 0.0, 0.5, 1.0)),
        ),
        (
            "blue",
            themes::parse_hex("#2040c0").unwrap_or(gpui::hsla(0.62, 0.7, 0.44, 1.0)),
        ),
        (
            "yellow",
            themes::parse_hex("#e8c832").unwrap_or(gpui::hsla(0.13, 0.8, 0.56, 1.0)),
        ),
    ];

    let mut rows = Vec::new();
    for def in themes::all() {
        if def.glass {
            for (name, backdrop) in backdrops {
                rows.push(measure(def, glass_opacity, name, backdrop));
            }
        } else {
            // Opaque: the backdrop never reaches the paint.
            rows.push(measure(def, glass_opacity, "opaque", backdrops[1].1));
        }
    }

    if csv {
        println!(
            "theme,glass,backdrop,vibrancy_alpha,content_opacity,sidebar_cover,content_cover,\
             text,muted,faint,dim,accent,danger,warning,success,comment,\
             sidebar_text,sidebar_muted,sidebar_faint,border,dialog_text,input_text"
        );
        for r in &rows {
            println!(
                "{},{},{},{:.3},{:.3},{:.3},{:.3},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2}",
                r.name,
                r.glass,
                r.backdrop,
                r.vibrancy_alpha,
                r.content_opacity,
                r.sidebar_cover,
                r.content_cover,
                r.text,
                r.muted,
                r.faint,
                r.dim,
                r.accent,
                r.danger,
                r.warning,
                r.success,
                r.comment,
                r.sidebar_text,
                r.sidebar_muted,
                r.sidebar_faint,
                r.border,
                r.dialog_text,
                r.input_text
            );
        }
        return;
    }

    let families = {
        let mut names: Vec<&str> = themes::all().iter().map(|d| d.family).collect();
        names.sort_unstable();
        names.dedup();
        names.len()
    };
    println!(
        "{} theme defs across {} families, glass_opacity={} (slider), behind_window_blending={}",
        themes::all().len(),
        families,
        glass_opacity,
        theme::behind_window_blending()
    );

    // Worst rows per role, glass judged on its worst backdrop.
    let worst = |label: &str, pick: fn(&Row) -> f32, floor: f32| {
        let mut sorted: Vec<&Row> = rows.iter().collect();
        sorted.sort_by(|a, b| pick(a).total_cmp(&pick(b)));
        let failing = sorted.iter().filter(|r| pick(r) < floor).count();
        println!("\n{label} (floor {floor:.1}:1, {failing} rows under):");
        for r in sorted.iter().take(8) {
            println!("  {:6.2}  {} [{}]", pick(r), r.name, r.backdrop);
        }
    };
    worst("content text", |r| r.text, 4.5);
    worst("content muted", |r| r.muted, 4.5);
    worst("content faint", |r| r.faint, 3.0);
    worst("content accent (links)", |r| r.accent, 4.5);
    worst("content danger", |r| r.danger, 4.5);
    worst("content warning", |r| r.warning, 4.5);
    worst("content success", |r| r.success, 4.5);
    worst("syntax comment", |r| r.comment, 4.5);
    worst("sidebar text", |r| r.sidebar_text, 4.5);
    worst("sidebar muted", |r| r.sidebar_muted, 4.5);
    worst("sidebar faint", |r| r.sidebar_faint, 3.0);
    worst("dialog text", |r| r.dialog_text, 4.5);
    worst("input text", |r| r.input_text, 4.5);
    worst("border vs content", |r| r.border, 1.5);

    // The default family's numbers in full, as the reference row.
    println!("\nreference rows:");
    for r in rows
        .iter()
        .filter(|r| r.name.starts_with("MindVault Default"))
    {
        println!(
            "  {:22} {:7} vib_a={:.2} content_op={:.2} sidebar_cover={:.2} content_cover={:.2} \
             text={:.2} muted={:.2} faint={:.2} sidebar_muted={:.2} border={:.2}",
            r.name,
            r.backdrop,
            r.vibrancy_alpha,
            r.content_opacity,
            r.sidebar_cover,
            r.content_cover,
            r.text,
            r.muted,
            r.faint,
            r.sidebar_muted,
            r.border
        );
    }
}
