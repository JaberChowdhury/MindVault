use crate::fence::mermaid::{CACHED, Cache, MAX_RASTER_PIXELS, MAX_RASTER_SIDE, raster_scale};

#[test]
fn completion_evicts_the_least_recently_used_drawing() {
    let mut cache = Cache::default();
    let limit = CACHED as u64;
    for key in 0..limit {
        cache.finish(key, Err("drawing".into()));
    }
    assert!(cache.get(0).is_some());
    cache.finish(limit, Err("new drawing".into()));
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
        cache.finish(key, Err("drawing".into()));
        assert!(cache.pending.contains_key(&0));
        assert!(cache.completed.len() <= CACHED);
    }
    cache.finish(0, Err("last drawing".into()));
    assert!(cache.pending.is_empty());
    assert!(cache.get(0).is_some());
    assert_eq!(cache.completed.len(), CACHED);
}

#[test]
fn raster_scale_supersamples_quantizes_and_caps() {
    // 100% display: 1.5x supersample, quarter-step quantized.
    assert_eq!(raster_scale(1.0, (600.0, 400.0)), 1.5);
    assert_eq!(raster_scale(1.1, (600.0, 400.0)), 1.75);
    // 500% document zoom on a typical diagram: crisp, uncapped.
    assert_eq!(raster_scale(5.0, (600.0, 400.0)), 7.5);
    // Huge diagram at 500%: side and area caps hold.
    let scale = raster_scale(5.0, (4000.0, 3000.0));
    assert!(4000.0 * scale <= MAX_RASTER_SIDE + 1.0, "{scale}");
    assert!(
        4000.0 * 3000.0 * scale * scale <= MAX_RASTER_PIXELS * 1.01,
        "{scale}"
    );
    // Degenerate inputs never produce a zero/NaN raster.
    assert_eq!(raster_scale(f32::NAN, (600.0, 400.0)), 1.0);
    assert!(raster_scale(0.0, (600.0, 400.0)) > 0.0);
}
