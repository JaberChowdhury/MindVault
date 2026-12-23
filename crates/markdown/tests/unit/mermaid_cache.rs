use crate::fence::mermaid::{CACHED, Cache};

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
