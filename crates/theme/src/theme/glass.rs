//! Glass recipes: translucent chrome over the blurred window background, and
//! the modal scrim.

use gpui::{Hsla, WindowBackgroundAppearance, WindowOptions, hsla};

use crate::{Appearance, Material, color, paint, theme::Theme};

impl Theme {
    /// The frost tint painted over the blurred window background (macOS glass):
    /// [`Self::vibrancy_tone`] at [`Brand::vibrancy_alpha`](crate::Brand::vibrancy_alpha).
    /// Opaque, this IS the surface tone.
    pub fn vibrancy_tint(&self) -> Hsla {
        let alpha = self.vibrancy_alpha;
        if alpha >= 1.0 {
            return self.surface;
        }
        self.vibrancy_tone.opacity(alpha)
    }

    /// The app's root fill: the frost where glass is on, the opaque panel
    /// where it is not. What a root element paints instead of
    /// [`Self::bg`](Self#structfield.bg), so a window that opens blurred is not
    /// then covered over by the paint that made the blur pointless.
    pub fn window_bg(&self) -> Hsla {
        if self.vibrancy {
            self.vibrancy_tint()
        } else {
            self.bg
        }
    }

    /// What a content card paints over [`Self::sidebar_bg`]:
    /// [`Self::content_background`] at [`Self::content_opacity`] where
    /// [`Self::vibrancy`] is on, and opaque [`Self::bg`](Self#structfield.bg)
    /// where it is not.
    pub fn content_bg(&self) -> Hsla {
        match self.vibrancy {
            true => self.content_background.opacity(self.content_opacity),
            false => self.bg,
        }
    }

    /// What a content card sitting back paints over [`Self::sidebar_bg`]:
    /// [`Self::content_bg`]'s fill at [`Material::Thin`]'s share of
    /// [`Material::Thick`]'s coverage.
    pub fn content_resting_bg(&self) -> Hsla {
        let share = Material::Thin.opacity() / Material::Thick.opacity();
        match self.vibrancy {
            true => self
                .content_background
                .opacity(self.content_opacity * share),
            false => color::over(self.bg.opacity(share), self.surface),
        }
    }

    /// A sidebar's fill: the frost where glass is on, [`Self::surface`] where
    /// it is not.
    pub fn sidebar_bg(&self) -> Hsla {
        // Side panes sit one step from the page, not a slab apart:
        // family `surface` runs up to ~11/255 darker than `bg`
        // (MindVault Default #1b vs #24), which read as a black panel beside
        // the editor (MD bug 2026-12-22). Blend mostly to
        // `bg` so chrome separates by a hairline step in every
        // family without dropping sidebar ink under 4.5:1 where
        // the page clears it (Tokyo Night Light), glass included
        // (the frost tone is `surface` there too).
        let tone = color::mix_oklab(self.surface, self.bg, 0.75);
        if self.vibrancy {
            if self.vibrancy_alpha >= 1.0 {
                tone
            } else {
                tone.opacity(self.vibrancy_alpha)
            }
        } else {
            tone
        }
    }

    /// The translucent tint floating cards paint over their backdrop blur
    /// (see `bezel::material`). Dark: the reference `.glass-surface` menu tint
    /// verbatim — `oklch(0.33 0 0 / 34%)`. Light: heavier, since white over a
    /// bright backdrop separates a row from it by less.
    ///
    /// Some callers paint this *over* a [`Surface`](crate::SurfaceStyle) —
    /// `control_bar` does — so coverage here hides the lens under it.
    pub fn glass_overlay(&self) -> Hsla {
        match self.appearance {
            Appearance::Dark => color::oklch(0.33, 0.0, 0.0).opacity(0.34),
            Appearance::Light => self.surface_overlay.opacity(0.55),
        }
    }

    /// The composer pill / question panel fill. Light's `input_bg` is opaque
    /// white (the elevation ladder on an opaque page) — over glass it read as
    /// a solid slab in front of the blurred backdrop, so it thins to a
    /// translucent tint there (0.6 and then 0.45 both still read too bright
    /// over the 0.80 frost — lowered on user request). Dark's 3% white wash
    /// is already glass-native.
    pub fn input_glass_bg(&self) -> Hsla {
        if self.glass && matches!(self.appearance, Appearance::Light) {
            self.input_bg.opacity(0.30)
        } else {
            self.input_bg
        }
    }

    /// Section-card fill — the group box, and the in-panel cards built like it.
    ///
    /// Each appearance plates in the direction it has room in: dark lifts on a
    /// white wash (`../desktop`'s `--color-card`), light lands a white card
    /// over whatever is beneath it. An opaque platform has no frost beneath the
    /// card, so it takes the grey below its white page.
    pub fn card_glass_bg(&self) -> Hsla {
        if !self.glass {
            return self.surface;
        }
        match self.appearance {
            Appearance::Dark => hsla(0.0, 0.0, 1.0, 0.06),
            Appearance::Light => self.surface_card.opacity(0.60),
        }
    }

    /// Opaque modal card fill. `surface_overlay` is a glass plate
    /// (alpha < 1 in glass themes) — painting a dialog card with it
    /// lets editor text ghost through (MD, 2026-12-22). Modals are
    /// solid plates over the scrim, like Settings. The raw overlay
    /// tone sits far above the near-black app in dark families
    /// (washed flat light-grey, MD 2026-12-25), so pull it halfway
    /// back toward the app background: still an elevated plate
    /// above `bg`/`surface`, but with depth against the scrim.
    /// Light families keep most of their white plate.
    pub fn modal_bg(&self) -> Hsla {
        let t = match self.appearance {
            Appearance::Dark => 0.55,
            Appearance::Light => 0.25,
        };
        color::mix_oklab(self.surface_overlay, self.bg, t).alpha(1.0)
    }

    /// The standard modal backdrop — see [`scrim`](crate::paint::scrim).
    pub fn scrim(&self) -> Hsla {
        paint::scrim_for(self.appearance, paint::SCRIM_ALPHA_DARK)
    }

    /// How the platform should composite the window behind our paint.
    ///
    /// Vibrancy uses the platform blur-behind material so glass themes get a
    /// real blurred backdrop (not just plain transparency).
    ///
    /// This is a method rather than a constant because it has to be *re-applied* after
    /// every theme swap: gpui's macOS backend tears the `NSVisualEffectView`
    /// out of the hierarchy whenever the value is anything but `Blurred`, and
    /// the re-apply in `appearance::apply` is what restores vibrancy when the
    /// user switches back to dark. See zed's `crates/zed/src/main.rs`, which
    /// runs the same loop on every settings change.
    pub fn window_background_appearance(&self) -> WindowBackgroundAppearance {
        match self.vibrancy {
            false => WindowBackgroundAppearance::Opaque,
            // Windows MicaBackdrop (new in v0.0.9) is a suspect in
            // the Windows launch crash; Blurred is the v0.0.8
            // behaviour. Re-enable Mica only after a Windows
            // launch smoke test exists.
            true => WindowBackgroundAppearance::Blurred,
        }
    }

    /// A window's options with its background and blur set from the theme,
    /// for `WindowOptions { window_bounds, ..theme.window_options() }`. Keep
    /// `appearance::observe_window` on the window, which puts both back after
    /// a theme change.
    pub fn window_options(&self) -> WindowOptions {
        WindowOptions {
            window_background: self.window_background_appearance(),
            window_background_blur: Some(self.window_blur.into()),
            ..Default::default()
        }
    }
}
