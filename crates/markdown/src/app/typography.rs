//! What a document is set in.
//!
//! Installed once at boot like the highlighter and the link preview, and read
//! at paint: how a document is set is the app's decision, and this crate holds
//! only what it defaults to.

use gpui::{App, FontWeight, Global};
use theme::{Metrics, TextStyle};

/// What a document is set in, role by role.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Typography {
    pub body: Metrics,
    pub h1: Metrics,
    pub h2: Metrics,
    pub h3: Metrics,
    pub h4: Metrics,
    pub h5: Metrics,
    pub h6: Metrics,
    /// Code, in a fence and inline.
    pub code: Metrics,
    /// A bookmark card's blurb and footer.
    pub card: Metrics,
    /// An image's caption.
    pub caption: Metrics,
}

impl Typography {
    /// What documents are set in, or [`Typography::default`] before anything is
    /// installed. Mirrors [`theme::Theme::of`].
    pub(crate) fn of(cx: &App) -> Self {
        cx.try_global::<Installed>()
            .map_or_else(Self::default, |installed| installed.0)
    }

    /// The same set at `scale` times the ladder — what a zoomed document is
    /// painted with. Every role moves together, so the ratios hold.
    pub fn scaled(self, scale: f32) -> Self {
        Self {
            body: self.body.scaled(self.body.scale * scale),
            h1: self.h1.scaled(self.h1.scale * scale),
            h2: self.h2.scaled(self.h2.scale * scale),
            h3: self.h3.scaled(self.h3.scale * scale),
            h4: self.h4.scaled(self.h4.scale * scale),
            h5: self.h5.scaled(self.h5.scale * scale),
            h6: self.h6.scaled(self.h6.scale * scale),
            code: self.code.scaled(self.code.scale * scale),
            card: self.card.scaled(self.card.scale * scale),
            caption: self.caption.scaled(self.caption.scale * scale),
        }
    }

    pub fn heading(&self, level: u8) -> Metrics {
        match level {
            1 => self.h1,
            2 => self.h2,
            3 => self.h3,
            4 => self.h4,
            5 => self.h5,
            _ => self.h6,
        }
    }

    // -- Spacing tokens -------------------------------------------------
    // Obsidian's defaults, in em of the body size so zoom and the
    // font-size setting scale the rhythm with the type (the old fixed
    // 16px/6px gaps stayed put while zoom grew the text, which is what
    // made zoomed notes feel cramped next to Obsidian):
    //   --p-spacing: 1rem, --heading-spacing: 2.5rem total rhythm,
    //   --line-height-normal: 1.5, list indent ~1.5em.
    /// Between two ordinary blocks (paragraphs, fences, tables...).
    pub fn block_gap(&self) -> f32 {
        self.body.size()
    }
    /// Between items of one list: airy, not tight.
    pub fn list_gap(&self) -> f32 {
        self.body.size() * 0.35
    }
    /// Above a heading (replaces the block gap).
    pub fn heading_top(&self, level: u8) -> f32 {
        self.body.size()
            * match level {
                1 | 2 => 1.75,
                3 => 1.5,
                _ => 1.25,
            }
    }
    /// Below a heading, before its first block.
    pub fn heading_bottom(&self) -> f32 {
        self.body.size() * 0.75
    }
    /// One list/quote indent level.
    pub fn indent(&self) -> f32 {
        self.body.size() * 1.5
    }
    /// The marker column of a list row.
    pub fn marker_width(&self) -> f32 {
        self.body.size() * 1.25
    }
    /// Marker to text.
    pub fn marker_gap(&self) -> f32 {
        self.body.size() * 0.5
    }
}

impl Default for Typography {
    /// Each leading is written as the pixel pair it came from, so the ratio the
    /// document was tuned at survives a change of size.
    fn default() -> Self {
        Self {
            // Obsidian: body 16px/1.5; headings 1.802/1.602/1.424/
            // 1.266/1.125/1.0 em at 1.2 leading; code 0.875em.
            // Ratios are against the ladder (body 13), so the
            // `scaled` factors land each role on its em size.
            body: Metrics::new(TextStyle::Body, 1.5, FontWeight::NORMAL),
            h1: Metrics::new(TextStyle::Title, 1.2, FontWeight::SEMIBOLD)
                .scaled(1.802 * 13.0 / 22.0),
            h2: Metrics::new(TextStyle::Title2, 1.2, FontWeight::SEMIBOLD)
                .scaled(1.602 * 13.0 / 17.0),
            h3: Metrics::new(TextStyle::Title3, 1.2, FontWeight::SEMIBOLD)
                .scaled(1.424 * 13.0 / 15.0),
            h4: Metrics::new(TextStyle::Headline, 1.2, FontWeight::SEMIBOLD).scaled(1.266),
            h5: Metrics::new(TextStyle::Headline, 1.2, FontWeight::SEMIBOLD).scaled(1.125),
            h6: Metrics::new(TextStyle::Headline, 1.2, FontWeight::SEMIBOLD),
            code: Metrics::new(TextStyle::Callout, 1.5, FontWeight::NORMAL)
                .scaled(0.875 * 13.0 / 12.0),
            card: Metrics::new(TextStyle::Callout, 17.0 / 12.0, FontWeight::NORMAL),
            caption: Metrics::new(TextStyle::Subheadline, 17.0 / 11.5, FontWeight::NORMAL),
        }
    }
}

struct Installed(Typography);

impl Global for Installed {}

/// `cx.set_typography(my_typography)` — call once at boot.
pub(crate) fn set_typography(cx: &mut App, typography: Typography) {
    cx.set_global(Installed(typography));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obsidian_defaults_and_zoom_scaling() {
        let t = Typography::default();
        // Ladder body is 13; ratios are em of body.
        assert!((t.body.leading - 1.5).abs() < 0.001);
        assert!((t.h1.size() / t.body.size() - 1.802).abs() < 0.01);
        assert!((t.h2.size() / t.body.size() - 1.602).abs() < 0.01);
        assert!((t.h6.size() / t.body.size() - 1.0).abs() < 0.01);
        assert!((t.code.size() / t.body.size() - 0.875).abs() < 0.01);
        assert!((t.block_gap() - t.body.size()).abs() < 0.001);
        // Zoom compounds: ratios and em gaps hold at 169%.
        let z = t.scaled(1.69);
        assert!((z.h1.size() / z.body.size() - 1.802).abs() < 0.01);
        assert!((z.block_gap() / z.body.size() - 1.0).abs() < 0.001);
        assert!((z.list_gap() / z.body.size() - 0.35).abs() < 0.001);
        assert!(z.heading_top(2) > z.block_gap());
    }

    #[test]
    fn effective_line_height_is_obsidian_1_5_in_every_face() {
        // The token every face paints with: Block/Live Preview/
        // Reading take `body`, Source swaps `code` for `body`
        // (render_source), fences take `code`. At Obsidian's
        // 16pt body (ladder 13 scaled by 16/13) lines are 24pt.
        let t = Typography::default().scaled(16.0 / 13.0);
        assert!((t.body.size() - 16.0).abs() < 0.01, "{}", t.body.size());
        assert!((t.body.line_height() - 24.0).abs() < 0.01);
        assert!((t.body.line_height() / t.body.size() - 1.5).abs() < 0.001);
        assert!((t.code.line_height() / t.code.size() - 1.5).abs() < 0.001);
        // Zoom keeps the ratio: 200% body is 32pt on 48pt lines.
        let z = Typography::default().scaled(32.0 / 13.0);
        assert!((z.body.line_height() - 48.0).abs() < 0.01);
    }
}
