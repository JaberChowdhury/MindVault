use std::sync::LazyLock;

use theme::{Appearance, Theme, ThemeFamily};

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
        out.push(ThemeDef { name, appearance: Appearance::Dark, family: family_name, glass: false });
        let gname: &'static str = Box::leak(format!("{} Dark Glass", family.name).into_boxed_str());
        out.push(ThemeDef { name: gname, appearance: Appearance::Dark, family: family_name, glass: true });
    }
    if family.light.is_some() {
        let label = if family.dark.is_some() { "Light" } else { "Light" };
        let name: &'static str = Box::leak(format!("{} {}", family.name, label).into_boxed_str());
        out.push(ThemeDef { name, appearance: Appearance::Light, family: family_name, glass: false });
        let gname: &'static str = Box::leak(format!("{} {} Glass", family.name, label).into_boxed_str());
        out.push(ThemeDef { name: gname, appearance: Appearance::Light, family: family_name, glass: true });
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

pub fn build(def: &ThemeDef, glass_opacity: u8) -> Theme {
    let family = find_family(def.family).or_else(|| LOCAL_FAMILIES.first());
    let mut t = family
        .and_then(|family| family.theme(def.appearance))
        .unwrap_or_else(|| {
            if def.appearance.is_dark() { Theme::dark() } else { Theme::light() }
        });
    t.family = Some(def.name.into());

    if def.glass {
        apply_glass(&mut t, def.appearance, glass_opacity);
    } else {
        t.vibrancy = false;
        t.glass = false;
        t.vibrancy_alpha = 1.0;
        t.content_background = t.bg;
        t.content_opacity = 1.0;
    }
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
            def.family == current.family && def.glass == current.glass && def.appearance == appearance
        })
        .map(|def| def.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn def(name: &'static str, appearance: Appearance, glass: bool) -> ThemeDef {
        ThemeDef { name, appearance, family: "Fam", glass }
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
