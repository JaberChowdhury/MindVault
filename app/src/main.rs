//! MindVault — an Obsidian-shaped vault around the bezel markdown editor.
//!
//! The shell is the library's `NotesApp`: ribbon, file explorer, tabs, editor and
//! inspector. This file is only the window it lives in — fonts, the theme, the
//! app's chords, and a client-decorated window the app paints the frame of.

use gpui::{
    App, AppContext as _, Bounds, TitlebarOptions, WindowBackgroundAppearance, WindowBounds,
    WindowDecorations, WindowOptions, point, px, size,
};
use markdown_editor::app::NotesApp;
use theme::{Theme, appearance};

fn md_highlight(
    language: &str,
    code: &str,
) -> Option<Vec<(std::ops::Range<usize>, theme::HighlightKind)>> {
    syntax::highlight(code, language)
}

fn main() {
    // Local log file + opt-in-gated panic hook, before anything can
    // fail. The persisted crash-report opt-in is applied when state
    // is restored (the hook reads it live); nothing is uploaded.
    markdown_editor::diagnostics::init(false);
    // mindvault:// URI handed over by the OS scheme handler
    // (Linux .desktop Exec %u; see docs/publish-uri.md). Stashed
    // until the app has a window to route it in.
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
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
            Ok(markdown_editor::single_instance::Claim::Forwarded) => return,
            Ok(markdown_editor::single_instance::Claim::Primary(guard)) => {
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
    gpui_platform::application().run(|cx: &mut App| {
        if let Err(err) = ui::init(appearance::AppearanceMode::System, cx) {
            // Font registration failure is non-fatal; UI may fall back
            // to system fonts, but it must not be silent.
            markdown_editor::diagnostics::warn("registering bundled fonts", &err);
        }
        editor::init(cx);
        syntax::grammars::install();
        markdown::AppExt::set_highlighter(cx, md_highlight, syntax::registry::names());
        NotesApp::init(cx);

        let bounds = Bounds::centered(None, size(px(1480.0), px(980.0)), cx);
        // Asking for the frame is the app's call. Linux is where it pays: a
        // compositor with no `xdg-decoration` hands back `Client` whatever was
        // asked for, so the app may as well own its own chrome on all of them.
        // `ui::window::frame` reads back what was granted.
        let client_frame = cfg!(any(target_os = "linux", target_os = "freebsd"));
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
                window_min_size: Some(size(px(720.0), px(480.0))),
                window_decorations: client_frame.then_some(WindowDecorations::Client),
                // No strip of its own: the app paints the titlebar and its own
                // caption buttons, so the platform must not draw a second.
                titlebar: Some(TitlebarOptions {
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(9.0), px(9.0))),
                    ..Default::default()
                }),
                // Under a client frame the window surface has to be
                // transparent: the shadow band and the rounded corners are
                // inside it, and an opaque surface is filled corner to corner.
                window_background: match client_frame {
                    true => WindowBackgroundAppearance::Transparent,
                    false => Theme::of(cx).window_background_appearance(),
                },
                ..Default::default()
            },
            move |window, cx| {
                appearance::observe_window(window, cx).detach();
                window.request_a11y_tree(true);
                let view = cx.new(NotesApp::new);
                // NotesApp installs its theme during construction; sync the
                // window background so glass/vibrancy themes take effect on
                // platforms that don't force a transparent client frame.
                let theme = Theme::of(cx);
                let appearance = match (theme.window_background_appearance(), client_frame) {
                    (WindowBackgroundAppearance::Opaque, true) => {
                        WindowBackgroundAppearance::Transparent
                    }
                    (appearance, _) => appearance,
                };
                window.set_background_appearance(appearance);
                window.set_background_blur(theme.window_blur.into());
                view
            },
        );
        // open_window resolves asynchronously to the window handle.
        cx.spawn(async move |cx| {
            let handle = match window_handle.await {
                Ok(handle) => handle,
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
    });
}
