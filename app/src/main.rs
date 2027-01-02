//! MindVault — an Obsidian-shaped vault around the bezel markdown editor.
//!
//! The shell is the library's `NotesApp`: ribbon, file explorer, tabs, editor and
//! inspector. This file is only the window it lives in — fonts, the theme, the
//! app's chords, and a client-decorated window the app paints the frame of.

// GUI subsystem on Windows: no console window opens beside the
// app, and closing a terminal cannot take the app with it
// (MD, 2026-12-24). CLI (`mindvault`) and MCP (`mindvault-mcp`)
// are separate binaries and keep their consoles.
#![cfg_attr(windows, windows_subsystem = "windows")]

use gpui::{App, AppContext as _, Bounds, WindowBounds, WindowOptions, px, size};
use markdown_editor::app::NotesApp;
use theme::appearance;

fn md_highlight(
    language: &str,
    code: &str,
) -> Option<Vec<(std::ops::Range<usize>, theme::HighlightKind)>> {
    syntax::highlight(code, language)
}

/// `--help`/`--version` from a terminal still answer there:
/// a GUI-subsystem process has no console of its own, so attach
/// to the parent's before printing. Returns true when handled.
#[allow(clippy::print_stdout, reason = "--help/--version answer on stdout")]
fn cli_flag(args: &[String]) -> bool {
    let flag = args
        .iter()
        .find(|arg| matches!(arg.as_str(), "--help" | "-h" | "--version" | "-V"));
    let Some(flag) = flag else { return false };
    #[cfg(windows)]
    {
        // ATTACH_PARENT_PROCESS = -1. No windows-sys dep for one call.
        #[allow(unsafe_code, reason = "AttachConsole FFI, no safe wrapper in std")]
        unsafe extern "system" {
            fn AttachConsole(process_id: u32) -> i32;
        }
        // SAFETY: plain Win32 call; failure (no parent console,
        // e.g. double-clicked) just leaves output nowhere.
        #[allow(unsafe_code, reason = "AttachConsole FFI, no safe wrapper in std")]
        unsafe {
            AttachConsole(u32::MAX);
        }
    }
    if matches!(flag.as_str(), "--version" | "-V") {
        println!("MindVault {}", env!("CARGO_PKG_VERSION"));
    } else {
        println!(
            "MindVault {} — Obsidian-style markdown vault\n\n             Usage: markdown-editor [--safe-mode] [mindvault:// URI]\n\n             --safe-mode (or MINDVAULT_SAFE_MODE=1) starts with background\n             features gated off, for diagnosing startup crashes.\n\n             The command-line tool is `mindvault` (try `mindvault --help`);\n             the MCP server is `mindvault-mcp`.",
            env!("CARGO_PKG_VERSION")
        );
    }
    true
}

/// Stack for the GUI thread. The Windows main thread gets a 1 MiB
/// stack by default (vs 8 MiB on Linux) and GPUI view construction
/// recurses deep enough that a plain main-thread launch is a prime
/// suspect for the v0.0.10 crash seconds after start. 32 MiB is
/// virtual until touched, so the cost is address space, not RAM.
const GUI_STACK_BYTES: usize = 32 * 1024 * 1024;

#[allow(
    clippy::print_stderr,
    reason = "GUI-thread spawn failure before diagnostics are up"
)]
fn main() {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    if cli_flag(&args) {
        return;
    }
    // Run the whole GUI on a spawned thread with a large stack and
    // join it, so exit behaviour is unchanged: a normal return is
    // exit 0, a forwarded single-instance launch still just returns,
    // and a panic in the GUI thread is resumed on the main thread
    // (same panic hook, same non-zero exit) instead of being
    // swallowed by `join`. macOS/iOS are the exception: AppKit /
    // UIKit require the UI on the main thread, so they run inline
    // (their main-thread stack is not the 1 MiB Windows one).
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    run(args);
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    {
        let fallback_args = args.clone();
        match std::thread::Builder::new()
            .name("mindvault-gui".to_string())
            .stack_size(GUI_STACK_BYTES)
            .spawn(move || run(args))
        {
            Ok(handle) => {
                if let Err(payload) = handle.join() {
                    std::panic::resume_unwind(payload);
                }
            }
            Err(error) => {
                // Thread spawn failing must not mean no window:
                // fall back to running inline on the main thread.
                // Diagnostics are not up yet at this point in the
                // fallback path; `run` logs its own breadcrumbs.
                eprintln!("MindVault: GUI thread spawn failed ({error}); running on main thread");
                run(fallback_args);
            }
        }
    }
}

fn run(args: Vec<String>) {
    // Local log file + opt-in-gated panic hook, before anything can
    // fail. The persisted crash-report opt-in is applied when state
    // is restored (the hook reads it live); nothing is uploaded.
    markdown_editor::diagnostics::init(false);
    markdown_editor::diagnostics::breadcrumb(&format!(
        "diagnostics up on thread {:?} (safe_mode={})",
        std::thread::current().name().unwrap_or("<unnamed>"),
        markdown_editor::diagnostics::safe_mode()
    ));
    // mindvault:// URI handed over by the OS scheme handler
    // (Linux .desktop Exec %u; see docs/publish-uri.md). Stashed
    // until the app has a window to route it in.
    let pending_uri = markdown_editor::uri::uri_from_args(&args);
    // Single instance: when MindVault is already running, hand it
    // this launch's request (focus, or the URI) and exit instead
    // of opening a second copy. The update restart sets
    // MINDVAULT_RESTARTING so the new binary waits for the old
    // one to release the slot rather than forwarding to it.
    let mut _instance_guard = None;
    if let Some(config_dir) = markdown_editor::single_instance::default_config_dir() {
        if std::env::var_os("MINDVAULT_RESTARTING").is_some() {
            markdown_editor::single_instance::wait_until_free(
                &config_dir,
                std::time::Duration::from_secs(10),
            );
        }
        let request = match &pending_uri {
            Some(raw) => markdown_editor::single_instance::OpenRequest::Uri { uri: raw.clone() },
            None => markdown_editor::single_instance::OpenRequest::Focus,
        };
        match markdown_editor::single_instance::claim_or_forward(&config_dir, &request) {
            Ok(markdown_editor::single_instance::Claim::Forwarded) => {
                markdown_editor::diagnostics::breadcrumb(
                    "forwarded to the already-running instance; exiting",
                );
                return;
            }
            Ok(markdown_editor::single_instance::Claim::Primary(guard)) => {
                markdown_editor::diagnostics::breadcrumb("single-instance slot claimed");
                _instance_guard = Some(guard);
            }
            Err(message) => {
                // A duplicate window beats no window.
                markdown_editor::diagnostics::warn("single-instance claim", &message);
            }
        }
    }
    if let Some(raw) = pending_uri {
        markdown_editor::uri::set_pending_uri(raw);
    }
    markdown_editor::diagnostics::breadcrumb("entering gpui application run loop");
    gpui_platform::application().run(|cx: &mut App| {
        markdown_editor::diagnostics::breadcrumb("gpui run loop entered; initialising ui/editor");
        if let Err(err) = ui::init(appearance::AppearanceMode::System, cx) {
            // Font registration failure is non-fatal; UI may fall back
            // to system fonts, but it must not be silent.
            markdown_editor::diagnostics::warn("registering bundled fonts", &err);
        }
        editor::init(cx);
        syntax::grammars::install();
        markdown::AppExt::set_highlighter(cx, md_highlight, syntax::registry::names());
        NotesApp::init(cx);
        markdown_editor::diagnostics::breadcrumb(
            "ui/editor/NotesApp init done; opening main window",
        );

        // Default size, clamped to the display's visible area
        // with a small margin: on a 1366x768 / 1024x768 laptop
        // the window must open fully on-screen (caption buttons
        // reachable), not edge-to-edge or larger than the panel.
        // `Bounds::centered` already mins against visible bounds;
        // the margin keeps it a window, not a fullscreen slab.
        let desired = match cx.primary_display() {
            Some(display) => {
                let visible = display.visible_bounds().size;
                size(
                    px(1480.0_f32.min((f32::from(visible.width) - 32.0).max(640.0))),
                    px(980.0_f32.min((f32::from(visible.height) - 32.0).max(400.0))),
                )
            }
            None => size(
                px(theme::layout::LENGTH_1480),
                px(theme::layout::LENGTH_980),
            ),
        };
        let bounds = Bounds::centered(None, desired, cx);
        // Window frame style (Settings → Appearance → Platform,
        // Wave 15): MindVault's own chrome by default — Linux is
        // where it pays, since a compositor with no
        // `xdg-decoration` hands back `Client` whatever was asked
        // for — or the OS-native frame. GPUI takes the choice at
        // creation only, so read the persisted preference before
        // the app exists; `ui::window::frame` reads back what was
        // granted.
        let frame = markdown_editor::settings_window::frame_options(
            markdown_editor::settings_window::persisted_frame_style(),
            "MindVault",
        );
        let client_frame = frame.client_frame;
        let window_handle = cx.open_window(
            WindowOptions {
                // Wayland app_id / X11 WM_CLASS: must match
                // mindvault.desktop's StartupWMClass or GNOME/KDE
                // cannot tie this window to its launcher icon
                // (no running dot, separate anonymous dock entry).
                app_id: Some(markdown_editor::uri::APP_ID.to_string()),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                // Below this the responsive layout (sidebars shrink,
                // then auto-hide; ribbon scrolls) has nothing left
                // to give: ribbon + a usable editor column.
                window_min_size: Some(size(
                    px(theme::layout::LENGTH_640),
                    px(theme::layout::LENGTH_400),
                )),
                window_decorations: frame.window_decorations,
                // MindVault frame: no strip of its own, the app
                // paints the titlebar and caption buttons. Native
                // frame: the OS titlebar, titled.
                titlebar: frame.titlebar,
                // Under a client frame the window surface has to be
                // transparent: the shadow band and the rounded corners are
                // inside it, and an opaque surface is filled corner to corner.
                window_background: markdown_editor::settings_window::window_background(
                    client_frame,
                    cx,
                ),
                ..Default::default()
            },
            move |window, cx| {
                appearance::observe_window(window, cx).detach();
                window.request_a11y_tree(true);
                let view = cx.new(NotesApp::new);
                // NotesApp installs its theme during construction; sync the
                // window background so glass/vibrancy themes take effect on
                // platforms that don't force a transparent client frame.
                markdown_editor::settings_window::sync_window_background(window, client_frame, cx);
                view
            },
        );
        // open_window resolves asynchronously to the window handle.
        cx.spawn(async move |cx| {
            let handle = match window_handle.await {
                Ok(handle) => {
                    markdown_editor::diagnostics::breadcrumb("main window opened");
                    handle
                }
                Err(error) => {
                    markdown_editor::diagnostics::warn("opening the main window", &error);
                    return;
                }
            };
            // Poll for requests forwarded by later launches /
            // `mindvault open`: activate + route them here.
            // 200ms keeps the handoff feeling instant without
            // waking the app meaningfully when idle.
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(200))
                    .await;
                let requests = markdown_editor::single_instance::take_requests();
                if requests.is_empty() {
                    continue;
                }
                let alive = handle
                    .update(cx, |app, window, cx| {
                        for request in requests {
                            app.handle_open_request(request, window, cx);
                        }
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        })
        .detach();
        cx.activate(true);
        markdown_editor::diagnostics::breadcrumb("window open requested; app activated");
    });
    markdown_editor::diagnostics::breadcrumb("gpui run loop exited");
}
