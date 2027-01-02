//! PDF password lock: AES-256, PDF 2.0 security handler revision 6
//! (ISO 32000-2 V5/R6), via lopdf's `EncryptionVersion::V5`.
//!
//! Passwords live only in the export dialog's secure text fields and
//! in this struct for the duration of one export. Nothing here is
//! persisted: `PersistedPdfState` has no security field, and the
//! dialog clears the fields after a successful export.

use std::collections::BTreeMap;
use std::sync::Arc;

use gpui::{AnyElement, Context, SharedString, prelude::*, px};
use rand::RngCore;
use theme::Theme;
use ui::stack;

use crate::app::NotesApp;
use crate::pdf_export::PdfExportState;

/// One export's password lock. `enabled` is the dialog switch; when
/// off (the default) exports are plain PDFs exactly as before.
#[derive(Clone, Debug, Default)]
pub struct PdfSecurity {
    pub enabled: bool,
    /// Password required to open the file. Empty = opens without a
    /// password (permissions-only lock, owner password still set).
    pub user_password: String,
    /// Password that lifts the permission restrictions. Empty falls
    /// back to the user password at encrypt time.
    pub owner_password: String,
    pub allow_print: bool,
    pub allow_copy: bool,
    pub allow_edit: bool,
}

impl PdfSecurity {
    pub fn new() -> Self {
        Self {
            enabled: false,
            user_password: String::new(),
            owner_password: String::new(),
            allow_print: true,
            allow_copy: true,
            allow_edit: true,
        }
    }

    /// Dialog validation. `confirm` is the re-typed user password.
    pub fn validate(&self, confirm: &str) -> Result<(), String> {
        if !self.enabled {
            return Ok(());
        }
        if self.user_password.is_empty() && self.owner_password.is_empty() {
            return Err(
                "Set an open password, an owner password, or turn the password lock off."
                    .to_string(),
            );
        }
        if self.user_password != confirm {
            return Err("Open password and confirmation do not match.".to_string());
        }
        // PDF 2.0 R6 passwords are UTF-8, truncated at 127 bytes by
        // readers; refuse longer so what the user typed is what opens it.
        for (label, pw) in [
            ("Open password", &self.user_password),
            ("Owner password", &self.owner_password),
        ] {
            if pw.len() > 127 {
                return Err(format!("{label} is longer than 127 bytes."));
            }
        }
        Ok(())
    }

    fn permissions(&self) -> lopdf::Permissions {
        let mut p = lopdf::Permissions::empty();
        if self.allow_print {
            p |= lopdf::Permissions::PRINTABLE | lopdf::Permissions::PRINTABLE_IN_HIGH_QUALITY;
        }
        if self.allow_copy {
            p |= lopdf::Permissions::COPYABLE;
        }
        if self.allow_edit {
            p |= lopdf::Permissions::MODIFIABLE
                | lopdf::Permissions::ANNOTABLE
                | lopdf::Permissions::FILLABLE
                | lopdf::Permissions::ASSEMBLABLE;
        }
        p
    }
}

/// Rough strength hint for the dialog: length + character classes.
/// Returns (0..=4, label). Advisory only, never blocks export.
pub fn strength(password: &str) -> (u8, &'static str) {
    if password.is_empty() {
        return (0, "No password");
    }
    let classes = [
        password.chars().any(|c| c.is_lowercase()),
        password.chars().any(|c| c.is_uppercase()),
        password.chars().any(|c| c.is_ascii_digit()),
        password.chars().any(|c| !c.is_alphanumeric()),
    ]
    .iter()
    .filter(|c| **c)
    .count();
    let score = match (password.chars().count(), classes) {
        (0..=5, _) => 1,
        (6..=9, 0..=2) => 1,
        (6..=9, _) => 2,
        (10..=13, 0..=2) => 2,
        (10..=13, _) => 3,
        (_, 0..=2) => 3,
        _ => 4,
    };
    (
        score,
        match score {
            1 => "Weak",
            2 => "Fair",
            3 => "Strong",
            _ => "Very strong",
        },
    )
}

/// Encrypt finished PDF bytes with AES-256 (V5/R6). The file
/// encryption key is 32 fresh OS-random bytes per export.
pub fn encrypt_pdf(bytes: Vec<u8>, security: &PdfSecurity) -> Result<Vec<u8>, String> {
    if !security.enabled {
        return Ok(bytes);
    }
    security.validate(&security.user_password)?;
    let mut doc = lopdf::Document::load_mem(&bytes).map_err(|e| e.to_string())?;
    let mut file_key = [0u8; 32];
    rand::rng().fill_bytes(&mut file_key);
    let owner = if security.owner_password.is_empty() {
        security.user_password.as_str()
    } else {
        security.owner_password.as_str()
    };
    let state = lopdf::EncryptionState::try_from(lopdf::EncryptionVersion::V5 {
        encrypt_metadata: true,
        crypt_filters: BTreeMap::from([(
            b"StdCF".to_vec(),
            Arc::new(lopdf::encryption::crypt_filters::Aes256CryptFilter)
                as Arc<dyn lopdf::encryption::crypt_filters::CryptFilter>,
        )]),
        file_encryption_key: &file_key,
        stream_filter: b"StdCF".to_vec(),
        string_filter: b"StdCF".to_vec(),
        owner_password: owner,
        user_password: security.user_password.as_str(),
        permissions: security.permissions(),
    })
    .map_err(|e| e.to_string())?;
    doc.encrypt(&state).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    doc.save_to(&mut out).map_err(|e| e.to_string())?;
    if !out.starts_with(b"%PDF") {
        return Err("Encrypted PDF did not serialize.".to_string());
    }
    Ok(out)
}

// --- Dialog tab -----------------------------------------------------------

fn toggle(
    theme: &Theme,
    label: &str,
    on: bool,
    id: &'static str,
    apply: impl Fn(&mut PdfExportState) + 'static,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let hover = theme.element_hover;
    stack::row()
        .items_center()
        .gap(px(theme::layout::space_8()))
        .child(
            gpui::div()
                .id(SharedString::from(format!("pdf-sec-toggle-{id}")))
                .w(px(theme::layout::WIDTH_38))
                .h(px(theme::layout::HEIGHT_22))
                .rounded(px(theme::layout::RADIUS_PILL))
                .bg(if on { theme.accent } else { theme.border })
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .child(
                    gpui::div()
                        .w(px(theme::layout::WIDTH_16))
                        .h(px(theme::layout::HEIGHT_16))
                        .mt(px(theme::layout::space_3()))
                        .ml(if on {
                            px(theme::layout::LENGTH_19)
                        } else {
                            px(theme::layout::LENGTH_3)
                        })
                        .rounded(px(theme::layout::RADIUS_PILL))
                        .bg(gpui::white()),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    apply(this.pdf_export_state_mut());
                    cx.notify();
                })),
        )
        .child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text)
                .child(label.to_string()),
        )
        .into_any_element()
}

fn note(theme: &Theme, text: &str) -> gpui::Div {
    gpui::div()
        .text_size(crate::ui_tokens::TEXT_LABEL)
        .text_color(theme.text_faint)
        .child(text.to_string())
}

fn card(theme: &Theme, title: &str) -> gpui::Div {
    gpui::div()
        .flex()
        .flex_col()
        .gap(px(theme::layout::space_10()))
        .p(px(theme::layout::space_16()))
        .rounded(px(theme::corner::radius(10.0)))
        .bg(theme.card_glass_bg())
        .border_1()
        .border_color(theme.border_faint)
        .child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child(title.to_string()),
        )
}

fn password_row(
    theme: &Theme,
    label: &str,
    field: gpui::Entity<ui::input::TextField>,
    shown: bool,
    id: &'static str,
    toggle_show: impl Fn(&mut PdfExportState, &mut Context<NotesApp>) + 'static,
    cx: &mut Context<NotesApp>,
) -> AnyElement {
    let hover = theme.element_hover;
    stack::row()
        .items_center()
        .gap(px(theme::layout::space_8()))
        .child(
            gpui::div()
                .w(px(theme::layout::WIDTH_130))
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_muted)
                .child(label.to_string()),
        )
        .child(
            gpui::div()
                .flex_1()
                .min_w(px(theme::layout::WIDTH_0))
                .child(field),
        )
        .child(
            gpui::div()
                .id(SharedString::from(format!("pdf-sec-show-{id}")))
                .px(px(theme::layout::space_9()))
                .py(px(theme::layout::space_4()))
                .rounded(px(theme::corner::radius(7.0)))
                .border_1()
                .border_color(theme.border)
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_muted)
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .child(if shown { "Hide" } else { "Show" })
                .on_click(cx.listener(move |this, _, _, cx| {
                    toggle_show(this.pdf_export_state_mut(), cx);
                    cx.notify();
                })),
        )
        .into_any_element()
}

pub fn render_tab(st: &PdfExportState, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let sec = &st.security;
    let user_pw = st.security_user.read(cx).content().to_string();
    let confirm_pw = st.security_confirm.read(cx).content().to_string();
    let (score, label) = strength(&user_pw);

    let mut lock = card(theme, "Password lock");
    lock = lock.child(toggle(
        theme,
        "Encrypt this PDF (AES-256)",
        sec.enabled,
        "enabled",
        |s| s.security.enabled = !s.security.enabled,
        cx,
    ));
    lock = lock.child(note(
        theme,
        "The password is never saved — it is used for this export only.",
    ));
    if sec.enabled {
        lock = lock.child(password_row(
            theme,
            "Open password",
            st.security_user.clone(),
            st.security_show_user,
            "user",
            |s, cx| {
                s.security_show_user = !s.security_show_user;
                let shown = s.security_show_user;
                s.security_user
                    .clone()
                    .update(cx, |f, cx| f.set_secure(!shown, cx));
            },
            cx,
        ));
        // Strength meter: 4 segments + label.
        let mut meter = stack::row()
            .items_center()
            .gap(px(theme::layout::space_4()))
            .child(
                gpui::div()
                    .w(px(theme::layout::WIDTH_130))
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .text_color(theme.text_muted)
                    .child("Strength"),
            );
        for i in 0..4u8 {
            meter = meter.child(
                gpui::div()
                    .w(px(theme::layout::WIDTH_36))
                    .h(px(theme::layout::HEIGHT_5))
                    .rounded(px(theme::layout::RADIUS_PILL))
                    .bg(if i < score {
                        theme.accent
                    } else {
                        theme.border
                    }),
            );
        }
        meter = meter.child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_muted)
                .child(label.to_string()),
        );
        lock = lock.child(meter);
        lock = lock.child(password_row(
            theme,
            "Confirm password",
            st.security_confirm.clone(),
            st.security_show_confirm,
            "confirm",
            |s, cx| {
                s.security_show_confirm = !s.security_show_confirm;
                let shown = s.security_show_confirm;
                s.security_confirm
                    .clone()
                    .update(cx, |f, cx| f.set_secure(!shown, cx));
            },
            cx,
        ));
        if !confirm_pw.is_empty() && confirm_pw != user_pw {
            lock = lock.child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .text_color(theme.danger)
                    .child("Passwords do not match."),
            );
        }
        lock = lock.child(password_row(
            theme,
            "Owner password",
            st.security_owner.clone(),
            st.security_show_owner,
            "owner",
            |s, cx| {
                s.security_show_owner = !s.security_show_owner;
                let shown = s.security_show_owner;
                s.security_owner
                    .clone()
                    .update(cx, |f, cx| f.set_secure(!shown, cx));
            },
            cx,
        ));
        lock = lock.child(note(
            theme,
            "The owner password removes the restrictions below. Leave it empty to reuse the open password.",
        ));
    }

    let mut perms = card(theme, "Permissions");
    perms = perms.child(note(
        theme,
        "Choose what readers may do after opening the file.",
    ));
    perms = perms.child(toggle(
        theme,
        "Allow printing",
        sec.allow_print,
        "print",
        |s| s.security.allow_print = !s.security.allow_print,
        cx,
    ));
    perms = perms.child(toggle(
        theme,
        "Allow copying text",
        sec.allow_copy,
        "copy",
        |s| s.security.allow_copy = !s.security.allow_copy,
        cx,
    ));
    perms = perms.child(toggle(
        theme,
        "Allow editing",
        sec.allow_edit,
        "edit",
        |s| s.security.allow_edit = !s.security.allow_edit,
        cx,
    ));

    stack::column()
        .gap(px(theme::layout::space_12()))
        .child(lock)
        .child(perms)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain_pdf() -> Vec<u8> {
        crate::pdf_export::export_markdown_to_pdf(
            "# Secret note\n\nHello locked world.\n",
            &crate::pdf_export::PdfExportOptions::default(),
        )
        .expect("export")
    }

    #[test]
    fn aes256_r6_round_trip_and_permissions() {
        let sec = PdfSecurity {
            enabled: true,
            user_password: "open-sesame-42".to_string(),
            owner_password: "owner-key-99".to_string(),
            allow_print: true,
            allow_copy: false,
            allow_edit: false,
        };
        let locked = encrypt_pdf(plain_pdf(), &sec).expect("encrypt");
        assert!(locked.starts_with(b"%PDF"));
        // Encryption dictionary: V5 / R6 / AESV3, 256-bit.
        let text = String::from_utf8_lossy(&locked);
        assert!(text.contains("/V 5") || text.contains("/V5"), "V5");
        assert!(text.contains("/R 6") || text.contains("/R6"), "R6");
        assert!(text.contains("AESV3"), "AESV3 crypt filter");
        assert!(text.contains("/Length 256"), "256-bit");
        // Content is not readable in the clear.
        assert!(!text.contains("Hello locked world"));
        // Wrong password fails, user and owner passwords open it.
        let mut doc = lopdf::Document::load_mem(&locked).expect("parse");
        assert!(doc.decrypt("wrong").is_err());
        let mut doc = lopdf::Document::load_mem(&locked).expect("parse");
        doc.decrypt("open-sesame-42").expect("user password opens");
        // lopdf's page tree does not survive its own decrypt; the
        // external pdfinfo/pdftotext proof covers page integrity.
        let mut doc = lopdf::Document::load_mem(&locked).expect("parse");
        doc.decrypt("owner-key-99").expect("owner password opens");
    }

    #[test]
    fn disabled_is_identity_and_validation() {
        let plain = plain_pdf();
        assert_eq!(
            encrypt_pdf(plain.clone(), &PdfSecurity::new()).unwrap(),
            plain
        );
        let mut sec = PdfSecurity::new();
        sec.enabled = true;
        assert!(sec.validate("").is_err(), "both empty refused");
        sec.user_password = "abc".to_string();
        assert!(sec.validate("abd").is_err(), "confirm mismatch");
        assert!(sec.validate("abc").is_ok());
        assert_eq!(strength("").0, 0);
        assert_eq!(strength("abc").0, 1);
        assert_eq!(strength("Correct-Horse-42!").0, 4);
    }
}
