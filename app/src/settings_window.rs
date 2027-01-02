//! Settings in its own window + the window frame style option
//! (Wave 15, the last roadmap item: custom icon and native menus
//! landed in Wave 14).
//!
//! The settings window is a second GPUI window whose root view
//! renders the *same* `NotesApp` entity the main window does, so
//! every settings control keeps working on the live app — there
//! is no second copy of the settings state to sync. The body is
//! `settings::render_window`, the modal shell filling the window
//! instead of floating over a scrim.
//!
//! One settings window per app window: a process-wide registry
//! maps the `NotesApp` entity to its settings window handle, so
//! opening Settings again focuses the window instead of stacking
//! a second one. Closing the window (X, Esc, or the OS frame)
//! clears `settings.open`/`in_own_window` on the app.
//!
//! Frame style: GPUI takes decorations at window creation only
//! (there is no runtime setter in bezel-gpui 0.4.1), so
//! [`frame_options`] is consulted by every window the app opens
//! — main (`main.rs`, reading the persisted preference before
//! the app exists), extra vault windows, and this one — and a
//! change applies to new windows and after a restart, which the
//! settings row says out loud.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use gpui::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, EntityId, Render,
    TitlebarOptions, Window, WindowBackgroundAppearance, WindowBounds, WindowDecorations,
    WindowOptions, point, prelude::*, px, size,
};
use theme::Theme;

use crate::app::NotesApp;
use crate::settings::{Choice as _, WindowFrameStyle};

/// The pieces of `WindowOptions` the frame style decides.
pub struct FrameOptions {
    pub window_decorations: Option<WindowDecorations>,
    pub titlebar: Option<TitlebarOptions>,
    /// True when the app paints the frame itself (client
    /// decorations on Linux/FreeBSD): the surface must stay
    /// transparent for the rounded corners/shadow band, and the
    /// app-painted caption buttons stay.
    pub client_frame: bool,
}

/// Map the frame-style preference to window-creation options.
///
/// - MindVault frame (default, the pre-Wave-15 behaviour):
///   client decorations on Linux/FreeBSD, transparent titlebar
///   everywhere, app-painted captions.
/// - Native frame: server decorations and a real OS titlebar
///   with the window title; the app hides its own caption
///   buttons where the OS granted server decorations (see
///   `app/paint.rs`). A compositor with no `xdg-decoration`
///   (GNOME Wayland) hands back client decorations whatever was
///   asked for, and `ui::window::frame` paints the frame then —
///   the settings row says so.
pub fn frame_options(style: WindowFrameStyle, title: &str) -> FrameOptions {
    let linux_like = cfg!(any(target_os = "linux", target_os = "freebsd"));
    match style {
        WindowFrameStyle::MindVault => FrameOptions {
            window_decorations: linux_like.then_some(WindowDecorations::Client),
            titlebar: Some(TitlebarOptions {
                appears_transparent: true,
                traffic_light_position: Some(point(
                    px(theme::layout::LENGTH_9),
                    px(theme::layout::LENGTH_9),
                )),
                ..Default::default()
            }),
            client_frame: linux_like,
        },
        WindowFrameStyle::Native => FrameOptions {
            window_decorations: linux_like.then_some(WindowDecorations::Server),
            titlebar: Some(TitlebarOptions {
                title: Some(title.to_string().into()),
                appears_transparent: false,
                traffic_light_position: None,
            }),
            client_frame: false,
        },
    }
}

/// Whether the app should paint its own caption buttons in a
/// window with these granted decorations under this preference.
/// Native frame + server decorations: the OS buttons are there,
/// painting ours too would duplicate them. Every other
/// combination keeps the historical behaviour (including a
/// compositor that refused server decorations).
pub fn paint_app_captions(style: WindowFrameStyle, granted: gpui::Decorations) -> bool {
    !matches!(
        (style, granted),
        (WindowFrameStyle::Native, gpui::Decorations::Server)
    )
}

/// The persisted frame style, for `main.rs` before any
/// `NotesApp` exists to ask. Reads the global state file the
/// same way restore does; a missing/corrupt file is the default.
pub fn persisted_frame_style() -> WindowFrameStyle {
    WindowFrameStyle::from_id(&crate::vault_config::load_global().window_frame)
}

/// Window background for a frame: transparent under a client
/// frame (corners/shadow live inside the surface), else the
/// theme's own appearance (glass/vibrancy included).
pub fn window_background(client_frame: bool, cx: &App) -> WindowBackgroundAppearance {
    match client_frame {
        true => WindowBackgroundAppearance::Transparent,
        false => Theme::of(cx).window_background_appearance(),
    }
}

/// Sync a freshly opened window's background/blur with the
/// theme, keeping a client frame transparent. Shared by the
/// main, extra-vault and settings windows.
pub fn sync_window_background(window: &mut Window, client_frame: bool, cx: &App) {
    let theme = Theme::of(cx);
    let appearance = match (theme.window_background_appearance(), client_frame) {
        (WindowBackgroundAppearance::Opaque, true) => WindowBackgroundAppearance::Transparent,
        (appearance, _) => appearance,
    };
    window.set_background_appearance(appearance);
    window.set_background_blur(theme.window_blur.into());
}

fn registry() -> &'static Mutex<HashMap<EntityId, AnyWindowHandle>> {
    static REGISTRY: OnceLock<Mutex<HashMap<EntityId, AnyWindowHandle>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Open (or focus) the settings window for `app`. The caller has
/// already set `settings.open`/`in_own_window`; this only owns
/// the window itself.
pub fn open(app: Entity<NotesApp>, cx: &mut App) {
    let entity_id = app.entity_id();
    if let Some(handle) = registry()
        .lock()
        .ok()
        .and_then(|map| map.get(&entity_id).copied())
    {
        // Already up: bring it forward instead of stacking one.
        // A stale handle (window gone, release not yet run) falls
        // through to opening a fresh window.
        if handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
        {
            return;
        }
        if let Ok(mut map) = registry().lock() {
            map.remove(&entity_id);
        }
    }
    let style = app.read(cx).settings().window_frame;
    let frame = frame_options(style, "Settings");
    let client_frame = frame.client_frame;
    // Same 1080x760 as the settings modal card (HIG pass).
    let bounds = Bounds::centered(
        None,
        size(
            px(theme::layout::LENGTH_1080),
            px(theme::layout::LENGTH_760),
        ),
        cx,
    );
    cx.open_window(
        WindowOptions {
            // Same launcher identity as the main window so the
            // settings window groups under the MindVault dock
            // icon (see `uri::APP_ID`).
            app_id: Some(crate::uri::APP_ID.to_string()),
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            // Below this the nav is an icon rail and the content
            // still has a usable measure (see settings render).
            window_min_size: Some(size(
                px(theme::layout::LENGTH_560),
                px(theme::layout::LENGTH_420),
            )),
            window_decorations: frame.window_decorations,
            titlebar: frame.titlebar,
            window_background: window_background(client_frame, cx),
            ..Default::default()
        },
        move |window, cx| {
            theme::appearance::observe_window(window, cx).detach();
            window.request_a11y_tree(true);
            window.set_window_title("Settings");
            sync_window_background(window, client_frame, cx);
            cx.new(|cx| SettingsWindow::new(app, cx))
        },
    )
    .detach_and_log_err(cx);
}

/// Close `app`'s settings window if it is up. Returns whether a
/// window was found; the view's release hook clears the app's
/// flags either way.
pub fn close(entity_id: EntityId, cx: &mut App) -> bool {
    let handle = registry()
        .lock()
        .ok()
        .and_then(|mut map| map.remove(&entity_id));
    match handle {
        Some(handle) => handle
            .update(cx, |_, window, _| window.remove_window())
            .is_ok(),
        None => false,
    }
}

/// Root view of the settings window: renders the shared
/// `NotesApp` entity's settings body and owns the window-level
/// keys (Esc, Tab trap) the modal got from the main window's
/// root handlers.
pub struct SettingsWindow {
    app: Entity<NotesApp>,
    drag: ui::titlebar::DragState,
    registered: bool,
    focus_next: bool,
}

impl SettingsWindow {
    fn new(app: Entity<NotesApp>, cx: &mut Context<Self>) -> Self {
        // However the window dies — close button, Esc, OS frame,
        // app quit — the app must not keep believing settings is
        // up in a window (it would suppress the modal forever).
        let weak = app.downgrade();
        let entity_id = app.entity_id();
        cx.on_release(move |_, cx| {
            if let Ok(mut map) = registry().lock() {
                map.remove(&entity_id);
            }
            weak.update(cx, |app, cx| {
                if app.settings().in_own_window {
                    app.settings_mut().in_own_window = false;
                    app.settings_mut().open = false;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        // Settings changes notify the NotesApp entity, not this
        // view; repaint when it does.
        cx.observe(&app, |_, _, cx| cx.notify()).detach();
        Self {
            app,
            drag: ui::titlebar::DragState::default(),
            registered: false,
            focus_next: true,
        }
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.registered {
            self.registered = true;
            if let Ok(mut map) = registry().lock() {
                map.insert(self.app.entity_id(), window.window_handle());
            }
        }
        if std::mem::take(&mut self.focus_next) {
            // Land the keyboard on the nav, like the modal does.
            let app = self.app.clone();
            app.update(cx, |app, cx| {
                let key = format!("settings-nav-{}", app.settings().tab.name());
                let handle = app.key_focus_handle(&key, cx);
                window.focus(&handle, cx);
            });
        }
        let theme = Theme::of(cx).clone();
        let drag = self.drag.clone();
        let body = self.app.update(cx, |app, cx| {
            crate::settings::render_window(app, &theme, window, cx, &drag)
        });
        let app = self.app.clone();
        let root = gpui::div()
            .relative()
            .size_full()
            .text_color(theme.text)
            .on_action({
                let app = app.clone();
                move |_: &crate::app::CloseSettings, _, cx| {
                    app.update(cx, |app, cx| app.close_settings(cx));
                }
            })
            .on_action({
                let app = app.clone();
                move |_: &crate::app::ModalFocusNext, window, cx| {
                    app.update(cx, |app, cx| app.settings_focus_step(1, window, cx));
                }
            })
            .on_action(move |_: &crate::app::ModalFocusPrev, window, cx| {
                app.update(cx, |app, cx| app.settings_focus_step(-1, window, cx));
            })
            .child(body);
        ui::focus::traversal(ui::window::frame(root, window, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_style_ids_round_trip_and_default_is_mindvault() {
        assert_eq!(WindowFrameStyle::default(), WindowFrameStyle::MindVault);
        assert_eq!(
            WindowFrameStyle::from_id("native"),
            WindowFrameStyle::Native
        );
        assert_eq!(
            WindowFrameStyle::from_id("mindvault"),
            WindowFrameStyle::MindVault
        );
        assert_eq!(
            WindowFrameStyle::from_id("bogus"),
            WindowFrameStyle::MindVault
        );
    }

    #[test]
    fn native_frame_asks_for_server_decorations_and_a_titled_titlebar() {
        let frame = frame_options(WindowFrameStyle::Native, "Settings");
        assert!(!frame.client_frame);
        if cfg!(any(target_os = "linux", target_os = "freebsd")) {
            assert_eq!(frame.window_decorations, Some(WindowDecorations::Server));
        }
        let titlebar = frame.titlebar.expect("native frame has a titlebar");
        assert!(!titlebar.appears_transparent);
        assert_eq!(titlebar.title.as_deref(), Some("Settings"));
    }

    #[test]
    fn mindvault_frame_keeps_the_transparent_app_titlebar() {
        let frame = frame_options(WindowFrameStyle::MindVault, "MindVault");
        let titlebar = frame.titlebar.expect("app frame has a titlebar");
        assert!(titlebar.appears_transparent);
        if cfg!(any(target_os = "linux", target_os = "freebsd")) {
            assert!(frame.client_frame);
            assert_eq!(frame.window_decorations, Some(WindowDecorations::Client));
        }
    }

    #[test]
    fn app_captions_only_stand_down_for_a_granted_native_frame() {
        use gpui::{Decorations, Tiling};
        assert!(!paint_app_captions(
            WindowFrameStyle::Native,
            Decorations::Server
        ));
        // Compositor refused server decorations: app captions stay.
        assert!(paint_app_captions(
            WindowFrameStyle::Native,
            Decorations::Client {
                tiling: Tiling::default()
            }
        ));
        assert!(paint_app_captions(
            WindowFrameStyle::MindVault,
            Decorations::Server
        ));
    }
}
