//! Global quick-capture hotkey via the XDG GlobalShortcuts portal
//! (`org.freedesktop.portal.GlobalShortcuts`, ashpd — already in
//! the workspace lockfile via GPUI's Wayland backend).
//!
//! Wayland has no global key grabbing by design; the portal is
//! the sanctioned route: MindVault asks the compositor to bind a
//! shortcut, the user confirms/rebinds in the system dialog, and
//! the compositor sends `Activated` signals. GNOME ≥45 and KDE
//! Plasma 6 implement it; wlroots compositors generally do not.
//! Where the portal is missing (or off Linux), the status says so
//! plainly and the fallback remains binding
//! `mindvault capture --inbox "…"` in the OS shortcut settings —
//! never a fake "registered" claim.
//!
//! The portal thread owns the D-Bus session for the process
//! lifetime; activations arrive on a channel the app polls.

use std::sync::mpsc::{Receiver, Sender, channel};

/// Shortcut id registered with the portal.
pub const SHORTCUT_ID: &str = "quick-capture";
/// Preferred trigger in XDG shortcuts syntax; the compositor may
/// let the user pick another in its dialog.
pub const PREFERRED_TRIGGER: &str = "CTRL+SHIFT+space";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HotkeyStatus {
    /// Portal bound the shortcut; `trigger` is the compositor's
    /// human description (may differ from the preferred trigger).
    Registered { trigger: String },
    /// Linux, but no usable GlobalShortcuts portal.
    PortalUnavailable { reason: String },
    /// Not Linux/Wayland: portal does not exist here.
    Unsupported { reason: String },
}

impl HotkeyStatus {
    pub fn message(&self) -> String {
        match self {
            HotkeyStatus::Registered { trigger } => {
                if trigger.is_empty() {
                    "Global quick-capture hotkey registered with the system.".to_string()
                } else {
                    format!("Global quick-capture hotkey: {trigger} (system shortcut).")
                }
            }
            HotkeyStatus::PortalUnavailable { reason } => format!(
                "No global hotkey: {reason}. Bind `mindvault capture --inbox` \
                 to a key in your system shortcut settings instead."
            ),
            HotkeyStatus::Unsupported { reason } => format!(
                "No global hotkey on this platform: {reason}. Bind \
                 `mindvault capture --inbox` to a key in your OS shortcut \
                 settings instead."
            ),
        }
    }

    pub fn is_registered(&self) -> bool {
        matches!(self, HotkeyStatus::Registered { .. })
    }
}

/// Pure pre-flight assessment (testable without D-Bus): should we
/// even try the portal, and what do we tell the user if not?
pub fn assess(
    is_linux: bool,
    session_type: Option<&str>,
    wayland_display: bool,
    dbus_session: bool,
) -> Result<(), HotkeyStatus> {
    if !is_linux {
        return Err(HotkeyStatus::Unsupported {
            reason: "the GlobalShortcuts portal is Linux-only".into(),
        });
    }
    if !wayland_display && session_type != Some("wayland") {
        return Err(HotkeyStatus::Unsupported {
            reason: "not a Wayland session (the portal is the Wayland route; \
                     on X11 bind the CLI in your window manager)"
                .into(),
        });
    }
    if !dbus_session {
        return Err(HotkeyStatus::PortalUnavailable {
            reason: "no D-Bus session bus".into(),
        });
    }
    Ok(())
}

fn assess_env() -> Result<(), HotkeyStatus> {
    assess(
        cfg!(target_os = "linux"),
        std::env::var("XDG_SESSION_TYPE").ok().as_deref(),
        std::env::var_os("WAYLAND_DISPLAY").is_some(),
        std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some(),
    )
}

/// A live (or honestly failed) global-hotkey registration.
/// Poll [`GlobalHotkey::try_activated`] from the app loop.
pub struct GlobalHotkey {
    status_rx: Receiver<HotkeyStatus>,
    activated_rx: Receiver<()>,
    status: Option<HotkeyStatus>,
}

impl GlobalHotkey {
    /// Start registration in a background thread. Never blocks:
    /// the compositor dialog (if any) happens there.
    pub fn start() -> Self {
        let (status_tx, status_rx) = channel();
        let (activated_tx, activated_rx) = channel();
        if let Err(status) = assess_env() {
            let _ = status_tx.send(status);
            return Self {
                status_rx,
                activated_rx,
                status: None,
            };
        }
        #[cfg(target_os = "linux")]
        {
            std::thread::spawn(move || {
                run_portal(status_tx, activated_tx);
            });
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = activated_tx;
            let _ = status_tx.send(HotkeyStatus::Unsupported {
                reason: "the GlobalShortcuts portal is Linux-only".into(),
            });
        }
        Self {
            status_rx,
            activated_rx,
            status: None,
        }
    }

    /// Latest known status, if the portal thread has reported.
    pub fn status(&mut self) -> Option<&HotkeyStatus> {
        while let Ok(status) = self.status_rx.try_recv() {
            self.status = Some(status);
        }
        self.status.as_ref()
    }

    /// True once per hotkey press since the last poll.
    pub fn try_activated(&mut self) -> bool {
        let mut any = false;
        while self.activated_rx.try_recv().is_ok() {
            any = true;
        }
        any
    }
}

#[cfg(target_os = "linux")]
fn run_portal(status_tx: Sender<HotkeyStatus>, activated_tx: Sender<()>) {
    use ashpd::desktop::CreateSessionOptions;
    use ashpd::desktop::global_shortcuts::{BindShortcutsOptions, GlobalShortcuts, NewShortcut};
    use futures_util::StreamExt;

    let result = futures_lite::future::block_on(async {
        let portal = GlobalShortcuts::new()
            .await
            .map_err(|e| HotkeyStatus::PortalUnavailable {
                reason: format!(
                    "GlobalShortcuts portal not available ({e}); GNOME 45+ / \
                     KDE Plasma 6 provide it, wlroots compositors generally do not"
                ),
            })?;
        if portal.version() < 1 {
            return Err(HotkeyStatus::PortalUnavailable {
                reason: "GlobalShortcuts portal version too old".into(),
            });
        }
        // Subscribe before binding so no activation is missed.
        let mut activated =
            portal
                .receive_activated()
                .await
                .map_err(|e| HotkeyStatus::PortalUnavailable {
                    reason: format!("could not subscribe to shortcut activations ({e})"),
                })?;
        let session = portal
            .create_session(CreateSessionOptions::default())
            .await
            .map_err(|e| HotkeyStatus::PortalUnavailable {
                reason: format!("portal session failed ({e})"),
            })?;
        let shortcut = NewShortcut::new(SHORTCUT_ID, "MindVault quick capture")
            .preferred_trigger(PREFERRED_TRIGGER);
        let request = portal
            .bind_shortcuts(&session, &[shortcut], None, BindShortcutsOptions::default())
            .await
            .map_err(|e| HotkeyStatus::PortalUnavailable {
                reason: format!("binding the shortcut failed ({e})"),
            })?;
        let bound = request
            .response()
            .map_err(|e| HotkeyStatus::PortalUnavailable {
                reason: format!("the system did not bind the shortcut ({e})"),
            })?;
        let trigger = bound
            .shortcuts()
            .iter()
            .find(|s| s.id() == SHORTCUT_ID)
            .map(|s| s.trigger_description().to_string())
            .unwrap_or_default();
        let _ = status_tx.send(HotkeyStatus::Registered { trigger });
        // Forward activations for the process lifetime. The
        // session/portal values must stay alive: dropping the
        // session unbinds the shortcut.
        while let Some(event) = activated.next().await {
            if event.shortcut_id() == SHORTCUT_ID && activated_tx.send(()).is_err() {
                break;
            }
        }
        Ok::<(), HotkeyStatus>(())
    });
    if let Err(status) = result {
        let _ = status_tx.send(status);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn assess_matrix() {
        assert!(assess(true, Some("wayland"), true, true).is_ok());
        assert!(assess(true, None, true, true).is_ok());
        let x11 = assess(true, Some("x11"), false, true).unwrap_err();
        assert!(matches!(x11, HotkeyStatus::Unsupported { .. }));
        assert!(x11.message().contains("mindvault capture"));
        let nodbus = assess(true, Some("wayland"), true, false).unwrap_err();
        assert!(matches!(nodbus, HotkeyStatus::PortalUnavailable { .. }));
        let mac = assess(false, None, false, false).unwrap_err();
        assert!(matches!(mac, HotkeyStatus::Unsupported { .. }));
        assert!(!mac.is_registered());
    }

    #[test]
    fn registered_message_names_trigger() {
        let status = HotkeyStatus::Registered {
            trigger: "Ctrl+Shift+Space".into(),
        };
        assert!(status.is_registered());
        assert!(status.message().contains("Ctrl+Shift+Space"));
    }

    #[test]
    fn start_reports_status_without_blocking() {
        // In CI/VM there is no Wayland portal: start() must still
        // report an honest status promptly, never hang or panic.
        let mut hotkey = GlobalHotkey::start();
        for _ in 0..50 {
            if hotkey.status().is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let status = hotkey.status().expect("status reported");
        #[allow(clippy::print_stdout)]
        {
            println!("hotkey status: {}", status.message());
        }
        assert!(!hotkey.try_activated());
    }
}
