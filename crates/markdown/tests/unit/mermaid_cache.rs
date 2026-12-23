use crate::fence::mermaid::{
    CACHED, Cache, MAX_RASTER_PIXELS, MAX_RASTER_SIDE, raster_scale,
};

#[test]
fn completion_evicts_the_least_recently_used_drawing() {
    let mut cache = Cache::default();
    let limit = CACHED as u64;
    for key in 0..limit {
        cache.finish(key, Err("drawing".into()), 0);
    }
    assert!(cache.get(0).is_some());
    cache.finish(limit, Err("new drawing".into()), 0);
    assert!(cache.get(0).is_some());
    assert!(cache.get(1).is_none());
    assert!(cache.get(limit).is_some());
    assert_eq!(cache.completed.len(), CACHED);
}

#[test]
fn out_of_order_completions_leave_pending_keys_and_bound_completed_drawings() {
    let mut cache = Cache::default();
    let count = (CACHED * 2) as u64;
    for key in 0..count {
        cache.pending.entry(key).or_default();
    }
    for key in (1..count).rev() {
        cache.finish(key, Err("drawing".into()), 0);
        assert!(cache.pending.contains_key(&0));
        assert!(cache.completed.len() <= CACHED);
    }
    cache.finish(0, Err("last drawing".into()), 0);
    assert!(cache.pending.is_empty());
    assert!(cache.get(0).is_some());
    assert_eq!(cache.completed.len(), CACHED);
}

#[test]
fn opening_scale_fills_width_readably_and_never_caps_height() {
    use super::{MAX_DEFAULT, MIN_READABLE, fit};
    // Small diagram scales up to fill the width.
    assert_eq!(fit((200.0, 100.0), 600.0), MAX_DEFAULT);
    assert_eq!(fit((400.0, 900.0), 600.0), 1.5);
    // Wide diagram scales down, but not below the readable floor.
    assert_eq!(fit((1200.0, 300.0), 600.0), 0.5_f32.max(MIN_READABLE));
    // Height is irrelevant: a tall diagram keeps its width scale, and the
    // box stands natural.1 * scale tall (full height, never clipped).
    assert_eq!(fit((600.0, 4000.0), 600.0), 1.0);
}

#[test]
fn pan_is_clamped_to_the_diagram_edges() {
    use super::clamp_pan;
    use gpui::{Point, Size, px};
    let frame = Size {
        width: px(600.0),
        height: px(400.0),
    };
    // Fits: no pan.
    let p = clamp_pan(
        Point {
            x: px(50.0),
            y: px(-50.0),
        },
        (300.0, 200.0),
        frame,
    );
    assert_eq!((f32::from(p.x), f32::from(p.y)), (0.0, 0.0));
    // Larger: pan stops at the far edges.
    let p = clamp_pan(
        Point {
            x: px(-9999.0),
            y: px(30.0),
        },
        (1200.0, 900.0),
        frame,
    );
    assert_eq!((f32::from(p.x), f32::from(p.y)), (-600.0, 0.0));
}

#[test]
fn raster_scale_supersamples_quantizes_and_caps() {
    let natural = (400.0, 760.0);
    // 100% on a 1x display: 2x supersample.
    assert_eq!(raster_scale(1.0, 1.0, natural), 2.0);
    // App zoom 169% at 100% viewer zoom still supersamples past device px.
    assert!(raster_scale(1.69, 1.0, natural) >= 1.69 * 2.0);
    // 300% viewer zoom on a 2x display: raster >= displayed device pixels.
    assert!(raster_scale(3.0, 2.0, natural) >= 3.0 * 2.0);
    // Quantized to half-steps: nearby zooms share a bucket (no re-raster
    // per scroll tick), and the bucket never undershoots the need.
    assert_eq!(
        raster_scale(1.01, 1.0, natural),
        raster_scale(1.1, 1.0, natural)
    );
    // Raster bounded by total pixels (16M) and longest side (8192).
    let capped = raster_scale(6.0, 2.0, (2000.0, 2000.0));
    assert!(
        (2000.0 * capped).powi(2) <= 16_777_216.0 * 1.01,
        "capped scale {capped}"
    );
    assert!(2000.0 * capped <= MAX_RASTER_SIDE);
    // 500% document zoom on a typical diagram: full 2x supersample,
    // uncapped and crisp.
    assert_eq!(raster_scale(5.0, 1.0, (400.0, 300.0)), 10.0);
    // Huge diagram at 500%: side and area caps hold.
    let scale = raster_scale(5.0, 1.0, (4000.0, 3000.0));
    assert!(4000.0 * scale <= MAX_RASTER_SIDE + 1.0, "{scale}");
    assert!(
        4000.0 * 3000.0 * scale * scale <= MAX_RASTER_PIXELS * 1.01,
        "{scale}"
    );
    // Degenerate inputs never produce a zero/NaN raster.
    assert!(raster_scale(f32::NAN, 1.0, (600.0, 400.0)).is_finite());
    assert!(raster_scale(0.0, 1.0, (600.0, 400.0)) > 0.0);
}

#[test]
fn background_modes_round_trip_and_palettes_contrast() {
    use crate::fence::mermaid::{DiagramBackground, contrast, palette};
    for mode in DiagramBackground::ALL {
        assert_eq!(DiagramBackground::from_str(mode.as_str()), mode);
    }
    assert_eq!(
        DiagramBackground::from_str("bogus"),
        DiagramBackground::Theme
    );
    let theme = theme::Theme::default();
    for mode in [DiagramBackground::White, DiagramBackground::Dark] {
        let colors = palette(&theme, mode);
        // Message labels (muted) and body text (fg) must read on the backdrop.
        assert!(contrast(colors.fg, colors.bg) >= 7.0, "{mode:?} fg");
        assert!(contrast(colors.muted, colors.bg) >= 4.5, "{mode:?} muted");
        assert!(contrast(colors.line, colors.bg) >= 3.0, "{mode:?} line");
    }
    // Transparent keeps the theme palette with a clear backdrop.
    let clear = palette(&theme, DiagramBackground::Transparent);
    assert_eq!(clear.bg[3], 0);
    assert_eq!(clear.fg, palette(&theme, DiagramBackground::Theme).fg);
}
