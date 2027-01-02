//! Central config registry (MD 2026-12-26): the one typed place
//! user-facing numeric appearance values are declared — id,
//! label, description, range, step, default — instead of being
//! hardcoded at paint sites or re-described per Settings row.
//!
//! This extends the existing stores, it does not replace them:
//! values persist in `FontSettings` (global state file, dotted
//! MCP keys `fonts.*`), paint reads them through
//! `FontSettings::document_typography` / `theme::icon_scale`,
//! and Settings rows + search entries are generated from the
//! declarations below so label/description/range can never drift
//! between the row, its ? tooltip and search. Defaults are the
//! values the app always painted with: zero visual change at
//! defaults, every change live (no restart), write-through.
//!
//! Audit + migration plan: `context/central-config-refactor.md`.

use crate::fonts::{
    DEFAULT_DENSITY, DEFAULT_HEADING_SPACING, DEFAULT_LINE_HEIGHT, DEFAULT_LIST_SPACING,
    DEFAULT_PARAGRAPH_SPACING, DENSITY_RANGE, FontSettings, HEADING_SPACING_RANGE,
    ICON_SCALE_RANGE, LINE_HEIGHT_RANGE, LINE_HEIGHT_STEP, LIST_SPACING_RANGE,
    PARAGRAPH_SPACING_RANGE, SPACING_STEP,
};

/// One numeric setting in the central registry.
pub(crate) struct NumericSetting {
    /// Stable id; also the Settings row anchor / search id.
    pub id: &'static str,
    pub label: &'static str,
    /// Shown in the row's ? tooltip; search keywords derive from
    /// label + description.
    pub description: &'static str,
    pub range: (f32, f32),
    pub step: f32,
    pub default: f32,
    /// Value formatting: `Factor` = 1.50, `Percent` = 125%.
    pub percent: bool,
    pub get: fn(&FontSettings) -> f32,
    pub set: fn(&mut FontSettings, f32),
}

impl NumericSetting {
    pub fn format(&self, value: f32) -> String {
        if self.percent {
            format!("{:.0}%", value * 100.0)
        } else {
            format!("{value:.2}")
        }
    }
}

/// Every registry citizen. Line height was the first (it was a
/// hardcoded 1.5 with no setting at all); spacing and icon size
/// followed in the same patch.
pub(crate) const NUMERIC_SETTINGS: &[NumericSetting] = &[
    NumericSetting {
        id: "line-height",
        label: "Line height",
        description: "Space between lines. Raise it for airier reading.",
        range: LINE_HEIGHT_RANGE,
        step: LINE_HEIGHT_STEP,
        default: DEFAULT_LINE_HEIGHT,
        percent: false,
        get: |f| f.line_height,
        set: |f, v| f.line_height = v,
    },
    NumericSetting {
        id: "paragraph-spacing",
        label: "Paragraph spacing",
        description: "Space between paragraphs and other blocks.",
        range: PARAGRAPH_SPACING_RANGE,
        step: SPACING_STEP,
        default: DEFAULT_PARAGRAPH_SPACING,
        percent: false,
        get: |f| f.paragraph_spacing,
        set: |f, v| f.paragraph_spacing = v,
    },
    NumericSetting {
        id: "list-spacing",
        label: "List spacing",
        description: "Space between list items. Lower makes lists tighter.",
        range: LIST_SPACING_RANGE,
        step: SPACING_STEP,
        default: DEFAULT_LIST_SPACING,
        percent: false,
        get: |f| f.list_spacing,
        set: |f, v| f.list_spacing = v,
    },
    NumericSetting {
        id: "heading-spacing",
        label: "Heading spacing",
        description: "Space above and below headings.",
        range: HEADING_SPACING_RANGE,
        step: SPACING_STEP,
        default: DEFAULT_HEADING_SPACING,
        percent: false,
        get: |f| f.heading_spacing,
        set: |f, v| f.heading_spacing = v,
    },
    NumericSetting {
        id: "icon-size",
        label: "Icon size",
        description: "Size of the app\u{2019}s icons (ribbon, explorer, tabs, menus). Zoom does not change icon size; only this setting does. Icons inside notes do not change.",
        range: ICON_SCALE_RANGE,
        step: 0.05,
        default: 1.0,
        percent: true,
        get: |f| f.icon_scale,
        set: |f, v| f.icon_scale = v,
    },
    NumericSetting {
        id: "interface-density",
        label: "Interface density",
        description: "Space around buttons, rows and panels. Lower is tighter, higher is airier. Notes themselves do not change.",
        range: DENSITY_RANGE,
        step: 0.05,
        default: DEFAULT_DENSITY,
        percent: true,
        get: |f| f.layout_density,
        set: |f, v| f.layout_density = v,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_defaults_match_persisted_defaults() {
        let fonts = FontSettings::default();
        for setting in NUMERIC_SETTINGS {
            assert_eq!(
                (setting.get)(&fonts),
                setting.default,
                "{} default drifted from FontSettings::default",
                setting.id
            );
            assert!(
                setting.range.0 < setting.default && setting.default < setting.range.1
                    || setting.default == setting.range.0
                    || setting.default == setting.range.1
            );
            assert!(setting.step > 0.0);
            assert!(!setting.description.is_empty());
        }
        // Ids unique (they are row anchors).
        let mut ids: Vec<&str> = NUMERIC_SETTINGS.iter().map(|s| s.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), NUMERIC_SETTINGS.len());
    }

    #[test]
    fn registry_set_sanitizes_through_fonts() {
        let mut fonts = FontSettings::default();
        for setting in NUMERIC_SETTINGS {
            (setting.set)(&mut fonts, 99.0);
            fonts.sanitize();
            assert_eq!((setting.get)(&fonts), setting.range.1, "{}", setting.id);
            (setting.set)(&mut fonts, setting.default);
            fonts.sanitize();
            assert_eq!((setting.get)(&fonts), setting.default, "{}", setting.id);
        }
    }
}
