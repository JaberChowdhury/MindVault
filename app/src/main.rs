//! MindVault — an Obsidian-shaped vault around the bezel markdown editor.
//!
//! The shell is the library's `NotesApp`: ribbon, file explorer, tabs, editor and
//! inspector. This file is only the window it lives in — fonts, the theme, the
//! app's chords, and a client-decorated window the app paints the frame of.

use gpui::{
    App, AppContext as _, Bounds, TaskExt as _, TitlebarOptions, WindowBackgroundAppearance,
    WindowBounds, WindowDecorations, WindowOptions, point, px, size,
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
    if let Some(raw) = markdown_editor::uri::uri_from_args(&args) {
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
        cx.open_window(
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
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
