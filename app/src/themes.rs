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
        include_str!("../assets/themes/mindvault-default.toml"),
        include_str!("../assets/themes/mindvault-default-black.toml"),
        include_str!("../assets/themes/coral.toml"),
    ]
    .into_iter()
    .filter_map(|s| toml::from_str::<ThemeFamily>(s).ok())
    .collect()
});

static ALL: LazyLock<Vec<ThemeDef>> = LazyLock::new(|| {
    let mut out = Vec::new();

    // Local (MindVault Default) themes first.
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

/// Pre-rename name of the default family (saved configs, custom
/// themes, MCP/shot scripts from before the rename). The only
/// place the old name survives: a migration alias, never shown.
const LEGACY_DEFAULT_FAMILY: &str = "DBDelve";

/// Map a legacy default-theme name to its current name; any other
/// name passes through unchanged. Covers the family name and every
/// variant (`… Dark`, `… Light Glass`, the Black family, …), so a
/// saved `theme_name`/`base_theme` from before the rename keeps
/// resolving to the same palette and is rewritten canonically on
/// the next persist.
pub fn canonical_theme_name(name: &str) -> String {
    match name.strip_prefix(LEGACY_DEFAULT_FAMILY) {
        Some(rest)
            if rest.is_empty()
                || rest.starts_with(" Dark")
                || rest.starts_with(" Light")
                || rest.starts_with(" Black") =>
        {
            format!("MindVault Default{rest}")
        }
        _ => name.to_string(),
    }
}

pub fn find_family(name: &str) -> Option<&'static ThemeFamily> {
    let name = canonical_theme_name(name);
    if let Some(f) = LOCAL_FAMILIES.iter().find(|f| f.name == name) {
        return Some(f);
    }
    ThemeFamily::named(&name)
}

pub fn find_def(name: &str) -> Option<ThemeDef> {
    let name = canonical_theme_name(name);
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
            Some("dark") => "MindVault Default Dark",
            Some("light") => "MindVault Default Light",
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

/// The focus ring must stay visible on every surface it can land
/// on: at least 3:1 (WCAG non-text contrast) against the window
/// background and the dialog surface. A family accent usually
/// clears it; a pale custom accent (or a glass surface lightened
/// toward the accent) may not, so the ring — not the accent — is
/// pushed toward white/black until it does. Wave 11 keyboard/focus.
fn ensure_ring_contrast(t: &mut Theme, appearance: Appearance) {
    let toward = match appearance {
        Appearance::Dark => gpui::hsla(0.0, 0.0, 1.0, 1.0),
        Appearance::Light => gpui::hsla(0.0, 0.0, 0.0, 1.0),
    };
    let surfaces = [t.bg, theme::flatten(t.surface_dialog, t.bg)];
    for step in 0..=20 {
        let ring = if step == 0 {
            t.ring
        } else {
            theme::mix_oklab(t.ring, toward, step as f32 / 20.0)
        };
        if surfaces
            .iter()
            .all(|surface| theme::contrast_ratio(theme::flatten(ring, *surface), *surface) >= 3.0)
        {
            t.ring = ring;
            return;
        }
    }
    t.ring = toward;
}

/// The family accent doubles as link/icon ink, so it needs the
/// same 3:1 floor the focus ring gets (Wave 11 measured Ayu
/// Light's accent at 2.29:1 on its background — links that pale
/// read as disabled). Only the *family* accent is pushed, toward
/// white on dark / black on light, hue intact; a custom accent
/// colour or chroma the user picked is theirs and stays exact
/// (the ring floor still protects focus visibility there).
/// `accent_strong`/`on_accent` plates are untouched: darkening a
/// light accent only helps white plate text, and lightening a
/// dark one leaves the strong plate as designed.
fn ensure_accent_contrast(t: &mut Theme, appearance: Appearance) {
    let toward = match appearance {
        Appearance::Dark => gpui::hsla(0.0, 0.0, 1.0, 1.0),
        Appearance::Light => gpui::hsla(0.0, 0.0, 0.0, 1.0),
    };
    let surfaces = [t.bg, theme::flatten(t.surface_dialog, t.bg)];
    let original = t.accent;
    for step in 0..=20 {
        let accent = if step == 0 {
            original
        } else {
            theme::mix_oklab(original, toward, step as f32 / 20.0)
        };
        if surfaces
            .iter()
            .all(|surface| theme::contrast_ratio(theme::flatten(accent, *surface), *surface) >= 3.0)
        {
            t.accent = accent;
            // The caret follows the accent in family palettes;
            // keep it following rather than stranding it pale.
            if t.caret == original {
                t.caret = accent;
            }
            return;
        }
    }
    t.accent = toward;
    if t.caret == original {
        t.caret = toward;
    }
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
    ensure_ring_contrast(t, def.appearance);
}

pub fn build(def: &ThemeDef, glass_opacity: u8) -> Theme {
    let mut t = base_theme(def);
    ensure_accent_contrast(&mut t, def.appearance);
    finalize(&mut t, def, glass_opacity);
    t
}

/// Glass coverage at slider position `pct` (0 = solid, 100 = most
/// transparent): `(vibrancy_alpha, content_opacity)`.
///
/// The shell paints two layers everywhere — the root's
/// `window_bg` (vibrancy tone at `vibrancy_alpha`) under the
/// sidebar's `sidebar_bg` (same again) or the note pane's
/// `content_bg` (bg at `content_opacity`) — so the coverage the
/// eye gets is `1-(1-v)²` in the chrome and `1-(1-v)(1-c)` in the
/// editor. The curve is tuned on those effective covers, measured
/// with the `theme_audit` example over white/black/saturated
/// backdrops with no blur assumed (the worst case: a compositor
/// without behind-window blur, X11, or a bright wallpaper):
///
/// - slider 0 is honestly solid (both alphas 1.0; the old curve
///   stopped at 0.90 and called it solid);
/// - at the default 65 the chrome covers ≈0.84 (dark) / 0.88
///   (light) and the editor ≈0.92 / 0.94 — glass reads in the
///   sidebar and titlebar, body text keeps its contrast over a
///   white backdrop (the old single alpha for both put the editor
///   at 0.76 cover, muted text at 2.9:1 over white);
/// - at 100 the editor still covers ≈0.80 / 0.86, so max glass
///   stays readable; only the chrome goes truly translucent.
///   Light runs heavier throughout: a translucent white tint
///   separates from a bright backdrop by less (Bezel's own light
///   glass tokens sit near 85% for the same reason).
fn glass_alphas(appearance: Appearance, opacity_pct: u8) -> (f32, f32) {
    let pct = (opacity_pct as f32 / 100.0).clamp(0.0, 1.0);
    match appearance {
        Appearance::Dark => (1.0 - 0.62 * pct, 1.0 - 0.32 * pct),
        Appearance::Light => (1.0 - 0.54 * pct, 1.0 - 0.26 * pct),
    }
}

fn apply_glass(t: &mut Theme, appearance: Appearance, opacity_pct: u8) {
    let (vibrancy_alpha, content_opacity) = glass_alphas(appearance, opacity_pct);
    // Floating plates cover more than the pane they float over, in
    // proportion to how much of the backdrop the pane still lets
    // through: dialogs/menus most, then inputs, raised chips,
    // cards. At slider 0 every derived alpha is 1.0 (solid).
    let plate = |share: f32| 1.0 - (1.0 - content_opacity) * share;
    t.vibrancy = true;
    t.glass = true;
    // The chrome tone is the sidebar surface, not the family's
    // declared vibrancy_tone (which tracks bg): titlebar, ribbon
    // and side panes all paint sidebar_bg, so the frost must be
    // that tone or the chrome shifts colour against the panes.
    t.vibrancy_tone = theme::mix_oklab(t.surface, t.bg, 0.75);
    t.vibrancy_alpha = vibrancy_alpha;
    // The editor is a full-height page, not Bezel's floating
    // content card, so its fill is the family bg — not the
    // material tone (grey 47 / 235) the shipped palette carries
    // for cards, which would wash every family toward grey.
    t.content_background = t.bg;
    t.content_opacity = content_opacity;
    t.surface_dialog = t.surface_dialog.alpha(plate(0.35));
    t.surface_overlay = t.surface_overlay.alpha(plate(0.35));
    t.surface_raised = t.surface_raised.alpha(plate(0.60));
    t.surface_raised_hover = t.surface_raised_hover.alpha(plate(0.60));
    t.surface_card = t.surface_card.alpha(plate(0.70));
    // Dark families carry input_bg as a faint white *wash*
    // (alpha ≈0.03), light families as an opaque white plate.
    // Raising a wash to plate alpha paints a near-white slab
    // under light text — the old curve did exactly that
    // (input text 2.2:1 over a white backdrop). A wash stays a
    // wash, deepened slightly so the plate still reads over a
    // translucent pane; a plate takes the plate alpha.
    t.input_bg = if t.input_bg.a < 0.5 {
        t.input_bg.alpha((t.input_bg.a * 3.0).min(0.12))
    } else {
        t.input_bg.alpha(plate(0.50))
    };
    // Hairlines and state washes are calibrated for an opaque
    // field (border ≈1.1–1.2:1 even there); over a varied
    // backdrop they vanish, taking pane separation and the
    // selected-row read with them. Double their ink in glass,
    // capped so they stay hairlines, not rules.
    // NB: Hsla::opacity multiplies alpha, Hsla::alpha sets it.
    let boost = |color: gpui::Hsla, cap: f32| color.alpha((color.a * 2.0).min(cap));
    t.border_faint = boost(t.border_faint, 0.22);
    t.border = boost(t.border, 0.30);
    t.border_strong = boost(t.border_strong, 0.38);
    t.element_hover = boost(t.element_hover, 0.18);
    t.element_active = boost(t.element_active, 0.26);
}

/// The same family's theme in `appearance`, keeping the glass variant:
/// what Settings → Appearance's Dark/Light switch applies, so the
/// choice lands in the persisted theme name instead of evaporating
/// with the session's appearance mode.
pub fn counterpart(current_name: &str, appearance: Appearance) -> Option<&'static str> {
    counterpart_in(all(), &canonical_theme_name(current_name), appearance)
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
pub const DEFAULT_LINE_WIDTH: f32 = 700.0;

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
    /// Bundled theme this builds on, e.g. `"MindVault Default Dark"`. Empty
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

    if custom.accent_color.is_none() && custom.accent_chroma <= 0.0 {
        ensure_accent_contrast(&mut t, def.appearance);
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
    // Ink floors: the alphas read off the built tokens are Bezel's
    // AppKit label alphas (muted 0.55/0.50, faint 0.25/0.26),
    // calibrated for the shipped near-black/white palettes. On
    // family backgrounds — and compounded over glass — they put
    // muted text at 2.0–3.6:1 and faint at 1.7–2.6:1 across the
    // bundled families (theme_audit, Wave 11), well under the
    // 4.5:1 / 3:1 the roles need at 11–13px. The floors below
    // keep the hierarchy (text > muted > faint) while bringing
    // typical families to ≈5:1 muted / ≈4:1 faint opaque; the
    // remaining failures are families whose body text itself is
    // under 4.5:1 (Solarized), where no alpha can help. A custom
    // text colour's derived alphas (0.62/0.42) are floored the
    // same way.
    let ink = TextInk {
        text: built.text.a.max(0.92),
        muted: built.text_muted.a.max(0.70),
        faint: built.text_faint.a.max(0.52),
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

/// Layer exact token colours (user-theme `tokens`, enabled CSS
/// snippets — see `user_themes.rs`) over a built palette, in order:
/// later entries win. Runs inside the palette builder, after
/// `build_custom`'s glass finalisation, so a token is the exact
/// colour painted (glass plates do not re-derive from an overridden
/// `bg`). The focus ring is re-checked afterwards: an override may
/// set `accent`/`ring` to anything, but the ring must stay visible.
pub(crate) fn apply_token_overrides(
    theme: &mut Theme,
    tokens: &[(String, gpui::Hsla)],
    appearance: Appearance,
) {
    if tokens.is_empty() {
        return;
    }
    for (name, color) in tokens {
        match name.as_str() {
            // Not in `tokens_mut` (Brand::ink derives them); the ink
            // floors in `brand_for` only raise alpha, so an explicit
            // colour here survives install.
            "text_muted" => theme.text_muted = *color,
            "text_faint" => theme.text_faint = *color,
            _ => {
                for (known, slot) in theme.tokens_mut() {
                    if known == name {
                        *slot = *color;
                        break;
                    }
                }
            }
        }
    }
    // Derivations `build_custom`/`apply_glass` would have made from
    // the overridden slots, unless the layer sets the derived slot
    // itself: glass chrome/editor follow surface/bg, the ring and
    // caret follow the accent, code follows text.
    let has = |name: &str| tokens.iter().any(|(token, _)| token == name);
    if has("bg") && !has("content_background") {
        theme.content_background = theme.bg;
    }
    if has("surface") && !has("vibrancy_tone") {
        theme.vibrancy_tone = theme.surface;
    }
    if has("accent") {
        if !has("ring") {
            theme.ring = theme.accent;
        }
        if !has("caret") {
            theme.caret = theme.accent;
        }
    }
    if has("text") && !has("code_text") {
        theme.code_text = theme.text;
    }
    ensure_ring_contrast(theme, appearance);
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn sample() -> CustomTheme {
        CustomTheme {
            name: "Midnight Violet".into(),
            base_theme: "MindVault Default Dark".into(),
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
    fn legacy_default_names_resolve_to_renamed_family() {
        // Saved configs from before the rename keep their theme.
        for (legacy, current) in [
            ("DBDelve", "MindVault Default"),
            ("DBDelve Dark", "MindVault Default Dark"),
            ("DBDelve Light", "MindVault Default Light"),
            ("DBDelve Dark Glass", "MindVault Default Dark Glass"),
            ("DBDelve Light Glass", "MindVault Default Light Glass"),
            ("DBDelve Black", "MindVault Default Black"),
            ("DBDelve Black Dark", "MindVault Default Black Dark"),
            (
                "DBDelve Black Dark Glass",
                "MindVault Default Black Dark Glass",
            ),
        ] {
            assert_eq!(canonical_theme_name(legacy), current);
        }
        assert_eq!(canonical_theme_name("Coral Dark"), "Coral Dark");
        assert_eq!(canonical_theme_name(""), "");
        let def = find_def("DBDelve Light Glass").unwrap();
        assert_eq!(def.name, "MindVault Default Light Glass");
        assert_eq!(def.family, "MindVault Default");
        assert!(find_family("DBDelve").is_some());
        assert_eq!(
            counterpart("DBDelve Dark Glass", Appearance::Light),
            Some("MindVault Default Light Glass")
        );
        // The renamed family is registered in all variants.
        for name in [
            "MindVault Default Dark",
            "MindVault Default Dark Glass",
            "MindVault Default Light",
            "MindVault Default Light Glass",
            "MindVault Default Black Dark",
            "MindVault Default Black Dark Glass",
        ] {
            assert!(find_def(name).is_some(), "{name} registered");
        }
        assert!(all().iter().all(|d| !d.name.contains("DBDelve")));
    }

    #[test]
    fn default_custom_reproduces_family_palette() {
        let def = find_def("MindVault Default Dark").unwrap();
        let plain = build(&def, 65);
        let custom = build_custom(&def, 65, &CustomTheme::default());
        assert_eq!(to_hex(plain.bg), to_hex(custom.bg));
        assert_eq!(to_hex(plain.accent), to_hex(custom.accent));
        assert_eq!(to_hex(plain.surface), to_hex(custom.surface));
        assert_eq!(plain.text.a, custom.text.a);
    }

    #[test]
    fn overrides_land_on_tokens() {
        let def = find_def("MindVault Default Dark").unwrap();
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
        let def = find_def("MindVault Default Dark").unwrap();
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
        let def = find_def("MindVault Default Dark Glass").unwrap();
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
        let shot = parse_shot_override(
            Some("MindVault Default Light Glass"),
            Some("dark"),
            Some("250"),
        )
        .unwrap();
        assert_eq!(shot.name, "MindVault Default Light Glass");
        assert_eq!(shot.glass_opacity, Some(100));
        // Appearance alone maps to the default family (the light
        // shot that used to render the persisted dark theme).
        assert_eq!(
            parse_shot_override(None, Some("light"), None).unwrap().name,
            "MindVault Default Light"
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
    fn glass_curve_solid_at_zero_and_floored_at_max() {
        for appearance in [Appearance::Dark, Appearance::Light] {
            // Slider 0 means solid.
            assert_eq!(glass_alphas(appearance, 0), (1.0, 1.0));
            // Monotonic: more slider, less coverage, and the
            // editor always covers more than the chrome.
            let mut prev = (1.0, 1.0);
            for pct in [25, 50, 65, 80, 100] {
                let (v, c) = glass_alphas(appearance, pct);
                assert!(v < prev.0 && c < prev.1, "{appearance:?} {pct}");
                assert!(c > v, "{appearance:?} {pct}");
                prev = (v, c);
            }
            // Effective covers (root layer + pane layer) at the
            // default and at max glass stay readable over any
            // backdrop; light covers more than dark throughout.
            let cover = |v: f32, c: f32| (1.0 - (1.0 - v) * (1.0 - v), 1.0 - (1.0 - v) * (1.0 - c));
            let (v, c) = glass_alphas(appearance, 65);
            let (sidebar, content) = cover(v, c);
            assert!(sidebar > 0.80 && content > 0.90, "{appearance:?} default");
            let (v, c) = glass_alphas(appearance, 100);
            let (_, content) = cover(v, c);
            assert!(content > 0.78, "{appearance:?} max glass");
        }
        let (dark_v, dark_c) = glass_alphas(Appearance::Dark, 65);
        let (light_v, light_c) = glass_alphas(Appearance::Light, 65);
        assert!(light_v > dark_v && light_c > dark_c);
    }

    #[test]
    fn glass_plates_and_washes() {
        // Dark: input_bg is a white wash and must stay one;
        // dialog/input plates cover more than the content pane.
        let def = find_def("MindVault Default Dark Glass").unwrap();
        let t = build(&def, 65);
        assert!(t.vibrancy && t.glass);
        assert!(
            t.input_bg.a <= 0.12,
            "wash raised to plate: {}",
            t.input_bg.a
        );
        assert!(t.surface_dialog.a > t.content_opacity);
        assert!(t.surface_overlay.a > t.content_opacity);
        // Modal cards are opaque plates: no editor text ghosts
        // through a dialog in glass themes (MD, 2026-12-22).
        assert_eq!(t.modal_bg().a, 1.0);
        assert!(t.surface_card.a > t.content_opacity);
        // Todo board/modal surfaces (MD, 2026-12-24): column wash,
        // card plate and modal plate are all translucent in glass
        // — none may regress to opaque — while primary text over
        // the card plate flattened on the page stays readable.
        assert!(
            t.card_glass_bg().a < 0.2,
            "column wash {}",
            t.card_glass_bg().a
        );
        assert!(t.surface_card.a < 1.0, "card plate {}", t.surface_card.a);
        assert!(
            t.surface_overlay.a < 1.0,
            "modal plate {}",
            t.surface_overlay.a
        );
        let card = theme::flatten(t.surface_card, t.bg);
        let ink = theme::contrast_ratio(theme::flatten(t.text, card), card);
        assert!(ink > 4.5, "todo card ink {ink:.2}");
        // Hairlines doubled against the opaque def's.
        let opaque = build(&find_def("MindVault Default Dark").unwrap(), 65);
        assert!(t.border.a > opaque.border.a * 1.9);
        assert!(t.element_active.a > opaque.element_active.a * 1.9);
        // Slider 0: every plate solid.
        let solid = build(&def, 0);
        assert_eq!(solid.vibrancy_alpha, 1.0);
        assert_eq!(solid.content_opacity, 1.0);
        assert_eq!(solid.surface_dialog.a, 1.0);
        // Light: input_bg is an opaque plate and takes plate alpha.
        let light = build(&find_def("MindVault Default Light Glass").unwrap(), 65);
        assert!(light.input_bg.a > light.content_opacity);
        assert!(light.input_bg.a < 1.0);
    }

    #[test]
    fn sidebar_tone_stays_one_step_from_page() {
        // MD bug 2026-12-22: side panes read as a black slab beside
        // the editor. Sidebar fill must stay close to the page tone
        // in every family, glass included, with primary text
        // clearing 4.5:1 on it.
        for def in all() {
            let t = build(def, 65);
            let sidebar = theme::flatten(t.sidebar_bg(), t.bg);
            let step = theme::contrast_ratio(sidebar, t.bg);
            assert!(step < 1.45, "{} sidebar/page step {step:.2}", def.name);
            let ink = theme::contrast_ratio(theme::flatten(t.text, sidebar), sidebar);
            let page_ink = theme::contrast_ratio(theme::flatten(t.text, t.bg), t.bg);
            // Sidebar must not materially worsen the family's own
            // ink contrast (Solarized/Tokyo body text sits at or
            // under 4.5:1 on the page itself).
            assert!(
                ink >= page_ink * 0.85,
                "{} text on sidebar {ink:.2} vs page {page_ink:.2}",
                def.name
            );
        }
    }

    #[test]
    fn brand_ink_floors() {
        for name in [
            "MindVault Default Dark",
            "MindVault Default Light Glass",
            "Solarized Light",
        ] {
            let def = find_def(name).unwrap();
            let built = build_custom(&def, 65, &CustomTheme::default());
            let brand = brand_for(&built, &def, &CustomTheme::default());
            assert!(brand.ink.dark.muted >= 0.70, "{name}");
            assert!(brand.ink.dark.faint >= 0.52, "{name}");
            assert!(brand.ink.dark.text > brand.ink.dark.muted);
            assert!(brand.ink.dark.muted > brand.ink.dark.faint);
        }
    }

    #[test]
    fn coral_family_registered_with_contrast() {
        for name in [
            "Coral Dark",
            "Coral Dark Glass",
            "Coral Light",
            "Coral Light Glass",
        ] {
            let def = find_def(name).unwrap_or_else(|| panic!("{name} registered"));
            let t = build(&def, 65);
            for surface in [t.bg, t.surface_card, theme::flatten(t.surface_dialog, t.bg)] {
                let ink = theme::contrast_ratio(theme::flatten(t.text, surface), surface);
                assert!(ink >= 7.0, "{name} text {ink:.2}");
                let muted = theme::contrast_ratio(theme::flatten(t.text_dim, surface), surface);
                assert!(muted >= 4.5, "{name} dim {muted:.2}");
            }
            let on_accent = theme::contrast_ratio(t.on_accent, t.accent_strong);
            assert!(on_accent >= 4.5, "{name} on_accent {on_accent:.2}");
        }
        assert_eq!(
            counterpart("Coral Dark", Appearance::Light),
            Some("Coral Light")
        );
    }

    #[test]
    fn import_rejects_garbage() {
        assert!(CustomTheme::from_json("not json").is_err());
        assert!(CustomTheme::from_json("[1,2]").is_err());
    }
}

#[cfg(test)]
mod ring_contrast_tests {
    use super::*;

    #[test]
    fn every_bundled_theme_ring_clears_3_to_1() {
        assert!(!all().is_empty());
        for def in all() {
            let t = build(def, 50);
            for surface in [t.bg, theme::flatten(t.surface_dialog, t.bg)] {
                let ratio = theme::contrast_ratio(theme::flatten(t.ring, surface), surface);
                assert!(ratio >= 3.0, "{} ring contrast {ratio:.2} < 3", def.name);
            }
        }
    }

    #[test]
    fn every_bundled_theme_accent_clears_3_to_1() {
        // Wave 14: family accent is link/icon ink (Ayu Light
        // measured 2.29:1 in the Wave 11 audit).
        for def in all() {
            let t = build(def, 50);
            for surface in [t.bg, theme::flatten(t.surface_dialog, t.bg)] {
                let ratio = theme::contrast_ratio(theme::flatten(t.accent, surface), surface);
                assert!(ratio >= 3.0, "{} accent contrast {ratio:.2} < 3", def.name);
            }
        }
    }

    #[test]
    fn a_pale_custom_accent_still_gets_a_visible_ring() {
        let def = all()
            .iter()
            .find(|def| def.appearance == Appearance::Dark && !def.glass)
            .copied()
            .expect("a dark theme");
        let mut custom = CustomTheme::default();
        // Near the dark background: as an accent it is the user's
        // choice, as a focus ring it would be invisible.
        custom.accent_color = Some("#2a2a2e".to_string());
        let t = build_custom(&def, 50, &custom);
        let ratio = theme::contrast_ratio(theme::flatten(t.ring, t.bg), t.bg);
        assert!(ratio >= 3.0, "ring contrast {ratio:.2} < 3");
        // The accent itself is untouched.
        assert_eq!(to_hex(t.accent), "#2a2a2e");
    }
}
