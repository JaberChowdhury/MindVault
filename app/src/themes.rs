//! Bundled theme families plus the user's custom-theme overrides
//! (Style Settings-style: Brand tint/accent, radius, font size, line
//! width, and exact accent/background/text colours on top of a family).
//!
//! A [`CustomTheme`] is plain serde data: it persists in the global
//! state file next to `theme_name` (see `vault_config.rs`), a named
//! copy is a saved theme, and the same JSON shape is the
//! import/export format. Applying one is [`build_custom`] for the
//! palette plus [`brand_for`] for the parts Bezel carries on
//! [`Brand`] (corner radius above all); the app installs both on
//! every change, so edits preview live and persist write-through.

use std::sync::LazyLock;

use theme::{Appearance, Brand, Ink, TextInk, Theme, ThemeFamily, Tint, Vibrancy};

#[derive(Clone, Copy)]
pub struct ThemeDef {
    pub name: &'static str,
    pub appearance: Appearance,
    pub family: &'static str,
    pub glass: bool,
}

static LOCAL_FAMILIES: LazyLock<Vec<ThemeFamily>> = LazyLock::new(|| {
    [
        include_str!("../assets/themes/dbdelve.toml"),
        include_str!("../assets/themes/dbdelve-black.toml"),
    ]
    .into_iter()
    .filter_map(|s| toml::from_str::<ThemeFamily>(s).ok())
    .collect()
});

static ALL: LazyLock<Vec<ThemeDef>> = LazyLock::new(|| {
    let mut out = Vec::new();

    // Local (DBDelve) themes first.
    for family in LOCAL_FAMILIES.iter() {
        push_family(&mut out, family);
    }

    // Bezel bundled themes.
    for family in ThemeFamily::bundled() {
        // Avoid duplicating names if local overrides.
        if LOCAL_FAMILIES.iter().any(|f| f.name == family.name) {
            continue;
        }
        push_family(&mut out, family);
    }

    // Leak names for &'static str API compatibility with existing app code.
    // (small fixed list)
    out
});

fn push_family(out: &mut Vec<ThemeDef>, family: &ThemeFamily) {
    let family_name: &'static str = Box::leak(family.name.clone().into_boxed_str());
    if family.dark.is_some() {
        let name: &'static str = Box::leak(format!("{} Dark", family.name).into_boxed_str());
        out.push(ThemeDef {
            name,
            appearance: Appearance::Dark,
            family: family_name,
            glass: false,
        });
        let gname: &'static str = Box::leak(format!("{} Dark Glass", family.name).into_boxed_str());
        out.push(ThemeDef {
            name: gname,
            appearance: Appearance::Dark,
            family: family_name,
            glass: true,
        });
    }
    if family.light.is_some() {
        let label = if family.dark.is_some() {
            "Light"
        } else {
            "Light"
        };
        let name: &'static str = Box::leak(format!("{} {}", family.name, label).into_boxed_str());
        out.push(ThemeDef {
            name,
            appearance: Appearance::Light,
            family: family_name,
            glass: false,
        });
        let gname: &'static str =
            Box::leak(format!("{} {} Glass", family.name, label).into_boxed_str());
        out.push(ThemeDef {
            name: gname,
            appearance: Appearance::Light,
            family: family_name,
            glass: true,
        });
    }
}

pub fn all() -> &'static [ThemeDef] {
    &ALL
}

pub fn find_family(name: &str) -> Option<&'static ThemeFamily> {
    if let Some(f) = LOCAL_FAMILIES.iter().find(|f| f.name == name) {
        return Some(f);
    }
    ThemeFamily::named(name)
}

pub fn find_def(name: &str) -> Option<ThemeDef> {
    all().iter().find(|d| d.name == name).copied()
}

/// Headless-screenshot theme override (`SHOT_THEME=<exact theme
/// name>`, `SHOT_GLASS_OPACITY=0..=100`, or the older
/// `SHOT_APPEARANCE=dark|light`). The shot example is how every
/// theme gets photographed, so the override must win over the
/// persisted theme — before Wave 11 restore reinstalled the saved
/// theme over `SHOT_APPEARANCE`, and a "light" shot silently
/// rendered whatever dark theme was in the state file. It must
/// also never write through: `persist_state` stands down while an
/// override is in force, so a screenshot run cannot stamp its
/// theme over the user's real settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShotOverride {
    pub name: &'static str,
    pub glass_opacity: Option<u8>,
}

pub fn shot_override() -> Option<ShotOverride> {
    parse_shot_override(
        std::env::var("SHOT_THEME").ok().as_deref(),
        std::env::var("SHOT_APPEARANCE").ok().as_deref(),
        std::env::var("SHOT_GLASS_OPACITY").ok().as_deref(),
    )
}

fn parse_shot_override(
    theme: Option<&str>,
    appearance: Option<&str>,
    glass_opacity: Option<&str>,
) -> Option<ShotOverride> {
    let name = match theme.and_then(find_def) {
        Some(def) => def.name,
        None => match appearance {
            Some("dark") => "DBDelve Dark",
            Some("light") => "DBDelve Light",
            _ => return None,
        },
    };
    Some(ShotOverride {
        name,
        glass_opacity: glass_opacity
            .and_then(|v| v.trim().parse::<u8>().ok())
            .map(|v| v.min(100)),
    })
}

/// The family palette before glass/opaque finalisation, so custom
/// overrides can land on the opaque tokens first.
fn base_theme(def: &ThemeDef) -> Theme {
    let family = find_family(def.family).or_else(|| LOCAL_FAMILIES.first());
    let mut t = family
        .and_then(|family| family.theme(def.appearance))
        .unwrap_or_else(|| {
            if def.appearance.is_dark() {
                Theme::dark()
            } else {
                Theme::light()
            }
        });
    t.family = Some(def.name.into());
    t
}

fn finalize(t: &mut Theme, def: &ThemeDef, glass_opacity: u8) {
    if def.glass {
        apply_glass(t, def.appearance, glass_opacity);
    } else {
        t.vibrancy = false;
        t.glass = false;
        t.vibrancy_alpha = 1.0;
        t.content_background = t.bg;
        t.content_opacity = 1.0;
    }
}

pub fn build(def: &ThemeDef, glass_opacity: u8) -> Theme {
    let mut t = base_theme(def);
    finalize(&mut t, def, glass_opacity);
    t
}

fn apply_glass(t: &mut Theme, appearance: Appearance, opacity_pct: u8) {
    let is_dark = matches!(appearance, Appearance::Dark);
    let pct = (opacity_pct as f32 / 100.0).clamp(0.0, 1.0);
    // 0 = solid/opaque, 100 = most transparent/glassy.
    let base = if is_dark { 0.30 } else { 0.45 };
    let range = if is_dark { 0.60 } else { 0.45 };
    let alpha = (base + range * (1.0 - pct)).clamp(0.05, 0.98);
    t.vibrancy = true;
    t.glass = true;
    t.vibrancy_tone = t.surface;
    t.vibrancy_alpha = alpha;
    t.content_background = t.bg;
    t.content_opacity = alpha;
    t.surface_raised = t.surface_raised.opacity((alpha * 0.90).clamp(0.05, 0.98));
    t.surface_card = t.surface_card.opacity((alpha * 0.95).clamp(0.05, 0.98));
    t.surface_dialog = t.surface_dialog.opacity((alpha + 0.12).clamp(0.05, 0.98));
    t.surface_overlay = t.surface_overlay.opacity((alpha + 0.12).clamp(0.05, 0.98));
    t.input_bg = t.input_bg.opacity((alpha * 0.75).clamp(0.05, 0.98));
}

/// The same family's theme in `appearance`, keeping the glass variant:
/// what Settings → Appearance's Dark/Light switch applies, so the
/// choice lands in the persisted theme name instead of evaporating
/// with the session's appearance mode.
pub fn counterpart(current_name: &str, appearance: Appearance) -> Option<&'static str> {
    counterpart_in(all(), current_name, appearance)
}

fn counterpart_in(
    defs: &[ThemeDef],
    current_name: &str,
    appearance: Appearance,
) -> Option<&'static str> {
    let current = defs.iter().find(|def| def.name == current_name)?;
    if current.appearance == appearance {
        return Some(current.name);
    }
    defs.iter()
        .find(|def| {
            def.family == current.family
                && def.glass == current.glass
                && def.appearance == appearance
        })
        .map(|def| def.name)
}

#[cfg(test)]
mod counterpart_tests {
    use super::*;

    fn def(name: &'static str, appearance: Appearance, glass: bool) -> ThemeDef {
        ThemeDef {
            name,
            appearance,
            family: "Fam",
            glass,
        }
    }

    #[test]
    fn counterpart_keeps_family_and_glass() {
        let defs = [
            def("Fam Dark", Appearance::Dark, false),
            def("Fam Dark Glass", Appearance::Dark, true),
            def("Fam Light", Appearance::Light, false),
            def("Fam Light Glass", Appearance::Light, true),
        ];
        assert_eq!(
            counterpart_in(&defs, "Fam Dark Glass", Appearance::Light),
            Some("Fam Light Glass")
        );
        assert_eq!(
            counterpart_in(&defs, "Fam Light", Appearance::Dark),
            Some("Fam Dark")
        );
        // Already there: itself. Unknown theme: nothing to switch to.
        assert_eq!(
            counterpart_in(&defs, "Fam Dark", Appearance::Dark),
            Some("Fam Dark")
        );
        assert_eq!(counterpart_in(&defs, "Nope", Appearance::Light), None);
        // A family with no light variant has no counterpart.
        assert_eq!(
            counterpart_in(&defs[..2], "Fam Dark", Appearance::Light),
            None
        );
    }
}

// ---- custom themes ----------------------------------------------------------

/// Slider ranges, shared by the settings UI and [`CustomTheme::sanitize`].
pub mod range {
    pub const TINT_CHROMA_MAX: f32 = 0.08;
    pub const ACCENT_CHROMA_MAX: f32 = 0.25;
    pub const RADIUS: (f32, f32) = (0.0, 16.0);
    pub const FONT_SIZE: (f32, f32) = (11.0, 18.0);
    pub const LINE_WIDTH: (f32, f32) = (520.0, 1000.0);
}

pub const DEFAULT_RADIUS: f32 = Theme::BASE_RADIUS;
/// Bezel's body size on desktop; the base every type role scales from.
pub const DEFAULT_FONT_SIZE: f32 = 13.0;
pub const DEFAULT_LINE_WIDTH: f32 = 730.0;

/// One exact-colour override slot in the editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorSlot {
    Accent,
    Background,
    Text,
}

impl ColorSlot {
    pub const ALL: [Self; 3] = [Self::Accent, Self::Background, Self::Text];

    pub fn label(self) -> &'static str {
        match self {
            Self::Accent => "Accent colour",
            Self::Background => "Background colour",
            Self::Text => "Text colour",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Accent => "accent",
            Self::Background => "background",
            Self::Text => "text",
        }
    }
}

/// The user's overrides on top of a bundled family — and, when
/// `name` is non-empty, a saved theme. Every field defaults, so old
/// state files and partial imports still load; [`Self::sanitize`]
/// clamps anything out of range and drops unparseable colours.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CustomTheme {
    /// Saved-theme name; empty for the live (unsaved) overrides.
    #[serde(default)]
    pub name: String,
    /// Bundled theme this builds on, e.g. `"DBDelve Dark"`. Empty
    /// means "whatever family is currently selected" (the live
    /// overrides follow the family picker; a saved theme pins it).
    #[serde(default)]
    pub base_theme: String,
    /// Brand tint: the hue every grey carries (oklch degrees/chroma).
    #[serde(default)]
    pub tint_hue: f32,
    #[serde(default)]
    pub tint_chroma: f32,
    /// Brand accent hue/chroma; chroma 0 keeps the family's accent.
    #[serde(default)]
    pub accent_hue: f32,
    #[serde(default)]
    pub accent_chroma: f32,
    /// Base corner radius in px (every corner is a ratio of it).
    #[serde(default = "default_radius")]
    pub radius: f32,
    /// Base text size in points (`cx.set_base_text_size`).
    #[serde(default = "default_font_size")]
    pub font_size: f32,
    /// Readable line length cap in px.
    #[serde(default = "default_line_width")]
    pub line_width: f32,
    /// Glass intensity captured with a saved theme.
    #[serde(default = "default_glass_opacity")]
    pub glass_opacity: u8,
    /// Exact colour overrides (`#rrggbb`); each wins over the
    /// tint/accent sliders for its slot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_color: Option<String>,
}

fn default_radius() -> f32 {
    DEFAULT_RADIUS
}
fn default_font_size() -> f32 {
    DEFAULT_FONT_SIZE
}
fn default_line_width() -> f32 {
    DEFAULT_LINE_WIDTH
}
fn default_glass_opacity() -> u8 {
    65
}

impl Default for CustomTheme {
    fn default() -> Self {
        Self {
            name: String::new(),
            base_theme: String::new(),
            tint_hue: 0.0,
            tint_chroma: 0.0,
            accent_hue: 0.0,
            accent_chroma: 0.0,
            radius: DEFAULT_RADIUS,
            font_size: DEFAULT_FONT_SIZE,
            line_width: DEFAULT_LINE_WIDTH,
            glass_opacity: default_glass_opacity(),
            accent_color: None,
            background_color: None,
            text_color: None,
        }
    }
}

impl CustomTheme {
    /// True when nothing deviates from the family default.
    pub fn is_default(&self) -> bool {
        self.tint_chroma <= 0.0
            && self.accent_chroma <= 0.0
            && (self.radius - DEFAULT_RADIUS).abs() < f32::EPSILON
            && (self.font_size - DEFAULT_FONT_SIZE).abs() < f32::EPSILON
            && (self.line_width - DEFAULT_LINE_WIDTH).abs() < f32::EPSILON
            && self.accent_color.is_none()
            && self.background_color.is_none()
            && self.text_color.is_none()
    }

    /// Clamp every value into its slider range; drop colours that do
    /// not parse. Applied on load/import so a hand-edited file can
    /// never push the UI out of range.
    pub fn sanitize(&mut self) {
        let clamp = |v: f32, (lo, hi): (f32, f32), fallback: f32| {
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                fallback
            }
        };
        self.name = self.name.trim().to_string();
        self.tint_hue = if self.tint_hue.is_finite() {
            self.tint_hue.rem_euclid(360.0)
        } else {
            0.0
        };
        self.accent_hue = if self.accent_hue.is_finite() {
            self.accent_hue.rem_euclid(360.0)
        } else {
            0.0
        };
        self.tint_chroma = clamp(self.tint_chroma, (0.0, range::TINT_CHROMA_MAX), 0.0);
        self.accent_chroma = clamp(self.accent_chroma, (0.0, range::ACCENT_CHROMA_MAX), 0.0);
        self.radius = clamp(self.radius, range::RADIUS, DEFAULT_RADIUS);
        self.font_size = clamp(self.font_size, range::FONT_SIZE, DEFAULT_FONT_SIZE);
        self.line_width = clamp(self.line_width, range::LINE_WIDTH, DEFAULT_LINE_WIDTH);
        self.glass_opacity = self.glass_opacity.min(100);
        for slot in [
            &mut self.accent_color,
            &mut self.background_color,
            &mut self.text_color,
        ] {
            *slot = slot
                .as_deref()
                .and_then(parse_hex)
                .map(|color| to_hex(color));
        }
    }

    pub fn color(&self, slot: ColorSlot) -> Option<&str> {
        match slot {
            ColorSlot::Accent => self.accent_color.as_deref(),
            ColorSlot::Background => self.background_color.as_deref(),
            ColorSlot::Text => self.text_color.as_deref(),
        }
    }

    pub fn set_color(&mut self, slot: ColorSlot, hex: Option<String>) {
        let value = hex.as_deref().and_then(parse_hex).map(to_hex);
        match slot {
            ColorSlot::Accent => self.accent_color = value,
            ColorSlot::Background => self.background_color = value,
            ColorSlot::Text => self.text_color = value,
        }
    }

    /// The export format: this theme as pretty JSON.
    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self).map_err(|e| e.to_string())
    }

    /// Parse an exported theme. Accepts a bare theme object; unknown
    /// fields are ignored, missing ones default, values sanitize.
    pub fn from_json(text: &str) -> Result<Self, String> {
        let mut theme: Self =
            serde_json::from_str(text).map_err(|e| format!("not a MindVault theme: {e}"))?;
        theme.sanitize();
        Ok(theme)
    }
}

/// `#rrggbb` (leading `#` optional) to an opaque colour.
pub fn parse_hex(text: &str) -> Option<gpui::Hsla> {
    let hex = text.trim().strip_prefix('#').unwrap_or(text.trim());
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let byte = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).ok();
    let channel = |value: u8| value as f32 / 255.0;
    Some(
        gpui::Rgba {
            r: channel(byte(0)?),
            g: channel(byte(2)?),
            b: channel(byte(4)?),
            a: 1.0,
        }
        .into(),
    )
}

pub fn to_hex(color: gpui::Hsla) -> String {
    let rgb = color.to_rgb();
    let byte = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", byte(rgb.r), byte(rgb.g), byte(rgb.b))
}

/// The family palette with `custom` applied. Tint rotates the
/// opaque greys exactly as `Brand::apply` does for the shipped
/// palette — Bezel deliberately leaves family palettes untinted,
/// but here the user asked for the tint explicitly, so it applies
/// on top of the family they picked. Exact colours land last and
/// win over the sliders; glass finalisation runs after everything
/// so translucency derives from the overridden surfaces.
pub fn build_custom(def: &ThemeDef, glass_opacity: u8, custom: &CustomTheme) -> Theme {
    let mut t = base_theme(def);

    if custom.tint_chroma > 0.0 {
        for (_, slot) in t.tokens_mut() {
            if slot.a == 1.0 && slot.s <= f32::EPSILON {
                *slot = theme::tint(*slot, custom.tint_hue, custom.tint_chroma);
            }
        }
    }

    // Brand accent: same lightness steps Brand::apply uses, so the
    // plate carries its label in both appearances.
    if custom.accent_chroma > 0.0 && custom.accent_color.is_none() {
        let (accent_l, plate_l) = match def.appearance {
            Appearance::Dark => (0.673, 0.58),
            Appearance::Light => (0.511, 0.51),
        };
        t.accent = theme::oklch(accent_l, custom.accent_chroma, custom.accent_hue);
        t.accent_strong = theme::oklch(plate_l, custom.accent_chroma, custom.accent_hue);
        t.on_accent = theme::legible_on(t.accent_strong, t.solid, t.on_solid);
        t.ring = t.accent;
    }

    if let Some(bg) = custom.background_color.as_deref().and_then(parse_hex) {
        // Shift the whole surface ladder by the same lightness
        // distance each rung stood from the family background, so
        // sidebar/card/dialog separation survives the recolour.
        let from = theme::lightness(t.bg);
        let shift = |token: gpui::Hsla| {
            let delta = theme::lightness(token) - from;
            let target = (theme::lightness(bg) + delta).clamp(0.0, 1.0);
            // Mix toward black/white in oklab to reach the rung's
            // lightness while keeping the chosen hue.
            let toward = if delta >= 0.0 {
                gpui::hsla(0.0, 0.0, 1.0, 1.0)
            } else {
                gpui::hsla(0.0, 0.0, 0.0, 1.0)
            };
            let span = if delta >= 0.0 {
                1.0 - theme::lightness(bg)
            } else {
                theme::lightness(bg)
            };
            let frac = if span > f32::EPSILON {
                ((target - theme::lightness(bg)).abs() / span).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let mut out = theme::mix_oklab(bg, toward, frac);
            out.a = token.a;
            out
        };
        t.surface = shift(t.surface);
        t.surface_raised = shift(t.surface_raised);
        t.surface_card = shift(t.surface_card);
        t.surface_dialog = shift(t.surface_dialog);
        t.surface_overlay = shift(t.surface_overlay);
        t.surface_raised_hover = shift(t.surface_raised_hover);
        t.input_bg = shift(t.input_bg);
        t.terminal_bg = shift(t.terminal_bg);
        t.vibrancy_tone = shift(t.vibrancy_tone);
        t.bg = bg;
        t.content_background = bg;
    }

    if let Some(text) = custom.text_color.as_deref().and_then(parse_hex) {
        t.text = text;
        t.text_muted = text.alpha(0.62);
        t.text_faint = text.alpha(0.42);
        t.text_dim = text.alpha(0.72);
        t.code_text = text;
    }

    if let Some(accent) = custom.accent_color.as_deref().and_then(parse_hex) {
        let toward = match def.appearance {
            Appearance::Dark => gpui::hsla(0.0, 0.0, 1.0, 1.0),
            Appearance::Light => gpui::hsla(0.0, 0.0, 0.0, 1.0),
        };
        t.accent = accent;
        t.accent_strong = theme::mix_oklab(accent, toward, 0.12);
        t.on_accent = theme::legible_on(t.accent_strong, t.solid, t.on_solid);
        t.ring = accent;
        t.caret = accent;
    }

    finalize(&mut t, def, glass_opacity);
    t
}

/// The [`Brand`] that mirrors a built theme, carrying the custom
/// radius (and tint/accent for the record). Installing it via
/// `cx.set_brand` is how Bezel moves every corner radius; mirroring
/// vibrancy/glass/ink from the built palette keeps `Brand::apply`
/// from clobbering the family/glass choices when it re-runs the
/// palette builder. Ink alphas are read off the built text tokens,
/// which is where family palettes expect them to come from.
pub fn brand_for(built: &Theme, def: &ThemeDef, custom: &CustomTheme) -> Brand {
    let ink = TextInk {
        text: built.text.a,
        muted: built.text_muted.a,
        faint: built.text_faint.a,
    };
    Brand {
        tint: Tint::new(custom.tint_hue, custom.tint_chroma),
        accent: if custom.accent_color.is_some() {
            Tint::NONE
        } else {
            Tint::new(custom.accent_hue, custom.accent_chroma)
        },
        radius: custom.radius,
        vibrancy_alpha: built.vibrancy_alpha,
        content_opacity: built.content_opacity,
        window_blur: built.window_blur,
        vibrancy: if def.glass {
            Vibrancy::On
        } else {
            Vibrancy::Off
        },
        glass: built.glass,
        selection_material: built.selection_material,
        ink: Ink {
            dark: ink,
            light: ink,
        },
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn sample() -> CustomTheme {
        CustomTheme {
            name: "Midnight Violet".into(),
            base_theme: "DBDelve Dark".into(),
            tint_hue: 257.417,
            tint_chroma: 0.046,
            accent_hue: 276.935,
            accent_chroma: 0.182,
            radius: 12.0,
            font_size: 14.5,
            line_width: 820.0,
            glass_opacity: 40,
            accent_color: Some("#a78bfa".into()),
            background_color: Some("#17141f".into()),
            text_color: Some("#ece7f5".into()),
        }
    }

    #[test]
    fn custom_theme_json_round_trips() {
        let theme = sample();
        let json = theme.to_json().unwrap();
        let back = CustomTheme::from_json(&json).unwrap();
        assert_eq!(back, theme);
        // The persisted shape is the same serde shape.
        let value = serde_json::to_value(&theme).unwrap();
        let back: CustomTheme = serde_json::from_value(value).unwrap();
        assert_eq!(back, theme);
    }

    #[test]
    fn partial_and_legacy_json_defaults() {
        let theme = CustomTheme::from_json(r#"{"name":"Only Name"}"#).unwrap();
        assert_eq!(theme.name, "Only Name");
        assert_eq!(theme.radius, DEFAULT_RADIUS);
        assert_eq!(theme.font_size, DEFAULT_FONT_SIZE);
        assert!(theme.is_default());
        let empty = CustomTheme::from_json("{}").unwrap();
        assert_eq!(empty, CustomTheme::default());
    }

    #[test]
    fn sanitize_clamps_and_drops_bad_colours() {
        let mut theme = CustomTheme {
            tint_hue: 725.0,
            tint_chroma: 9.0,
            accent_hue: -30.0,
            accent_chroma: f32::NAN,
            radius: 400.0,
            font_size: 2.0,
            line_width: f32::INFINITY,
            glass_opacity: 250,
            accent_color: Some("not-a-colour".into()),
            background_color: Some("A78BFA".into()),
            ..CustomTheme::default()
        };
        theme.sanitize();
        assert_eq!(theme.tint_hue, 5.0);
        assert_eq!(theme.tint_chroma, range::TINT_CHROMA_MAX);
        assert_eq!(theme.accent_hue, 330.0);
        assert_eq!(theme.accent_chroma, 0.0);
        assert_eq!(theme.radius, range::RADIUS.1);
        assert_eq!(theme.font_size, range::FONT_SIZE.0);
        assert_eq!(theme.line_width, DEFAULT_LINE_WIDTH);
        assert_eq!(theme.glass_opacity, 100);
        assert_eq!(theme.accent_color, None);
        assert_eq!(theme.background_color.as_deref(), Some("#a78bfa"));
    }

    #[test]
    fn hex_round_trips() {
        for hex in ["#000000", "#ffffff", "#a78bfa", "#17141f"] {
            assert_eq!(to_hex(parse_hex(hex).unwrap()), hex);
        }
        assert!(parse_hex("#12345").is_none());
        assert!(parse_hex("#gggggg").is_none());
        assert!(parse_hex("").is_none());
    }

    #[test]
    fn default_custom_reproduces_family_palette() {
        let def = find_def("DBDelve Dark").unwrap();
        let plain = build(&def, 65);
        let custom = build_custom(&def, 65, &CustomTheme::default());
        assert_eq!(to_hex(plain.bg), to_hex(custom.bg));
        assert_eq!(to_hex(plain.accent), to_hex(custom.accent));
        assert_eq!(to_hex(plain.surface), to_hex(custom.surface));
        assert_eq!(plain.text.a, custom.text.a);
    }

    #[test]
    fn overrides_land_on_tokens() {
        let def = find_def("DBDelve Dark").unwrap();
        let custom = build_custom(&def, 65, &sample());
        assert_eq!(to_hex(custom.bg), "#17141f");
        assert_eq!(to_hex(custom.accent), "#a78bfa");
        assert_eq!(to_hex(custom.text), "#ece7f5");
        assert!(custom.text_muted.a < custom.text.a);
        // Surface ladder stays separated from the background.
        assert_ne!(to_hex(custom.surface), to_hex(custom.bg));
        assert_ne!(to_hex(custom.surface_overlay), to_hex(custom.bg));
    }

    #[test]
    fn tint_and_accent_sliders_recolour_greys() {
        let def = find_def("DBDelve Dark").unwrap();
        let plain = build(&def, 65);
        let mut overrides = CustomTheme {
            tint_hue: 257.0,
            tint_chroma: 0.046,
            accent_hue: 277.0,
            accent_chroma: 0.182,
            ..CustomTheme::default()
        };
        overrides.sanitize();
        let custom = build_custom(&def, 65, &overrides);
        assert_ne!(to_hex(custom.surface), to_hex(plain.surface));
        assert_ne!(to_hex(custom.accent), to_hex(plain.accent));
        // Semantic hues keep theirs under a tint.
        assert_eq!(to_hex(custom.danger), to_hex(plain.danger));
    }

    #[test]
    fn brand_mirrors_built_theme_and_radius() {
        let def = find_def("DBDelve Dark Glass").unwrap();
        let overrides = sample();
        let built = build_custom(&def, overrides.glass_opacity, &overrides);
        let brand = brand_for(&built, &def, &overrides);
        assert_eq!(brand.radius, 12.0);
        assert_eq!(brand.vibrancy, Vibrancy::On);
        assert_eq!(brand.vibrancy_alpha, built.vibrancy_alpha);
        assert_eq!(brand.content_opacity, built.content_opacity);
        // Exact accent colour wins: brand accent stays neutral so
        // Brand::apply cannot overwrite the picked colour.
        assert_eq!(brand.accent.chroma, 0.0);
        assert_eq!(brand.tint.chroma, overrides.tint_chroma);
    }

    #[test]
    fn shot_override_parsing() {
        // Exact theme name wins over appearance; glass clamps.
        let shot =
            parse_shot_override(Some("DBDelve Light Glass"), Some("dark"), Some("250")).unwrap();
        assert_eq!(shot.name, "DBDelve Light Glass");
        assert_eq!(shot.glass_opacity, Some(100));
        // Appearance alone maps to the default family (the light
        // shot that used to render the persisted dark theme).
        assert_eq!(
            parse_shot_override(None, Some("light"), None).unwrap().name,
            "DBDelve Light"
        );
        // Unknown theme falls back to appearance; neither is no override.
        assert_eq!(
            parse_shot_override(Some("Nope"), Some("dark"), Some("junk"))
                .unwrap()
                .glass_opacity,
            None
        );
        assert!(parse_shot_override(None, None, Some("65")).is_none());
        assert!(parse_shot_override(Some("Nope"), Some("system"), None).is_none());
    }

    #[test]
    fn import_rejects_garbage() {
        assert!(CustomTheme::from_json("not json").is_err());
        assert!(CustomTheme::from_json("[1,2]").is_err());
    }
}
