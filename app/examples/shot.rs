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

#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::print_stdout,
    clippy::print_stderr
)] // example binary: fail loudly if rendering fails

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
        Ok("dark" | "glass") => AppearanceMode::Dark,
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

    // SHOT_WIDTH/SHOT_HEIGHT (alias SHOT_W/SHOT_H): narrow-window
    // stress shots / small-window audits.
    let dim = |names: [&str; 2], fallback: f32| {
        names
            .iter()
            .find_map(|name| std::env::var(name).ok())
            .and_then(|v| v.parse::<f32>().ok())
            .unwrap_or(fallback)
    };
    let window = cx
        .open_window(
            size(
                px(dim(["SHOT_WIDTH", "SHOT_W"], 1920.0)),
                px(dim(["SHOT_HEIGHT", "SHOT_H"], 1120.0)),
            ),
            |_, cx| cx.new(NotesApp::new),
        )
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
        // Real sleep lets background threads (index build) land;
        // advancing the fake clock in frame steps lets timer-driven
        // UI (graph settle loop, animations) actually run — a plain
        // sleep leaves the headless clock parked at t=0.
        std::thread::sleep(std::time::Duration::from_millis(ms / 2));
        let mut elapsed = 0;
        while elapsed < ms {
            cx.advance_clock(std::time::Duration::from_millis(16));
            cx.run_until_parked();
            elapsed += 16;
        }
        cx.update_window(handle, |_, window, cx| {
            let _ = window.draw(cx);
        })
        .expect("drawing the settled frame");
    }

    // SHOT_HOVER=x,y: park the pointer there and let the tooltip delay
    // elapse, so the frame shows the hover tooltip (Wave 6 tooltip audit).
    if let Ok(hover) = std::env::var("SHOT_HOVER")
        && let Some((x, y)) = hover.split_once(',')
        && let (Ok(x), Ok(y)) = (x.parse::<f32>(), y.parse::<f32>())
    {
        cx.update_window(handle, |_, window, cx| {
            window.dispatch_event(
                gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                    position: gpui::point(px(x), px(y)),
                    pressed_button: None,
                    modifiers: gpui::Modifiers::default(),
                }),
                cx,
            );
        })
        .expect("dispatching hover");
        // The headless dispatcher runs on a fake clock: advance past
        // GPUI's 500ms tooltip show delay instead of sleeping.
        cx.advance_clock(std::time::Duration::from_millis(900));
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            let _ = window.draw(cx);
        })
        .expect("drawing the hover frame");
    }

    // SHOT_KEYS=tab,tab,enter: dispatch keystrokes before capture,
    // so keyboard-only states (focus rings, palette stepping, Esc
    // dismissal) photograph as a keyboard user would reach them.
    if let Ok(keys) = std::env::var("SHOT_KEYS") {
        for key in keys.split(',').filter(|key| !key.is_empty()) {
            let keystroke = gpui::Keystroke::parse(Box::leak(key.to_string().into_boxed_str()))
                .expect("SHOT_KEYS keystroke parses");
            cx.update_window(handle, |_, window, cx| {
                window.dispatch_event(
                    gpui::PlatformInput::KeyDown(gpui::KeyDownEvent {
                        keystroke: keystroke.clone(),
                        is_held: false,
                        prefer_character_input: false,
                        layout: None,
                    }),
                    cx,
                );
            })
            .expect("dispatching keystroke");
            cx.run_until_parked();
        }
        cx.update_window(handle, |_, window, cx| {
            let _ = window.draw(cx);
        })
        .expect("drawing the keys frame");
    }

    // SHOT_SCROLL=x,y,dy: dispatch wheel scrolls at (x, y) totalling
    // dy pixels (negative scrolls down the page, GPUI's convention),
    // in 100px steps, so below-the-fold content (the installed
    // plugin card in Settings) photographs.
    if let Ok(spec) = std::env::var("SHOT_SCROLL") {
        let parts: Vec<f32> = spec.split(',').filter_map(|p| p.parse().ok()).collect();
        if parts.len() == 3 {
            let (x, y, mut remaining) = (parts[0], parts[1], parts[2]);
            while remaining.abs() > 0.0 {
                let step = remaining.clamp(-100.0, 100.0);
                remaining -= step;
                cx.update_window(handle, |_, window, cx| {
                    window.dispatch_event(
                        gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                            position: gpui::point(px(x), px(y)),
                            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(step))),
                            modifiers: gpui::Modifiers::default(),
                            touch_phase: gpui::TouchPhase::Moved,
                            source: Default::default(),
                        }),
                        cx,
                    );
                })
                .expect("dispatching scroll");
                cx.run_until_parked();
            }
            cx.update_window(handle, |_, window, cx| {
                let _ = window.draw(cx);
            })
            .expect("drawing the scrolled frame");
        }
    }

    // SHOT_A11Y=1 (Wave 14): visual testing via ui::automation —
    // request the accessibility tree, draw, and write the control
    // snapshot + problems beside the PNG (`<stem>.a11y.json`).
    // SHOT_A11Y_STRICT=1 fails the run when problems exist, so CI
    // can gate on unnamed actionable controls. This is the CLI
    // route; the MCP server is a separate vault-only process with
    // no window to snapshot (see context/a11y-visual-testing.md).
    if std::env::var_os("SHOT_A11Y").is_some() {
        cx.update_window(handle, |_, window, _| {
            window.request_a11y_tree(true);
        })
        .expect("requesting a11y tree");
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            let _ = window.draw(cx);
        })
        .expect("drawing the a11y frame");
        let snapshot = cx
            .update_window(handle, |_, window, _| ui::automation::Snapshot::of(window))
            .expect("reading a11y snapshot");
        let problems = snapshot.problems();
        let mut report = snapshot.to_json();
        report["problems"] = problems
            .iter()
            .map(|problem| {
                serde_json::json!({
                    "kind": format!("{:?}", problem.kind),
                    "role": format!("{:?}", problem.control.role),
                    "name": problem.control.name,
                })
            })
            .collect::<Vec<_>>()
            .into();
        let a11y_path = path.with_extension("a11y.json");
        std::fs::write(
            &a11y_path,
            serde_json::to_string_pretty(&report).expect("serialising a11y report"),
        )
        .expect("writing a11y report");
        println!(
            "a11y: {} controls, {} problems -> {}",
            snapshot.controls.len(),
            problems.len(),
            a11y_path.display()
        );
        if std::env::var_os("SHOT_A11Y_STRICT").is_some() && !problems.is_empty() {
            panic!("SHOT_A11Y_STRICT: {} a11y problems", problems.len());
        }
    }

    let image = cx.capture_screenshot(handle).expect("capturing the frame");
    image.save(&path).expect("writing the PNG");
    println!("wrote {}", path.display());

    // SHOT_SECOND_WINDOW=1 (Wave 13 multi-window): mount a second
    // NotesApp window on the same vault and capture it beside the
    // first (`<stem>-window2.png`), proving two live windows share
    // one vault model instead of each reloading it.
    if std::env::var_os("SHOT_SECOND_WINDOW").is_some() {
        let second = cx
            .open_window(size(px(1200.0), px(800.0)), |_, cx| cx.new(NotesApp::new))
            .expect("opening the second headless window");
        cx.run_until_parked();
        let second_handle = second.into();
        cx.update_window(second_handle, |_, window, cx| {
            let _ = window.draw(cx);
        })
        .expect("drawing the second window");
        cx.run_until_parked();
        cx.update_window(second_handle, |_, window, cx| {
            let _ = window.draw(cx);
        })
        .expect("drawing the settled second window");
        let second_path = path.with_file_name(format!(
            "{}-window2.png",
            path.file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_else(|| "shot".into())
        ));
        let image = cx
            .capture_screenshot(second_handle)
            .expect("capturing the second window");
        image.save(&second_path).expect("writing the second PNG");
        println!("wrote {}", second_path.display());
    }

    // SHOT_SETTINGS_WINDOW=<tab> (Wave 15): the seed in app.rs
    // sets the own-window preference, so the render interception
    // opens the real settings window; capture it beside the main
    // frame (`<stem>-settings.png`), proving the modal body
    // fills its own window.
    if std::env::var_os("SHOT_SETTINGS_WINDOW").is_some() {
        cx.run_until_parked();
        let settings_handle = cx
            .update(|cx| {
                cx.windows()
                    .into_iter()
                    .find(|window| window.window_id() != handle.window_id())
            })
            .expect("settings window opened");
        cx.update_window(settings_handle, |_, window, cx| {
            let _ = window.draw(cx);
        })
        .expect("drawing the settings window");
        cx.run_until_parked();
        cx.update_window(settings_handle, |_, window, cx| {
            let _ = window.draw(cx);
        })
        .expect("drawing the settled settings window");
        let settings_path = path.with_file_name(format!(
            "{}-settings.png",
            path.file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_else(|| "shot".into())
        ));
        let image = cx
            .capture_screenshot(settings_handle)
            .expect("capturing the settings window");
        image
            .save(&settings_path)
            .expect("writing the settings PNG");
        println!("wrote {}", settings_path.display());
    }
}
