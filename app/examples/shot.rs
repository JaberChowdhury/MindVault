//! Renders the shell offscreen to a PNG — the app's own screenshot, taken
//! without a compositor.
//!
//! ```ignore
//! cargo run -p markdown-editor --example shot -- /tmp/notes.png
//! ```
//!
//! It mounts the real `NotesApp` in a headless window the size the app opens
//! at, draws one frame, and writes what the window would present. Nothing here
//! is shipped with the binary.

#![allow(clippy::expect_used, clippy::print_stdout, clippy::print_stderr)] // example binary: fail loudly if rendering fails

use std::{path::PathBuf, sync::Arc};

use gpui::{AppContext as _, HeadlessAppContext, px, size};
use markdown_editor::app::NotesApp;
use theme::appearance::AppearanceMode;

fn main() {
    let path = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp/notes.png"));

    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::current_text_system(),
        Arc::new(()),
        || gpui_platform::current_headless_renderer(),
    );

    let mode = match std::env::var("SHOT_APPEARANCE").as_deref() {
        Ok("dark") => AppearanceMode::Dark,
        Ok("light") => AppearanceMode::Light,
        _ => AppearanceMode::System,
    };

    cx.update(|cx| {
        if let Err(err) = ui::init(mode, cx) {
            eprintln!("FONT REGISTRATION FAILED: {err:?}");
        }
        editor::init(cx);
        NotesApp::init(cx);
    });

    // SHOT_WIDTH/SHOT_HEIGHT: narrow-window stress shots.
    let width = std::env::var("SHOT_WIDTH")
        .ok()
        .and_then(|v| v.parse::<f32>().ok())
        .unwrap_or(1920.0);
    let height = std::env::var("SHOT_HEIGHT")
        .ok()
        .and_then(|v| v.parse::<f32>().ok())
        .unwrap_or(1120.0);
    let window = cx
        .open_window(size(px(width), px(height)), |_, cx| cx.new(NotesApp::new))
        .expect("opening the headless window");

    cx.run_until_parked();

    let handle = window.into();
    cx.update_window(handle, |_, window, cx| {
        let _ = window.draw(cx);
    })
    .expect("drawing a frame");

    // SHOT_SETTLE_MS=700: let time-based UI (the stats meter's tick,
    // the vault index build) land, then draw the settled frame.
    if let Ok(ms) = std::env::var("SHOT_SETTLE_MS")
        && let Ok(ms) = ms.parse::<u64>()
    {
        std::thread::sleep(std::time::Duration::from_millis(ms));
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            let _ = window.draw(cx);
        })
        .expect("drawing the settled frame");
    }

    let image = cx.capture_screenshot(handle).expect("capturing the frame");
    image.save(&path).expect("writing the PNG");
    println!("wrote {}", path.display());
}
