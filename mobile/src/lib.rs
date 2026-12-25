//! MindVault mobile: an isolated crate (own workspace, own lockfile) so the
//! desktop app — Bezel gpui 0.4.1 — is never migrated or perturbed. This
//! crate pins official gpui 0.3.0 + gpui-mobile (Android/iOS Platform
//! implementations) and reuses only the desktop's pure markdown document
//! model (`crates/markdown`, `default-features = false`).

pub mod app;
pub mod layout;
pub mod markdown_view;
pub mod sync;
pub mod text_buffer;
pub mod vault;

use gpui::AppContext as _;
use std::path::PathBuf;

/// App-private vault directory: gpui-mobile `path_provider` documents dir
/// on device, a temp dir on the host (tests / `cargo check`).
pub fn vault_dir() -> PathBuf {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        if let Ok(docs) = gpui_mobile::packages::path_provider::documents_directory() {
            return docs.join("MindVault");
        }
    }
    std::env::temp_dir().join("mindvault-mobile-vault")
}

#[cfg_attr(not(any(target_os = "android", target_os = "ios")), allow(dead_code))]
fn open_app(cx: &mut gpui::App) {
    let vault = match vault::Vault::open(vault_dir()) {
        Ok(vault) => vault,
        Err(err) => {
            log::error!("vault open failed: {err}");
            // Fall back to a temp vault rather than a dead app.
            vault::Vault::open(std::env::temp_dir().join("mindvault-mobile-fallback"))
                .expect("fallback vault")
        }
    };
    let opened = cx.open_window(gpui::WindowOptions::default(), |_window, cx| {
        cx.new(|_cx| app::MindVaultApp::new(vault))
    });
    cx.spawn(async move |_cx| {
        if let Err(err) = opened.await {
            log::error!("open_window failed: {err:#}");
        }
    })
    .detach();
    cx.activate(true);
}

// ── Android ──────────────────────────────────────────────────────────────────
// android-activity calls `android_main` on a native thread; gpui-mobile's
// Platform::run blocks driving the event loop, and the run callback fires
// once the native surface exists (same shape as the gpui-mobile example).

#[cfg(target_os = "android")]
#[no_mangle]
fn android_main(android_app: android_activity::AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag("mindvault-mobile"),
    );
    gpui_mobile::android::jni::install_panic_hook();
    let _platform = gpui_mobile::android::jni::init_platform(&android_app);
    let Some(shared) = gpui_mobile::android::jni::shared_platform() else {
        log::error!("shared_platform() returned None — aborting");
        return;
    };
    gpui::Application::with_platform(shared.into_rc()).run(|cx: &mut gpui::App| {
        open_app(cx);
    });
}

// ── iOS ──────────────────────────────────────────────────────────────────────
// The Swift host calls gpui_ios_register_app() before gpui_ios_run_demo();
// registration hands gpui-mobile the callback that opens our window.

#[cfg(target_os = "ios")]
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_register_app() {
    std::panic::set_hook(Box::new(|info| {
        eprintln!("MindVault panic: {info}");
    }));
    gpui_mobile::ios::ffi::set_app_callback(Box::new(|cx: &mut gpui::App| {
        open_app(cx);
    }));
}

/// Binary entry for iOS (`src/main.rs`); unused on Android/host.
#[cfg(target_os = "ios")]
pub fn ios_main() {
    gpui_ios_register_app();
    gpui_mobile::ios::ffi::run_app();
}
