//! Font settings: editor / reading / monospace family + size, and
//! the document zoom (`Ctrl/Cmd +/-/0`).
//!
//! The three slots map onto the surfaces the app actually paints:
//!
//! * **Editor** — source mode, the markdown text itself.
//! * **Reading** — live preview (blocks mode), the document as it
//!   reads; embeds and other read-only renders follow it through
//!   `Theme::font_body`.
//! * **Monospace** — inline code, code fences, the terminal and
//!   diffs, through `Theme::font_mono` (family) and each editor's
//!   code size.
//!
//! A family of `None` means "the theme/system default", so a fresh
//! install and a hand-edited state file both land somewhere sane.
//! Sizes are absolute points for the document body; zoom is a
//! point adjustment on top of them (Bezel's editor text-size
//! adjustment), kept beside the sizes rather than folded into
//! them so `Ctrl/Cmd+0` always has the configured sizes to return
//! to. Everything here is plain serde data persisted in the global
//! state file (see `vault_config.rs`) and written through on every
//! change; applying it live is `NotesApp::apply_fonts`.

use std::sync::OnceLock;

/// Slider range for the editor/reading body sizes, in points.
pub(crate) const SIZE_RANGE: (f32, f32) = (10.0, 32.0);
/// Slider range for the monospace size, in points.
pub(crate) const MONO_SIZE_RANGE: (f32, f32) = (8.0, 28.0);
/// Document zoom range as a factor of the configured reading size:
/// 25%..500% (MD, 2026-12-23). The persisted adjustment stays in
/// points for compatibility; [`FontSettings::zoom_factor`] is the
/// ratio every clamp and label is defined by.
pub(crate) const ZOOM_FACTOR_RANGE: (f32, f32) = (0.25, 5.0);
/// One `Ctrl/Cmd +/-` press multiplies the zoom by this (10% steps,
/// so 100% -> 500% is ~17 presses at any base size).
pub(crate) const ZOOM_STEP_FACTOR: f32 = 1.10;
/// Fresh-install sizes (Obsidian's defaults). Existing installs
/// without a `fonts` entry migrate from their custom-theme font
/// size instead — see [`FontSettings::from_legacy_base`].
pub(crate) const DEFAULT_SIZE: f32 = 16.0;
pub(crate) const DEFAULT_MONO_SIZE: f32 = 14.0;
/// The pre-font-settings document size: Bezel's 13pt ladder body,
/// which the first legacy migration pinned into persisted font
/// settings (mono a step under it). See
/// [`FontSettings::migrate_legacy_default_sizes`].
pub(crate) const LEGACY_DEFAULT_SIZE: f32 = 13.0;
pub(crate) const LEGACY_DEFAULT_MONO_SIZE: f32 = 11.5;
/// Settings range for the chrome icon size, as a factor of the
/// nominal glyph sizes (Settings -> Appearance -> Icon size).
/// Mirrors `theme::icon_scale::USER_RANGE`.
pub(crate) const ICON_SCALE_RANGE: (f32, f32) = theme::icon_scale::USER_RANGE;
/// Line height as a multiple of the body size (Settings ->
/// Appearance -> Fonts -> Line height): 1.2..2.2 in 0.05 steps,
/// Obsidian's 1.5 default. Mirrors
/// `markdown::Typography::with_line_height`'s clamp.
pub(crate) const LINE_HEIGHT_RANGE: (f32, f32) = (1.2, 2.2);
pub(crate) const DEFAULT_LINE_HEIGHT: f32 = 1.5;
pub(crate) const LINE_HEIGHT_STEP: f32 = 0.05;
/// Document spacing tokens (em of body size), central-config
/// citizens beside line height. Defaults = the rhythm documents
/// always painted with, so defaults change nothing visually.
pub(crate) const PARAGRAPH_SPACING_RANGE: (f32, f32) = (0.0, 2.0);
pub(crate) const DEFAULT_PARAGRAPH_SPACING: f32 = 1.0;
pub(crate) const LIST_SPACING_RANGE: (f32, f32) = (0.0, 1.0);
pub(crate) const DEFAULT_LIST_SPACING: f32 = 0.35;
pub(crate) const HEADING_SPACING_RANGE: (f32, f32) = (0.5, 2.0);
pub(crate) const DEFAULT_HEADING_SPACING: f32 = 1.0;
pub(crate) const SPACING_STEP: f32 = 0.05;
/// Interface density (Settings -> Appearance -> Fonts): chrome
/// spacing as a factor of the central `theme::layout` rungs.
/// 100% paints exactly the values the app always used; document
/// layout never follows it. Mirrors `theme::layout::DENSITY_RANGE`.
pub(crate) const DENSITY_RANGE: (f32, f32) = theme::layout::DENSITY_RANGE;
pub(crate) const DEFAULT_DENSITY: f32 = 1.0;

/// Faces bundled with the binary (registered by `ui::register_fonts`),
/// offered in the picker even where the system has neither.
pub(crate) const BUNDLED_FAMILIES: [&str; 2] = ["Geist", "Geist Mono"];

/// One of the three font slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FontSlot {
    Editor,
    Reading,
    Mono,
}

impl FontSlot {
    pub(crate) const ALL: [Self; 3] = [Self::Editor, Self::Reading, Self::Mono];

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Editor => "editor",
            Self::Reading => "reading",
            Self::Mono => "mono",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Editor => "Editor font",
            Self::Reading => "Reading font",
            Self::Mono => "Monospace font",
        }
    }

    pub(crate) fn description(self) -> &'static str {
        match self {
            Self::Editor => "Source mode: the markdown text itself.",
            Self::Reading => "Live preview: the document as it reads.",
            Self::Mono => "Inline code, code fences, terminal and diffs.",
        }
    }

    pub(crate) fn sample(self) -> &'static str {
        match self {
            Self::Editor => "# Heading\n\nSource **markdown** text",
            Self::Reading => "The quick brown fox jumps over the lazy dog.",
            Self::Mono => "let answer = 42; // code",
        }
    }

    pub(crate) fn size_range(self) -> (f32, f32) {
        match self {
            Self::Mono => MONO_SIZE_RANGE,
            Self::Editor | Self::Reading => SIZE_RANGE,
        }
    }
}

/// The persisted font choices. Every field defaults, so partial or
/// legacy JSON still loads; [`Self::sanitize`] clamps anything out
/// of range and drops blank family names.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct FontSettings {
    /// Source-mode family; `None` is the system UI face.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) editor_family: Option<String>,
    #[serde(default = "default_size")]
    pub(crate) editor_size: f32,
    /// Live-preview family; `None` is the theme's body face.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) reading_family: Option<String>,
    #[serde(default = "default_size")]
    pub(crate) reading_size: f32,
    /// Code family; `None` is the platform monospace face.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) mono_family: Option<String>,
    #[serde(default = "default_mono_size")]
    pub(crate) mono_size: f32,
    /// Zoom adjustment in points over the sizes above, moved by
    /// `Ctrl/Cmd +/-` and cleared by `Ctrl/Cmd+0`.
    #[serde(default)]
    pub(crate) zoom: f32,
    /// Chrome icon size as a factor of nominal (1.0 = 100%).
    /// This setting alone sizes chrome icons; document zoom
    /// (`Ctrl/Cmd +/-`) deliberately does not move them (see
    /// `theme::icon_scale`). Document content icons do not follow.
    #[serde(default = "default_icon_scale")]
    pub(crate) icon_scale: f32,
    /// Prose/code line height as a multiple of the body size.
    /// Applies live to Reading, Live Preview, Block and Source
    /// (one typography token drives all four). Configs written
    /// before this field existed default to 1.5.
    #[serde(default = "default_line_height")]
    pub(crate) line_height: f32,
    #[serde(default = "default_paragraph_spacing")]
    pub(crate) paragraph_spacing: f32,
    #[serde(default = "default_list_spacing")]
    pub(crate) list_spacing: f32,
    #[serde(default = "default_heading_spacing")]
    pub(crate) heading_spacing: f32,
    /// Chrome spacing factor (see `DENSITY_RANGE`); configs
    /// written before this field existed default to 100%.
    #[serde(default = "default_density")]
    pub(crate) layout_density: f32,
}

fn default_icon_scale() -> f32 {
    1.0
}

fn default_line_height() -> f32 {
    DEFAULT_LINE_HEIGHT
}
fn default_paragraph_spacing() -> f32 {
    DEFAULT_PARAGRAPH_SPACING
}
fn default_list_spacing() -> f32 {
    DEFAULT_LIST_SPACING
}
fn default_heading_spacing() -> f32 {
    DEFAULT_HEADING_SPACING
}
fn default_density() -> f32 {
    DEFAULT_DENSITY
}

fn default_size() -> f32 {
    DEFAULT_SIZE
}

fn default_mono_size() -> f32 {
    DEFAULT_MONO_SIZE
}

impl Default for FontSettings {
    fn default() -> Self {
        Self {
            editor_family: None,
            editor_size: DEFAULT_SIZE,
            reading_family: None,
            reading_size: DEFAULT_SIZE,
            mono_family: None,
            mono_size: DEFAULT_MONO_SIZE,
            zoom: 0.0,
            icon_scale: 1.0,
            line_height: DEFAULT_LINE_HEIGHT,
            paragraph_spacing: DEFAULT_PARAGRAPH_SPACING,
            list_spacing: DEFAULT_LIST_SPACING,
            heading_spacing: DEFAULT_HEADING_SPACING,
            layout_density: DEFAULT_DENSITY,
        }
    }
}

impl FontSettings {
    /// Migration for state files written before font settings
    /// existed: the custom-theme font size was the one knob that
    /// sized the document. A base away from the old default was a
    /// deliberate choice and is kept exactly (code a step under
    /// it, as the type ladder had it); the old default itself
    /// (13pt, Bezel's ladder body) was never a document-size
    /// choice, so it lands on Obsidian's default instead —
    /// 16pt at 1.5 line height (24pt lines) in every face,
    /// rather than pinning existing installs at 13pt/19.5pt
    /// lines forever (MD 2026-12-24: the Obsidian line height
    /// never showed up on his install).
    pub(crate) fn from_legacy_base(base: f32) -> Self {
        if (base - LEGACY_DEFAULT_SIZE).abs() < f32::EPSILON {
            return Self::default();
        }
        let mut settings = Self {
            editor_size: base,
            reading_size: base,
            mono_size: (base * 0.875 * 2.0).round() / 2.0,
            ..Self::default()
        };
        settings.sanitize();
        settings
    }

    /// One-time migration for installs whose first font-settings
    /// persist already pinned the legacy-migrated sizes
    /// (13/13/11.5 — see [`Self::from_legacy_base`]): exactly
    /// that triple was the old default, not a choice, so it
    /// moves to Obsidian's 16/16/14. Any other triple is a
    /// deliberate pick and is kept exactly; families, zoom and
    /// icon scale are untouched either way. Returns whether it
    /// moved. Gated by the editor-defaults version marker at
    /// the call site, so re-picking 13/13/11.5 afterwards
    /// sticks.
    pub(crate) fn migrate_legacy_default_sizes(&mut self) -> bool {
        let legacy = (self.editor_size - LEGACY_DEFAULT_SIZE).abs() < f32::EPSILON
            && (self.reading_size - LEGACY_DEFAULT_SIZE).abs() < f32::EPSILON
            && (self.mono_size - LEGACY_DEFAULT_MONO_SIZE).abs() < f32::EPSILON;
        if legacy {
            self.editor_size = DEFAULT_SIZE;
            self.reading_size = DEFAULT_SIZE;
            self.mono_size = DEFAULT_MONO_SIZE;
        }
        legacy
    }

    /// Clamp every value into range; blank or control-character
    /// family names become `None` (the default face). Applied on
    /// load and on every edit, so a hand-edited file can never
    /// push the UI out of range.
    pub(crate) fn sanitize(&mut self) {
        let clamp = |value: f32, (lo, hi): (f32, f32), fallback: f32| {
            if value.is_finite() {
                (value.clamp(lo, hi) * 2.0).round() / 2.0
            } else {
                fallback
            }
        };
        self.editor_size = clamp(self.editor_size, SIZE_RANGE, DEFAULT_SIZE);
        self.reading_size = clamp(self.reading_size, SIZE_RANGE, DEFAULT_SIZE);
        self.mono_size = clamp(self.mono_size, MONO_SIZE_RANGE, DEFAULT_MONO_SIZE);
        self.icon_scale = if self.icon_scale.is_finite() {
            (self
                .icon_scale
                .clamp(ICON_SCALE_RANGE.0, ICON_SCALE_RANGE.1)
                * 20.0)
                .round()
                / 20.0
        } else {
            1.0
        };
        self.line_height = if self.line_height.is_finite() {
            (self
                .line_height
                .clamp(LINE_HEIGHT_RANGE.0, LINE_HEIGHT_RANGE.1)
                / LINE_HEIGHT_STEP)
                .round()
                * LINE_HEIGHT_STEP
        } else {
            DEFAULT_LINE_HEIGHT
        };
        let snap = |v: f32, range: (f32, f32), d: f32| {
            if v.is_finite() {
                (v.clamp(range.0, range.1) / SPACING_STEP).round() * SPACING_STEP
            } else {
                d
            }
        };
        self.paragraph_spacing = snap(
            self.paragraph_spacing,
            PARAGRAPH_SPACING_RANGE,
            DEFAULT_PARAGRAPH_SPACING,
        );
        self.list_spacing = snap(self.list_spacing, LIST_SPACING_RANGE, DEFAULT_LIST_SPACING);
        self.heading_spacing = snap(
            self.heading_spacing,
            HEADING_SPACING_RANGE,
            DEFAULT_HEADING_SPACING,
        );
        self.layout_density = snap(self.layout_density, DENSITY_RANGE, DEFAULT_DENSITY);
        let (lo, hi) = self.zoom_range_points();
        self.zoom = if self.zoom.is_finite() {
            (self.zoom.clamp(lo, hi) * 10.0).round() / 10.0
        } else {
            0.0
        };
        for family in [
            &mut self.editor_family,
            &mut self.reading_family,
            &mut self.mono_family,
        ] {
            *family = family
                .as_deref()
                .map(str::trim)
                .filter(|name| {
                    !name.is_empty()
                        && name.chars().count() <= 128
                        && !name.chars().any(char::is_control)
                })
                .map(str::to_string);
        }
    }

    pub(crate) fn family(&self, slot: FontSlot) -> Option<&str> {
        match slot {
            FontSlot::Editor => self.editor_family.as_deref(),
            FontSlot::Reading => self.reading_family.as_deref(),
            FontSlot::Mono => self.mono_family.as_deref(),
        }
    }

    pub(crate) fn set_family(&mut self, slot: FontSlot, family: Option<String>) {
        match slot {
            FontSlot::Editor => self.editor_family = family,
            FontSlot::Reading => self.reading_family = family,
            FontSlot::Mono => self.mono_family = family,
        }
        self.sanitize();
    }

    pub(crate) fn size(&self, slot: FontSlot) -> f32 {
        match slot {
            FontSlot::Editor => self.editor_size,
            FontSlot::Reading => self.reading_size,
            FontSlot::Mono => self.mono_size,
        }
    }

    pub(crate) fn set_size(&mut self, slot: FontSlot, size: f32) {
        match slot {
            FontSlot::Editor => self.editor_size = size,
            FontSlot::Reading => self.reading_size = size,
            FontSlot::Mono => self.mono_size = size,
        }
        self.sanitize();
    }

    /// The size a slot paints at with zoom applied. Editor and
    /// reading take the adjustment directly; monospace scales in
    /// proportion to the reading size so code keeps its ratio to
    /// the prose around it.
    pub(crate) fn effective_size(&self, slot: FontSlot) -> f32 {
        match slot {
            // The shared point adjustment tops out at the reading
            // size's 500%, so source rides the same adjustment.
            FontSlot::Editor => (self.editor_size + self.zoom).clamp(
                self.editor_size * ZOOM_FACTOR_RANGE.0,
                self.editor_size + self.reading_size * (ZOOM_FACTOR_RANGE.1 - 1.0),
            ),
            FontSlot::Reading => (self.reading_size + self.zoom).clamp(
                self.reading_size * ZOOM_FACTOR_RANGE.0,
                self.reading_size * ZOOM_FACTOR_RANGE.1,
            ),
            FontSlot::Mono => {
                let ratio = self.zoom_factor();
                (self.mono_size * ratio).clamp(
                    self.mono_size * ZOOM_FACTOR_RANGE.0,
                    self.mono_size * ZOOM_FACTOR_RANGE.1,
                )
            }
        }
    }

    /// Zoom as a factor of the configured reading size (1.0 = 100%).
    pub(crate) fn zoom_factor(&self) -> f32 {
        if self.reading_size > 0.0 {
            ((self.reading_size + self.zoom) / self.reading_size)
                .clamp(ZOOM_FACTOR_RANGE.0, ZOOM_FACTOR_RANGE.1)
        } else {
            1.0
        }
    }

    /// The persisted point adjustment's range for the current
    /// reading size: 25%..500% expressed in points.
    pub(crate) fn zoom_range_points(&self) -> (f32, f32) {
        (
            self.reading_size * (ZOOM_FACTOR_RANGE.0 - 1.0),
            self.reading_size * (ZOOM_FACTOR_RANGE.1 - 1.0),
        )
    }

    /// Set the zoom to an exact factor (screenshot seed, tests).
    pub(crate) fn set_zoom_factor(&mut self, factor: f32) {
        let factor = if factor.is_finite() {
            factor.clamp(ZOOM_FACTOR_RANGE.0, ZOOM_FACTOR_RANGE.1)
        } else {
            1.0
        };
        self.zoom = self.reading_size * (factor - 1.0);
        self.sanitize();
    }

    /// One press of `Ctrl/Cmd +/-`: `direction`'s sign picks in or
    /// out, the step is multiplicative ([`ZOOM_STEP_FACTOR`]) so it
    /// feels the same at 50% and at 400%. Crossing 100% lands on it.
    /// Returns true when it actually moved.
    pub(crate) fn step_zoom(&mut self, direction: f32) -> bool {
        if direction == 0.0 || !direction.is_finite() {
            return false;
        }
        let before = self.zoom;
        let factor = self.zoom_factor();
        let next = if direction > 0.0 {
            factor * ZOOM_STEP_FACTOR
        } else {
            factor / ZOOM_STEP_FACTOR
        };
        let next = if (factor < 1.0) != (next < 1.0) && factor != 1.0 {
            1.0
        } else {
            next
        };
        self.set_zoom_factor(next);
        (self.zoom - before).abs() > f32::EPSILON
    }

    /// `Ctrl/Cmd+0`: back to the configured sizes.
    pub(crate) fn reset_zoom(&mut self) -> bool {
        let moved = self.zoom.abs() > f32::EPSILON;
        self.zoom = 0.0;
        moved
    }

    /// Zoom as a percentage of the reading size, for display.
    pub(crate) fn zoom_percent(&self) -> i32 {
        (self.zoom_factor() * 100.0).round() as i32
    }

    /// The central document-typography value every open editor
    /// paints with (line height + spacing), applied live.
    pub(crate) fn document_typography(&self) -> markdown::DocumentTypography {
        markdown::DocumentTypography {
            line_height: self.line_height,
            paragraph_spacing: self.paragraph_spacing,
            list_spacing: self.list_spacing,
            heading_spacing: self.heading_spacing,
        }
        .sanitized()
    }

    /// Stamp the icon scale into the theme mirror every chrome
    /// glyph reads. Called wherever fonts are applied, so the
    /// Settings slider and restore land; zoom changes leave it.
    pub(crate) fn apply_icon_scale(&self) {
        theme::icon_scale::set_user_scale(self.icon_scale);
        // Interface density rides the same stamp: every path that
        // applies fonts (Settings stepper, restore, zoom re-stamp)
        // lands both chrome factors together, live.
        theme::layout::set_density(self.layout_density);
    }

    /// Stamp the family choices onto a built theme: reading is the
    /// document body face (embeds, canvas cards and other read-only
    /// renders follow it), monospace is the code face everywhere.
    /// The editor family is per-editor (source mode only), applied
    /// by the app, so it does not land here.
    pub(crate) fn apply_to_theme(&self, theme: &mut theme::Theme) {
        if let Some(family) = &self.reading_family {
            theme.font_body = family.clone().into();
        }
        if let Some(family) = &self.mono_family {
            theme.font_mono = family.clone().into();
        }
    }
}

/// Every family the picker offers: the system's installed families
/// plus the bundled Geist faces, sorted and deduplicated. Loaded
/// once (enumerating system fonts is not free) and shared with the
/// PDF exporter's font picker.
pub(crate) fn available_families() -> &'static [String] {
    static FAMILIES: OnceLock<Vec<String>> = OnceLock::new();
    FAMILIES.get_or_init(|| {
        let mut names: Vec<String> = font_kit::source::SystemSource::new()
            .all_families()
            .unwrap_or_default();
        for bundled in BUNDLED_FAMILIES {
            names.push(bundled.to_string());
        }
        names.sort();
        names.dedup();
        if names.is_empty() {
            names = ["Helvetica", "Times", "Courier", "Georgia", "Arial"]
                .into_iter()
                .map(str::to_string)
                .collect();
        }
        names
    })
}

/// True for a face bundled with the binary, so the picker can say
/// so (it travels with the app; a system face may not exist on
/// another machine).
pub(crate) fn is_bundled(family: &str) -> bool {
    BUNDLED_FAMILIES.contains(&family)
}

/// The families matching a picker filter, bundled faces first (they
/// are the ones guaranteed to resolve), then system families in
/// alphabetical order, capped at `limit` rows. Pure over the list
/// it is handed, so the matching is testable without a font system.
pub(crate) fn filter_families<'a>(
    families: &'a [String],
    query: &str,
    limit: usize,
) -> Vec<&'a str> {
    let query = query.trim().to_lowercase();
    let matches = |name: &str| query.is_empty() || name.to_lowercase().contains(&query);
    let mut out: Vec<&str> = Vec::new();
    for bundled in BUNDLED_FAMILIES {
        if matches(bundled) && families.iter().any(|name| name == bundled) {
            out.push(bundled);
        }
    }
    for name in families {
        if out.len() >= limit {
            break;
        }
        if !is_bundled(name) && matches(name) {
            out.push(name);
        }
    }
    out.truncate(limit);
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn sample() -> FontSettings {
        FontSettings {
            editor_family: Some("Geist Mono".into()),
            editor_size: 15.0,
            reading_family: Some("Georgia".into()),
            reading_size: 18.5,
            mono_family: Some("JetBrains Mono".into()),
            mono_size: 13.0,
            zoom: 3.0,
            icon_scale: 1.25,
            line_height: 1.9,
            paragraph_spacing: 0.8,
            list_spacing: 0.2,
            heading_spacing: 1.25,
            layout_density: 1.1,
        }
    }

    #[test]
    fn persistence_round_trip() {
        let settings = sample();
        let json = serde_json::to_string(&settings).unwrap();
        let back: FontSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(back, settings);
        // The shape the global state file carries is the same serde
        // shape, nested under `fonts`.
        let value = serde_json::json!({ "fonts": settings });
        let back: FontSettings =
            serde_json::from_value(value.get("fonts").unwrap().clone()).unwrap();
        assert_eq!(back, settings);
    }

    #[test]
    fn legacy_and_partial_json_default() {
        let empty: FontSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(empty, FontSettings::default());
        let partial: FontSettings =
            serde_json::from_str(r#"{"reading_family":"Georgia","zoom":2}"#).unwrap();
        assert_eq!(partial.reading_family.as_deref(), Some("Georgia"));
        assert_eq!(partial.editor_size, DEFAULT_SIZE);
        assert_eq!(partial.mono_size, DEFAULT_MONO_SIZE);
        assert_eq!(partial.zoom, 2.0);
        // `None` families stay out of the file entirely.
        let json = serde_json::to_string(&FontSettings::default()).unwrap();
        assert!(!json.contains("family"), "{json}");
    }

    #[test]
    fn sanitize_clamps_and_drops_blank_families() {
        let mut settings = FontSettings {
            editor_family: Some("  ".into()),
            editor_size: 400.0,
            reading_family: Some("  Georgia  ".into()),
            reading_size: f32::NAN,
            mono_family: Some("bad\nname".into()),
            mono_size: 1.0,
            zoom: 999.0,
            icon_scale: 99.0,
            line_height: 99.0,
            paragraph_spacing: 99.0,
            list_spacing: -1.0,
            heading_spacing: f32::NAN,
            layout_density: 99.0,
        };
        settings.sanitize();
        assert_eq!(settings.editor_family, None);
        assert_eq!(settings.editor_size, SIZE_RANGE.1);
        assert_eq!(settings.reading_family.as_deref(), Some("Georgia"));
        assert_eq!(settings.reading_size, DEFAULT_SIZE);
        assert_eq!(settings.mono_family, None);
        assert_eq!(settings.mono_size, MONO_SIZE_RANGE.0);
        assert_eq!(settings.zoom, 64.0); // 500% of the 16pt default
        assert_eq!(settings.icon_scale, ICON_SCALE_RANGE.1);
        assert_eq!(settings.line_height, LINE_HEIGHT_RANGE.1);
        assert_eq!(settings.paragraph_spacing, PARAGRAPH_SPACING_RANGE.1);
        assert_eq!(settings.list_spacing, LIST_SPACING_RANGE.0);
        assert_eq!(settings.layout_density, DENSITY_RANGE.1);
        assert_eq!(settings.heading_spacing, DEFAULT_HEADING_SPACING);
    }

    #[test]
    fn line_height_defaults_clamps_and_steps() {
        // Configs without the field (every install before this
        // setting) land on Obsidian's 1.5, unpinned.
        let legacy: FontSettings = serde_json::from_str(r#"{"zoom":2}"#).unwrap();
        assert_eq!(legacy.line_height, DEFAULT_LINE_HEIGHT);
        assert_eq!(FontSettings::default().line_height, 1.5);
        // Persisted value round-trips.
        let json = serde_json::to_string(&sample()).unwrap();
        assert!(json.contains("\"line_height\":1.9"), "{json}");
        let back: FontSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.line_height, 1.9);
        // Sanitize: clamp both ends, snap to 0.05, NaN -> default.
        let mut s = FontSettings::default();
        s.line_height = 0.5;
        s.sanitize();
        assert_eq!(s.line_height, LINE_HEIGHT_RANGE.0);
        s.line_height = 1.93;
        s.sanitize();
        assert!((s.line_height - 1.95).abs() < 1e-6, "{}", s.line_height);
        s.line_height = f32::NAN;
        s.sanitize();
        assert_eq!(s.line_height, DEFAULT_LINE_HEIGHT);
    }

    #[test]
    fn legacy_base_migration_keeps_document_size() {
        // The old default (13) was never a document-size choice:
        // it lands on Obsidian's 16/16/14, i.e. 24pt lines at
        // the 1.5 line-height token, not 19.5pt.
        let migrated = FontSettings::from_legacy_base(13.0);
        assert_eq!(migrated.editor_size, DEFAULT_SIZE);
        assert_eq!(migrated.reading_size, DEFAULT_SIZE);
        assert_eq!(migrated.mono_size, DEFAULT_MONO_SIZE);
        assert_eq!(migrated.effective_size(FontSlot::Reading) * 1.5, 24.0);
        assert_eq!(migrated.effective_size(FontSlot::Editor) * 1.5, 24.0);
        assert_eq!(migrated.zoom, 0.0);
        assert_eq!(migrated.icon_scale, 1.0);
        assert_eq!(migrated.editor_family, None);
        // A base away from the old default was deliberate: kept.
        let deliberate = FontSettings::from_legacy_base(15.0);
        assert_eq!(deliberate.editor_size, 15.0);
        assert_eq!(deliberate.reading_size, 15.0);
        assert_eq!(deliberate.mono_size, 13.0);
    }

    #[test]
    fn pinned_legacy_sizes_migrate_to_obsidian_default() {
        // Regression (MD 2026-12-24): an existing install's first
        // font persist pinned 13/13/11.5, so every face painted
        // 19.5pt lines and the Obsidian 1.5-on-16 default never
        // applied. Exactly that triple migrates; families, zoom
        // and icon scale survive.
        let mut pinned = FontSettings {
            editor_family: Some("Georgia".into()),
            editor_size: LEGACY_DEFAULT_SIZE,
            reading_size: LEGACY_DEFAULT_SIZE,
            mono_size: LEGACY_DEFAULT_MONO_SIZE,
            zoom: 2.0,
            icon_scale: 1.2,
            ..FontSettings::default()
        };
        assert!(pinned.migrate_legacy_default_sizes());
        assert_eq!(pinned.editor_size, DEFAULT_SIZE);
        assert_eq!(pinned.reading_size, DEFAULT_SIZE);
        assert_eq!(pinned.mono_size, DEFAULT_MONO_SIZE);
        assert_eq!(pinned.editor_family.as_deref(), Some("Georgia"));
        assert_eq!(pinned.zoom, 2.0);
        assert_eq!(pinned.icon_scale, 1.2);
        // Any other triple is a deliberate pick: untouched.
        let mut deliberate = FontSettings {
            editor_size: 13.0,
            reading_size: 15.0,
            mono_size: 11.5,
            ..FontSettings::default()
        };
        assert!(!deliberate.migrate_legacy_default_sizes());
        assert_eq!(deliberate.reading_size, 15.0);
        let mut small = FontSettings {
            editor_size: 12.0,
            reading_size: 12.0,
            mono_size: 10.5,
            ..FontSettings::default()
        };
        assert!(!small.migrate_legacy_default_sizes());
        assert_eq!(small.reading_size, 12.0);
    }

    #[test]
    fn zoom_steps_reset_and_effective_sizes() {
        let mut settings = sample();
        assert_eq!(settings.effective_size(FontSlot::Reading), 21.5);
        assert_eq!(settings.effective_size(FontSlot::Editor), 18.0);
        // Mono keeps its ratio to the reading size under zoom.
        let mono = settings.effective_size(FontSlot::Mono);
        assert!((mono - 13.0 * 21.5 / 18.5).abs() < 0.01, "{mono}");
        assert_eq!(settings.zoom_percent(), 116);

        // Multiplicative steps: +10% of the current factor.
        assert!(settings.step_zoom(1.0));
        assert!((settings.zoom_factor() - 21.5 / 18.5 * 1.1).abs() < 0.01);
        assert!(settings.reset_zoom());
        assert_eq!(settings.zoom, 0.0);
        assert!(!settings.reset_zoom());
        assert_eq!(settings.effective_size(FontSlot::Mono), 13.0);

        // 500% ceiling, 25% floor; stepping into either banks up
        // nothing to work back through.
        settings.set_zoom_factor(5.0);
        assert_eq!(settings.zoom_percent(), 500);
        assert_eq!(settings.effective_size(FontSlot::Reading), 92.5);
        assert!(!settings.step_zoom(1.0));
        assert_eq!(settings.zoom_percent(), 500);
        assert!(settings.step_zoom(-1.0));
        assert!(settings.zoom_percent() < 500);
        settings.set_zoom_factor(0.25);
        assert_eq!(settings.zoom_percent(), 25);
        assert!(!settings.step_zoom(-1.0));
        // Crossing 100% lands on it, from either side.
        settings.set_zoom_factor(0.95);
        assert!(settings.step_zoom(1.0));
        assert_eq!(settings.zoom_percent(), 100);
        settings.set_zoom_factor(1.05);
        assert!(settings.step_zoom(-1.0));
        assert_eq!(settings.zoom_percent(), 100);
        // Out-of-range factors clamp, never wrap.
        settings.set_zoom_factor(99.0);
        assert_eq!(settings.zoom_percent(), 500);
        settings.set_zoom_factor(0.0);
        assert_eq!(settings.zoom_percent(), 25);
    }

    #[test]
    fn icon_scale_ignores_zoom_and_defaults() {
        // Legacy JSON without the field defaults to 100%.
        let legacy: FontSettings = serde_json::from_str(r#"{"zoom":2}"#).unwrap();
        assert_eq!(legacy.icon_scale, 1.0);
        let mut settings = FontSettings::default();
        assert_eq!(theme::icon_scale::clamp_user(settings.icon_scale), 1.0);
        // Ctrl+ (zoom) alone must NOT move icons (MD 2026-12-24).
        settings.zoom = 4.0; // 20/16 = 1.25x text
        assert!((settings.zoom_factor() - 1.25).abs() < 1e-6);
        assert_eq!(theme::icon_scale::clamp_user(settings.icon_scale), 1.0);
        // Only the setting sizes icons, at any zoom incl. 500%.
        settings.icon_scale = 1.2;
        assert!((theme::icon_scale::clamp_user(settings.icon_scale) - 1.2).abs() < 1e-6);
        settings.set_zoom_factor(ZOOM_FACTOR_RANGE.1);
        assert_eq!(settings.zoom_factor(), 5.0);
        assert!((theme::icon_scale::clamp_user(settings.icon_scale) - 1.2).abs() < 1e-6);
        settings.icon_scale = ICON_SCALE_RANGE.1;
        assert_eq!(
            theme::icon_scale::clamp_user(settings.icon_scale),
            ICON_SCALE_RANGE.1
        );
        // Ctrl+0 likewise leaves icons at the user's chosen size.
        assert!(settings.reset_zoom());
        assert_eq!(
            theme::icon_scale::clamp_user(settings.icon_scale),
            ICON_SCALE_RANGE.1
        );
        // Sanitize steps to 5% and drops non-finite.
        settings.icon_scale = 1.13;
        settings.sanitize();
        assert_eq!(settings.icon_scale, 1.15);
        settings.icon_scale = f32::NAN;
        settings.sanitize();
        assert_eq!(settings.icon_scale, 1.0);
    }

    #[test]
    fn slot_accessors_round_trip() {
        let mut settings = FontSettings::default();
        for slot in FontSlot::ALL {
            settings.set_family(slot, Some(format!("{} Face", slot.id())));
            settings.set_size(slot, 20.0);
            assert_eq!(
                settings.family(slot),
                Some(format!("{} Face", slot.id()).as_str())
            );
            assert_eq!(settings.size(slot), 20.0);
        }
        settings.set_family(FontSlot::Mono, None);
        assert_eq!(settings.family(FontSlot::Mono), None);
    }

    #[test]
    fn filter_puts_bundled_first_and_caps() {
        let families: Vec<String> = [
            "Arial",
            "DejaVu Sans",
            "DejaVu Sans Mono",
            "Geist",
            "Geist Mono",
            "Georgia",
        ]
        .into_iter()
        .map(str::to_string)
        .collect();
        assert_eq!(
            filter_families(&families, "", 60),
            [
                "Geist",
                "Geist Mono",
                "Arial",
                "DejaVu Sans",
                "DejaVu Sans Mono",
                "Georgia"
            ]
        );
        assert_eq!(
            filter_families(&families, "dejavu", 60),
            ["DejaVu Sans", "DejaVu Sans Mono"]
        );
        assert_eq!(
            filter_families(&families, "geist", 60),
            ["Geist", "Geist Mono"]
        );
        assert_eq!(filter_families(&families, "", 2), ["Geist", "Geist Mono"]);
        assert!(filter_families(&families, "nope", 60).is_empty());
        assert!(is_bundled("Geist"));
        assert!(!is_bundled("Georgia"));
    }

    #[test]
    fn apply_to_theme_stamps_reading_and_mono() {
        let mut theme = theme::Theme::dark();
        let default_body = theme.font_body.clone();
        FontSettings::default().apply_to_theme(&mut theme);
        assert_eq!(theme.font_body, default_body);
        sample().apply_to_theme(&mut theme);
        assert_eq!(&*theme.font_body, "Georgia");
        assert_eq!(&*theme.font_mono, "JetBrains Mono");
    }
}
