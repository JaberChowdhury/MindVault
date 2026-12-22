//! Typography and icon-size tokens: the one place chrome text and
//! glyph sizes are named (Wave 14, closing the Wave 11 audit's
//! deferred tokenisation).
//!
//! Before this module there were 523 literal `.text_size(px(N))`
//! sites and ~90 literal icon `.size(px(N))` sites in `app/src`,
//! so the custom-theme font-size slider moved role/editor text
//! but not most chrome, and glyph sizes drifted by pane. The
//! values below are exactly the sizes those sites already used —
//! migration changed no layout — but now a size change is one
//! edit here, and new chrome picks a rung instead of inventing a
//! number. The main rungs line up with Bezel's desktop
//! `TextStyle` ladder (Caption 10, Subheadline 11, Callout 12,
//! Body 13, Title3 15); where a surface needs the role itself
//! (scaling with the base size), prefer `theme.text_style(..)` /
//! `shell::text` over these fixed tokens.
//!
//! Icon tokens keep the pixel value in the name: glyph sizes are
//! chosen against their hit box (32px shell buttons, 24px caption
//! chips, tree rows), and `ICON_14` says more at the call site
//! than a size adjective would.

use gpui::{Pixels, px};

// ---- text -------------------------------------------------------

/// 8px — badges and counts that must not compete with their row.
pub const TEXT_MICRO: Pixels = px(8.0);
/// 10px — Bezel Caption: footnotes, status microcopy.
pub const TEXT_CAPTION: Pixels = px(10.0);
/// 10.5px — half-step above caption (dense tables).
pub const TEXT_CAPTION_PLUS: Pixels = px(10.5);
/// 11px — Bezel Subheadline: row metadata, chips, section labels.
/// The chrome's second-most-used size.
pub const TEXT_LABEL: Pixels = px(11.0);
/// 11.5px — half-step above label.
pub const TEXT_LABEL_PLUS: Pixels = px(11.5);
/// 12px — Bezel Callout: secondary body, sidebar rows. The
/// chrome's most-used size.
pub const TEXT_SMALL: Pixels = px(12.0);
/// 12.5px — half-step above small.
pub const TEXT_SMALL_PLUS: Pixels = px(12.5);
/// 13px — Bezel Body: primary chrome text, palette rows, menus.
pub const TEXT_BODY: Pixels = px(13.0);
/// 14px — pane titles, dialog headings' smaller sibling.
pub const TEXT_SUBHEAD: Pixels = px(14.0);
/// 15px — Bezel Title3: dialog titles.
pub const TEXT_HEADLINE: Pixels = px(15.0);
/// 18px — empty-state and card titles.
pub const TEXT_TITLE_SM: Pixels = px(18.0);
/// 20px — overlay titles (help, shortcuts).
pub const TEXT_TITLE: Pixels = px(20.0);
/// 24px — settings search heading, large empty states.
#[allow(dead_code)]
pub const TEXT_TITLE_LG: Pixels = px(24.0);
/// 28px — display numerals.
pub const TEXT_DISPLAY: Pixels = px(28.0);

// ---- icons ------------------------------------------------------

pub const ICON_6: Pixels = px(6.0);
pub const ICON_7: Pixels = px(7.0);
pub const ICON_11: Pixels = px(11.0);
pub const ICON_12: Pixels = px(12.0);
pub const ICON_13: Pixels = px(13.0);
/// The default chrome glyph (shell buttons, menus, tree rows).
pub const ICON_14: Pixels = px(14.0);
pub const ICON_15: Pixels = px(15.0);
pub const ICON_16: Pixels = px(16.0);
pub const ICON_19: Pixels = px(19.0);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_ladder_is_strictly_increasing() {
        let ladder = [
            TEXT_MICRO,
            TEXT_CAPTION,
            TEXT_CAPTION_PLUS,
            TEXT_LABEL,
            TEXT_LABEL_PLUS,
            TEXT_SMALL,
            TEXT_SMALL_PLUS,
            TEXT_BODY,
            TEXT_SUBHEAD,
            TEXT_HEADLINE,
            TEXT_TITLE_SM,
            TEXT_TITLE,
            TEXT_TITLE_LG,
            TEXT_DISPLAY,
        ];
        for pair in ladder.windows(2) {
            assert!(pair[0] < pair[1], "{:?} !< {:?}", pair[0], pair[1]);
        }
        // Main rungs match Bezel's desktop TextStyle sizes, so a
        // token and its role never disagree about the size.
        assert_eq!(f32::from(TEXT_CAPTION), theme::TextStyle::Caption.size());
        assert_eq!(f32::from(TEXT_LABEL), theme::TextStyle::Subheadline.size());
        assert_eq!(f32::from(TEXT_SMALL), theme::TextStyle::Callout.size());
        assert_eq!(f32::from(TEXT_BODY), theme::TextStyle::Body.size());
        assert_eq!(f32::from(TEXT_HEADLINE), theme::TextStyle::Title3.size());
    }
}
